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

pub struct ScriptController {
    pub code: String,
    pub is_running: Arc<AtomicBool>,
    pub stop_flag: Arc<AtomicBool>,
    pub last_status: Arc<Mutex<String>>,
    pub show_window: bool,
}

impl Default for ScriptController {
    fn default() -> Self {
        Self {
            code: r#"# Python Test Script for CAN 1 & CAN 2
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
"#
            .to_string(),
            is_running: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            last_status: Arc::new(Mutex::new("Idle".to_string())),
            show_window: false,
        }
    }
}

impl ScriptController {
    pub fn start(&self, cmd_tx: mpsc::UnboundedSender<WorkerCommand>) {
        if self.is_running.load(Ordering::Relaxed) {
            return;
        }

        let script = self.code.clone();
        let is_running = Arc::clone(&self.is_running);
        let stop_flag = Arc::clone(&self.stop_flag);
        let status = Arc::clone(&self.last_status);

        stop_flag.store(false, Ordering::Relaxed);
        is_running.store(true, Ordering::Relaxed);
        if let Ok(mut s) = status.lock() {
            *s = "Running Python script...".to_string();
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
                    .set_item("send_can1", vm.new_function("send_can1", make_sender(1, false)).into(), vm)
                    .unwrap();
                scope
                    .globals
                    .set_item("send_can2", vm.new_function("send_can2", make_sender(2, false)).into(), vm)
                    .unwrap();
                scope
                    .globals
                    .set_item("send_fd1", vm.new_function("send_fd1", make_sender(1, true)).into(), vm)
                    .unwrap();
                scope
                    .globals
                    .set_item("send_fd2", vm.new_function("send_fd2", make_sender(2, true)).into(), vm)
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
                    .set_item("sleep_ms", vm.new_function("sleep_ms", sleep_fn).into(), vm)
                    .unwrap();

                match vm.run_code_string(scope, &script, "<can_script.py>".to_owned()) {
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
