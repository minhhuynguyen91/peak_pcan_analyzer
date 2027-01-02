use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc as std_mpsc,
};
use std::thread;
use std::time::Duration;

use tokio::sync::mpsc;

use super::endpoint::{ReceiveOutcome, ScriptEndpoint};
pub(crate) use crate::isotp::{receive_uds_payload, send_uds_payload};
use crate::isotp::{IsoTpReassembler, IsoTpReceive, IsoTpTransport};
use crate::state::{CanMessage, SharedStats, WorkerCommand};

pub(super) const ISOTP_DEFAULT_RX_TIMEOUT_MS: f64 = 1000.0;

struct EndpointIsoTpTransport<'a> {
    endpoint: &'a ScriptEndpoint,
}

impl IsoTpTransport for EndpointIsoTpTransport<'_> {
    fn send_frame(
        &self,
        channel: u8,
        id: u32,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    ) -> Result<(), String> {
        self.endpoint
            .send_iso_tp_frame(channel, id, is_fd, brs, data)
    }

    fn receive_frame(&self, timeout: Duration) -> IsoTpReceive {
        match self.endpoint.receive_timeout(timeout) {
            ReceiveOutcome::Frame(message) => IsoTpReceive::Frame(message),
            ReceiveOutcome::Timeout => IsoTpReceive::Timeout,
            ReceiveOutcome::Closed(error) => IsoTpReceive::Closed(error),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn send_isotp_payload_endpoint(
    endpoint: &ScriptEndpoint,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    payload: &[u8],
) -> Result<(), String> {
    let transport = EndpointIsoTpTransport { endpoint };
    crate::isotp::send_isotp_payload_via(&transport, cancel, channel, is_fd, tx_id, rx_id, payload)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn receive_isotp_payload_endpoint(
    endpoint: &ScriptEndpoint,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let transport = EndpointIsoTpTransport { endpoint };
    crate::isotp::receive_isotp_payload_via(
        &transport, cancel, channel, is_fd, tx_id, rx_id, timeout,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn request_isotp_payload_endpoint(
    endpoint: &ScriptEndpoint,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    payload: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let transport = EndpointIsoTpTransport { endpoint };
    crate::isotp::request_isotp_payload_via(
        &transport, cancel, channel, is_fd, tx_id, rx_id, payload, timeout,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn send_isotp_payload(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    payload: &[u8],
    existing_rx: Option<&std_mpsc::Receiver<CanMessage>>,
) -> Result<(), String> {
    crate::isotp::send_uds_payload(
        tx,
        stats,
        cancel,
        channel,
        is_fd,
        tx_id,
        rx_id,
        existing_rx,
        payload,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn receive_isotp_payload(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    rx: &std_mpsc::Receiver<CanMessage>,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    crate::isotp::receive_uds_payload(tx, stats, cancel, channel, is_fd, tx_id, rx_id, rx, timeout)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn request_isotp_payload(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    payload: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let (msg_tx, msg_rx) = std_mpsc::sync_channel(512);
    let (sub_id, _) = stats.subscribe_script_messages(msg_tx)?;

    let result = (|| -> Result<Vec<u8>, String> {
        send_uds_payload(
            tx,
            stats,
            cancel,
            channel,
            is_fd,
            tx_id,
            rx_id,
            Some(&msg_rx),
            payload,
        )?;
        receive_uds_payload(
            tx, stats, cancel, channel, is_fd, tx_id, rx_id, &msg_rx, timeout,
        )
    })();

    let _ = stats.unsubscribe_script_messages(sub_id);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::service::SimulationService;
    use std::sync::Arc;

    #[test]
    fn default_isotp_timeout_is_one_second() {
        assert_eq!(ISOTP_DEFAULT_RX_TIMEOUT_MS, 1000.0);
    }

    #[test]
    fn isotp_reassembler_still_available_for_tests() {
        let _reassembler = IsoTpReassembler::default();
    }

    #[test]
    fn endpoint_iso_tp_send_uses_the_same_frame_on_both_transports() {
        let cancel = AtomicBool::new(false);
        let expected = vec![0x02, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];

        let (tx, mut rx) = mpsc::unbounded_channel();
        let worker = ScriptEndpoint::worker_command(tx, Arc::new(SharedStats::default()));
        send_isotp_payload_endpoint(&worker, &cancel, 1, false, 0x7E0, 0x7E8, &[0x3E, 0x00])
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
                assert_eq!(channel, 1);
                assert_eq!(id, 0x7E0);
                assert!(!is_extended);
                assert!(!is_fd);
                assert!(brs);
                assert_eq!(data, expected);
            }
            _ => panic!("expected SendCustomFrame"),
        }

        let service = SimulationService::new();
        service.start(true, true).unwrap();
        let sender = service.register_participant(8).unwrap();
        let receiver = service.register_participant(8).unwrap();
        let sim = ScriptEndpoint::simulation(sender);
        send_isotp_payload_endpoint(&sim, &cancel, 1, false, 0x7E0, 0x7E8, &[0x3E, 0x00]).unwrap();

        let received = receiver
            .receive_timeout(Some(Duration::from_secs(1)))
            .unwrap()
            .unwrap();
        assert_eq!(received.frame.channel, 1);
        assert_eq!(received.frame.id, 0x7E0);
        assert!(!received.frame.is_extended);
        assert!(!received.frame.is_fd);
        assert!(!received.frame.brs);
        assert_eq!(received.frame.data, expected);
    }
}
