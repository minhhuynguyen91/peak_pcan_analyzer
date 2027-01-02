use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::mpsc;

use super::validate_frame;
use crate::script_engine::ScriptEndpoint;
use crate::sim::bus::{AcceptedFrame, SimFrame};
use crate::sim::service::{MonitorHandle, ParticipantHandle, SimulationService};
use crate::state::{SharedStats, WorkerCommand};
use crate::tx_generator::fault::OutboundCanFrame;

const MAX_CAPTURED_MESSAGES: usize = 10_000;
const HEADLESS_ENDPOINT_CAPACITY: usize = 4096;
const HEADLESS_CYCLIC_TICK: Duration = Duration::from_millis(5);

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
    fn api_mode(&self) -> ApiBusMode {
        ApiBusMode::Headless
    }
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
    fn register_script_endpoint(&self) -> Result<ScriptEndpoint, String>;
    fn script_command_sender(&self) -> mpsc::UnboundedSender<WorkerCommand>;
    fn simulation_service(&self) -> Option<SimulationService> {
        None
    }
    fn stats(&self) -> Arc<SharedStats>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApiBusMode {
    Headless,
    Gui,
}

struct ActiveBusBinding {
    service: SimulationService,
    participant: ParticipantHandle,
    generator: Option<ParticipantHandle>,
    monitor: MonitorHandle,
    stop: Arc<AtomicBool>,
    pump_thread: Option<thread::JoinHandle<()>>,
    tx_thread: Option<thread::JoinHandle<()>>,
    participant_id: crate::sim::bus::ParticipantId,
    open_channels: [bool; 2],
    state: Arc<Mutex<SimulationState>>,
}

impl Drop for ActiveBusBinding {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.participant.close();
        if let Some(generator) = &self.generator {
            let _ = generator.close();
        }
        let _ = self.monitor.close();
        if let Some(thread) = self.tx_thread.take() {
            let _ = thread.join();
        }
        if let Some(thread) = self.pump_thread.take() {
            let _ = thread.join();
        }
    }
}

pub struct ApiBusContext {
    mode: ApiBusMode,
    headless_service: Option<SimulationService>,
    active: Mutex<Option<ActiveBusBinding>>,
    stats: Arc<SharedStats>,
}

impl ApiBusContext {
    pub fn headless(stats: Arc<SharedStats>) -> Arc<Self> {
        let headless_service = SimulationService::new();
        Arc::new(Self {
            mode: ApiBusMode::Headless,
            headless_service: Some(headless_service),
            active: Mutex::new(None),
            stats,
        })
    }

    pub fn gui(stats: Arc<SharedStats>) -> Arc<Self> {
        Arc::new(Self {
            mode: ApiBusMode::Gui,
            headless_service: None,
            active: Mutex::new(None),
            stats,
        })
    }

    pub fn mode(&self) -> ApiBusMode {
        self.mode
    }

    pub fn attach_gui_session(
        &self,
        service: &SimulationService,
        open_channels: [bool; 2],
    ) -> Result<(), String> {
        self.attach_binding(service, open_channels, false)
    }

    pub fn detach_gui_session(&self) {
        if let Ok(mut active) = self.active.lock() {
            *active = None;
        }
    }

    fn attach_binding(
        &self,
        service: &SimulationService,
        open_channels: [bool; 2],
        headless_mode: bool,
    ) -> Result<(), String> {
        let state = Arc::new(Mutex::new(SimulationState::default()));
        let capacity = if headless_mode {
            65_536
        } else {
            HEADLESS_ENDPOINT_CAPACITY
        };
        let participant = service
            .register_participant(capacity)
            .map_err(|error| error.to_string())?;
        let generator = if headless_mode {
            Some(
                service
                    .register_participant(HEADLESS_ENDPOINT_CAPACITY)
                    .map_err(|error| error.to_string())?,
            )
        } else {
            None
        };
        let monitor = service
            .register_monitor(capacity)
            .map_err(|error| error.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let pump_stop = Arc::clone(&stop);
        let pump_monitor = monitor.clone();
        let pump_state = Arc::clone(&state);
        let pump_stats = Arc::clone(&self.stats);
        let participant_id = participant.id();
        let pump_thread = thread::Builder::new()
            .name("control-api-sim-monitor".to_string())
            .spawn(move || {
                while !pump_stop.load(Ordering::Relaxed) {
                    match pump_monitor.receive_timeout(Some(Duration::from_millis(50))) {
                        Ok(Some(accepted)) => {
                            capture_accepted(
                                &pump_state,
                                &pump_stats,
                                participant_id,
                                accepted,
                                headless_mode,
                            );
                        }
                        Ok(None) => continue,
                        Err(_) => break,
                    }
                }
            })
            .map_err(|error| error.to_string())?;

        let tx_thread = if let Some(gen_handle) = generator.clone() {
            let tx_stop = Arc::clone(&stop);
            let tx_stats = Arc::clone(&self.stats);
            let tx_state = Arc::clone(&state);
            Some(
                thread::Builder::new()
                    .name("control-api-headless-cyclic-tx".to_string())
                    .spawn(move || {
                        while !tx_stop.load(Ordering::Relaxed) {
                            let due_frames = tx_stats
                                .tx_list
                                .lock()
                                .map(|mut guard| {
                                    guard.collect_due_cyclic(std::time::Instant::now())
                                })
                                .unwrap_or_default();
                            for (channel, id, is_extended, is_fd, data) in due_frames {
                                if tx_stop.load(Ordering::Relaxed) {
                                    break;
                                }
                                let plan = tx_stats.plan_outbound_tx(
                                    OutboundCanFrame::new(channel, id, is_extended, is_fd, data)
                                        .with_brs(is_fd),
                                    open_channels,
                                );
                                for tx in plan.frames {
                                    if plan.fault_tagged {
                                        if let Ok(mut st) = tx_state.lock() {
                                            st.pending_fault_tags.push_back((
                                                tx.channel,
                                                tx.can_id,
                                                tx.data.clone(),
                                            ));
                                        }
                                    }
                                    let _ = gen_handle.send(SimFrame::new(
                                        tx.channel,
                                        tx.can_id,
                                        tx.is_extended,
                                        tx.is_fd,
                                        tx.is_fd && tx.brs,
                                        tx.data,
                                    ));
                                }
                            }
                            thread::sleep(HEADLESS_CYCLIC_TICK);
                        }
                    })
                    .map_err(|error| error.to_string())?,
            )
        } else {
            None
        };

        let mut active = self
            .active
            .lock()
            .map_err(|_| "Control API bus state lock is poisoned")?;
        *active = Some(ActiveBusBinding {
            service: service.clone(),
            participant,
            generator,
            monitor,
            stop,
            pump_thread: Some(pump_thread),
            tx_thread,
            participant_id,
            open_channels,
            state,
        });
        Ok(())
    }
}

fn capture_accepted(
    state: &Arc<Mutex<SimulationState>>,
    stats: &SharedStats,
    participant_id: crate::sim::bus::ParticipantId,
    accepted: AcceptedFrame,
    mirror_to_stats: bool,
) {
    let timestamp_sec = stats.elapsed_sec();
    let timestamp_ms = (timestamp_sec * 1000.0) as u64;
    let direction = if accepted.sender == participant_id {
        "tx"
    } else {
        "rx"
    };
    let channel = accepted.frame.channel;
    let id = accepted.frame.id;
    let is_fd = accepted.frame.is_fd;
    let data = accepted.frame.data;

    let mut fault_tagged = false;
    if let Ok(mut state) = state.lock() {
        if let Some(pos) = state
            .pending_fault_tags
            .iter()
            .position(|(ch, msg_id, msg_data)| *ch == channel && *msg_id == id && *msg_data == data)
        {
            state.pending_fault_tags.remove(pos);
            fault_tagged = true;
        }
        if state.messages.len() >= MAX_CAPTURED_MESSAGES {
            state.messages.pop_front();
        }
        state.messages.push_back(CapturedCanFrame {
            timestamp_ms,
            channel,
            id,
            is_fd,
            dlc: data.len(),
            data: data.clone(),
            direction,
        });
        if direction == "tx" {
            state.tx_frames += 1;
        } else {
            state.rx_frames += 1;
        }
    }

    if mirror_to_stats {
        match (channel, direction == "tx") {
            (1, true) => {
                stats.can1_tx.fetch_add(1, Ordering::Relaxed);
            }
            (1, false) => {
                stats.can1_rx.fetch_add(1, Ordering::Relaxed);
            }
            (2, true) => {
                stats.can2_tx.fetch_add(1, Ordering::Relaxed);
            }
            (2, false) => {
                stats.can2_rx.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
        stats.push_trace(
            crate::filter::TraceFrame::new_can_frame(
                timestamp_sec,
                channel,
                id,
                accepted.frame.is_extended,
                is_fd,
                direction != "tx",
                data,
            )
            .with_fault_tag(fault_tagged),
        );
    }
}

fn channel_is_open(open_channels: [bool; 2], channel: u8) -> bool {
    match channel {
        1 => open_channels[0],
        2 => open_channels[1],
        _ => false,
    }
}

impl SimulationBackend for ApiBusContext {
    fn simulation_service(&self) -> Option<SimulationService> {
        self.active
            .lock()
            .ok()
            .and_then(|active| active.as_ref().map(|binding| binding.service.clone()))
    }

    fn api_mode(&self) -> ApiBusMode {
        self.mode
    }

    fn start(&self) -> Result<(), String> {
        if self.mode == ApiBusMode::Gui {
            return Err("a GUI simulation or hardware measurement is already active".to_string());
        }
        let service = self
            .headless_service
            .as_ref()
            .ok_or_else(|| "headless simulation service is unavailable".to_string())?;
        if self.active.lock().map(|g| g.is_some()).unwrap_or(false) {
            return Ok(());
        }
        service
            .start(true, true)
            .map_err(|error| error.to_string())?;
        self.stats.reset_counters();
        if let Ok(mut bus_stats) = self.stats.bus_stats.lock() {
            bus_stats.reset_all();
        }
        self.stats.reset_env_vars_on_restart();
        self.stats.set_error(None);
        self.stats.is_running.store(true, Ordering::Relaxed);
        self.attach_binding(service, [true, true], true)?;
        Ok(())
    }

    fn stop(&self) -> Result<(), String> {
        if self.mode == ApiBusMode::Gui {
            return Err("GUI measurements must be stopped from the GUI".to_string());
        }
        self.stats.is_running.store(false, Ordering::Relaxed);
        if let Some(service) = self.headless_service.as_ref() {
            let _ = service.stop();
        }
        if let Ok(mut active) = self.active.lock() {
            *active = None;
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<SimulationSnapshot, String> {
        let active = self
            .active
            .lock()
            .map_err(|_| "Control API bus state lock is poisoned")?;
        let Some(binding) = active.as_ref() else {
            return Ok(SimulationSnapshot {
                sim_running: false,
                tx_frames: 0,
                rx_frames: 0,
                frames_captured: 0,
            });
        };
        let state = binding
            .state
            .lock()
            .map_err(|_| "Control API capture state lock is poisoned")?;
        Ok(SimulationSnapshot {
            sim_running: true,
            tx_frames: state.tx_frames,
            rx_frames: state.rx_frames,
            frames_captured: state.messages.len(),
        })
    }

    fn send_frame(&self, channel: u8, id: u32, is_fd: bool, data: Vec<u8>) -> Result<(), String> {
        validate_frame(channel, id, is_fd, &data).map_err(|_| "invalid CAN frame".to_string())?;
        let active = self
            .active
            .lock()
            .map_err(|_| "Control API bus state lock is poisoned")?;
        let binding = active.as_ref().ok_or_else(|| {
            if self.mode == ApiBusMode::Gui {
                "GUI measurement is not running".to_string()
            } else {
                "simulation is stopped; start it before sending frames".to_string()
            }
        })?;
        if !channel_is_open(binding.open_channels, channel) {
            return Err(format!(
                "channel {channel} is disabled or not configured for CAN"
            ));
        }
        let plan = self.stats.plan_outbound_tx(
            OutboundCanFrame::new(channel, id, id > 0x7FF, is_fd, data).with_brs(is_fd),
            binding.open_channels,
        );
        for frame in plan.frames {
            binding
                .participant
                .send(SimFrame::new(
                    frame.channel,
                    frame.can_id,
                    frame.is_extended,
                    frame.is_fd,
                    is_fd && frame.brs,
                    frame.data,
                ))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn messages(
        &self,
        limit: usize,
        id: Option<u32>,
        channel: Option<u8>,
    ) -> Result<MessageQuery, String> {
        let active = self
            .active
            .lock()
            .map_err(|_| "Control API bus state lock is poisoned")?;
        let Some(binding) = active.as_ref() else {
            return Ok(MessageQuery {
                messages: Vec::new(),
                count: 0,
            });
        };
        let state = binding
            .state
            .lock()
            .map_err(|_| "Control API capture state lock is poisoned")?;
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
        let active = self
            .active
            .lock()
            .map_err(|_| "Control API bus state lock is poisoned")?;
        let Some(binding) = active.as_ref() else {
            return Ok(0);
        };
        let mut state = binding
            .state
            .lock()
            .map_err(|_| "Control API capture state lock is poisoned")?;
        let cleared = state.messages.len();
        state.messages.clear();
        state.tx_frames = 0;
        state.rx_frames = 0;
        Ok(cleared)
    }

    fn register_script_endpoint(&self) -> Result<ScriptEndpoint, String> {
        let service = self.simulation_service().ok_or_else(|| {
            if self.mode == ApiBusMode::Gui {
                "GUI measurement is not running".to_string()
            } else {
                "simulation is stopped; start it before sending frames".to_string()
            }
        })?;
        let participant = service
            .register_participant(1024)
            .map_err(|error| error.to_string())?;
        Ok(ScriptEndpoint::simulation_with_faults(
            participant,
            Arc::clone(&self.stats),
        ))
    }

    fn script_command_sender(&self) -> mpsc::UnboundedSender<WorkerCommand> {
        tokio::sync::mpsc::unbounded_channel().0
    }

    fn stats(&self) -> Arc<SharedStats> {
        Arc::clone(&self.stats)
    }
}

#[derive(Default)]
struct SimulationState {
    tx_frames: u64,
    rx_frames: u64,
    messages: VecDeque<CapturedCanFrame>,
    pending_fault_tags: VecDeque<(u8, u32, Vec<u8>)>,
}

#[cfg(test)]
mod stress_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn gui_api_endpoint_exchanges_isotp_with_external_participant() {
        let stats = Arc::new(SharedStats::default());
        let context = ApiBusContext::gui(Arc::clone(&stats));
        let service = SimulationService::new();
        service.start(true, true).unwrap();
        context.attach_gui_session(&service, [true, true]).unwrap();

        let ecu = service.register_participant(64).unwrap();
        let ecu_thread = std::thread::spawn(move || {
            let request = ecu
                .receive_timeout(Some(Duration::from_secs(1)))
                .unwrap()
                .expect("ecu receives API ISO-TP request");
            assert_eq!(request.frame.id, 0x7E0);
            ecu.send(SimFrame::new(
                1,
                0x7E8,
                false,
                false,
                false,
                vec![5, 0x62, 0xF1, 0x90, 0x00, 0x00],
            ))
            .unwrap();
        });

        let endpoint = context.register_script_endpoint().unwrap();
        let cancel = AtomicBool::new(false);
        let response = crate::script_engine::request_isotp_payload_on_endpoint(
            &endpoint,
            &cancel,
            1,
            false,
            0x7E0,
            0x7E8,
            &[0x22, 0xF1, 0x90],
            Duration::from_secs(1),
        )
        .unwrap();

        ecu_thread.join().unwrap();
        assert_eq!(response, vec![0x62, 0xF1, 0x90, 0x00, 0x00]);
        context.detach_gui_session();
        service.stop().unwrap();
    }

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
        let backend = ApiBusContext::headless(Arc::clone(&stats));
        backend.start().unwrap();

        let payload = vec![0xAA; 64];
        for i in 0..50_000u32 {
            backend
                .send_frame(1, 0x100 + (i & 0x7F), true, payload.clone())
                .unwrap();
        }
        // Wait for simulation monitor to drain the first 50k frames
        while stats.can1_tx.load(std::sync::atomic::Ordering::Relaxed) < 50_000 {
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
        while stats.can1_tx.load(std::sync::atomic::Ordering::Relaxed) < 200_000 {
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
