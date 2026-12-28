use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::dbc::DbcDatabase;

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

#[derive(Clone, Debug)]
pub struct CanErrorDetail {
    pub ecc: String,
    pub code: String,
    pub position: String,
    pub related_id: Option<u32>,
    pub related_dlc: Option<usize>,
    pub related_data: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub struct TraceFrame {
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

#[derive(Clone, Debug, Serialize, Deserialize)]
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
    #[serde(skip)]
    pub inspected_frame: Option<TraceFrame>,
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
            inspected_frame: None,
        }
    }
}

impl AnalysisFilter {
    pub fn add_group(&mut self) {
        self.groups.push(FilterGroup::new(self.next_group_idx));
        self.next_group_idx += 1;
    }

    pub fn apply<'a>(&self, frames: &'a [TraceFrame], dbc: &DbcDatabase) -> Vec<&'a TraceFrame> {
        if !self.filter_enabled {
            return frames.iter().collect();
        }

        let query = self.search_query.trim().to_ascii_lowercase();

        frames
            .iter()
            .filter(|f| {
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
            })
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
}
