mod bus;
mod can_utils;
mod endpoint;
mod error;
mod isotp;
mod simulation;

pub(crate) use simulation::{ScriptSimulationError, SimulationScriptRunner};

pub(crate) use can_utils::can_utils::make_module;
pub use error::{
    check_syntax, panic_to_script_error, parse_error_to_script_error, py_exception_to_script_error,
    run_guarded, script_frame_line_number, ScriptError, ScriptErrorKind, ScriptStatus,
    PANIC_EXC_TYPE,
};

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc as std_mpsc, Arc, Mutex,
};
use std::thread;
use std::time::Duration;

use rustpython_vm as vm;
use tokio::sync::mpsc;
use vm::{
    builtins::{PyBaseExceptionRef, PyListRef},
    function::OptionalArg,
    scope::Scope,
    Interpreter, PyObjectRef, PyResult, VirtualMachine,
};

use bus::{parse_wait_timeout_ms, register_bus_module, run_message_listener_loop, MessageFilter};
pub(crate) use endpoint::{ReceiveOutcome, ScriptEndpoint};
pub(crate) use isotp::{
    receive_isotp_payload, receive_uds_payload, request_isotp_payload, send_isotp_payload,
    send_uds_payload,
};
pub(crate) use isotp::{
    receive_isotp_payload_endpoint,
    request_isotp_payload_endpoint as request_isotp_payload_on_endpoint,
    send_isotp_payload_endpoint as send_isotp_payload_on_endpoint,
};
use isotp::{
    request_isotp_payload_endpoint, send_isotp_payload_endpoint, ISOTP_DEFAULT_RX_TIMEOUT_MS,
};

use crate::panel::{EnvVar, EnvVarStore, EnvVarType};
use crate::state::{ConsoleLogEntry, ConsoleLogKind, SharedStats, WorkerCommand};
use crate::uds_security::{
    perform_security_access, KeyGenRequest, PythonProvider, SecurityAccessOutcome, SecurityError,
    SeedKeyProvider, VectorDllProvider,
};

const DEFAULT_SCRIPT_CODE: &str = r#"# Python Test Script for CAN 1 & CAN 2
# Standard library examples: import json, struct, time, math
# Local .py helpers are searched next to this script and in ./scripts/libs.
# Native CAN helpers are available with: import can_utils
# Built-in functions:
#   send_can1(id, [b0, b1, ...])
#   send_can2(id, [b0, b1, ...])
#   send_fd1(id, [b0, b1, ...])
#   send_fd2(id, [b0, b1, ...])
#   send_isotp1(tx_id, rx_id, [b0, b1, ...])
#   send_isotp2(tx_id, rx_id, [b0, b1, ...])
#   send_isotp_fd1(tx_id, rx_id, [b0, b1, ...])
#   send_isotp_fd2(tx_id, rx_id, [b0, b1, ...])
#   request_isotp1(tx_id, rx_id, [b0, b1, ...], timeout_ms=1000) -> [b0, b1, ...]
#   request_isotp2(tx_id, rx_id, [b0, b1, ...], timeout_ms=1000) -> [b0, b1, ...]
#   request_isotp_fd1(tx_id, rx_id, [b0, b1, ...], timeout_ms=1000) -> [b0, b1, ...]
#   request_isotp_fd2(tx_id, rx_id, [b0, b1, ...], timeout_ms=1000) -> [b0, b1, ...]
#   sleep_ms(ms)

for step in range(10):
    rpm = step * 250
    hi = (rpm >> 8) & 0xFF
    lo = rpm & 0xFF
    crc = (hi ^ lo ^ 0x55) & 0xFF

    # Send RPM sweep on CAN 1
    send_fd1(0x120, [hi, lo, 0x01, 0x00, 0x00, 0x00, 0x00, crc])

    # Send UDS TesterPresent on CAN 2
    send_can2(0x7DF, [0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00])

    sleep_ms(100)
"#;

pub struct ScriptEntry {
    pub name: String,
    pub path: Option<PathBuf>,
    pub code: String,
    pub is_running: Arc<AtomicBool>,
    pub stop_flag: Arc<AtomicBool>,
    pub last_status: Arc<Mutex<String>>,
    pub enabled: Arc<AtomicBool>,
    /// Structured lifecycle state (`Idle` / `Running` / `Stopped` / `Failed`).
    pub state: Arc<Mutex<ScriptStatus>>,
}

impl ScriptEntry {
    pub fn new(name: impl Into<String>, path: Option<PathBuf>, code: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            path,
            code: code.into(),
            is_running: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            last_status: Arc::new(Mutex::new("Idle".to_string())),
            enabled: Arc::new(AtomicBool::new(true)),
            state: Arc::new(Mutex::new(ScriptStatus::Idle)),
        }
    }

    /// Snapshot of the structured script state.
    pub fn status(&self) -> ScriptStatus {
        self.state
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default()
    }

    /// The recorded failure, when this script tab is in `ScriptStatus::Failed`.
    pub fn error(&self) -> Option<ScriptError> {
        self.status().error().cloned()
    }

    /// Clears a recorded failure (used by the *Dismiss* button in the UI).
    pub fn clear_error(&self) {
        if let Ok(mut state) = self.state.lock() {
            if matches!(*state, ScriptStatus::Failed(_)) {
                *state = ScriptStatus::Idle;
            }
        }
    }

    pub fn start(
        &self,
        cmd_tx: mpsc::UnboundedSender<WorkerCommand>,
        stats: Arc<SharedStats>,
        script_ctrl: Arc<Mutex<ScriptController>>,
    ) {
        let endpoint = ScriptEndpoint::worker_command(cmd_tx.clone(), Arc::clone(&stats));
        self.start_with_endpoint(endpoint, cmd_tx, stats, script_ctrl);
    }

    pub(crate) fn start_with_endpoint(
        &self,
        endpoint: ScriptEndpoint,
        cmd_tx: mpsc::UnboundedSender<WorkerCommand>,
        stats: Arc<SharedStats>,
        script_ctrl: Arc<Mutex<ScriptController>>,
    ) -> bool {
        if self.is_running.load(Ordering::Relaxed) {
            return false;
        }

        self.stop_flag.store(false, Ordering::Relaxed);

        // Pre-flight compile check: syntax errors are reported synchronously
        // instead of spawning a VM thread that can only fail.
        if let Err(err) = check_syntax(&self.code, &self.name) {
            let sink = ErrorSink::new(
                self.name.clone(),
                String::new(),
                Arc::clone(&self.last_status),
                Arc::clone(&self.state),
                Arc::clone(&stats),
            );
            sink.report_script_error(err);
            self.is_running.store(false, Ordering::Relaxed);
            return false;
        }

        let script = self.code.clone();
        let script_name = self.name.clone();
        let is_running = Arc::clone(&self.is_running);
        let stop_flag = Arc::clone(&self.stop_flag);
        let last_status = Arc::clone(&self.last_status);
        let state = Arc::clone(&self.state);
        let script_path = self.path.clone();
        let callback_active = Arc::new(AtomicBool::new(false));

        is_running.store(true, Ordering::Relaxed);
        if let Ok(mut current) = last_status.lock() {
            *current = format!("Running {script_name}...");
        }
        if let Ok(mut current) = state.lock() {
            *current = ScriptStatus::Running;
        }

        thread::spawn(move || {
            let settings = build_vm_settings(script_path.as_deref());
            let import_path_hint = settings.path_list.join(", ");
            let sink = ErrorSink::new(
                script_name.clone(),
                import_path_hint,
                Arc::clone(&last_status),
                Arc::clone(&state),
                Arc::clone(&stats),
            );

            // A panic anywhere inside the VM (including inside `@bus.on_message`
            // callbacks) is recovered here and stops only this script thread.
            let outcome = run_guarded(|| {
                let interp = Interpreter::with_init(settings, |vm| {
                    vm.add_native_modules(rustpython_stdlib::get_module_inits());
                    vm.add_frozen(rustpython_pylib::FROZEN_STDLIB);
                    vm.add_native_module("can_utils", Box::new(can_utils::can_utils::make_module));
                });

                interp.enter(|vm| {
                    execute_script_in_vm(
                        vm,
                        &script,
                        &script_name,
                        &endpoint,
                        &cmd_tx,
                        &stats,
                        &stop_flag,
                        &callback_active,
                        &script_ctrl,
                        &sink,
                    )
                })
            });
            endpoint.close();

            if let Err(err) = outcome {
                sink.report_script_error(err);
            }

            // Keep a failure recorded by a callback / main_loop error instead of
            // overwriting it with `Idle` or `Stopped`.
            let next_state = match state.lock().map(|current| current.clone()) {
                Ok(ScriptStatus::Failed(err)) => ScriptStatus::Failed(err),
                _ if stop_flag.load(Ordering::Relaxed) => ScriptStatus::Stopped,
                _ => ScriptStatus::Idle,
            };
            sink.set_state(next_state);
            is_running.store(false, Ordering::Relaxed);
        });
        true
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}

/// Execute a script inside an initialized VM, reporting every failure through
/// the shared [`ErrorSink`] so the UI, console and Control API all see it.
#[allow(clippy::too_many_arguments)]
fn execute_script_in_vm(
    vm: &VirtualMachine,
    script: &str,
    script_name: &str,
    endpoint: &ScriptEndpoint,
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &Arc<SharedStats>,
    stop_flag: &Arc<AtomicBool>,
    callback_active: &Arc<AtomicBool>,
    script_ctrl: &Arc<Mutex<ScriptController>>,
    sink: &ErrorSink,
) -> Result<(), ScriptError> {
    let scope = vm.new_scope_with_builtins();
    let callbacks: Rc<RefCell<Vec<(MessageFilter, PyObjectRef)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let env_var_callbacks: Rc<RefCell<Vec<(String, PyObjectRef)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let cyclic_tasks: Rc<RefCell<Vec<bus::CyclicTxTask>>> = Rc::new(RefCell::new(Vec::new()));

    register_can_globals(
        vm,
        &scope,
        cmd_tx,
        endpoint,
        stats,
        stop_flag,
        callback_active,
        Arc::clone(script_ctrl),
    );
    register_print_global(vm, &scope, script_name, stats);

    let message_class = match register_bus_module(
        vm,
        &scope,
        &callbacks,
        &env_var_callbacks,
        &cyclic_tasks,
        endpoint,
        stop_flag,
    ) {
        Ok(message_class) => message_class,
        Err(exc) => return Err(sink.report_python_error(vm, &exc)),
    };

    register_sleep_global(vm, &scope, stop_flag, endpoint);

    if let Err(exc) = vm.run_code_string(scope.clone(), script, script_name.to_string()) {
        return Err(sink.report_python_error(vm, &exc));
    }

    let main_loop = match scope.globals.get_item("main_loop", vm) {
        Ok(main_loop) if main_loop.is_callable() => Some(main_loop),
        Ok(_) => {
            let exc = vm.new_type_error("main_loop must be callable when defined".to_string());
            return Err(sink.report_python_error(vm, &exc));
        }
        Err(_) => None,
    };

    let listener_status = run_message_listener_loop(
        vm,
        &callbacks,
        &env_var_callbacks,
        &cyclic_tasks,
        &message_class,
        main_loop.as_ref(),
        endpoint,
        stats,
        stop_flag,
        callback_active,
        sink,
    );
    sink.set_status(listener_status);
    Ok(())
}

/// Error reporting sink shared by the script thread, the listener loop and the
/// UI / Control API status snapshots.
#[derive(Clone)]
pub(super) struct ErrorSink {
    script_name: String,
    import_path_hint: String,
    last_status: Arc<Mutex<String>>,
    state: Arc<Mutex<ScriptStatus>>,
    stats: Arc<SharedStats>,
}

impl ErrorSink {
    pub(super) fn new(
        script_name: impl Into<String>,
        import_path_hint: impl Into<String>,
        last_status: Arc<Mutex<String>>,
        state: Arc<Mutex<ScriptStatus>>,
        stats: Arc<SharedStats>,
    ) -> Self {
        Self {
            script_name: script_name.into(),
            import_path_hint: import_path_hint.into(),
            last_status,
            state,
            stats,
        }
    }

    /// Updates the legacy single-line status text of the script tab.
    pub(super) fn set_status(&self, message: impl Into<String>) {
        if let Ok(mut status) = self.last_status.lock() {
            *status = message.into();
        }
    }

    pub(super) fn set_state(&self, state: ScriptStatus) {
        if let Ok(mut current) = self.state.lock() {
            *current = state;
        }
    }

    /// Records a Python exception raised by the script, updates the legacy
    /// status text and logs the formatted traceback to the console panel.
    pub(super) fn report_python_error(
        &self,
        vm: &VirtualMachine,
        exc: &PyBaseExceptionRef,
    ) -> ScriptError {
        let mut error = py_exception_to_script_error(vm, exc);
        // Prefer the failing line inside the script itself over the innermost
        // frame, which may live in a standard-library or helper module.
        if let Some(line) = script_frame_line_number(vm, exc, &self.script_name) {
            error.line = Some(line);
        }
        if error.kind == ScriptErrorKind::ImportError && !self.import_path_hint.is_empty() {
            error.traceback.push_str(&format!(
                "\n\nImport help: .py helpers are searched in these sys.path folders: {}. \
                 C-extension packages (including numpy and cantools C backends) are not supported \
                 by the embedded VM; use can_utils or standard-library modules such as struct, \
                 json, math, and time.",
                self.import_path_hint
            ));
        }
        self.set_status(format_python_error(vm, exc, &self.import_path_hint));
        self.publish(error.clone());
        error
    }

    /// Records an already structured failure (syntax error, recovered panic...).
    pub(super) fn report_script_error(&self, error: ScriptError) {
        self.set_status(format!("Python Error:\n{}", error.traceback));
        self.publish(error);
    }

    fn publish(&self, error: ScriptError) {
        self.log_to_console(&error);
        self.set_state(ScriptStatus::Failed(error));
    }

    fn log_to_console(&self, error: &ScriptError) {
        self.stats.push_console_log(ConsoleLogEntry {
            timestamp_sec: self.stats.elapsed_sec(),
            kind: ConsoleLogKind::ScriptError,
            source: format!("Script: {}", self.script_name),
            message: format!("{}\n{}", error.summary(), error.traceback),
        });
    }
}

fn build_vm_settings(script_path: Option<&std::path::Path>) -> vm::Settings {
    let mut settings = vm::Settings::default();
    if let Some(parent) = script_path.and_then(|path| path.parent()) {
        if !parent.as_os_str().is_empty() {
            settings
                .path_list
                .push(parent.to_string_lossy().into_owned());
            let libs = parent.join("libs");
            if libs.is_dir() {
                settings.path_list.push(libs.to_string_lossy().into_owned());
            }
        }
    }
    settings.path_list.push(
        PathBuf::from("./scripts/libs")
            .to_string_lossy()
            .into_owned(),
    );
    settings
}

pub(super) fn format_python_error(
    vm: &VirtualMachine,
    exc: &PyBaseExceptionRef,
    import_paths: &str,
) -> String {
    let mut error = String::new();
    let _ = vm.write_exception(&mut error, exc);
    let mut message = format!("Python Error:\n{error}");
    if error.contains("ModuleNotFoundError") || error.contains("ImportError") {
        message.push_str(&format!(
            "\nImport help: .py helpers are searched in these sys.path folders: {}. \
             C-extension packages (including numpy and cantools C backends) are not supported \
             by the embedded VM; use can_utils or standard-library modules such as struct, \
             json, math, and time.",
            import_paths
        ));
    }
    message
}

fn register_can_globals(
    vm: &VirtualMachine,
    scope: &Scope,
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    endpoint: &ScriptEndpoint,
    stats: &Arc<SharedStats>,
    stop_flag: &Arc<AtomicBool>,
    callback_active: &Arc<AtomicBool>,
    script_ctrl: Arc<Mutex<ScriptController>>,
) {
    let make_sender = |channel: u8, is_fd: bool| {
        let endpoint = endpoint.clone();
        let cancel = Arc::clone(stop_flag);
        let callback_active = Arc::clone(callback_active);
        move |id: u32, data_list: PyListRef, vm: &VirtualMachine| -> vm::PyResult<()> {
            ensure_tx_allowed(&callback_active, &cancel, vm)?;
            let mut payload = Vec::with_capacity(64);
            for item in data_list.borrow_vec().iter() {
                let val: u8 = item.clone().try_into_value(vm)?;
                payload.push(val);
                if payload.len() >= 64 {
                    break;
                }
            }
            endpoint
                .send_can(channel, id, is_fd, payload)
                .map_err(|error| vm.new_runtime_error(error))
        }
    };

    let make_lin_sender = |channel: u8| {
        let tx = cmd_tx.clone();
        let cancel = Arc::clone(stop_flag);
        let callback_active = Arc::clone(callback_active);
        move |id: u32, data_list: PyListRef, vm: &VirtualMachine| -> vm::PyResult<()> {
            ensure_tx_allowed(&callback_active, &cancel, vm)?;
            let mut payload = Vec::with_capacity(8);
            for item in data_list.borrow_vec().iter() {
                let val: u8 = item.clone().try_into_value(vm)?;
                payload.push(val);
                if payload.len() >= 8 {
                    break;
                }
            }
            let _ = tx.send(WorkerCommand::SendLinFrame {
                channel,
                frame_id: (id as u8) & 0x3F,
                length: payload.len() as u8,
                checksum_type: crate::state::LinChecksumType::Enhanced,
                data: payload,
            });
            Ok(())
        }
    };

    for (name, ch) in [("send_lin1", 1u8), ("send_lin2", 2u8)] {
        scope
            .globals
            .set_item(name, vm.new_function(name, make_lin_sender(ch)).into(), vm)
            .unwrap();
    }

    for name in ["set_lin_signal1", "set_lin_signal2"] {
        let stats = Arc::clone(stats);
        let cancel = Arc::clone(stop_flag);
        let callback_active = Arc::clone(callback_active);
        let f =
            move |id: u32, signal: String, value: f64, vm: &VirtualMachine| -> vm::PyResult<()> {
                ensure_tx_allowed(&callback_active, &cancel, vm)?;
                let mut overrides = stats
                    .lin_signal_overrides
                    .lock()
                    .map_err(|_| vm.new_runtime_error("lock poisoned".to_string()))?;
                overrides
                    .entry((id as u8) & 0x3F)
                    .or_default()
                    .insert(signal, value);
                Ok(())
            };
        scope
            .globals
            .set_item(name, vm.new_function(name, f).into(), vm)
            .unwrap();
    }

    for (name, ch, start) in [
        ("start_lin_schedule1", 1u8, true),
        ("stop_lin_schedule1", 1u8, false),
        ("start_lin_schedule2", 2u8, true),
        ("stop_lin_schedule2", 2u8, false),
    ] {
        let stats = Arc::clone(stats);
        let cancel = Arc::clone(stop_flag);
        let callback_active = Arc::clone(callback_active);
        let f = move |vm: &VirtualMachine| -> vm::PyResult<()> {
            ensure_tx_allowed(&callback_active, &cancel, vm)?;
            if let Ok(mut modes) = stats.lin_modes.lock() {
                modes[(ch - 1) as usize] = if start {
                    crate::state::LinMode::Master
                } else {
                    crate::state::LinMode::Monitor
                };
            }
            Ok(())
        };
        scope
            .globals
            .set_item(name, vm.new_function(name, f).into(), vm)
            .unwrap();
    }

    for (name, ch, fd) in [
        ("send_can1", 1, false),
        ("send_can2", 2, false),
        ("send_fd1", 1, true),
        ("send_fd2", 2, true),
    ] {
        scope
            .globals
            .set_item(name, vm.new_function(name, make_sender(ch, fd)).into(), vm)
            .unwrap();
    }

    let make_isotp_sender = |channel: u8, is_fd: bool| {
        let endpoint = endpoint.clone();
        let cancel = Arc::clone(stop_flag);
        let callback_active = Arc::clone(callback_active);
        move |tx_id: u32,
              rx_id: u32,
              data_list: PyListRef,
              vm: &VirtualMachine|
              -> vm::PyResult<()> {
            ensure_tx_allowed(&callback_active, &cancel, vm)?;
            let payload = extract_byte_list(&data_list, vm)?;
            send_isotp_payload_endpoint(&endpoint, &cancel, channel, is_fd, tx_id, rx_id, &payload)
                .map_err(|err| vm.new_runtime_error(err))
        }
    };

    for (name, ch, fd) in [
        ("send_isotp1", 1, false),
        ("send_isotp2", 2, false),
        ("send_isotp_fd1", 1, true),
        ("send_isotp_fd2", 2, true),
    ] {
        scope
            .globals
            .set_item(
                name,
                vm.new_function(name, make_isotp_sender(ch, fd)).into(),
                vm,
            )
            .unwrap();
    }

    let make_isotp_requester = |channel: u8, is_fd: bool| {
        let endpoint = endpoint.clone();
        let cancel = Arc::clone(stop_flag);
        let callback_active = Arc::clone(callback_active);
        move |tx_id: u32,
              rx_id: u32,
              data_list: PyListRef,
              timeout_ms: OptionalArg<PyObjectRef>,
              vm: &VirtualMachine|
              -> vm::PyResult<Vec<u8>> {
            ensure_tx_allowed(&callback_active, &cancel, vm)?;
            let timeout = parse_optional_timeout_ms(timeout_ms, ISOTP_DEFAULT_RX_TIMEOUT_MS, vm)?;
            let payload = extract_byte_list(&data_list, vm)?;
            request_isotp_payload_endpoint(
                &endpoint,
                &cancel,
                channel,
                is_fd,
                tx_id,
                rx_id,
                &payload,
                Duration::from_secs_f64(timeout / 1000.0),
            )
            .map_err(|err| vm.new_runtime_error(err))
        }
    };

    for (name, ch, fd) in [
        ("request_isotp1", 1, false),
        ("request_isotp2", 2, false),
        ("request_isotp_fd1", 1, true),
        ("request_isotp_fd2", 2, true),
    ] {
        scope
            .globals
            .set_item(
                name,
                vm.new_function(name, make_isotp_requester(ch, fd)).into(),
                vm,
            )
            .unwrap();
    }

    // Environment variable built-ins: get_env / set_env.
    {
        let env_store = Arc::clone(&stats.env_vars);
        let get_env =
            move |name: String, vm: &VirtualMachine| -> vm::PyResult<Option<PyObjectRef>> {
                let guard = env_store
                    .lock()
                    .map_err(|_| vm.new_runtime_error("env store lock is poisoned".to_string()))?;
                match guard.get(&name) {
                    Some(var) => Ok(Some(env_var_to_pyobj(vm, &var.value)?)),
                    None => Ok(None),
                }
            };
        scope
            .globals
            .set_item("get_env", vm.new_function("get_env", get_env).into(), vm)
            .unwrap();

        let env_store = Arc::clone(&stats.env_vars);
        let env_stats = Arc::clone(stats);
        let set_env =
            move |name: String, value: PyObjectRef, vm: &VirtualMachine| -> vm::PyResult<()> {
                let value = env_var_type_from_pyobj(vm, &value)?;
                let mut guard = env_store
                    .lock()
                    .map_err(|_| vm.new_runtime_error("env store lock is poisoned".to_string()))?;
                let changed = if let Some(var) = guard.get_mut(&name) {
                    var.set_value_preserving_type(value)
                } else {
                    guard.insert(name.clone(), EnvVar::new(value.clone()));
                    true
                };
                drop(guard);
                if changed {
                    env_stats
                        .notify_env_var_changed(&name)
                        .map_err(|error| vm.new_runtime_error(error))?;
                }
                Ok(())
            };
        scope
            .globals
            .set_item("set_env", vm.new_function("set_env", set_env).into(), vm)
            .unwrap();
    }

    register_security_globals(vm, scope, cmd_tx, stats, Arc::clone(&script_ctrl));
}

/// Convert a Python object into an `EnvVarType`. The object's actual class
/// name is inspected (rather than coercing via `try_into_value`) so that a
/// Python `bool` maps to `Bool` and a Python `int` maps to `Int` — otherwise
/// `1` would ambiguously convert to both.
fn env_var_type_from_pyobj(vm: &VirtualMachine, obj: &PyObjectRef) -> vm::PyResult<EnvVarType> {
    let type_name = obj.class().name();
    match &*type_name {
        "bool" => Ok(EnvVarType::Bool(obj.clone().try_into_value::<bool>(vm)?)),
        "str" => Ok(EnvVarType::String(
            obj.clone().try_into_value::<String>(vm)?,
        )),
        "int" => Ok(EnvVarType::Int(obj.clone().try_into_value::<i64>(vm)?)),
        "float" => {
            let value = obj.clone().try_into_value::<f64>(vm)?;
            if !value.is_finite() {
                return Err(vm.new_value_error("Env Var Float values must be finite".to_string()));
            }
            Ok(EnvVarType::Float(value))
        }
        _ => Err(vm.new_type_error("env value must be bool, str, int, or float".to_string())),
    }
}

/// Convert an `EnvVarType` into a Python object.
pub(super) fn env_var_to_pyobj(vm: &VirtualMachine, val: &EnvVarType) -> vm::PyResult<PyObjectRef> {
    Ok(match val {
        EnvVarType::Float(f) => vm.ctx.new_float(*f).into(),
        EnvVarType::Int(i) => vm.ctx.new_int(*i).into(),
        EnvVarType::Bool(b) => vm.ctx.new_bool(*b).into(),
        EnvVarType::String(s) => vm.ctx.new_str(s.as_str()).into(),
    })
}

fn register_security_globals(
    vm: &VirtualMachine,
    scope: &Scope,
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &Arc<SharedStats>,
    script_ctrl: Arc<Mutex<ScriptController>>,
) {
    let cmd_tx = cmd_tx.clone();
    let stats = Arc::clone(stats);
    let script_ctrl = Arc::clone(&script_ctrl);

    register_locked_security_function(
        vm,
        scope,
        "uds_security_unlock1",
        make_unlock(1, &cmd_tx, &stats, Arc::clone(&script_ctrl)),
    );
    register_locked_security_function(
        vm,
        scope,
        "uds_security_unlock2",
        make_unlock(2, &cmd_tx, &stats, Arc::clone(&script_ctrl)),
    );
    register_locked_security_function5(
        vm,
        scope,
        "unlock_security",
        make_unlock_channel(&cmd_tx, &stats, Arc::clone(&script_ctrl)),
    );

    scope
        .globals
        .set_item(
            "compute_seed_key_dll",
            vm.new_function(
                "compute_seed_key_dll",
                move |dll_path: PyObjectRef,
                      seed: PyListRef,
                      level: u32,
                      variant: OptionalArg<PyObjectRef>,
                      options: OptionalArg<PyObjectRef>,
                      vm: &VirtualMachine|
                      -> PyResult<Vec<u8>> {
                    let dll_path = dll_path.str(vm)?.to_string();
                    let variant = match variant {
                        OptionalArg::Missing => String::new(),
                        OptionalArg::Present(obj) => obj.str(vm)?.to_string(),
                    };
                    let options = match options {
                        OptionalArg::Missing => None,
                        OptionalArg::Present(obj) if vm.is_none(&obj) => None,
                        OptionalArg::Present(obj) => Some(obj.str(vm)?.to_string()),
                    };
                    let req = KeyGenRequest {
                        seed: extract_byte_list(&seed, vm)?,
                        security_level: level,
                        variant,
                        options,
                        max_key_size: 64,
                    };
                    let provider = VectorDllProvider::new(PathBuf::from(dll_path))
                        .map_err(|e| vm.new_runtime_error(e.to_string()))?;
                    provider
                        .generate_key(&req)
                        .map_err(|e| vm.new_runtime_error(e.to_string()))
                },
            )
            .into(),
            vm,
        )
        .unwrap();
}

fn register_locked_security_function(
    vm: &VirtualMachine,
    scope: &Scope,
    name: &'static str,
    func: impl Fn(
            u32,
            OptionalArg<PyObjectRef>,
            OptionalArg<PyObjectRef>,
            &VirtualMachine,
        ) -> PyResult<Vec<u8>>
        + 'static,
) {
    scope
        .globals
        .set_item(name, vm.new_function(name, func).into(), vm)
        .unwrap();
}

fn register_locked_security_function5(
    vm: &VirtualMachine,
    scope: &Scope,
    name: &'static str,
    func: impl Fn(
            u8,
            u32,
            OptionalArg<PyObjectRef>,
            OptionalArg<PyObjectRef>,
            &VirtualMachine,
        ) -> PyResult<Vec<u8>>
        + 'static,
) {
    scope
        .globals
        .set_item(name, vm.new_function(name, func).into(), vm)
        .unwrap();
}

fn make_unlock(
    channel: u8,
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &Arc<SharedStats>,
    script_ctrl: Arc<Mutex<ScriptController>>,
) -> impl Fn(
    u32,
    OptionalArg<PyObjectRef>,
    OptionalArg<PyObjectRef>,
    &VirtualMachine,
) -> PyResult<Vec<u8>>
       + 'static {
    let cmd_tx = cmd_tx.clone();
    let stats = Arc::clone(stats);
    move |level: u32,
          dll_path: OptionalArg<PyObjectRef>,
          variant: OptionalArg<PyObjectRef>,
          vm: &VirtualMachine|
          -> PyResult<Vec<u8>> {
        let dll_path = match dll_path {
            OptionalArg::Missing => None,
            OptionalArg::Present(obj) if vm.is_none(&obj) => None,
            OptionalArg::Present(obj) => Some(obj.str(vm)?.to_string()),
        };
        let variant = match variant {
            OptionalArg::Missing => String::new(),
            OptionalArg::Present(obj) => obj.str(vm)?.to_string(),
        };
        run_unlock(
            channel,
            level,
            dll_path,
            variant,
            &cmd_tx,
            &stats,
            &script_ctrl,
            vm,
        )
    }
}

fn make_unlock_channel(
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &Arc<SharedStats>,
    script_ctrl: Arc<Mutex<ScriptController>>,
) -> impl Fn(
    u8,
    u32,
    OptionalArg<PyObjectRef>,
    OptionalArg<PyObjectRef>,
    &VirtualMachine,
) -> PyResult<Vec<u8>>
       + 'static {
    let cmd_tx = cmd_tx.clone();
    let stats = Arc::clone(stats);
    move |channel: u8,
          level: u32,
          dll_path: OptionalArg<PyObjectRef>,
          variant: OptionalArg<PyObjectRef>,
          vm: &VirtualMachine|
          -> PyResult<Vec<u8>> {
        let dll_path = match dll_path {
            OptionalArg::Missing => None,
            OptionalArg::Present(obj) if vm.is_none(&obj) => None,
            OptionalArg::Present(obj) => Some(obj.str(vm)?.to_string()),
        };
        let variant = match variant {
            OptionalArg::Missing => String::new(),
            OptionalArg::Present(obj) => obj.str(vm)?.to_string(),
        };
        run_unlock(
            channel,
            level,
            dll_path,
            variant,
            &cmd_tx,
            &stats,
            &script_ctrl,
            vm,
        )
    }
}

fn run_unlock(
    channel: u8,
    level: u32,
    dll_path: Option<String>,
    variant: String,
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &Arc<SharedStats>,
    script_ctrl: &Arc<Mutex<ScriptController>>,
    vm: &VirtualMachine,
) -> PyResult<Vec<u8>> {
    let result = (|| -> Result<Vec<u8>, String> {
        let diag = stats
            .diagnostics
            .lock()
            .map_err(|_| "diagnostics state lock is poisoned".to_string())?;
        let channel_state = diag
            .channel_state(channel)
            .ok_or_else(|| format!("no diagnostics state for channel {channel}"))?;
        let is_fd = channel_state.is_fd;
        let (tx_id, _is_extended) = channel_state.outgoing_request_target();
        let rx_id = channel_state.resp_id;
        drop(diag);

        let provider: Box<dyn SeedKeyProvider> = match &dll_path {
            Some(path) => {
                Box::new(VectorDllProvider::new(PathBuf::from(path)).map_err(|e| e.to_string())?)
            }
            None => Box::new(PythonProvider::new(Arc::clone(script_ctrl))),
        };

        let cancel = AtomicBool::new(false);
        let (msg_tx, msg_rx) = std_mpsc::sync_channel(512);
        let (_sub_id, _dropped) = stats.subscribe_script_messages(msg_tx)?;

        let mut send = |pdu: &[u8]| -> Result<(), SecurityError> {
            send_uds_payload(
                cmd_tx,
                stats,
                &cancel,
                channel,
                is_fd,
                tx_id,
                rx_id,
                Some(&msg_rx),
                pdu,
            )
            .map_err(|e| SecurityError::Transport(e))
        };
        let mut recv = |timeout: Duration| -> Result<Vec<u8>, SecurityError> {
            receive_uds_payload(
                cmd_tx, stats, &cancel, channel, is_fd, tx_id, rx_id, &msg_rx, timeout,
            )
            .map_err(|e| SecurityError::Transport(e))
        };

        let outcome = perform_security_access(
            provider.as_ref(),
            level,
            &variant,
            None,
            &mut send,
            &mut recv,
            Duration::from_secs(10),
        )
        .map_err(|e| e.to_string())?;

        match outcome {
            SecurityAccessOutcome::Unlocked { key, .. } => Ok(key),
            SecurityAccessOutcome::AlreadyUnlocked { .. } => Ok(Vec::new()),
        }
    })();

    result.map_err(|e| vm.new_runtime_error(e))
}

fn register_print_global(
    vm: &VirtualMachine,
    scope: &vm::scope::Scope,
    script_name: &str,
    stats: &Arc<SharedStats>,
) {
    let stats = Arc::clone(stats);
    let source = script_name.to_string();
    let print_fn = vm.new_function(
        "print",
        move |args: vm::function::FuncArgs, vm: &VirtualMachine| -> vm::PyResult<()> {
            let sep = match args.kwargs.get("sep") {
                Some(val) if !vm.is_none(val) => val.str(vm)?.to_string(),
                _ => " ".to_string(),
            };
            let mut parts = Vec::with_capacity(args.args.len());
            for arg in args.args {
                parts.push(arg.str(vm)?.to_string());
            }
            stats.push_console_log(ConsoleLogEntry {
                timestamp_sec: stats.elapsed_sec(),
                kind: ConsoleLogKind::ScriptPrint,
                source: source.clone(),
                message: parts.join(&sep),
            });
            Ok(())
        },
    );
    let print_obj: PyObjectRef = print_fn.into();
    let _ = vm.builtins.set_attr("print", print_obj.clone(), vm);
    let _ = scope.globals.set_item("print", print_obj, vm);
}

fn register_sleep_global(
    vm: &VirtualMachine,
    scope: &vm::scope::Scope,
    stop_flag: &Arc<AtomicBool>,
    endpoint: &ScriptEndpoint,
) {
    let sleep_cancel = Arc::clone(stop_flag);
    let sleep_endpoint = endpoint.clone();
    let sleep_fn = move |ms: u64, vm: &VirtualMachine| -> vm::PyResult<()> {
        let mut remaining = ms;
        while remaining > 0 {
            if sleep_cancel.load(Ordering::Relaxed) {
                return Err(vm.new_runtime_error("Script stopped by user".to_string()));
            }
            if sleep_endpoint.is_closed() {
                return Err(vm.new_runtime_error("Script endpoint is closed".to_string()));
            }
            let step = remaining.min(10);
            thread::sleep(Duration::from_millis(step));
            remaining -= step;
        }
        Ok(())
    };
    scope
        .globals
        .set_item("sleep_ms", vm.new_function("sleep_ms", sleep_fn).into(), vm)
        .unwrap();
}

fn ensure_tx_allowed(
    callback_active: &AtomicBool,
    cancel: &AtomicBool,
    vm: &VirtualMachine,
) -> vm::PyResult<()> {
    if callback_active.load(Ordering::Relaxed) {
        return Err(vm.new_runtime_error(
            "CAN transmission is disabled inside on_message handlers".to_string(),
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(vm.new_runtime_error("Script stopped by user".to_string()));
    }
    Ok(())
}

pub(super) fn extract_byte_list(
    data_list: &PyListRef,
    vm: &VirtualMachine,
) -> vm::PyResult<Vec<u8>> {
    let mut payload = Vec::with_capacity(data_list.borrow_vec().len());
    for item in data_list.borrow_vec().iter() {
        let val: u8 = item.clone().try_into_value(vm)?;
        payload.push(val);
    }
    Ok(payload)
}

fn parse_optional_timeout_ms(
    timeout_ms: OptionalArg<PyObjectRef>,
    default_ms: f64,
    vm: &VirtualMachine,
) -> vm::PyResult<f64> {
    match timeout_ms {
        OptionalArg::Missing => Ok(default_ms),
        OptionalArg::Present(obj) => {
            if vm.is_none(&obj) {
                return Ok(default_ms);
            }
            parse_wait_timeout_ms(obj, vm)
                .ok_or_else(|| vm.new_value_error("timeout_ms must be >= 0".to_string()))
        }
    }
}

pub struct ScriptController {
    pub scripts: Vec<ScriptEntry>,
    pub active_idx: usize,
    pub next_untitled_idx: usize,
    pub show_window: bool,
    pub show_help_window: bool,
}

impl Default for ScriptController {
    fn default() -> Self {
        Self {
            scripts: vec![ScriptEntry::new(
                "gateway_test.py",
                None,
                DEFAULT_SCRIPT_CODE,
            )],
            active_idx: 0,
            next_untitled_idx: 1,
            show_window: false,
            show_help_window: false,
        }
    }
}

impl ScriptController {
    pub fn active_script(&self) -> Option<&ScriptEntry> {
        self.scripts.get(self.active_idx)
    }

    pub fn active_script_mut(&mut self) -> Option<&mut ScriptEntry> {
        self.scripts.get_mut(self.active_idx)
    }

    pub fn any_running(&self) -> bool {
        self.scripts
            .iter()
            .any(|s| s.is_running.load(Ordering::Relaxed))
    }

    pub fn add_new_script(&mut self) -> usize {
        let name = format!("script_{}.py", self.next_untitled_idx);
        self.next_untitled_idx += 1;
        self.scripts
            .push(ScriptEntry::new(name, None, "# New CAN Python Script\n"));
        self.active_idx = self.scripts.len() - 1;
        self.active_idx
    }

    pub fn add_or_reload_script(&mut self, path: PathBuf, code: String) -> usize {
        if let Some(existing_idx) = self
            .scripts
            .iter()
            .position(|s| s.path.as_ref() == Some(&path))
        {
            self.scripts[existing_idx].code = code;
            self.active_idx = existing_idx;
            return existing_idx;
        }

        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("script.py")
            .to_string();

        self.scripts.push(ScriptEntry::new(name, Some(path), code));
        self.active_idx = self.scripts.len() - 1;
        self.active_idx
    }

    pub fn load_from_paths(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if let Ok(text) = fs::read_to_string(&path) {
                self.add_or_reload_script(path, text);
            }
        }
    }

    pub fn remove_script(&mut self, idx: usize) {
        if idx >= self.scripts.len() || self.scripts.len() <= 1 {
            return;
        }
        self.scripts[idx].stop();
        self.scripts.remove(idx);
        if self.active_idx >= self.scripts.len() {
            self.active_idx = self.scripts.len() - 1;
        } else if self.active_idx > idx {
            self.active_idx -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::CanMessage;
    use std::time::Instant;

    fn wait_for_status(script: &ScriptEntry, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if script.last_status.lock().unwrap().contains(expected) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let actual = script.last_status.lock().unwrap().clone();
        panic!("script status did not contain {expected:?}; current status: {actual}");
    }

    #[test]
    fn documented_virtual_ecu_and_test_client_exchange_isotp() {
        let ecu_code = include_str!("../../docs/scripts/07_virtual_ecu.py");
        let client_code = include_str!("../../docs/scripts/08_test_client.py");
        let service = crate::sim::service::SimulationService::new();
        service.start(true, true).unwrap();
        let stats = Arc::new(SharedStats::default());
        let scripts = Arc::new(Mutex::new(ScriptController::default()));
        let runner =
            SimulationScriptRunner::new(service.clone(), Arc::clone(&stats), Arc::clone(&scripts));

        let ecu_index = scripts.lock().unwrap().add_or_reload_script(
            std::path::PathBuf::from("07_virtual_ecu.py"),
            ecu_code.to_string(),
        );
        let ecu_started = {
            let scripts_guard = scripts.lock().unwrap();
            runner.start(&scripts_guard.scripts[ecu_index]).unwrap();
            true
        };
        assert!(ecu_started);
        let ecu_status = Arc::clone(&scripts.lock().unwrap().scripts[ecu_index].last_status);
        let ecu_running = Arc::clone(&scripts.lock().unwrap().scripts[ecu_index].is_running);
        while ecu_running.load(Ordering::Relaxed)
            && !ecu_status.lock().unwrap().contains("Listening")
        {
            thread::sleep(Duration::from_millis(5));
        }

        let client_index = scripts.lock().unwrap().add_or_reload_script(
            std::path::PathBuf::from("08_test_client.py"),
            client_code.to_string(),
        );
        {
            let scripts_guard = scripts.lock().unwrap();
            runner.start(&scripts_guard.scripts[client_index]).unwrap();
        }
        let client_status = Arc::clone(&scripts.lock().unwrap().scripts[client_index].last_status);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline
            && !client_status
                .lock()
                .unwrap()
                .contains("Finished successfully")
        {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            client_status
                .lock()
                .unwrap()
                .contains("Finished successfully"),
            "documented test client did not finish: {}",
            client_status.lock().unwrap()
        );

        scripts.lock().unwrap().scripts[ecu_index].stop();
        service.stop().unwrap();
    }

    #[test]
    fn can_send_globals_use_the_supplied_endpoint() {
        let service = crate::sim::service::SimulationService::new();
        service.start(true, true).unwrap();
        let sender = service.register_participant(4).unwrap();
        let receiver = service.register_participant(8).unwrap();
        let endpoint = ScriptEndpoint::simulation(sender.clone());

        let script = ScriptEntry::new(
            "endpoint_send.py",
            None,
            r#"
send_can1(0x123, [1, 2, 3])
send_fd2(0x18FF0001, [0xAA] * 64)
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start_with_endpoint(
            endpoint,
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        wait_for_status(&script, "Finished successfully");

        let classic = receiver
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(classic.frame.channel, 1);
        assert_eq!(classic.frame.id, 0x123);
        assert!(!classic.frame.is_fd);
        assert_eq!(classic.frame.data, vec![1, 2, 3]);

        let fd = receiver
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(fd.frame.channel, 2);
        assert_eq!(fd.frame.id, 0x18FF_0001);
        assert!(fd.frame.is_extended);
        assert!(fd.frame.is_fd);
        assert!(fd.frame.brs);
        assert_eq!(fd.frame.data.len(), 64);
        assert_eq!(
            sender.try_receive(),
            Err(crate::sim::service::SimServiceError::EndpointClosed),
            "the script endpoint is closed when its VM finishes"
        );
    }

    #[test]
    fn endpoint_send_errors_reach_python() {
        let service = crate::sim::service::SimulationService::new();
        service.start(true, true).unwrap();
        let sender = service.register_participant(4).unwrap();
        let endpoint = ScriptEndpoint::simulation(sender);

        let script = ScriptEntry::new(
            "endpoint_error.py",
            None,
            "send_can1(0x200, [0, 1, 2, 3, 4, 5, 6, 7, 8])",
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start_with_endpoint(
            endpoint,
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        wait_for_status(&script, "classic CAN payload cannot exceed 8 bytes");

        assert!(matches!(
            script.status(),
            ScriptStatus::Failed(error) if error.message.contains("classic CAN payload cannot exceed 8 bytes")
        ));
    }

    #[test]
    fn simulation_endpoint_delivers_listener_callbacks() {
        let service = crate::sim::service::SimulationService::new();
        service.start(true, true).unwrap();
        let frame_sender = service.register_participant(4).unwrap();
        let script_participant = service.register_participant(8).unwrap();
        let endpoint = ScriptEndpoint::simulation(script_participant.clone());

        let script = ScriptEntry::new(
            "sim_listener.py",
            None,
            r#"
import bus

@bus.on_message(0x321, channel=2)
def handle(message):
    if (message.id, message.dlc, message.channel) != (0x321, 2, 2):
        raise RuntimeError("callback fields mismatch")
    raise RuntimeError("listener received simulation frame")
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start_with_endpoint(
            endpoint,
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        wait_for_status(&script, "Listening for CAN messages");

        frame_sender
            .send(crate::sim::bus::SimFrame::classic(2, 0x321, [0xAA, 0xBB]))
            .unwrap();
        wait_for_status(&script, "listener received simulation frame");
        script.stop();

        let deadline = Instant::now() + Duration::from_secs(3);
        while script.is_running.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!script.is_running.load(Ordering::Relaxed));
    }

    #[test]
    fn simulation_endpoint_wait_matches_and_cancels_on_session_stop() {
        let service = crate::sim::service::SimulationService::new();
        service.start(true, true).unwrap();
        let frame_sender = service.register_participant(4).unwrap();
        let script_participant = service.register_participant(8).unwrap();
        let endpoint = ScriptEndpoint::simulation(script_participant.clone());

        let script = ScriptEntry::new(
            "sim_wait.py",
            None,
            r#"
import bus

@bus.wait_for_message(0x654, 1000, channel=2)
def matched(status):
    if status != 1:
        raise RuntimeError(f"wait returned {status}")
    raise RuntimeError("simulation wait matched")
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start_with_endpoint(
            endpoint,
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        script_participant.wait_until_receiving_for_tests();
        frame_sender
            .send(crate::sim::bus::SimFrame::classic(2, 0x654, [1, 2, 3]))
            .unwrap();
        wait_for_status(&script, "simulation wait matched");

        let stopped_wait = ScriptEntry::new(
            "sim_wait_cancel.py",
            None,
            r#"
import bus

@bus.wait_for_message(0x777, 30000)
def cancelled(status):
    raise RuntimeError(f"cancelled wait returned {status}")
"#,
        );
        let cancel_participant = service.register_participant(8).unwrap();
        let cancel_endpoint = ScriptEndpoint::simulation(cancel_participant.clone());
        let (cancel_tx, _cancel_rx) = mpsc::unbounded_channel();
        stopped_wait.start_with_endpoint(
            cancel_endpoint,
            cancel_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        cancel_participant.wait_until_receiving_for_tests();
        service.stop().unwrap();
        wait_for_status(&stopped_wait, "cancelled wait returned -1");
    }

    #[test]
    fn script_isotp_worker_endpoint_uses_worker_commands_and_reports_queue_errors() {
        let script = ScriptEntry::new(
            "worker_isotp.py",
            None,
            "send_isotp1(0x7E0, 0x7E8, [0x3E, 0x00])",
        );
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        wait_for_status(&script, "Finished successfully");

        let deadline = Instant::now() + Duration::from_secs(1);
        let command = loop {
            match cmd_rx.try_recv() {
                Ok(command) => break command,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                Err(error) => panic!("expected SendCustomFrame: {error}"),
            }
        };
        match command {
            WorkerCommand::SendCustomFrame {
                channel,
                id,
                is_extended,
                is_fd,
                brs,
                data,
            } => {
                assert_eq!(channel, 1);
                assert_eq!(id, 0x7E0);
                assert!(!is_extended);
                assert!(!is_fd);
                assert!(brs);
                assert_eq!(data, vec![0x02, 0x3E, 0x00, 0, 0, 0, 0, 0]);
            }
            _ => panic!("expected SendCustomFrame"),
        }

        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        drop(cmd_rx);
        let failed = ScriptEntry::new(
            "worker_isotp_closed.py",
            None,
            "send_isotp1(0x7E0, 0x7E8, [0x3E, 0x00])",
        );
        failed.start(
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        wait_for_status(&failed, "Failed to queue CAN frame");
    }

    #[test]
    fn simulation_endpoint_isotp_send_and_request_round_trip() {
        let service = crate::sim::service::SimulationService::new();
        service.start(true, true).unwrap();
        let script_participant = service.register_participant(8).unwrap();
        let ecu = service.register_participant(16).unwrap();
        let endpoint = ScriptEndpoint::simulation(script_participant);

        let script = ScriptEntry::new(
            "sim_isotp_request.py",
            None,
            r#"
response = request_isotp1(0x7E0, 0x7E8, [0x22, 0xF1, 0x90], 1000)
assert list(response) == [0x62, 0xF1, 0x90], response
send_isotp_fd2(0x18FF0001, 0x18FF0002, [0xAA] * 20)
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start_with_endpoint(
            endpoint,
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        let request = ecu
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(request.frame.channel, 1);
        assert_eq!(request.frame.id, 0x7E0);
        assert!(!request.frame.is_fd);
        assert_eq!(request.frame.data, vec![0x03, 0x22, 0xF1, 0x90, 0, 0, 0, 0]);

        ecu.send(crate::sim::bus::SimFrame::classic(
            1,
            0x7E8,
            vec![0x03, 0x62, 0xF1, 0x90, 0, 0, 0, 0],
        ))
        .unwrap();
        wait_for_status(&script, "Finished successfully");

        let fd = ecu
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(fd.frame.channel, 2);
        assert_eq!(fd.frame.id, 0x18FF_0001);
        assert!(fd.frame.is_extended);
        assert!(fd.frame.is_fd);
        assert!(fd.frame.brs);
        assert_eq!(&fd.frame.data[..2], &[0x00, 0x14]);
        assert_eq!(fd.frame.data.len(), 24);
    }

    #[test]
    fn simulation_endpoint_isotp_multiframe_flow_control_round_trip() {
        let service = crate::sim::service::SimulationService::new();
        service.start(true, true).unwrap();
        let script_participant = service.register_participant(8).unwrap();
        let ecu = service.register_participant(16).unwrap();
        let endpoint = ScriptEndpoint::simulation(script_participant);

        let script = ScriptEntry::new(
            "sim_isotp_multiframe.py",
            None,
            r#"
request = [0x2E, 0xF1, 0x90] + [0x11] * 15
response = request_isotp1(0x7E0, 0x7E8, request, 1000)
assert list(response) == [0x62, 0xF1, 0x90] + [0x22] * 17, response
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start_with_endpoint(
            endpoint,
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        let first = ecu
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(first.frame.id, 0x7E0);
        assert_eq!(
            &first.frame.data[..8],
            &[0x10, 0x12, 0x2E, 0xF1, 0x90, 0x11, 0x11, 0x11]
        );

        ecu.send(crate::sim::bus::SimFrame::classic(
            1,
            0x7E8,
            vec![0x30, 0x00, 0x00, 0, 0, 0, 0, 0],
        ))
        .unwrap();
        let cf1 = ecu
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(
            &cf1.frame.data[..8],
            &[0x21, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11]
        );
        let cf2 = ecu
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(
            &cf2.frame.data[..8],
            &[0x22, 0x11, 0x11, 0x11, 0x11, 0x11, 0, 0]
        );

        ecu.send(crate::sim::bus::SimFrame::classic(
            1,
            0x7E8,
            vec![0x10, 0x14, 0x62, 0xF1, 0x90, 0x22, 0x22, 0x22],
        ))
        .unwrap();
        let fc = ecu
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(fc.frame.id, 0x7E0);
        assert_eq!(fc.frame.data, vec![0x30, 0x00, 0x00, 0, 0, 0, 0, 0]);

        ecu.send(crate::sim::bus::SimFrame::classic(
            1,
            0x7E8,
            vec![0x21, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22],
        ))
        .unwrap();
        ecu.send(crate::sim::bus::SimFrame::classic(
            1,
            0x7E8,
            vec![0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22],
        ))
        .unwrap();
        wait_for_status(&script, "Finished successfully");
    }

    #[test]
    fn simulation_endpoint_isotp_errors_and_cancellation_reach_python() {
        let disabled_service = crate::sim::service::SimulationService::new();
        disabled_service.start(false, true).unwrap();
        let disabled_endpoint =
            ScriptEndpoint::simulation(disabled_service.register_participant(8).unwrap());
        let disabled_script = ScriptEntry::new(
            "sim_isotp_disabled.py",
            None,
            "send_isotp1(0x7E0, 0x7E8, [0x3E, 0x00])",
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        disabled_script.start_with_endpoint(
            disabled_endpoint,
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        wait_for_status(&disabled_script, "simulation channel 1 is disabled");

        let service = crate::sim::service::SimulationService::new();
        service.start(true, true).unwrap();
        let timeout_endpoint = ScriptEndpoint::simulation(service.register_participant(8).unwrap());
        let timeout_script = ScriptEntry::new(
            "sim_isotp_timeout.py",
            None,
            "request_isotp1(0x7E0, 0x7E8, [0x3E, 0x00], 30)",
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        timeout_script.start_with_endpoint(
            timeout_endpoint,
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        wait_for_status(&timeout_script, "ISO-TP response timeout");
        assert!(matches!(
            timeout_script.status(),
            ScriptStatus::Failed(error) if error.message.contains("ISO-TP response timeout")
        ));

        let cancel_participant = service.register_participant(8).unwrap();
        let cancel_endpoint = ScriptEndpoint::simulation(cancel_participant.clone());
        let cancel_script = ScriptEntry::new(
            "sim_isotp_cancel.py",
            None,
            "request_isotp1(0x7E0, 0x7E8, [0x3E, 0x00], 30000)",
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        cancel_script.start_with_endpoint(
            cancel_endpoint,
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        cancel_participant.wait_until_receiving_for_tests();
        cancel_script.stop();
        wait_for_status(&cancel_script, "Script stopped by user");
    }

    #[test]
    fn imports_stdlib_and_can_utils() {
        let script = ScriptEntry::new(
            "stdlib_test.py",
            None,
            r#"
import json
import struct
import can_utils

value = {"id": 0x123, "data": [0x12, 0x34]}
assert json.loads(json.dumps(value)) == value
assert struct.unpack("<H", struct.pack("<H", 0x1234))[0] == 0x1234
assert can_utils.crc8([0x01]) == 0x07
assert can_utils.crc16(b"123456789") == 0x29B1
assert can_utils.crc32(b"123456789") == 0xCBF43926
assert can_utils.pack_u16(0x1234, "little") == b"\x34\x12"
assert can_utils.unpack_u16(b"\x34\x12", "little") == 0x1234
assert can_utils.pack_u32(0x12345678, "big") == b"\x12\x34\x56\x78"
assert can_utils.unpack_u32(b"\x12\x34\x56\x78", "big") == 0x12345678
"#,
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        wait_for_status(&script, "Finished successfully");
    }

    #[test]
    fn imports_helper_from_script_directory() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "pcan_script_import_{}_{}",
            std::process::id(),
            unique
        ));
        fs::create_dir(&directory).unwrap();
        let helper_path = directory.join("local_helper.py");
        let script_path = directory.join("main.py");
        fs::write(&helper_path, "VALUE = 42\n").unwrap();
        let code = "import local_helper\nassert local_helper.VALUE == 42\n";
        fs::write(&script_path, code).unwrap();

        let script = ScriptEntry::new("main.py", Some(script_path.clone()), code);
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        wait_for_status(&script, "Finished successfully");

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn missing_import_error_explains_search_paths_and_extension_limits() {
        let script = ScriptEntry::new(
            "missing_import.py",
            Some(PathBuf::from("script_folder/missing_import.py")),
            "import unavailable_helper\n",
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        wait_for_status(&script, "Import help:");
        let status = script.last_status.lock().unwrap().clone();
        assert!(status.contains("script_folder"));
        assert!(status.contains("./scripts/libs"));
        assert!(status.contains("C-extension packages"));
        assert!(status.contains("can_utils"));
    }

    #[test]
    fn message_byte_helper_returns_indexed_payload_byte() {
        let script = ScriptEntry::new(
            "message_byte.py",
            None,
            r#"
import bus

@bus.on_message(0x123)
def handle_message(message):
    if message.byte(1) != 0xAB:
        raise RuntimeError("message.byte returned the wrong value")
    raise RuntimeError("message.byte verified")
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        wait_for_status(&script, "Listening for CAN messages");
        stats
            .publish_script_message(CanMessage {
                id: 0x123,
                dlc: 2,
                data: vec![0x11, 0xAB],
                channel: 1,
            })
            .unwrap();
        wait_for_status(&script, "message.byte verified");
        script.stop();

        let deadline = Instant::now() + Duration::from_secs(3);
        while script.is_running.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!script.is_running.load(Ordering::Relaxed));
    }

    #[test]
    fn message_handler_receives_structured_frame_and_cannot_transmit() {
        let script = ScriptEntry::new(
            "message_handler.py",
            None,
            r#"
import bus

@bus.on_message(0x100, channel=2)
def handle_message(message):
    if (message.id, message.dlc, message.data, message.channel) != (0x100, 2, [0x12, 0x34], 2):
        raise RuntimeError("message fields mismatch")
    send_can1(message.id, [0x00])

@bus.on_message("*", channel=1)
def handle_any_message(message):
    if message.id == 0x101:
        raise RuntimeError("wildcard matched")
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        wait_for_status(&script, "Listening for CAN messages");
        stats
            .publish_script_message(CanMessage {
                id: 0x100,
                dlc: 2,
                data: vec![0x12, 0x34],
                channel: 2,
            })
            .unwrap();
        wait_for_status(
            &script,
            "CAN transmission is disabled inside on_message handlers",
        );

        assert!(cmd_rx.try_recv().is_err());
        stats
            .publish_script_message(CanMessage {
                id: 0x101,
                dlc: 1,
                data: vec![0xAA],
                channel: 1,
            })
            .unwrap();
        wait_for_status(&script, "wildcard matched");
        script.stop();

        let deadline = Instant::now() + Duration::from_secs(3);
        while script.is_running.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!script.is_running.load(Ordering::Relaxed));
    }

    #[test]
    fn supports_multiple_scripts_add_reload_and_remove() {
        let mut ctrl = ScriptController::default();
        assert_eq!(ctrl.scripts.len(), 1);

        let idx1 = ctrl.add_or_reload_script(PathBuf::from("/tmp/a.py"), "sleep_ms(10)".into());
        let idx2 = ctrl.add_or_reload_script(PathBuf::from("/tmp/b.py"), "sleep_ms(20)".into());
        assert_eq!(ctrl.scripts.len(), 3);
        assert_eq!(idx1, 1);
        assert_eq!(idx2, 2);
        assert_eq!(ctrl.active_idx, 2);

        // Reloading an existing path updates it in place instead of duplicating
        let reload_idx =
            ctrl.add_or_reload_script(PathBuf::from("/tmp/a.py"), "sleep_ms(99)".into());
        assert_eq!(reload_idx, 1);
        assert_eq!(ctrl.scripts.len(), 3);
        assert_eq!(ctrl.scripts[1].code, "sleep_ms(99)");

        // Removing an entry keeps active_idx valid
        ctrl.remove_script(0);
        assert_eq!(ctrl.scripts.len(), 2);
        assert_eq!(ctrl.active_idx, 0);
    }

    #[test]
    fn wait_for_message_decorator_returns_one_when_received() {
        let script = ScriptEntry::new(
            "wait_ok.py",
            None,
            r#"
import bus

@bus.wait_for_message(0x321, 1000, channel=1)
def on_wait(result):
    assert result == 1

assert on_wait == 1
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        let publisher_stats = Arc::clone(&stats);
        let stop_pub = Arc::new(AtomicBool::new(false));
        let stop_pub_thread = Arc::clone(&stop_pub);
        thread::spawn(move || {
            while !stop_pub_thread.load(Ordering::Relaxed) {
                let _ = publisher_stats.publish_script_message(CanMessage {
                    id: 0x321,
                    dlc: 2,
                    data: vec![0xAA, 0xBB],
                    channel: 1,
                });
                thread::sleep(Duration::from_millis(20));
            }
        });

        wait_for_status(&script, "Finished successfully");
        stop_pub.store(true, Ordering::Relaxed);
    }

    #[test]
    fn wait_for_message_decorator_returns_minus_one_on_timeout_or_error() {
        let script = ScriptEntry::new(
            "wait_timeout_and_error.py",
            None,
            r#"
import bus

@bus.wait_for_message(0x456, 30)
def on_timeout(result):
    assert result == -1

assert on_timeout == -1

@bus.wait_for_message(-5, 100)
def on_invalid_id(result):
    assert result == -1

assert on_invalid_id == -1
"#,
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        wait_for_status(&script, "Finished successfully");
    }

    #[test]
    fn print_command_records_output_in_console_logs() {
        let script = ScriptEntry::new(
            "print_test.py",
            None,
            r#"
print("hello", 123, sep="-")
print("line two")
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        wait_for_status(&script, "Finished successfully");
        let logs = stats.console_logs.lock().unwrap();
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].kind, ConsoleLogKind::ScriptPrint);
        assert_eq!(logs[0].source, "print_test.py");
        assert_eq!(logs[0].message, "hello-123");
        assert_eq!(logs[1].message, "line two");
    }

    #[test]
    fn cyclic_can_and_fd_decorators_transmit_and_update_payloads() {
        let script = ScriptEntry::new(
            "cyclic_test.py",
            None,
            r#"
@send_can_cyclic(1, 0x123, [0x01, 0x02], interval_ms=15)
def tx_classic(data):
    return [(data[0] + 1) & 0xFF, data[1]]

@send_can_fd_cyclic(2, 0x18DAF110, [0xAA] * 12, interval_ms=15)
def tx_fd():
    pass
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        wait_for_status(&script, "Running cyclic TX (2 task(s))");

        let mut classic_frames = Vec::new();
        let mut fd_frames = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while (classic_frames.len() < 2 || fd_frames.is_empty()) && Instant::now() < deadline {
            match cmd_rx.try_recv() {
                Ok(WorkerCommand::SendCustomFrame {
                    channel,
                    id,
                    is_extended,
                    is_fd,
                    brs,
                    data,
                }) => {
                    if is_fd {
                        fd_frames.push((channel, id, is_extended, brs, data));
                    } else {
                        classic_frames.push((channel, id, is_extended, brs, data));
                    }
                }
                Ok(_) => {}
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
        script.stop();

        let stop_deadline = Instant::now() + Duration::from_secs(2);
        while script.is_running.load(Ordering::Relaxed) && Instant::now() < stop_deadline {
            thread::sleep(Duration::from_millis(5));
        }

        assert!(classic_frames.len() >= 2);
        assert_eq!(
            classic_frames[0],
            (1, 0x123, false, false, vec![0x02, 0x02])
        );
        assert_eq!(
            classic_frames[1],
            (1, 0x123, false, false, vec![0x03, 0x02])
        );

        assert!(!fd_frames.is_empty());
        assert_eq!(fd_frames[0], (2, 0x18DAF110, true, true, vec![0xAA; 12]));
    }

    #[test]
    fn cyclic_can_decorator_rejects_oversized_classic_payload() {
        let script = ScriptEntry::new(
            "cyclic_err.py",
            None,
            r#"
@send_can_cyclic(1, 0x100, [0x00] * 9)
def bad():
    pass
"#,
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::new(SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        wait_for_status(&script, "exceeds maximum 8 bytes");
    }

    #[test]
    fn python_get_env_and_set_env_round_trip() {
        let stats = Arc::new(SharedStats::default());
        let script = ScriptEntry::new(
            "env_test.py",
            None,
            r#"
set_env("DoorOpen", 1)
assert get_env("DoorOpen") == 1
set_env("Enabled", True)
assert get_env("Enabled") is True
set_env("Name", "Panel1")
assert get_env("Name") == "Panel1"
set_env("Temp", 42.5)
assert get_env("Temp") == 42.5
assert get_env("Missing") is None
"#,
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        while script.is_running.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            !script.is_running.load(Ordering::Relaxed),
            "script did not finish"
        );

        let guard = stats.env_vars.lock().unwrap();
        assert_eq!(guard["DoorOpen"].value, EnvVarType::Int(1));
        assert_eq!(guard["Enabled"].value, EnvVarType::Bool(true));
        assert_eq!(
            guard["Name"].value,
            EnvVarType::String("Panel1".to_string())
        );
        assert_eq!(guard["Temp"].value, EnvVarType::Float(42.5));
        assert!(!guard.contains_key("Missing"));
    }

    #[test]
    fn env_var_decorator_receives_changes_and_python_writes_are_clamped() {
        let stats = Arc::new(SharedStats::default());
        let mut bounded = EnvVar::new(EnvVarType::Int(1));
        bounded.min_value = Some(crate::panel::EnvVarBound::Int(0));
        bounded.max_value = Some(crate::panel::EnvVarBound::Int(5));
        stats
            .env_vars
            .lock()
            .unwrap()
            .insert("bounded".to_string(), bounded);
        stats
            .env_vars
            .lock()
            .unwrap()
            .insert("trigger".to_string(), EnvVar::new(EnvVarType::Int(0)));

        let script = ScriptEntry::new(
            "env_listener.py",
            None,
            r#"
set_env("bounded", 99)
assert get_env("bounded") == 5

@bus.on_env_var("trigger")
def on_trigger(name, value):
    set_env("observed", value)

def main_loop():
    pass
"#,
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        let listening_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < listening_deadline {
            if script
                .last_status
                .lock()
                .is_ok_and(|status| status.contains("Listening"))
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            script.last_status.lock().unwrap().contains("Listening"),
            "Env Var listener did not start"
        );

        {
            let mut env_vars = stats.env_vars.lock().unwrap();
            env_vars.get_mut("trigger").unwrap().value = EnvVarType::Int(7);
        }
        stats.notify_env_var_changed("trigger").unwrap();

        let event_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < event_deadline {
            if stats.env_vars.lock().unwrap().contains_key("observed") {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        script.stop();
        let stop_deadline = Instant::now() + Duration::from_secs(2);
        while script.is_running.load(Ordering::Relaxed) && Instant::now() < stop_deadline {
            thread::sleep(Duration::from_millis(5));
        }

        let env_vars = stats.env_vars.lock().unwrap();
        assert_eq!(env_vars["bounded"].value, EnvVarType::Int(5));
        assert_eq!(env_vars["observed"].value, EnvVarType::Int(7));
    }

    fn wait_for_error(script: &ScriptEntry) -> ScriptError {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(error) = script.error() {
                return error;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "script did not report an error; state: {:?}, last_status: {:?}",
            script.status(),
            script.last_status.lock().map(|status| status.clone())
        );
    }

    fn wait_until_finished(script: &ScriptEntry) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while script.is_running.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            !script.is_running.load(Ordering::Relaxed),
            "script thread did not finish"
        );
    }

    #[test]
    fn syntax_error_fails_the_tab_without_spawning_a_vm_thread() {
        let stats = Arc::new(SharedStats::default());
        let script = ScriptEntry::new("syntax_error.py", None, "def foo(\n  pass");
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        let error = script
            .error()
            .expect("pre-flight compile check should fail synchronously");
        assert_eq!(error.kind, ScriptErrorKind::SyntaxError);
        assert_eq!(error.exc_type, "SyntaxError");
        assert!(error.line.is_some(), "missing line number: {error:?}");
        assert!(!error.message.is_empty());
        assert!(error.traceback.contains("SyntaxError"));
        assert!(!script.is_running.load(Ordering::Relaxed));
        assert!(matches!(script.status(), ScriptStatus::Failed(_)));

        let logs = stats.console_logs.lock().unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].kind, ConsoleLogKind::ScriptError);
        assert!(logs[0].source.contains("syntax_error.py"));
        assert!(logs[0].message.contains("SyntaxError"));
    }

    #[test]
    fn runtime_exception_is_reported_with_traceback() {
        let stats = Arc::new(SharedStats::default());
        let script = ScriptEntry::new("zero_division.py", None, "x = 1 / 0\n");
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        let error = wait_for_error(&script);
        assert_eq!(error.kind, ScriptErrorKind::RuntimeError);
        assert_eq!(error.exc_type, "ZeroDivisionError");
        assert!(!error.message.is_empty());
        assert!(!error.traceback.is_empty());
        assert!(error.traceback.contains("ZeroDivisionError"));
        assert_eq!(error.line, Some(1));

        wait_until_finished(&script);
        assert!(matches!(script.status(), ScriptStatus::Failed(_)));
        let logs = stats.console_logs.lock().unwrap();
        assert!(logs
            .iter()
            .any(|entry| entry.kind == ConsoleLogKind::ScriptError
                && entry.message.contains("ZeroDivisionError")));
    }

    #[test]
    fn runtime_error_inside_helper_module_points_at_the_script_call_site() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "pcan_script_error_frame_{}_{}",
            std::process::id(),
            unique
        ));
        fs::create_dir(&directory).unwrap();
        fs::write(
            directory.join("boom_helper.py"),
            "def explode():\n    return 1 / 0\n",
        )
        .unwrap();
        let script_path = directory.join("main.py");
        let code = "import boom_helper\n\nboom_helper.explode()\n";
        fs::write(&script_path, code).unwrap();

        let stats = Arc::new(SharedStats::default());
        let script = ScriptEntry::new("main.py", Some(script_path), code);
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        let error = wait_for_error(&script);
        assert_eq!(error.exc_type, "ZeroDivisionError");
        assert_eq!(
            error.line,
            Some(3),
            "expected the call site in the script, got {error:?}"
        );
        wait_until_finished(&script);

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn missing_module_import_is_reported_as_import_error() {
        let stats = Arc::new(SharedStats::default());
        let script = ScriptEntry::new("missing_module.py", None, "import nonexistent_xyz\n");
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        let error = wait_for_error(&script);
        assert_eq!(error.kind, ScriptErrorKind::ImportError);
        assert!(
            matches!(
                error.exc_type.as_str(),
                "ImportError" | "ModuleNotFoundError"
            ),
            "unexpected exception type: {}",
            error.exc_type
        );
        assert!(error.traceback.contains("Import help:"));
        wait_until_finished(&script);
    }

    #[test]
    fn callback_failure_marks_tab_failed_while_listener_keeps_running() {
        let stats = Arc::new(SharedStats::default());
        let script = ScriptEntry::new(
            "callback_error.py",
            None,
            r#"
import bus

@bus.on_message("*")
def handle(message):
    raise ValueError("bad payload")
"#,
        );
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );

        wait_for_status(&script, "Listening for CAN messages");
        stats
            .publish_script_message(CanMessage {
                id: 0x123,
                dlc: 1,
                data: vec![0x01],
                channel: 1,
            })
            .unwrap();

        let error = wait_for_error(&script);
        assert_eq!(error.kind, ScriptErrorKind::RuntimeError);
        assert_eq!(error.exc_type, "ValueError");
        assert!(error.message.contains("bad payload"));
        assert!(error.traceback.contains("ValueError"));
        assert_eq!(error.line, Some(6));
        // The listener (and the shared CAN worker) keep running.
        assert!(script.is_running.load(Ordering::Relaxed));
        assert!(stats
            .console_logs
            .lock()
            .unwrap()
            .iter()
            .any(|entry| entry.kind == ConsoleLogKind::ScriptError
                && entry.message.contains("bad payload")));

        script.stop();
        wait_until_finished(&script);
        assert!(
            matches!(script.status(), ScriptStatus::Failed(_)),
            "failure must survive stopping the script, got {:?}",
            script.status()
        );
    }
}
