use std::collections::{BTreeMap, HashMap};
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{Sender, SyncSender, TrySendError},
    Arc, Mutex, OnceLock,
};
use std::time::Instant;

use eframe::egui;

use crate::cdd::{CddDatabase, CddDtcEntry, CddTransportConfig};
use crate::dbc::DbcDatabase;
use crate::filter::{TraceBuffer, TraceEventKind, TraceFrame};
use crate::lin_generator::ChannelLinList;
use crate::panel::{EnvVarStore, PanelRuntimeState};
use crate::tx_generator::fault::{
    channel_label, format_hex_bytes, FaultAction, FaultKind, FaultStore, OutboundCanFrame,
};
use crate::tx_generator::ChannelTxList;
use crate::uds_dtc::status_mask::DtcStatusMask;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelProtocol {
    #[default]
    Can,
    Lin,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinMode {
    #[default]
    Monitor,
    Master,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UdsAddressing {
    #[default]
    Physical,
    Functional,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityProviderType {
    #[default]
    VectorDll,
    PythonScript,
}

impl SecurityProviderType {
    pub const VARIANTS: [SecurityProviderType; 2] = [
        SecurityProviderType::VectorDll,
        SecurityProviderType::PythonScript,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::VectorDll => "Vector DLL",
            Self::PythonScript => "Python Script",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TesterPresentSubfunction {
    #[default]
    Standard,
    SuppressPositiveResponse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TesterPresentConfig {
    pub enabled: bool,
    pub addressing: UdsAddressing,
    pub subfunction: TesterPresentSubfunction,
    pub interval_ms: u32,
}

impl Default for TesterPresentConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            addressing: UdsAddressing::Physical,
            subfunction: TesterPresentSubfunction::Standard,
            interval_ms: 2_000,
        }
    }
}

impl ChannelProtocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Can => "CAN",
            Self::Lin => "LIN",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinChecksumType {
    #[default]
    Classic,
    Enhanced,
}

impl LinChecksumType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Enhanced => "Enhanced",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagTab {
    #[default]
    Console,
    FaultMemory,
}

pub enum WorkerCommand {
    StartMeasurement {
        can1_enabled: bool,
        can2_enabled: bool,
        can1_protocol: ChannelProtocol,
        can2_protocol: ChannelProtocol,
        lin1_bitrate: u16,
        lin2_bitrate: u16,
        can1_arb_bitrate: u32,
        can1_data_bitrate: u32,
        can2_arb_bitrate: u32,
        can2_data_bitrate: u32,
    },
    StopMeasurement,
    SendTestFrame {
        channel: u8,
    },
    SendCustomFrame {
        channel: u8,
        id: u32,
        is_extended: bool,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    },
    SendUdsRequest {
        channel: u8,
        req_id: u32,
        is_extended: bool,
        is_fd: bool,
        brs: bool,
        pdu: Vec<u8>,
        transport: crate::cdd::CddTransportConfig,
    },
    #[allow(dead_code)]
    SendLinFrame {
        channel: u8,
        frame_id: u8,
        length: u8,
        checksum_type: LinChecksumType,
        data: Vec<u8>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UdsFeedbackStatus {
    Pending,
    Positive,
    Negative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UdsResponseKind {
    Positive,
    PendingNrc78,
    Negative,
    Unexpected,
}

pub fn classify_uds_response(pdu: &[u8], expected_req_sid: Option<u8>) -> UdsResponseKind {
    let Some(&sid) = pdu.first() else {
        return UdsResponseKind::Unexpected;
    };

    if sid == 0x7F {
        if pdu.get(2) == Some(&0x78) {
            return UdsResponseKind::PendingNrc78;
        }
        return UdsResponseKind::Negative;
    }

    match expected_req_sid {
        Some(req_sid) if sid == req_sid.wrapping_add(0x40) => UdsResponseKind::Positive,
        Some(_) => UdsResponseKind::Unexpected,
        None if sid >= 0x40 => UdsResponseKind::Positive,
        None => UdsResponseKind::Unexpected,
    }
}

#[derive(Clone, Debug)]
pub struct UdsServiceEntry {
    pub category: String,
    pub name: String,
    pub request_hex: String,
    pub description: String,
    pub status: Option<UdsFeedbackStatus>,
    pub is_custom: bool,
}

#[derive(Clone, Debug)]
pub struct UdsLogEntry {
    pub timestamp_sec: f64,
    pub channel: u8,
    pub is_request: bool,
    pub can_id: u32,
    pub pdu: Vec<u8>,
    pub summary: String,
}

#[derive(Clone, Debug)]
pub struct DtcSnapshotRecord {
    pub record_number: u8,
    pub num_dids: u8,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct DtcExtendedRecord {
    pub record_number: u8,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct DtcRecord {
    pub raw_code: u32,
    pub formatted_code: String,
    pub ftb_description: String,
    pub cdd_description: Option<String>,
    pub status: DtcStatusMask,
    pub snapshots: Vec<DtcSnapshotRecord>,
    pub extended_data: Vec<DtcExtendedRecord>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DtcCyclicConfig {
    pub enabled: bool,
    pub interval_ms: u32,
}

impl Default for DtcCyclicConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_ms: 1000,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ChannelDtcState {
    pub availability_mask: Option<u8>,
    pub filter_mask: u8,
    pub dtcs: Vec<DtcRecord>,
    pub selected_dtc: Option<u32>,
    pub last_updated: Option<Instant>,
    pub last_auto_read: Option<Instant>,
    pub auto_refresh: bool,
    pub dtc_cyclic: DtcCyclicConfig,
    pub show_clear_confirm: bool,
    pub clear_confirm_safety: bool,
    pub cdd_dtc_entries: HashMap<u32, CddDtcEntry>,
}

impl Default for ChannelDtcState {
    fn default() -> Self {
        Self {
            availability_mask: None,
            filter_mask: 0xFF,
            dtcs: Vec::new(),
            selected_dtc: None,
            last_updated: None,
            last_auto_read: None,
            auto_refresh: false,
            dtc_cyclic: DtcCyclicConfig::default(),
            show_clear_confirm: false,
            clear_confirm_safety: false,
            cdd_dtc_entries: HashMap::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CanMessage {
    pub id: u32,
    pub dlc: usize,
    pub data: Vec<u8>,
    pub channel: u8,
}

struct ScriptMessageSubscriber {
    id: u64,
    sender: SyncSender<CanMessage>,
    dropped_frames: Arc<AtomicU64>,
}

struct ScriptEnvVarSubscriber {
    id: u64,
    sender: Sender<String>,
}

#[derive(Clone, Debug)]
pub struct DiagnosticsState {
    pub show_window: bool,
    pub show_security_help: bool,
    pub channel: u8,
    pub log: Vec<UdsLogEntry>,
    can1: ChannelDiagnosticsState,
    can2: ChannelDiagnosticsState,
}

#[derive(Clone, Debug)]
pub struct ChannelDiagnosticsState {
    pub cdd_file_name: Option<String>,
    pub cdd_file_path: Option<PathBuf>,
    pub req_id_input: String,
    pub resp_id_input: String,
    pub functional_req_id_input: String,
    pub req_id: u32,
    pub resp_id: u32,
    pub uds_addressing: UdsAddressing,
    pub is_extended: bool,
    pub is_fd: bool,
    pub tester_present: TesterPresentConfig,
    pub search_query: String,
    pub selected_idx: usize,
    pub custom_pdu_input: String,
    pub services: Vec<UdsServiceEntry>,
    pub transport: crate::cdd::CddTransportConfig,
    pub active_req_sid: Option<u8>,
    pub active_service_idx: Option<usize>,
    pub last_feedback: Option<UdsFeedbackStatus>,
    pub show_add_custom: bool,
    pub custom_dataset_name: String,
    pub custom_dataset_category: String,
    pub custom_dataset_hex: String,
    pub diag_view_tab: DiagTab,
    pub dtc_state: ChannelDtcState,

    /// Persisted per-channel SeedKey configuration (session save/load).
    pub seed_key_dll_path: Option<PathBuf>,
    pub ecu_variant: String,
    pub dll_options: String,
    pub security_level: u32,
    pub security_provider_type: SecurityProviderType,
    /// Last security access status shown in the UI status indicator.
    pub security_status: String,
    /// Security access levels (service 0x27 subfunctions) advertised by a
    /// loaded .cdd, used to pre-populate the UI level selector.
    pub cdd_security_levels: Vec<u32>,
    /// CANdelaStudio Lite test queue and last executed results.
    pub test_queue: Vec<crate::cdd::uds_test::UdsTestStep>,
    pub test_results: Vec<crate::cdd::uds_test::UdsTestResult>,
    /// Live runner progress handle shared with the background executor.
    pub test_run: crate::cdd::uds_test::TestRunHandle,
    /// Selected row in the test-queue table.
    pub test_suite_selected_row: Option<usize>,
    /// Run mode for the CANdelaStudio Lite test runner (PR + Possible NRCs, etc.).
    pub test_suite_run_mode: crate::cdd::uds_test::TestSuiteRunMode,
    /// Customizable semicolon-separated PDU template used by "Fill Auto" in the custom sequence editor.
    pub test_suite_fill_auto_template: String,
    /// Queue step ID currently open in the per-step custom sequence editor.
    pub test_suite_seq_editor_step_id: Option<u64>,
    /// Whether the UDS Test Suite help window is open.
    pub test_suite_show_help: bool,
    /// Search filter for the CD&D service list in the test-suite tab.
    pub test_suite_search: String,
    /// Last error surfaced by a background test-run thread.
    pub test_run_error: String,
    /// Status message for asynchronous HTML report exports.
    pub export_status: Arc<std::sync::Mutex<String>>,
}

impl ChannelDiagnosticsState {
    fn new(channel: u8) -> Self {
        let mut transport = crate::cdd::CddTransportConfig::default();
        transport.channel = channel;

        Self {
            cdd_file_name: None,
            cdd_file_path: None,
            req_id_input: "0x7E0".to_string(),
            resp_id_input: "0x7E8".to_string(),
            functional_req_id_input: "0x7DF".to_string(),
            req_id: 0x7E0,
            resp_id: 0x7E8,
            uds_addressing: UdsAddressing::Physical,
            is_extended: false,
            is_fd: true,
            tester_present: TesterPresentConfig::default(),
            search_query: String::new(),
            selected_idx: 0,
            custom_pdu_input: String::new(),
            services: Vec::new(),
            transport,
            active_req_sid: None,
            active_service_idx: None,
            last_feedback: None,
            show_add_custom: false,
            custom_dataset_name: String::new(),
            custom_dataset_category: "Custom".to_string(),
            custom_dataset_hex: String::new(),
            diag_view_tab: DiagTab::Console,
            dtc_state: ChannelDtcState::default(),
            seed_key_dll_path: None,
            ecu_variant: String::new(),
            dll_options: String::new(),
            security_level: 0x01,
            security_provider_type: SecurityProviderType::default(),
            security_status: String::new(),
            cdd_security_levels: Vec::new(),
            test_queue: Vec::new(),
            test_results: Vec::new(),
            test_run: crate::cdd::uds_test::TestRunHandle::new(),
            test_suite_selected_row: None,
            test_suite_run_mode: crate::cdd::uds_test::TestSuiteRunMode::default(),
            test_suite_fill_auto_template: "10 03; 27 01".to_string(),
            test_suite_seq_editor_step_id: None,
            test_suite_show_help: false,
            test_suite_search: String::new(),
            test_run_error: String::new(),
            export_status: Arc::new(std::sync::Mutex::new(String::new())),
        }
    }
}

impl Default for DiagnosticsState {
    fn default() -> Self {
        Self {
            show_window: false,
            show_security_help: false,
            channel: 1,
            log: Vec::new(),
            can1: ChannelDiagnosticsState::new(1),
            can2: ChannelDiagnosticsState::new(2),
        }
    }
}

impl DiagnosticsState {
    pub fn channel_state(&self, channel: u8) -> Option<&ChannelDiagnosticsState> {
        match channel {
            1 => Some(&self.can1),
            2 => Some(&self.can2),
            _ => None,
        }
    }

    pub fn channel_state_mut(&mut self, channel: u8) -> Option<&mut ChannelDiagnosticsState> {
        match channel {
            1 => Some(&mut self.can1),
            2 => Some(&mut self.can2),
            _ => None,
        }
    }

    pub fn push_log(&mut self, entry: UdsLogEntry) {
        if self.log.len() >= 1_000 {
            self.log.remove(0);
        }
        self.log.push(entry);
    }
}

// Bind diagnostic UI field access to the currently selected channel.
impl Deref for DiagnosticsState {
    type Target = ChannelDiagnosticsState;

    fn deref(&self) -> &Self::Target {
        if self.channel == 1 {
            &self.can1
        } else {
            &self.can2
        }
    }
}

impl DerefMut for DiagnosticsState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        if self.channel == 1 {
            &mut self.can1
        } else {
            &mut self.can2
        }
    }
}

impl ChannelDiagnosticsState {
    pub fn outgoing_request_target(&self) -> (u32, bool) {
        match self.uds_addressing {
            UdsAddressing::Physical => (self.req_id, self.is_extended),
            UdsAddressing::Functional => {
                let id = self.transport.func_can_id;
                (id, id > 0x7FF)
            }
        }
    }

    pub fn apply_cdd_database(&mut self, db: CddDatabase) {
        let channel = self.transport.channel;
        self.transport = db.transport.clone();
        self.transport.channel = channel;
        self.req_id = db.transport.req_can_id;
        self.resp_id = db.transport.res_can_id;
        self.functional_req_id_input = format!("0x{:03X}", db.transport.func_can_id);
        self.req_id_input = format!("0x{:03X}", self.req_id);
        self.resp_id_input = format!("0x{:03X}", self.resp_id);
        self.is_fd = db.transport.use_can_fd;
        self.sync_ids_from_inputs();

        let custom_services: Vec<UdsServiceEntry> = self
            .services
            .drain(..)
            .filter(|service| service.is_custom)
            .collect();
        self.services = db
            .services
            .iter()
            .map(|service| UdsServiceEntry {
                category: service.category.clone(),
                name: if service.shortcut_name.is_empty() {
                    service.name.clone()
                } else {
                    format!("{} [{}]", service.name, service.shortcut_name)
                },
                request_hex: service.pdu_hex(),
                description: service.description.clone(),
                status: None,
                is_custom: false,
            })
            .collect();
        self.services.extend(custom_services);

        self.selected_idx = 0;
        self.custom_pdu_input = self
            .services
            .first()
            .map(|first| first.request_hex.clone())
            .unwrap_or_default();
        self.cdd_file_name = db.loaded_file_name.clone();
        let loaded_file_path = db.loaded_file_path.clone();
        self.cdd_file_path = loaded_file_path;
        self.ecu_variant = db.ecu_variant_name().unwrap_or_default();
        self.cdd_security_levels = db.security_levels();
        self.active_req_sid = None;
        self.active_service_idx = None;
        self.last_feedback = None;
        self.dtc_state.cdd_dtc_entries = db.dtcs.clone();
    }

    pub fn clear_loaded_cdd(&mut self) {
        let channel = self.transport.channel;
        self.cdd_file_name = None;
        self.cdd_file_path = None;
        self.services.retain(|service| service.is_custom);
        self.selected_idx = 0;
        self.search_query.clear();
        self.custom_pdu_input = self
            .services
            .first()
            .map(|first| first.request_hex.clone())
            .unwrap_or_default();
        self.transport = CddTransportConfig::default();
        self.transport.channel = channel;
        self.transport.use_can_fd = self.is_fd;
        self.functional_req_id_input = format!("0x{:03X}", self.transport.func_can_id);
        self.active_req_sid = None;
        self.active_service_idx = None;
        self.last_feedback = None;
        self.dtc_state.cdd_dtc_entries.clear();
    }

    pub fn sync_ids_from_inputs(&mut self) {
        if let Some(id) = parse_hex_id(&self.req_id_input) {
            self.req_id = id;
        }
        if let Some(id) = parse_hex_id(&self.resp_id_input) {
            self.resp_id = id;
        }
        if let Some(id) = parse_hex_id(&self.functional_req_id_input) {
            self.transport.func_can_id = id;
        }
        self.is_extended = self.req_id > 0x7FF || self.resp_id > 0x7FF;
    }

    pub fn add_custom_service(&mut self, category: &str, name: &str, pdu: &[u8]) -> usize {
        let cat = if category.trim().is_empty() {
            "Custom".to_string()
        } else {
            category.trim().to_string()
        };
        let request_hex = pdu
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        let svc_name = if name.trim().is_empty() {
            format!("Custom 0x{:02X}", pdu.first().copied().unwrap_or(0))
        } else {
            name.trim().to_string()
        };

        self.services.push(UdsServiceEntry {
            category: cat,
            name: svc_name,
            request_hex: request_hex.clone(),
            description: format!("Custom ISO-TP dataset ({} B)", pdu.len()),
            status: None,
            is_custom: true,
        });

        let idx = self.services.len() - 1;
        self.selected_idx = idx;
        self.custom_pdu_input = request_hex;
        idx
    }

    pub fn remove_custom_service(&mut self, idx: usize) {
        if self.services.get(idx).is_some_and(|s| s.is_custom) {
            self.services.remove(idx);
            if self.selected_idx >= self.services.len() {
                self.selected_idx = self.services.len().saturating_sub(1);
            }
            if self.active_service_idx == Some(idx) {
                self.active_service_idx = None;
            } else if let Some(active) = self.active_service_idx {
                if active > idx {
                    self.active_service_idx = Some(active - 1);
                }
            }
        }
    }

    pub fn mark_request_sent(&mut self, req_sid: u8, service_idx: Option<usize>) {
        self.active_req_sid = Some(req_sid);
        self.active_service_idx = service_idx;
        self.last_feedback = Some(UdsFeedbackStatus::Pending);

        if let Some(idx) = service_idx {
            if let Some(svc) = self.services.get_mut(idx) {
                svc.status = Some(UdsFeedbackStatus::Pending);
            }
        }
    }

    pub fn record_response_feedback(&mut self, pdu: &[u8]) {
        let kind = classify_uds_response(pdu, self.active_req_sid);
        let next_status = match kind {
            UdsResponseKind::Positive => Some(UdsFeedbackStatus::Positive),
            UdsResponseKind::PendingNrc78 => Some(UdsFeedbackStatus::Pending),
            UdsResponseKind::Negative => Some(UdsFeedbackStatus::Negative),
            UdsResponseKind::Unexpected => None,
        };

        let Some(status) = next_status else {
            return;
        };

        self.last_feedback = Some(status);
        if let Some(idx) = self.active_service_idx {
            if let Some(svc) = self.services.get_mut(idx) {
                svc.status = Some(status);
            }
        }

        if status != UdsFeedbackStatus::Pending {
            self.active_req_sid = None;
            self.active_service_idx = None;
        }
    }

    pub fn grouped_services(&self) -> Vec<(String, Vec<(usize, &UdsServiceEntry)>)> {
        let query = self.search_query.trim().to_ascii_lowercase();
        let mut cdd_map: BTreeMap<String, Vec<(usize, &UdsServiceEntry)>> = BTreeMap::new();
        let mut custom_map: BTreeMap<String, Vec<(usize, &UdsServiceEntry)>> = BTreeMap::new();

        for (idx, svc) in self.services.iter().enumerate() {
            if !query.is_empty() {
                let hay = format!(
                    "{} {} {} {}",
                    svc.category, svc.name, svc.request_hex, svc.description
                )
                .to_ascii_lowercase();
                if !hay.contains(&query) {
                    continue;
                }
            }
            let target = if svc.is_custom {
                &mut custom_map
            } else {
                &mut cdd_map
            };
            target
                .entry(svc.category.clone())
                .or_default()
                .push((idx, svc));
        }

        let mut result: Vec<(String, Vec<(usize, &UdsServiceEntry)>)> =
            cdd_map.into_iter().collect();
        result.extend(custom_map);
        result
    }
}

pub fn parse_hex_id(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    u32::from_str_radix(hex, 16).ok()
}

pub fn parse_hex_bytes(raw: &str) -> Vec<u8> {
    raw.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|tok| !tok.is_empty())
        .filter_map(|tok| {
            let clean = tok
                .strip_prefix("0x")
                .or_else(|| tok.strip_prefix("0X"))
                .unwrap_or(tok);
            u8::from_str_radix(clean, 16).ok()
        })
        .collect()
}

pub fn normalize_hex_bytes_input(raw: &str) -> Option<String> {
    let mut bytes = Vec::new();
    for token in raw
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|token| !token.is_empty())
    {
        let hex = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
            .unwrap_or(token);
        if hex.is_empty() || hex.len() > 2 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let byte = u8::from_str_radix(hex, 16).ok()?;
        bytes.push(format!("{byte:02X}"));
    }

    Some(bytes.join(" "))
}

pub fn decode_uds_summary(pdu: &[u8], is_request: bool) -> String {
    if pdu.is_empty() {
        return "Empty PDU".to_string();
    }
    let sid = pdu[0];
    if !is_request && sid == 0x7F && pdu.len() >= 3 {
        let orig_sid = pdu[1];
        let nrc = pdu[2];
        let nrc_desc = match nrc {
            0x10 => "General Reject",
            0x11 => "Service Not Supported",
            0x12 => "Sub-Function Not Supported",
            0x13 => "Incorrect Message Length Or Invalid Format",
            0x22 => "Conditions Not Correct",
            0x24 => "Request Sequence Error",
            0x31 => "Request Out Of Range",
            0x33 => "Security Access Denied",
            0x35 => "Invalid Key",
            0x36 => "Exceed Number Of Attempts",
            0x72 => "General Programming Failure",
            0x78 => "Response Pending (0x78)",
            0x7E => "Sub-Function Not Supported In Active Session",
            0x7F => "Service Not Supported In Active Session",
            _ => "Manufacturer Specific NRC",
        };
        return format!("Negative Response (SID 0x{orig_sid:02X}) — NRC 0x{nrc:02X}: {nrc_desc}");
    }

    let base_sid = if is_request {
        sid
    } else {
        sid.saturating_sub(0x40)
    };
    let svc_name = match base_sid {
        0x10 => "DiagnosticSessionControl",
        0x11 => "ECUReset",
        0x14 => "ClearDiagnosticInformation",
        0x19 => "ReadDTCInformation",
        0x22 => "ReadDataByIdentifier",
        0x27 => "SecurityAccess",
        0x2E => "WriteDataByIdentifier",
        0x31 => "RoutineControl",
        0x3E => "TesterPresent",
        _ => "UDS Service",
    };

    if is_request {
        format!("Request: {svc_name} (0x{sid:02X})")
    } else {
        format!("Positive Response: {svc_name} (0x{sid:02X})")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleLogKind {
    ScriptPrint,
    /// Uncaught Python exception / syntax error / recovered VM panic in a script.
    ScriptError,
    CanRxErr,
    CanTxErr,
    /// Hardware/driver startup failure (for example a missing PCAN-Basic or
    /// PLIN driver, or unsupported live LIN on macOS).
    HardwareError,
    /// Fault-injection telemetry: first hit, auto-disarm and safety warnings.
    FaultInjection,
}

#[derive(Clone, Debug)]
pub struct ConsoleLogEntry {
    pub timestamp_sec: f64,
    pub kind: ConsoleLogKind,
    pub source: String,
    pub message: String,
}

/// Transmission plan for one Interactive Generator outbound frame after the
/// armed fault rules have been evaluated.
#[derive(Clone, Debug, Default)]
pub struct OutboundTxPlan {
    /// Frames to transmit, in order. Empty when the frame was dropped.
    pub frames: Vec<OutboundCanFrame>,
    /// True when at least one fault rule fired for this frame.
    pub fault_tagged: bool,
}

impl OutboundTxPlan {
    pub fn is_dropped(&self) -> bool {
        self.frames.is_empty()
    }
}

#[derive(Default)]
pub struct SharedStats {
    pub is_running: AtomicBool,
    /// Coalesced UI wakeup flag: set when live view data changes and cleared by
    /// the UI update loop. A repaint handle is registered at app startup so
    /// frame ingestion from background threads wakes egui without each popup
    /// polling on a fixed timer.
    pub view_dirty: AtomicBool,
    repaint_handle: OnceLock<egui::Context>,
    /// Repaint handles for open panel popup viewports keyed by panel id.
    /// Signal updates request a repaint only for panels whose bound values
    /// actually changed instead of waking every panel window.
    panel_repaint_handles: Mutex<HashMap<u64, egui::Context>>,
    pub can1_rx: AtomicU64,
    pub can1_tx: AtomicU64,
    pub can2_rx: AtomicU64,
    pub can2_tx: AtomicU64,
    pub last_error: Mutex<Option<String>>,
    pub trace_frames: Mutex<TraceBuffer>,
    pub console_logs: Mutex<Vec<ConsoleLogEntry>>,
    script_message_subscribers: Mutex<Vec<ScriptMessageSubscriber>>,
    next_script_message_subscriber_id: AtomicU64,
    script_env_var_subscribers: Mutex<Vec<ScriptEnvVarSubscriber>>,
    next_script_env_var_subscriber_id: AtomicU64,
    pub measurement_start: Mutex<Option<Instant>>,
    pub tx_list: Mutex<ChannelTxList>,
    /// Armed fault-injection rules shared by the Fault Injector popup, the TX
    /// worker, the virtual bus backend and the HTTP Control API.
    pub faults: Mutex<FaultStore>,
    pub lin_list: Mutex<ChannelLinList>,
    pub lin_modes: Mutex<[LinMode; 2]>,
    pub lin_active_tables: Mutex<[String; 2]>,
    pub lin_signal_overrides:
        Mutex<std::collections::HashMap<u8, std::collections::HashMap<String, f64>>>,
    pub diagnostics: Mutex<DiagnosticsState>,
    pub bus_stats: Mutex<crate::stats::BusStatsManager>,
    pub panel_runtime: PanelRuntimeState,
    /// Live thread-safe environment variable (SysVar) store shared with the
    /// Python script engine and the HTTP Control API.
    pub env_vars: Arc<Mutex<EnvVarStore>>,
    /// DBC databases mirrored here so the frame ingestion hook can decode
    /// bound DBC signals without reaching into UI-owned state.
    pub dbc_can1: Mutex<DbcDatabase>,
    pub dbc_can2: Mutex<DbcDatabase>,
    pub is_streaming_to_disk: AtomicBool,
    pub stream_file_path: Mutex<Option<PathBuf>>,
    pub stream_bytes_written: Arc<AtomicU64>,
    pub stream_dropped_frames: AtomicU64,
    blf_stream_sender: Mutex<Option<SyncSender<TraceFrame>>>,
    blf_stream_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl SharedStats {
    pub fn notify_env_var_changed(&self, name: &str) -> Result<(), String> {
        let mut subscribers = self
            .script_env_var_subscribers
            .lock()
            .map_err(|_| "Script Env Var subscriber lock is poisoned".to_string())?;
        subscribers.retain(|subscriber| subscriber.sender.send(name.to_string()).is_ok());
        drop(subscribers);
        self.notify_panel_repaints();
        self.notify_view_data_changed();
        Ok(())
    }

    pub fn reset_env_vars_on_restart(&self) {
        let changed_names = match self.env_vars.lock() {
            Ok(mut env_vars) => env_vars
                .iter_mut()
                .filter_map(|(name, var)| var.reset_if_enabled().then(|| name.clone()))
                .collect::<Vec<_>>(),
            Err(_) => {
                self.set_error(Some("Env Var store lock is poisoned".to_string()));
                return;
            }
        };
        for name in changed_names {
            if let Err(error) = self.notify_env_var_changed(&name) {
                self.set_error(Some(error));
            }
        }
    }

    pub fn reset_all_env_vars_to_initial(&self) {
        let changed_names = match self.env_vars.lock() {
            Ok(mut env_vars) => env_vars
                .iter_mut()
                .filter_map(|(name, var)| {
                    let changed = var.value != var.initial_value;
                    if changed {
                        var.value = var.initial_value.clone();
                        Some(name.clone())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>(),
            Err(_) => {
                self.set_error(Some("Env Var store lock is poisoned".to_string()));
                return;
            }
        };
        for name in changed_names {
            if let Err(error) = self.notify_env_var_changed(&name) {
                self.set_error(Some(error));
            }
        }
    }

    /// Registers the egui context once so background threads can request a
    /// coalesced repaint when live data changes.
    pub fn register_repaint_context(&self, ctx: egui::Context) {
        if self.repaint_handle.get().is_none() {
            let _ = self.repaint_handle.set(ctx);
        }
    }

    /// Marks live views dirty and requests one repaint when the dirty flag
    /// transitions from clean to dirty. Safe to call from worker/ingest threads.
    pub fn notify_view_data_changed(&self) {
        if !self.view_dirty.swap(true, Ordering::AcqRel) {
            if let Some(ctx) = self.repaint_handle.get() {
                ctx.request_repaint();
            }
        }
    }

    /// Clears the dirty flag at the beginning of a UI frame.
    pub fn clear_view_dirty(&self) -> bool {
        self.view_dirty.swap(false, Ordering::AcqRel)
    }

    /// Registers the egui context of an open panel popup so live value changes
    /// can wake only the panels that need repainting.
    pub fn register_panel_repaint_context(&self, panel_id: u64, ctx: egui::Context) {
        let mut handles = match self.panel_repaint_handles.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let needs_update = handles
            .get(&panel_id)
            .map(|existing| existing.viewport_id() != ctx.viewport_id())
            .unwrap_or(true);
        if needs_update {
            handles.insert(panel_id, ctx);
        }
    }

    pub fn unregister_panel_repaint_context(&self, panel_id: u64) {
        let mut handles = match self.panel_repaint_handles.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        handles.remove(&panel_id);
    }

    pub fn notify_panel_repaint(&self, panel_id: u64) {
        let ctx = self
            .panel_repaint_handles
            .lock()
            .ok()
            .and_then(|handles| handles.get(&panel_id).cloned());
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }

    fn notify_panel_repaints(&self) {
        let contexts: Vec<egui::Context> = match self.panel_repaint_handles.lock() {
            Ok(handles) => handles.values().cloned().collect(),
            Err(poisoned) => poisoned.into_inner().values().cloned().collect(),
        };
        for ctx in contexts {
            ctx.request_repaint();
        }
    }

    pub fn reset_counters(&self) {
        self.can1_rx.store(0, Ordering::Relaxed);
        self.can1_tx.store(0, Ordering::Relaxed);
        self.can2_rx.store(0, Ordering::Relaxed);
        self.can2_tx.store(0, Ordering::Relaxed);
        if let Ok(mut trace) = self.trace_frames.lock() {
            trace.clear();
        }
        if let Ok(mut start) = self.measurement_start.lock() {
            *start = Some(Instant::now());
        }
        self.notify_view_data_changed();
    }
    pub fn set_error(&self, msg: Option<String>) {
        if let Ok(mut err) = self.last_error.lock() {
            *err = msg;
        }
    }
    /// Records a hardware/driver error for both the status banner and the
    /// Console Log so startup failures are visible even when the Console popup
    /// is already open.
    pub fn report_error(&self, message: impl Into<String>) {
        let message = message.into();
        self.set_error(Some(message.clone()));
        self.push_console_log(ConsoleLogEntry {
            timestamp_sec: self.elapsed_sec(),
            kind: ConsoleLogKind::HardwareError,
            source: "Hardware".to_string(),
            message,
        });
    }
    pub fn load_dbc_into_channel(&self, channel: u8, path: &std::path::Path) -> Result<(), String> {
        let guard = if channel == 1 {
            &self.dbc_can1
        } else if channel == 2 {
            &self.dbc_can2
        } else {
            return Ok(());
        };
        let mut dbc = guard
            .lock()
            .map_err(|_| "DBC state lock is poisoned".to_string())?;
        dbc.add_from_path(path)
            .map(|_| ())
            .map_err(|e| format!("Failed to load DBC into channel {channel}: {e}"))
    }

    pub fn push_trace(&self, frame: TraceFrame) {
        let channel = frame.channel;
        let id = frame.id;
        let is_extended = frame.is_extended;

        if frame.kind == TraceEventKind::Frame
            && frame.protocol == crate::filter::TraceProtocol::Can
        {
            let dbc = match channel {
                1 => Some(&self.dbc_can1),
                2 => Some(&self.dbc_can2),
                _ => None,
            };
            if let Some(dbc) = dbc {
                self.panel_runtime.update_from_frame_if_bound(
                    channel,
                    id,
                    is_extended,
                    &frame.data,
                    dbc,
                );
                for panel_id in self.panel_runtime.take_changed_panels() {
                    self.notify_panel_repaint(panel_id);
                }
            }
        }

        if frame.kind == TraceEventKind::CanError {
            let (kind, dir_label) = if frame.is_rx {
                (ConsoleLogKind::CanRxErr, "RxErr")
            } else {
                (ConsoleLogKind::CanTxErr, "TxErr")
            };
            let message = frame
                .error_detail
                .as_ref()
                .map(|err| format!("ECC: {}, {}, Position: {}", err.ecc, err.code, err.position))
                .unwrap_or_else(|| "CAN Bus Error".to_string());
            self.push_console_log(ConsoleLogEntry {
                timestamp_sec: frame.timestamp_sec,
                kind,
                source: format!("CAN {} ({dir_label})", frame.channel),
                message,
            });
        }

        if self.is_streaming_to_disk.load(Ordering::Relaxed) {
            if let Ok(guard) = self.blf_stream_sender.lock() {
                if let Some(sender) = guard.as_ref() {
                    match sender.try_send(frame.clone()) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => {
                            self.stream_dropped_frames.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(TrySendError::Disconnected(_)) => {}
                    }
                }
            }
        }

        if let Ok(mut trace) = self.trace_frames.lock() {
            trace.push(frame);
        }
        self.notify_view_data_changed();
    }

    pub fn start_blf_streaming(&self, path: PathBuf) -> Result<(), String> {
        self.stop_blf_streaming();
        self.stream_bytes_written.store(0, Ordering::Relaxed);
        self.stream_dropped_frames.store(0, Ordering::Relaxed);

        let mut writer = crate::export::blf::BlfStreamWriter::open_with_counter(
            &path,
            Arc::clone(&self.stream_bytes_written),
        )?;

        let (tx, rx) = std::sync::mpsc::sync_channel::<TraceFrame>(16_384);
        if let Ok(mut sender_guard) = self.blf_stream_sender.lock() {
            *sender_guard = Some(tx);
        }
        if let Ok(mut path_guard) = self.stream_file_path.lock() {
            *path_guard = Some(path);
        }
        self.is_streaming_to_disk.store(true, Ordering::Relaxed);

        let handle = std::thread::Builder::new()
            .name("blf-stream-writer".to_string())
            .spawn(move || {
                while let Ok(frame) = rx.recv() {
                    let _ = writer.write_frame(&frame);
                }
                let _ = writer.stop();
            })
            .map_err(|e| {
                self.is_streaming_to_disk.store(false, Ordering::Relaxed);
                format!("Failed to spawn BLF streaming thread: {e}")
            })?;

        if let Ok(mut thread_guard) = self.blf_stream_thread.lock() {
            *thread_guard = Some(handle);
        }
        Ok(())
    }

    pub fn stop_blf_streaming(&self) {
        self.is_streaming_to_disk.store(false, Ordering::Relaxed);
        if let Ok(mut sender_guard) = self.blf_stream_sender.lock() {
            sender_guard.take();
        }
        if let Ok(mut thread_guard) = self.blf_stream_thread.lock() {
            if let Some(handle) = thread_guard.take() {
                let _ = handle.join();
            }
        }
    }

    pub fn set_max_trace_frames(&self, max_frames: usize) {
        if let Ok(mut trace) = self.trace_frames.lock() {
            trace.set_capacity(max_frames);
        }
        self.notify_view_data_changed();
    }

    pub fn max_trace_frames(&self) -> usize {
        self.trace_frames
            .lock()
            .map(|trace| trace.capacity())
            .unwrap_or(crate::filter::DEFAULT_MAX_TRACE_FRAMES)
    }

    pub fn push_console_log(&self, entry: ConsoleLogEntry) {
        if let Ok(mut logs) = self.console_logs.lock() {
            if logs.len() >= 5_000 {
                logs.remove(0);
            }
            logs.push(entry);
        }
        // Wake the UI so script errors and print() output show up immediately.
        self.notify_view_data_changed();
    }

    pub fn clear_console_logs(&self) {
        if let Ok(mut logs) = self.console_logs.lock() {
            logs.clear();
        }
    }

    pub fn replace_trace_frames(&self, frames: Vec<TraceFrame>) {
        if let Ok(mut trace) = self.trace_frames.lock() {
            trace.replace(frames);
        }
        self.notify_view_data_changed();
    }

    pub fn subscribe_script_messages(
        &self,
        sender: SyncSender<CanMessage>,
    ) -> Result<(u64, Arc<AtomicU64>), String> {
        let id = self
            .next_script_message_subscriber_id
            .fetch_add(1, Ordering::Relaxed);
        let dropped_frames = Arc::new(AtomicU64::new(0));
        let mut subscribers = self
            .script_message_subscribers
            .lock()
            .map_err(|_| "Script message subscriber lock is poisoned".to_string())?;
        subscribers.push(ScriptMessageSubscriber {
            id,
            sender,
            dropped_frames: Arc::clone(&dropped_frames),
        });
        Ok((id, dropped_frames))
    }

    pub fn subscribe_script_env_vars(&self, sender: Sender<String>) -> Result<u64, String> {
        let id = self
            .next_script_env_var_subscriber_id
            .fetch_add(1, Ordering::Relaxed);
        let mut subscribers = self
            .script_env_var_subscribers
            .lock()
            .map_err(|_| "Script Env Var subscriber lock is poisoned".to_string())?;
        subscribers.push(ScriptEnvVarSubscriber { id, sender });
        Ok(id)
    }

    pub fn unsubscribe_script_env_vars(&self, id: u64) -> Result<(), String> {
        let mut subscribers = self
            .script_env_var_subscribers
            .lock()
            .map_err(|_| "Script Env Var subscriber lock is poisoned".to_string())?;
        subscribers.retain(|subscriber| subscriber.id != id);
        Ok(())
    }

    pub fn unsubscribe_script_messages(&self, id: u64) -> Result<(), String> {
        let mut subscribers = self
            .script_message_subscribers
            .lock()
            .map_err(|_| "Script message subscriber lock is poisoned".to_string())?;
        subscribers.retain(|subscriber| subscriber.id != id);
        Ok(())
    }

    pub fn publish_script_message(&self, message: CanMessage) -> Result<(), String> {
        let mut subscribers = self
            .script_message_subscribers
            .lock()
            .map_err(|_| "Script message subscriber lock is poisoned".to_string())?;
        subscribers.retain_mut(
            |subscriber| match subscriber.sender.try_send(message.clone()) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) => {
                    subscriber.dropped_frames.fetch_add(1, Ordering::Relaxed);
                    true
                }
                Err(TrySendError::Disconnected(_)) => false,
            },
        );
        Ok(())
    }

    /// Number of currently armed fault rules (launcher badge / master bar).
    pub fn fault_active_count(&self) -> usize {
        self.faults
            .lock()
            .map(|guard| guard.active_count())
            .unwrap_or(0)
    }

    /// Applies the armed fault rules to an outbound CAN frame right before it
    /// is handed to `PCANBasic` / the virtual bus.
    ///
    /// `open_channels` reports which channels are currently initialized in CAN
    /// mode (`[Ch A, Ch B]`). A `DualChannelBitCollision` rule whose disturb
    /// channel is unavailable (disabled, LIN mode or listen-only) is disarmed
    /// with a clear `[FAULT]` console warning instead of failing silently.
    pub fn apply_outbound_faults(
        &self,
        frame: &mut OutboundCanFrame,
        open_channels: [bool; 2],
    ) -> FaultAction {
        let now = crate::tx_generator::fault::now_ms();
        let mut logs: Vec<ConsoleLogEntry> = Vec::new();
        let mut store = match self.faults.lock() {
            Ok(guard) => guard,
            Err(_) => {
                self.set_error(Some("Fault rule store lock is poisoned".to_string()));
                return FaultAction::PassUnmodified;
            }
        };
        if !store.master_enabled || store.active_count() == 0 {
            return FaultAction::PassUnmodified;
        }

        // Safety guard: never trigger a physical collision on a channel that
        // is not initialized in CAN mode.
        for rule in store.rules.iter_mut() {
            if !rule.enabled || !rule.matches(frame) {
                continue;
            }
            if let FaultKind::DualChannelBitCollision { disturb_channel } = rule.kind {
                let available = (1..=2).contains(&disturb_channel)
                    && open_channels[(disturb_channel - 1) as usize];
                if !available {
                    rule.disarm();
                    logs.push(ConsoleLogEntry {
                        timestamp_sec: self.elapsed_sec(),
                        kind: ConsoleLogKind::FaultInjection,
                        source: format!("[FAULT] Ch {}", channel_label(rule.channel)),
                        message: format!(
                            "Rule '{}' auto-disarmed: disturb Channel {} is not initialized in CAN mode (disabled / LIN / listen-only). Dual-channel bit collision skipped.",
                            rule.name,
                            channel_label(disturb_channel)
                        ),
                    });
                }
            }
        }

        let original_hex = format_hex_bytes(&frame.data);
        let before: Vec<(u64, u64, bool)> = store
            .rules
            .iter()
            .map(|rule| (rule.id, rule.injected_count, rule.enabled))
            .collect();
        let action = store.apply(frame, now);

        for rule in store.rules.iter() {
            let Some((_, previous_count, was_enabled)) =
                before.iter().find(|(id, _, _)| *id == rule.id).copied()
            else {
                continue;
            };
            if rule.injected_count <= previous_count {
                continue;
            }
            if previous_count == 0 {
                logs.push(ConsoleLogEntry {
                    timestamp_sec: self.elapsed_sec(),
                    kind: ConsoleLogKind::FaultInjection,
                    source: format!("[FAULT] Ch {}", channel_label(rule.channel)),
                    message: format!(
                        "{} · {} · {} | payload {} -> {}",
                        rule.name,
                        rule.target_label(),
                        rule.kind.describe(),
                        original_hex,
                        format_hex_bytes(&frame.data)
                    ),
                });
            }
            if was_enabled && !rule.enabled {
                logs.push(ConsoleLogEntry {
                    timestamp_sec: self.elapsed_sec(),
                    kind: ConsoleLogKind::FaultInjection,
                    source: format!("[FAULT] Ch {}", channel_label(rule.channel)),
                    message: format!(
                        "Rule '{}' auto-disarmed after {} injected frame(s).",
                        rule.name, rule.injected_count
                    ),
                });
            }
        }
        drop(store);

        for entry in logs {
            self.push_console_log(entry);
        }
        action
    }

    /// Evaluates the fault pipeline for one Interactive Generator outbound
    /// frame and returns the frames that must actually be transmitted.
    pub fn plan_outbound_tx(
        &self,
        mut frame: OutboundCanFrame,
        open_channels: [bool; 2],
    ) -> OutboundTxPlan {
        let action = self.apply_outbound_faults(&mut frame, open_channels);
        let fault_tagged = action.is_injected();
        match action {
            FaultAction::PassUnmodified | FaultAction::SendMutated => OutboundTxPlan {
                frames: vec![frame],
                fault_tagged,
            },
            FaultAction::Drop => OutboundTxPlan {
                frames: Vec::new(),
                fault_tagged,
            },
            FaultAction::SendWithCollision { collision_frame } => {
                let mut frames = vec![frame];
                let disturb = collision_frame.channel;
                if (1..=2).contains(&disturb) && open_channels[(disturb - 1) as usize] {
                    frames.push(collision_frame);
                }
                OutboundTxPlan {
                    frames,
                    fault_tagged,
                }
            }
        }
    }

    pub fn elapsed_sec(&self) -> f64 {
        self.measurement_start
            .lock()
            .ok()
            .and_then(|g| g.map(|t| t.elapsed().as_secs_f64()))
            .unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_resets_enabled_env_vars_and_notifies_only_changed_values() {
        let stats = SharedStats::default();
        let (sender, receiver) = std::sync::mpsc::channel();
        stats.subscribe_script_env_vars(sender).unwrap();
        let mut reset = crate::panel::EnvVar::new(crate::panel::EnvVarType::Int(1));
        reset.value = crate::panel::EnvVarType::Int(3);
        let mut retained = crate::panel::EnvVar::new(crate::panel::EnvVarType::Int(4));
        retained.value = crate::panel::EnvVarType::Int(8);
        retained.reset_on_restart = false;
        let mut unchanged = crate::panel::EnvVar::new(crate::panel::EnvVarType::Bool(true));
        unchanged.value = crate::panel::EnvVarType::Bool(true);
        {
            let mut env_vars = stats.env_vars.lock().unwrap();
            env_vars.insert("reset".to_string(), reset);
            env_vars.insert("retained".to_string(), retained);
            env_vars.insert("unchanged".to_string(), unchanged);
        }

        stats.reset_env_vars_on_restart();

        let env_vars = stats.env_vars.lock().unwrap();
        assert_eq!(env_vars["reset"].value, crate::panel::EnvVarType::Int(1));
        assert_eq!(env_vars["retained"].value, crate::panel::EnvVarType::Int(8));
        assert_eq!(receiver.try_recv().unwrap(), "reset");
        assert!(receiver.try_recv().is_err());
    }

    fn sample_service(request_hex: &str) -> UdsServiceEntry {
        UdsServiceEntry {
            category: "Session".to_string(),
            name: "TestSvc".to_string(),
            request_hex: request_hex.to_string(),
            description: String::new(),
            status: None,
            is_custom: false,
        }
    }

    #[test]
    fn diagnostics_cdd_state_is_independent_per_channel() {
        let mut diag = DiagnosticsState::default();
        diag.cdd_file_name = Some("engine.cdd".to_string());
        diag.req_id = 0x700;
        diag.services.push(sample_service("22 F1 90"));

        diag.channel = 2;
        assert_eq!(diag.cdd_file_name, None);
        assert_eq!(diag.req_id, 0x7E0);
        assert!(diag.services.is_empty());
        assert_eq!(diag.transport.channel, 2);

        diag.cdd_file_name = Some("body.cdd".to_string());
        diag.req_id = 0x710;
        diag.channel = 1;
        assert_eq!(diag.cdd_file_name.as_deref(), Some("engine.cdd"));
        assert_eq!(diag.req_id, 0x700);
        assert_eq!(diag.services.len(), 1);
        assert!(diag.channel_state(3).is_none());
    }

    #[test]
    fn clearing_loaded_cdd_preserves_channel_custom_services() {
        let mut channel = ChannelDiagnosticsState::new(2);
        channel.cdd_file_name = Some("body.cdd".to_string());
        channel.cdd_file_path = Some(PathBuf::from("/tmp/body.cdd"));
        channel.services = vec![sample_service("22 F1 90"), {
            let mut custom = sample_service("2E F1 90");
            custom.is_custom = true;
            custom
        }];
        channel.search_query = "read".to_string();
        channel.is_fd = false;

        channel.clear_loaded_cdd();

        assert_eq!(channel.cdd_file_name, None);
        assert_eq!(channel.cdd_file_path, None);
        assert_eq!(channel.services.len(), 1);
        assert!(channel.services[0].is_custom);
        assert!(channel.search_query.is_empty());
        assert_eq!(channel.transport.channel, 2);
        assert!(!channel.transport.use_can_fd);
    }

    #[test]
    fn outgoing_request_target_uses_selected_addressing_mode() {
        let mut channel = ChannelDiagnosticsState::new(1);
        assert_eq!(channel.outgoing_request_target(), (0x7E0, false));

        channel.functional_req_id_input = "0x7DF".to_string();
        channel.sync_ids_from_inputs();
        channel.uds_addressing = UdsAddressing::Functional;
        assert_eq!(channel.outgoing_request_target(), (0x7DF, false));

        channel.functional_req_id_input = "0x18DB33F1".to_string();
        channel.sync_ids_from_inputs();
        assert_eq!(channel.outgoing_request_target(), (0x18DB33F1, true));
    }

    #[test]
    fn normalizes_prefixed_hex_request_bytes() {
        assert_eq!(
            normalize_hex_bytes_input("0x11 22 0x33"),
            Some("11 22 33".to_string())
        );
        assert_eq!(
            normalize_hex_bytes_input("0Xf, 0x01; a"),
            Some("0F 01 0A".to_string())
        );
        assert_eq!(normalize_hex_bytes_input("0x11 0x"), None);
        assert_eq!(normalize_hex_bytes_input("0x111"), None);
    }

    #[test]
    fn classify_positive_sid_plus_40() {
        assert_eq!(
            classify_uds_response(&[0x62, 0xF1, 0x90, 0x01], Some(0x22)),
            UdsResponseKind::Positive
        );
        assert_eq!(
            classify_uds_response(&[0x50, 0x01], Some(0x10)),
            UdsResponseKind::Positive
        );
        assert_eq!(
            classify_uds_response(&[0x50, 0x01], Some(0x22)),
            UdsResponseKind::Unexpected
        );
    }

    #[test]
    fn classify_negative_except_nrc78() {
        assert_eq!(
            classify_uds_response(&[0x7F, 0x22, 0x78], Some(0x22)),
            UdsResponseKind::PendingNrc78
        );
        assert_eq!(
            classify_uds_response(&[0x7F, 0x22, 0x31], Some(0x22)),
            UdsResponseKind::Negative
        );
    }

    #[test]
    fn nrc78_keeps_pending_until_final_positive_or_negative() {
        let mut diag = DiagnosticsState::default();
        diag.services.push(sample_service("22 F1 90"));

        diag.mark_request_sent(0x22, Some(0));
        assert_eq!(diag.last_feedback, Some(UdsFeedbackStatus::Pending));
        assert_eq!(diag.services[0].status, Some(UdsFeedbackStatus::Pending));

        // NRC 0x78 must NOT turn status Negative (red); it stays Pending
        diag.record_response_feedback(&[0x7F, 0x22, 0x78]);
        assert_eq!(diag.last_feedback, Some(UdsFeedbackStatus::Pending));
        assert_eq!(diag.services[0].status, Some(UdsFeedbackStatus::Pending));

        // Positive response (0x22 + 0x40 = 0x62) turns status Positive (green)
        diag.record_response_feedback(&[0x62, 0xF1, 0x90, 0xAA]);
        assert_eq!(diag.last_feedback, Some(UdsFeedbackStatus::Positive));
        assert_eq!(diag.services[0].status, Some(UdsFeedbackStatus::Positive));

        // New request receiving NRC != 0x78 turns status Negative (red)
        diag.mark_request_sent(0x22, Some(0));
        diag.record_response_feedback(&[0x7F, 0x22, 0x31]);
        assert_eq!(diag.last_feedback, Some(UdsFeedbackStatus::Negative));
        assert_eq!(diag.services[0].status, Some(UdsFeedbackStatus::Negative));
    }

    #[test]
    fn custom_dataset_add_remove_and_hex_parsing() {
        let parsed = parse_hex_bytes("0x2E, 0XF1, 90\n31 32 33 34 35 36 37 38");
        assert_eq!(
            parsed,
            vec![0x2E, 0xF1, 0x90, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38]
        );

        let mut diag = DiagnosticsState::default();
        let idx = diag.add_custom_service("Custom", "Write VIN", &parsed);
        assert_eq!(idx, 0);
        assert!(diag.services[0].is_custom);
        assert_eq!(diag.services[0].name, "Write VIN");
        assert_eq!(diag.custom_pdu_input, "2E F1 90 31 32 33 34 35 36 37 38");

        diag.remove_custom_service(0);
        assert!(diag.services.is_empty());
    }

    #[test]
    fn custom_datasets_appear_after_cdd_categories() {
        let mut diag = DiagnosticsState::default();
        diag.services.push(UdsServiceEntry {
            category: "ReadDataByIdentifier".to_string(),
            name: "Read DID".to_string(),
            request_hex: "22 F1 90".to_string(),
            description: String::new(),
            status: None,
            is_custom: false,
        });
        diag.services.push(UdsServiceEntry {
            category: "DiagnosticSessionControl".to_string(),
            name: "Default Session".to_string(),
            request_hex: "10 01".to_string(),
            description: String::new(),
            status: None,
            is_custom: false,
        });
        diag.add_custom_service("Custom", "Alpha Custom", &[0x2E, 0xF1, 0x90]);

        let categories: Vec<String> = diag
            .grouped_services()
            .into_iter()
            .map(|(cat, _)| cat)
            .collect();
        assert_eq!(
            categories,
            vec![
                "DiagnosticSessionControl".to_string(),
                "ReadDataByIdentifier".to_string(),
                "Custom".to_string(),
            ]
        );
    }

    #[test]
    fn view_dirty_flag_coalesces_and_is_cleared_by_ui_loop() {
        let stats = SharedStats::default();
        assert!(!stats.clear_view_dirty());
        stats.notify_view_data_changed();
        assert!(stats.view_dirty.load(Ordering::Acquire));
        // Second notification while still dirty does not reset state.
        stats.notify_view_data_changed();
        assert!(stats.clear_view_dirty());
        assert!(!stats.view_dirty.load(Ordering::Acquire));
        assert!(!stats.clear_view_dirty());
    }

    #[test]
    fn trace_clear_and_capacity_changes_notify_views() {
        let stats = SharedStats::default();
        stats.push_trace(crate::filter::TraceFrame::new_frame(
            1.0,
            1,
            0x123,
            false,
            true,
            vec![1],
        ));
        stats.clear_view_dirty();

        stats.reset_counters();
        assert!(stats.clear_view_dirty());
        assert!(stats.trace_frames.lock().unwrap().is_empty());

        stats.clear_view_dirty();
        stats.set_max_trace_frames(1);
        assert!(stats.clear_view_dirty());
    }

    #[test]
    fn push_trace_updates_bound_panel_values_and_marks_views_dirty() {
        const DBC: &str = r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 291 TestMessage: 8 Node
 SG_ Speed : 0|8@1+ (0.5,0) [0|255] "km/h" Node
"#;
        let stats = SharedStats::default();
        *stats.dbc_can1.lock().unwrap() = DbcDatabase::from_text(DBC).unwrap();
        stats
            .panel_runtime
            .bind_dbc_signal(crate::panel::ChannelId(1), 291, "Speed".to_string());
        let revision_before = stats.panel_runtime.revision();
        stats.clear_view_dirty();

        // Unbound message: panel revision unchanged, but view dirty is set
        // because the trace gained a frame.
        stats.push_trace(crate::filter::TraceFrame::new_frame(
            1.0,
            1,
            123,
            false,
            true,
            vec![0],
        ));
        assert_eq!(stats.panel_runtime.revision(), revision_before);
        assert!(stats.clear_view_dirty());

        // Bound message: panel cache updates through the ingest cheap path.
        stats.push_trace(crate::filter::TraceFrame::new_frame(
            2.0,
            1,
            291,
            false,
            true,
            vec![0x41],
        ));
        assert_eq!(stats.panel_runtime.revision(), revision_before + 1);
        assert_eq!(
            stats.panel_runtime.read_binding_value(
                &crate::panel::DataBinding::DbcSignal {
                    channel: crate::panel::ChannelId(1),
                    message_id: 291,
                    signal_name: "Speed".to_string(),
                },
                &std::collections::HashMap::new(),
            ),
            Some(32.5)
        );
        assert!(stats.clear_view_dirty());

        // Replacing/clearing trace content also wakes views.
        stats.replace_trace_frames(Vec::new());
        assert!(stats.clear_view_dirty());
    }

    #[test]
    fn push_trace_can_error_logs_tx_err_and_rx_err_to_console() {
        use crate::filter::CanErrorDetail;

        let stats = SharedStats::default();
        stats.push_trace(TraceFrame::new_error(
            1.25,
            1,
            true,
            CanErrorDetail {
                ecc: "0x01".to_string(),
                code: "Bit Error".to_string(),
                position: "Data".to_string(),
                related_id: None,
                related_dlc: None,
                related_data: None,
            },
        ));
        stats.push_trace(TraceFrame::new_error(
            2.5,
            2,
            false,
            CanErrorDetail {
                ecc: "0x02".to_string(),
                code: "Stuff Error".to_string(),
                position: "Arbitration".to_string(),
                related_id: None,
                related_dlc: None,
                related_data: None,
            },
        ));

        let logs = stats.console_logs.lock().unwrap();
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].kind, ConsoleLogKind::CanRxErr);
        assert_eq!(logs[0].source, "CAN 1 (RxErr)");
        assert!(logs[0].message.contains("Bit Error"));
        assert_eq!(logs[1].kind, ConsoleLogKind::CanTxErr);
        assert_eq!(logs[1].source, "CAN 2 (TxErr)");
        assert!(logs[1].message.contains("Stuff Error"));
    }

    #[test]
    fn diag_tab_defaults_to_console() {
        assert_eq!(DiagTab::default(), DiagTab::Console);
    }

    #[test]
    fn dtc_state_default_filter_mask_is_all() {
        let channel = ChannelDiagnosticsState::new(1);
        assert_eq!(channel.dtc_state.filter_mask, 0xFF);
        assert!(channel.dtc_state.dtcs.is_empty());
        assert!(channel.dtc_state.selected_dtc.is_none());
    }

    #[test]
    fn dtc_state_applies_and_clears_cdd_entries() {
        let mut channel = ChannelDiagnosticsState::new(1);
        channel.dtc_state.cdd_dtc_entries.insert(
            0x012313,
            CddDtcEntry {
                dtc_number: 0x012313,
                display_code: Some("P0123-13".to_string()),
                description: "Oxygen sensor circuit open".to_string(),
                snapshot_dids: vec![0xF190],
            },
        );
        assert_eq!(
            channel
                .dtc_state
                .cdd_dtc_entries
                .get(&0x012313)
                .unwrap()
                .description,
            "Oxygen sensor circuit open"
        );
        channel.dtc_state.cdd_dtc_entries.clear();
        assert!(channel.dtc_state.cdd_dtc_entries.is_empty());
    }

    #[test]
    fn fault_pipeline_tags_mutations_logs_first_hit_and_auto_disarms() {
        let stats = SharedStats::default();
        {
            let mut store = stats.faults.lock().unwrap();
            let id = store.allocate_id();
            let mut rule = crate::tx_generator::fault::FaultRule::new(
                id,
                "CRC invert",
                1,
                0x123,
                false,
                FaultKind::CorruptCrc {
                    byte_index: 7,
                    xor_mask: 0xFF,
                },
                crate::tx_generator::fault::InjectionDuration::shot(2),
            );
            rule.arm();
            store.rules.push(rule);
        }

        let clean = OutboundCanFrame::new(1, 0x123, false, false, vec![0u8; 8]);
        let first = stats.plan_outbound_tx(clean.clone(), [true, true]);
        assert!(first.fault_tagged);
        assert_eq!(first.frames.len(), 1);
        assert_eq!(first.frames[0].data[7], 0xFF);
        let second = stats.plan_outbound_tx(clean.clone(), [true, true]);
        assert!(second.fault_tagged);
        assert_eq!(second.frames[0].data[7], 0xFF);
        // Burst exhausted: rule auto-disarmed, third frame passes clean.
        let third = stats.plan_outbound_tx(clean, [true, true]);
        assert!(!third.fault_tagged);
        assert_eq!(third.frames[0].data[7], 0x00);

        {
            let store = stats.faults.lock().unwrap();
            assert_eq!(store.total_injected, 2);
            assert_eq!(store.rules[0].injected_count, 2);
            assert!(!store.rules[0].enabled);
        }
        let logs = stats.console_logs.lock().unwrap();
        assert!(logs
            .iter()
            .any(|entry| entry.kind == ConsoleLogKind::FaultInjection
                && entry.source.starts_with("[FAULT]")));
        assert!(logs
            .iter()
            .any(|entry| entry.kind == ConsoleLogKind::FaultInjection
                && entry.message.contains("auto-disarmed")));
    }

    #[test]
    fn collision_rule_is_disarmed_when_disturb_channel_is_not_initialized() {
        let stats = SharedStats::default();
        {
            let mut store = stats.faults.lock().unwrap();
            let id = store.allocate_id();
            let mut rule = crate::tx_generator::fault::FaultRule::new(
                id,
                "Bit collision",
                1,
                0x321,
                false,
                FaultKind::DualChannelBitCollision { disturb_channel: 2 },
                crate::tx_generator::fault::InjectionDuration::Continuous,
            );
            rule.arm();
            store.rules.push(rule);
        }

        // Channel B is not initialized in CAN mode (disabled / LIN / listen-only).
        let frame = OutboundCanFrame::new(1, 0x321, false, false, vec![0xAA, 0x55]);
        let plan = stats.plan_outbound_tx(frame, [true, false]);
        assert!(!plan.fault_tagged);
        assert_eq!(plan.frames.len(), 1);
        assert_eq!(plan.frames[0].data, vec![0xAA, 0x55]);
        {
            let store = stats.faults.lock().unwrap();
            assert!(!store.rules[0].enabled, "rule must be disarmed by guard");
            assert_eq!(store.total_injected, 0);
        }
        {
            let logs = stats.console_logs.lock().unwrap();
            assert!(logs
                .iter()
                .any(|entry| entry.kind == ConsoleLogKind::FaultInjection
                    && entry.message.contains("auto-disarmed")
                    && entry.message.contains("listen-only")));
        }

        // Re-arm with both channels open: valid frame on Ch A + inverted copy on Ch B.
        stats.faults.lock().unwrap().rules[0].arm();
        let frame = OutboundCanFrame::new(1, 0x321, false, false, vec![0xAA, 0x55]);
        let plan = stats.plan_outbound_tx(frame, [true, true]);
        assert!(plan.fault_tagged);
        assert_eq!(plan.frames.len(), 2);
        assert_eq!(plan.frames[0].channel, 1);
        assert_eq!(plan.frames[0].data, vec![0xAA, 0x55]);
        assert_eq!(plan.frames[1].channel, 2);
        assert_eq!(plan.frames[1].data, vec![0x55, 0xAA]);
    }
}
