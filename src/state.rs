use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex,
};
use std::time::Instant;

use crate::filter::TraceFrame;
use crate::tx_generator::ChannelTxList;

pub enum WorkerCommand {
    StartMeasurement {
        can1_enabled: bool,
        can2_enabled: bool,
    },
    StopMeasurement,
    SendTestFrame {
        channel: u8,
    },
    SendCustomFrame {
        channel: u8,
        id: u32,
        is_extended: bool,
        is_fd: bool,
        data: Vec<u8>,
    },
}

#[derive(Default)]
pub struct SharedStats {
    pub is_running: AtomicBool,
    pub can1_rx: AtomicU64,
    pub can1_tx: AtomicU64,
    pub can2_rx: AtomicU64,
    pub can2_tx: AtomicU64,
    pub last_error: Mutex<Option<String>>,
    pub trace_frames: Mutex<Vec<TraceFrame>>,
    pub measurement_start: Mutex<Option<Instant>>,
    pub tx_list: Mutex<ChannelTxList>,
}

impl SharedStats {
    pub fn reset_counters(&self) {
        self.can1_rx.store(0, Ordering::Relaxed);
        self.can1_tx.store(0, Ordering::Relaxed);
        self.can2_rx.store(0, Ordering::Relaxed);
        self.can2_tx.store(0, Ordering::Relaxed);
        if let Ok(mut trace) = self.trace_frames.lock() {
            trace.clear();
        }
        if let Ok(mut start) = self.measurement_start.lock() {
            *start = Some(Instant::now());
        }
    }

    pub fn set_error(&self, msg: Option<String>) {
        if let Ok(mut err) = self.last_error.lock() {
            *err = msg;
        }
    }

    pub fn push_trace(&self, frame: TraceFrame) {
        if let Ok(mut trace) = self.trace_frames.lock() {
            if trace.len() >= 50_000 {
                trace.remove(0);
            }
            trace.push(frame);
        }
    }

    pub fn elapsed_sec(&self) -> f64 {
        self.measurement_start
            .lock()
            .ok()
            .and_then(|g| g.map(|t| t.elapsed().as_secs_f64()))
            .unwrap_or(0.0)
    }
}
