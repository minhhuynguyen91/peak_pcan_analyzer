//! CANdelaStudio Lite test-queue data models and the asynchronous UDS runner.
//!
//! The runner never talks to the CAN controller directly: every request is
//! dispatched through the existing worker command channel
//! (`send_uds_payload_with_transport`) and every response is reassembled with
//! the existing ISO-TP implementation. Results are published to a shared
//! [`TestRunHandle`] so the egui UI can render live pass/fail badges.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::cdd::CddTransportConfig;
use crate::isotp::{receive_uds_payload_pending, send_uds_payload_with_transport};
use crate::state::{CanMessage, SharedStats, UdsAddressing};
use crate::uds_security::{KeyGenRequest, SeedKeyProvider};

/// Standard ISO 14229-2 negative response codes (NRC).
pub fn nrc_description(nrc: u8) -> &'static str {
    match nrc {
        0x00 => "PositiveResponse",
        0x10 => "GeneralReject",
        0x11 => "ServiceNotSupported",
        0x12 => "SubFunctionNotSupported",
        0x13 => "IncorrectMessageLengthOrInvalidFormat",
        0x14 => "RepeatedRequest",
        0x15 => "RequestOutOfRange",
        0x16 => "RequestAlreadyExecuted",
        0x17 => "RequestSequenceError",
        0x18 => "NoResponseFromSensor",
        0x19 => "TemporaryFailure",
        0x20 => "NormalNormalitySubsystem",
        0x21 => "ServiceNotSupportedInActiveSession",
        0x22 => "ConditionsNotCorrect",
        0x23 => "RequestDelayed",
        0x24 => "RequestSequenceError",
        0x25 => "NoResources",
        0x26 => "PowerScreenOff",
        0x27 => "UnspecifiedError",
        0x28 => "UnreachableService",
        0x30 => "SecurityAccessDenied",
        0x31 => "RequestOutOfRange",
        0x32 => "SecurityRankNotGranted",
        0x33 => "SecurityAccessDenied",
        0x34 => "AuthenticationChallenge",
        0x35 => "InvalidKey",
        0x36 => "ExceedNumberOfAttempts",
        0x37 => "RequiredTimeDelayNotExpired",
        0x38 => "AuthenticationKeyCounterOutOfRange",
        0x39 => "AuthenticationChallengeNotAvailable",
        0x3A => "AuthenticationFailed",
        0x3B => "AuthenticationSubmissionRejected",
        0x70 => "SoftwareVersionNotIdentified",
        0x72 => "GeneralProgrammingFailure",
        0x73 => "WrongProgrammingMode",
        0x74 => "BlankMemories",
        0x75 => "EepromEraseFailure",
        0x76 => "EepromWriteFailure",
        0x77 => "EepromVerificationFailure",
        0x78 => "ResponsePending",
        0x79 => "RequestCorrectlyReceived-ResponsePendingError",
        0x7A => "RequestCorrectlyReceived-ResponsePending",
        0x7B => "SoftwareNotDownloaded",
        0x7C => "SoftwareTargetAddressOutOfRange",
        0x7D => "SoftwareInitializationFailed",
        0x7E => "SubFunctionNotSupportedInActiveSession",
        0x7F => "ServiceNotSupportedInActiveSession",
        0x80 => "ProgrammingFailed",
        0x81 => "ProgrammingVerificationFailed",
        0x82 => "ProgrammingTransferFailed",
        0x83 => "ProgrammingRequestOutOfRange",
        0x98 => "WrongDlc",
        _ => "ManufacturerSpecific",
    }
}

pub fn uds_service_name(sid: u8) -> &'static str {
    match sid {
        0x10 => "DiagnosticSessionControl",
        0x11 => "ECUReset",
        0x14 => "ClearDiagnosticInformation",
        0x19 => "ReadDTCInformation",
        0x1A => "ReadDTCInformationByDTCNumber",
        0x22 => "ReadDataByIdentifier",
        0x23 => "ReadMemoryByAddress",
        0x27 => "SecurityAccess",
        0x28 => "CommControl",
        0x2E => "WriteDataByIdentifier",
        0x2F => "InputOutputControlByIdentifier",
        0x31 => "RoutineControl",
        0x34 => "TransferData",
        0x35 => "RequestTransferKeys",
        0x36 => "RequestDownload",
        0x37 => "RequestUpload",
        0x38 => "TransferData",
        0x3D => "TimeSynchronization",
        0x3E => "TesterPresent",
        0x85 => "DTCSetting",
        _ => "UDS Service",
    }
}

pub fn hex_pdu(pdu: &[u8]) -> String {
    pdu.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A single selected UDS service/sub-function in the test queue.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UdsTestStep {
    pub id: u64,
    pub enabled: bool,
    pub service_name: String,
    pub sid: u8,
    pub sub_id: Option<u8>,
    pub did_or_routine: Option<u16>,
    pub payload_hex: String,
    pub expected_positive: bool,
    /// When `false`, an NRC response is considered successful if it equals
    /// `expected_nrc` (or any NRC when that is `None`).
    #[serde(default)]
    pub expected_nrc: Option<u8>,
}

impl UdsTestStep {
    pub fn new(
        service_name: impl Into<String>,
        sid: u8,
        sub_id: Option<u8>,
        did_or_routine: Option<u16>,
        payload_hex: impl Into<String>,
        expected_positive: bool,
    ) -> Self {
        Self {
            id: 0,
            enabled: true,
            service_name: service_name.into(),
            sid,
            sub_id,
            did_or_routine,
            payload_hex: payload_hex.into(),
            expected_positive,
            expected_nrc: None,
        }
    }

    pub fn from_pdu(
        service_name: impl Into<String>,
        pdu: &[u8],
        expected_positive: bool,
    ) -> Option<Self> {
        let sid = *pdu.first()?;
        let sub_id = pdu.get(1).copied();
        let did_or_routine = match sid {
            0x22 | 0x2E if pdu.len() >= 3 => {
                Some(u16::from_be_bytes([pdu[1], pdu[2]]))
            }
            0x31 if pdu.len() >= 4 => {
                Some(u16::from_be_bytes([pdu[2], pdu[3]]))
            }
            _ => None,
        };
        Some(Self::new(
            service_name,
            sid,
            sub_id,
            did_or_routine,
            hex_pdu(pdu),
            expected_positive,
        ))
    }

    /// Build the request PDU, preferring the editable hex payload and falling
    /// back to the SID/sub-function/DID fields when the payload is empty.
    pub fn request_pdu(&self) -> Vec<u8> {
        let parsed = parse_hex_payload(&self.payload_hex);
        if !parsed.is_empty() {
            return parsed;
        }

        let mut pdu = vec![self.sid];
        if let Some(sub_id) = self.sub_id {
            pdu.push(sub_id);
        }
        match self.sid {
            0x22 | 0x2E | 0x31 => {
                if let Some(value) = self.did_or_routine {
                    pdu.extend_from_slice(&value.to_be_bytes());
                }
            }
            _ => {}
        }
        pdu
    }

    pub fn is_seed_request(&self) -> bool {
        self.sid == 0x27 && self.sub_id.is_some_and(|sub| sub % 2 == 1)
    }

    pub fn sid_label(&self) -> String {
        match self.sub_id {
            Some(sub) => format!("0x{:02X} 0x{:02X}", self.sid, sub),
            None => format!("0x{:02X}", self.sid),
        }
    }

    pub fn target_label(&self) -> String {
        match self.did_or_routine {
            Some(value) => format!("{} / 0x{:04X}", self.sid_label(), value),
            None => self.sid_label(),
        }
    }
}

pub fn parse_hex_payload(raw: &str) -> Vec<u8> {
    raw.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|token| !token.is_empty())
        .filter_map(|token| {
            let clean = token
                .strip_prefix("0x")
                .or_else(|| token.strip_prefix("0X"))
                .unwrap_or(token);
            u8::from_str_radix(clean, 16).ok()
        })
        .collect()
}

fn format_hex_data(data: &[u8]) -> String {
    if data.is_empty() {
        return "—".to_string();
    }
    hex_pdu(data)
}

/// Outcome of one test step.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum TestStepStatus {
    Pass,
    FailNrc(u8, String),
    Timeout,
    Error(String),
}

impl TestStepStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::FailNrc(_, _) => "NRC",
            Self::Timeout => "TIMEOUT",
            Self::Error(_) => "ERROR",
        }
    }

    pub fn is_pass(&self) -> bool {
        matches!(self, Self::Pass)
    }

    pub fn is_failure(&self) -> bool {
        !self.is_pass()
    }
}

/// The result of executing one test step.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UdsTestResult {
    pub step: UdsTestStep,
    pub timestamp: String,
    pub duration_ms: f64,
    pub tx_pdu: Vec<u8>,
    pub rx_pdu: Option<Vec<u8>>,
    pub status: TestStepStatus,
    pub decoded_signals: Vec<(String, String)>,
}

impl UdsTestResult {
    pub fn is_pass(&self) -> bool {
        self.status.is_pass()
    }

    pub fn nrc(&self) -> Option<u8> {
        match self.status {
            TestStepStatus::FailNrc(nrc, _) => Some(nrc),
            _ => None,
        }
    }
}

pub fn current_timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

pub fn unix_timestamp() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or_default()
}

/// Transport configuration captured from `CddPanelState` for one test run.
/// Addressing mode is resolved per step so a user switching between physical
/// and functional addressing applies immediately.
#[derive(Clone, Debug)]
pub struct UdsTestTransport {
    pub channel: u8,
    pub req_id: u32,
    pub resp_id: u32,
    pub func_req_id: u32,
    pub is_extended: bool,
    pub func_is_extended: bool,
    pub is_fd: bool,
    pub addressing: UdsAddressing,
    pub transport: CddTransportConfig,
    pub security_level: u32,
    pub ecu_variant: String,
    pub dll_options: Option<String>,
}

impl Default for UdsTestTransport {
    fn default() -> Self {
        Self::new(
            1,
            0x7E0,
            0x7E8,
            0x7DF,
            false,
            true,
            UdsAddressing::Physical,
            CddTransportConfig::default(),
            0x01,
            String::new(),
            None,
        )
    }
}

impl UdsTestTransport {
    pub fn new(
        channel: u8,
        req_id: u32,
        resp_id: u32,
        func_req_id: u32,
        is_extended: bool,
        is_fd: bool,
        addressing: UdsAddressing,
        transport: CddTransportConfig,
        security_level: u32,
        ecu_variant: String,
        dll_options: Option<String>,
    ) -> Self {
        let func_is_extended = func_req_id > 0x7FF;
        Self {
            channel,
            req_id,
            resp_id,
            func_req_id,
            is_extended,
            func_is_extended,
            is_fd,
            addressing,
            transport,
            security_level,
            ecu_variant,
            dll_options,
        }
    }

    pub fn tx_target(&self) -> (u32, bool) {
        match self.addressing {
            UdsAddressing::Physical => (self.req_id, self.is_extended),
            UdsAddressing::Functional => (self.func_req_id, self.func_is_extended),
        }
    }

    pub fn p2_timeout(&self) -> Duration {
        Duration::from_millis((self.transport.st_min_ms as u64).saturating_mul(25).max(100))
    }

    pub fn p2_star_timeout(&self) -> Duration {
        self.p2_timeout().saturating_mul(10).max(Duration::from_secs(1))
    }
}

/// Shared, non-blocking progress state for a running test sequence.
#[derive(Clone, Debug, Default)]
pub struct TestRunHandle {
    pub running: Arc<AtomicBool>,
    pub cancel: Arc<AtomicBool>,
    pub results: Arc<Mutex<Vec<UdsTestResult>>>,
    pub current: Arc<Mutex<Option<UdsTestStep>>>,
    pub error: Arc<Mutex<Option<String>>>,
}

impl TestRunHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn request_stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn reset(&self) {
        self.running.store(false, Ordering::Relaxed);
        self.cancel.store(false, Ordering::Relaxed);
        if let Ok(mut results) = self.results.lock() {
            results.clear();
        }
        if let Ok(mut current) = self.current.lock() {
            *current = None;
        }
        if let Ok(mut error) = self.error.lock() {
            *error = None;
        }
    }

    pub fn snapshot_results(&self) -> Vec<UdsTestResult> {
        self.results.lock().map(|results| results.clone()).unwrap_or_default()
    }

    pub fn current_step(&self) -> Option<UdsTestStep> {
        self.current.lock().ok().and_then(|current| current.clone())
    }

    pub fn take_error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|error| error.clone())
    }
}

#[derive(Debug)]
enum StepFailure {
    Nrc(u8, String),
    Timeout,
    Error(String),
}

impl From<String> for StepFailure {
    fn from(value: String) -> Self {
        StepFailure::Error(value)
    }
}

#[derive(Debug)]
struct SecurityExchange {
    seed: Vec<u8>,
    key: Option<Vec<u8>>,
    final_pdu: Vec<u8>,
}

fn run_security_exchange(
    provider: &dyn SeedKeyProvider,
    level: u8,
    variant: &str,
    options: Option<&str>,
    send: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    receive: &mut dyn FnMut(Duration) -> Result<Vec<u8>, String>,
    p2_star: Duration,
) -> Result<SecurityExchange, StepFailure> {
    let budget = p2_star.max(Duration::from_secs(1));
    send(&[0x27, level])
        .map_err(|error| StepFailure::Error(error))?;

    let seed = loop {
        let pdu = receive(budget).map_err(classify_receive_error)?;
        if pdu.len() >= 3 && pdu[0] == 0x7F && pdu[1] == 0x27 && pdu[2] == 0x78 {
            continue;
        }
        if pdu.len() >= 3 && pdu[0] == 0x7F && pdu[1] == 0x27 {
            return Err(StepFailure::Nrc(
                pdu[2],
                format!("Security Access seed NRC 0x{:02X}: {}", pdu[2], nrc_description(pdu[2])),
            ));
        }
        if pdu.len() >= 2 && pdu[0] == 0x67 && pdu[1] == level {
            if pdu[2..].iter().all(|&byte| byte == 0x00) {
                return Ok(SecurityExchange {
                    seed: Vec::new(),
                    key: None,
                    final_pdu: pdu,
                });
            }
            break pdu[2..].to_vec();
        }
        return Err(StepFailure::Error(format!(
            "Unexpected seed response (expected 0x67 0x{level:02X}): {}",
            hex_pdu(&pdu)
        )));
    };

    let key = provider
        .generate_key(&KeyGenRequest {
            seed: seed.clone(),
            security_level: level as u32,
            variant: variant.to_string(),
            options: options.map(|value| value.to_string()),
            max_key_size: 64,
        })
        .map_err(|error| StepFailure::Error(format!("SeedKey provider failed: {error}")))?;

    let mut key_pdu = vec![0x27, (level + 1) & 0xFF];
    key_pdu.extend_from_slice(&key);
    send(&key_pdu).map_err(|error| StepFailure::Error(error))?;

    let final_pdu = loop {
        let pdu = receive(budget).map_err(classify_receive_error)?;
        if pdu.len() >= 3 && pdu[0] == 0x7F && pdu[1] == 0x27 && pdu[2] == 0x78 {
            continue;
        }
        if pdu.len() >= 3 && pdu[0] == 0x7F && pdu[1] == 0x27 {
            return Err(StepFailure::Nrc(
                pdu[2],
                format!("Security Access key NRC 0x{:02X}: {}", pdu[2], nrc_description(pdu[2])),
            ));
        }
        if pdu.len() >= 2 && pdu[0] == 0x67 && pdu[1] == (level + 1) & 0xFF {
            break pdu;
        }
        return Err(StepFailure::Error(format!(
            "Unexpected key response (expected 0x67 0x{:02X}): {}",
            (level + 1) & 0xFF,
            hex_pdu(&pdu)
        )));
    };

    Ok(SecurityExchange {
        seed,
        key: Some(key),
        final_pdu,
    })
}

fn classify_receive_error(error: String) -> StepFailure {
    if error.to_ascii_lowercase().contains("timeout") {
        StepFailure::Timeout
    } else {
        StepFailure::Error(error)
    }
}

pub fn decode_uds_step_signals(
    step: &UdsTestStep,
    rx_pdu: Option<&[u8]>,
    status: &TestStepStatus,
) -> Vec<(String, String)> {
    let mut signals = Vec::new();
    signals.push((
        "Service".to_string(),
        format!("{} ({})", step.service_name, step.target_label()),
    ));

    match rx_pdu {
        None => signals.push(("Response".to_string(), "No response".to_string())),
        Some(pdu) if pdu.first() == Some(&0x7F) && pdu.len() >= 3 => {
            signals.push((
                "Negative Response".to_string(),
                format!(
                    "NRC 0x{:02X}: {} (requested SID 0x{:02X})",
                    pdu[2],
                    nrc_description(pdu[2]),
                    pdu[1]
                ),
            ));
        }
        Some(pdu) => {
            let response_sid = pdu.first().copied().unwrap_or(0);
            signals.push((
                "Positive Response".to_string(),
                format!(
                    "SID 0x{response_sid:02X} — {}",
                    uds_service_name(response_sid.wrapping_sub(0x40))
                ),
            ));

            match step.sid {
                0x22 | 0x2E if pdu.len() >= 3 => {
                    let did = u16::from_be_bytes([pdu[1], pdu[2]]);
                    signals.push(("DID".to_string(), format!("0x{did:04X}")));
                    signals.push(("Data".to_string(), format_hex_data(&pdu[3..])));
                }
                0x31 if pdu.len() >= 4 => {
                    let routine = u16::from_be_bytes([pdu[2], pdu[3]]);
                    signals.push(("RoutineID".to_string(), format!("0x{routine:04X}")));
                    signals.push(("Data".to_string(), format_hex_data(&pdu[4..])));
                }
                0x27 if pdu.len() >= 2 => {
                    signals.push(("SecurityLevel".to_string(), format!("0x{:02X}", pdu[1])));
                    signals.push(("KeyData".to_string(), format_hex_data(&pdu[2..])));
                }
                0x10 if pdu.len() >= 2 => {
                    signals.push(("SessionType".to_string(), format!("0x{:02X}", pdu[1])));
                }
                0x3E if pdu.len() >= 2 => {
                    signals.push((
                        "TesterPresentSubfunction".to_string(),
                        format!("0x{:02X}", pdu[1]),
                    ));
                }
                _ => {}
            }

            signals.push(("ResponseLength".to_string(), format!("{} bytes", pdu.len())));
        }
    }

    match status {
        TestStepStatus::Pass => signals.push(("Outcome".to_string(), "Pass".to_string())),
        TestStepStatus::FailNrc(nrc, _) => signals.push((
            "NRC".to_string(),
            format!("0x{nrc:02X} {}", nrc_description(*nrc)),
        )),
        TestStepStatus::Timeout => signals.push(("Outcome".to_string(), "Timeout".to_string())),
        TestStepStatus::Error(error) => signals.push(("Error".to_string(), error.clone())),
    }

    signals
}

/// Execute every enabled step sequentially and append results to `handle`.
///
/// `config` is invoked before every step so live changes to the active CDD
/// panel configuration (IDs, addressing, FD/BRS, security settings) apply to
/// the current step. `provider_factory` supplies the SeedKey DLL/Python hook
/// whenever a `0x27` seed request is encountered.
pub fn run_uds_sequence<F, G>(
    steps: Vec<UdsTestStep>,
    stats: &SharedStats,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<crate::state::WorkerCommand>,
    mut config: F,
    mut provider_factory: G,
    handle: &TestRunHandle,
) -> Vec<UdsTestResult>
where
    F: FnMut() -> UdsTestTransport,
    G: FnMut() -> Option<Box<dyn SeedKeyProvider>>,
{
    handle.running.store(true, Ordering::Relaxed);
    handle.cancel.store(false, Ordering::Relaxed);

    let mut results = Vec::new();
    let mut index = 0usize;

    while index < steps.len() {
        if handle.cancel.load(Ordering::Relaxed) {
            break;
        }

        let step = &steps[index];
        if !step.enabled {
            index += 1;
            continue;
        }

        let transport = config();
        let tx_id = transport.tx_target().0;
        let rx_id = transport.resp_id;
        let is_fd = transport.is_fd;
        let p2 = transport.p2_timeout();
        let p2_star = transport.p2_star_timeout();

        let _ = handle.current.lock().map(|mut current| *current = Some(step.clone()));

        let started = Instant::now();
        let timestamp = current_timestamp();
        let request_pdu = step.request_pdu();

        let outcome = if request_pdu.is_empty() {
            Err(StepFailure::Error("Request PDU is empty".to_string()))
        } else {
            let (msg_tx, msg_rx) = std::sync::mpsc::sync_channel::<CanMessage>(512);
            let subscription = stats.subscribe_script_messages(msg_tx);
            let result = (|| -> Result<(Vec<u8>, Vec<u8>), StepFailure> {
                let mut send = |pdu: &[u8]| {
                    send_uds_payload_with_transport(
                        cmd_tx,
                        stats,
                        &handle.cancel,
                        transport.channel,
                        tx_id,
                        rx_id,
                        pdu,
                        &transport.transport,
                        Some(&msg_rx),
                    )
                };
                let mut receive = |_budget: Duration| {
                    receive_uds_payload_pending(
                        cmd_tx,
                        stats,
                        &handle.cancel,
                        transport.channel,
                        is_fd,
                        tx_id,
                        rx_id,
                        &msg_rx,
                        p2,
                        p2_star,
                    )
                };

                if step.is_seed_request() {
                    let Some(provider) = provider_factory() else {
                        return Err(StepFailure::Error(
                            "No SeedKey provider configured for 0x27 (select Vector DLL or Python script)"
                                .to_string(),
                        ));
                    };
                    let level = step.sub_id.unwrap_or(0x01);
                    let exchange = run_security_exchange(
                        provider.as_ref(),
                        level,
                        &transport.ecu_variant,
                        transport.dll_options.as_deref(),
                        &mut send,
                        &mut receive,
                        p2_star,
                    )?;
                    let tx_pdu = exchange
                        .key
                        .as_ref()
                        .map(|key| {
                            let mut pdu = vec![0x27, (level + 1) & 0xFF];
                            pdu.extend_from_slice(key);
                            pdu
                        })
                        .unwrap_or_else(|| request_pdu.clone());
                    Ok((tx_pdu, exchange.final_pdu))
                } else {
                    send(&request_pdu)?;
                    let rx_pdu = receive(p2_star)?;
                    Ok((request_pdu.clone(), rx_pdu))
                }
            })();

            if let Ok((sub_id, _)) = subscription {
                let _ = stats.unsubscribe_script_messages(sub_id);
            }
            result
        };

        let (tx_pdu, rx_pdu, status) = match outcome {
            Ok((tx, rx)) => {
                let status = classify_step_result(step, &rx);
                (tx, Some(rx), status)
            }
            Err(failure) => {
                let (tx, rx, status) = match failure {
                    StepFailure::Nrc(nrc, text) => (
                        request_pdu.clone(),
                        None,
                        TestStepStatus::FailNrc(nrc, text),
                    ),
                    StepFailure::Timeout => (
                        request_pdu.clone(),
                        None,
                        TestStepStatus::Timeout,
                    ),
                    StepFailure::Error(message) => (
                        request_pdu.clone(),
                        None,
                        TestStepStatus::Error(message),
                    ),
                };
                let _ = tx;
                (request_pdu.clone(), rx, status)
            }
        };

        let result = UdsTestResult {
            step: step.clone(),
            timestamp,
            duration_ms: started.elapsed().as_secs_f64() * 1000.0,
            tx_pdu: tx_pdu.clone(),
            rx_pdu: rx_pdu.clone(),
            status: status.clone(),
            decoded_signals: decode_uds_step_signals(step, rx_pdu.as_deref(), &status),
        };
        push_result(handle, &result);
        results.push(result);
        index += 1;
    }

    handle.running.store(false, Ordering::Relaxed);
    if handle.cancel.load(Ordering::Relaxed) && results.is_empty() {
        if let Ok(mut error) = handle.error.lock() {
            *error = Some("Test run stopped by user".to_string());
        }
    }
    results
}

fn push_result(handle: &TestRunHandle, result: &UdsTestResult) {
    if let Ok(mut results) = handle.results.lock() {
        results.push(result.clone());
        if results.len() > 10_000 {
            let excess = results.len() - 10_000;
            results.drain(0..excess);
        }
    }
}

fn classify_step_result(step: &UdsTestStep, rx_pdu: &[u8]) -> TestStepStatus {
    if rx_pdu.first() == Some(&0x7F) && rx_pdu.len() >= 3 {
        let nrc = rx_pdu[2];
        if step.expected_positive {
            return TestStepStatus::FailNrc(nrc, format!(
                "NRC 0x{nrc:02X}: {}",
                nrc_description(nrc)
            ));
        }
        match step.expected_nrc {
            Some(expected) if expected == nrc => TestStepStatus::Pass,
            Some(expected) => TestStepStatus::FailNrc(
                nrc,
                format!(
                    "Expected NRC 0x{expected:02X}, received NRC 0x{nrc:02X} ({})",
                    nrc_description(nrc)
                ),
            ),
            None => TestStepStatus::Pass,
        }
    } else if rx_pdu.first() == Some(&step.sid.wrapping_add(0x40)) {
        TestStepStatus::Pass
    } else {
        TestStepStatus::Error(format!(
            "Unexpected response SID 0x{:02X} (expected 0x{:02X} or negative NRC)",
            rx_pdu.first().copied().unwrap_or(0),
            step.sid.wrapping_add(0x40)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct XorProvider;

    impl SeedKeyProvider for XorProvider {
        fn generate_key(&self, request: &KeyGenRequest) -> Result<Vec<u8>, crate::uds_security::SecurityError> {
            let mask = request.security_level as u8;
            Ok(request.seed.iter().map(|byte| byte ^ mask).collect())
        }
        fn name(&self) -> &str {
            "test-xor"
        }
    }

    fn mock_responses(values: Vec<Vec<u8>>) -> Arc<Mutex<VecDeque<Vec<u8>>>> {
        Arc::new(Mutex::new(values.into()))
    }

    #[test]
    fn nrc_descriptions_cover_common_codes() {
        assert_eq!(nrc_description(0x33), "SecurityAccessDenied");
        assert_eq!(nrc_description(0x78), "ResponsePending");
        assert_eq!(nrc_description(0x7F), "ServiceNotSupportedInActiveSession");
        assert_eq!(nrc_description(0x11), "ServiceNotSupported");
        assert_eq!(nrc_description(0x99), "ManufacturerSpecific");
        assert_eq!(uds_service_name(0x22), "ReadDataByIdentifier");
        assert_eq!(uds_service_name(0x2E), "WriteDataByIdentifier");
    }

    #[test]
    fn step_request_pdu_prefers_payload_and_falls_back_to_fields() {
        let with_payload = UdsTestStep::new(
            "Read DID",
            0x22,
            None,
            Some(0xF190),
            "22 F1 90 AA BB".to_string(),
            true,
        );
        assert_eq!(with_payload.request_pdu(), vec![0x22, 0xF1, 0x90, 0xAA, 0xBB]);

        let mut empty = with_payload.clone();
        empty.payload_hex.clear();
        assert_eq!(empty.request_pdu(), vec![0x22, 0xF1, 0x90]);

        let routine = UdsTestStep::new(
            "Routine",
            0x31,
            Some(0x01),
            Some(0xFF00),
            String::new(),
            true,
        );
        assert_eq!(routine.request_pdu(), vec![0x31, 0x01, 0xFF, 0x00]);

        let tester = UdsTestStep::new("Tester Present", 0x3E, Some(0x80), None, String::new(), true);
        assert_eq!(tester.request_pdu(), vec![0x3E, 0x80]);
        assert!(tester.is_seed_request() == false);
    }

    #[test]
    fn decode_signals_and_classification() {
        let step = UdsTestStep::new(
            "Write DID",
            0x2E,
            None,
            Some(0xF190),
            "2E F1 90 AA".to_string(),
            true,
        );
        let signals = decode_uds_step_signals(
            &step,
            Some(&[0x6E, 0xF1, 0x90, 0xAA]),
            &TestStepStatus::Pass,
        );
        assert!(signals.iter().any(|(key, value)| key == "DID" && value == "0xF190"));
        assert!(signals.iter().any(|(key, value)| key == "Data" && value == "AA"));

        let denied_step = UdsTestStep::new(
            "Write DID",
            0x2E,
            None,
            Some(0xF190),
            "2E F1 90 AA".to_string(),
            true,
        );
        let denied = classify_step_result(&denied_step, &[0x7F, 0x2E, 0x33]);
        assert_eq!(denied, TestStepStatus::FailNrc(0x33, "NRC 0x33: SecurityAccessDenied".to_string()));

        let expected_nrc = UdsTestStep {
            expected_positive: false,
            expected_nrc: Some(0x33),
            ..denied_step.clone()
        };
        assert_eq!(classify_step_result(&expected_nrc, &[0x7F, 0x2E, 0x33]), TestStepStatus::Pass);

        let wrong_nrc = UdsTestStep {
            expected_nrc: Some(0x35),
            ..expected_nrc.clone()
        };
        assert!(matches!(
            classify_step_result(&wrong_nrc, &[0x7F, 0x2E, 0x33]),
            TestStepStatus::FailNrc(0x33, _)
        ));

        let unexpected_positive = UdsTestStep::new(
            "Read DID",
            0x22,
            None,
            Some(0xF190),
            "22 F1 90".to_string(),
            true,
        );
        assert!(matches!(
            classify_step_result(&unexpected_positive, &[0x7F, 0x22, 0x11]),
            TestStepStatus::FailNrc(0x11, _)
        ));
        assert!(matches!(
            classify_step_result(&unexpected_positive, &[0x62, 0xF1, 0x90]),
            TestStepStatus::Pass
        ));
        assert!(matches!(
            classify_step_result(&unexpected_positive, &[0x70, 0xF1, 0x90]),
            TestStepStatus::Error(_)
        ));
    }

    #[test]
    fn security_exchange_sends_seed_and_key() {
        let responses = mock_responses(vec![
            vec![0x67, 0x01, 0x11, 0x22, 0x33],
            vec![0x67, 0x02],
        ]);
        let sent = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let responses_for_recv = Arc::clone(&responses);
        let sent_for_send = Arc::clone(&sent);
        let mut send = move |pdu: &[u8]| {
            sent_for_send.lock().unwrap().push(pdu.to_vec());
            Ok(())
        };
        let mut receive = move |_budget: Duration| {
            responses_for_recv
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| "no mock response".to_string())
        };

        let exchange = run_security_exchange(
            &XorProvider,
            0x01,
            "test",
            None,
            &mut send,
            &mut receive,
            Duration::from_secs(1),
        )
        .unwrap();

        assert_eq!(exchange.seed, vec![0x11, 0x22, 0x33]);
        assert_eq!(exchange.key, Some(vec![0x10, 0x23, 0x32]));
        assert_eq!(exchange.final_pdu, vec![0x67, 0x02]);
        assert_eq!(sent.lock().unwrap()[0], vec![0x27, 0x01]);
        assert_eq!(sent.lock().unwrap()[1], vec![0x27, 0x02, 0x10, 0x23, 0x32]);
    }

    #[test]
    fn security_exchange_all_zero_seed_is_already_unlocked() {
        let responses = mock_responses(vec![vec![0x67, 0x03, 0x00, 0x00]]);
        let sent = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let responses_for_recv = Arc::clone(&responses);
        let sent_for_send = Arc::clone(&sent);
        let mut send = move |pdu: &[u8]| {
            sent_for_send.lock().unwrap().push(pdu.to_vec());
            Ok(())
        };
        let mut receive = move |_budget: Duration| {
            responses_for_recv
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| "no mock response".to_string())
        };

        let exchange = run_security_exchange(
            &XorProvider,
            0x03,
            "test",
            None,
            &mut send,
            &mut receive,
            Duration::from_secs(1),
        )
        .unwrap();

        assert!(exchange.key.is_none());
        assert!(exchange.seed.is_empty());
        assert_eq!(exchange.final_pdu, vec![0x67, 0x03, 0x00, 0x00]);
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn security_exchange_maps_nrc() {
        let responses = mock_responses(vec![
            vec![0x67, 0x01, 0xAA],
            vec![0x7F, 0x27, 0x35],
        ]);
        let responses_for_recv = Arc::clone(&responses);
        let mut send = |_pdu: &[u8]| Ok(());
        let mut receive = move |_budget: Duration| {
            responses_for_recv
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| "no mock response".to_string())
        };

        let failure = run_security_exchange(
            &XorProvider,
            0x01,
            "test",
            None,
            &mut send,
            &mut receive,
            Duration::from_secs(1),
        )
        .unwrap_err();

        assert!(matches!(failure, StepFailure::Nrc(0x35, _)));
    }
}