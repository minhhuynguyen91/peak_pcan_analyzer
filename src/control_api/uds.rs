use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::Html;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::{ensure_sim_running, ApiError, ControlApiState, MAX_QUERY_LIMIT};
use crate::cdd::uds_test::{
    current_timestamp, run_uds_sequence, uds_service_name, TestRunHandle, UdsTestStep,
    UdsTestTransport,
};
use crate::cdd::CddTransportConfig;
use crate::ecu_responder::{start_responder_on_simulation, ResponderConfig};
use crate::export::uds_report::{render_uds_html_report, ReportMetadata};
use crate::export::{export_trace_frames, ExportFormat};
use crate::filter::TraceFrame;
use crate::isotp::{IsoTpReceive, IsoTpTransport};
use crate::sim::bus::SimFrame;
use crate::sim::service::ParticipantHandle;
use crate::state::{parse_hex_bytes, CanMessage, SharedStats, UdsAddressing};
use crate::tx_generator::fault::OutboundCanFrame;
use crate::uds_security::{PythonProvider, SeedKeyProvider};

struct SimUdsClientTransport {
    participant: ParticipantHandle,
    stats: Arc<SharedStats>,
}

impl IsoTpTransport for SimUdsClientTransport {
    fn send_frame(
        &self,
        channel: u8,
        id: u32,
        is_fd: bool,
        brs: bool,
        data: Vec<u8>,
    ) -> Result<(), String> {
        let plan = self.stats.plan_outbound_tx(
            OutboundCanFrame::new(channel, id, id > 0x7FF, is_fd, data).with_brs(is_fd && brs),
            [true, true],
        );
        for frame in plan.frames {
            self.participant
                .send(SimFrame::new(
                    frame.channel,
                    frame.can_id,
                    frame.is_extended,
                    frame.is_fd,
                    frame.is_fd && frame.brs,
                    frame.data,
                ))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn receive_frame(&self, timeout: Duration) -> IsoTpReceive {
        match self.participant.receive_timeout(Some(timeout)) {
            Ok(Some(received)) => IsoTpReceive::Frame(CanMessage {
                id: received.frame.id,
                dlc: received.frame.data.len(),
                data: received.frame.data,
                channel: received.frame.channel,
            }),
            Ok(None) => IsoTpReceive::Timeout,
            Err(error) => IsoTpReceive::Closed(error.to_string()),
        }
    }
}

fn default_expected_positive() -> bool {
    true
}

#[derive(Deserialize)]
pub(super) struct UdsRunStepRequest {
    pub payload_hex: String,
    #[serde(default = "default_expected_positive")]
    pub expected_positive: bool,
    #[serde(default)]
    pub expected_nrc: Option<u8>,
}

#[derive(Deserialize)]
pub(super) struct UdsRunRequest {
    pub channel: u8,
    pub req_id: u32,
    pub resp_id: u32,
    pub func_req_id: u32,
    #[serde(default)]
    pub is_extended: bool,
    #[serde(default)]
    pub is_fd: bool,
    #[serde(default)]
    pub addressing: UdsAddressing,
    #[serde(default)]
    pub st_min_ms: u8,
    #[serde(default)]
    pub block_size: u8,
    #[serde(default)]
    pub pad_frames: bool,
    #[serde(default)]
    pub filler_byte: u8,
    #[serde(default)]
    pub brs: bool,
    #[serde(default)]
    pub security_level: u32,
    #[serde(default)]
    pub ecu_variant: String,
    #[serde(default)]
    pub dll_options: Option<String>,
    #[serde(default)]
    pub ecu: Option<ResponderConfig>,
    pub steps: Vec<UdsRunStepRequest>,
}

#[derive(Serialize)]
pub(super) struct UdsRunResponse {
    pub ok: bool,
    pub passed: usize,
    pub failed: usize,
    pub results: Vec<crate::cdd::uds_test::UdsTestResult>,
}

fn build_steps(request: &UdsRunRequest) -> Vec<UdsTestStep> {
    request
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let payload = parse_hex_bytes(&step.payload_hex);
            let sid = payload.first().copied().unwrap_or(0);
            let sub_id = payload.get(1).copied();
            let did_or_routine = match sid {
                0x22 | 0x2D | 0x2E | 0x2F | 0x31 => {
                    let high = payload.get(2).copied().unwrap_or(0);
                    let low = payload.get(3).copied().unwrap_or(0);
                    Some(u16::from_be_bytes([high, low]))
                }
                _ => None,
            };
            UdsTestStep {
                id: index as u64 + 1,
                enabled: true,
                service_name: uds_service_name(sid).to_string(),
                sid,
                sub_id,
                did_or_routine,
                payload_hex: step.payload_hex.clone(),
                expected_positive: step.expected_positive,
                expected_nrc: step.expected_nrc,
                parent_step_id: None,
                custom_sequence: Vec::new(),
            }
        })
        .collect()
}

fn transport_for(request: &UdsRunRequest) -> UdsTestTransport {
    let cdd_transport = CddTransportConfig {
        ecu_qualifier: String::new(),
        channel: request.channel,
        use_can_fd: request.is_fd,
        req_can_id: request.req_id,
        res_can_id: request.resp_id,
        func_can_id: request.func_req_id,
        st_min_ms: request.st_min_ms,
        block_size: request.block_size,
        filler_byte: request.filler_byte,
        pad_frames: request.pad_frames,
        brs: request.brs,
    };
    UdsTestTransport::new(
        request.channel,
        request.req_id,
        request.resp_id,
        request.func_req_id,
        request.is_extended,
        request.is_fd,
        request.addressing,
        cdd_transport,
        request.security_level,
        request.ecu_variant.clone(),
        request.dll_options.clone(),
    )
}

pub(super) async fn run_sequence(
    State(state): State<ControlApiState>,
    Json(request): Json<UdsRunRequest>,
) -> Result<Json<UdsRunResponse>, ApiError> {
    ensure_sim_running(&state)?;

    let steps = build_steps(&request);
    if steps.is_empty() {
        return Err(ApiError::bad_request("at least one test step is required"));
    }

    let service = state.backend.simulation_service().ok_or_else(|| {
        ApiError::conflict("simulation is stopped; start it before sending frames")
    })?;
    let stats = state.backend.stats();
    let cmd_tx = state.backend.script_command_sender();
    let scripts = Arc::clone(&state.scripts);
    let transport = transport_for(&request);
    let responder = request
        .ecu
        .as_ref()
        .map(|config| {
            start_responder_on_simulation(
                &service,
                Arc::clone(&stats),
                [true, true],
                config.clone(),
            )
        })
        .transpose()
        .map_err(ApiError::internal)?;
    let diag_participant = service
        .register_participant(1024)
        .map_err(|error| ApiError::internal(error.to_string()))?;
    let sim_transport = SimUdsClientTransport {
        participant: diag_participant.clone(),
        stats: Arc::clone(&stats),
    };

    let results = tokio::task::spawn_blocking(move || {
        let handle = TestRunHandle::new();
        let mut config = move || transport.clone();
        let mut provider_factory = move || {
            Some(Box::new(PythonProvider::new(Arc::clone(&scripts))) as Box<dyn SeedKeyProvider>)
        };
        run_uds_sequence(
            steps,
            &stats,
            &cmd_tx,
            &mut config,
            &mut provider_factory,
            &handle,
            Some(&sim_transport),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("UDS run task failed: {error}")))?;

    let _ = diag_participant.close();
    if let Some(responder) = responder {
        responder.stop();
    }

    let passed = results.iter().filter(|result| result.is_pass()).count();
    Ok(Json(UdsRunResponse {
        ok: passed == results.len(),
        passed,
        failed: results.len() - passed,
        results,
    }))
}

#[derive(Deserialize)]
pub(super) struct UdsReportRequest {
    #[serde(flatten)]
    pub run: UdsRunRequest,
    #[serde(default)]
    pub cdd_filename: Option<String>,
    #[serde(default)]
    pub security_dll_filename: Option<String>,
}

pub(super) async fn uds_report(
    State(state): State<ControlApiState>,
    Json(request): Json<UdsReportRequest>,
) -> Result<Html<String>, ApiError> {
    ensure_sim_running(&state)?;

    let steps = build_steps(&request.run);
    if steps.is_empty() {
        return Err(ApiError::bad_request("at least one test step is required"));
    }

    let service = state.backend.simulation_service().ok_or_else(|| {
        ApiError::conflict("simulation is stopped; start it before sending frames")
    })?;
    let stats = state.backend.stats();
    let cmd_tx = state.backend.script_command_sender();
    let scripts = Arc::clone(&state.scripts);
    let transport = transport_for(&request.run);
    let report_transport = transport.transport.clone();
    let responder = request
        .run
        .ecu
        .as_ref()
        .map(|config| {
            start_responder_on_simulation(
                &service,
                Arc::clone(&stats),
                [true, true],
                config.clone(),
            )
        })
        .transpose()
        .map_err(ApiError::internal)?;
    let diag_participant = service
        .register_participant(1024)
        .map_err(|error| ApiError::internal(error.to_string()))?;
    let sim_transport = SimUdsClientTransport {
        participant: diag_participant.clone(),
        stats: Arc::clone(&stats),
    };

    let results = tokio::task::spawn_blocking(move || {
        let handle = TestRunHandle::new();
        let mut config = move || transport.clone();
        let mut provider_factory = move || {
            Some(Box::new(PythonProvider::new(Arc::clone(&scripts))) as Box<dyn SeedKeyProvider>)
        };
        run_uds_sequence(
            steps,
            &stats,
            &cmd_tx,
            &mut config,
            &mut provider_factory,
            &handle,
            Some(&sim_transport),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("UDS report task failed: {error}")))?;

    let _ = diag_participant.close();
    if let Some(responder) = responder {
        responder.stop();
    }

    let metadata = ReportMetadata::new(
        current_timestamp(),
        env!("CARGO_PKG_VERSION").to_string(),
        request.run.channel,
        request.cdd_filename,
        request.security_dll_filename,
        request.run.req_id,
        request.run.resp_id,
        request.run.func_req_id,
        match request.run.addressing {
            UdsAddressing::Physical => "Physical",
            UdsAddressing::Functional => "Functional",
        }
        .to_string(),
        request.run.is_fd,
        request.run.brs,
        false,
        "0x00".to_string(),
        0,
        report_transport,
    );
    Ok(Html(render_uds_html_report(&metadata, &results)))
}

#[derive(Deserialize)]
pub(super) struct TraceExportRequest {
    pub format: String,
    pub path: String,
    #[serde(default)]
    pub channel: Option<u8>,
}

#[derive(Serialize)]
pub(super) struct TraceExportResponse {
    pub count: usize,
    pub path: String,
}

pub(super) async fn export_trace(
    State(state): State<ControlApiState>,
    Json(request): Json<TraceExportRequest>,
) -> Result<Json<TraceExportResponse>, ApiError> {
    let format = match request.format.to_ascii_lowercase().as_str() {
        "csv" => ExportFormat::Csv,
        "asc" => ExportFormat::Asc,
        _ => return Err(ApiError::bad_request("format must be csv or asc")),
    };

    let query = state
        .backend
        .messages(MAX_QUERY_LIMIT, None, request.channel)
        .map_err(ApiError::internal)?;
    let frames = query
        .messages
        .iter()
        .map(|frame| {
            TraceFrame::new_can_frame(
                frame.timestamp_ms as f64 / 1000.0,
                frame.channel,
                frame.id,
                frame.id > 0x7FF,
                frame.is_fd,
                frame.direction.eq_ignore_ascii_case("Rx"),
                frame.data.clone(),
            )
        })
        .collect::<Vec<_>>();

    let count = export_trace_frames(
        Path::new(&request.path),
        format,
        &frames,
        &crate::dbc::DbcDatabase::default(),
        &crate::dbc::DbcDatabase::default(),
    )
    .map_err(ApiError::internal)?;

    Ok(Json(TraceExportResponse {
        count,
        path: request.path,
    }))
}
