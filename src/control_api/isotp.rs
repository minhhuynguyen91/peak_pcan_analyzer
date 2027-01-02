use std::sync::atomic::AtomicBool;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::{
    ensure_gui_route_unavailable, ensure_sim_running, parse_can_id_value, validate_isotp_params,
    ApiError, ControlApiState,
};
use crate::script_engine::{receive_isotp_payload, request_isotp_payload, send_isotp_payload};
use crate::state::{SharedStats, WorkerCommand};

#[derive(Deserialize)]
pub(super) struct IsoTpSendRequest {
    pub(super) channel: u8,
    pub(super) tx_id: serde_json::Value,
    pub(super) rx_id: serde_json::Value,
    #[serde(default)]
    pub(super) is_fd: bool,
    pub(super) data: Vec<u8>,
}

#[derive(Serialize)]
pub(super) struct IsoTpSendResponse {
    pub(super) accepted: bool,
    pub(super) bytes_sent: usize,
}

pub(super) async fn send_isotp(
    State(state): State<ControlApiState>,
    Json(request): Json<IsoTpSendRequest>,
) -> Result<Json<IsoTpSendResponse>, ApiError> {
    ensure_gui_route_unavailable(&state)?;
    let tx_id = parse_can_id_value(&request.tx_id).map_err(ApiError::bad_request)?;
    let rx_id = parse_can_id_value(&request.rx_id).map_err(ApiError::bad_request)?;
    validate_isotp_params(request.channel, tx_id, rx_id, &request.data, true)
        .map_err(ApiError::bad_request)?;
    ensure_sim_running(&state)?;

    let bytes_sent = request.data.len();
    let tx = state.backend.script_command_sender();
    let stats = state.backend.stats();
    let data = request.data;
    tokio::task::spawn_blocking(move || {
        let cancel = AtomicBool::new(false);
        send_isotp_payload(
            &tx,
            &stats,
            &cancel,
            request.channel,
            request.is_fd,
            tx_id,
            rx_id,
            &data,
            None,
        )
    })
    .await
    .map_err(|e| ApiError::internal(format!("ISO-TP send task failed: {e}")))?
    .map_err(ApiError::internal)?;

    Ok(Json(IsoTpSendResponse {
        accepted: true,
        bytes_sent,
    }))
}

#[derive(Deserialize)]
pub(super) struct IsoTpReceiveRequest {
    pub(super) channel: u8,
    pub(super) tx_id: serde_json::Value,
    pub(super) rx_id: serde_json::Value,
    #[serde(default)]
    pub(super) is_fd: bool,
    pub(super) timeout_ms: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct IsoTpReceiveResponse {
    pub(super) received: bool,
    pub(super) data: Vec<u8>,
}

pub(super) async fn receive_isotp(
    State(state): State<ControlApiState>,
    Json(request): Json<IsoTpReceiveRequest>,
) -> Result<Json<IsoTpReceiveResponse>, ApiError> {
    ensure_gui_route_unavailable(&state)?;
    let tx_id = parse_can_id_value(&request.tx_id).map_err(ApiError::bad_request)?;
    let rx_id = parse_can_id_value(&request.rx_id).map_err(ApiError::bad_request)?;
    validate_isotp_params(request.channel, tx_id, rx_id, &[], false)
        .map_err(ApiError::bad_request)?;
    ensure_sim_running(&state)?;

    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(1_000));
    let tx = state.backend.script_command_sender();
    let stats = state.backend.stats();
    let result = tokio::task::spawn_blocking(move || {
        let (msg_tx, msg_rx) = std_mpsc::sync_channel(512);
        let (sub_id, _) = stats.subscribe_script_messages(msg_tx)?;
        let cancel = AtomicBool::new(false);
        let rx_res = receive_isotp_payload(
            &tx,
            &stats,
            &msg_rx,
            &cancel,
            request.channel,
            request.is_fd,
            tx_id,
            rx_id,
            timeout,
        );
        let _ = stats.unsubscribe_script_messages(sub_id);
        rx_res
    })
    .await
    .map_err(|e| ApiError::internal(format!("ISO-TP receive task failed: {e}")))?;

    match result {
        Ok(data) => Ok(Json(IsoTpReceiveResponse {
            received: true,
            data,
        })),
        Err(err) if err.contains("timeout") => Ok(Json(IsoTpReceiveResponse {
            received: false,
            data: Vec::new(),
        })),
        Err(err) => Err(ApiError::internal(err)),
    }
}

#[derive(Deserialize)]
pub(super) struct IsoTpRequestPayload {
    channel: u8,
    tx_id: serde_json::Value,
    rx_id: serde_json::Value,
    #[serde(default)]
    is_fd: bool,
    data: Vec<u8>,
    timeout_ms: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct IsoTpResponsePayload {
    ok: bool,
    data: Vec<u8>,
}

pub(super) async fn request_isotp(
    State(state): State<ControlApiState>,
    Json(request): Json<IsoTpRequestPayload>,
) -> Result<Json<IsoTpResponsePayload>, ApiError> {
    ensure_gui_route_unavailable(&state)?;
    let tx_id = parse_can_id_value(&request.tx_id).map_err(ApiError::bad_request)?;
    let rx_id = parse_can_id_value(&request.rx_id).map_err(ApiError::bad_request)?;
    validate_isotp_params(request.channel, tx_id, rx_id, &request.data, true)
        .map_err(ApiError::bad_request)?;
    ensure_sim_running(&state)?;

    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(1_000));
    let tx = state.backend.script_command_sender();
    let stats = state.backend.stats();
    let data = request.data;
    let resp = tokio::task::spawn_blocking(move || {
        let cancel = AtomicBool::new(false);
        request_isotp_payload(
            &tx,
            &stats,
            &cancel,
            request.channel,
            request.is_fd,
            tx_id,
            rx_id,
            &data,
            timeout,
        )
    })
    .await
    .map_err(|e| ApiError::internal(format!("ISO-TP request task failed: {e}")))?
    .map_err(ApiError::internal)?;

    Ok(Json(IsoTpResponsePayload {
        ok: true,
        data: resp,
    }))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn wait_for_isotp_message_with_data(
    tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    expected_data: Option<&[u8]>,
    timeout: Duration,
) -> u64 {
    let (wait_tx, wait_rx) = std_mpsc::sync_channel(512);
    let Ok((sub_id, _)) = stats.subscribe_script_messages(wait_tx) else {
        return 0;
    };

    let cancel = AtomicBool::new(false);
    let deadline = Instant::now() + timeout;
    let mut timestamp_ms = 0;

    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match receive_isotp_payload(
            tx, &stats, &wait_rx, &cancel, channel, is_fd, tx_id, rx_id, remaining,
        ) {
            Ok(payload) if expected_data.is_none_or(|expected| payload.as_slice() == expected) => {
                timestamp_ms = ((stats.elapsed_sec() * 1000.0).round() as u64).max(1);
                break;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }

    let _ = stats.unsubscribe_script_messages(sub_id);
    timestamp_ms
}
