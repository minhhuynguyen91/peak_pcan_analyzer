use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex,
};

/// Commands sent from the GUI toolbar to the background PCAN-USB Pro FD worker
pub enum WorkerCommand {
    StartMeasurement {
        can1_enabled: bool,
        can2_enabled: bool,
    },
    StopMeasurement,
    SendTestFrame {
        channel: u8,
    },
}

/// Shared telemetry updated by the CAN worker and displayed in the GUI
#[derive(Default)]
pub struct SharedStats {
    pub is_running: AtomicBool,
    pub can1_rx: AtomicU64,
    pub can1_tx: AtomicU64,
    pub can2_rx: AtomicU64,
    pub can2_tx: AtomicU64,
    pub last_error: Mutex<Option<String>>,
}

impl SharedStats {
    pub fn reset_counters(&self) {
        self.can1_rx.store(0, Ordering::Relaxed);
        self.can1_tx.store(0, Ordering::Relaxed);
        self.can2_rx.store(0, Ordering::Relaxed);
        self.can2_tx.store(0, Ordering::Relaxed);
    }

    pub fn set_error(&self, msg: Option<String>) {
        if let Ok(mut err) = self.last_error.lock() {
            *err = msg;
        }
    }
}
