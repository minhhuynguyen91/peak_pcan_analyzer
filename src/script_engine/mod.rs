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
use vm::{builtins::PyListRef, Interpreter, PyObjectRef, VirtualMachine};

use crate::state::{CanMessage, SharedStats, WorkerCommand};

#[derive(Clone, Copy)]
enum MessagePattern {
    Any,
    Id(u32),
}

impl MessagePattern {
    fn matches(self, id: u32) -> bool {
        match self {
            Self::Any => true,
            Self::Id(expected) => id == expected,
        }
    }
}

macro_rules! python_error_message {
    ($vm:expr, $exc:expr) => {{
        let mut error = String::new();
        let _ = $vm.write_exception(&mut error, &$exc);
        format!("Python Error:\n{error}")
    }};
}

const DEFAULT_SCRIPT_CODE: &str = r#"# Python Test Script for CAN 1 & CAN 2
# Built-in functions:
#   send_can1(id, [b0, b1, ...])
#   send_can2(id, [b0, b1, ...])
#   send_fd1(id, [b0, b1, ...])
#   send_fd2(id, [b0, b1, ...])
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
        let callback_active = Arc::new(AtomicBool::new(false));

        stop_flag.store(false, Ordering::Relaxed);
        is_running.store(true, Ordering::Relaxed);
        if let Ok(mut s) = status.lock() {
            *s = format!("Running {script_name}...");
        }

        thread::spawn(move || {
            let (message_tx, message_rx) = std_mpsc::sync_channel(1024);
            let interp = Interpreter::without_stdlib(Default::default());

            let result_msg = interp.enter(|vm| {
                let scope = vm.new_scope_with_builtins();
                let callbacks = Rc::new(RefCell::new(Vec::new()));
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

                let callback_registry = Rc::clone(&callbacks);
                let on_message = vm.new_function(
                    "on_message",
                    move |pattern: PyObjectRef,
                          vm: &VirtualMachine|
                          -> vm::PyResult<PyObjectRef> {
                        let pattern = parse_message_pattern(pattern, vm)?;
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
                                    .push((pattern, callback.clone()));
                                Ok(callback)
                            },
                        );
                        Ok(decorator.into())
                    },
                );
                let bus_module = vm.new_module("bus", vm.ctx.new_dict(), None);
                if let Err(exc) = bus_module.set_attr("on_message", on_message, vm) {
                    return python_error_message!(vm, exc);
                }
                let bus_object: PyObjectRef = bus_module.into();
                let sys_modules = match vm.sys_module.get_attr("modules", vm) {
                    Ok(sys_modules) => sys_modules,
                    Err(exc) => return python_error_message!(vm, exc),
                };
                if let Err(exc) = sys_modules.set_item("bus", bus_object.clone(), vm) {
                    return python_error_message!(vm, exc);
                }
                if let Err(exc) = scope.globals.set_item("bus", bus_object, vm) {
                    return python_error_message!(vm, exc);
                }

                let message_class_code = r#"
class _CANMessage:
    def __init__(self, id, dlc, data, channel):
        self.id = id
        self.dlc = dlc
        self.data = data
        self.channel = channel
"#;
                if let Err(exc) = vm.run_code_string(
                    scope.clone(),
                    message_class_code,
                    "<CAN message type>".to_string(),
                ) {
                    return python_error_message!(vm, exc);
                }
                let message_class = match scope.globals.get_item("_CANMessage", vm) {
                    Ok(message_class) => message_class,
                    Err(exc) => return python_error_message!(vm, exc),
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
                    Err(exc) => python_error_message!(vm, exc),
                    Ok(_) => {
                        let handler_count = callbacks.borrow().len();
                        if handler_count == 0 {
                            return "Finished successfully".to_string();
                        }

                        let (subscription_id, dropped_frames) = match stats
                            .subscribe_script_messages(message_tx.clone())
                        {
                            Ok(subscription) => subscription,
                            Err(error) => return format!("Message subscription failed: {error}"),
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
                                        .filter(|(pattern, _)| pattern.matches(message.id))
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
                                                *current_status = python_error_message!(vm, exc);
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
                                                *current_status = python_error_message!(vm, exc);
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
        panic!("script status did not contain {expected:?}");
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
}
