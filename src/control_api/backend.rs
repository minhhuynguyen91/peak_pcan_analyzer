use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use serde::Serialize;
use tokio::sync::mpsc;

use super::validate_frame;
use crate::state::{CanMessage, SharedStats, WorkerCommand};
use crate::tx_generator::fault::OutboundCanFrame;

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
        let mut started = false;
        if !state.sim_running {
            state.sim_running = true;
            state.started_at = Some(Instant::now());
            state.tx_frames = 0;
            state.rx_frames = 0;
            started = true;
            self.stats.reset_counters();
            self.stats
                .is_running
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        drop(state);
        if started {
            self.stats.reset_env_vars_on_restart();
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
            let mut ticker = tokio::time::interval(std::time::Duration::from_millis(5));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    command = command_rx.recv() => {
                        let Some(command) = command else { break };
                        if let WorkerCommand::SendCustomFrame {
                            channel,
                            id,
                            is_extended,
                            is_fd,
                            brs,
                            data,
                        } = command
                        {
                            let plan = stats.plan_outbound_tx(
                                OutboundCanFrame::new(channel, id, is_extended, is_fd, data)
                                    .with_brs(brs),
                                [true, true],
                            );
                            for tx in plan.frames {
                                publish_virtual_outbound(&state, &stats, tx, plan.fault_tagged);
                            }
                        }
                    }
                    _ = ticker.tick() => {
                        // Pump the Interactive Generator's cyclic TX list through
                        // the same fault pipeline so virtual-mode runs/tests can
                        // arm fault rules on cyclic frames too.
                        let sim_running = state
                            .lock()
                            .map(|sim| sim.sim_running)
                            .unwrap_or(false);
                        if !sim_running {
                            continue;
                        }
                        let due_frames = stats
                            .tx_list
                            .lock()
                            .map(|mut guard| guard.collect_due_cyclic(Instant::now()))
                            .unwrap_or_default();
                        for (channel, id, is_extended, is_fd, data) in due_frames {
                            let plan = stats.plan_outbound_tx(
                                OutboundCanFrame::new(channel, id, is_extended, is_fd, data)
                                    .with_brs(true),
                                [true, true],
                            );
                            for tx in plan.frames {
                                publish_virtual_outbound(&state, &stats, tx, plan.fault_tagged);
                            }
                        }
                    }
                }
            }
        });
    });
}

fn publish_virtual_outbound(
    state: &Arc<Mutex<SimulationState>>,
    stats: &SharedStats,
    frame: OutboundCanFrame,
    fault_tagged: bool,
) {
    if VirtualCanBackend::validate_frame(
        frame.channel,
        frame.can_id,
        frame.is_fd,
        &frame.data,
    )
    .is_err()
    {
        return;
    }
    let Ok(mut state) = state.lock() else {
        return;
    };
    if !state.sim_running {
        return;
    }

    let channel = frame.channel;
    let id = frame.can_id;
    let is_fd = frame.is_fd;
    let data = frame.data;
    state.tx_frames += 1;
    state.rx_frames += 1;
    let timestamp_ms = state
        .started_at
        .map_or(0, |started_at| started_at.elapsed().as_millis() as u64);
    let captured = CapturedCanFrame {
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
    state.messages.push_back(captured);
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
        _ => return,
    }
    let _ = stats.publish_script_message(CanMessage {
        id,
        dlc: data.len(),
        data: data.clone(),
        channel,
    });
    stats.push_trace(
        crate::filter::TraceFrame::new_can_frame(
            timestamp_ms as f64 / 1000.0,
            channel,
            id,
            id > 0x7FF,
            is_fd,
            true,
            data,
        )
        .with_fault_tag(fault_tagged),
    );
}

#[cfg(test)]
mod stress_tests {
    use super::*;

    fn current_rss_kb() -> Option<u64> {
        let pid = std::process::id().to_string();
        let output = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &pid])
            .output()
            .ok()?;
        String::from_utf8_lossy(&output.stdout).trim().parse().ok()
    }

    #[test]
    fn stress_test_200k_frames_memory_stabilizes_at_50k_capacity() {
        let stats = Arc::new(SharedStats::default());
        stats.set_max_trace_frames(50_000);
        let backend = VirtualCanBackend::new(Arc::clone(&stats));
        backend.start().unwrap();

        let payload = vec![0xAA; 64];
        for i in 0..50_000u32 {
            backend
                .send_frame(1, 0x100 + (i & 0x7F), true, payload.clone())
                .unwrap();
        }
        // Wait for virtual worker to drain the first 50k frames
        while stats.can1_rx.load(std::sync::atomic::Ordering::Relaxed) < 50_000 {
            std::thread::yield_now();
        }
        // Other tests run concurrently in the same process and allocate memory.
        // Let them finish before taking the baseline RSS so their churn does
        // not overlap with this test's measurement window.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let rss_at_50k = current_rss_kb();

        for i in 50_000..200_000u32 {
            backend
                .send_frame(1, 0x100 + (i & 0x7F), true, payload.clone())
                .unwrap();
        }
        while stats.can1_rx.load(std::sync::atomic::Ordering::Relaxed) < 200_000 {
            std::thread::yield_now();
        }
        let rss_at_200k = current_rss_kb();

        let guard = stats.trace_frames.lock().unwrap();
        assert_eq!(guard.len(), 50_000);
        assert_eq!(guard.base_seq_id(), 150_000);
        assert!(guard.get_by_seq(149_999).is_none());
        assert!(guard.get_by_seq(150_000).is_some());
        assert!(guard.get_by_seq(199_999).is_some());

        if let (Some(r50), Some(mut r200)) = (rss_at_50k, rss_at_200k) {
            // After reaching 50k capacity, pushing 150k more frames must not grow RSS unboundedly.
            // Other tests run concurrently in this process and can temporarily inflate RSS;
            // wait briefly for their allocations to be reclaimed before judging growth.
            if r200.saturating_sub(r50) >= 32_768 {
                for _ in 0..100 {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    if let Some(rss) = current_rss_kb() {
                        r200 = rss;
                        if r200.saturating_sub(r50) < 32_768 {
                            break;
                        }
                    }
                }
            }
            let delta_kb = r200.saturating_sub(r50);
            assert!(
                delta_kb < 32_768,
                "RSS grew too much after capacity: {r50} KB -> {r200} KB (delta {delta_kb} KB)"
            );
        }
    }
}
