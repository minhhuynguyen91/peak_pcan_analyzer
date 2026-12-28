use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc as std_mpsc,
};
use std::thread;
use std::time::Duration;

use tokio::sync::mpsc;

use crate::state::{CanMessage, SharedStats, WorkerCommand};
pub(crate) use crate::isotp::{receive_uds_payload, send_uds_payload};
use crate::isotp::IsoTpReassembler;

pub(super) const ISOTP_DEFAULT_RX_TIMEOUT_MS: f64 = 1000.0;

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
    crate::isotp::send_uds_payload(tx, stats, cancel, channel, is_fd, tx_id, rx_id, existing_rx, payload)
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
        send_uds_payload(tx, stats, cancel, channel, is_fd, tx_id, rx_id, Some(&msg_rx), payload)?;
        receive_uds_payload(tx, stats, cancel, channel, is_fd, tx_id, rx_id, &msg_rx, timeout)
    })();

    let _ = stats.unsubscribe_script_messages(sub_id);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_isotp_timeout_is_one_second() {
        assert_eq!(ISOTP_DEFAULT_RX_TIMEOUT_MS, 1000.0);
    }

    #[test]
    fn isotp_reassembler_still_available_for_tests() {
        let _reassembler = IsoTpReassembler::default();
    }
}
