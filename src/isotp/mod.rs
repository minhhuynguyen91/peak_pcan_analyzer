use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc as std_mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

use crate::cdd::CddTransportConfig;
use crate::state::{CanMessage, SharedStats, WorkerCommand};

const ISOTP_PAD_BYTE: u8 = 0x00;
const ISOTP_FC_TIMEOUT: Duration = Duration::from_millis(1000);

/// Result of waiting for one ISO-TP transport frame.
pub(crate) enum IsoTpReceive {
    Frame(CanMessage),
    Timeout,
    Closed(String),
}

/// Transport boundary used by the ISO-TP protocol logic.
///
/// The legacy worker command path and the script endpoint implement this so
/// segmentation, flow control, reassembly, and timeout behavior stay identical
/// across hardware and simulation.
pub(crate) trait IsoTpTransport {
    fn send_frame(
        &self,
        channel: u8,
        id: u32,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    ) -> Result<(), String>;
    fn receive_frame(&self, timeout: Duration) -> IsoTpReceive;
}

#[derive(Default)]
pub struct IsoTpReassembler {
    expected_len: usize,
    buffer: Vec<u8>,
}

impl IsoTpReassembler {
    /// Feeds a received CAN/CAN-FD frame on `res_can_id` and returns a complete UDS PDU when ready
    pub fn on_rx_frame(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        if data.is_empty() {
            return None;
        }
        let pci_type = data[0] >> 4;
        match pci_type {
            // 0 = Single Frame (SF)
            0x0 => {
                let len = (data[0] & 0x0F) as usize;
                if len > 0 && data.len() >= 1 + len {
                    self.expected_len = 0;
                    self.buffer.clear();
                    return Some(data[1..1 + len].to_vec());
                } else if len == 0 && data.len() >= 2 {
                    // CAN FD SF escape length (0x00 <len> ...)
                    let fd_len = data[1] as usize;
                    if data.len() >= 2 + fd_len {
                        self.expected_len = 0;
                        self.buffer.clear();
                        return Some(data[2..2 + fd_len].to_vec());
                    }
                }
                None
            }
            // 1 = First Frame (FF)
            0x1 => {
                if data.len() >= 2 {
                    let total = (((data[0] & 0x0F) as usize) << 8) | (data[1] as usize);
                    self.expected_len = total;
                    self.buffer.clear();
                    self.buffer.extend_from_slice(&data[2..]);
                }
                None
            }
            // 2 = Consecutive Frame (CF)
            0x2 => {
                if self.expected_len > 0 {
                    self.buffer.extend_from_slice(&data[1..]);
                    if self.buffer.len() >= self.expected_len {
                        self.buffer.truncate(self.expected_len);
                        self.expected_len = 0;
                        return Some(std::mem::take(&mut self.buffer));
                    }
                }
                None
            }
            _ => None,
        }
    }
}

/// Encodes a UDS PDU into one or more ISO-TP CAN / CAN-FD frames
pub fn build_isotp_tx_frames(pdu: &[u8], cfg: &CddTransportConfig) -> Vec<Vec<u8>> {
    let max_frame_len = if cfg.use_can_fd { 64 } else { 8 };

    // Single Frame check
    if pdu.len() <= 7 {
        let mut frame = Vec::with_capacity(8);
        frame.push(pdu.len() as u8);
        frame.extend_from_slice(pdu);
        if cfg.pad_frames {
            while frame.len() < 8 {
                frame.push(cfg.filler_byte);
            }
        }
        return vec![frame];
    }

    if cfg.use_can_fd && pdu.len() <= 62 {
        let mut frame = Vec::with_capacity(64);
        frame.push(0x00);
        frame.push(pdu.len() as u8);
        frame.extend_from_slice(pdu);
        if cfg.pad_frames {
            let target = next_fd_dlc_len(frame.len());
            while frame.len() < target {
                frame.push(cfg.filler_byte);
            }
        }
        return vec![frame];
    }

    // Multi-Frame (FF + CFs)
    let mut frames = Vec::new();
    let total = pdu.len().min(4095);
    let ff_chunk = (max_frame_len - 2).min(total);

    let mut ff = Vec::with_capacity(max_frame_len);
    ff.push(0x10 | ((total >> 8) as u8 & 0x0F));
    ff.push((total & 0xFF) as u8);
    ff.extend_from_slice(&pdu[..ff_chunk]);
    frames.push(ff);

    let mut offset = ff_chunk;
    let mut seq: u8 = 1;
    while offset < total {
        let chunk = (max_frame_len - 1).min(total - offset);
        let mut cf = Vec::with_capacity(max_frame_len);
        cf.push(0x20 | (seq & 0x0F));
        cf.extend_from_slice(&pdu[offset..offset + chunk]);
        if cfg.pad_frames {
            let target = if cfg.use_can_fd {
                next_fd_dlc_len(cf.len())
            } else {
                8
            };
            while cf.len() < target {
                cf.push(cfg.filler_byte);
            }
        }
        frames.push(cf);
        offset += chunk;
        seq = (seq + 1) & 0x0F;
    }

    frames
}

pub fn decode_uds_response_summary(pdu: &[u8]) -> (bool, String) {
    if pdu.is_empty() {
        return (false, "Empty PDU".to_string());
    }
    if pdu[0] == 0x7F && pdu.len() >= 3 {
        let req_sid = pdu[1];
        let nrc = pdu[2];
        let nrc_text = match nrc {
            0x10 => "GeneralReject",
            0x11 => "ServiceNotSupported",
            0x12 => "SubFunctionNotSupported",
            0x13 => "IncorrectMessageLengthOrInvalidFormat",
            0x22 => "ConditionsNotCorrect",
            0x24 => "RequestSequenceError",
            0x31 => "RequestOutOfRange",
            0x33 => "SecurityAccessDenied",
            0x35 => "InvalidKey",
            0x36 => "ExceedNumberOfAttempts",
            0x37 => "RequiredTimeDelayNotExpired",
            0x72 => "GeneralProgrammingFailure",
            0x78 => "ResponsePending (0x78)",
            0x7E => "SubFunctionNotSupportedInActiveSession",
            0x7F => "ServiceNotSupportedInActiveSession",
            _ => "NegativeResponse",
        };
        return (
            false,
            format!("NRC 0x{nrc:02X} ({nrc_text}) for SID 0x{req_sid:02X}"),
        );
    }

    (true, format!("Positive Response (SID 0x{:02X})", pdu[0]))
}

fn next_fd_dlc_len(len: usize) -> usize {
    match len {
        0..=8 => 8,
        9..=12 => 12,
        13..=16 => 16,
        17..=20 => 20,
        21..=24 => 24,
        25..=32 => 32,
        33..=48 => 48,
        _ => 64,
    }
}

/// Send a complete UDS PDU over ISO-TP using the existing worker command
/// channel. Multi-frame transmissions wait for flow control from the ECU.
#[allow(clippy::too_many_arguments)]
pub fn send_uds_payload(
    tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    existing_rx: Option<&std_mpsc::Receiver<CanMessage>>,
    payload: &[u8],
) -> Result<(), String> {
    let transport = CddTransportConfig {
        use_can_fd: is_fd,
        ..Default::default()
    };
    send_uds_payload_with_transport(
        tx,
        stats,
        cancel,
        channel,
        tx_id,
        rx_id,
        payload,
        &transport,
        existing_rx,
    )
}

/// Send a complete UDS PDU using a CDD transport configuration, reusing CAN
/// FD enablement, BRS, DLC/padding, STmin and block size. Multi-frame
/// transmissions wait for flow control from the ECU.
#[allow(clippy::too_many_arguments)]
pub fn send_uds_payload_with_transport(
    tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    cancel: &AtomicBool,
    channel: u8,
    tx_id: u32,
    rx_id: u32,
    payload: &[u8],
    transport: &CddTransportConfig,
    existing_rx: Option<&std_mpsc::Receiver<CanMessage>>,
) -> Result<(), String> {
    let frames = prepare_isotp_frames(payload, transport)?;
    let receiver = if frames.len() == 1 {
        LegacyReceiver::None
    } else if let Some(rx) = existing_rx {
        LegacyReceiver::Borrowed(rx)
    } else {
        let (msg_tx, msg_rx) = std_mpsc::sync_channel(256);
        let (subscription_id, _) = stats.subscribe_script_messages(msg_tx)?;
        LegacyReceiver::Owned {
            stats,
            subscription_id,
            receiver: msg_rx,
        }
    };
    let worker = WorkerIsoTpTransport { tx, receiver };
    send_isotp_frames_via(&worker, cancel, channel, tx_id, rx_id, &frames, transport)
}

fn prepare_isotp_frames(
    payload: &[u8],
    transport: &CddTransportConfig,
) -> Result<Vec<Vec<u8>>, String> {
    if payload.is_empty() {
        return Err("ISO-TP payload cannot be empty".to_string());
    }
    if payload.len() > 4095 {
        return Err("ISO-TP payload exceeds 4095-byte limit".to_string());
    }
    Ok(build_isotp_tx_frames(payload, transport))
}

#[allow(clippy::too_many_arguments)]
fn send_isotp_frames_via<T: IsoTpTransport + ?Sized>(
    transport: &T,
    cancel: &AtomicBool,
    channel: u8,
    tx_id: u32,
    rx_id: u32,
    frames: &[Vec<u8>],
    config: &CddTransportConfig,
) -> Result<(), String> {
    if frames.len() == 1 {
        return send_raw_uds_frame(
            transport,
            cancel,
            channel,
            config.use_can_fd,
            tx_id,
            &frames[0],
            config.brs,
        );
    }

    send_raw_uds_frame(
        transport,
        cancel,
        channel,
        config.use_can_fd,
        tx_id,
        &frames[0],
        config.brs,
    )?;

    let (mut block_size, mut st_min) = wait_for_flow_control(transport, cancel, channel, rx_id)?;
    let mut offset = 1usize;

    while offset < frames.len() {
        if !st_min.is_zero() {
            sleep_interruptible(st_min, cancel)?;
        }

        let mut count: u8 = 0;
        while offset < frames.len() && (block_size == 0 || count < block_size) {
            send_raw_uds_frame(
                transport,
                cancel,
                channel,
                config.use_can_fd,
                tx_id,
                &frames[offset],
                config.brs,
            )?;
            offset += 1;
            count = count.wrapping_add(1);
        }

        if offset < frames.len() && block_size > 0 {
            let next_fc = wait_for_flow_control(transport, cancel, channel, rx_id)?;
            block_size = next_fc.0;
            st_min = next_fc.1;
        }
    }

    Ok(())
}

/// Send a complete UDS PDU through an endpoint-backed transport.
#[allow(clippy::too_many_arguments)]
pub(crate) fn send_isotp_payload_via<T: IsoTpTransport + ?Sized>(
    transport: &T,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    payload: &[u8],
) -> Result<(), String> {
    let config = CddTransportConfig {
        use_can_fd: is_fd,
        ..Default::default()
    };
    let frames = prepare_isotp_frames(payload, &config)?;
    send_isotp_frames_via(transport, cancel, channel, tx_id, rx_id, &frames, &config)
}

/// Receive and reassemble a UDS PDU through an endpoint-backed transport.
#[allow(clippy::too_many_arguments)]
pub(crate) fn receive_isotp_payload_via<T: IsoTpTransport + ?Sized>(
    transport: &T,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    receive_uds_payload_via_impl(
        transport, cancel, channel, is_fd, tx_id, rx_id, timeout, false,
    )
}

/// Send a UDS request and receive its response through one transport.
#[allow(clippy::too_many_arguments)]
pub(crate) fn request_isotp_payload_via<T: IsoTpTransport + ?Sized>(
    transport: &T,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    payload: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    send_isotp_payload_via(transport, cancel, channel, is_fd, tx_id, rx_id, payload)?;
    receive_isotp_payload_via(transport, cancel, channel, is_fd, tx_id, rx_id, timeout)
}

/// Wait for a complete UDS response PDU over ISO-TP. NRC 0x78 (Response
/// Pending) is handled internally by extending the deadline and continuing to
/// wait, mirroring the existing ISO-TP timeout logic. Flow Control frames are
/// emitted automatically when the ECU starts a multi-frame response.
#[allow(clippy::too_many_arguments)]
pub fn receive_uds_payload(
    tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    _stats: &SharedStats,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    msg_rx: &std_mpsc::Receiver<CanMessage>,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let worker = WorkerIsoTpTransport {
        tx,
        receiver: LegacyReceiver::Borrowed(msg_rx),
    };
    receive_uds_payload_via_impl(
        &worker, cancel, channel, is_fd, tx_id, rx_id, timeout, false,
    )
}

/// Wait for a response using the ISO 14229 P2* budget: NRC 0x78 extends the
/// wait until the P2* deadline instead of restarting a full P2 timeout.
#[allow(clippy::too_many_arguments)]
pub fn receive_uds_payload_pending(
    tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    _stats: &SharedStats,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    msg_rx: &std_mpsc::Receiver<CanMessage>,
    p2: Duration,
    p2_star: Duration,
) -> Result<Vec<u8>, String> {
    let budget = if p2_star > p2 { p2_star } else { p2 };
    let worker = WorkerIsoTpTransport {
        tx,
        receiver: LegacyReceiver::Borrowed(msg_rx),
    };
    receive_uds_payload_via_impl(&worker, cancel, channel, is_fd, tx_id, rx_id, budget, true)
}

#[allow(clippy::too_many_arguments)]
fn receive_uds_payload_via_impl<T: IsoTpTransport + ?Sized>(
    transport: &T,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    timeout: Duration,
    pending_mode: bool,
) -> Result<Vec<u8>, String> {
    let started = Instant::now();
    let mut deadline = started + timeout;
    let mut reassembler = IsoTpReassembler::default();

    while !cancel.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            return Err(if pending_mode {
                format!(
                    "ISO-TP P2* response timeout ({} ms) waiting for 0x{rx_id:X}",
                    timeout.as_millis()
                )
            } else {
                format!("ISO-TP response timeout waiting for 0x{rx_id:X}")
            });
        }

        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        let msg = match transport.receive_frame(slice) {
            IsoTpReceive::Frame(msg)
                if msg.channel == channel && msg.id == rx_id && !msg.data.is_empty() =>
            {
                msg
            }
            IsoTpReceive::Frame(_) | IsoTpReceive::Timeout => continue,
            IsoTpReceive::Closed(error) => return Err(error),
        };

        // The ECU started a multi-frame response: acknowledge it with FC.
        if msg.data[0] >> 4 == 0x1 {
            let _ = send_flow_control_via(transport, cancel, channel, is_fd, tx_id, 0x00, 0x00);
        }

        if let Some(pdu) = reassembler.on_rx_frame(&msg.data) {
            // UDS NRC 0x78 (RequestCorrectlyReceived-ResponsePending) -> keep waiting
            if pdu.len() >= 3 && pdu[0] == 0x7F && pdu[2] == 0x78 {
                if pending_mode {
                    deadline = started + timeout;
                } else {
                    deadline = Instant::now() + timeout;
                }
                continue;
            }
            return Ok(pdu);
        }
    }

    Err("Script stopped by user".to_string())
}

/// Send a raw ISO-TP Flow Control frame (PCI 0x3) on the tester's request ID.
pub fn send_flow_control(
    tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    block_size: u8,
    st_min: u8,
) -> Result<(), String> {
    let worker = WorkerIsoTpTransport {
        tx,
        receiver: LegacyReceiver::None,
    };
    send_flow_control_via(&worker, cancel, channel, is_fd, tx_id, block_size, st_min)
}

#[allow(clippy::too_many_arguments)]
fn send_flow_control_via<T: IsoTpTransport + ?Sized>(
    transport: &T,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    block_size: u8,
    st_min: u8,
) -> Result<(), String> {
    let mut fc = vec![0x30, block_size, st_min];
    pad_uds_frame(&mut fc, is_fd);
    send_raw_uds_frame(transport, cancel, channel, is_fd, tx_id, &fc, true)
}

fn send_raw_uds_frame<T: IsoTpTransport + ?Sized>(
    transport: &T,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    data: &[u8],
    brs: bool,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Script stopped by user".to_string());
    }
    let mut data = data.to_vec();
    pad_uds_frame(&mut data, is_fd);
    transport.send_frame(channel, tx_id, is_fd, brs, data)
}

enum LegacyReceiver<'a> {
    Borrowed(&'a std_mpsc::Receiver<CanMessage>),
    Owned {
        stats: &'a SharedStats,
        subscription_id: u64,
        receiver: std_mpsc::Receiver<CanMessage>,
    },
    None,
}

impl LegacyReceiver<'_> {
    fn as_receiver(&self) -> Option<&std_mpsc::Receiver<CanMessage>> {
        match self {
            Self::Borrowed(receiver) => Some(receiver),
            Self::Owned { receiver, .. } => Some(receiver),
            Self::None => None,
        }
    }
}

impl Drop for LegacyReceiver<'_> {
    fn drop(&mut self) {
        if let Self::Owned {
            stats,
            subscription_id,
            ..
        } = self
        {
            let _ = stats.unsubscribe_script_messages(*subscription_id);
        }
    }
}

struct WorkerIsoTpTransport<'a> {
    tx: &'a tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    receiver: LegacyReceiver<'a>,
}

impl IsoTpTransport for WorkerIsoTpTransport<'_> {
    fn send_frame(
        &self,
        channel: u8,
        id: u32,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    ) -> Result<(), String> {
        self.tx
            .send(WorkerCommand::SendCustomFrame {
                channel,
                id,
                is_extended: id > 0x7FF,
                is_fd,
                brs,
                data,
            })
            .map_err(|_| "Failed to queue CAN frame".to_string())
    }

    fn receive_frame(&self, timeout: Duration) -> IsoTpReceive {
        let Some(receiver) = self.receiver.as_receiver() else {
            return IsoTpReceive::Closed("CAN message subscription closed".to_string());
        };
        match receiver.recv_timeout(timeout) {
            Ok(message) => IsoTpReceive::Frame(message),
            Err(std_mpsc::RecvTimeoutError::Timeout) => IsoTpReceive::Timeout,
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                IsoTpReceive::Closed("CAN message subscription closed".to_string())
            }
        }
    }
}

fn pad_uds_frame(buf: &mut Vec<u8>, is_fd: bool) {
    let target_len = if !is_fd || buf.len() <= 8 {
        8
    } else {
        match buf.len() {
            9..=12 => 12,
            13..=16 => 16,
            17..=20 => 20,
            21..=24 => 24,
            25..=32 => 32,
            33..=48 => 48,
            _ => 64,
        }
    };
    buf.resize(target_len, ISOTP_PAD_BYTE);
}

fn parse_st_min(st_min: u8) -> Duration {
    match st_min {
        0x00..=0x7F => Duration::from_millis(st_min as u64),
        0xF1..=0xF9 => Duration::from_micros(((st_min - 0xF0) as u64) * 100),
        _ => Duration::from_millis(127),
    }
}

fn sleep_interruptible(duration: Duration, cancel: &AtomicBool) -> Result<(), String> {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err("Script stopped by user".to_string());
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        thread::sleep(rem.min(Duration::from_millis(5)));
    }
    Ok(())
}

fn wait_for_flow_control<T: IsoTpTransport + ?Sized>(
    transport: &T,
    cancel: &AtomicBool,
    channel: u8,
    rx_id: u32,
) -> Result<(u8, Duration), String> {
    let mut deadline = Instant::now() + ISOTP_FC_TIMEOUT;

    while !cancel.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "ISO-TP Flow Control timeout waiting for 0x{rx_id:X}"
            ));
        }

        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        match transport.receive_frame(slice) {
            IsoTpReceive::Frame(msg)
                if msg.channel == channel && msg.id == rx_id && msg.data.len() >= 3 =>
            {
                let pci_type = msg.data[0] >> 4;
                if pci_type != 0x3 {
                    continue;
                }
                let flow_status = msg.data[0] & 0x0F;
                match flow_status {
                    0x0 => {
                        let block_size = msg.data[1];
                        let st_min = parse_st_min(msg.data[2]);
                        return Ok((block_size, st_min));
                    }
                    0x1 => {
                        deadline = Instant::now() + ISOTP_FC_TIMEOUT;
                    }
                    0x2 => {
                        return Err("ISO-TP Flow Control Overflow (0x32) from ECU".to_string());
                    }
                    _ => {
                        return Err(format!("Invalid ISO-TP Flow Status: 0x{flow_status:X}"));
                    }
                }
            }
            IsoTpReceive::Frame(_) | IsoTpReceive::Timeout => {}
            IsoTpReceive::Closed(error) => return Err(error),
        }
    }

    Err("Script stopped by user".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdd::CddTransportConfig;

    fn classic_config(pad: bool, filler: u8) -> CddTransportConfig {
        CddTransportConfig {
            use_can_fd: false,
            pad_frames: pad,
            filler_byte: filler,
            ..Default::default()
        }
    }

    fn fd_config(pad: bool, filler: u8) -> CddTransportConfig {
        CddTransportConfig {
            use_can_fd: true,
            pad_frames: pad,
            filler_byte: filler,
            ..Default::default()
        }
    }

    fn reassemble(frames: &[Vec<u8>]) -> Option<Vec<u8>> {
        let mut r = IsoTpReassembler::default();
        let mut out = None;
        for f in frames {
            if let Some(pdu) = r.on_rx_frame(f) {
                out = Some(pdu);
            }
        }
        out
    }

    #[test]
    fn classic_single_frame_pads_and_uses_low_nibble_length() {
        let frames = build_isotp_tx_frames(&[0x22, 0xF1, 0x90], &classic_config(true, 0xCC));
        assert_eq!(frames.len(), 1);
        assert_eq!(
            frames[0],
            vec![0x03, 0x22, 0xF1, 0x90, 0xCC, 0xCC, 0xCC, 0xCC]
        );
    }

    #[test]
    fn classic_single_frame_without_padding_is_trimmed() {
        let frames = build_isotp_tx_frames(&[0x3E, 0x00], &classic_config(false, 0));
        assert_eq!(frames, vec![vec![0x02, 0x3E, 0x00]]);
    }

    #[test]
    fn classic_multi_frame_splits_into_ff_and_numbered_cfs() {
        let cfg = classic_config(false, 0);
        let pdu: Vec<u8> = (0..10).collect();
        let frames = build_isotp_tx_frames(&pdu, &cfg);
        assert_eq!(frames.len(), 2);
        assert_eq!(&frames[0][..2], &[0x10, 0x0A]);
        assert_eq!(frames[0].len(), 8);
        assert_eq!(&frames[1][..1], &[0x21]);
        assert_eq!(frames[1].len(), 5);
        assert_eq!(reassemble(&frames).unwrap(), pdu);
    }

    #[test]
    fn classic_multi_frame_wraps_sequence_number_after_fifteen() {
        let cfg = classic_config(false, 0);
        let pdu: Vec<u8> = (0..200).map(|i| i as u8).collect();
        let frames = build_isotp_tx_frames(&pdu, &cfg);
        // 6 bytes in FF, then ceil(194/7) = 28 consecutive frames.
        assert_eq!(frames.len(), 29);
        assert_eq!(
            frames[15][0], 0x2F,
            "fifteenth CF carries sequence number 0xF"
        );
        assert_eq!(frames[16][0], 0x20, "sequence number wraps back to 0x0");
    }

    #[test]
    fn fd_single_frame_escape_encodes_length_and_padding() {
        let cfg = fd_config(true, 0xAA);
        let pdu: Vec<u8> = (1..=20).collect();
        let frames = build_isotp_tx_frames(&pdu, &cfg);
        assert_eq!(frames.len(), 1);
        // 2-byte escape header + 20 bytes = 22, rounded up to the 24-byte FD DLC.
        assert_eq!(frames[0].len(), 24);
        assert_eq!(&frames[0][..2], &[0x00, 0x14]);
        assert_eq!(&frames[0][2..22], pdu.as_slice());
        assert!(frames[0][22..].iter().all(|b| *b == 0xAA));
        assert_eq!(reassemble(&frames).unwrap(), pdu);
    }

    #[test]
    fn fd_multi_frame_round_trips_large_payload() {
        let cfg = fd_config(true, 0x00);
        let pdu: Vec<u8> = (0..100).map(|i| i as u8).collect();
        let frames = build_isotp_tx_frames(&pdu, &cfg);
        assert!(frames.len() >= 2);
        assert_eq!(frames[0].len(), 64);
        assert_eq!(reassemble(&frames).unwrap(), pdu);
    }

    #[test]
    fn reassembler_ignores_empty_and_unknown_pci_frames() {
        let mut r = IsoTpReassembler::default();
        assert_eq!(r.on_rx_frame(&[]), None);
        assert_eq!(
            r.on_rx_frame(&[0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]),
            None
        );
        assert_eq!(r.on_rx_frame(&[0x50, 0x01]), None);
    }

    #[test]
    fn fd_single_frame_clears_stale_multi_frame_state() {
        let mut r = IsoTpReassembler::default();
        assert_eq!(r.on_rx_frame(&[0x10, 0x20, 1, 2, 3, 4, 5, 6]), None);
        let pdu = vec![
            0x22, 0xF1, 0x90, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09,
        ];
        let mut sf = vec![0x00, pdu.len() as u8];
        sf.extend_from_slice(&pdu);
        assert_eq!(r.on_rx_frame(&sf), Some(pdu));
        // A stray CF after the single frame must not complete the stale message.
        assert_eq!(r.on_rx_frame(&[0x21, 0xFF, 0xFF]), None);
    }

    #[test]
    fn decode_uds_response_summary_classifies_positive_and_negative() {
        assert_eq!(
            decode_uds_response_summary(&[]),
            (false, "Empty PDU".to_string())
        );
        assert_eq!(
            decode_uds_response_summary(&[0x62, 0xF1, 0x90]),
            (true, "Positive Response (SID 0x62)".to_string())
        );
        let (ok, text) = decode_uds_response_summary(&[0x7F, 0x22, 0x31]);
        assert!(!ok);
        assert!(text.contains("NRC 0x31"));
        assert!(text.contains("RequestOutOfRange"));
        assert!(text.contains("SID 0x22"));
        let (_, unknown) = decode_uds_response_summary(&[0x7F, 0x22, 0x99]);
        assert!(unknown.contains("NegativeResponse"));
    }

    #[test]
    fn st_min_parsing_handles_millisecond_microsecond_and_invalid_values() {
        assert_eq!(parse_st_min(0x00), Duration::from_millis(0));
        assert_eq!(parse_st_min(0x20), Duration::from_millis(32));
        assert_eq!(parse_st_min(0xF1), Duration::from_micros(100));
        assert_eq!(parse_st_min(0xF9), Duration::from_micros(900));
        assert_eq!(parse_st_min(0xFA), Duration::from_millis(127));
    }

    #[test]
    fn pad_uds_frame_rounds_up_to_can_or_fd_dlc() {
        let mut classic = vec![0x02, 0x3E, 0x00];
        pad_uds_frame(&mut classic, false);
        assert_eq!(classic.len(), 8);
        assert!(classic[3..].iter().all(|b| *b == 0));

        let mut fd = vec![0u8; 9];
        pad_uds_frame(&mut fd, true);
        assert_eq!(fd.len(), 12);
        let mut fd_large = vec![0u8; 33];
        pad_uds_frame(&mut fd_large, true);
        assert_eq!(fd_large.len(), 48);
    }
}
