use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex,
};
use std::time::Instant;

use crate::filter::TraceFrame;
use crate::tx_generator::ChannelTxList;

pub enum WorkerCommand {
    StartMeasurement {
        can1_enabled: bool,
        can2_enabled: bool,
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
        data: Vec<u8>,
    },
    SendUdsRequest {
        channel: u8,
        req_id: u32,
        is_extended: bool,
        is_fd: bool,
        pdu: Vec<u8>,
        transport: crate::cdd::CddTransportConfig,
    },

}

#[derive(Clone, Debug)]
pub struct UdsServiceEntry {
    pub category: String,
    pub name: String,
    pub request_hex: String,
    pub description: String,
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
pub struct DiagnosticsState {
    pub show_window: bool,
    pub cdd_file_name: Option<String>,
    pub cdd_file_path: Option<PathBuf>,
    pub channel: u8,
    pub req_id_input: String,
    pub resp_id_input: String,
    pub req_id: u32,
    pub resp_id: u32,
    pub is_extended: bool,
    pub is_fd: bool,
    pub search_query: String,
    pub selected_idx: usize,
    pub custom_pdu_input: String,
    pub services: Vec<UdsServiceEntry>,
    pub log: Vec<UdsLogEntry>,
    pub transport: crate::cdd::CddTransportConfig
}

impl Default for DiagnosticsState {
    fn default() -> Self {
        let defaults = default_uds_services();
        let initial_pdu = defaults
        .first()
        .map(|s| s.request_hex.clone())
        .unwrap_or_else(|| "10 01".to_string());

        Self {
            show_window: false,
            cdd_file_name: None,
            cdd_file_path: None,
            channel: 1,
            req_id_input: "0x7E0".to_string(),
            resp_id_input: "0x7E8".to_string(),
            req_id: 0x7E0,
            resp_id: 0x7E8,
            is_extended: false,
            is_fd: true,
            search_query: String::new(),
            selected_idx: 0,
            custom_pdu_input: initial_pdu,
            services: defaults,
            log: Vec::new(),
            transport: crate::cdd::CddTransportConfig::default(),
        }

    }
}

impl DiagnosticsState {
    pub fn sync_ids_from_inputs(&mut self) {
        if let Some(id) = parse_hex_id(&self.req_id_input) {
            self.req_id = id;
        }
        if let Some(id) = parse_hex_id(&self.resp_id_input) {
            self.resp_id = id;
        }
        self.is_extended = self.req_id > 0x7FF || self.resp_id > 0x7FF;
    }

    pub fn push_log(&mut self, entry: UdsLogEntry) {
        if self.log.len() >= 1_000 {
            self.log.remove(0);
        }
        self.log.push(entry);
    }

    pub fn grouped_services(&self) -> BTreeMap<String, Vec<(usize, &UdsServiceEntry)>> {
        let query = self.search_query.trim().to_ascii_lowercase();
        let mut map: BTreeMap<String, Vec<(usize, &UdsServiceEntry)>> = BTreeMap::new();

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
            map.entry(svc.category.clone())
            .or_default()
            .push((idx, svc));
        }
        map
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
    raw.split_whitespace()
    .filter_map(|tok| u8::from_str_radix(tok, 16).ok())
    .collect()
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

    let base_sid = if is_request { sid } else { sid.saturating_sub(0x40) };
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

fn default_uds_services() -> Vec<UdsServiceEntry> {
    vec![
    UdsServiceEntry {
        category: "0x10 Diagnostic Session Control".to_string(),
        name: "Default Session (01)".to_string(),
        request_hex: "10 01".to_string(),
        description: "Switch ECU into Default Diagnostic Session".to_string(),
    },
    UdsServiceEntry {
        category: "0x10 Diagnostic Session Control".to_string(),
        name: "Programming Session (02)".to_string(),
        request_hex: "10 02".to_string(),
        description: "Switch ECU into Bootloader / Programming Session".to_string(),
    },
    UdsServiceEntry {
        category: "0x10 Diagnostic Session Control".to_string(),
        name: "Extended Diagnostic Session (03)".to_string(),
        request_hex: "10 03".to_string(),
        description: "Unlock extended diagnostic services".to_string(),
    },
    UdsServiceEntry {
        category: "0x11 ECU Reset".to_string(),
        name: "Hard Reset (01)".to_string(),
        request_hex: "11 01".to_string(),
        description: "Trigger ECU power-on reset".to_string(),
    },
    UdsServiceEntry {
        category: "0x11 ECU Reset".to_string(),
        name: "Soft Reset (03)".to_string(),
        request_hex: "11 03".to_string(),
        description: "Trigger ECU application software reset".to_string(),
    },
    UdsServiceEntry {
        category: "0x22 Read Data By Identifier".to_string(),
        name: "VIN — Vehicle Identification Number (F190)".to_string(),
        request_hex: "22 F1 90".to_string(),
        description: "Read 17-byte ASCII Vehicle Identification Number".to_string(),
    },
    UdsServiceEntry {
        category: "0x22 Read Data By Identifier".to_string(),
        name: "Active Diagnostic Session (F186)".to_string(),
        request_hex: "22 F1 86".to_string(),
        description: "Read currently active UDS session state".to_string(),
    },
    UdsServiceEntry {
        category: "0x22 Read Data By Identifier".to_string(),
        name: "ECU Software Version (F189)".to_string(),
        request_hex: "22 F1 89".to_string(),
        description: "Read application firmware version string".to_string(),
    },
    UdsServiceEntry {
        category: "0x19 / 0x14 Fault Memory (DTC)".to_string(),
        name: "Report Number of DTCs by Status Mask (19 01 FF)".to_string(),
        request_hex: "19 01 FF".to_string(),
        description: "Read count of stored DTCs matching status mask 0xFF".to_string(),
    },
    UdsServiceEntry {
        category: "0x19 / 0x14 Fault Memory (DTC)".to_string(),
        name: "Report DTC by Status Mask (19 02 FF)".to_string(),
        request_hex: "19 02 FF".to_string(),
        description: "Read all stored DTC codes and status bytes".to_string(),
    },
    UdsServiceEntry {
        category: "0x19 / 0x14 Fault Memory (DTC)".to_string(),
        name: "Clear All Diagnostic Information (14 FF FF FF)".to_string(),
        request_hex: "14 FF FF FF".to_string(),
        description: "Erase all stored DTCs in ECU fault memory".to_string(),
    },
    UdsServiceEntry {
        category: "0x3E Tester Present".to_string(),
        name: "Tester Present (3E 00)".to_string(),
        request_hex: "3E 00".to_string(),
        description: "Keep non-default diagnostic session alive".to_string(),
    },
    ]
}

#[derive(Default)]
pub struct SharedStats {
    pub is_running: AtomicBool,
    pub can1_rx: AtomicU64,
    pub can1_tx: AtomicU64,
    pub can2_rx: AtomicU64,
    pub can2_tx: AtomicU64,
    pub last_error: Mutex<Option<String>>,
    pub trace_frames: Mutex<Vec<TraceFrame>>,
    pub measurement_start: Mutex<Option<Instant>>,
    pub tx_list: Mutex<ChannelTxList>,
    pub diagnostics: Mutex<DiagnosticsState>,
}

impl SharedStats {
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
    }
    pub fn set_error(&self, msg: Option<String>) {
        if let Ok(mut err) = self.last_error.lock() {
            *err = msg;
        }
    }
    pub fn push_trace(&self, frame: TraceFrame) {
        if let Ok(mut trace) = self.trace_frames.lock() {
            if trace.len() >= 50_000 {
                trace.remove(0);
            }
            trace.push(frame);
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