use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Debug)]
pub struct TraceFrame {
    pub timestamp_sec: f64,
    pub channel: u8,
    pub id: u32,
    pub is_extended: bool,
    pub is_rx: bool,
    pub data: Vec<u8>,
}

impl TraceFrame {
    pub fn id_hex(&self) -> String {
        if self.is_extended {
            format!("0x{:08X}", self.id)
        } else {
            format!("0x{:03X}", self.id)
        }
    }

    pub fn data_hex(&self) -> String {
        self.data
            .iter()
            .map(|b| format!("{:02X}", b))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub struct AnalysisFilter {
    pub sidebar_open: bool,
    pub group_enabled: bool,
    pub stop_filter_enabled: bool,
    pub pass_filter_enabled: bool,
    pub stop_ids: BTreeSet<u32>,
    pub pass_ids: BTreeSet<u32>,
    pub search_query: String,
    pub show_changed_only: bool,
    // UI input buffers for adding new IDs
    pub stop_id_input: String,
    pub pass_id_input: String,
}

impl Default for AnalysisFilter {
    fn default() -> Self {
        let mut pass_ids = BTreeSet::new();
        pass_ids.insert(0x404); // Pre-populated like your CANoe screenshot

        Self {
            sidebar_open: true,
            group_enabled: true,
            stop_filter_enabled: true,
            pass_filter_enabled: false, // Disabled until user checks Pass Filter
            stop_ids: BTreeSet::new(),
            pass_ids,
            search_query: String::new(),
            show_changed_only: false,
            stop_id_input: String::new(),
            pass_id_input: String::new(),
        }
    }
}

impl AnalysisFilter {
    /// Parses hex ("404", "0x404") or decimal ID strings entered by the engineer
    pub fn parse_can_id(input: &str) -> Option<u32> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        let hex_str = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        u32::from_str_radix(hex_str, 16).ok()
    }

    /// Evaluates a list of captured frames against CANoe's Stop -> Pass -> Search -> Changed rules
    pub fn apply<'a>(&self, frames: &'a [TraceFrame]) -> Vec<&'a TraceFrame> {
        let mut last_payload_by_key: HashMap<(u8, u32), &[u8]> = HashMap::new();
        let query = self.search_query.trim().to_ascii_lowercase();

        frames
            .iter()
            .filter(|f| {
                // 1. Check "Show changed events only"
                if self.show_changed_only {
                    let key = (f.channel, f.id);
                    if let Some(prev) = last_payload_by_key.get(&key) {
                        if *prev == f.data.as_slice() {
                            return false;
                        }
                    }
                    last_payload_by_key.insert(key, f.data.as_slice());
                }

                // 2. Apply Filter Group 0 (Stop Filter overrides Pass Filter, just like CANoe)
                if self.group_enabled {
                    if self.stop_filter_enabled && self.stop_ids.contains(&f.id) {
                        return false;
                    }
                    if self.pass_filter_enabled
                        && !self.pass_ids.is_empty()
                        && !self.pass_ids.contains(&f.id)
                    {
                        return false;
                    }
                }

                // 3. Apply Quick <Search> bar filter (matches ID hex or payload bytes)
                if !query.is_empty() {
                    let id_str = format!("{:x}", f.id);
                    let id_prefixed = format!("0x{:x}", f.id);
                    let data_str = f.data_hex().to_ascii_lowercase();
                    if !id_str.contains(&query)
                        && !id_prefixed.contains(&query)
                        && !data_str.contains(&query)
                    {
                        return false;
                    }
                }

                true
            })
            .collect()
    }
}
