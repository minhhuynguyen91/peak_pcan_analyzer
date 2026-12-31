use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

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
    /// True when this TX frame was produced by an armed fault-injection rule
    /// (`[FAULT]` badge in the Trace table).
    pub fault_tagged: bool,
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
            fault_tagged: false,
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
            fault_tagged: false,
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
            fault_tagged: false,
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
            fault_tagged: false,
        }
    }

    /// Marks this frame as fault-injected (`[FAULT]` trace badge).
    pub fn with_fault_tag(mut self, fault_tagged: bool) -> Self {
        self.fault_tagged = fault_tagged;
        self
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

pub type TraceGroupKey = (TraceProtocol, u32, bool);

/// Borrowed grouped-by-message row descriptor returned by the incremental
/// channel view index. `frame` is the latest matching frame for the message.
#[derive(Clone, Copy, Debug)]
pub struct GroupedDisplayFrame<'a> {
    pub frame: &'a TraceFrame,
    pub occurrences: usize,
}

#[derive(Clone, Copy, Debug)]
struct GroupEntry {
    occurrences: usize,
    latest_seq: u64,
}

#[derive(Clone, Debug)]
struct ChannelFilterIndex {
    filter_enabled: bool,
    groups: Vec<FilterGroup>,
    search_query: String,
    dbc_names: HashMap<(u32, bool), String>,
    /// Generation of the DBC used to build `dbc_names`; lets search indexes
    /// refresh when a DBC file is loaded after the filter was configured.
    dbc_generation: u64,
    seq_ids: VecDeque<u64>,
    /// Grouped-by-message view state maintained incrementally with `seq_ids`.
    seen_order: Vec<TraceGroupKey>,
    seen_set: HashSet<TraceGroupKey>,
    message_groups: HashMap<TraceGroupKey, GroupEntry>,
    error_seqs: VecDeque<u64>,
    /// Bumped when filter rules/search/DBC names force a rebuild of the index.
    /// Combined with buffer generation it keys UI row caches.
    revision: u64,
}

impl Default for ChannelFilterIndex {
    fn default() -> Self {
        let default_filter = AnalysisFilter::default();
        Self {
            filter_enabled: default_filter.filter_enabled,
            groups: default_filter.groups,
            search_query: String::new(),
            dbc_names: HashMap::new(),
            dbc_generation: 0,
            seq_ids: VecDeque::new(),
            seen_order: Vec::new(),
            seen_set: HashSet::new(),
            message_groups: HashMap::new(),
            error_seqs: VecDeque::new(),
            revision: 0,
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

    /// Records one frame that already matched the filter into both the
    /// chronological `seq_ids` list and the grouped-by-message view index.
    fn record(&mut self, frame: &TraceFrame) {
        self.seq_ids.push_back(frame.seq_id);
        if frame.kind == TraceEventKind::CanError {
            self.error_seqs.push_back(frame.seq_id);
            return;
        }
        let key = (frame.protocol, frame.id, frame.is_extended);
        if self.seen_set.insert(key) {
            self.seen_order.push(key);
        }
        let entry = self
            .message_groups
            .entry(key)
            .or_insert_with(|| GroupEntry {
                occurrences: 0,
                latest_seq: frame.seq_id,
            });
        entry.occurrences += 1;
        entry.latest_seq = frame.seq_id;
    }

    fn clear(&mut self) {
        self.seq_ids.clear();
        self.seen_order.clear();
        self.seen_set.clear();
        self.message_groups.clear();
        self.error_seqs.clear();
    }

    fn clear_seen_order(&mut self) {
        self.seen_order.clear();
        self.seen_set.clear();
    }

    /// Rebuilds filtered/grouped indexes from the retained frames while
    /// preserving `seen_order` for keys still historically known (matching the
    /// previous persistent row-order behavior). Old keys remain in seen_order
    /// but are skipped by display generation while no frames match them.
    fn rebuild_filtered(&mut self, frames: &VecDeque<TraceFrame>, channel: u8) {
        self.seq_ids.clear();
        self.message_groups.clear();
        self.error_seqs.clear();
        let has_channel_frames = frames.iter().any(|f| f.channel == channel);
        if !has_channel_frames {
            self.clear_seen_order();
            return;
        }
        for frame in frames {
            if frame.channel == channel && self.matches(frame) {
                self.record(frame);
            }
        }
    }

    /// Removes an evicted frame from the incremental indexes in O(1).
    fn remove_evicted(&mut self, frame: &TraceFrame, channel_frames_remaining: usize) {
        let was_filtered = self.seq_ids.front() == Some(&frame.seq_id);
        if was_filtered {
            self.seq_ids.pop_front();
        }
        if frame.kind == TraceEventKind::CanError {
            if was_filtered && self.error_seqs.front() == Some(&frame.seq_id) {
                self.error_seqs.pop_front();
            }
        } else if was_filtered {
            let key = (frame.protocol, frame.id, frame.is_extended);
            if let Some(entry) = self.message_groups.get_mut(&key) {
                entry.occurrences = entry.occurrences.saturating_sub(1);
                if entry.occurrences == 0 {
                    self.message_groups.remove(&key);
                }
            }
        }
        if channel_frames_remaining == 0 {
            self.clear_seen_order();
        }
    }

    fn display_frames<'a>(
        &self,
        buffer: &'a TraceBuffer,
    ) -> Vec<GroupedDisplayFrame<'a>> {
        let mut out = Vec::with_capacity(self.seen_order.len() + self.error_seqs.len());
        for key in &self.seen_order {
            let Some(entry) = self.message_groups.get(key) else {
                continue;
            };
            if let Some(frame) = buffer.get_by_seq(entry.latest_seq) {
                out.push(GroupedDisplayFrame {
                    frame,
                    occurrences: entry.occurrences,
                });
            }
        }
        for &seq_id in &self.error_seqs {
            if let Some(frame) = buffer.get_by_seq(seq_id) {
                out.push(GroupedDisplayFrame {
                    frame,
                    occurrences: 1,
                });
            }
        }
        out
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
    channel_counts: [usize; 2],
    /// Bumped whenever stored frames/order/capacity change. UI caches use this
    /// to invalidate without rescanning the buffer.
    generation: u64,
    #[cfg(test)]
    full_buffer_scan_count: usize,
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
            channel_counts: [0, 0],
            generation: 0,
            #[cfg(test)]
            full_buffer_scan_count: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn bump_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    fn channel_index(channel: u8) -> Option<usize> {
        usize::from(channel)
            .checked_sub(1)
            .filter(|index| *index < 2)
    }

    fn refresh_indices_after_bulk_change(&mut self) {
        self.channel_counts = [0, 0];
        #[cfg(test)]
        {
            self.full_buffer_scan_count += 1;
        }
        for frame in &self.frames {
            if let Some(idx) = Self::channel_index(frame.channel) {
                self.channel_counts[idx] += 1;
            }
        }
        let frames = &self.frames;
        for ch_idx in 0..2 {
            #[cfg(test)]
            {
                self.full_buffer_scan_count += 1;
            }
            self.channel_filters[ch_idx].rebuild_filtered(frames, (ch_idx + 1) as u8);
        }
    }

    pub fn set_capacity(&mut self, new_capacity: usize) {
        let new_capacity = new_capacity.max(1);
        let old_capacity = self.capacity;
        let mut popped = false;
        while self.frames.len() > new_capacity {
            self.frames.pop_front();
            popped = true;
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
        if popped {
            self.refresh_indices_after_bulk_change();
        }
        if popped || old_capacity != new_capacity {
            self.bump_generation();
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

        let mut evicted = None;
        if self.frames.len() >= self.capacity {
            evicted = self.frames.pop_front();
            if let Some(old) = &evicted {
                if let Some(idx) = Self::channel_index(old.channel) {
                    self.channel_counts[idx] = self.channel_counts[idx].saturating_sub(1);
                }
            }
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

        let ch_idx = Self::channel_index(frame.channel);
        self.frames.push_back(frame);
        if let Some(idx) = ch_idx {
            self.channel_counts[idx] += 1;
        }
        if let Some(evicted) = evicted {
            if let Some(idx) = Self::channel_index(evicted.channel) {
                let remaining = self.channel_counts[idx];
                self.channel_filters[idx].remove_evicted(&evicted, remaining);
            }
        }
        if let Some(idx) = ch_idx {
            if let Some(pushed) = self.frames.back() {
                if self.channel_filters[idx].matches(pushed) {
                    self.channel_filters[idx].record(pushed);
                }
            }
        }
        self.bump_generation();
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
        self.channel_counts = [0, 0];
        for cf in &mut self.channel_filters {
            cf.clear();
        }
        self.bump_generation();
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
            self.refresh_indices_after_bulk_change();
            self.bump_generation();
        }
    }

    /// Synchronize a channel's incremental filter rules and re-index only if rules changed.
    pub fn sync_channel_filter(
        &mut self,
        channel: u8,
        filter: &AnalysisFilter,
        dbc: &DbcDatabase,
    ) {
        let Some(ch_idx) = Self::channel_index(channel) else {
            return;
        };
        let query = filter.search_query.trim().to_ascii_lowercase();
        let dbc_generation = dbc.generation();
        let frames = &self.frames;
        let cf = &mut self.channel_filters[ch_idx];
        let dbc_changed_with_search =
            !query.is_empty() && cf.dbc_generation != dbc_generation;
        let rules_unchanged = cf.filter_enabled == filter.filter_enabled
            && cf.search_query == query
            && cf.groups == filter.groups
            && !dbc_changed_with_search;
        if rules_unchanged {
            return;
        }
        cf.filter_enabled = filter.filter_enabled;
        cf.groups = filter.groups.clone();
        cf.search_query = query;
        cf.dbc_generation = dbc_generation;
        cf.dbc_names.clear();
        cf.revision = cf.revision.wrapping_add(1);
        if !cf.search_query.is_empty() {
            #[cfg(test)]
            {
                self.full_buffer_scan_count += 1;
            }
            for frame in frames {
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
        #[cfg(test)]
        {
            self.full_buffer_scan_count += 1;
        }
        cf.rebuild_filtered(frames, channel);
    }

    /// Revision of the channel's filter/grouped index; changes only when a
    /// filter rule update actually re-indexes the channel.
    pub fn channel_filter_revision(&self, channel: u8) -> Option<u64> {
        let ch_idx = Self::channel_index(channel)?;
        self.channel_filters.get(ch_idx).map(|cf| cf.revision)
    }

    #[cfg(test)]
    pub(crate) fn full_buffer_scan_count(&self) -> usize {
        self.full_buffer_scan_count
    }

    /// Return the incrementally maintained filtered `seq_id` queue for a channel (1 or 2).
    pub fn filtered_seq_ids(&self, channel: u8) -> Option<&VecDeque<u64>> {
        let ch_idx = Self::channel_index(channel)?;
        self.channel_filters.get(ch_idx).map(|cf| &cf.seq_ids)
    }

    /// Return grouped-by-message display descriptors in persistent first-seen
    /// order followed by filtered CAN error events, without scanning every
    /// retained frame or re-applying the filter on each repaint.
    pub fn grouped_display_frames(&self, channel: u8) -> Option<Vec<GroupedDisplayFrame<'_>>> {
        let ch_idx = Self::channel_index(channel)?;
        let cf = self.channel_filters.get(ch_idx)?;
        Some(cf.display_frames(self))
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

    fn reference_grouped(
        buffer: &TraceBuffer,
        channel: u8,
        filter: &AnalysisFilter,
        dbc: &DbcDatabase,
        seen_order: &mut Vec<TraceGroupKey>,
    ) -> Vec<(u64, usize)> {
        let channel_empty = !buffer.iter().any(|f| f.channel == channel);
        if channel_empty {
            seen_order.clear();
        }
        let filtered: Vec<&TraceFrame> = buffer
            .iter()
            .filter(|f| f.channel == channel && filter.matches_frame(f, dbc))
            .collect();
        let mut grouped: HashMap<TraceGroupKey, (u64, usize)> = HashMap::new();
        let mut errors = Vec::new();
        for frame in &filtered {
            if frame.kind == TraceEventKind::CanError {
                errors.push((frame.seq_id, 1));
                continue;
            }
            let key = (frame.protocol, frame.id, frame.is_extended);
            if !seen_order.contains(&key) {
                seen_order.push(key);
            }
            grouped
                .entry(key)
                .and_modify(|entry| {
                    entry.0 = frame.seq_id;
                    entry.1 += 1;
                })
                .or_insert((frame.seq_id, 1));
        }
        let mut out = Vec::new();
        for key in seen_order.iter() {
            if let Some(entry) = grouped.get(key) {
                out.push(*entry);
            }
        }
        out.extend(errors);
        out
    }

    fn actual_grouped(buffer: &TraceBuffer, channel: u8) -> Vec<(u64, usize)> {
        buffer
            .grouped_display_frames(channel)
            .unwrap_or_default()
            .into_iter()
            .map(|entry| (entry.frame.seq_id, entry.occurrences))
            .collect()
    }

    #[test]
    fn grouped_index_matches_reference_across_push_eviction_filter_and_clear() {
        const DBC_TEXT: &str = r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 300 EngineStatus: 2 Node
 SG_ Speed : 0|8@1+ (1,0) [0|255] "" Node
"#;
        let dbc = DbcDatabase::from_text(DBC_TEXT).unwrap();
        let mut filter = AnalysisFilter::default();
        filter.filter_enabled = false;
        let mut buffer = TraceBuffer::new(8);

        for channel in [1u8, 2u8] {
            buffer.sync_channel_filter(channel, &filter, &dbc);
        }

        // Give each channel its own reference seen_order for parity checks.
        let mut seen1: Vec<TraceGroupKey> = Vec::new();
        let mut seen2: Vec<TraceGroupKey> = Vec::new();

        // Basic pushes across both channels and a CAN error event.
        for (ts, channel, id, data) in [
            (1.0, 1, 0x100, vec![1]),
            (2.0, 1, 0x200, vec![2]),
            (3.0, 2, 0x300, vec![3]),
            (4.0, 1, 0x100, vec![9]),
            (5.0, 2, 0x300, vec![4]),
        ] {
            buffer.push(TraceFrame::new_frame(ts, channel, id, false, true, data));
        }
        buffer.push(TraceFrame::new_lin_frame(6.0, 1, 0x100, vec![5]));
        buffer.push(TraceFrame::new_error(
            7.0,
            1,
            true,
            CanErrorDetail {
                ecc: "0x1".into(),
                code: "Bit Error".into(),
                position: "Data".into(),
                related_id: None,
                related_dlc: None,
                related_data: None,
            },
        ));
        let r1 = reference_grouped(&buffer, 1, &filter, &dbc, &mut seen1);
        let r2 = reference_grouped(&buffer, 2, &filter, &dbc, &mut seen2);
        assert_eq!(actual_grouped(&buffer, 1), r1);
        assert_eq!(actual_grouped(&buffer, 2), r2);

        // Evict old frames by pushing past capacity and re-check order/counts.
        for i in 0..10usize {
            let id = if i % 2 == 0 { 0x100 } else { 0x300 };
            buffer.push(TraceFrame::new_frame(
                10.0 + i as f64,
                1,
                id,
                false,
                true,
                vec![(i & 0xFF) as u8],
            ));
        }
        let r1 = reference_grouped(&buffer, 1, &filter, &dbc, &mut seen1);
        let r2 = reference_grouped(&buffer, 2, &filter, &dbc, &mut seen2);
        assert_eq!(actual_grouped(&buffer, 1), r1);
        assert_eq!(actual_grouped(&buffer, 2), r2);

        // Restrict filter to 0x100 via pass filter; grouped counts shrink.
        filter.filter_enabled = true;
        filter.groups[0].pass_filter_enabled = true;
        filter.groups[0].pass_ids.clear();
        filter.groups[0].pass_ids.insert(0x100);
        for channel in [1u8, 2u8] {
            buffer.sync_channel_filter(channel, &filter, &dbc);
        }
        let r1 = reference_grouped(&buffer, 1, &filter, &dbc, &mut seen1);
        let r2 = reference_grouped(&buffer, 2, &filter, &dbc, &mut seen2);
        assert_eq!(actual_grouped(&buffer, 1), r1);
        assert_eq!(actual_grouped(&buffer, 2), r2);
        assert!(actual_grouped(&buffer, 1)
            .iter()
            .all(|(seq, _)| buffer.get_by_seq(*seq).unwrap().id == 0x100));

        // Draining the channel via retain preserves parity and clears old rows.
        buffer.retain(|f| f.channel != 2);
        let r1 = reference_grouped(&buffer, 1, &filter, &dbc, &mut seen1);
        let r2 = reference_grouped(&buffer, 2, &filter, &dbc, &mut seen2);
        assert_eq!(actual_grouped(&buffer, 1), r1);
        assert_eq!(actual_grouped(&buffer, 2), r2);
        assert!(actual_grouped(&buffer, 2).is_empty());

        // Clear drops all grouped rows and resets generation.
        let generation = buffer.generation();
        buffer.clear();
        assert_ne!(buffer.generation(), generation);
        assert!(actual_grouped(&buffer, 1).is_empty());
        assert!(actual_grouped(&buffer, 2).is_empty());
        seen1.clear();
        seen2.clear();
        assert_eq!(
            actual_grouped(&buffer, 1),
            reference_grouped(&buffer, 1, &filter, &dbc, &mut seen1)
        );
    }

    #[test]
    fn grouped_index_search_tracks_data_and_dbc_name_changes() {
        let dbc_a = DbcDatabase::from_text(
            r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 300 EngineStatus: 2 Node
 SG_ Speed : 0|8@1+ (1,0) [0|255] "" Node
"#,
        )
        .unwrap();
        let dbc_b = DbcDatabase::from_text(
            r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 300 Powertrain: 2 Node
 SG_ Speed : 0|8@1+ (1,0) [0|255] "" Node
"#,
        )
        .unwrap();
        let mut buffer = TraceBuffer::new(32);
        let mut filter = AnalysisFilter::default();
        filter.filter_enabled = true;
        filter.groups[0].pass_filter_enabled = true;
        filter.groups[0].pass_ids.clear();
        buffer.push(TraceFrame::new_frame(1.0, 1, 0x100, false, true, vec![0xAA]));
        buffer.push(TraceFrame::new_frame(2.0, 1, 0x200, false, true, vec![0xBB]));
        // DBC name search on existing frame.
        buffer.push(TraceFrame::new_frame(3.0, 1, 300, false, true, vec![0x01]));

        // Disable groups first: filter_enabled true + no pass ids -> all pass.
        buffer.sync_channel_filter(1, &filter, &dbc_a);
        assert_eq!(actual_grouped(&buffer, 1).len(), 3);

        // Search by DBC message name; old DBC knows 300 as EngineStatus.
        filter.search_query = "enginestatus".to_string();
        buffer.sync_channel_filter(1, &filter, &dbc_a);
        let rows = actual_grouped(&buffer, 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(buffer.get_by_seq(rows[0].0).unwrap().id, 300);

        // A different DBC generation with the same query must refresh names.
        let dbc_b_generation = dbc_b.generation();
        assert_ne!(dbc_a.generation(), dbc_b_generation);
        buffer.sync_channel_filter(1, &filter, &dbc_b);
        assert!(actual_grouped(&buffer, 1).is_empty());
        filter.search_query = "powertrain".to_string();
        buffer.sync_channel_filter(1, &filter, &dbc_b);
        let rows = actual_grouped(&buffer, 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(buffer.get_by_seq(rows[0].0).unwrap().id, 300);

        // Search by payload hex includes only the matching message.
        filter.search_query = "bb".to_string();
        buffer.sync_channel_filter(1, &filter, &dbc_b);
        let rows = actual_grouped(&buffer, 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(buffer.get_by_seq(rows[0].0).unwrap().id, 0x200);
    }

    #[test]
    fn buffer_generation_tracks_content_mutations_and_filter_sync_does_not() {
        let mut buffer = TraceBuffer::new(4);
        let filter = AnalysisFilter::default();
        let dbc = DbcDatabase::default();
        let start = buffer.generation();
        buffer.push(TraceFrame::new_frame(1.0, 1, 0x100, false, true, vec![1]));
        let after_push = buffer.generation();
        assert_ne!(after_push, start);

        // Filter configuration is a view concern; it does not invalidate data caches.
        buffer.sync_channel_filter(1, &filter, &dbc);
        assert_eq!(buffer.generation(), after_push);

        buffer.set_capacity(2);
        let after_capacity = buffer.generation();
        assert_ne!(after_capacity, after_push);

        buffer.push(TraceFrame::new_frame(2.0, 1, 0x200, false, true, vec![2]));
        buffer.push(TraceFrame::new_frame(3.0, 1, 0x300, false, true, vec![3]));
        let before_retain = buffer.generation();
        buffer.retain(|f| f.id != 0x200);
        assert_ne!(buffer.generation(), before_retain);
    }
}
