use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::control_api::SharedScriptController;
use crate::filter::TraceFrame;
use crate::isotp::{IsoTpReceive, IsoTpTransport};
use crate::script_engine::{ScriptEntry, SimulationScriptRunner};
use crate::sim::bus::{AcceptedFrame, ParticipantId, SimFrame};
use crate::sim::service::{MonitorHandle, ParticipantHandle, SimServiceError, SimulationService};
use crate::state::{CanMessage, ChannelProtocol, SharedStats};
use crate::tx_generator::fault::OutboundCanFrame;

use super::toolbar::{parse_can_arb_bitrate, parse_can_data_bitrate};

const GUI_ENDPOINT_CAPACITY: usize = 4096;
const MONITOR_POLL_TIMEOUT: Duration = Duration::from_millis(50);
const PERIODIC_TX_TICK: Duration = Duration::from_millis(5);

/// Cloneable handle for GUI TX Generator and Fault Trigger Now to publish
/// frames through the active simulation's generator participant.
#[derive(Clone)]
pub struct SimulationGeneratorHandle {
    stats: Arc<SharedStats>,
    generator: ParticipantHandle,
    open_channels: [bool; 2],
}

/// Cloneable handle for UDS traffic from the GUI diagnostics panel.
#[derive(Clone)]
pub struct SimulationDiagnosticsHandle {
    diagnostics: ParticipantHandle,
    stats: Arc<SharedStats>,
    open_channels: [bool; 2],
}

impl SimulationDiagnosticsHandle {
    pub fn participant_id(&self) -> ParticipantId {
        self.diagnostics.id()
    }

    pub fn send_uds_payload(
        &self,
        cancel: &AtomicBool,
        channel: u8,
        is_fd: bool,
        tx_id: u32,
        rx_id: u32,
        payload: &[u8],
    ) -> Result<(), String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("Diagnostic request stopped by user".to_string());
        }
        crate::isotp::send_isotp_payload_via(self, cancel, channel, is_fd, tx_id, rx_id, payload)
    }

    pub fn receive_uds_payload(
        &self,
        cancel: &AtomicBool,
        channel: u8,
        is_fd: bool,
        tx_id: u32,
        rx_id: u32,
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        crate::isotp::receive_isotp_payload_via(self, cancel, channel, is_fd, tx_id, rx_id, timeout)
    }

    pub fn request_uds_payload(
        &self,
        cancel: &AtomicBool,
        channel: u8,
        is_fd: bool,
        tx_id: u32,
        rx_id: u32,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        crate::isotp::request_isotp_payload_via(
            self, cancel, channel, is_fd, tx_id, rx_id, payload, timeout,
        )
    }
}

impl IsoTpTransport for SimulationDiagnosticsHandle {
    fn send_frame(
        &self,
        channel: u8,
        id: u32,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    ) -> Result<(), String> {
        if !channel_is_open(self.open_channels, channel) {
            return Err(format!(
                "Diagnostic TX failed: Channel {channel} is disabled or not configured for CAN."
            ));
        }
        let is_extended = id > 0x7FF;
        let brs = is_fd && brs;
        submit_with_faults(
            &self.stats,
            &self.diagnostics,
            self.open_channels,
            OutboundCanFrame::new(channel, id, is_extended, is_fd, data).with_brs(brs),
        )
    }

    fn receive_frame(&self, timeout: Duration) -> IsoTpReceive {
        match self.diagnostics.receive_timeout(Some(timeout)) {
            Ok(Some(frame)) => IsoTpReceive::Frame(CanMessage {
                id: frame.frame.id,
                dlc: frame.frame.data.len(),
                data: frame.frame.data,
                channel: frame.frame.channel,
            }),
            Ok(None) => IsoTpReceive::Timeout,
            Err(error) => IsoTpReceive::Closed(error.to_string()),
        }
    }
}

impl SimulationGeneratorHandle {
    pub fn generator_id(&self) -> ParticipantId {
        self.generator.id()
    }

    /// Runs the shared pre-acceptance fault pipeline once and sends resulting
    /// frames through the generator participant.
    pub fn send_frame(&self, frame: OutboundCanFrame) -> Result<(), String> {
        if !channel_is_open(self.open_channels, frame.channel) {
            return Err(format!(
                "TX failed: Channel {} is disabled or not configured for CAN.",
                frame.channel
            ));
        }
        submit_with_faults(&self.stats, &self.generator, self.open_channels, frame)
    }

    /// Sends an already-fault-processed frame (e.g. from `trigger_rule_now`)
    /// through the generator participant.
    pub fn send_raw(&self, frame: &OutboundCanFrame) -> Result<(), String> {
        if !channel_is_open(self.open_channels, frame.channel) {
            return Err(format!(
                "TX failed: Channel {} is disabled or not configured for CAN.",
                frame.channel
            ));
        }
        self.generator
            .send(SimFrame::new(
                frame.channel,
                frame.can_id,
                frame.is_extended,
                frame.is_fd,
                frame.brs,
                frame.data.clone(),
            ))
            .map_err(|err| format!("Simulation TX failed on Channel {}: {err}", frame.channel))
    }
}

fn channel_is_open(open_channels: [bool; 2], channel: u8) -> bool {
    match channel {
        1 => open_channels[0],
        2 => open_channels[1],
        _ => false,
    }
}

fn clear_tx_last_sent(stats: &SharedStats) {
    if let Ok(mut tx_list) = stats.tx_list.lock() {
        for entry in &mut tx_list.can1_entries {
            entry.last_sent = None;
        }
        for entry in &mut tx_list.can2_entries {
            entry.last_sent = None;
        }
    }
}

fn submit_with_faults(
    stats: &SharedStats,
    participant: &ParticipantHandle,
    open_channels: [bool; 2],
    frame: OutboundCanFrame,
) -> Result<(), String> {
    let plan = stats.plan_outbound_tx(frame, open_channels);
    for tx in plan.frames {
        participant
            .send(SimFrame::new(
                tx.channel,
                tx.can_id,
                tx.is_extended,
                tx.is_fd,
                tx.brs,
                tx.data,
            ))
            .map_err(|err| format!("Simulation TX failed on Channel {}: {err}", tx.channel))?;
    }
    Ok(())
}

/// Configuration snapshot used to start a [`GuiSimulationSession`].
#[derive(Clone)]
pub struct GuiSimulationConfig<'a> {
    pub can1_enabled: bool,
    pub can2_enabled: bool,
    pub can1_protocol: ChannelProtocol,
    pub can2_protocol: ChannelProtocol,
    pub can1_bitrate: &'a str,
    pub can2_bitrate: &'a str,
    pub control_bus: Option<Arc<crate::control_api::ApiBusContext>>,
}

/// Owns the active GUI-driven [`SimulationService`] session, dedicated GUI TX
/// participant, bus monitor handle, and background monitor pump thread.
pub struct GuiSimulationSession {
    service: SimulationService,
    tx: ParticipantHandle,
    generator: ParticipantHandle,
    diagnostics: ParticipantHandle,
    monitor: MonitorHandle,
    script_ctrl: SharedScriptController,
    script_runner: SimulationScriptRunner,
    pump_stop: Arc<AtomicBool>,
    pump_thread: Option<JoinHandle<()>>,
    tx_stop: Arc<AtomicBool>,
    tx_thread: Option<JoinHandle<()>>,
    stats: Arc<SharedStats>,
    can1_can_enabled: bool,
    can2_can_enabled: bool,
    stopped: bool,
    control_bus: Option<Arc<crate::control_api::ApiBusContext>>,
}

impl GuiSimulationSession {
    /// Starts a new simulation session, registers the GUI TX participant and
    /// monitor, resets counters/bus_stats, and spawns the monitor pump thread.
    pub fn start(
        config: GuiSimulationConfig<'_>,
        stats: Arc<SharedStats>,
        script_ctrl: SharedScriptController,
    ) -> Result<Self, String> {
        let can1_can_enabled = config.can1_enabled && config.can1_protocol == ChannelProtocol::Can;
        let can2_can_enabled = config.can2_enabled && config.can2_protocol == ChannelProtocol::Can;

        let service = SimulationService::new();
        service
            .start(config.can1_enabled, config.can2_enabled)
            .map_err(|err| format!("Failed to start simulation service: {err}"))?;
        if let Some(control_bus) = config.control_bus.as_ref() {
            control_bus.attach_gui_session(&service, [can1_can_enabled, can2_can_enabled])?;
        }

        let tx = match service.register_participant(GUI_ENDPOINT_CAPACITY) {
            Ok(handle) => handle,
            Err(err) => {
                let _ = service.stop();
                return Err(format!("Failed to register GUI TX participant: {err}"));
            }
        };

        let generator = match service.register_participant(GUI_ENDPOINT_CAPACITY) {
            Ok(handle) => handle,
            Err(err) => {
                let _ = tx.close();
                let _ = service.stop();
                return Err(format!(
                    "Failed to register simulation generator participant: {err}"
                ));
            }
        };

        let diagnostics = match service.register_participant(GUI_ENDPOINT_CAPACITY) {
            Ok(handle) => handle,
            Err(err) => {
                let _ = generator.close();
                let _ = tx.close();
                let _ = service.stop();
                return Err(format!(
                    "Failed to register simulation diagnostics participant: {err}"
                ));
            }
        };

        let monitor = match service.register_monitor(GUI_ENDPOINT_CAPACITY) {
            Ok(handle) => handle,
            Err(err) => {
                let _ = diagnostics.close();
                let _ = generator.close();
                let _ = tx.close();
                let _ = service.stop();
                return Err(format!("Failed to register simulation monitor: {err}"));
            }
        };

        // Mirror hardware start setup without emitting WorkerCommand::StartMeasurement.
        stats.reset_counters();
        if let Ok(mut bus_stats) = stats.bus_stats.lock() {
            bus_stats.reset_all();
            if can1_can_enabled {
                if let Some(ch) = bus_stats.channel_mut(0) {
                    ch.set_bitrates(
                        parse_can_arb_bitrate(config.can1_bitrate),
                        parse_can_data_bitrate(config.can1_bitrate),
                    );
                }
            }
            if can2_can_enabled {
                if let Some(ch) = bus_stats.channel_mut(1) {
                    ch.set_bitrates(
                        parse_can_arb_bitrate(config.can2_bitrate),
                        parse_can_data_bitrate(config.can2_bitrate),
                    );
                }
            }
        }
        clear_tx_last_sent(&stats);
        stats.reset_env_vars_on_restart();
        stats.set_error(None);
        stats.is_running.store(true, Ordering::Relaxed);

        let pump_stop = Arc::new(AtomicBool::new(false));
        let pump_monitor = monitor.clone();
        let pump_stats = Arc::clone(&stats);
        let pump_stop_flag = Arc::clone(&pump_stop);
        let tx_participant_id = tx.id();
        let generator_participant_id = generator.id();
        let diagnostics_participant_id = diagnostics.id();

        let pump_thread = match thread::Builder::new()
            .name("sim-gui-monitor-pump".to_string())
            .spawn(move || {
                run_monitor_pump(
                    pump_monitor,
                    pump_stats,
                    pump_stop_flag,
                    tx_participant_id,
                    generator_participant_id,
                    diagnostics_participant_id,
                );
            }) {
            Ok(handle) => handle,
            Err(err) => {
                stats.is_running.store(false, Ordering::Relaxed);
                let _ = monitor.close();
                let _ = diagnostics.close();
                let _ = generator.close();
                let _ = tx.close();
                let _ = service.stop();
                return Err(format!("Failed to spawn simulation monitor pump: {err}"));
            }
        };

        let tx_stop = Arc::new(AtomicBool::new(false));
        let periodic_stats = Arc::clone(&stats);
        let periodic_generator = generator.clone();
        let periodic_diagnostics = diagnostics.clone();
        let periodic_stop_flag = Arc::clone(&tx_stop);
        let open_channels = [can1_can_enabled, can2_can_enabled];

        let tx_thread = match thread::Builder::new()
            .name("sim-gui-periodic-tx".to_string())
            .spawn(move || {
                run_periodic_tx_loop(
                    periodic_stats,
                    periodic_generator,
                    periodic_diagnostics,
                    periodic_stop_flag,
                    open_channels,
                );
            }) {
            Ok(handle) => handle,
            Err(err) => {
                stats.is_running.store(false, Ordering::Relaxed);
                pump_stop.store(true, Ordering::Relaxed);
                let _ = service.stop();
                let _ = pump_thread.join();
                let _ = monitor.close();
                let _ = diagnostics.close();
                let _ = generator.close();
                let _ = tx.close();
                return Err(format!(
                    "Failed to spawn simulation periodic TX loop: {err}"
                ));
            }
        };

        let script_runner = SimulationScriptRunner::new(
            service.clone(),
            Arc::clone(&stats),
            Arc::clone(&script_ctrl),
        );

        Ok(Self {
            service,
            tx,
            generator,
            diagnostics,
            monitor,
            script_ctrl,
            script_runner,
            pump_stop,
            pump_thread: Some(pump_thread),
            tx_stop,
            tx_thread: Some(tx_thread),
            stats,
            can1_can_enabled,
            can2_can_enabled,
            stopped: false,
            control_bus: config.control_bus.clone(),
        })
    }

    pub fn service(&self) -> &SimulationService {
        &self.service
    }

    pub fn register_participant(
        &self,
        capacity: usize,
    ) -> Result<ParticipantHandle, SimServiceError> {
        self.service.register_participant(capacity)
    }

    /// Attaches a script VM as a distinct participant on the active simulation
    /// session.
    pub fn start_script(&self, script: &ScriptEntry) -> Result<ParticipantHandle, String> {
        self.script_runner
            .start(script)
            .map_err(|err| format!("Failed to start simulation script '{}': {err}", script.name))
    }

    pub fn generator_handle(&self) -> SimulationGeneratorHandle {
        SimulationGeneratorHandle {
            stats: Arc::clone(&self.stats),
            generator: self.generator.clone(),
            open_channels: [self.can1_can_enabled, self.can2_can_enabled],
        }
    }

    pub fn diagnostics_handle(&self) -> SimulationDiagnosticsHandle {
        SimulationDiagnosticsHandle {
            diagnostics: self.diagnostics.clone(),
            stats: Arc::clone(&self.stats),
            open_channels: [self.can1_can_enabled, self.can2_can_enabled],
        }
    }

    /// Transmits a Quick TX test frame on the requested CAN channel using the
    /// same frame format as hardware `SendTestFrame`, routed through the shared
    /// fault-injection pipeline.
    pub fn send_quick_tx(&self, channel: u8) -> Result<(), String> {
        let open_channels = [self.can1_can_enabled, self.can2_can_enabled];
        if !(1..=2).contains(&channel) {
            return Err(format!(
                "Quick TX failed: invalid CAN channel {channel} (expected 1 or 2)."
            ));
        }
        if !channel_is_open(open_channels, channel) {
            return Err(format!(
                "Quick TX failed: Channel {channel} is disabled or not configured for CAN."
            ));
        }

        let id = if channel == 1 { 0x101 } else { 0x102 };
        let payload = vec![channel, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00];
        let frame = OutboundCanFrame::new(channel, id, false, true, payload).with_brs(true);
        submit_with_faults(&self.stats, &self.tx, open_channels, frame)
    }

    /// Stops all periodic TX timers, stops attached simulation scripts, stops
    /// the simulation service, joins background threads, and closes all GUI
    /// handles. Idempotent.
    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        if let Some(control_bus) = self.control_bus.as_ref() {
            control_bus.detach_gui_session();
        }
        self.stats.is_running.store(false, Ordering::Relaxed);
        let running_scripts: Vec<Arc<AtomicBool>> = if let Ok(ctrl) = self.script_ctrl.lock() {
            ctrl.scripts
                .iter()
                .map(|script| {
                    script.stop();
                    Arc::clone(&script.is_running)
                })
                .collect()
        } else {
            Vec::new()
        };
        self.tx_stop.store(true, Ordering::Relaxed);
        self.pump_stop.store(true, Ordering::Relaxed);
        let _ = self.service.stop();
        if let Some(handle) = self.tx_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.pump_thread.take() {
            let _ = handle.join();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while running_scripts
            .iter()
            .any(|flag| flag.load(Ordering::Relaxed))
            && std::time::Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(5));
        }
        let _ = self.tx.close();
        let _ = self.generator.close();
        let _ = self.diagnostics.close();
        let _ = self.monitor.close();
        clear_tx_last_sent(&self.stats);
        if let Ok(mut start) = self.stats.measurement_start.lock() {
            *start = None;
        }
    }
}

impl Drop for GuiSimulationSession {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_periodic_tx_loop(
    stats: Arc<SharedStats>,
    generator: ParticipantHandle,
    diagnostics: ParticipantHandle,
    tx_stop: Arc<AtomicBool>,
    open_channels: [bool; 2],
) {
    let diagnostics_handle = SimulationDiagnosticsHandle {
        diagnostics,
        stats: Arc::clone(&stats),
        open_channels,
    };
    let mut tester_next = [None::<std::time::Instant>; 2];
    let mut dtc_next = [None::<std::time::Instant>; 2];
    let never_cancel = AtomicBool::new(false);
    while !tx_stop.load(Ordering::Relaxed) {
        let due_frames = stats
            .tx_list
            .lock()
            .map(|mut g| g.collect_due_cyclic(std::time::Instant::now()))
            .unwrap_or_default();

        for (channel, id, is_extended, is_fd, data) in due_frames {
            if tx_stop.load(Ordering::Relaxed) {
                break;
            }
            if !channel_is_open(open_channels, channel) {
                continue;
            }
            let frame = OutboundCanFrame::new(channel, id, is_extended, is_fd, data);
            if submit_with_faults(&stats, &generator, open_channels, frame).is_err() {
                return;
            }
        }

        let now = std::time::Instant::now();
        if let Ok(diag) = stats.diagnostics.lock() {
            for (index, channel) in [1u8, 2u8].into_iter().enumerate() {
                if !channel_is_open(open_channels, channel) {
                    tester_next[index] = None;
                    dtc_next[index] = None;
                    continue;
                }
                let Some(state) = diag.channel_state(channel) else {
                    continue;
                };

                if state.tester_present.enabled {
                    let interval =
                        Duration::from_millis(u64::from(state.tester_present.interval_ms.max(1)));
                    if tester_next[index].map_or(true, |next| now >= next) {
                        let subfunction = match state.tester_present.subfunction {
                            crate::state::TesterPresentSubfunction::Standard => 0x00,
                            crate::state::TesterPresentSubfunction::SuppressPositiveResponse => {
                                0x80
                            }
                        };
                        let tx_id = match state.tester_present.addressing {
                            crate::state::UdsAddressing::Physical => state.req_id,
                            crate::state::UdsAddressing::Functional => state.transport.func_can_id,
                        };
                        let _ = diagnostics_handle.send_uds_payload(
                            &never_cancel,
                            channel,
                            state.is_fd,
                            tx_id,
                            state.resp_id,
                            &[0x3E, subfunction],
                        );
                        tester_next[index] = Some(now + interval);
                    }
                } else {
                    tester_next[index] = None;
                }

                if state.dtc_state.dtc_cyclic.enabled {
                    let interval = Duration::from_millis(u64::from(
                        state.dtc_state.dtc_cyclic.interval_ms.max(1),
                    ));
                    if dtc_next[index].map_or(true, |next| now >= next) {
                        let _ = diagnostics_handle.send_uds_payload(
                            &never_cancel,
                            channel,
                            state.is_fd,
                            state.req_id,
                            state.resp_id,
                            &[0x19, 0x02, state.dtc_state.filter_mask],
                        );
                        dtc_next[index] = Some(now + interval);
                    }
                } else {
                    dtc_next[index] = None;
                }
            }
        }

        thread::sleep(PERIODIC_TX_TICK);
    }
}

fn run_monitor_pump(
    monitor: MonitorHandle,
    stats: Arc<SharedStats>,
    pump_stop: Arc<AtomicBool>,
    tx_participant_id: ParticipantId,
    generator_participant_id: ParticipantId,
    diagnostics_participant_id: ParticipantId,
) {
    while !pump_stop.load(Ordering::Relaxed) {
        match monitor.receive_timeout(Some(MONITOR_POLL_TIMEOUT)) {
            Ok(Some(accepted)) => {
                record_accepted_frame(
                    &stats,
                    tx_participant_id,
                    generator_participant_id,
                    diagnostics_participant_id,
                    accepted,
                );
            }
            Ok(None) => continue,
            Err(
                SimServiceError::EndpointClosed
                | SimServiceError::NoActiveSession
                | SimServiceError::StaleSession { .. }
                | SimServiceError::WorkerUnavailable,
            ) => break,
            Err(_) => break,
        }
    }
}

fn record_accepted_frame(
    stats: &SharedStats,
    tx_participant_id: ParticipantId,
    generator_participant_id: ParticipantId,
    diagnostics_participant_id: ParticipantId,
    accepted: AcceptedFrame,
) {
    let elapsed_sec = stats.elapsed_sec();
    let is_rx = accepted.sender != tx_participant_id
        && accepted.sender != generator_participant_id
        && accepted.sender != diagnostics_participant_id;
    let channel = accepted.frame.channel;
    let id = accepted.frame.id;
    let is_extended = accepted.frame.is_extended;
    let is_fd = accepted.frame.is_fd;
    let brs = accepted.frame.brs;
    let payload_len = accepted.frame.data.len();

    match (channel, is_rx) {
        (1, true) => {
            stats.can1_rx.fetch_add(1, Ordering::Relaxed);
        }
        (1, false) => {
            stats.can1_tx.fetch_add(1, Ordering::Relaxed);
        }
        (2, true) => {
            stats.can2_rx.fetch_add(1, Ordering::Relaxed);
        }
        (2, false) => {
            stats.can2_tx.fetch_add(1, Ordering::Relaxed);
        }
        _ => {}
    }

    stats.push_trace(TraceFrame::new_can_frame(
        elapsed_sec,
        channel,
        id,
        is_extended,
        is_fd,
        is_rx,
        accepted.frame.data,
    ));

    let timestamp_us = (elapsed_sec * 1_000_000.0) as u64;
    if let Ok(mut bus_stats) = stats.bus_stats.lock() {
        if let Some(ch) = bus_stats.channel_mut((channel as usize).saturating_sub(1)) {
            ch.record_frame(
                id,
                is_extended,
                is_fd,
                brs,
                payload_len,
                timestamp_us,
                false,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use tokio::sync::mpsc;

    use super::*;
    use crate::script_engine::ScriptController;
    use crate::tx_generator::fault::{FaultKind, FaultRule, FaultStore, InjectionDuration};
    use crate::ui::fault_panel::{trigger_rule_now, FaultTargetOption, TargetSource};
    use crate::ui::{MeasurementMode, PcanProFdApp};

    #[test]
    fn diagnostic_participant_round_trips_uds_against_external_participant() {
        let (mut app, mut cmd_rx) = make_sim_app();
        app.start_simulation().unwrap();

        let ecu = app
            .sim_session
            .as_ref()
            .unwrap()
            .register_participant(64)
            .unwrap();
        let ecu_for_thread = ecu.clone();
        let ecu_thread = std::thread::spawn(move || {
            let request = ecu_for_thread
                .receive_timeout(Some(Duration::from_secs(1)))
                .unwrap()
                .expect("ECU should receive diagnostic request");
            assert_eq!(request.frame.id, 0x7E0);
            assert_eq!(&request.frame.data[..4], &[3, 0x22, 0xF1, 0x90]);
            ecu_for_thread
                .send(SimFrame::new(
                    1,
                    0x7E8,
                    false,
                    false,
                    false,
                    vec![4, 0x62, 0xF1, 0x90, 0x01],
                ))
                .unwrap();
        });

        let diagnostics = app.sim_session.as_ref().unwrap().diagnostics_handle();
        let cancel = AtomicBool::new(false);
        let response = diagnostics
            .request_uds_payload(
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
        assert_eq!(response, vec![0x62, 0xF1, 0x90, 0x01]);
        assert!(cmd_rx.try_recv().is_err());
        app.stop_simulation();
    }

    fn make_sim_app() -> (
        PcanProFdApp,
        mpsc::UnboundedReceiver<crate::state::WorkerCommand>,
    ) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let stats = Arc::new(SharedStats::default());
        let scripts = Arc::new(Mutex::new(ScriptController::default()));
        let mut app = PcanProFdApp::new(cmd_tx, stats, scripts);
        app.mode = MeasurementMode::Simulation;
        (app, cmd_rx)
    }

    fn wait_for_trace_count(stats: &SharedStats, expected: usize) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if stats.trace_frames.lock().unwrap().len() >= expected {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "timed out waiting for {expected} trace frames (got {})",
            stats.trace_frames.lock().unwrap().len()
        );
    }

    #[test]
    fn simulation_start_quick_tx_updates_trace_counters_and_bus_stats_without_worker_commands() {
        let (mut app, mut cmd_rx) = make_sim_app();
        app.start_simulation().unwrap();
        assert!(app.stats.is_running.load(Ordering::Relaxed));

        app.send_quick_tx(1).unwrap();
        app.send_quick_tx(2).unwrap();

        wait_for_trace_count(&app.stats, 2);

        let frames: Vec<TraceFrame> = app
            .stats
            .trace_frames
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].channel, 1);
        assert_eq!(frames[0].id, 0x101);
        assert!(!frames[0].is_rx);
        assert!(frames[0].is_fd);
        assert_eq!(
            frames[0].data,
            vec![1, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00]
        );

        assert_eq!(frames[1].channel, 2);
        assert_eq!(frames[1].id, 0x102);
        assert!(!frames[1].is_rx);
        assert!(frames[1].is_fd);
        assert_eq!(
            frames[1].data,
            vec![2, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00]
        );

        assert_eq!(app.stats.can1_tx.load(Ordering::Relaxed), 1);
        assert_eq!(app.stats.can2_tx.load(Ordering::Relaxed), 1);
        assert_eq!(app.stats.can1_rx.load(Ordering::Relaxed), 0);
        assert_eq!(app.stats.can2_rx.load(Ordering::Relaxed), 0);

        let bs = app.stats.bus_stats.lock().unwrap();
        assert_eq!(bs.channel(0).unwrap().total_frames, 1);
        assert_eq!(bs.channel(1).unwrap().total_frames, 1);
        drop(bs);

        assert!(
            cmd_rx.try_recv().is_err(),
            "simulation start and quick TX must never emit WorkerCommands"
        );

        app.stop_simulation();
        assert!(!app.stats.is_running.load(Ordering::Relaxed));
    }

    #[test]
    fn quick_tx_rejects_disabled_or_lin_channels() {
        let (mut app, mut cmd_rx) = make_sim_app();
        app.can2_enabled = false;
        app.can1_protocol = ChannelProtocol::Lin;
        app.start_simulation().unwrap();

        let err1 = app.send_quick_tx(1).unwrap_err();
        assert!(err1.contains("disabled or not configured for CAN"));
        let err2 = app.send_quick_tx(2).unwrap_err();
        assert!(err2.contains("disabled or not configured for CAN"));
        assert!(cmd_rx.try_recv().is_err());

        app.stop_simulation();
    }

    #[test]
    fn reset_counters_clears_trace_counters_and_bus_stats_mid_session() {
        let (mut app, _cmd_rx) = make_sim_app();
        app.start_simulation().unwrap();
        app.send_quick_tx(1).unwrap();
        wait_for_trace_count(&app.stats, 1);

        app.reset_measurement_counters();

        assert!(app.stats.is_running.load(Ordering::Relaxed));
        assert!(app.stats.trace_frames.lock().unwrap().is_empty());
        assert_eq!(app.stats.can1_tx.load(Ordering::Relaxed), 0);
        assert_eq!(app.stats.can2_tx.load(Ordering::Relaxed), 0);
        assert_eq!(
            app.stats
                .bus_stats
                .lock()
                .unwrap()
                .channel(0)
                .unwrap()
                .total_frames,
            0
        );

        // Session remains active and continues recording new frames after reset.
        app.send_quick_tx(2).unwrap();
        wait_for_trace_count(&app.stats, 1);
        assert_eq!(app.stats.can2_tx.load(Ordering::Relaxed), 1);

        app.stop_simulation();
    }

    #[test]
    fn stop_and_restart_produces_clean_session_with_no_stale_traffic() {
        let (mut app, _cmd_rx) = make_sim_app();
        app.start_simulation().unwrap();
        app.send_quick_tx(1).unwrap();
        wait_for_trace_count(&app.stats, 1);

        app.stop_simulation();
        assert!(!app.stats.is_running.load(Ordering::Relaxed));
        assert!(app.sim_session.is_none());

        app.start_simulation().unwrap();
        thread::sleep(Duration::from_millis(60));
        assert!(
            app.stats.trace_frames.lock().unwrap().is_empty(),
            "restarted session must not contain stale frames from previous run"
        );
        assert_eq!(app.stats.can1_tx.load(Ordering::Relaxed), 0);

        app.send_quick_tx(2).unwrap();
        wait_for_trace_count(&app.stats, 1);
        let frames = app.stats.trace_frames.lock().unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames.iter().next().unwrap().channel, 2);
        drop(frames);

        app.stop_simulation();
    }

    #[test]
    fn simulation_gating_guards_prevent_worker_commands() {
        let (mut app, mut cmd_rx) = make_sim_app();

        // Fault Trigger Now guard
        let target = FaultTargetOption {
            source: TargetSource::TxGenerator { tx_index: 0 },
            channel: 1,
            can_id: 0x123,
            is_extended: false,
            is_fd: false,
            dlc: 8,
            message_name: "Test".to_string(),
            label: "Ch A · 0x123".to_string(),
            sample_payload: vec![0; 8],
            detected_crc_byte: None,
            detected_counter: None,
            byte_signals: Vec::new(),
            cycle_time_ms: Some(100),
        };
        let mut store = FaultStore::default();
        store.rules.push(FaultRule::new(
            1,
            "Test".to_string(),
            1,
            0x123,
            false,
            FaultKind::DropFrame,
            InjectionDuration::Continuous,
        ));
        trigger_rule_now(
            1,
            &[target],
            &app.cmd_tx,
            &app.stats,
            &mut store,
            true,
            None,
        );

        // LIN scheduler tick guard
        app.lin_scheduler.running = true;
        app.tick_lin_scheduler(&eframe::egui::Context::default());
        assert!(app.stats.trace_frames.lock().unwrap().is_empty());

        assert!(
            cmd_rx.try_recv().is_err(),
            "gated actions in simulation must not emit WorkerCommands"
        );
    }

    #[test]
    fn periodic_tx_list_and_fault_rules_reproduce_in_trace_and_stop_clears_timers() {
        let (mut app, mut cmd_rx) = make_sim_app();
        {
            let mut tx_list = app.stats.tx_list.lock().unwrap();
            let entry = &mut tx_list.can1_entries[0];
            entry.id = 0x321;
            entry.is_extended = false;
            entry.is_fd = false;
            entry.dlc = 8;
            entry.data = vec![0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80];
            entry.cycle_ms = 20;
            entry.cyclic_active = true;
        }
        {
            let mut faults = app.stats.faults.lock().unwrap();
            faults.master_enabled = true;
            let mut rule = FaultRule::new(
                1,
                "CRC invert".to_string(),
                1,
                0x321,
                false,
                FaultKind::CorruptCrc {
                    byte_index: 7,
                    xor_mask: 0xFF,
                },
                InjectionDuration::Continuous,
            );
            rule.arm();
            faults.rules.push(rule);
        }

        app.start_simulation().unwrap();
        let observer = app
            .sim_session
            .as_ref()
            .unwrap()
            .register_participant(64)
            .unwrap();
        let gen_id = app
            .sim_session
            .as_ref()
            .unwrap()
            .generator_handle()
            .generator_id();

        wait_for_trace_count(&app.stats, 2);

        let frames: Vec<TraceFrame> = app
            .stats
            .trace_frames
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect();
        assert!(frames.len() >= 2);
        for frame in &frames {
            assert_eq!(frame.channel, 1);
            assert_eq!(frame.id, 0x321);
            assert!(!frame.is_rx, "generator frames must be classified as TX");
            assert_eq!(
                frame.data,
                vec![0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80 ^ 0xFF]
            );
        }

        let delivered = observer
            .receive_timeout(Some(Duration::from_millis(200)))
            .unwrap()
            .expect("observer participant should receive generator frame");
        assert_eq!(delivered.sender, gen_id);
        assert_eq!(delivered.frame.data[7], 0x80 ^ 0xFF);

        app.stop_simulation();
        let count_at_stop = app.stats.trace_frames.lock().unwrap().len();
        thread::sleep(Duration::from_millis(60));
        assert_eq!(
            app.stats.trace_frames.lock().unwrap().len(),
            count_at_stop,
            "no periodic TX frames may fire after stop_simulation()"
        );
        assert!(cmd_rx.try_recv().is_err());
    }

    #[test]
    fn generator_event_send_and_trigger_rule_now_route_without_worker_commands() {
        let (mut app, mut cmd_rx) = make_sim_app();
        app.start_simulation().unwrap();
        let sim_gen = app.sim_session.as_ref().unwrap().generator_handle();

        // 1. Event Send via SimulationGeneratorHandle with DropFrame vs CorruptCrc
        sim_gen
            .send_frame(OutboundCanFrame::new(
                1,
                0x222,
                false,
                true,
                vec![1, 2, 3, 4],
            ))
            .unwrap();
        wait_for_trace_count(&app.stats, 1);

        // 2. Trigger Now via fault_panel::trigger_rule_now
        let target = FaultTargetOption {
            source: TargetSource::TxGenerator { tx_index: 0 },
            channel: 1,
            can_id: 0x333,
            is_extended: false,
            is_fd: false,
            dlc: 8,
            message_name: "Msg".to_string(),
            label: "Ch A · 0x333".to_string(),
            sample_payload: vec![0x11; 8],
            detected_crc_byte: Some(7),
            detected_counter: None,
            byte_signals: Vec::new(),
            cycle_time_ms: Some(100),
        };
        let mut store = FaultStore::default();
        store.rules.push(FaultRule::new(
            1,
            "CRC".to_string(),
            1,
            0x333,
            false,
            FaultKind::CorruptCrc {
                byte_index: 7,
                xor_mask: 0xFF,
            },
            InjectionDuration::shot(1),
        ));
        trigger_rule_now(
            1,
            &[target],
            &app.cmd_tx,
            &app.stats,
            &mut store,
            true,
            Some(&sim_gen),
        );
        wait_for_trace_count(&app.stats, 2);

        let frames: Vec<TraceFrame> = app
            .stats
            .trace_frames
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect();
        assert_eq!(frames[0].id, 0x222);
        assert!(!frames[0].is_rx);
        assert_eq!(frames[1].id, 0x333);
        assert!(!frames[1].is_rx);
        assert_eq!(frames[1].data[7], 0x11 ^ 0xFF);
        assert!(cmd_rx.try_recv().is_err());

        app.stop_simulation();
    }

    #[test]
    fn running_script_when_simulation_stopped_returns_message_and_does_not_autostart() {
        let (app, mut cmd_rx) = make_sim_app();
        let entry = ScriptEntry::new("test.py", None, "send_message(1, 0x100, [1, 2])");

        let err = app.start_script_in_simulation(&entry).unwrap_err();
        assert_eq!(err, "Start simulation before running scripts");
        assert!(app.sim_session.is_none());
        assert!(!app.stats.is_running.load(Ordering::Relaxed));
        assert!(!entry.is_running.load(Ordering::Relaxed));
        assert!(cmd_rx.try_recv().is_err());
    }

    #[test]
    fn two_gui_scripts_exchange_can_and_isotp_frames_in_simulation_trace() {
        let (mut app, mut cmd_rx) = make_sim_app();
        {
            let mut env = app.stats.env_vars.lock().unwrap();
            env.insert(
                "tester_result".to_string(),
                crate::panel::EnvVar::new(crate::panel::EnvVarType::String(String::new())),
            );
        }

        let responder = ScriptEntry::new(
            "ecu.py",
            None,
            r#"
import bus

send_can1(0x111, [0xDE, 0xAD])
@bus.wait_for_message(0x7E0, 2000, channel=1)
def on_req(status):
    if status == 1:
        send_isotp1(0x7E8, 0x7E0, [0x62, 0xF1, 0x90, 0xAA])
"#,
        );
        let tester = ScriptEntry::new(
            "tester.py",
            None,
            r#"
import bus

@bus.wait_for_message(0x111, 2000, channel=1)
def on_ping(status):
    assert status == 1
    resp = request_isotp1(0x7E0, 0x7E8, [0x22, 0xF1, 0x90], 2000)
    assert list(resp) == [0x62, 0xF1, 0x90, 0xAA], f"unexpected resp: {resp}"
    set_env("tester_result", "ok")
"#,
        );
        {
            let mut ctrl = app.script.lock().unwrap();
            ctrl.scripts = vec![responder, tester];
        }

        app.start_simulation().unwrap();
        let (r_running, t_running) = {
            let ctrl = app.script.lock().unwrap();
            app.start_script_in_simulation(&ctrl.scripts[0]).unwrap();
            app.start_script_in_simulation(&ctrl.scripts[1]).unwrap();
            (
                Arc::clone(&ctrl.scripts[0].is_running),
                Arc::clone(&ctrl.scripts[1].is_running),
            )
        };

        let deadline = Instant::now() + Duration::from_secs(5);
        while (r_running.load(Ordering::Relaxed) || t_running.load(Ordering::Relaxed))
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!r_running.load(Ordering::Relaxed));
        assert!(!t_running.load(Ordering::Relaxed));
        assert_eq!(
            app.stats.env_vars.lock().unwrap()["tester_result"].value,
            crate::panel::EnvVarType::String("ok".to_string())
        );

        wait_for_trace_count(&app.stats, 3);
        let frames: Vec<TraceFrame> = app
            .stats
            .trace_frames
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect();
        assert_eq!(frames.iter().filter(|f| f.id == 0x111).count(), 1);
        assert_eq!(frames.iter().filter(|f| f.id == 0x7E0).count(), 1);
        assert_eq!(frames.iter().filter(|f| f.id == 0x7E8).count(), 1);
        assert!(frames.iter().all(|f| f.is_rx));
        assert!(cmd_rx.try_recv().is_err());

        app.stop_simulation();
    }

    #[test]
    fn stop_simulation_cancels_blocked_script_and_restart_runs_fresh_vms() {
        let (mut app, mut cmd_rx) = make_sim_app();
        let blocked_script = ScriptEntry::new(
            "blocked.py",
            None,
            r#"
import bus

@bus.wait_for_message(0x555, 10000, channel=1)
def on_msg(status):
    pass
"#,
        );
        {
            let mut ctrl = app.script.lock().unwrap();
            ctrl.scripts = vec![blocked_script];
        }
        app.start_simulation().unwrap();
        let (s_running, s_state) = {
            let ctrl = app.script.lock().unwrap();
            app.start_script_in_simulation(&ctrl.scripts[0]).unwrap();
            (
                Arc::clone(&ctrl.scripts[0].is_running),
                Arc::clone(&ctrl.scripts[0].state),
            )
        };
        thread::sleep(Duration::from_millis(40));
        assert!(s_running.load(Ordering::Relaxed));

        app.stop_simulation();
        assert!(!s_running.load(Ordering::Relaxed));
        assert!(matches!(
            *s_state.lock().unwrap(),
            crate::script_engine::ScriptStatus::Stopped
        ));

        // Restart with a fresh script on the new generation.
        let fresh_script = ScriptEntry::new(
            "fresh.py",
            None,
            r#"
send_can1(0x222, [0x01, 0x02])
"#,
        );
        {
            let mut ctrl = app.script.lock().unwrap();
            ctrl.scripts = vec![fresh_script];
        }

        app.start_simulation().unwrap();
        assert!(app.stats.trace_frames.lock().unwrap().is_empty());
        {
            let ctrl = app.script.lock().unwrap();
            app.start_script_in_simulation(&ctrl.scripts[0]).unwrap();
        }

        wait_for_trace_count(&app.stats, 1);
        let frames: Vec<TraceFrame> = app
            .stats
            .trace_frames
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].id, 0x222);
        assert!(cmd_rx.try_recv().is_err());

        app.stop_simulation();
    }
}
