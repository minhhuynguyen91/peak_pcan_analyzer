use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxMessageEntry {
    pub id_input: String,
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub data_input: String,
    pub data: Vec<u8>,
    pub cycle_ms: u64,
    pub cyclic_active: bool,
    pub dlc: u8,
    #[serde(default)]
    pub comment: String,
    #[serde(skip)]
    pub last_sent: Option<Instant>,
}

impl TxMessageEntry {
    pub fn new(channel: u8, index: usize) -> Self {
        let default_id = if channel == 1 {
            0x100 + index as u32
        } else {
            0x200 + index as u32
        };
        let default_data = vec![channel, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77];

        Self {
            id_input: format!("0x{:03X}", default_id),
            id: default_id,
            is_extended: false,
            is_fd: true,
            data_input: format!("{:02X} 11 22 33 44 55 66 77", channel),
            data: default_data,
            cycle_ms: 100,
            cyclic_active: false,
            dlc: 8,
            comment: String::new(),
            last_sent: None,
        }
    }

    /// Returns the exact payload byte length for the current DLC and FD mode.
    pub fn max_data_len(&self) -> usize {
        if !self.is_fd {
            return self.dlc.min(8) as usize;
        }
        match self.dlc {
            0..=8 => self.dlc as usize,
            9 => 12,
            10 => 16,
            11 => 20,
            12 => 24,
            13 => 32,
            14 => 48,
            _ => 64,
        }
    }

    /// Returns the exact payload bytes to transmit on the CAN bus,
    /// truncated or zero-padded to match `max_data_len()`.
    pub fn payload_for_tx(&self) -> Vec<u8> {
        let target_len = self.max_data_len();
        let mut payload: Vec<u8> = self.data.iter().copied().take(target_len).collect();
        payload.resize(target_len, 0x00);
        payload
    }

    /// Parses user-edited Hex ID ("0x123" or "123")
    pub fn sync_id_from_input(&mut self) {
        let trimmed = self.id_input.trim();
        let hex = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        if let Ok(parsed) = u32::from_str_radix(hex, 16) {
            self.id = parsed;
            self.is_extended = parsed > 0x7FF;
        }
    }

    /// Called when FD or DLC is committed: caps DLC for Classic CAN, syncs `self.data`
    /// up to `max_data_len()`, and trims `data_input` only if `self.data` had to be shortened.
    pub fn clamp_and_sync_data(&mut self) {
        if !self.is_fd && self.dlc > 8 {
            self.dlc = 8;
        }
        let max_bytes = self.max_data_len();

        if max_bytes == 0 {
            self.data.clear();
            self.data_input.clear();
            return;
        }

        if let Some(bytes) = parse_data_input_with_limit(&self.data_input, max_bytes) {
            self.data = bytes;
        } else if self.data.len() > max_bytes {
            self.data.truncate(max_bytes);
        }

        self.normalize_data_input();
    }

    /// Live-parses `data_input` into `self.data` (capped at `max_data_len()`) WITHOUT modifying
    /// `self.data_input`, so typing or pasting in the text box is never locked or interrupted.
    pub fn sync_data_from_input(&mut self) {
        let max_bytes = self.max_data_len();
        if max_bytes == 0 {
            self.data.clear();
            return;
        }

        if let Some(bytes) = parse_data_input_with_limit(&self.data_input, max_bytes) {
            self.data = bytes;
        } else if self.data_input.trim().is_empty() {
            self.data.clear();
        }
    }

    /// Formats `self.data` (capped at `max_data_len()`) back into `self.data_input`.
    pub fn normalize_data_input(&mut self) {
        let max_bytes = self.max_data_len();
        if self.data.len() > max_bytes {
            self.data.truncate(max_bytes);
        }
        self.data_input = self
            .data
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
    }
}

fn parse_data_input_with_limit(input: &str, max_bytes: usize) -> Option<Vec<u8>> {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }

    tokens
        .into_iter()
        .take(max_bytes)
        .map(|token| {
            let hex = token
                .strip_prefix("0x")
                .or_else(|| token.strip_prefix("0X"))
                .unwrap_or(token);
            u8::from_str_radix(hex, 16).ok()
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelTxList {
    pub can1_entries: Vec<TxMessageEntry>,
    pub can2_entries: Vec<TxMessageEntry>,
    pub show_tx_window: bool,
    #[serde(skip)]
    pub selected_msg: Option<(u8, usize)>,
}

impl Default for ChannelTxList {
    fn default() -> Self {
        Self {
            can1_entries: vec![TxMessageEntry::new(1, 1)],
            can2_entries: vec![TxMessageEntry::new(2, 1)],
            show_tx_window: false,
            selected_msg: Some((1, 0)),
        }
    }
}

impl ChannelTxList {
    pub fn entries_mut(&mut self, channel: u8) -> &mut Vec<TxMessageEntry> {
        if channel == 1 {
            &mut self.can1_entries
        } else {
            &mut self.can2_entries
        }
    }

    /// Collects all cyclic messages across CAN 1 and CAN 2 whose cycle timer has elapsed,
    /// with each payload padded/truncated to match its configured DLC.
    pub fn collect_due_cyclic(&mut self, now: Instant) -> Vec<(u8, u32, bool, bool, Vec<u8>)> {
        let mut due = Vec::new();

        for (channel, list) in [(1u8, &mut self.can1_entries), (2u8, &mut self.can2_entries)] {
            for entry in list.iter_mut() {
                if !entry.cyclic_active || entry.cycle_ms == 0 {
                    continue;
                }
                let period = Duration::from_millis(entry.cycle_ms);
                let is_due = match entry.last_sent {
                    Some(prev) => now.duration_since(prev) >= period,
                    None => true,
                };
                if is_due {
                    entry.last_sent = Some(now);
                    due.push((
                        channel,
                        entry.id,
                        entry.is_extended,
                        entry.is_fd,
                        entry.payload_for_tx(),
                    ));
                }
            }
        }
        due
    }
}

pub mod fault;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tx_generator_window_is_closed_by_default() {
        assert!(!ChannelTxList::default().show_tx_window);
    }

    #[test]
    fn parses_prefixed_and_plain_hex_bytes_together() {
        let mut entry = TxMessageEntry::new(1, 1);
        entry.data_input = "0x11 22 0X00".to_string();

        entry.sync_data_from_input();

        assert_eq!(entry.data, vec![0x11, 0x22, 0x00]);
        entry.normalize_data_input();
        assert_eq!(entry.data_input, "11 22 00");
    }

    #[test]
    fn keeps_text_unlocked_while_clamping_final_data_to_dlc() {
        let mut entry = TxMessageEntry::new(1, 1);
        entry.dlc = 4;
        entry.data_input = "11 22 33 44 55 66".to_string();

        entry.sync_data_from_input();
        assert_eq!(entry.data, vec![0x11, 0x22, 0x33, 0x44]);
        assert_eq!(entry.data_input, "11 22 33 44 55 66");

        entry.normalize_data_input();
        assert_eq!(entry.data_input, "11 22 33 44");
    }

    #[test]
    fn payload_for_tx_zero_pads_to_selected_dlc_length() {
        let mut entry = TxMessageEntry::new(1, 1);
        entry.is_fd = true;
        entry.dlc = 10; // 16 bytes in CAN FD
        entry.data = vec![0xAA, 0xBB];

        let tx_payload = entry.payload_for_tx();
        assert_eq!(tx_payload.len(), 16);
        assert_eq!(&tx_payload[..4], &[0xAA, 0xBB, 0x00, 0x00]);
    }
}
