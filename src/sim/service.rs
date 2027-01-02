use std::collections::HashMap;
use std::fmt;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::bus::{
    MonitorId, ParticipantId, ReceivedFrame, SimBusError, SimFrame, SimSession, SimTime,
};

const COMMAND_CAPACITY: usize = 256;
const DEFAULT_TICK_INTERVAL: Duration = Duration::from_millis(2);

/// Identifies one start-to-stop lifetime of the simulated bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionGeneration(u64);

impl SessionGeneration {
    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimServiceError {
    WorkerUnavailable,
    NoActiveSession,
    StaleSession {
        handle: SessionGeneration,
        active: Option<SessionGeneration>,
    },
    EndpointClosed,
    Bus(SimBusError),
}

impl fmt::Display for SimServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WorkerUnavailable => write!(f, "simulation worker is unavailable"),
            Self::NoActiveSession => write!(f, "no simulation session is running"),
            Self::StaleSession { handle, active } => match active {
                Some(active) => write!(
                    f,
                    "handle belongs to session {} but session {} is active",
                    handle.0, active.0
                ),
                None => write!(f, "handle belongs to stopped session {}", handle.0),
            },
            Self::EndpointClosed => write!(f, "simulation endpoint is closed"),
            Self::Bus(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SimServiceError {}

impl From<SimBusError> for SimServiceError {
    fn from(error: SimBusError) -> Self {
        Self::Bus(error)
    }
}

trait ServiceClock: Send + Sync {
    fn elapsed(&self) -> Duration;
}

struct MonotonicClock {
    origin: Instant,
}

impl MonotonicClock {
    fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl ServiceClock for MonotonicClock {
    fn elapsed(&self) -> Duration {
        self.origin.elapsed()
    }
}

type CommandReply<T> = SyncSender<Result<T, SimServiceError>>;

enum ServiceCommand {
    Start {
        can1_enabled: bool,
        can2_enabled: bool,
        reply: CommandReply<SessionGeneration>,
    },
    Stop {
        reply: CommandReply<()>,
    },
    RegisterParticipant {
        capacity: usize,
        reply: CommandReply<(ParticipantId, Arc<EndpointSignal>)>,
    },
    RegisterMonitor {
        capacity: usize,
        reply: CommandReply<(MonitorId, Arc<EndpointSignal>)>,
    },
    Send {
        generation: SessionGeneration,
        participant: ParticipantId,
        frame: SimFrame,
        reply: CommandReply<()>,
    },
    TryReceive {
        generation: SessionGeneration,
        participant: ParticipantId,
        reply: CommandReply<Option<ReceivedFrame>>,
    },
    TryReceiveFromMonitor {
        generation: SessionGeneration,
        monitor: MonitorId,
        reply: CommandReply<Option<super::bus::AcceptedFrame>>,
    },
    CloseParticipant {
        generation: SessionGeneration,
        participant: ParticipantId,
        reply: CommandReply<()>,
    },
    CloseMonitor {
        generation: SessionGeneration,
        monitor: MonitorId,
        reply: CommandReply<()>,
    },
}

/// Owner and public entry point for one background simulation worker.
///
/// Clones share the worker and active session. Dropping the service and every
/// endpoint shuts the worker down.
#[derive(Clone)]
pub struct SimulationService {
    inner: Arc<ServiceInner>,
}

impl SimulationService {
    pub fn new() -> Self {
        Self::with_clock(Arc::new(MonotonicClock::new()), DEFAULT_TICK_INTERVAL)
    }

    fn with_clock(clock: Arc<dyn ServiceClock>, tick_interval: Duration) -> Self {
        let (command_tx, command_rx) = mpsc::sync_channel(COMMAND_CAPACITY);
        thread::Builder::new()
            .name("simulation-bus".to_string())
            .spawn(move || run_worker(command_rx, clock, tick_interval))
            .expect("failed to spawn simulation worker thread");
        Self {
            inner: Arc::new(ServiceInner {
                commands: command_tx,
            }),
        }
    }

    /// Start the simulation with a new generation, or return the active one.
    ///
    /// Channel settings are only applied when a new session is created; stop
    /// the current session before changing them.
    pub fn start(
        &self,
        can1_enabled: bool,
        can2_enabled: bool,
    ) -> Result<SessionGeneration, SimServiceError> {
        self.inner.request(|reply| ServiceCommand::Start {
            can1_enabled,
            can2_enabled,
            reply,
        })
    }

    /// Stop the active session and close every endpoint. Idempotent.
    pub fn stop(&self) -> Result<(), SimServiceError> {
        self.inner.request(|reply| ServiceCommand::Stop { reply })
    }

    pub fn register_participant(
        &self,
        capacity: usize,
    ) -> Result<ParticipantHandle, SimServiceError> {
        let (participant, signal) = self
            .inner
            .request(|reply| ServiceCommand::RegisterParticipant { capacity, reply })?;
        // Registration commands do not carry a generation because they are
        // only valid against the active session. Ask the worker which one it
        // is by using the signal's registration generation.
        let generation = signal.generation;
        Ok(ParticipantHandle {
            service: Arc::clone(&self.inner),
            generation,
            participant,
            signal,
        })
    }

    pub fn register_monitor(&self, capacity: usize) -> Result<MonitorHandle, SimServiceError> {
        let (monitor, signal) = self
            .inner
            .request(|reply| ServiceCommand::RegisterMonitor { capacity, reply })?;
        let generation = signal.generation;
        Ok(MonitorHandle {
            service: Arc::clone(&self.inner),
            generation,
            monitor,
            signal,
        })
    }
}

impl Default for SimulationService {
    fn default() -> Self {
        Self::new()
    }
}

struct ServiceInner {
    commands: SyncSender<ServiceCommand>,
}

impl ServiceInner {
    fn request<T>(
        &self,
        make_command: impl FnOnce(CommandReply<T>) -> ServiceCommand,
    ) -> Result<T, SimServiceError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.commands
            .send(make_command(reply_tx))
            .map_err(|_| SimServiceError::WorkerUnavailable)?;
        reply_rx
            .recv()
            .map_err(|_| SimServiceError::WorkerUnavailable)?
    }
}

#[derive(Clone)]
pub struct ParticipantHandle {
    service: Arc<ServiceInner>,
    generation: SessionGeneration,
    participant: ParticipantId,
    signal: Arc<EndpointSignal>,
}

impl fmt::Debug for ParticipantHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParticipantHandle")
            .field("generation", &self.generation)
            .field("participant", &self.participant)
            .finish()
    }
}

impl ParticipantHandle {
    pub fn generation(&self) -> SessionGeneration {
        self.generation
    }

    pub fn id(&self) -> ParticipantId {
        self.participant
    }

    pub fn is_closed(&self) -> bool {
        self.signal.is_closed()
    }

    pub fn send(&self, frame: SimFrame) -> Result<(), SimServiceError> {
        self.service.request(|reply| ServiceCommand::Send {
            generation: self.generation,
            participant: self.participant,
            frame,
            reply,
        })
    }

    pub fn try_receive(&self) -> Result<Option<ReceivedFrame>, SimServiceError> {
        self.service.request(|reply| ServiceCommand::TryReceive {
            generation: self.generation,
            participant: self.participant,
            reply,
        })
    }

    /// Wait for the next frame, optionally bounded by `timeout`.
    ///
    /// Stopping the session or closing the endpoint wakes a blocked caller.
    pub fn receive_timeout(
        &self,
        timeout: Option<Duration>,
    ) -> Result<Option<ReceivedFrame>, SimServiceError> {
        receive_with_timeout(&self.signal, timeout, || self.try_receive())
    }

    pub fn close(&self) -> Result<(), SimServiceError> {
        let result = self
            .service
            .request(|reply| ServiceCommand::CloseParticipant {
                generation: self.generation,
                participant: self.participant,
                reply,
            });
        if result.is_ok() {
            self.signal.close();
        }
        result
    }

    #[cfg(test)]
    pub(crate) fn wait_until_receiving_for_tests(&self) {
        self.signal.wait_until_receiving();
    }
}

#[derive(Clone)]
pub struct MonitorHandle {
    service: Arc<ServiceInner>,
    generation: SessionGeneration,
    monitor: MonitorId,
    signal: Arc<EndpointSignal>,
}

impl fmt::Debug for MonitorHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MonitorHandle")
            .field("generation", &self.generation)
            .field("monitor", &self.monitor)
            .finish()
    }
}

impl MonitorHandle {
    pub fn generation(&self) -> SessionGeneration {
        self.generation
    }

    pub fn id(&self) -> MonitorId {
        self.monitor
    }

    pub fn try_receive(&self) -> Result<Option<super::bus::AcceptedFrame>, SimServiceError> {
        self.service
            .request(|reply| ServiceCommand::TryReceiveFromMonitor {
                generation: self.generation,
                monitor: self.monitor,
                reply,
            })
    }

    pub fn receive_timeout(
        &self,
        timeout: Option<Duration>,
    ) -> Result<Option<super::bus::AcceptedFrame>, SimServiceError> {
        receive_with_timeout(&self.signal, timeout, || self.try_receive())
    }

    pub fn close(&self) -> Result<(), SimServiceError> {
        let result = self.service.request(|reply| ServiceCommand::CloseMonitor {
            generation: self.generation,
            monitor: self.monitor,
            reply,
        });
        if result.is_ok() {
            self.signal.close();
        }
        result
    }
}

fn receive_with_timeout<T>(
    signal: &EndpointSignal,
    timeout: Option<Duration>,
    mut receive_once: impl FnMut() -> Result<Option<T>, SimServiceError>,
) -> Result<Option<T>, SimServiceError> {
    let deadline = timeout.and_then(|duration| Instant::now().checked_add(duration));

    loop {
        let (version, closed) = signal.snapshot();
        if closed {
            return Err(SimServiceError::EndpointClosed);
        }
        if let Some(frame) = receive_once()? {
            return Ok(Some(frame));
        }

        let remaining = match (timeout, deadline) {
            (None, _) => None,
            (Some(_), Some(deadline)) => Some(deadline.saturating_duration_since(Instant::now())),
            // A deadline beyond what Instant can represent behaves like no
            // deadline rather than turning into an immediate timeout.
            (Some(_), None) => None,
        };
        if remaining.is_some_and(|duration| duration.is_zero()) {
            return Ok(None);
        }
        let changed = signal.wait_for_change(version, remaining);
        if !changed {
            return Ok(None);
        }
    }
}

struct EndpointSignal {
    generation: SessionGeneration,
    state: Mutex<EndpointSignalState>,
    changed: Condvar,
}

struct EndpointSignalState {
    version: u64,
    closed: bool,
    waiters: usize,
}

impl EndpointSignal {
    fn new(generation: SessionGeneration) -> Self {
        Self {
            generation,
            state: Mutex::new(EndpointSignalState {
                version: 0,
                closed: false,
                waiters: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn notify(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.version = state.version.wrapping_add(1);
        self.changed.notify_all();
    }

    fn close(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.closed = true;
        state.version = state.version.wrapping_add(1);
        self.changed.notify_all();
    }

    fn snapshot(&self) -> (u64, bool) {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (state.version, state.closed)
    }

    fn is_closed(&self) -> bool {
        self.snapshot().1
    }

    /// Returns `true` when the version changed (including close), or `false`
    /// when `timeout` elapsed with no change.
    fn wait_for_change(&self, observed_version: u64, timeout: Option<Duration>) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.version != observed_version || state.closed {
            return true;
        }

        state.waiters += 1;
        self.changed.notify_all();
        let changed = match timeout {
            None => {
                while state.version == observed_version && !state.closed {
                    state = self
                        .changed
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                true
            }
            Some(timeout) => {
                let mut remaining = timeout;
                loop {
                    if state.version != observed_version || state.closed {
                        break true;
                    }
                    if remaining.is_zero() {
                        break false;
                    }
                    let started = Instant::now();
                    let (next_state, _) = self
                        .changed
                        .wait_timeout(state, remaining)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state = next_state;
                    remaining = remaining.saturating_sub(started.elapsed());
                }
            }
        };
        state.waiters -= 1;
        self.changed.notify_all();
        changed
    }

    #[cfg(test)]
    fn wait_until_receiving(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while state.waiters == 0 {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

struct ActiveSession {
    generation: SessionGeneration,
    bus: SimSession,
    clock_start: Duration,
    participants: HashMap<ParticipantId, Arc<EndpointSignal>>,
    monitors: HashMap<MonitorId, Arc<EndpointSignal>>,
}

struct WorkerState {
    clock: Arc<dyn ServiceClock>,
    tick_interval: Duration,
    next_generation: u64,
    session: Option<ActiveSession>,
}

impl WorkerState {
    fn new(clock: Arc<dyn ServiceClock>, tick_interval: Duration) -> Self {
        Self {
            clock,
            tick_interval,
            next_generation: 0,
            session: None,
        }
    }

    fn session_now(&self, clock_start: Duration) -> SimTime {
        let elapsed = self.clock.elapsed().saturating_sub(clock_start);
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    }

    /// Advance the bus to real elapsed session time and wake receivers when
    /// deliveries become available.
    fn advance(&mut self) {
        let Some(clock_start) = self.session.as_ref().map(|session| session.clock_start) else {
            return;
        };
        let now = self.session_now(clock_start);
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.bus.advance_to(now).unwrap_or(0) > 0 {
            for signal in session.participants.values() {
                signal.notify();
            }
            for signal in session.monitors.values() {
                signal.notify();
            }
        }
    }

    fn notify_endpoints(&self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        for signal in session.participants.values() {
            signal.notify();
        }
        for signal in session.monitors.values() {
            signal.notify();
        }
    }

    fn stale_error(&self, handle: SessionGeneration) -> SimServiceError {
        SimServiceError::StaleSession {
            handle,
            active: self.session.as_ref().map(|session| session.generation),
        }
    }

    fn check_generation(&self, generation: SessionGeneration) -> Result<(), SimServiceError> {
        match self.session.as_ref() {
            Some(session) if session.generation == generation => Ok(()),
            _ => Err(self.stale_error(generation)),
        }
    }

    fn handle_command(&mut self, command: ServiceCommand) {
        match command {
            ServiceCommand::Start {
                can1_enabled,
                can2_enabled,
                reply,
            } => {
                let result = self.start(can1_enabled, can2_enabled);
                let _ = reply.try_send(result);
            }
            ServiceCommand::Stop { reply } => {
                self.stop();
                let _ = reply.try_send(Ok(()));
            }
            ServiceCommand::RegisterParticipant { capacity, reply } => {
                let result = match self.session.as_mut() {
                    Some(session) => {
                        let generation = session.generation;
                        session
                            .bus
                            .register_participant(capacity)
                            .map_err(SimServiceError::Bus)
                            .map(|participant| {
                                let signal = Arc::new(EndpointSignal::new(generation));
                                session
                                    .participants
                                    .insert(participant, Arc::clone(&signal));
                                (participant, signal)
                            })
                    }
                    None => Err(SimServiceError::NoActiveSession),
                };
                let _ = reply.try_send(result);
            }
            ServiceCommand::RegisterMonitor { capacity, reply } => {
                let result = match self.session.as_mut() {
                    Some(session) => {
                        let generation = session.generation;
                        session
                            .bus
                            .register_monitor(capacity)
                            .map_err(SimServiceError::Bus)
                            .map(|monitor| {
                                let signal = Arc::new(EndpointSignal::new(generation));
                                session.monitors.insert(monitor, Arc::clone(&signal));
                                (monitor, signal)
                            })
                    }
                    None => Err(SimServiceError::NoActiveSession),
                };
                let _ = reply.try_send(result);
            }
            ServiceCommand::Send {
                generation,
                participant,
                frame,
                reply,
            } => {
                let result = self.check_generation(generation).and_then(|()| {
                    let session = self
                        .session
                        .as_mut()
                        .ok_or(SimServiceError::NoActiveSession)?;
                    session
                        .bus
                        .send(participant, frame)
                        .map(|_| ())
                        .map_err(|error| match error {
                            SimBusError::UnknownParticipant(_) => SimServiceError::EndpointClosed,
                            other => SimServiceError::Bus(other),
                        })
                });
                if result.is_ok() {
                    self.advance();
                    // A monitor receives immediately, even when there are no
                    // participant deliveries to wake.
                    self.notify_endpoints();
                }
                let _ = reply.try_send(result);
            }
            ServiceCommand::TryReceive {
                generation,
                participant,
                reply,
            } => {
                let result = self.check_generation(generation).and_then(|()| {
                    let session = self
                        .session
                        .as_mut()
                        .ok_or(SimServiceError::NoActiveSession)?;
                    if !session.participants.contains_key(&participant) {
                        return Err(SimServiceError::EndpointClosed);
                    }
                    Ok(session.bus.receive(participant))
                });
                let _ = reply.try_send(result);
            }
            ServiceCommand::TryReceiveFromMonitor {
                generation,
                monitor,
                reply,
            } => {
                let result = self.check_generation(generation).and_then(|()| {
                    let session = self
                        .session
                        .as_mut()
                        .ok_or(SimServiceError::NoActiveSession)?;
                    if !session.monitors.contains_key(&monitor) {
                        return Err(SimServiceError::EndpointClosed);
                    }
                    Ok(session.bus.receive_from_monitor(monitor))
                });
                let _ = reply.try_send(result);
            }
            ServiceCommand::CloseParticipant {
                generation,
                participant,
                reply,
            } => {
                let result = self.check_generation(generation).map(|()| {
                    if let Some(session) = self.session.as_mut() {
                        session.bus.close_participant(participant);
                        if let Some(signal) = session.participants.remove(&participant) {
                            signal.close();
                        }
                    }
                });
                let _ = reply.try_send(result);
            }
            ServiceCommand::CloseMonitor {
                generation,
                monitor,
                reply,
            } => {
                let result = self.check_generation(generation).map(|()| {
                    if let Some(session) = self.session.as_mut() {
                        session.bus.close_monitor(monitor);
                        if let Some(signal) = session.monitors.remove(&monitor) {
                            signal.close();
                        }
                    }
                });
                let _ = reply.try_send(result);
            }
        }
    }

    fn start(
        &mut self,
        can1_enabled: bool,
        can2_enabled: bool,
    ) -> Result<SessionGeneration, SimServiceError> {
        if let Some(session) = self.session.as_ref() {
            return Ok(session.generation);
        }

        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let generation = SessionGeneration(self.next_generation);
        let mut bus = SimSession::new(0);
        bus.set_channel_enabled(1, can1_enabled)?;
        bus.set_channel_enabled(2, can2_enabled)?;
        self.session = Some(ActiveSession {
            generation,
            bus,
            clock_start: self.clock.elapsed(),
            participants: HashMap::new(),
            monitors: HashMap::new(),
        });
        Ok(generation)
    }

    fn stop(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        for signal in session.participants.values() {
            signal.close();
        }
        for signal in session.monitors.values() {
            signal.close();
        }
        let mut session = session;
        session.bus.close();
    }
}

fn run_worker(
    commands: Receiver<ServiceCommand>,
    clock: Arc<dyn ServiceClock>,
    tick_interval: Duration,
) {
    let mut state = WorkerState::new(clock, tick_interval);
    loop {
        state.advance();
        let command = if state.session.is_some() {
            match commands.recv_timeout(state.tick_interval) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => break,
            }
        };
        state.advance();
        if let Some(command) = command {
            state.handle_command(command);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Barrier;

    use super::*;
    use crate::sim::bus::SimBusError;

    struct ManualClock {
        elapsed_ms: AtomicU64,
    }

    impl ManualClock {
        fn new(elapsed_ms: u64) -> Self {
            Self {
                elapsed_ms: AtomicU64::new(elapsed_ms),
            }
        }

        fn set(&self, elapsed_ms: u64) {
            self.elapsed_ms.store(elapsed_ms, Ordering::SeqCst);
        }
    }

    impl ServiceClock for ManualClock {
        fn elapsed(&self) -> Duration {
            Duration::from_millis(self.elapsed_ms.load(Ordering::SeqCst))
        }
    }

    fn manual_service(clock: &Arc<ManualClock>) -> SimulationService {
        SimulationService::with_clock(
            Arc::clone(clock) as Arc<dyn ServiceClock>,
            Duration::from_secs(3600),
        )
    }

    #[test]
    fn start_is_idempotent_and_stop_then_start_creates_a_new_generation() {
        let clock = Arc::new(ManualClock::new(0));
        let service = manual_service(&clock);
        assert_eq!(
            service.register_participant(4).unwrap_err(),
            SimServiceError::NoActiveSession
        );

        let first = service.start(true, false).unwrap();
        assert_eq!(service.start(false, true), Ok(first));

        service.stop().unwrap();
        service.stop().unwrap();
        let second = service.start(false, true).unwrap();
        assert_eq!(first.get(), 1);
        assert_eq!(second.get(), 2);

        let handle = service.register_participant(4).unwrap();
        assert_eq!(handle.generation(), second);
        handle
            .send(SimFrame::classic(2, 0x100, []))
            .expect("the config from the new start applies");
    }

    #[test]
    fn participants_and_monitor_exchange_frames_without_self_echo() {
        let clock = Arc::new(ManualClock::new(0));
        let service = manual_service(&clock);
        service.start(true, true).unwrap();
        let sender = service.register_participant(8).unwrap();
        let receiver = service.register_participant(8).unwrap();
        let monitor = service.register_monitor(8).unwrap();

        clock.set(25);
        sender.send(SimFrame::classic(1, 0x123, [1, 2, 3])).unwrap();

        assert!(sender.try_receive().unwrap().is_none());
        let delivered = receiver.try_receive().unwrap().unwrap();
        assert_eq!(delivered.frame.id, 0x123);
        assert_eq!(delivered.accepted_at, 25);
        assert_eq!(delivered.sender, sender.id());

        let seen = monitor.try_receive().unwrap().unwrap();
        assert_eq!(seen.sender, sender.id());
        assert_eq!(seen.frame.data, vec![1, 2, 3]);
        assert!(monitor.try_receive().unwrap().is_none());
    }

    #[test]
    fn monitors_wake_for_frames_with_no_participant_receivers() {
        let clock = Arc::new(ManualClock::new(0));
        let service = manual_service(&clock);
        service.start(true, false).unwrap();
        let sender = service.register_participant(4).unwrap();
        let monitor = service.register_monitor(4).unwrap();

        let receive_thread = {
            let monitor = monitor.clone();
            thread::spawn(move || monitor.receive_timeout(Some(Duration::from_secs(10))))
        };
        monitor.signal.wait_until_receiving();
        sender.send(SimFrame::classic(1, 0x222, [])).unwrap();

        let frame = receive_thread.join().unwrap().unwrap().unwrap();
        assert_eq!(frame.frame.id, 0x222);
    }

    #[test]
    fn stopping_wakes_blocked_receivers_and_invalidates_old_handles() {
        let clock = Arc::new(ManualClock::new(0));
        let service = manual_service(&clock);
        let first = service.start(true, true).unwrap();
        let old_participant = service.register_participant(4).unwrap();
        let old_monitor = service.register_monitor(4).unwrap();

        let participant_thread = {
            let handle = old_participant.clone();
            thread::spawn(move || handle.receive_timeout(None))
        };
        let monitor_thread = {
            let handle = old_monitor.clone();
            thread::spawn(move || handle.receive_timeout(None))
        };
        old_participant.signal.wait_until_receiving();
        old_monitor.signal.wait_until_receiving();

        service.stop().unwrap();

        assert_eq!(
            participant_thread.join().unwrap(),
            Err(SimServiceError::EndpointClosed)
        );
        assert_eq!(
            monitor_thread.join().unwrap(),
            Err(SimServiceError::EndpointClosed)
        );

        // Core IDs restart at 1, so generation checks are what keep old
        // handles from reaching the new session's first participant.
        let second = service.start(true, true).unwrap();
        assert_ne!(first, second);
        let new_participant = service.register_participant(4).unwrap();
        let new_monitor = service.register_monitor(4).unwrap();
        assert_eq!(old_participant.id(), new_participant.id());

        assert_eq!(
            old_participant.send(SimFrame::classic(1, 0x100, [])),
            Err(SimServiceError::StaleSession {
                handle: first,
                active: Some(second)
            })
        );
        assert!(matches!(
            old_participant.try_receive(),
            Err(SimServiceError::StaleSession { handle, .. }) if handle == first
        ));
        assert!(matches!(
            old_monitor.try_receive(),
            Err(SimServiceError::StaleSession { handle, .. }) if handle == first
        ));
        assert!(matches!(
            old_participant.close(),
            Err(SimServiceError::StaleSession { handle, .. }) if handle == first
        ));

        new_participant
            .send(SimFrame::classic(1, 0x300, []))
            .unwrap();
        let seen = new_monitor.try_receive().unwrap().unwrap();
        assert_eq!(seen.frame.id, 0x300);
    }

    #[test]
    fn queued_frames_are_discarded_on_stop() {
        let clock = Arc::new(ManualClock::new(0));
        let service = manual_service(&clock);
        service.start(true, false).unwrap();
        let sender = service.register_participant(4).unwrap();
        let receiver = service.register_participant(4).unwrap();

        sender.send(SimFrame::classic(1, 0x100, [])).unwrap();
        service.stop().unwrap();
        assert!(matches!(
            receiver.try_receive(),
            Err(SimServiceError::StaleSession { .. })
        ));

        service.start(true, false).unwrap();
        assert!(matches!(
            receiver.try_receive(),
            Err(SimServiceError::StaleSession { .. })
        ));
    }

    #[test]
    fn closed_endpoint_wakes_receivers_and_rejects_later_operations() {
        let clock = Arc::new(ManualClock::new(0));
        let service = manual_service(&clock);
        service.start(true, false).unwrap();
        let handle = service.register_participant(4).unwrap();

        let receive_thread = {
            let handle = handle.clone();
            thread::spawn(move || handle.receive_timeout(None))
        };
        handle.signal.wait_until_receiving();
        handle.close().unwrap();
        assert_eq!(
            receive_thread.join().unwrap(),
            Err(SimServiceError::EndpointClosed)
        );
        handle.close().expect("closing is idempotent");
        assert_eq!(
            handle.send(SimFrame::classic(1, 0x100, [])),
            Err(SimServiceError::EndpointClosed)
        );
        assert_eq!(handle.try_receive(), Err(SimServiceError::EndpointClosed));

        let monitor = service.register_monitor(4).unwrap();
        monitor.close().unwrap();
        assert_eq!(monitor.try_receive(), Err(SimServiceError::EndpointClosed));
    }

    #[test]
    fn concurrent_senders_are_all_delivered() {
        let clock = Arc::new(ManualClock::new(0));
        let service = manual_service(&clock);
        service.start(true, false).unwrap();
        let receiver = service.register_participant(32).unwrap();
        let monitor = service.register_monitor(32).unwrap();

        const SENDERS: usize = 8;
        let barrier = Arc::new(Barrier::new(SENDERS + 1));
        let mut threads = Vec::new();
        for index in 0..SENDERS {
            let sender = service.register_participant(4).unwrap();
            let barrier = Arc::clone(&barrier);
            threads.push(thread::spawn(move || {
                barrier.wait();
                sender
                    .send(SimFrame::classic(1, 0x100 + index as u32, [index as u8]))
                    .unwrap();
            }));
        }
        barrier.wait();
        for thread in threads {
            thread.join().unwrap();
        }

        let mut ids: Vec<_> = std::iter::from_fn(|| receiver.try_receive().unwrap())
            .map(|frame| frame.frame.id)
            .collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            (0..SENDERS as u32).map(|i| 0x100 + i).collect::<Vec<_>>()
        );

        let monitor_count = std::iter::from_fn(|| monitor.try_receive().unwrap()).count();
        assert_eq!(monitor_count, SENDERS);
    }

    #[test]
    fn bounded_queues_and_bus_validation_errors_surface_through_handles() {
        let clock = Arc::new(ManualClock::new(0));
        let service = manual_service(&clock);
        let generation = service.start(true, false).unwrap();
        let sender = service.register_participant(4).unwrap();
        let receiver = service.register_participant(1).unwrap();

        for id in [0x100, 0x101, 0x102] {
            sender.send(SimFrame::classic(1, id, [])).unwrap();
        }
        assert_eq!(receiver.try_receive().unwrap().unwrap().frame.id, 0x102);

        assert_eq!(
            sender.send(SimFrame::classic(2, 0x100, [])),
            Err(SimServiceError::Bus(SimBusError::ChannelDisabled(2)))
        );
        service.stop().unwrap();
        assert_eq!(
            sender.send(SimFrame::classic(1, 0x100, [])),
            Err(SimServiceError::StaleSession {
                handle: generation,
                active: None
            })
        );
    }

    #[test]
    fn timed_receive_returns_none_without_a_frame() {
        let clock = Arc::new(ManualClock::new(0));
        let service = manual_service(&clock);
        service.start(true, false).unwrap();
        let handle = service.register_participant(4).unwrap();

        assert_eq!(handle.receive_timeout(Some(Duration::ZERO)), Ok(None));
    }
}
