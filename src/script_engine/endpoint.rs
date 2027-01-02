use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::sim::bus::SimFrame;
use crate::sim::service::ParticipantHandle;
use crate::state::{CanMessage, SharedStats, WorkerCommand};
use crate::tx_generator::fault::OutboundCanFrame;

const ENDPOINT_INBOX_CAPACITY: usize = 1024;
/// The legacy worker path cannot be woken directly through the stats channel;
/// short receive slices let endpoint close stop a blocked script promptly.
const WORKER_CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Outbound and inbound bus connection owned by one script VM.
///
/// The transport is selected when the VM starts. The same endpoint is used for
/// sends, listener callbacks, and blocking waits.
#[derive(Clone)]
pub(crate) struct ScriptEndpoint {
    transport: Arc<EndpointTransport>,
    closed: Arc<AtomicBool>,
}

enum EndpointTransport {
    /// Existing hardware worker and Control API virtual-worker command path.
    WorkerCommand {
        tx: mpsc::UnboundedSender<WorkerCommand>,
        inbox: Mutex<WorkerInbox>,
    },
    /// Participant on the real-time simulation service.
    Simulation {
        participant: ParticipantHandle,
        stats: Option<Arc<SharedStats>>,
    },
}

enum WorkerInbox {
    Open {
        receiver: Receiver<CanMessage>,
        subscription: WorkerSubscription,
        dropped_frames: Arc<AtomicU64>,
    },
    Closed,
}

struct WorkerSubscription {
    stats: Arc<SharedStats>,
    subscription_id: u64,
}

impl Drop for WorkerSubscription {
    fn drop(&mut self) {
        let _ = self.stats.unsubscribe_script_messages(self.subscription_id);
    }
}

impl WorkerInbox {
    fn new(stats: Arc<SharedStats>) -> Self {
        let (message_tx, message_rx) = std::sync::mpsc::sync_channel(ENDPOINT_INBOX_CAPACITY);
        match stats.subscribe_script_messages(message_tx) {
            Ok((subscription_id, dropped_frames)) => Self::Open {
                receiver: message_rx,
                subscription: WorkerSubscription {
                    stats,
                    subscription_id,
                },
                dropped_frames,
            },
            Err(_) => Self::Closed,
        }
    }

    fn dropped_frames(&self) -> u64 {
        match self {
            Self::Open { dropped_frames, .. } => dropped_frames.swap(0, Ordering::Relaxed),
            Self::Closed => 0,
        }
    }

    fn close(&mut self) {
        *self = Self::Closed;
    }
}

pub(crate) enum ReceiveOutcome {
    Frame(CanMessage),
    Timeout,
    Closed(String),
}

impl ScriptEndpoint {
    pub(crate) fn worker_command(
        tx: mpsc::UnboundedSender<WorkerCommand>,
        stats: Arc<SharedStats>,
    ) -> Self {
        let inbox = Mutex::new(WorkerInbox::new(stats));
        Self {
            transport: Arc::new(EndpointTransport::WorkerCommand { tx, inbox }),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn simulation(participant: ParticipantHandle) -> Self {
        Self {
            transport: Arc::new(EndpointTransport::Simulation {
                participant,
                stats: None,
            }),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn simulation_with_faults(
        participant: ParticipantHandle,
        stats: Arc<SharedStats>,
    ) -> Self {
        Self {
            transport: Arc::new(EndpointTransport::Simulation {
                participant,
                stats: Some(stats),
            }),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn send_can(
        &self,
        channel: u8,
        id: u32,
        is_fd: bool,
        data: Vec<u8>,
    ) -> Result<(), String> {
        self.send_raw_frame(channel, id, is_fd, is_fd, data)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_iso_tp_frame(
        &self,
        channel: u8,
        id: u32,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    ) -> Result<(), String> {
        self.send_raw_frame(channel, id, is_fd, brs, data)
    }

    fn send_raw_frame(
        &self,
        channel: u8,
        id: u32,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    ) -> Result<(), String> {
        if self.closed.load(Ordering::Acquire) {
            return Err("Script endpoint is closed".to_string());
        }
        let is_extended = id > 0x7FF;
        match self.transport.as_ref() {
            EndpointTransport::WorkerCommand { tx, .. } => tx
                .send(WorkerCommand::SendCustomFrame {
                    channel,
                    id,
                    is_extended,
                    is_fd,
                    brs,
                    data,
                })
                .map_err(|_| "Failed to queue CAN frame".to_string()),
            EndpointTransport::Simulation { participant, stats } => {
                // The simulation bus only accepts BRS on CAN FD frames.
                let brs = is_fd && brs;
                if let Some(stats) = stats {
                    let plan = stats.plan_outbound_tx(
                        OutboundCanFrame::new(channel, id, is_extended, is_fd, data).with_brs(brs),
                        [true, true],
                    );
                    for frame in plan.frames {
                        participant
                            .send(SimFrame::new(
                                frame.channel,
                                frame.can_id,
                                frame.is_extended,
                                frame.is_fd,
                                frame.is_fd && frame.brs,
                                frame.data,
                            ))
                            .map_err(|error| error.to_string())?;
                    }
                    Ok(())
                } else {
                    participant
                        .send(SimFrame::new(channel, id, is_extended, is_fd, brs, data))
                        .map_err(|error| error.to_string())
                }
            }
        }
    }

    /// Wait up to `timeout` for the next frame from this endpoint's inbox.
    ///
    /// A closed endpoint and a stopped simulation session both return
    /// [`ReceiveOutcome::Closed`] instead of leaving a script blocked.
    pub(crate) fn receive_timeout(&self, timeout: Duration) -> ReceiveOutcome {
        if self.closed.load(Ordering::Acquire) {
            return ReceiveOutcome::Closed("Script endpoint is closed".to_string());
        }
        match self.transport.as_ref() {
            EndpointTransport::WorkerCommand { inbox, .. } => {
                receive_from_worker(inbox, &self.closed, timeout)
            }
            EndpointTransport::Simulation { participant, .. } => {
                match participant.receive_timeout(Some(timeout)) {
                    Ok(Some(frame)) => ReceiveOutcome::Frame(CanMessage {
                        id: frame.frame.id,
                        dlc: frame.frame.data.len(),
                        data: frame.frame.data,
                        channel: frame.frame.channel,
                    }),
                    Ok(None) => ReceiveOutcome::Timeout,
                    Err(error) => ReceiveOutcome::Closed(error.to_string()),
                }
            }
        }
    }

    /// Whether the endpoint can no longer send or receive.
    ///
    /// A simulation endpoint is also considered closed once its participant's
    /// session stops or the participant itself is closed.
    pub(crate) fn is_closed(&self) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return true;
        }
        match self.transport.as_ref() {
            EndpointTransport::WorkerCommand { .. } => false,
            EndpointTransport::Simulation { participant, .. } => participant.is_closed(),
        }
    }

    /// Frames discarded by the bounded worker-path subscription since the
    /// previous call. The simulation participant's drops are tracked by the
    /// simulation service.
    pub(crate) fn take_dropped_frames(&self) -> u64 {
        if self.closed.load(Ordering::Acquire) {
            return 0;
        }
        match self.transport.as_ref() {
            EndpointTransport::WorkerCommand { inbox, .. } => inbox
                .lock()
                .map(|inbox| inbox.dropped_frames())
                .unwrap_or(0),
            EndpointTransport::Simulation { .. } => 0,
        }
    }

    /// Close this endpoint and wake any receiver blocked on it. Idempotent.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        match self.transport.as_ref() {
            EndpointTransport::WorkerCommand { inbox, .. } => {
                if let Ok(mut inbox) = inbox.lock() {
                    inbox.close();
                }
            }
            EndpointTransport::Simulation { participant, .. } => {
                let _ = participant.close();
            }
        }
    }
}

fn receive_from_worker(
    inbox: &Mutex<WorkerInbox>,
    closed: &AtomicBool,
    timeout: Duration,
) -> ReceiveOutcome {
    let deadline = Instant::now().checked_add(timeout);
    loop {
        if closed.load(Ordering::Acquire) {
            return ReceiveOutcome::Closed("Script endpoint is closed".to_string());
        }
        let now = Instant::now();
        let remaining = match deadline {
            Some(deadline) => deadline.saturating_duration_since(now),
            // A timeout beyond Instant's range is still sliced for cancellation.
            None => WORKER_CANCEL_POLL_INTERVAL,
        };
        let wait = remaining.min(WORKER_CANCEL_POLL_INTERVAL);

        let received = {
            let inbox = match inbox.lock() {
                Ok(inbox) => inbox,
                Err(_) => {
                    return ReceiveOutcome::Closed(
                        "Script endpoint inbox lock is poisoned".to_string(),
                    )
                }
            };
            match &*inbox {
                WorkerInbox::Open { receiver, .. } => receiver.recv_timeout(wait),
                WorkerInbox::Closed => {
                    return ReceiveOutcome::Closed(
                        "CAN message subscription is unavailable".to_string(),
                    )
                }
            }
        };

        match received {
            Ok(message) => return ReceiveOutcome::Frame(message),
            Err(RecvTimeoutError::Timeout) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return ReceiveOutcome::Timeout;
                }
                if closed.load(Ordering::Acquire) {
                    return ReceiveOutcome::Closed("Script endpoint is closed".to_string());
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return ReceiveOutcome::Closed("CAN message subscription closed".to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;
    use crate::sim::service::{SimServiceError, SimulationService};

    fn worker_endpoint() -> (ScriptEndpoint, mpsc::UnboundedReceiver<WorkerCommand>) {
        let stats = Arc::new(SharedStats::default());
        let (tx, rx) = mpsc::unbounded_channel();
        (ScriptEndpoint::worker_command(tx, stats), rx)
    }

    fn sim_endpoint() -> (
        SimulationService,
        ScriptEndpoint,
        ParticipantHandle,
        ParticipantHandle,
        crate::sim::service::MonitorHandle,
    ) {
        let service = SimulationService::new();
        service.start(true, true).unwrap();
        let sender = service.register_participant(8).unwrap();
        let receiver = service.register_participant(8).unwrap();
        let monitor = service.register_monitor(8).unwrap();
        let endpoint = ScriptEndpoint::simulation(sender.clone());
        (service, endpoint, sender, receiver, monitor)
    }

    fn worker_message(id: u32) -> CanMessage {
        CanMessage {
            id,
            dlc: 2,
            data: vec![0x11, 0x22],
            channel: 1,
        }
    }

    #[test]
    fn worker_command_adapter_preserves_outbound_frame_fields() {
        let (endpoint, mut rx) = worker_endpoint();

        endpoint
            .send_can(2, 0x18FF_1234, true, vec![0xAA, 0xBB])
            .unwrap();

        match rx.try_recv().unwrap() {
            WorkerCommand::SendCustomFrame {
                channel,
                id,
                is_extended,
                is_fd,
                brs,
                data,
            } => {
                assert_eq!(channel, 2);
                assert_eq!(id, 0x18FF_1234);
                assert!(is_extended);
                assert!(is_fd);
                assert!(brs);
                assert_eq!(data, vec![0xAA, 0xBB]);
            }
            _ => panic!("expected SendCustomFrame"),
        }
    }

    #[test]
    fn iso_tp_adapter_preserves_classic_brs_on_worker_and_normalizes_simulation() {
        let data = vec![0x30, 0x00, 0x00, 0, 0, 0, 0, 0];
        let (endpoint, mut rx) = worker_endpoint();
        endpoint
            .send_iso_tp_frame(1, 0x7E0, false, true, data.clone())
            .unwrap();
        match rx.try_recv().unwrap() {
            WorkerCommand::SendCustomFrame {
                brs, data: sent, ..
            } => {
                assert!(brs);
                assert_eq!(sent, data);
            }
            _ => panic!("expected SendCustomFrame"),
        }

        let (_service, endpoint, _sender, receiver, _monitor) = sim_endpoint();
        endpoint
            .send_iso_tp_frame(1, 0x7E0, false, true, data.clone())
            .unwrap();
        let received = receiver
            .receive_timeout(Some(Duration::ZERO))
            .unwrap()
            .unwrap();
        assert!(!received.frame.brs);
        assert_eq!(received.frame.data, data);
    }

    #[test]
    fn worker_command_adapter_reports_a_closed_queue() {
        let (endpoint, rx) = worker_endpoint();
        drop(rx);

        assert_eq!(
            endpoint.send_can(1, 0x100, false, vec![]),
            Err("Failed to queue CAN frame".to_string())
        );
    }

    #[test]
    fn worker_adapter_receives_frames_through_its_owned_subscription() {
        let stats = Arc::new(SharedStats::default());
        let (tx, _rx) = mpsc::unbounded_channel();
        let endpoint = ScriptEndpoint::worker_command(tx, Arc::clone(&stats));

        stats.publish_script_message(worker_message(0x123)).unwrap();
        match endpoint.receive_timeout(Duration::from_secs(1)) {
            ReceiveOutcome::Frame(message) => {
                assert_eq!(message.id, 0x123);
                assert_eq!(message.data, vec![0x11, 0x22]);
            }
            _ => panic!("expected a delivered worker frame"),
        }
    }

    #[test]
    fn worker_path_drops_counts_are_reported_by_the_endpoint() {
        let stats = Arc::new(SharedStats::default());
        let (tx, _rx) = mpsc::unbounded_channel();
        let endpoint = ScriptEndpoint::worker_command(tx, Arc::clone(&stats));

        for _ in 0..=ENDPOINT_INBOX_CAPACITY {
            stats.publish_script_message(worker_message(0x123)).unwrap();
        }
        assert_eq!(endpoint.take_dropped_frames(), 1);
        assert_eq!(endpoint.take_dropped_frames(), 0);
    }

    #[test]
    fn simulation_adapter_routes_to_other_participants_and_monitor() {
        let (_service, endpoint, sender, receiver, monitor) = sim_endpoint();

        endpoint.send_can(1, 0x456, false, vec![1, 2, 3]).unwrap();

        assert!(sender.try_receive().unwrap().is_none());
        let received = receiver
            .receive_timeout(Some(Duration::ZERO))
            .unwrap()
            .unwrap();
        assert_eq!(received.sender, sender.id());
        assert_eq!(received.frame.id, 0x456);
        assert_eq!(received.frame.data, vec![1, 2, 3]);
        assert_eq!(
            monitor
                .receive_timeout(Some(Duration::ZERO))
                .unwrap()
                .unwrap()
                .frame
                .id,
            0x456
        );
    }

    #[test]
    fn simulation_adapter_receives_frames_in_the_script_frame_shape() {
        let (_service, _sender_endpoint, sender, receiver, _monitor) = sim_endpoint();
        let endpoint = ScriptEndpoint::simulation(receiver);

        sender
            .send(SimFrame::fd(2, 0x18FF_0001, true, vec![0xAA; 64]))
            .unwrap();

        match endpoint.receive_timeout(Duration::ZERO) {
            ReceiveOutcome::Frame(message) => {
                assert_eq!(message.id, 0x18FF_0001);
                assert_eq!(message.channel, 2);
                assert_eq!(message.dlc, 64);
                assert_eq!(message.data.len(), 64);
            }
            _ => panic!("expected a simulation frame"),
        }
    }

    #[test]
    fn simulation_adapter_surfaces_bus_errors() {
        let (service, endpoint, _sender, _receiver, _monitor) = sim_endpoint();

        let invalid = endpoint.send_can(1, 0x100, false, vec![0; 9]).unwrap_err();
        assert!(invalid.contains("classic CAN payload cannot exceed 8 bytes"));

        service.stop().unwrap();
        let stopped = endpoint.send_can(1, 0x100, false, vec![]).unwrap_err();
        assert!(stopped.contains("handle belongs to stopped session"));
    }

    #[test]
    fn simulation_endpoint_send_reports_closed_participant() {
        let (service, endpoint, sender, _receiver, _monitor) = sim_endpoint();
        sender.close().unwrap();

        assert!(matches!(
            endpoint.send_can(1, 0x100, false, vec![]),
            Err(error) if error == SimServiceError::EndpointClosed.to_string()
        ));
        // Keep the service alive until the assertion above completes.
        drop(service);
    }

    #[test]
    fn stopping_the_session_wakes_a_blocked_simulation_receive() {
        let (service, endpoint, sender, _receiver, _monitor) = sim_endpoint();
        let started = Arc::new(Barrier::new(2));
        let receive_thread = {
            let endpoint = endpoint.clone();
            let started = Arc::clone(&started);
            std::thread::spawn(move || {
                started.wait();
                endpoint.receive_timeout(Duration::from_secs(30))
            })
        };
        started.wait();
        sender.wait_until_receiving_for_tests();
        service.stop().unwrap();

        match receive_thread.join().unwrap() {
            ReceiveOutcome::Closed(_) => {}
            _ => panic!("stopped session should close a blocked receive"),
        }
    }

    #[test]
    fn closing_the_endpoint_wakes_both_receiver_threads() {
        let (_service, sim, sender, _receiver, _monitor) = sim_endpoint();
        for (endpoint, wait_for_receiver) in [(sim, true), {
            let stats = Arc::new(SharedStats::default());
            let (tx, _rx) = mpsc::unbounded_channel();
            (ScriptEndpoint::worker_command(tx, stats), false)
        }] {
            let receive_thread = {
                let endpoint = endpoint.clone();
                std::thread::spawn(move || endpoint.receive_timeout(Duration::from_secs(30)))
            };
            if wait_for_receiver {
                sender.wait_until_receiving_for_tests();
            }
            endpoint.close();
            match receive_thread.join().unwrap() {
                ReceiveOutcome::Closed(_) => {}
                _ => panic!("closed endpoint should cancel a blocked receive"),
            }
        }
    }
}
