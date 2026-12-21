use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TxMessageEntry {
    pub id_input: String,
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub data_input: String,
    pub data: Vec<u8>,
    pub cycle_ms: u64,
    pub cyclic_active: bool,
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
            data_input: "01 11 22 33 44 55 66 77".to_string(),
            data: default_data,
            cycle_ms: 100,
            cyclic_active: false,
            last_sent: None,
        }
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

    /// Parses space-separated hex payload ("11 22 33 44" -> [0x11, 0x22, 0x33, 0x44])
    pub fn sync_data_from_input(&mut self) {
        let bytes: Vec<u8> = self
            .data_input
            .split_whitespace()
            .filter_map(|tok| u8::from_str_radix(tok, 16).ok())
            .take(64)
            .collect();
        if !bytes.is_empty() {
            self.data = bytes;
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChannelTxList {
    pub can1_entries: Vec<TxMessageEntry>,
    pub can2_entries: Vec<TxMessageEntry>,
    pub show_tx_window: bool,
}

impl Default for ChannelTxList {
    fn default() -> Self {
        Self {
            can1_entries: vec![TxMessageEntry::new(1, 1)],
            can2_entries: vec![TxMessageEntry::new(2, 1)],
            show_tx_window: true,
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

    /// Collects all cyclic messages across CAN 1 and CAN 2 whose cycle timer has elapsed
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
                        entry.data.clone(),
                    ));
                }
            }
        }
        due
    }
}
