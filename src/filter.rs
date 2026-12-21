use std::collections::{BTreeSet, HashMap};

use crate::dbc::DbcDatabase;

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

pub struct FilterGroup {
    pub name: String,
    pub enabled: bool,
    pub stop_filter_enabled: bool,
    pub pass_filter_enabled: bool,
    pub stop_ids: BTreeSet<u32>,
    pub pass_ids: BTreeSet<u32>,
    pub stop_id_input: String,
    pub pass_id_input: String,
}

impl FilterGroup {
    pub fn new(index: usize) -> Self {
        Self {
            name: format!("Filter Group {index}"),
            enabled: true,
            stop_filter_enabled: true,
            pass_filter_enabled: false,
            stop_ids: BTreeSet::new(),
            pass_ids: BTreeSet::new(),
            stop_id_input: String::new(),
            pass_id_input: String::new(),
        }
    }

    /// Returns true if this group allows the frame through
    pub fn allows(&self, id: u32) -> bool {
        if !self.enabled {
            return true;
        }
        if self.stop_filter_enabled && self.stop_ids.contains(&id) {
            return false;
        }
        if self.pass_filter_enabled && !self.pass_ids.is_empty() && !self.pass_ids.contains(&id) {
            return false;
        }
        true
    }
}

pub struct AnalysisFilter {
    pub sidebar_open: bool,
    pub groups: Vec<FilterGroup>,
    pub next_group_idx: usize,
    pub search_query: String,
    pub show_changed_only: bool,
}

impl Default for AnalysisFilter {
    fn default() -> Self {
        let mut group0 = FilterGroup::new(0);
        group0.pass_ids.insert(0x404);

        Self {
            sidebar_open: true,
            groups: vec![group0],
            next_group_idx: 1,
            search_query: String::new(),
            show_changed_only: false,
        }
    }
}

impl AnalysisFilter {
    pub fn add_group(&mut self) {
        self.groups.push(FilterGroup::new(self.next_group_idx));
        self.next_group_idx += 1;
    }

    pub fn apply<'a>(&self, frames: &'a [TraceFrame], dbc: &DbcDatabase) -> Vec<&'a TraceFrame> {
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

                // 2. Evaluate all active Filter Groups
                if !self.groups.iter().all(|g| g.allows(f.id)) {
                    return false;
                }

                // 3. Quick <Search> bar filter
                if !query.is_empty() {
                    let id_str = format!("{:x}", f.id);
                    let id_prefixed = format!("0x{:x}", f.id);
                    let data_str = f.data_hex().to_ascii_lowercase();
                    let msg_name = dbc
                        .lookup_name(f.id, f.is_extended)
                        .unwrap_or("")
                        .to_ascii_lowercase();

                    if !id_str.contains(&query)
                        && !id_prefixed.contains(&query)
                        && !data_str.contains(&query)
                        && !msg_name.contains(&query)
                    {
                        return false;
                    }
                }

                true
            })
            .collect()
    }
}
