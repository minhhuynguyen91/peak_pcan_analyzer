use crate::cdd::CddTransportConfig;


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