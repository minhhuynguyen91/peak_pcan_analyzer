use std::sync::atomic::AtomicBool;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::isotp::wait_for_isotp_message_with_data;
use super::{
    ensure_sim_running, parse_can_id, parse_can_id_value, validate_frame, validate_isotp_params,
    ApiError, ControlApiState, MessageQuery, MAX_QUERY_LIMIT,
};
use crate::script_engine::{receive_isotp_payload_endpoint, send_isotp_payload_on_endpoint};
use crate::script_engine::{ReceiveOutcome, ScriptEndpoint};
use crate::state::SharedStats;

#[derive(Deserialize)]
pub(super) struct SendFrameRequest {
    channel: u8,
    id: u32,
    is_fd: bool,
    data: Vec<u8>,
    #[serde(default)]
    is_isotp: bool,
    rx_id: Option<u32>,
}

#[derive(Serialize)]
pub(super) struct SendFrameResponse {
    accepted: bool,
}

pub(super) async fn send_frame(
    State(state): State<ControlApiState>,
    Json(request): Json<SendFrameRequest>,
) -> Result<Json<SendFrameResponse>, ApiError> {
    if request.is_isotp {
        let rx_id = request
            .rx_id
            .unwrap_or_else(|| request.id.saturating_add(8));
        validate_isotp_params(request.channel, request.id, rx_id, &request.data, true)
            .map_err(ApiError::bad_request)?;
        ensure_sim_running(&state)?;
        let data = request.data;
        let channel = request.channel;
        let tx_id = request.id;
        let is_fd = request.is_fd;
        let endpoint = state
            .backend
            .register_script_endpoint()
            .map_err(ApiError::internal)?;
        tokio::task::spawn_blocking(move || {
            let cancel = AtomicBool::new(false);
            send_isotp_payload_on_endpoint(&endpoint, &cancel, channel, is_fd, tx_id, rx_id, &data)
        })
        .await
        .map_err(|e| ApiError::internal(format!("ISO-TP task failed: {e}")))?
        .map_err(ApiError::internal)?;
        return Ok(Json(SendFrameResponse { accepted: true }));
    }

    validate_frame(request.channel, request.id, request.is_fd, &request.data)
        .map_err(ApiError::bad_request)?;
    state
        .backend
        .send_frame(request.channel, request.id, request.is_fd, request.data)
        .map_err(|message| {
            if message.starts_with("simulation is stopped") {
                ApiError::conflict(message)
            } else {
                ApiError::internal(message)
            }
        })?;
    Ok(Json(SendFrameResponse { accepted: true }))
}

#[derive(Deserialize)]
pub(super) struct MessagesQuery {
    limit: Option<usize>,
    id: Option<String>,
    channel: Option<u8>,
}

pub(super) async fn get_messages(
    State(state): State<ControlApiState>,
    Query(query): Query<MessagesQuery>,
) -> Result<Json<MessageQuery>, ApiError> {
    let limit = query.limit.unwrap_or(100);
    if limit > MAX_QUERY_LIMIT {
        return Err(ApiError::bad_request(format!(
            "limit cannot exceed {MAX_QUERY_LIMIT}"
        )));
    }
    if let Some(channel) = query.channel {
        if !(1..=2).contains(&channel) {
            return Err(ApiError::bad_request("channel must be 1 or 2"));
        }
    }
    let id = query
        .id
        .as_deref()
        .map(parse_can_id)
        .transpose()
        .map_err(ApiError::bad_request)?;
    let result = state
        .backend
        .messages(limit, id, query.channel)
        .map_err(ApiError::internal)?;
    Ok(Json(result))
}

pub(super) async fn delete_messages(
    State(state): State<ControlApiState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let cleared = state.backend.clear_messages().map_err(ApiError::internal)?;
    Ok(Json(serde_json::json!({ "cleared": cleared })))
}

#[derive(Deserialize)]
pub(super) struct WaitForMessageRequest {
    pub(super) channel: Option<u8>,
    pub(super) id: serde_json::Value,
    pub(super) data: Option<Vec<u8>>,
    pub(super) timeout_ms: Option<u64>,
    #[serde(default)]
    pub(super) is_isotp: bool,
    pub(super) tx_id: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) is_fd: bool,
}

#[derive(Serialize)]
pub(super) struct WaitForMessageResponse {
    pub(super) found: bool,
    pub(super) timestamp_ms: u64,
}

pub(super) async fn wait_for_message(
    State(state): State<ControlApiState>,
    Json(request): Json<WaitForMessageRequest>,
) -> Result<Json<WaitForMessageResponse>, ApiError> {
    if let Some(channel) = request.channel {
        if !(1..=2).contains(&channel) {
            return Err(ApiError::bad_request("channel must be 1 or 2"));
        }
    }
    let id = parse_can_id_value(&request.id).map_err(ApiError::bad_request)?;
    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(1_000));
    let stats = state.backend.stats();

    if request.is_isotp {
        let channel = request.channel.unwrap_or(1);
        let tx_id = match request.tx_id.as_ref() {
            Some(val) => parse_can_id_value(val).map_err(ApiError::bad_request)?,
            None => id.saturating_sub(8),
        };
        let expected_data = request.data;
        let is_fd = request.is_fd;
        let endpoint = state
            .backend
            .register_script_endpoint()
            .map_err(ApiError::internal)?;
        let timestamp_ms = tokio::task::spawn_blocking(move || {
            let cancel = AtomicBool::new(false);
            match receive_isotp_payload_endpoint(
                &endpoint, &cancel, channel, is_fd, tx_id, id, timeout,
            ) {
                Ok(payload)
                    if expected_data
                        .as_deref()
                        .is_none_or(|expected| payload.as_slice() == expected) =>
                {
                    ((stats.elapsed_sec() * 1000.0).round() as u64).max(1)
                }
                _ => 0,
            }
        })
        .await
        .map_err(|e| ApiError::internal(format!("Wait task failed: {e}")))?;

        return Ok(Json(WaitForMessageResponse {
            found: timestamp_ms > 0,
            timestamp_ms,
        }));
    }

    let expected_data = request.data;
    let channel = request.channel;
    let endpoint = state.backend.register_script_endpoint().ok();
    let timestamp_ms = tokio::task::spawn_blocking(move || match endpoint {
        Some(endpoint) => wait_for_can_message_on_endpoint(
            &endpoint,
            &stats,
            channel,
            id,
            expected_data.as_deref(),
            timeout,
        ),
        None => 0,
    })
    .await
    .map_err(|e| ApiError::internal(format!("Wait task failed: {e}")))?;

    Ok(Json(WaitForMessageResponse {
        found: timestamp_ms > 0,
        timestamp_ms,
    }))
}

fn wait_for_can_message_on_endpoint(
    endpoint: &ScriptEndpoint,
    stats: &SharedStats,
    channel: Option<u8>,
    id: u32,
    expected_data: Option<&[u8]>,
    timeout: Duration,
) -> u64 {
    let deadline = Instant::now() + timeout;
    let mut timestamp_ms = 0;

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(20));

        match endpoint.receive_timeout(slice) {
            ReceiveOutcome::Frame(msg)
                if msg.id == id
                    && channel.is_none_or(|ch| msg.channel == ch)
                    && expected_data.is_none_or(|expected| msg.data.as_slice() == expected) =>
            {
                timestamp_ms = ((stats.elapsed_sec() * 1000.0).round() as u64).max(1);
                break;
            }
            ReceiveOutcome::Frame(_) | ReceiveOutcome::Timeout => {}
            ReceiveOutcome::Closed(_) => break,
        }
    }

    endpoint.close();
    timestamp_ms
}
