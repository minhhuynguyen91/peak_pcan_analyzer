use std::fs;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::Duration;

use rustpython_vm as vm;
use tokio::sync::mpsc;
use vm::{builtins::PyListRef, Interpreter, VirtualMachine};

use crate::state::WorkerCommand;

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

    pub fn start(&self, cmd_tx: mpsc::UnboundedSender<WorkerCommand>) {
        if self.is_running.load(Ordering::Relaxed) {
            return;
        }

        let script = self.code.clone();
        let script_name = self.name.clone();
        let is_running = Arc::clone(&self.is_running);
        let stop_flag = Arc::clone(&self.stop_flag);
        let status = Arc::clone(&self.last_status);

        stop_flag.store(false, Ordering::Relaxed);
        is_running.store(true, Ordering::Relaxed);
        if let Ok(mut s) = status.lock() {
            *s = format!("Running {script_name}...");
        }

        thread::spawn(move || {
            let interp = Interpreter::without_stdlib(Default::default());

            let result_msg = interp.enter(|vm| {
                let scope = vm.new_scope_with_builtins();

                let make_sender = |channel: u8, is_fd: bool| {
                    let tx = cmd_tx.clone();
                    let cancel = Arc::clone(&stop_flag);
                    move |id: u32, data_list: PyListRef, vm: &VirtualMachine| -> vm::PyResult<()> {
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
                    Ok(_) => "Finished successfully".to_string(),
                    Err(exc) => {
                        let mut err_str = String::new();
                        let _ = vm.write_exception(&mut err_str, &exc);
                        format!("Python Error:\n{err_str}")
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
