use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc as std_mpsc, Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

use rustpython_vm as vm;
use tokio::sync::mpsc;
use vm::{
    builtins::PyListRef, function::OptionalArg, Interpreter, PyObjectRef, VirtualMachine,
};

use crate::state::{CanMessage, SharedStats, WorkerCommand};

const ISOTP_PAD_BYTE: u8 = 0x00;
const ISOTP_FC_TIMEOUT: Duration = Duration::from_millis(1000);
const ISOTP_DEFAULT_RX_TIMEOUT_MS: f64 = 1000.0;

#[derive(Clone, Copy)]
enum MessagePattern {
    Any,
    Id(u32),
}

#[derive(Clone, Copy)]
struct MessageFilter {
    pattern: MessagePattern,
    channel: Option<u8>,
}

impl MessageFilter {
    fn matches(self, message: &CanMessage) -> bool {
        let channel_ok = match self.channel {
            Some(expected_ch) => message.channel == expected_ch,
            None => true,
        };
        let id_ok = match self.pattern {
            MessagePattern::Any => true,
            MessagePattern::Id(expected_id) => message.id == expected_id,
        };
        channel_ok && id_ok
    }
}

#[vm::pymodule]
mod can_utils {
    use super::vm;
    use vm::VirtualMachine;

    #[pyfunction]
    fn crc8(data: Vec<u8>) -> u8 {
        let mut crc = 0u8;
        for byte in data {
            crc ^= byte;
            for _ in 0..8 {
                crc = if crc & 0x80 != 0 {
                    (crc << 1) ^ 0x07
                } else {
                    crc << 1
                };
            }
        }
        crc
    }

    #[pyfunction]
    fn crc16(data: Vec<u8>) -> u16 {
        let mut crc = 0xFFFFu16;
        for byte in data {
            crc ^= (byte as u16) << 8;
            for _ in 0..8 {
                crc = if crc & 0x8000 != 0 {
                    (crc << 1) ^ 0x1021
                } else {
                    crc << 1
                };
            }
        }
        crc
    }

    #[pyfunction]
    fn crc32(data: Vec<u8>) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for byte in data {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn is_little_endian(byteorder: &str, vm: &VirtualMachine) -> vm::PyResult<bool> {
        match byteorder {
            "little" => Ok(true),
            "big" => Ok(false),
            _ => Err(vm.new_value_error("byteorder must be either 'little' or 'big'".to_string())),
        }
    }

    #[pyfunction]
    fn pack_u16(value: u16, byteorder: String, vm: &VirtualMachine) -> vm::PyResult<Vec<u8>> {
        if is_little_endian(&byteorder, vm)? {
            Ok(value.to_le_bytes().to_vec())
        } else {
            Ok(value.to_be_bytes().to_vec())
        }
    }

    #[pyfunction]
    fn unpack_u16(data: Vec<u8>, byteorder: String, vm: &VirtualMachine) -> vm::PyResult<u16> {
        let bytes: [u8; 2] = data
            .try_into()
            .map_err(|_| vm.new_value_error("unpack_u16 requires exactly 2 bytes".to_string()))?;
        Ok(if is_little_endian(&byteorder, vm)? {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    #[pyfunction]
    fn pack_u32(value: u32, byteorder: String, vm: &VirtualMachine) -> vm::PyResult<Vec<u8>> {
        if is_little_endian(&byteorder, vm)? {
            Ok(value.to_le_bytes().to_vec())
        } else {
            Ok(value.to_be_bytes().to_vec())
        }
    }

    #[pyfunction]
    fn unpack_u32(data: Vec<u8>, byteorder: String, vm: &VirtualMachine) -> vm::PyResult<u32> {
        let bytes: [u8; 4] = data
            .try_into()
            .map_err(|_| vm.new_value_error("unpack_u32 requires exactly 4 bytes".to_string()))?;
        Ok(if is_little_endian(&byteorder, vm)? {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }
}

macro_rules! python_error_message {
    ($vm:expr, $exc:expr, $import_paths:expr) => {{
        let mut error = String::new();
        let _ = $vm.write_exception(&mut error, &$exc);
        let mut message = format!("Python Error:\n{error}");
        if error.contains("ModuleNotFoundError") || error.contains("ImportError") {
            message.push_str(&format!(
                "\nImport help: .py helpers are searched in these sys.path folders: {}. \
                 C-extension packages (including numpy and cantools C backends) are not supported \
                 by the embedded VM; use can_utils or standard-library modules such as struct, \
                 json, math, and time.",
                $import_paths
            ));
        }
        message
    }};
}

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
        }
    }

    pub fn start(&self, cmd_tx: mpsc::UnboundedSender<WorkerCommand>, stats: Arc<SharedStats>) {
        if self.is_running.load(Ordering::Relaxed) {
            return;
        }

        let script = self.code.clone();
        let script_name = self.name.clone();
        let is_running = Arc::clone(&self.is_running);
        let stop_flag = Arc::clone(&self.stop_flag);
        let status = Arc::clone(&self.last_status);
        let script_path = self.path.clone();
        let callback_active = Arc::new(AtomicBool::new(false));

        stop_flag.store(false, Ordering::Relaxed);
        is_running.store(true, Ordering::Relaxed);
        if let Ok(mut s) = status.lock() {
            *s = format!("Running {script_name}...");
        }

        thread::spawn(move || {
            let (message_tx, message_rx) = std_mpsc::sync_channel(1024);
            let mut settings = vm::Settings::default();
            if let Some(parent) = script_path.as_deref().and_then(|path| path.parent()) {
                if !parent.as_os_str().is_empty() {
                    settings
                        .path_list
                        .push(parent.to_string_lossy().into_owned());
                }
            }
            settings.path_list.push(
                PathBuf::from("./scripts/libs")
                    .to_string_lossy()
                    .into_owned(),
            );
            let import_path_hint = settings.path_list.join(", ");
            let interp = Interpreter::with_init(settings, |vm| {
                vm.add_native_modules(rustpython_stdlib::get_module_inits());
                vm.add_frozen(rustpython_pylib::FROZEN_STDLIB);
                vm.add_native_module("can_utils", Box::new(can_utils::make_module));
            });

            let result_msg = interp.enter(|vm| {
                let scope = vm.new_scope_with_builtins();
                let callbacks: Rc<RefCell<Vec<(MessageFilter, PyObjectRef)>>> =
                    Rc::new(RefCell::new(Vec::new()));
                let callback_active_for_bus = Arc::clone(&callback_active);

                let make_sender = |channel: u8, is_fd: bool| {
                    let tx = cmd_tx.clone();
                    let cancel = Arc::clone(&stop_flag);
                    let callback_active = Arc::clone(&callback_active);
                    move |id: u32, data_list: PyListRef, vm: &VirtualMachine| -> vm::PyResult<()> {
                        if callback_active.load(Ordering::Relaxed) {
                            return Err(vm.new_runtime_error(
                                "CAN transmission is disabled inside on_message handlers"
                                    .to_string(),
                            ));
                        }
                        if cancel.load(Ordering::Relaxed) {
                            return Err(vm.new_runtime_error("Script stopped by user".to_string()));
                        }
                        let mut payload = Vec::with_capacity(64);
                        for item in data_list.borrow_vec().iter() {
                            let val: u8 = item.clone().try_into_value(vm)?;
                            payload.push(val);
                            if payload.len() >= 64 {
                                break;
                            }
                        }
                        let _ = tx.send(WorkerCommand::SendCustomFrame {
                            channel,
                            id,
                            is_extended: id > 0x7FF,
                            is_fd,
                            data: payload,
                        });
                        Ok(())
                    }
                };

                scope
                    .globals
                    .set_item(
                        "send_can1",
                        vm.new_function("send_can1", make_sender(1, false)).into(),
                        vm,
                    )
                    .unwrap();
                scope
                    .globals
                    .set_item(
                        "send_can2",
                        vm.new_function("send_can2", make_sender(2, false)).into(),
                        vm,
                    )
                    .unwrap();
                scope
                    .globals
                    .set_item(
                        "send_fd1",
                        vm.new_function("send_fd1", make_sender(1, true)).into(),
                        vm,
                    )
                    .unwrap();
                scope
                    .globals
                    .set_item(
                        "send_fd2",
                        vm.new_function("send_fd2", make_sender(2, true)).into(),
                        vm,
                    )
                    .unwrap();

                let make_isotp_sender = |channel: u8, is_fd: bool| {
                    let tx = cmd_tx.clone();
                    let stats = Arc::clone(&stats);
                    let cancel = Arc::clone(&stop_flag);
                    let callback_active = Arc::clone(&callback_active);

                    move |tx_id: u32,
                          rx_id: u32,
                          data_list: PyListRef,
                          vm: &VirtualMachine|
                          -> vm::PyResult<()> {
                        if callback_active.load(Ordering::Relaxed) {
                            return Err(vm.new_runtime_error(
                                "CAN transmission is disabled inside on_message handlers"
                                    .to_string(),
                            ));
                        }
                        if cancel.load(Ordering::Relaxed) {
                            return Err(vm.new_runtime_error("Script stopped by user".to_string()));
                        }

                        let payload = extract_byte_list(&data_list, vm)?;
                        send_isotp_payload(
                            &tx, &stats, &cancel, channel, is_fd, tx_id, rx_id, &payload, None,
                        )
                        .map_err(|err| vm.new_runtime_error(err))
                    }
                };

                scope
                    .globals
                    .set_item(
                        "send_isotp1",
                        vm.new_function("send_isotp1", make_isotp_sender(1, false))
                            .into(),
                        vm,
                    )
                    .unwrap();
                scope
                    .globals
                    .set_item(
                        "send_isotp2",
                        vm.new_function("send_isotp2", make_isotp_sender(2, false))
                            .into(),
                        vm,
                    )
                    .unwrap();
                scope
                    .globals
                    .set_item(
                        "send_isotp_fd1",
                        vm.new_function("send_isotp_fd1", make_isotp_sender(1, true))
                            .into(),
                        vm,
                    )
                    .unwrap();
                scope
                    .globals
                    .set_item(
                        "send_isotp_fd2",
                        vm.new_function("send_isotp_fd2", make_isotp_sender(2, true))
                            .into(),
                        vm,
                    )
                    .unwrap();

                let make_isotp_requester = |channel: u8, is_fd: bool| {
                    let tx = cmd_tx.clone();
                    let stats = Arc::clone(&stats);
                    let cancel = Arc::clone(&stop_flag);
                    let callback_active = Arc::clone(&callback_active);

                    move |tx_id: u32,
                          rx_id: u32,
                          data_list: PyListRef,
                          timeout_ms: OptionalArg<PyObjectRef>,
                          vm: &VirtualMachine|
                          -> vm::PyResult<Vec<u8>> {
                        if callback_active.load(Ordering::Relaxed) {
                            return Err(vm.new_runtime_error(
                                "CAN transmission is disabled inside on_message handlers"
                                    .to_string(),
                            ));
                        }
                        if cancel.load(Ordering::Relaxed) {
                            return Err(vm.new_runtime_error("Script stopped by user".to_string()));
                        }

                        let timeout = parse_optional_timeout_ms(
                            timeout_ms,
                            ISOTP_DEFAULT_RX_TIMEOUT_MS,
                            vm,
                        )?;
                        let payload = extract_byte_list(&data_list, vm)?;

                        request_isotp_payload(
                            &tx,
                            &stats,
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

                scope
                    .globals
                    .set_item(
                        "request_isotp1",
                        vm.new_function("request_isotp1", make_isotp_requester(1, false))
                            .into(),
                        vm,
                    )
                    .unwrap();
                scope
                    .globals
                    .set_item(
                        "request_isotp2",
                        vm.new_function("request_isotp2", make_isotp_requester(2, false))
                            .into(),
                        vm,
                    )
                    .unwrap();
                scope
                    .globals
                    .set_item(
                        "request_isotp_fd1",
                        vm.new_function("request_isotp_fd1", make_isotp_requester(1, true))
                            .into(),
                        vm,
                    )
                    .unwrap();
                scope
                    .globals
                    .set_item(
                        "request_isotp_fd2",
                        vm.new_function("request_isotp_fd2", make_isotp_requester(2, true))
                            .into(),
                        vm,
                    )
                    .unwrap();

                let callback_registry = Rc::clone(&callbacks);
                let on_message = vm.new_function(
                    "on_message",
                    move |pattern: PyObjectRef,
                          channel: OptionalArg<PyObjectRef>,
                          vm: &VirtualMachine|
                          -> vm::PyResult<PyObjectRef> {
                        let parsed_pattern = parse_message_pattern(pattern, vm)?;
                        let parsed_channel = parse_channel_arg(channel, vm)?;
                        let filter = MessageFilter {
                            pattern: parsed_pattern,
                            channel: parsed_channel,
                        };
                        let callback_registry = Rc::clone(&callback_registry);
                        let decorator = vm.new_function(
                            "register_message_handler",
                            move |callback: PyObjectRef,
                                  vm: &VirtualMachine|
                                  -> vm::PyResult<PyObjectRef> {
                                if !callback.is_callable() {
                                    return Err(vm.new_type_error(
                                        "on_message decorator requires a callable".to_string(),
                                    ));
                                }
                                callback_registry
                                    .borrow_mut()
                                    .push((filter, callback.clone()));
                                Ok(callback)
                            },
                        );
                        Ok(decorator.into())
                    },
                );
                let bus_module = vm.new_module("bus", vm.ctx.new_dict(), None);
                if let Err(exc) = bus_module.set_attr("on_message", on_message, vm) {
                    return python_error_message!(vm, exc, &import_path_hint);
                }

                let wait_stats = Arc::clone(&stats);
                let wait_cancel = Arc::clone(&stop_flag);
                let wait_for_message = vm.new_function(
                    "wait_for_message",
                    move |message_id: PyObjectRef,
                          timeout_ms: PyObjectRef,
                          channel: OptionalArg<PyObjectRef>,
                          vm: &VirtualMachine|
                          -> vm::PyResult<PyObjectRef> {
                        let parsed_id = parse_wait_message_id(message_id, vm);
                        let parsed_timeout = parse_wait_timeout_ms(timeout_ms, vm);
                        let parsed_channel = parse_channel_arg(channel, vm)?;
                        let stats = Arc::clone(&wait_stats);
                        let cancel = Arc::clone(&wait_cancel);

                        let decorator = vm.new_function(
                            "wait_for_message_decorator",
                            move |callback: PyObjectRef,
                                  vm: &VirtualMachine|
                                  -> vm::PyResult<PyObjectRef> {
                                if !callback.is_callable() {
                                    return Err(vm.new_type_error(
                                        "wait_for_message decorator requires a callable"
                                            .to_string(),
                                    ));
                                }

                                let result = match (parsed_id, parsed_timeout) {
                                    (Some(id), Some(ms)) => wait_for_can_message(
                                        &stats,
                                        &cancel,
                                        id,
                                        ms,
                                        parsed_channel,
                                    ),
                                    _ => -1,
                                };

                                let status_obj: PyObjectRef = vm.ctx.new_int(result).into();
                                invoke_wait_callback(&callback, &status_obj, vm)?;
                                Ok(status_obj)
                            },
                        );
                        Ok(decorator.into())
                    },
                );
                if let Err(exc) = bus_module.set_attr("wait_for_message", wait_for_message, vm) {
                    return python_error_message!(vm, exc, &import_path_hint);
                }
                let bus_object: PyObjectRef = bus_module.into();
                let sys_modules = match vm.sys_module.get_attr("modules", vm) {
                    Ok(sys_modules) => sys_modules,
                    Err(exc) => return python_error_message!(vm, exc, &import_path_hint),
                };
                if let Err(exc) = sys_modules.set_item("bus", bus_object.clone(), vm) {
                    return python_error_message!(vm, exc, &import_path_hint);
                }
                if let Err(exc) = scope.globals.set_item("bus", bus_object, vm) {
                    return python_error_message!(vm, exc, &import_path_hint);
                }

                let message_class_code = r#"
class _CANMessage:
    def __init__(self, id, dlc, data, channel):
        self.id = id
        self.dlc = dlc
        self.data = data
        self.channel = channel

    def byte(self, index):
        return self.data[index]
"#;
                if let Err(exc) = vm.run_code_string(
                    scope.clone(),
                    message_class_code,
                    "<CAN message type>".to_string(),
                ) {
                    return python_error_message!(vm, exc, &import_path_hint);
                }
                let message_class = match scope.globals.get_item("_CANMessage", vm) {
                    Ok(message_class) => message_class,
                    Err(exc) => return python_error_message!(vm, exc, &import_path_hint),
                };

                let sleep_cancel = Arc::clone(&stop_flag);
                let sleep_fn = move |ms: u64, vm: &VirtualMachine| -> vm::PyResult<()> {
                    let mut remaining = ms;
                    while remaining > 0 {
                        if sleep_cancel.load(Ordering::Relaxed) {
                            return Err(vm.new_runtime_error("Script stopped by user".to_string()));
                        }
                        let step = remaining.min(10);
                        thread::sleep(Duration::from_millis(step));
                        remaining -= step;
                    }
                    Ok(())
                };
                scope
                    .globals
                    .set_item(
                        "sleep_ms",
                        vm.new_function("sleep_ms", sleep_fn).into(),
                        vm,
                    )
                    .unwrap();

                match vm.run_code_string(scope, &script, script_name) {
                    Err(exc) => python_error_message!(vm, exc, &import_path_hint),
                    Ok(_) => {
                        let handler_count = callbacks.borrow().len();
                        if handler_count == 0 {
                            return "Finished successfully".to_string();
                        }

                        let (subscription_id, dropped_frames) =
                            match stats.subscribe_script_messages(message_tx.clone()) {
                                Ok(subscription) => subscription,
                                Err(error) => {
                                    return format!("Message subscription failed: {error}")
                                }
                            };
                        if let Ok(mut current_status) = status.lock() {
                            *current_status =
                                format!("Listening for CAN messages ({handler_count} handler(s))");
                        }

                        let mut listener_status = "Stopped by user".to_string();
                        while !stop_flag.load(Ordering::Relaxed) {
                            match message_rx.recv_timeout(Duration::from_millis(50)) {
                                Ok(message) => {
                                    let dropped = dropped_frames.swap(0, Ordering::Relaxed);
                                    if dropped > 0 {
                                        if let Ok(mut current_status) = status.lock() {
                                            *current_status = format!(
                                                "Listening for CAN messages ({dropped} queued frame(s) dropped)"
                                            );
                                        }
                                    }

                                    let handlers: Vec<PyObjectRef> = callbacks
                                        .borrow()
                                        .iter()
                                        .filter(|(filter, _)| filter.matches(&message))
                                        .map(|(_, callback)| callback.clone())
                                        .collect();
                                    if handlers.is_empty() {
                                        continue;
                                    }

                                    let message_object = match make_python_message(
                                        vm,
                                        &message_class,
                                        &message,
                                    ) {
                                        Ok(message_object) => message_object,
                                        Err(exc) => {
                                            if let Ok(mut current_status) = status.lock() {
                                                *current_status = python_error_message!(
                                                    vm,
                                                    exc,
                                                    &import_path_hint
                                                );
                                            }
                                            continue;
                                        }
                                    };

                                    for callback in handlers {
                                        callback_active_for_bus.store(true, Ordering::Relaxed);
                                        let result =
                                            callback.call((message_object.clone(),), vm);
                                        callback_active_for_bus.store(false, Ordering::Relaxed);
                                        if let Err(exc) = result {
                                            if let Ok(mut current_status) = status.lock() {
                                                *current_status = python_error_message!(
                                                    vm,
                                                    exc,
                                                    &import_path_hint
                                                );
                                            }
                                        }
                                    }
                                }
                                Err(std_mpsc::RecvTimeoutError::Timeout) => {}
                                Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                                    listener_status = "CAN message subscription closed".to_string();
                                    break;
                                }
                            }
                        }

                        if let Err(error) = stats.unsubscribe_script_messages(subscription_id) {
                            return format!("Message subscription cleanup failed: {error}");
                        }
                        listener_status
                    }
                }
            });

            if let Ok(mut s) = status.lock() {
                *s = result_msg;
            }
            is_running.store(false, Ordering::Relaxed);
        });
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}

fn extract_byte_list(data_list: &PyListRef, vm: &VirtualMachine) -> vm::PyResult<Vec<u8>> {
    let mut payload = Vec::with_capacity(data_list.borrow_vec().len());
    for item in data_list.borrow_vec().iter() {
        let val: u8 = item.clone().try_into_value(vm)?;
        payload.push(val);
    }
    Ok(payload)
}

fn parse_channel_arg(
    channel: OptionalArg<PyObjectRef>,
    vm: &VirtualMachine,
) -> vm::PyResult<Option<u8>> {
    match channel {
        OptionalArg::Missing => Ok(None),
        OptionalArg::Present(obj) => {
            if vm.is_none(&obj) {
                return Ok(None);
            }
            let ch: u8 = obj.try_into_value(vm)?;
            if ch == 1 || ch == 2 {
                Ok(Some(ch))
            } else {
                Err(vm.new_value_error("channel must be 1 or 2".to_string()))
            }
        }
    }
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

fn pad_isotp_frame(buf: &mut Vec<u8>, is_fd: bool) {
    let target_len = if !is_fd || buf.len() <= 8 {
        8
    } else {
        match buf.len() {
            9..=12 => 12,
            13..=16 => 16,
            17..=20 => 20,
            21..=24 => 24,
            25..=32 => 32,
            33..=48 => 48,
            _ => 64,
        }
    };
    buf.resize(target_len, ISOTP_PAD_BYTE);
}

fn parse_st_min(st_min: u8) -> Duration {
    match st_min {
        0x00..=0x7F => Duration::from_millis(st_min as u64),
        0xF1..=0xF9 => Duration::from_micros(((st_min - 0xF0) as u64) * 100),
        _ => Duration::from_millis(127),
    }
}

fn sleep_interruptible(duration: Duration, cancel: &AtomicBool) -> Result<(), String> {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err("Script stopped by user".to_string());
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        thread::sleep(rem.min(Duration::from_millis(5)));
    }
    Ok(())
}

fn send_raw_isotp_frame(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    mut data: Vec<u8>,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Script stopped by user".to_string());
    }
    pad_isotp_frame(&mut data, is_fd);
    tx.send(WorkerCommand::SendCustomFrame {
        channel,
        id: tx_id,
        is_extended: tx_id > 0x7FF,
        is_fd,
        data,
    })
    .map_err(|_| "Failed to queue CAN frame".to_string())
}

fn wait_for_flow_control(
    rx: &std_mpsc::Receiver<CanMessage>,
    cancel: &AtomicBool,
    channel: u8,
    rx_id: u32,
) -> Result<(u8, Duration), String> {
    let mut deadline = Instant::now() + ISOTP_FC_TIMEOUT;

    while !cancel.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!("ISO-TP Flow Control timeout waiting for 0x{rx_id:X}"));
        }

        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        match rx.recv_timeout(slice) {
            Ok(msg) if msg.channel == channel && msg.id == rx_id && msg.data.len() >= 3 => {
                let pci_type = msg.data[0] >> 4;
                if pci_type != 0x3 {
                    continue;
                }
                let flow_status = msg.data[0] & 0x0F;
                match flow_status {
                    0x0 => {
                        let block_size = msg.data[1];
                        let st_min = parse_st_min(msg.data[2]);
                        return Ok((block_size, st_min));
                    }
                    0x1 => {
                        deadline = Instant::now() + ISOTP_FC_TIMEOUT;
                    }
                    0x2 => {
                        return Err("ISO-TP Flow Control Overflow (0x32) from ECU".to_string());
                    }
                    _ => {
                        return Err(format!("Invalid ISO-TP Flow Status: 0x{flow_status:X}"));
                    }
                }
            }
            Ok(_) | Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                return Err("CAN message subscription closed".to_string());
            }
        }
    }

    Err("Script stopped by user".to_string())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn send_isotp_payload(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    payload: &[u8],
    existing_rx: Option<&std_mpsc::Receiver<CanMessage>>,
) -> Result<(), String> {
    if payload.is_empty() {
        return Err("ISO-TP payload cannot be empty".to_string());
    }
    if payload.len() > 4095 {
        return Err("ISO-TP payload exceeds 4095-byte limit".to_string());
    }

    let max_sf_len = if is_fd { 62 } else { 7 };
    if payload.len() <= max_sf_len {
        let mut frame = Vec::with_capacity(64);
        if payload.len() <= 7 {
            frame.push(payload.len() as u8);
        } else {
            frame.push(0x00);
            frame.push(payload.len() as u8);
        }
        frame.extend_from_slice(payload);
        return send_raw_isotp_frame(tx, cancel, channel, is_fd, tx_id, frame);
    }

    let mut owned_sub: Option<(u64, std_mpsc::Receiver<CanMessage>)> = None;
    let fc_rx: &std_mpsc::Receiver<CanMessage> = if let Some(rx) = existing_rx {
        rx
    } else {
        let (fc_tx, rx) = std_mpsc::sync_channel(256);
        let (sub_id, _) = stats.subscribe_script_messages(fc_tx)?;
        owned_sub = Some((sub_id, rx));
        &owned_sub.as_ref().unwrap().1
    };

    let transfer_result = (|| -> Result<(), String> {
        let total_len = payload.len();
        let ff_capacity = if is_fd { 62 } else { 6 };

        let mut ff = Vec::with_capacity(64);
        ff.push(0x10 | ((total_len >> 8) as u8 & 0x0F));
        ff.push((total_len & 0xFF) as u8);
        ff.extend_from_slice(&payload[..ff_capacity]);
        send_raw_isotp_frame(tx, cancel, channel, is_fd, tx_id, ff)?;

        let mut offset = ff_capacity;
        let mut seq_num: u8 = 1;
        let cf_capacity = if is_fd { 63 } else { 7 };

        let (mut block_size, mut st_min) = wait_for_flow_control(fc_rx, cancel, channel, rx_id)?;
        let mut frames_in_block: u8 = 0;

        while offset < total_len {
            if !st_min.is_zero() {
                sleep_interruptible(st_min, cancel)?;
            }

            let end = (offset + cf_capacity).min(total_len);
            let mut cf = Vec::with_capacity(64);
            cf.push(0x20 | (seq_num & 0x0F));
            cf.extend_from_slice(&payload[offset..end]);
            send_raw_isotp_frame(tx, cancel, channel, is_fd, tx_id, cf)?;

            offset = end;
            seq_num = (seq_num + 1) & 0x0F;
            frames_in_block = frames_in_block.wrapping_add(1);

            if offset < total_len && block_size > 0 && frames_in_block >= block_size {
                let next_fc = wait_for_flow_control(fc_rx, cancel, channel, rx_id)?;
                block_size = next_fc.0;
                st_min = next_fc.1;
                frames_in_block = 0;
            }
        }

        Ok(())
    })();

    if let Some((sub_id, _)) = owned_sub {
        let _ = stats.unsubscribe_script_messages(sub_id);
    }
    transfer_result
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn receive_isotp_payload(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    rx: &std_mpsc::Receiver<CanMessage>,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let mut deadline = Instant::now() + timeout;

    while !cancel.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!("ISO-TP response timeout waiting for 0x{rx_id:X}"));
        }

        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        let msg = match rx.recv_timeout(slice) {
            Ok(msg) if msg.channel == channel && msg.id == rx_id && !msg.data.is_empty() => msg,
            Ok(_) | Err(std_mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                return Err("CAN message subscription closed".to_string());
            }
        };

        let pci_type = msg.data[0] >> 4;
        match pci_type {
            // 0x0: Single Frame (SF)
            0x0 => {
                let low_nibble = (msg.data[0] & 0x0F) as usize;
                let (sf_len, start_idx) = if low_nibble > 0 {
                    (low_nibble, 1)
                } else if msg.data.len() >= 2 {
                    // CAN FD Single Frame escape (byte 0 == 0x00, byte 1 == length)
                    (msg.data[1] as usize, 2)
                } else {
                    return Err("Malformed ISO-TP Single Frame".to_string());
                };

                if msg.data.len() < start_idx + sf_len {
                    return Err(format!(
                        "Truncated ISO-TP Single Frame: expected {sf_len} bytes, got {}",
                        msg.data.len().saturating_sub(start_idx)
                    ));
                }

                let payload = msg.data[start_idx..start_idx + sf_len].to_vec();

                // UDS NRC 0x78 (RequestCorrectlyReceived-ResponsePending) -> keep waiting
                if payload.len() >= 3 && payload[0] == 0x7F && payload[2] == 0x78 {
                    deadline = Instant::now() + timeout;
                    continue;
                }

                return Ok(payload);
            }

            // 0x1: First Frame (FF) -> send Flow Control (CTS) and collect Consecutive Frames
            0x1 => {
                if msg.data.len() < 2 {
                    return Err("Malformed ISO-TP First Frame".to_string());
                }

                let mut total_len =
                    (((msg.data[0] & 0x0F) as usize) << 8) | (msg.data[1] as usize);
                let header_len = if total_len == 0 {
                    // Extended 32-bit length (> 4095 bytes)
                    if msg.data.len() < 6 {
                        return Err("Malformed extended ISO-TP First Frame".to_string());
                    }
                    total_len = u32::from_be_bytes([
                        msg.data[2],
                        msg.data[3],
                        msg.data[4],
                        msg.data[5],
                    ]) as usize;
                    6
                } else {
                    2
                };

                if total_len == 0 {
                    return Err("ISO-TP First Frame reported zero length".to_string());
                }

                let mut assembled = Vec::with_capacity(total_len);
                let first_chunk = &msg.data[header_len..];
                let take = first_chunk.len().min(total_len);
                assembled.extend_from_slice(&first_chunk[..take]);

                // Send Flow Control: CTS (0x30), Block Size = 0 (unlimited), STmin = 0 ms
                send_raw_isotp_frame(tx, cancel, channel, is_fd, tx_id, vec![0x30, 0x00, 0x00])?;

                let mut expected_sn: u8 = 1;
                let mut cf_deadline = Instant::now() + ISOTP_FC_TIMEOUT;

                while assembled.len() < total_len {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("Script stopped by user".to_string());
                    }
                    let now_cf = Instant::now();
                    if now_cf >= cf_deadline {
                        return Err(format!(
                            "ISO-TP Consecutive Frame timeout ({}/{} bytes received)",
                            assembled.len(),
                            total_len
                        ));
                    }

                    let cf_slice = cf_deadline
                        .saturating_duration_since(now_cf)
                        .min(Duration::from_millis(20));

                    let cf_msg = match rx.recv_timeout(cf_slice) {
                        Ok(m) if m.channel == channel && m.id == rx_id && !m.data.is_empty() => m,
                        Ok(_) | Err(std_mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                            return Err("CAN message subscription closed".to_string());
                        }
                    };

                    if (cf_msg.data[0] >> 4) != 0x2 {
                        continue;
                    }

                    let sn = cf_msg.data[0] & 0x0F;
                    if sn != expected_sn {
                        return Err(format!(
                            "ISO-TP sequence error: expected SN 0x{expected_sn:X}, got 0x{sn:X}"
                        ));
                    }

                    let remaining = total_len - assembled.len();
                    let chunk = &cf_msg.data[1..];
                    let take = chunk.len().min(remaining);
                    assembled.extend_from_slice(&chunk[..take]);

                    expected_sn = (expected_sn + 1) & 0x0F;
                    cf_deadline = Instant::now() + ISOTP_FC_TIMEOUT;
                }

                return Ok(assembled);
            }

            // Ignore stray FC or CF frames while waiting for response start
            _ => continue,
        }
    }

    Err("Script stopped by user".to_string())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn request_isotp_payload(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    payload: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let (msg_tx, msg_rx) = std_mpsc::sync_channel(512);
    let (sub_id, _) = stats.subscribe_script_messages(msg_tx)?;

    let result = (|| -> Result<Vec<u8>, String> {
        send_isotp_payload(
            tx,
            stats,
            cancel,
            channel,
            is_fd,
            tx_id,
            rx_id,
            payload,
            Some(&msg_rx),
        )?;
        receive_isotp_payload(tx, &msg_rx, cancel, channel, is_fd, tx_id, rx_id, timeout)
    })();

    let _ = stats.unsubscribe_script_messages(sub_id);
    result
}

fn parse_wait_message_id(message_id: PyObjectRef, vm: &VirtualMachine) -> Option<u32> {
    let id = message_id.try_into_value::<u32>(vm).ok()?;
    (id <= 0x1FFF_FFFF).then_some(id)
}

fn parse_wait_timeout_ms(timeout_ms: PyObjectRef, vm: &VirtualMachine) -> Option<f64> {
    let ms = if let Ok(value) = timeout_ms.clone().try_into_value::<f64>(vm) {
        value
    } else {
        timeout_ms.try_into_value::<i64>(vm).ok()? as f64
    };
    (ms.is_finite() && ms >= 0.0).then_some(ms)
}

fn wait_for_can_message(
    stats: &SharedStats,
    stop_flag: &AtomicBool,
    message_id: u32,
    timeout_ms: f64,
    channel: Option<u8>,
) -> i32 {
    let (wait_tx, wait_rx) = std_mpsc::sync_channel(256);
    let Ok((sub_id, _)) = stats.subscribe_script_messages(wait_tx) else {
        return -1;
    };

    let deadline = Instant::now() + Duration::from_secs_f64(timeout_ms / 1000.0);
    let mut result = -1;

    while !stop_flag.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        match wait_rx.recv_timeout(slice) {
            Ok(msg)
                if msg.id == message_id
                    && channel.map_or(true, |expected_ch| msg.channel == expected_ch) =>
            {
                result = 1;
                break;
            }
            Ok(_) | Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if stats.unsubscribe_script_messages(sub_id).is_err() {
        return -1;
    }
    result
}

fn invoke_wait_callback(
    callback: &PyObjectRef,
    status_obj: &PyObjectRef,
    vm: &VirtualMachine,
) -> vm::PyResult<()> {
    let arg_count = callback
        .get_attr("__code__", vm)
        .and_then(|code| code.get_attr("co_argcount", vm))
        .and_then(|count| count.try_into_value::<usize>(vm))
        .ok();

    match arg_count {
        Some(0) => {
            callback.call((), vm)?;
        }
        _ => {
            callback.call((status_obj.clone(),), vm)?;
        }
    }
    Ok(())
}

fn parse_message_pattern(
    pattern: PyObjectRef,
    vm: &VirtualMachine,
) -> vm::PyResult<MessagePattern> {
    if let Ok(id) = pattern.clone().try_into_value::<u32>(vm) {
        if id <= 0x1FFF_FFFF {
            return Ok(MessagePattern::Id(id));
        }
        return Err(vm.new_value_error("CAN message ID must fit in 29 bits".to_string()));
    }

    match pattern.try_into_value::<String>(vm) {
        Ok(pattern) if pattern == "*" => Ok(MessagePattern::Any),
        _ => Err(vm.new_value_error(
            "on_message pattern must be a CAN ID or the wildcard '*'".to_string(),
        )),
    }
}

fn make_python_message(
    vm: &VirtualMachine,
    message_class: &PyObjectRef,
    message: &CanMessage,
) -> vm::PyResult<PyObjectRef> {
    let data = vm.ctx.new_list(
        message
            .data
            .iter()
            .map(|byte| vm.ctx.new_int(*byte as u32).into())
            .collect(),
    );
    let args = vec![
        vm.ctx.new_int(message.id).into(),
        vm.ctx.new_int(message.dlc as u32).into(),
        data.into(),
        vm.ctx.new_int(message.channel as u32).into(),
    ];
    message_class.call(args, vm)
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
            scripts: vec![ScriptEntry::new("gateway_test.py", None, DEFAULT_SCRIPT_CODE)],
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
        self.scripts.push(ScriptEntry::new(name, None, "# New CAN Python Script\n"));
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
        script.start(cmd_tx, Arc::new(SharedStats::default()));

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
        script.start(cmd_tx, Arc::new(SharedStats::default()));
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
        script.start(cmd_tx, Arc::new(SharedStats::default()));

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
        script.start(cmd_tx, Arc::clone(&stats));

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

@bus.on_message(0x100)
def handle_message(message):
    if (message.id, message.dlc, message.data, message.channel) != (0x100, 2, [0x12, 0x34], 2):
        raise RuntimeError("message fields mismatch")
    send_can1(message.id, [0x00])

@bus.on_message("*")
def handle_any_message(message):
    if message.id == 0x101:
        raise RuntimeError("wildcard matched")
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        script.start(cmd_tx, Arc::clone(&stats));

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

@bus.wait_for_message(0x321, 1000)
def on_wait(result):
    assert result == 1

assert on_wait == 1
"#,
        );
        let stats = Arc::new(SharedStats::default());
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        script.start(cmd_tx, Arc::clone(&stats));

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
        script.start(cmd_tx, Arc::new(SharedStats::default()));

        wait_for_status(&script, "Finished successfully");
    }
}
