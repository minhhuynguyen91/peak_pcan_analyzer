use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use serde::Serialize;
use tokio::sync::mpsc;

use super::validate_frame;
use crate::state::{CanMessage, SharedStats, WorkerCommand};

const MAX_CAPTURED_MESSAGES: usize = 10_000;

#[derive(Clone, Debug, Serialize)]
pub struct CapturedCanFrame {
    pub timestamp_ms: u64,
    pub channel: u8,
    pub id: u32,
    pub is_fd: bool,
    pub dlc: usize,
    pub data: Vec<u8>,
    pub direction: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct SimulationSnapshot {
    pub sim_running: bool,
    pub tx_frames: u64,
    pub rx_frames: u64,
    pub frames_captured: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct MessageQuery {
    pub messages: Vec<CapturedCanFrame>,
    pub count: usize,
}

pub trait SimulationBackend: Send + Sync {
    fn start(&self) -> Result<(), String>;
    fn stop(&self) -> Result<(), String>;
    fn snapshot(&self) -> Result<SimulationSnapshot, String>;
    fn send_frame(&self, channel: u8, id: u32, is_fd: bool, data: Vec<u8>) -> Result<(), String>;
    fn messages(
        &self,
        limit: usize,
        id: Option<u32>,
        channel: Option<u8>,
    ) -> Result<MessageQuery, String>;
    fn clear_messages(&self) -> Result<usize, String>;
    fn script_command_sender(&self) -> mpsc::UnboundedSender<WorkerCommand>;
    fn stats(&self) -> Arc<SharedStats>;
}

#[derive(Default)]
struct SimulationState {
    sim_running: bool,
    started_at: Option<Instant>,
    tx_frames: u64,
    rx_frames: u64,
    messages: VecDeque<CapturedCanFrame>,
}

pub struct VirtualCanBackend {
    command_tx: mpsc::UnboundedSender<WorkerCommand>,
    state: Arc<Mutex<SimulationState>>,
    stats: Arc<SharedStats>,
}

impl VirtualCanBackend {
    pub fn new(stats: Arc<SharedStats>) -> Arc<Self> {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let state = Arc::new(Mutex::new(SimulationState::default()));
        spawn_virtual_worker(command_rx, Arc::clone(&state), Arc::clone(&stats));

        Arc::new(Self {
            command_tx,
            state,
            stats,
        })
    }

    pub(super) fn validate_frame(
        channel: u8,
        id: u32,
        is_fd: bool,
        data: &[u8],
    ) -> Result<(), String> {
        validate_frame(channel, id, is_fd, data)
    }
}

impl SimulationBackend for VirtualCanBackend {
    fn start(&self) -> Result<(), String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        if !state.sim_running {
            state.sim_running = true;
            state.started_at = Some(Instant::now());
            state.tx_frames = 0;
            state.rx_frames = 0;
            self.stats.reset_counters();
            self.stats
                .is_running
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    }

    fn stop(&self) -> Result<(), String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        state.sim_running = false;
        state.started_at = None;
        self.stats
            .is_running
            .store(false, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    fn snapshot(&self) -> Result<SimulationSnapshot, String> {
        let state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        Ok(SimulationSnapshot {
            sim_running: state.sim_running,
            tx_frames: state.tx_frames,
            rx_frames: state.rx_frames,
            frames_captured: state.messages.len(),
        })
    }

    fn send_frame(&self, channel: u8, id: u32, is_fd: bool, data: Vec<u8>) -> Result<(), String> {
        Self::validate_frame(channel, id, is_fd, &data)?;
        let state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        if !state.sim_running {
            return Err("simulation is stopped; start it before sending frames".to_string());
        }
        self.command_tx
            .send(WorkerCommand::SendCustomFrame {
                channel,
                id,
                is_extended: id > 0x7FF,
                is_fd,
                brs: is_fd,
                data,
            })
            .map_err(|_| "Virtual simulation worker is unavailable".to_string())
    }

    fn messages(
        &self,
        limit: usize,
        id: Option<u32>,
        channel: Option<u8>,
    ) -> Result<MessageQuery, String> {
        let state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        let mut messages: Vec<_> = state
            .messages
            .iter()
            .filter(|message| id.is_none_or(|id| message.id == id))
            .filter(|message| channel.is_none_or(|channel| message.channel == channel))
            .cloned()
            .collect();
        let count = messages.len();
        if messages.len() > limit {
            messages.drain(..messages.len() - limit);
        }
        Ok(MessageQuery { messages, count })
    }

    fn clear_messages(&self) -> Result<usize, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        let cleared = state.messages.len();
        state.messages.clear();
        Ok(cleared)
    }

    fn script_command_sender(&self) -> mpsc::UnboundedSender<WorkerCommand> {
        self.command_tx.clone()
    }

    fn stats(&self) -> Arc<SharedStats> {
        Arc::clone(&self.stats)
    }
}

fn spawn_virtual_worker(
    mut command_rx: mpsc::UnboundedReceiver<WorkerCommand>,
    state: Arc<Mutex<SimulationState>>,
    stats: Arc<SharedStats>,
) {
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Failed to build virtual CAN runtime");
        runtime.block_on(async move {
            while let Some(command) = command_rx.recv().await {
                if let WorkerCommand::SendCustomFrame {
                    channel,
                    id,
                    is_fd,
                    data,
                    ..
                } = command
                {
                    if VirtualCanBackend::validate_frame(channel, id, is_fd, &data).is_err() {
                        continue;
                    }
                    let Ok(mut state) = state.lock() else {
                        continue;
                    };
                    if !state.sim_running {
                        continue;
                    }

                    state.tx_frames += 1;
                    state.rx_frames += 1;
                    let timestamp_ms = state
                        .started_at
                        .map_or(0, |started_at| started_at.elapsed().as_millis() as u64);
                    let frame = CapturedCanFrame {
                        timestamp_ms,
                        channel,
                        id,
                        is_fd,
                        dlc: data.len(),
                        data: data.clone(),
                        direction: "loopback",
                    };
                    if state.messages.len() == MAX_CAPTURED_MESSAGES {
                        state.messages.pop_front();
                    }
                    state.messages.push_back(frame);
                    match channel {
                        1 => {
                            stats
                                .can1_tx
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            stats
                                .can1_rx
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        2 => {
                            stats
                                .can2_tx
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            stats
                                .can2_rx
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        _ => continue,
                    }
                    let _ = stats.publish_script_message(CanMessage {
                        id,
                        dlc: data.len(),
                        data,
                        channel,
                    });
                }
            }
        });
    });
}
