use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc as std_mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::state::{CanMessage, SharedStats, WorkerCommand};

const ISOTP_PAD_BYTE: u8 = 0x00;
const ISOTP_FC_TIMEOUT: Duration = Duration::from_millis(1000);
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
        return send_raw_isotp_frame(tx, cancel, channel, is_fd, tx_id, frame);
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
        send_raw_isotp_frame(tx, cancel, channel, is_fd, tx_id, ff)?;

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
            send_raw_isotp_frame(tx, cancel, channel, is_fd, tx_id, cf)?;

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

#[allow(clippy::too_many_arguments)]
pub(crate) fn receive_isotp_payload(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    rx: &std_mpsc::Receiver<CanMessage>,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let mut deadline = Instant::now() + timeout;

    while !cancel.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!("ISO-TP response timeout waiting for 0x{rx_id:X}"));
        }

        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        let msg = match rx.recv_timeout(slice) {
            Ok(msg) if msg.channel == channel && msg.id == rx_id && !msg.data.is_empty() => msg,
            Ok(_) | Err(std_mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                return Err("CAN message subscription closed".to_string());
            }
        };

        let pci_type = msg.data[0] >> 4;
        match pci_type {
            // 0x0: Single Frame (SF)
            0x0 => {
                let low_nibble = (msg.data[0] & 0x0F) as usize;
                let (sf_len, start_idx) = if low_nibble > 0 {
                    (low_nibble, 1)
                } else if msg.data.len() >= 2 {
                    // CAN FD Single Frame escape (byte 0 == 0x00, byte 1 == length)
                    (msg.data[1] as usize, 2)
                } else {
                    return Err("Malformed ISO-TP Single Frame".to_string());
                };

                if msg.data.len() < start_idx + sf_len {
                    return Err(format!(
                        "Truncated ISO-TP Single Frame: expected {sf_len} bytes, got {}",
                        msg.data.len().saturating_sub(start_idx)
                    ));
                }

                let payload = msg.data[start_idx..start_idx + sf_len].to_vec();

                // UDS NRC 0x78 (RequestCorrectlyReceived-ResponsePending) -> keep waiting
                if payload.len() >= 3 && payload[0] == 0x7F && payload[2] == 0x78 {
                    deadline = Instant::now() + timeout;
                    continue;
                }

                return Ok(payload);
            }

            // 0x1: First Frame (FF) -> send Flow Control (CTS) and collect Consecutive Frames
            0x1 => {
                if msg.data.len() < 2 {
                    return Err("Malformed ISO-TP First Frame".to_string());
                }

                let mut total_len =
                    (((msg.data[0] & 0x0F) as usize) << 8) | (msg.data[1] as usize);
                let header_len = if total_len == 0 {
                    if msg.data.len() < 6 {
                        return Err("Malformed extended ISO-TP First Frame".to_string());
                    }
                    total_len = u32::from_be_bytes([
                        msg.data[2],
                        msg.data[3],
                        msg.data[4],
                        msg.data[5],
                    ]) as usize;
                    6
                } else {
                    2
                };

                if total_len == 0 {
                    return Err("ISO-TP First Frame reported zero length".to_string());
                }

                let mut assembled = Vec::with_capacity(total_len);
                let first_chunk = &msg.data[header_len..];
                let take = first_chunk.len().min(total_len);
                assembled.extend_from_slice(&first_chunk[..take]);

                send_raw_isotp_frame(tx, cancel, channel, is_fd, tx_id, vec![0x30, 0x00, 0x00])?;

                let mut expected_sn: u8 = 1;
                let mut cf_deadline = Instant::now() + ISOTP_FC_TIMEOUT;

                while assembled.len() < total_len {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("Script stopped by user".to_string());
                    }
                    let now_cf = Instant::now();
                    if now_cf >= cf_deadline {
                        return Err(format!(
                            "ISO-TP Consecutive Frame timeout ({}/{} bytes received)",
                            assembled.len(),
                            total_len
                        ));
                    }

                    let cf_slice = cf_deadline
                        .saturating_duration_since(now_cf)
                        .min(Duration::from_millis(20));

                    let cf_msg = match rx.recv_timeout(cf_slice) {
                        Ok(m) if m.channel == channel && m.id == rx_id && !m.data.is_empty() => m,
                        Ok(_) | Err(std_mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                            return Err("CAN message subscription closed".to_string());
                        }
                    };

                    if (cf_msg.data[0] >> 4) != 0x2 {
                        continue;
                    }

                    let sn = cf_msg.data[0] & 0x0F;
                    if sn != expected_sn {
                        return Err(format!(
                            "ISO-TP sequence error: expected SN 0x{expected_sn:X}, got 0x{sn:X}"
                        ));
                    }

                    let remaining = total_len - assembled.len();
                    let chunk = &cf_msg.data[1..];
                    let take = chunk.len().min(remaining);
                    assembled.extend_from_slice(&chunk[..take]);

                    expected_sn = (expected_sn + 1) & 0x0F;
                    cf_deadline = Instant::now() + ISOTP_FC_TIMEOUT;
                }

                return Ok(assembled);
            }

            _ => continue,
        }
    }

    Err("Script stopped by user".to_string())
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
        send_isotp_payload(
            tx,
            stats,
            cancel,
            channel,
            is_fd,
            tx_id,
            rx_id,
            payload,
            Some(&msg_rx),
        )?;
        receive_isotp_payload(tx, &msg_rx, cancel, channel, is_fd, tx_id, rx_id, timeout)
    })();

    let _ = stats.unsubscribe_script_messages(sub_id);
    result
}

fn pad_isotp_frame(buf: &mut Vec<u8>, is_fd: bool) {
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

fn send_raw_isotp_frame(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    cancel: &AtomicBool,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    mut data: Vec<u8>,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Script stopped by user".to_string());
    }
    pad_isotp_frame(&mut data, is_fd);
    tx.send(WorkerCommand::SendCustomFrame {
        channel,
        id: tx_id,
        is_extended: tx_id > 0x7FF,
        is_fd,
        data,
    })
    .map_err(|_| "Failed to queue CAN frame".to_string())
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
