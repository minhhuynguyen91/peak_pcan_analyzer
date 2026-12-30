use std::collections::{BTreeSet, HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::dbc::DbcDatabase;
use crate::ldf::LdfDatabase;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TraceEventKind {
    Frame,
    CanError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TraceProtocol {
    Can,
    Lin,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarView {
    #[default]
    Inspector,
    Filter,
}

impl TraceProtocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Can => "CAN",
            Self::Lin => "LIN",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanErrorDetail {
    pub ecc: String,
    pub code: String,
    pub position: String,
    pub related_id: Option<u32>,
    pub related_dlc: Option<usize>,
    pub related_data: Option<Vec<u8>>,
}

pub const DEFAULT_MAX_TRACE_FRAMES: usize = 500_000;

#[derive(Clone, Debug)]
pub struct TraceFrame {
    pub seq_id: u64,
    pub timestamp_sec: f64,
    pub channel: u8,
    pub protocol: TraceProtocol,
    pub kind: TraceEventKind,
    pub id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub is_rx: bool,
    pub data: Vec<u8>,
    pub error_detail: Option<CanErrorDetail>,
}

impl TraceFrame {
    #[cfg(test)]
    pub fn new_frame(
        timestamp_sec: f64,
        channel: u8,
        id: u32,
        is_extended: bool,
        is_rx: bool,
        data: Vec<u8>,
    ) -> Self {
        Self {
            seq_id: 0,
            timestamp_sec,
            channel,
            protocol: TraceProtocol::Can,
            kind: TraceEventKind::Frame,
            id,
            is_extended,
            is_fd: false,
            is_rx,
            data,
            error_detail: None,
        }
    }

    pub fn new_can_frame(
        timestamp_sec: f64,
        channel: u8,
        id: u32,
        is_extended: bool,
        is_fd: bool,
        is_rx: bool,
        data: Vec<u8>,
    ) -> Self {
        Self {
            seq_id: 0,
            timestamp_sec,
            channel,
            protocol: TraceProtocol::Can,
            kind: TraceEventKind::Frame,
            id,
            is_extended,
            is_fd,
            is_rx,
            data,
            error_detail: None,
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn new_lin_frame(timestamp_sec: f64, channel: u8, id: u32, data: Vec<u8>) -> Self {
        Self {
            seq_id: 0,
            timestamp_sec,
            channel,
            protocol: TraceProtocol::Lin,
            kind: TraceEventKind::Frame,
            id,
            is_extended: false,
            is_fd: false,
            is_rx: true,
            data,
            error_detail: None,
        }
    }

    pub fn new_error(
        timestamp_sec: f64,
        channel: u8,
        is_rx_err: bool,
        detail: CanErrorDetail,
    ) -> Self {
        Self {
            seq_id: 0,
            timestamp_sec,
            channel,
            protocol: TraceProtocol::Can,
            kind: TraceEventKind::CanError,
            id: detail.related_id.unwrap_or(0),
            is_extended: false,
            is_fd: false,
            is_rx: is_rx_err,
            data: detail.related_data.clone().unwrap_or_default(),
            error_detail: Some(detail),
        }
    }

    pub fn id_hex(&self) -> String {
        if self.kind == TraceEventKind::CanError {
            return String::new();
        }
        if self.protocol == TraceProtocol::Lin {
            return format!("0x{:02X}", self.id);
        }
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

/// Borrowed snapshot of a trace frame together with the databases needed to
/// decode its signals. Used by the Result Inspector and keyboard actions.
pub struct InspectedFrame<'a> {
    frame: &'a TraceFrame,
    dbc: &'a DbcDatabase,
    ldf_db: &'a LdfDatabase,
}

impl<'a> InspectedFrame<'a> {
    pub fn new(frame: &'a TraceFrame, dbc: &'a DbcDatabase, ldf_db: &'a LdfDatabase) -> Self {
        Self { frame, dbc, ldf_db }
    }

    pub fn frame(&self) -> &'a TraceFrame {
        self.frame
    }

    pub fn to_hex_string(&self) -> String {
        self.frame
            .data
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn to_ascii(&self) -> String {
        self.frame
            .data
            .iter()
            .map(|byte| {
                if byte.is_ascii_graphic() || *byte == b' ' {
                    *byte as char
                } else {
                    '.'
                }
            })
            .collect()
    }

    fn data_hex(data: &[u8]) -> String {
        data.iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn message_name(&self) -> Option<&str> {
        if self.frame.kind == TraceEventKind::CanError {
            Some("CAN Error")
        } else if self.frame.protocol == TraceProtocol::Can {
            self.dbc.lookup_name(self.frame.id, self.frame.is_extended)
        } else {
            self.ldf_db
                .frame(self.frame.id as u8)
                .map(|info| info.name.as_str())
        }
    }

    pub fn to_summary_text(&self) -> String {
        let frame = self.frame;
        let name = self.message_name().unwrap_or("-");
        let id = if frame.kind == TraceEventKind::CanError {
            frame
                .error_detail
                .as_ref()
                .and_then(|error| error.related_id)
                .map(|id| format!("0x{id:X}"))
                .unwrap_or_else(|| frame.id_hex())
        } else {
            frame.id_hex()
        };
        let protocol = if frame.is_fd {
            format!("{} FD", frame.protocol.label())
        } else {
            frame.protocol.label().to_string()
        };

        let mut out = format!(
            "Frame: {name} ({id})\n\
             Protocol: {protocol}\n\
             Channel: {}\n\
             Direction: {}\n\
             Timestamp: {:.6} s\n\
             DLC: {} bytes\n\
             Payload: {}\n\
             ASCII:   {}\n",
            frame.channel,
            if frame.is_rx { "Rx" } else { "Tx" },
            frame.timestamp_sec,
            frame.data.len(),
            if frame.data.is_empty() {
                "(empty)".to_string()
            } else {
                self.to_hex_string()
            },
            self.to_ascii()
        );

        if frame.kind == TraceEventKind::CanError {
            if let Some(error) = &frame.error_detail {
                out.push_str("\nCAN Error:\n");
                out.push_str(&format!("  ECC: {}\n", error.ecc));
                out.push_str(&format!("  Code: {}\n", error.code));
                out.push_str(&format!("  Position: {}\n", error.position));
                out.push_str(&format!(
                    "  Related ID: {}\n",
                    error
                        .related_id
                        .map(|id| format!("0x{id:X}"))
                        .unwrap_or_else(|| "-".to_string())
                ));
                out.push_str(&format!(
                    "  Related DLC: {}\n",
                    error
                        .related_dlc
                        .map(|dlc| dlc.to_string())
                        .unwrap_or_else(|| "-".to_string())
                ));
                out.push_str(&format!(
                    "  Related Data: {}\n",
                    error
                        .related_data
                        .as_ref()
                        .map(|data| Self::data_hex(data))
                        .unwrap_or_else(|| "-".to_string())
                ));
            }
        } else {
            out.push_str("\nDecoded Signals:\n");
            match frame.protocol {
                TraceProtocol::Can => {
                    match self
                        .dbc
                        .decode_signal_values(frame.id, frame.is_extended, &frame.data)
                    {
                        Some(signals) if !signals.is_empty() => {
                            for signal in signals {
                                out.push_str(&format!(
                                    "  {}: {} (raw 0x{:X})\n",
                                    signal.name, signal.value, signal.raw_value
                                ));
                            }
                        }
                        _ => out.push_str("  (no decoded signals)\n"),
                    }
                }
                TraceProtocol::Lin => {
                    let id = frame.id as u8;
                    match self.ldf_db.decode_signal_values(id, &frame.data) {
                        Some(signals) if !signals.is_empty() => {
                            let raw_signals = self
                                .ldf_db
                                .decode_signal_values_raw(id, &frame.data)
                                .unwrap_or_default();
                            for (idx, (name, value)) in signals.iter().enumerate() {
                                let raw = raw_signals
                                    .get(idx)
                                    .map(|(_, raw)| raw.as_str())
                                    .unwrap_or("?");
                                let unit = self
                                    .ldf_db
                                    .frame_signal_metadata(id, idx)
                                    .map(|metadata| metadata.unit.as_str())
                                    .filter(|unit| !unit.is_empty())
                                    .unwrap_or("");
                                if unit.is_empty() {
                                    out.push_str(&format!("  {name}: {value} (raw {raw})\n"));
                                } else {
                                    out.push_str(&format!(
                                        "  {name}: {value} {unit} (raw {raw})\n"
                                    ));
                                }
                            }
                        }
                        _ => out.push_str("  (no decoded signals)\n"),
                    }
                }
            }
        }

        out
    }

    pub fn to_json_string(&self) -> String {
        let frame = self.frame;
        let mut signals = Vec::new();

        if frame.kind != TraceEventKind::CanError {
            match frame.protocol {
                TraceProtocol::Can => {
                    if let Some(decoded) =
                        self.dbc
                            .decode_signal_values(frame.id, frame.is_extended, &frame.data)
                    {
                        for signal in decoded {
                            signals.push(serde_json::json!({
                                "name": signal.name,
                                "value": signal.value,
                                "numeric_value": signal.numeric_value,
                                "raw_value": signal.raw_value,
                                "description": signal.value_description,
                            }));
                        }
                    }
                }
                TraceProtocol::Lin => {
                    let id = frame.id as u8;
                    if let Some(decoded) = self.ldf_db.decode_signal_values(id, &frame.data) {
                        let raw_signals = self
                            .ldf_db
                            .decode_signal_values_raw(id, &frame.data)
                            .unwrap_or_default();
                        for (idx, (name, value)) in decoded.iter().enumerate() {
                            let raw = raw_signals
                                .get(idx)
                                .map(|(_, raw)| raw.clone())
                                .unwrap_or_else(|| "?".to_string());
                            let unit = self
                                .ldf_db
                                .frame_signal_metadata(id, idx)
                                .map(|metadata| metadata.unit.clone())
                                .unwrap_or_default();
                            signals.push(serde_json::json!({
                                "name": name,
                                "value": value,
                                "raw": raw,
                                "unit": unit,
                            }));
                        }
                    }
                }
            }
        }

        let error = frame.error_detail.as_ref().map(|error| {
            serde_json::json!({
                "ecc": error.ecc,
                "code": error.code,
                "position": error.position,
                "related_id": error.related_id,
                "related_dlc": error.related_dlc,
                "related_data_hex": error
                    .related_data
                    .as_ref()
                    .map(|data| Self::data_hex(data)),
            })
        });

        let payload = serde_json::json!({
            "timestamp_sec": frame.timestamp_sec,
            "channel": frame.channel,
            "protocol": frame.protocol.label(),
            "kind": match frame.kind {
                TraceEventKind::Frame => "Frame",
                TraceEventKind::CanError => "CanError",
            },
            "id": frame.id,
            "id_hex": frame.id_hex(),
            "is_extended": frame.is_extended,
            "is_fd": frame.is_fd,
            "is_rx": frame.is_rx,
            "dlc": frame.data.len(),
            "data_hex": self.to_hex_string(),
            "data_ascii": self.to_ascii(),
            "signals": signals,
            "error": error,
        });

        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn to_csv_row(&self) -> String {
        crate::export::format_frame_csv_row(self.frame, self.dbc)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterGroup {
    pub name: String,
    pub enabled: bool,
    pub stop_filter_enabled: bool,
    pub pass_filter_enabled: bool,
    pub stop_ids: BTreeSet<u32>,
    pub pass_ids: BTreeSet<u32>,
    #[serde(skip)]
    pub stop_id_input: String,
    #[serde(skip)]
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

#[derive(Clone, Debug)]
struct ChannelFilterIndex {
    filter_enabled: bool,
    groups: Vec<FilterGroup>,
    search_query: String,
    dbc_names: HashMap<(u32, bool), String>,
    seq_ids: VecDeque<u64>,
}

impl Default for ChannelFilterIndex {
    fn default() -> Self {
        let default_filter = AnalysisFilter::default();
        Self {
            filter_enabled: default_filter.filter_enabled,
            groups: default_filter.groups,
            search_query: String::new(),
            dbc_names: HashMap::new(),
            seq_ids: VecDeque::new(),
        }
    }
}

impl ChannelFilterIndex {
    fn matches(&self, frame: &TraceFrame) -> bool {
        if !self.filter_enabled {
            return true;
        }
        if frame.kind == TraceEventKind::CanError {
            if self.search_query.is_empty() {
                return true;
            }
            if let Some(err) = &frame.error_detail {
                let summary =
                    format!("can error {} {}", err.code, err.ecc).to_ascii_lowercase();
                return summary.contains(&self.search_query);
            }
            return true;
        }
        if !self.groups.iter().all(|g| g.allows(frame.id)) {
            return false;
        }
        if !self.search_query.is_empty() {
            let id_str = format!("{:x}", frame.id);
            let id_prefixed = format!("0x{:x}", frame.id);
            let data_str = frame.data_hex().to_ascii_lowercase();
            let msg_name = if frame.protocol == TraceProtocol::Can {
                self.dbc_names
                    .get(&(frame.id, frame.is_extended))
                    .map(String::as_str)
                    .unwrap_or("")
            } else {
                ""
            };
            if !id_str.contains(&self.search_query)
                && !id_prefixed.contains(&self.search_query)
                && !data_str.contains(&self.search_query)
                && !msg_name.contains(&self.search_query)
            {
                return false;
            }
        }
        true
    }

    fn prune_below(&mut self, base_seq_id: u64) {
        while self.seq_ids.front().is_some_and(|&seq| seq < base_seq_id) {
            self.seq_ids.pop_front();
        }
    }
}

/// Fixed-capacity ring buffer of `TraceFrame`s keyed by monotonic `seq_id`.
#[derive(Clone, Debug)]
pub struct TraceBuffer {
    frames: VecDeque<TraceFrame>,
    capacity: usize,
    base_seq_id: u64,
    next_seq_id: u64,
    has_gaps: bool,
    channel_filters: [ChannelFilterIndex; 2],
}

impl Default for TraceBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_TRACE_FRAMES)
    }
}

impl TraceBuffer {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            frames: VecDeque::with_capacity(capacity.min(65_536)),
            capacity,
            base_seq_id: 0,
            next_seq_id: 0,
            has_gaps: false,
            channel_filters: [ChannelFilterIndex::default(), ChannelFilterIndex::default()],
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn set_capacity(&mut self, new_capacity: usize) {
        let new_capacity = new_capacity.max(1);
        while self.frames.len() > new_capacity {
            self.frames.pop_front();
        }
        if new_capacity < self.frames.capacity() {
            self.frames.shrink_to(new_capacity);
        }
        self.capacity = new_capacity;
        self.base_seq_id = self
            .frames
            .front()
            .map(|f| f.seq_id)
            .unwrap_or(self.next_seq_id);
        for cf in &mut self.channel_filters {
            cf.prune_below(self.base_seq_id);
        }
    }

    pub fn base_seq_id(&self) -> u64 {
        self.base_seq_id
    }

    pub fn next_seq_id(&self) -> u64 {
        self.next_seq_id
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn push(&mut self, mut frame: TraceFrame) -> u64 {
        let seq_id = self.next_seq_id;
        self.next_seq_id += 1;
        frame.seq_id = seq_id;

        if self.frames.len() >= self.capacity {
            self.frames.pop_front();
            if self.has_gaps {
                self.base_seq_id = self
                    .frames
                    .front()
                    .map(|f| f.seq_id)
                    .unwrap_or(seq_id);
            } else {
                self.base_seq_id += 1;
            }
        } else if self.frames.is_empty() {
            self.base_seq_id = seq_id;
        }

        self.frames.push_back(frame);
        for cf in &mut self.channel_filters {
            cf.prune_below(self.base_seq_id);
        }
        if let Some(pushed) = self.frames.back() {
            if let Some(ch_idx) = usize::from(pushed.channel).checked_sub(1) {
                if let Some(cf) = self.channel_filters.get_mut(ch_idx) {
                    if cf.matches(pushed) {
                        if cf.seq_ids.len() >= self.capacity {
                            cf.seq_ids.pop_front();
                        }
                        cf.seq_ids.push_back(seq_id);
                    }
                }
            }
        }
        seq_id
    }

    pub fn get_by_seq(&self, seq_id: u64) -> Option<&TraceFrame> {
        if seq_id < self.base_seq_id {
            return None;
        }
        if !self.has_gaps {
            let idx = (seq_id - self.base_seq_id) as usize;
            return self.frames.get(idx);
        }
        let idx = self
            .frames
            .binary_search_by_key(&seq_id, |f| f.seq_id)
            .ok()?;
        self.frames.get(idx)
    }

    pub fn iter(&self) -> std::collections::vec_deque::Iter<'_, TraceFrame> {
        self.frames.iter()
    }

    pub fn back(&self) -> Option<&TraceFrame> {
        self.frames.back()
    }

    pub fn front(&self) -> Option<&TraceFrame> {
        self.frames.front()
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        self.base_seq_id = self.next_seq_id;
        self.has_gaps = false;
        for cf in &mut self.channel_filters {
            cf.seq_ids.clear();
        }
    }

    pub fn replace(&mut self, frames: Vec<TraceFrame>) {
        self.clear();
        for frame in frames {
            self.push(frame);
        }
    }

    pub fn retain<F>(&mut self, mut predicate: F)
    where
        F: FnMut(&TraceFrame) -> bool,
    {
        let before = self.frames.len();
        self.frames.retain(|f| predicate(f));
        if self.frames.len() < before {
            self.has_gaps = true;
            self.base_seq_id = self
                .frames
                .front()
                .map(|f| f.seq_id)
                .unwrap_or(self.next_seq_id);
            let mut valid = Vec::with_capacity(self.frames.len());
            for f in &self.frames {
                valid.push(f.seq_id);
            }
            for cf in &mut self.channel_filters {
                cf.seq_ids.retain(|seq| valid.binary_search(seq).is_ok());
            }
        }
    }

    /// Synchronize a channel's incremental filter rules and re-index only if rules changed.
    pub fn sync_channel_filter(
        &mut self,
        channel: u8,
        filter: &AnalysisFilter,
        dbc: &DbcDatabase,
    ) {
        let Some(ch_idx) = usize::from(channel).checked_sub(1) else {
            return;
        };
        let Some(cf) = self.channel_filters.get_mut(ch_idx) else {
            return;
        };
        let query = filter.search_query.trim().to_ascii_lowercase();
        let rules_unchanged = cf.filter_enabled == filter.filter_enabled
            && cf.search_query == query
            && cf.groups == filter.groups;
        if rules_unchanged {
            return;
        }
        cf.filter_enabled = filter.filter_enabled;
        cf.groups = filter.groups.clone();
        cf.search_query = query;
        cf.dbc_names.clear();
        if !cf.search_query.is_empty() {
            for frame in &self.frames {
                if frame.channel == channel && frame.protocol == TraceProtocol::Can {
                    let key = (frame.id, frame.is_extended);
                    if !cf.dbc_names.contains_key(&key) {
                        if let Some(name) = dbc.lookup_name(frame.id, frame.is_extended) {
                            cf.dbc_names.insert(key, name.to_ascii_lowercase());
                        }
                    }
                }
            }
        }
        cf.seq_ids.clear();
        for frame in &self.frames {
            if frame.channel == channel && cf.matches(frame) {
                cf.seq_ids.push_back(frame.seq_id);
            }
        }
    }

    /// Return the incrementally maintained filtered `seq_id` queue for a channel (1 or 2).
    pub fn filtered_seq_ids(&self, channel: u8) -> Option<&VecDeque<u64>> {
        let ch_idx = usize::from(channel).checked_sub(1)?;
        self.channel_filters.get(ch_idx).map(|cf| &cf.seq_ids)
    }

    pub fn to_vec(&self) -> Vec<TraceFrame> {
        self.frames.iter().cloned().collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AnalysisFilter {
    pub sidebar_open: bool,
    #[serde(default = "default_true")]
    pub filter_enabled: bool,
    pub groups: Vec<FilterGroup>,
    pub next_group_idx: usize,
    pub search_query: String,
    #[serde(default)]
    pub display_mode: TraceDisplayMode,
    #[serde(default)]
    pub sidebar_view: SidebarView,
    #[serde(default)]
    pub delta_t1: Option<f64>,
    #[serde(default)]
    pub delta_t2: Option<f64>,
    #[serde(default)]
    pub delta_t1_seq: Option<u64>,
    #[serde(default)]
    pub delta_t2_seq: Option<u64>,
    #[serde(skip)]
    pub inspected_frame: Option<TraceFrame>,
    #[serde(skip)]
    pub inspected_seq_id: Option<u64>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceDisplayMode {
    #[default]
    Chronological,
    GroupByMessage,
}

impl Default for AnalysisFilter {
    fn default() -> Self {
        let mut group0 = FilterGroup::new(0);
        group0.pass_ids.insert(0x404);

        Self {
            sidebar_open: true,
            filter_enabled: true,
            groups: vec![group0],
            next_group_idx: 1,
            search_query: String::new(),
            display_mode: TraceDisplayMode::Chronological,
            sidebar_view: SidebarView::Inspector,
            delta_t1: None,
            delta_t2: None,
            delta_t1_seq: None,
            delta_t2_seq: None,
            inspected_frame: None,
            inspected_seq_id: None,
        }
    }
}

impl AnalysisFilter {
    pub fn add_group(&mut self) {
        self.groups.push(FilterGroup::new(self.next_group_idx));
        self.next_group_idx += 1;
    }

    pub fn matches_frame(&self, f: &TraceFrame, dbc: &DbcDatabase) -> bool {
        if !self.filter_enabled {
            return true;
        }

        let query = self.search_query.trim().to_ascii_lowercase();

        // Always keep CAN Error events visible unless filtered out by <Search>
        if f.kind == TraceEventKind::CanError {
            if query.is_empty() {
                return true;
            }
            if let Some(err) = &f.error_detail {
                let summary =
                    format!("can error {} {}", err.code, err.ecc).to_ascii_lowercase();
                return summary.contains(&query);
            }
            return true;
        }

        if !self.groups.iter().all(|g| g.allows(f.id)) {
            return false;
        }

        if !query.is_empty() {
            let id_str = format!("{:x}", f.id);
            let id_prefixed = format!("0x{:x}", f.id);
            let data_str = f.data_hex().to_ascii_lowercase();
            let msg_name = if f.protocol == TraceProtocol::Can {
                dbc.lookup_name(f.id, f.is_extended).unwrap_or("")
            } else {
                ""
            }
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
    }

    pub fn apply<'a>(&self, frames: &'a [TraceFrame], dbc: &DbcDatabase) -> Vec<&'a TraceFrame> {
        if !self.filter_enabled {
            return frames.iter().collect();
        }

        frames
            .iter()
            .filter(|f| self.matches_frame(f, dbc))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_filter_defaults_to_chronological_display() {
        let mut legacy = serde_json::to_value(AnalysisFilter::default()).unwrap();
        let fields = legacy.as_object_mut().unwrap();
        fields.remove("display_mode");
        fields.insert("show_changed_only".to_string(), true.into());

        let restored: AnalysisFilter = serde_json::from_value(legacy).unwrap();

        assert_eq!(restored.display_mode, TraceDisplayMode::Chronological);
        assert!(restored.filter_enabled);
        assert_eq!(restored.sidebar_view, SidebarView::Inspector);
    }

    #[test]
    fn disabling_filter_passes_all_frames_without_changing_groups() {
        let mut filter = AnalysisFilter::default();
        filter.filter_enabled = false;
        filter.search_query = "does-not-match".to_string();
        let original_groups = filter.groups.clone();
        let frames = vec![
            TraceFrame::new_frame(1.0, 1, 0x100, false, true, vec![1]),
            TraceFrame::new_frame(2.0, 1, 0x404, false, true, vec![2]),
        ];

        let filtered = filter.apply(&frames, &DbcDatabase::default());

        assert_eq!(filtered.len(), frames.len());
        assert_eq!(filter.groups.len(), original_groups.len());
        assert_eq!(filter.groups[0].pass_ids, original_groups[0].pass_ids);
    }

    const TEST_DBC: &str = r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 291 ClassicMsg: 8 Node
 SG_ Speed : 0|8@1+ (0.1,0) [0|255] "rpm" Node
 SG_ Temperature : 8|8@1- (1,0) [-128|127] "C" Node
"#;

    const TEST_LDF: &str = r#"
Frames {
    Frame One {
        ID = 0x1;
        Length = 8;
        Publisher = m;
        ChecksumType = Classic;
        SigA 8 0 @ 0- (0,255) "";
    };
};

"#;

    fn test_databases() -> (DbcDatabase, crate::ldf::LdfDatabase) {
        let dbc = DbcDatabase::from_text(TEST_DBC).unwrap();
        let ldf = crate::ldf::parse_ldf(TEST_LDF).unwrap();
        (dbc, ldf)
    }

    #[test]
    fn snapshot_hex_summary_and_json_classic_can() {
        let (dbc, ldf) = test_databases();
        let frame = TraceFrame::new_can_frame(
            1.25,
            1,
            0x123,
            false,
            false,
            true,
            vec![0x64, 0, 0, 0, 0, 0, 0, 0],
        );
        let snapshot = InspectedFrame::new(&frame, &dbc, &ldf);

        assert_eq!(snapshot.to_hex_string(), "64 00 00 00 00 00 00 00");
        assert_eq!(snapshot.to_ascii(), "d.......");

        let summary = snapshot.to_summary_text();
        assert!(summary.contains("ClassicMsg"));
        assert!(summary.contains("Speed: 10 rpm"));
        assert!(summary.contains("raw 0x64"));

        let json: serde_json::Value = serde_json::from_str(&snapshot.to_json_string()).unwrap();
        assert_eq!(json["protocol"], "CAN");
        assert_eq!(json["dlc"], 8);
        assert_eq!(json["signals"][0]["name"], "Speed");
        assert_eq!(json["signals"][0]["value"], "10 rpm");
        assert_eq!(json["signals"][0]["raw_value"], 0x64);
    }

    #[test]
    fn snapshot_classic_can_fd_64_byte_payload() {
        let (dbc, ldf) = test_databases();
        let mut data = vec![0x64, 0, 0, 0, 0, 0, 0, 0];
        data.resize(64, 0xA5);
        let frame = TraceFrame::new_can_frame(2.5, 1, 0x123, false, true, true, data);
        let snapshot = InspectedFrame::new(&frame, &dbc, &ldf);

        assert_eq!(snapshot.to_hex_string().split(' ').count(), 64);
        let summary = snapshot.to_summary_text();
        assert!(summary.contains("CAN FD"));
        assert!(summary.contains("64 bytes"));

        let json: serde_json::Value = serde_json::from_str(&snapshot.to_json_string()).unwrap();
        assert_eq!(json["is_fd"], true);
        assert_eq!(json["dlc"], 64);
        assert_eq!(json["signals"][0]["name"], "Speed");
        assert_eq!(json["data_hex"].as_str().unwrap().split(' ').count(), 64);
    }

    #[test]
    fn snapshot_lin_frame_decodes_signals() {
        let (dbc, ldf) = test_databases();
        let frame = TraceFrame::new_lin_frame(3.0, 1, 0x1, vec![0x0A, 0, 0, 0, 0, 0, 0, 0]);
        let snapshot = InspectedFrame::new(&frame, &dbc, &ldf);

        assert_eq!(snapshot.to_hex_string(), "0a 00 00 00 00 00 00 00");
        assert!(snapshot.to_summary_text().contains("SigA: 10"));
        assert!(snapshot.to_csv_row().contains("LIN,1,Rx"));
        let json: serde_json::Value = serde_json::from_str(&snapshot.to_json_string()).unwrap();
        assert_eq!(json["protocol"], "LIN");
        assert_eq!(json["signals"][0]["name"], "SigA");
        assert_eq!(json["signals"][0]["raw"], "10");
    }

    #[test]
    fn snapshot_can_error_frame_includes_error_details() {
        let (dbc, ldf) = test_databases();
        let frame = TraceFrame::new_error(
            4.0,
            1,
            true,
            crate::filter::CanErrorDetail {
                ecc: "0x1".to_string(),
                code: "0x2".to_string(),
                position: "Bit 5".to_string(),
                related_id: Some(0x123),
                related_dlc: Some(8),
                related_data: Some(vec![1, 2, 3, 4, 5, 6, 7, 8]),
            },
        );
        let snapshot = InspectedFrame::new(&frame, &dbc, &ldf);

        let summary = snapshot.to_summary_text();
        assert_eq!(snapshot.to_hex_string(), "01 02 03 04 05 06 07 08");
        assert!(summary.contains("CAN Error"));
        assert!(summary.contains("ECC: 0x1"));
        assert!(summary.contains("Related Data: 01 02 03 04 05 06 07 08"));

        let json: serde_json::Value = serde_json::from_str(&snapshot.to_json_string()).unwrap();
        assert_eq!(json["kind"], "CanError");
        assert_eq!(json["error"]["related_id"], 0x123);
        assert_eq!(json["error"]["ecc"], "0x1");
        assert!(json["signals"].as_array().unwrap().is_empty());
    }

    #[test]
    fn snapshot_csv_row_reuses_export_formatter() {
        let (dbc, ldf) = test_databases();
        let frame = TraceFrame::new_can_frame(
            1.25,
            1,
            0x123,
            false,
            false,
            true,
            vec![0x64, 0, 0, 0, 0, 0, 0, 0],
        );
        let snapshot = InspectedFrame::new(&frame, &dbc, &ldf);

        assert_eq!(
            snapshot.to_csv_row(),
            crate::export::format_frame_csv_row(&frame, &dbc)
        );
        assert!(snapshot.to_csv_row().contains("ClassicMsg"));
    }

    #[test]
    fn trace_buffer_eviction_and_seq_id_lookup() {
        let capacity = 250usize;
        let mut buf = TraceBuffer::new(capacity);

        for i in 0..(capacity + 100) {
            let seq = buf.push(TraceFrame::new_frame(
                i as f64 * 0.001,
                1,
                0x100 + (i as u32 & 0xFF),
                false,
                true,
                vec![(i & 0xFF) as u8],
            ));
            assert_eq!(seq, i as u64);
        }

        assert_eq!(buf.len(), capacity);
        assert_eq!(buf.base_seq_id(), 100);
        assert_eq!(buf.next_seq_id(), (capacity + 100) as u64);

        for evicted in 0..100u64 {
            assert!(buf.get_by_seq(evicted).is_none());
        }
        for retained in 100..(capacity + 100) as u64 {
            let frame = buf.get_by_seq(retained).expect("retained seq_id");
            assert_eq!(frame.seq_id, retained);
        }
    }

    #[test]
    fn incremental_filter_sync_prunes_evicted_and_reindexes_on_rule_change() {
        let capacity = 100usize;
        let mut buf = TraceBuffer::new(capacity);
        let dbc = DbcDatabase::default();

        let mut filter = AnalysisFilter::default();
        filter.filter_enabled = true;
        filter.groups[0].pass_filter_enabled = true;
        filter.groups[0].pass_ids.clear();
        filter.groups[0].pass_ids.insert(0x404);
        buf.sync_channel_filter(1, &filter, &dbc);

        // Push 150 frames alternating 0x404 (matches) and 0x100 (filtered out).
        for i in 0..150usize {
            let id = if i % 2 == 0 { 0x404 } else { 0x100 };
            buf.push(TraceFrame::new_frame(i as f64 * 0.01, 1, id, false, true, vec![1]));
        }

        assert_eq!(buf.base_seq_id(), 50);
        let filtered = buf.filtered_seq_ids(1).unwrap();
        assert!(!filtered.is_empty());
        assert!(filtered.iter().all(|&seq| seq >= 50 && seq % 2 == 0));
        assert_eq!(filtered.len(), 50);

        // Toggling filter_enabled off re-indexes all 100 retained frames.
        filter.filter_enabled = false;
        buf.sync_channel_filter(1, &filter, &dbc);
        let bypassed = buf.filtered_seq_ids(1).unwrap();
        assert_eq!(bypassed.len(), 100);
        assert_eq!(*bypassed.front().unwrap(), 50);
        assert_eq!(*bypassed.back().unwrap(), 149);
    }
}
