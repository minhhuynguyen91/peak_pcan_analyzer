use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc as std_mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

use crate::state::{CanMessage, SharedStats, WorkerCommand};
use crate::cdd::CddTransportConfig;

const ISOTP_PAD_BYTE: u8 = 0x00;
const ISOTP_FC_TIMEOUT: Duration = Duration::from_millis(1000);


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
    if payload.is_empty() {
        return Err("ISO-TP payload cannot be empty".to_string());
    }
    if payload.len() > 4095 {
        return Err("ISO-TP payload exceeds 4095-byte limit".to_string());
    }

    let max_sf_len = if is_fd { 62 } else { 7 };
    if payload.len() <= max_sf_len {
        let mut frame = Vec::with_capacity(64);
        if payload.len() <= 7 {
            frame.push(payload.len() as u8);
        } else {
            frame.push(0x00);
            frame.push(payload.len() as u8);
        }
        frame.extend_from_slice(payload);
        return send_raw_uds_frame(tx, cancel, channel, is_fd, tx_id, frame);
    }

    let mut owned_sub: Option<(u64, std_mpsc::Receiver<CanMessage>)> = None;
    let fc_rx: &std_mpsc::Receiver<CanMessage> = if let Some(rx) = existing_rx {
        rx
    } else {
        let (fc_tx, rx) = std_mpsc::sync_channel(256);
        let (sub_id, _) = stats.subscribe_script_messages(fc_tx)?;
        owned_sub = Some((sub_id, rx));
        &owned_sub.as_ref().unwrap().1
    };

    let transfer_result = (|| -> Result<(), String> {
        let total_len = payload.len();
        let ff_capacity = if is_fd { 62 } else { 6 };

        let mut ff = Vec::with_capacity(64);
        ff.push(0x10 | ((total_len >> 8) as u8 & 0x0F));
        ff.push((total_len & 0xFF) as u8);
        ff.extend_from_slice(&payload[..ff_capacity]);
        send_raw_uds_frame(tx, cancel, channel, is_fd, tx_id, ff)?;

        let mut offset = ff_capacity;
        let mut seq_num: u8 = 1;
        let cf_capacity = if is_fd { 63 } else { 7 };

        let (mut block_size, mut st_min) = wait_for_flow_control(fc_rx, cancel, channel, rx_id)?;
        let mut frames_in_block: u8 = 0;

        while offset < total_len {
            if !st_min.is_zero() {
                sleep_interruptible(st_min, cancel)?;
            }

            let end = (offset + cf_capacity).min(total_len);
            let mut cf = Vec::with_capacity(64);
            cf.push(0x20 | (seq_num & 0x0F));
            cf.extend_from_slice(&payload[offset..end]);
            send_raw_uds_frame(tx, cancel, channel, is_fd, tx_id, cf)?;

            offset = end;
            seq_num = (seq_num + 1) & 0x0F;
            frames_in_block = frames_in_block.wrapping_add(1);

            if offset < total_len && block_size > 0 && frames_in_block >= block_size {
                let next_fc = wait_for_flow_control(fc_rx, cancel, channel, rx_id)?;
                block_size = next_fc.0;
                st_min = next_fc.1;
                frames_in_block = 0;
            }
        }

        Ok(())
    })();

    if let Some((sub_id, _)) = owned_sub {
        let _ = stats.unsubscribe_script_messages(sub_id);
    }
    transfer_result
}

/// Wait for a complete UDS response PDU over ISO-TP. NRC 0x78 (Response
/// Pending) is handled internally by extending the deadline and continuing to
/// wait, mirroring the existing ISO-TP timeout logic.
#[allow(clippy::too_many_arguments)]
pub fn receive_uds_payload(
    _tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    _stats: &SharedStats,
    cancel: &AtomicBool,
    channel: u8,
    _is_fd: bool,
    _tx_id: u32,
    rx_id: u32,
    msg_rx: &std_mpsc::Receiver<CanMessage>,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let mut deadline = Instant::now() + timeout;
    let mut reassembler = IsoTpReassembler::default();

    while !cancel.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!("ISO-TP response timeout waiting for 0x{rx_id:X}"));
        }

        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        let msg = match msg_rx.recv_timeout(slice) {
            Ok(msg)
                if msg.channel == channel && msg.id == rx_id && !msg.data.is_empty() =>
            {
                msg
            }
            Ok(_) | Err(std_mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                return Err("CAN message subscription closed".to_string());
            }
        };

        if let Some(pdu) = reassembler.on_rx_frame(&msg.data) {
            // UDS NRC 0x78 (RequestCorrectlyReceived-ResponsePending) -> keep waiting
            if pdu.len() >= 3 && pdu[0] == 0x7F && pdu[2] == 0x78 {
                deadline = Instant::now() + timeout;
                continue;
            }
            return Ok(pdu);
        }
    }

    Err("Script stopped by user".to_string())
}

fn send_raw_uds_frame(
    tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    mut data: Vec<u8>,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Script stopped by user".to_string());
    }
    pad_uds_frame(&mut data, is_fd);
    tx.send(WorkerCommand::SendCustomFrame {
        channel,
        id: tx_id,
        is_extended: tx_id > 0x7FF,
        is_fd,
        data,
    })
    .map_err(|_| "Failed to queue CAN frame".to_string())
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

fn wait_for_flow_control(
    rx: &std_mpsc::Receiver<CanMessage>,
    cancel: &AtomicBool,
    channel: u8,
    rx_id: u32,
) -> Result<(u8, Duration), String> {
    let mut deadline = Instant::now() + ISOTP_FC_TIMEOUT;

    while !cancel.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!("ISO-TP Flow Control timeout waiting for 0x{rx_id:X}"));
        }

        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        match rx.recv_timeout(slice) {
            Ok(msg) if msg.channel == channel && msg.id == rx_id && msg.data.len() >= 3 => {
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
            Ok(_) | Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                return Err("CAN message subscription closed".to_string());
            }
        }
    }

    Err("Script stopped by user".to_string())
}