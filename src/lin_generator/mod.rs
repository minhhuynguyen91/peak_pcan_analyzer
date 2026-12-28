use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::state::LinChecksumType;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinMessageEntry {
    pub frame_id_input: String,
    pub frame_id: u8,
    pub length: u8,
    pub data_input: String,
    pub data: Vec<u8>,
    pub cycle_ms: u64,
    pub cyclic_active: bool,
    pub checksum_type: LinChecksumType,
    #[serde(default)]
    pub comment: String,
    #[serde(skip)]
    #[allow(dead_code)]
    pub last_sent: Option<Instant>,
}

impl LinMessageEntry {
    pub fn new(channel: u8, index: usize) -> Self {
        let default_id = if channel == 1 { 0x10 } else { 0x20 } + (index as u8 & 0x3F);
        let default_data = vec![channel, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77];

        Self {
            frame_id_input: format!("0x{:02X}", default_id),
            frame_id: default_id,
            length: 4,
            data_input: format!("{:02X} 11 22 33", channel),
            data: default_data[..4.min(default_data.len())].to_vec(),
            cycle_ms: 100,
            cyclic_active: false,
            checksum_type: LinChecksumType::Classic,
            comment: String::new(),
            last_sent: None,
        }
    }

    /// LIN data length is capped at 8 bytes.
    pub fn max_data_len(&self) -> usize {
        self.length.min(8) as usize
    }

    /// Returns the exact payload bytes to transmit on the LIN bus,
    /// truncated or zero-padded to match `max_data_len()`.
    pub fn payload_for_tx(&self) -> Vec<u8> {
        let target_len = self.max_data_len();
        let mut payload: Vec<u8> = self.data.iter().copied().take(target_len).collect();
        payload.resize(target_len, 0x00);
        payload
    }

    /// Parses user-edited Hex Protected ID ("0x10" or "10")
    pub fn sync_frame_id_from_input(&mut self) {
        let trimmed = self.frame_id_input.trim();
        let hex = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        if let Ok(parsed) = u8::from_str_radix(hex, 16) {
            self.frame_id = parsed & 0x3F;
        }
    }

    /// Called when length/checksum is committed: caps length at 8, syncs `self.data`
    /// up to `max_data_len()`, and trims `data_input` only if `self.data` had to be shortened.
    pub fn clamp_and_sync_data(&mut self) {
        if self.length > 8 {
            self.length = 8;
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
    /// `self.data_input`.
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelLinList {
    pub lin1_entries: Vec<LinMessageEntry>,
    pub lin2_entries: Vec<LinMessageEntry>,
    pub show_lin_window: bool,
    #[serde(skip)]
    pub selected_msg: Option<(u8, usize)>,
}

impl Default for ChannelLinList {
    fn default() -> Self {
        Self {
            lin1_entries: vec![LinMessageEntry::new(1, 1)],
            lin2_entries: vec![LinMessageEntry::new(2, 1)],
            show_lin_window: false,
            selected_msg: Some((1, 0)),
        }
    }
}

impl ChannelLinList {
    pub fn entries_mut(&mut self, channel: u8) -> &mut Vec<LinMessageEntry> {
        if channel == 1 {
            &mut self.lin1_entries
        } else {
            &mut self.lin2_entries
        }
    }

    #[allow(dead_code)]
    /// Collects all cyclic LIN messages across LIN 1 and LIN 2 whose cycle timer has elapsed.
    pub fn collect_due_cyclic(&mut self, now: Instant) -> Vec<(u8, u8, Vec<u8>)> {
        let mut due = Vec::new();

        for (channel, list) in [(1u8, &mut self.lin1_entries), (2u8, &mut self.lin2_entries)] {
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
                    due.push((channel, entry.frame_id, entry.payload_for_tx()));
                }
            }
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lin_generator_window_is_closed_by_default() {
        assert!(!ChannelLinList::default().show_lin_window);
    }

    #[test]
    fn payload_for_tx_zero_pads_to_selected_length() {
        let mut entry = LinMessageEntry::new(1, 1);
        entry.length = 6;
        entry.data = vec![0xAA, 0xBB];

        let tx_payload = entry.payload_for_tx();
        assert_eq!(tx_payload.len(), 6);
        assert_eq!(&tx_payload[..4], &[0xAA, 0xBB, 0x00, 0x00]);
    }

    #[test]
    fn length_is_capped_at_eight() {
        let mut entry = LinMessageEntry::new(1, 1);
        entry.length = 12;
        entry.clamp_and_sync_data();
        assert_eq!(entry.length, 8);
    }
}
