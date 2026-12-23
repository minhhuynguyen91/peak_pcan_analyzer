use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use axum::extract::{Query, Request, State};
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::script_engine::{ScriptController, ScriptEntry};
use crate::state::{CanMessage, SharedStats, WorkerCommand};

const MAX_CAPTURED_MESSAGES: usize = 10_000;
const MAX_QUERY_LIMIT: usize = 10_000;
const MAX_CAN_ID: u32 = 0x1FFF_FFFF;

pub type SharedScriptController = Arc<Mutex<ScriptController>>;

#[derive(Clone, Debug, Serialize)]
pub struct CapturedCanFrame {
    pub timestamp_ms: u64,
    pub channel: u8,
    pub id: u32,
    pub is_fd: bool,
    pub dlc: usize,
    pub data: Vec<u8>,
    pub direction: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct SimulationSnapshot {
    pub sim_running: bool,
    pub tx_frames: u64,
    pub rx_frames: u64,
    pub frames_captured: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct MessageQuery {
    pub messages: Vec<CapturedCanFrame>,
    pub count: usize,
}

pub trait SimulationBackend: Send + Sync {
    fn start(&self) -> Result<(), String>;
    fn stop(&self) -> Result<(), String>;
    fn snapshot(&self) -> Result<SimulationSnapshot, String>;
    fn send_frame(&self, channel: u8, id: u32, is_fd: bool, data: Vec<u8>) -> Result<(), String>;
    fn messages(
        &self,
        limit: usize,
        id: Option<u32>,
        channel: Option<u8>,
    ) -> Result<MessageQuery, String>;
    fn clear_messages(&self) -> Result<usize, String>;
    fn script_command_sender(&self) -> mpsc::UnboundedSender<WorkerCommand>;
    fn stats(&self) -> Arc<SharedStats>;
}

#[derive(Default)]
struct SimulationState {
    sim_running: bool,
    started_at: Option<Instant>,
    tx_frames: u64,
    rx_frames: u64,
    messages: VecDeque<CapturedCanFrame>,
}

pub struct VirtualCanBackend {
    command_tx: mpsc::UnboundedSender<WorkerCommand>,
    state: Arc<Mutex<SimulationState>>,
    stats: Arc<SharedStats>,
}

impl VirtualCanBackend {
    pub fn new(stats: Arc<SharedStats>) -> Arc<Self> {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let state = Arc::new(Mutex::new(SimulationState::default()));
        spawn_virtual_worker(command_rx, Arc::clone(&state), Arc::clone(&stats));

        Arc::new(Self {
            command_tx,
            state,
            stats,
        })
    }

    fn validate_frame(channel: u8, id: u32, is_fd: bool, data: &[u8]) -> Result<(), String> {
        validate_frame(channel, id, is_fd, data)
    }
}

impl SimulationBackend for VirtualCanBackend {
    fn start(&self) -> Result<(), String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        if !state.sim_running {
            state.sim_running = true;
            state.started_at = Some(Instant::now());
            state.tx_frames = 0;
            state.rx_frames = 0;
            self.stats.reset_counters();
            self.stats
                .is_running
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    }

    fn stop(&self) -> Result<(), String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        state.sim_running = false;
        state.started_at = None;
        self.stats
            .is_running
            .store(false, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    fn snapshot(&self) -> Result<SimulationSnapshot, String> {
        let state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        Ok(SimulationSnapshot {
            sim_running: state.sim_running,
            tx_frames: state.tx_frames,
            rx_frames: state.rx_frames,
            frames_captured: state.messages.len(),
        })
    }

    fn send_frame(&self, channel: u8, id: u32, is_fd: bool, data: Vec<u8>) -> Result<(), String> {
        Self::validate_frame(channel, id, is_fd, &data)?;
        let state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        if !state.sim_running {
            return Err("simulation is stopped; start it before sending frames".to_string());
        }
        self.command_tx
            .send(WorkerCommand::SendCustomFrame {
                channel,
                id,
                is_extended: id > 0x7FF,
                is_fd,
                data,
            })
            .map_err(|_| "Virtual simulation worker is unavailable".to_string())
    }

    fn messages(
        &self,
        limit: usize,
        id: Option<u32>,
        channel: Option<u8>,
    ) -> Result<MessageQuery, String> {
        let state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        let mut messages: Vec<_> = state
            .messages
            .iter()
            .filter(|message| id.is_none_or(|id| message.id == id))
            .filter(|message| channel.is_none_or(|channel| message.channel == channel))
            .cloned()
            .collect();
        let count = messages.len();
        if messages.len() > limit {
            messages.drain(..messages.len() - limit);
        }
        Ok(MessageQuery { messages, count })
    }

    fn clear_messages(&self) -> Result<usize, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Virtual simulation state lock is poisoned".to_string())?;
        let cleared = state.messages.len();
        state.messages.clear();
        Ok(cleared)
    }

    fn script_command_sender(&self) -> mpsc::UnboundedSender<WorkerCommand> {
        self.command_tx.clone()
    }

    fn stats(&self) -> Arc<SharedStats> {
        Arc::clone(&self.stats)
    }
}

fn spawn_virtual_worker(
    mut command_rx: mpsc::UnboundedReceiver<WorkerCommand>,
    state: Arc<Mutex<SimulationState>>,
    stats: Arc<SharedStats>,
) {
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Failed to build virtual CAN runtime");
        runtime.block_on(async move {
            while let Some(command) = command_rx.recv().await {
                if let WorkerCommand::SendCustomFrame {
                    channel,
                    id,
                    is_fd,
                    data,
                    ..
                } = command
                {
                    if VirtualCanBackend::validate_frame(channel, id, is_fd, &data).is_err() {
                        continue;
                    }
                    let Ok(mut state) = state.lock() else {
                        continue;
                    };
                    if !state.sim_running {
                        continue;
                    }

                    state.tx_frames += 1;
                    state.rx_frames += 1;
                    let timestamp_ms = state
                        .started_at
                        .map_or(0, |started_at| started_at.elapsed().as_millis() as u64);
                    let frame = CapturedCanFrame {
                        timestamp_ms,
                        channel,
                        id,
                        is_fd,
                        dlc: data.len(),
                        data: data.clone(),
                        direction: "loopback",
                    };
                    if state.messages.len() == MAX_CAPTURED_MESSAGES {
                        state.messages.pop_front();
                    }
                    state.messages.push_back(frame);
                    match channel {
                        1 => {
                            stats
                                .can1_tx
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            stats
                                .can1_rx
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        2 => {
                            stats
                                .can2_tx
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            stats
                                .can2_rx
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        _ => continue,
                    }
                    let _ = stats.publish_script_message(CanMessage {
                        id,
                        dlc: data.len(),
                        data,
                        channel,
                    });
                }
            }
        });
    });
}

#[derive(Clone)]
pub struct ControlApiState {
    pub scripts: SharedScriptController,
    pub backend: Arc<dyn SimulationBackend>,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: String,
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ErrorResponse {
                error: self.message,
            }),
        )
            .into_response()
    }
}

pub fn bind_loopback(port: u16) -> io::Result<TcpListener> {
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let listener = TcpListener::bind(address)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

pub fn generate_token() -> Result<String, rand::Error> {
    let mut bytes = [0u8; 32];
    OsRng.try_fill_bytes(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn serve_blocking(
    listener: TcpListener,
    state: ControlApiState,
    token: String,
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(io::Error::other)?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::from_std(listener)?;
        axum::serve(listener, router(state, token)).await
    })
}

pub fn spawn_server(listener: TcpListener, state: ControlApiState, token: String) {
    thread::spawn(move || {
        if let Err(error) = serve_blocking(listener, state, token) {
            eprintln!("Control API server stopped: {error}");
        }
    });
}

fn router(state: ControlApiState, token: String) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/status", get(status))
        .route("/sim/start", post(start_simulation))
        .route("/sim/stop", post(stop_simulation))
        .route("/scripts/run", post(run_script))
        .route("/scripts/stop", post(stop_script))
        .route("/can/send", post(send_frame))
        .route("/can/messages", get(get_messages).delete(delete_messages))
        .with_state(state)
        .layer(middleware::from_fn_with_state(token, require_bearer_token))
}

async fn require_bearer_token(
    State(token): State<String>,
    request: Request,
    next: Next,
) -> Response {
    let authorized = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|candidate| constant_time_eq(candidate.as_bytes(), token.as_bytes()));
    if authorized {
        next.run(request).await
    } else {
        let mut response = (
            StatusCode::UNAUTHORIZED,
            Json(ErrorResponse {
                error: "missing or invalid bearer token".to_string(),
            }),
        )
            .into_response();
        response.headers_mut().insert(
            WWW_AUTHENTICATE,
            "Bearer".parse().expect("static header value"),
        );
        response
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        difference |= (left.get(index).copied().unwrap_or(0)
            ^ right.get(index).copied().unwrap_or(0)) as usize;
    }
    difference == 0
}

#[derive(Serialize)]
struct HealthResponse {
    ok: bool,
    version: &'static str,
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[derive(Serialize)]
struct ScriptStatus {
    name: String,
    path: Option<String>,
    is_running: bool,
    last_status: String,
}

#[derive(Serialize)]
struct StatusResponse {
    sim_running: bool,
    bus_stats: crate::control_api::SimulationSnapshot,
    scripts: Vec<ScriptStatus>,
}

fn script_status(entry: &ScriptEntry) -> Result<ScriptStatus, ApiError> {
    let last_status = entry
        .last_status
        .lock()
        .map_err(|_| ApiError::internal("script status lock is poisoned"))?
        .clone();
    Ok(ScriptStatus {
        name: entry.name.clone(),
        path: entry
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        is_running: entry.is_running.load(std::sync::atomic::Ordering::Relaxed),
        last_status,
    })
}

async fn status(State(state): State<ControlApiState>) -> Result<Json<StatusResponse>, ApiError> {
    let bus_stats = state.backend.snapshot().map_err(ApiError::internal)?;
    let scripts = state
        .scripts
        .lock()
        .map_err(|_| ApiError::internal("script controller lock is poisoned"))?
        .scripts
        .iter()
        .map(script_status)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(StatusResponse {
        sim_running: bus_stats.sim_running,
        bus_stats,
        scripts,
    }))
}

#[derive(Serialize)]
struct SimulationResponse {
    sim_running: bool,
    stopped_scripts: usize,
}

async fn start_simulation(
    State(state): State<ControlApiState>,
) -> Result<Json<SimulationResponse>, ApiError> {
    state.backend.start().map_err(ApiError::internal)?;
    Ok(Json(SimulationResponse {
        sim_running: true,
        stopped_scripts: 0,
    }))
}

async fn stop_simulation(
    State(state): State<ControlApiState>,
) -> Result<Json<SimulationResponse>, ApiError> {
    let script_count = {
        let scripts = state
            .scripts
            .lock()
            .map_err(|_| ApiError::internal("script controller lock is poisoned"))?;
        let active = scripts
            .scripts
            .iter()
            .filter(|script| script.is_running.load(std::sync::atomic::Ordering::Relaxed))
            .count();
        for script in &scripts.scripts {
            script.stop();
        }
        active
    };
    state.backend.stop().map_err(ApiError::internal)?;
    Ok(Json(SimulationResponse {
        sim_running: false,
        stopped_scripts: script_count,
    }))
}

#[derive(Deserialize)]
struct RunScriptRequest {
    name: String,
    code: Option<String>,
    path: Option<String>,
}

#[derive(Serialize)]
struct RunScriptResponse {
    name: String,
    path: Option<String>,
    is_running: bool,
    last_status: String,
}

async fn run_script(
    State(state): State<ControlApiState>,
    Json(request): Json<RunScriptRequest>,
) -> Result<Json<RunScriptResponse>, ApiError> {
    if request.name.trim().is_empty() {
        return Err(ApiError::bad_request("name must not be empty"));
    }
    if !state
        .backend
        .snapshot()
        .map_err(ApiError::internal)?
        .sim_running
    {
        return Err(ApiError::conflict(
            "simulation is stopped; start it before running scripts",
        ));
    }

    let path = request
        .path
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(&request.name));
    let code = match request.code {
        Some(code) => code,
        None => std::fs::read_to_string(&path)
            .map_err(|error| ApiError::bad_request(format!("could not read script: {error}")))?,
    };

    let mut scripts = state
        .scripts
        .lock()
        .map_err(|_| ApiError::internal("script controller lock is poisoned"))?;
    if scripts.scripts.iter().any(|script| {
        script.path.as_ref() == Some(&path)
            && script.is_running.load(std::sync::atomic::Ordering::Relaxed)
    }) {
        return Err(ApiError::conflict(format!(
            "script '{}' is already running",
            request.name
        )));
    }
    let script_index = scripts.add_or_reload_script(path, code);
    let script = scripts
        .scripts
        .get_mut(script_index)
        .ok_or_else(|| ApiError::internal("script controller returned an invalid index"))?;
    script.name = request.name;
    script.start(state.backend.script_command_sender(), state.backend.stats());
    let response = RunScriptResponse {
        name: script.name.clone(),
        path: script
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        is_running: script.is_running.load(std::sync::atomic::Ordering::Relaxed),
        last_status: script
            .last_status
            .lock()
            .map_err(|_| ApiError::internal("script status lock is poisoned"))?
            .clone(),
    };
    Ok(Json(response))
}

#[derive(Deserialize)]
struct StopScriptRequest {
    name: String,
}

#[derive(Serialize)]
struct StopScriptResponse {
    stopped: Vec<String>,
}

async fn stop_script(
    State(state): State<ControlApiState>,
    Json(request): Json<StopScriptRequest>,
) -> Result<Json<StopScriptResponse>, ApiError> {
    let scripts = state
        .scripts
        .lock()
        .map_err(|_| ApiError::internal("script controller lock is poisoned"))?;
    let mut stopped = Vec::new();
    for script in &scripts.scripts {
        if request.name == "*" || script.name == request.name {
            if script.is_running.load(std::sync::atomic::Ordering::Relaxed) {
                script.stop();
                stopped.push(script.name.clone());
            }
        }
    }
    if stopped.is_empty() && request.name != "*" {
        return Err(ApiError::not_found(format!(
            "no running script named '{}'",
            request.name
        )));
    }
    Ok(Json(StopScriptResponse { stopped }))
}

#[derive(Deserialize)]
struct SendFrameRequest {
    channel: u8,
    id: u32,
    is_fd: bool,
    data: Vec<u8>,
}

#[derive(Serialize)]
struct SendFrameResponse {
    accepted: bool,
}

async fn send_frame(
    State(state): State<ControlApiState>,
    Json(request): Json<SendFrameRequest>,
) -> Result<Json<SendFrameResponse>, ApiError> {
    VirtualCanBackend::validate_frame(request.channel, request.id, request.is_fd, &request.data)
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
struct MessagesQuery {
    limit: Option<usize>,
    id: Option<String>,
    channel: Option<u8>,
}

async fn get_messages(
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

async fn delete_messages(
    State(state): State<ControlApiState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let cleared = state.backend.clear_messages().map_err(ApiError::internal)?;
    Ok(Json(serde_json::json!({ "cleared": cleared })))
}

fn parse_can_id(value: &str) -> Result<u32, String> {
    let (radix, digits) = if let Some(digits) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        (16, digits)
    } else {
        (10, value)
    };
    let id = u32::from_str_radix(digits, radix)
        .map_err(|_| "id must be a decimal or 0x-prefixed CAN ID".to_string())?;
    if id > MAX_CAN_ID {
        return Err(format!("id must fit in 29 bits (maximum 0x{MAX_CAN_ID:X})"));
    }
    Ok(id)
}

fn validate_frame(channel: u8, id: u32, is_fd: bool, data: &[u8]) -> Result<(), String> {
    if !(1..=2).contains(&channel) {
        return Err("channel must be 1 or 2".to_string());
    }
    if id > MAX_CAN_ID {
        return Err(format!("id must fit in 29 bits (maximum 0x{MAX_CAN_ID:X})"));
    }
    if data.len() > if is_fd { 64 } else { 8 } {
        return Err(if is_fd {
            "CAN FD payload cannot exceed 64 bytes".to_string()
        } else {
            "classic CAN payload cannot exceed 8 bytes".to_string()
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_only_to_loopback() {
        let listener = bind_loopback(0).unwrap();
        assert_eq!(
            listener.local_addr().unwrap().ip(),
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        );
    }

    #[test]
    fn parses_decimal_and_hex_ids_with_29_bit_limit() {
        assert_eq!(parse_can_id("0x120").unwrap(), 0x120);
        assert_eq!(parse_can_id("288").unwrap(), 288);
        assert!(parse_can_id("0x20000000").is_err());
    }

    #[test]
    fn virtual_backend_loops_back_only_while_running() {
        let stats = Arc::new(SharedStats::default());
        let backend = VirtualCanBackend::new(Arc::clone(&stats));
        assert!(backend.send_frame(1, 0x120, false, vec![1]).is_err());

        backend.start().unwrap();
        backend.send_frame(1, 0x120, false, vec![1, 2]).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if backend.messages(10, None, None).unwrap().count == 1 {
                break;
            }
            assert!(Instant::now() < deadline, "virtual frame was not captured");
            thread::sleep(std::time::Duration::from_millis(5));
        }
        let messages = backend.messages(10, Some(0x120), Some(1)).unwrap();
        assert_eq!(messages.messages[0].direction, "loopback");
        assert_eq!(messages.messages[0].data, vec![1, 2]);
        backend.stop().unwrap();
        assert!(backend.send_frame(1, 0x120, false, vec![3]).is_err());
    }

    #[test]
    fn virtual_backend_rejects_invalid_frames() {
        let backend = VirtualCanBackend::new(Arc::new(SharedStats::default()));
        backend.start().unwrap();
        assert!(backend.send_frame(3, 0x120, false, vec![]).is_err());
        assert!(backend.send_frame(1, 0x2000_0000, false, vec![]).is_err());
        assert!(backend.send_frame(1, 0x120, false, vec![0; 9]).is_err());
        assert!(backend.send_frame(1, 0x120, true, vec![0; 65]).is_err());
    }
}
