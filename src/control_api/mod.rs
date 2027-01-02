mod backend;
mod can;
mod env;
mod faults;
mod isotp;
mod scripts;
mod system;
mod uds;

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::thread;

use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::Serialize;

use crate::panel::EnvVarStore;
use crate::script_engine::ScriptController;

pub use backend::{
    ApiBusContext, ApiBusMode, MessageQuery, SimulationBackend, SimulationSnapshot,
};

pub(super) const MAX_QUERY_LIMIT: usize = 10_000;
pub(super) const MAX_CAN_ID: u32 = 0x1FFF_FFFF;

pub type SharedScriptController = Arc<Mutex<ScriptController>>;

#[derive(Clone)]
pub struct ControlApiState {
    pub scripts: SharedScriptController,
    pub backend: Arc<dyn SimulationBackend>,
    /// Live environment variable (SysVar) store shared with the GUI and the
    /// Python script engine.
    pub env_vars: Arc<Mutex<EnvVarStore>>,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: String,
}

#[derive(Debug)]
pub(super) struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub(super) fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    pub(super) fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    pub(super) fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    pub(super) fn internal(message: impl Into<String>) -> Self {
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
        .route("/health", get(system::health))
        .route("/status", get(system::status))
        .route("/sim/start", post(system::start_simulation))
        .route("/sim/stop", post(system::stop_simulation))
        .route("/scripts/run", post(scripts::run_script))
        .route("/scripts/stop", post(scripts::stop_script))
        .route("/can/send", post(can::send_frame))
        .route(
            "/can/messages",
            get(can::get_messages).delete(can::delete_messages),
        )
        .route("/can/wait", post(can::wait_for_message))
        .route("/isotp/send", post(isotp::send_isotp))
        .route("/isotp/receive", post(isotp::receive_isotp))
        .route("/isotp/request", post(isotp::request_isotp))
        .route("/uds/run_sequence", post(uds::run_sequence))
        .route("/uds/report", post(uds::uds_report))
        .route("/trace/export", post(uds::export_trace))
        .route("/env", get(env::get_env))
        .route("/env/{name}", post(env::set_env))
        .route(
            "/faults",
            get(faults::list_faults).post(faults::create_fault),
        )
        .route("/faults/clear", post(faults::clear_faults))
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

pub(super) fn ensure_sim_running(state: &ControlApiState) -> Result<(), ApiError> {
    if !state
        .backend
        .snapshot()
        .map_err(ApiError::internal)?
        .sim_running
    {
        return Err(ApiError::conflict(
            "simulation is stopped; start it before sending frames",
        ));
    }
    Ok(())
}

pub(super) fn parse_can_id(value: &str) -> Result<u32, String> {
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

pub(super) fn parse_can_id_value(value: &serde_json::Value) -> Result<u32, String> {
    match value {
        serde_json::Value::Number(num) => {
            let id = num
                .as_u64()
                .ok_or_else(|| "id must be a non-negative integer".to_string())?;
            if id > MAX_CAN_ID as u64 {
                return Err(format!("id must fit in 29 bits (maximum 0x{MAX_CAN_ID:X})"));
            }
            Ok(id as u32)
        }
        serde_json::Value::String(text) => parse_can_id(text.trim()),
        _ => Err("id must be a decimal integer or 0x-prefixed CAN ID string".to_string()),
    }
}

pub(super) fn validate_frame(channel: u8, id: u32, is_fd: bool, data: &[u8]) -> Result<(), String> {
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

pub(super) fn validate_isotp_params(
    channel: u8,
    tx_id: u32,
    rx_id: u32,
    data: &[u8],
    require_payload: bool,
) -> Result<(), String> {
    if !(1..=2).contains(&channel) {
        return Err("channel must be 1 or 2".to_string());
    }
    if tx_id > MAX_CAN_ID || rx_id > MAX_CAN_ID {
        return Err(format!(
            "CAN IDs must fit in 29 bits (maximum 0x{MAX_CAN_ID:X})"
        ));
    }
    if require_payload && (data.is_empty() || data.len() > 4095) {
        return Err("ISO-TP payload must be between 1 and 4095 bytes".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SharedStats;
    use std::time::{Duration, Instant};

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
        let backend = ApiBusContext::headless(Arc::clone(&stats));
        assert!(backend.send_frame(1, 0x120, false, vec![1]).is_err());

        backend.start().unwrap();
        backend.send_frame(1, 0x120, false, vec![1, 2]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if backend.messages(10, None, None).unwrap().count == 1 {
                break;
            }
            assert!(Instant::now() < deadline, "virtual frame was not captured");
            thread::sleep(Duration::from_millis(5));
        }
        let messages = backend.messages(10, Some(0x120), Some(1)).unwrap();
        assert_eq!(messages.messages[0].direction, "tx");
        assert_eq!(messages.messages[0].data, vec![1, 2]);
        backend.stop().unwrap();
        assert!(backend.send_frame(1, 0x120, false, vec![3]).is_err());
    }

    #[test]
    fn virtual_backend_rejects_invalid_frames() {
        let backend = ApiBusContext::headless(Arc::new(SharedStats::default()));
        backend.start().unwrap();
        assert!(backend.send_frame(3, 0x120, false, vec![]).is_err());
        assert!(backend.send_frame(1, 0x2000_0000, false, vec![]).is_err());
        assert!(backend.send_frame(1, 0x120, false, vec![0; 9]).is_err());
        assert!(backend.send_frame(1, 0x120, true, vec![0; 65]).is_err());
    }

    #[tokio::test]
    async fn wait_for_message_route_returns_timestamp_when_matched_and_zero_on_timeout() {
        let stats = Arc::new(SharedStats::default());
        let backend = ApiBusContext::headless(Arc::clone(&stats));
        backend.start().unwrap();
        let state = ControlApiState {
            scripts: Arc::new(Mutex::new(ScriptController::default())),
            backend: backend.clone(),
            env_vars: Arc::default(),
        };

        let Json(timeout_resp) = can::wait_for_message(
            State(state.clone()),
            Json(can::WaitForMessageRequest {
                channel: Some(1),
                id: serde_json::json!("0x222"),
                data: Some(vec![0xDE, 0xAD]),
                timeout_ms: Some(30),
                is_isotp: false,
                tx_id: None,
                is_fd: false,
            }),
        )
        .await
        .unwrap();
        assert!(!timeout_resp.found);
        assert_eq!(timeout_resp.timestamp_ms, 0);

        let tx_backend = backend.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let _ = tx_backend.send_frame(1, 0x222, false, vec![0xDE, 0xAD]);
        });
        let Json(found_resp) = can::wait_for_message(
            State(state),
            Json(can::WaitForMessageRequest {
                channel: Some(1),
                id: serde_json::json!(0x222),
                data: Some(vec![0xDE, 0xAD]),
                timeout_ms: Some(1_000),
                is_isotp: false,
                tx_id: None,
                is_fd: false,
            }),
        )
        .await
        .unwrap();
        assert!(found_resp.found);
        assert!(found_resp.timestamp_ms > 0);
    }

    #[tokio::test]
    async fn isotp_send_and_receive_routes_transfer_single_frame_payload() {
        let stats = Arc::new(SharedStats::default());
        let backend = ApiBusContext::headless(Arc::clone(&stats));
        backend.start().unwrap();
        let state = ControlApiState {
            scripts: Arc::new(Mutex::new(ScriptController::default())),
            backend: backend.clone(),
            env_vars: Arc::default(),
        };

        let rx_state = state.clone();
        let rx_task = tokio::spawn(async move {
            isotp::receive_isotp(
                State(rx_state),
                Json(isotp::IsoTpReceiveRequest {
                    channel: 1,
                    tx_id: serde_json::json!("0x7E8"),
                    rx_id: serde_json::json!("0x7E0"),
                    is_fd: false,
                    timeout_ms: Some(1_000),
                }),
            )
            .await
            .unwrap()
        });

        tokio::time::sleep(Duration::from_millis(20)).await;
        let Json(send_resp) = isotp::send_isotp(
            State(state),
            Json(isotp::IsoTpSendRequest {
                channel: 1,
                tx_id: serde_json::json!("0x7E0"),
                rx_id: serde_json::json!("0x7E8"),
                is_fd: false,
                data: vec![0x22, 0xF1, 0x90],
            }),
        )
        .await
        .unwrap();
        assert!(send_resp.accepted);
        assert_eq!(send_resp.bytes_sent, 3);

        let Json(recv_resp) = rx_task.await.unwrap();
        assert!(recv_resp.received);
        assert_eq!(recv_resp.data, vec![0x22, 0xF1, 0x90]);
    }

    #[tokio::test]
    async fn env_get_and_set_endpoints() {
        use crate::panel::{EnvVarStore, EnvVarType};
        use axum::extract::{Path, State};
        use axum::Json;
        use serde_json::json;
        use std::sync::{Arc, Mutex};

        let env_vars = Arc::new(Mutex::new(EnvVarStore::new()));
        let state = ControlApiState {
            scripts: Arc::new(Mutex::new(ScriptController::default())),
            backend: ApiBusContext::headless(Arc::new(SharedStats::default())),
            env_vars: Arc::clone(&env_vars),
        };

        // POST /env/DoorOpen  {"value": 1}
        let Json(var) = env::set_env(
            State(state.clone()),
            Path("DoorOpen".to_string()),
            Json(super::env::SetEnvRequest { value: json!(1) }),
        )
        .await
        .unwrap();
        assert_eq!(var.value, EnvVarType::Int(1));

        // Store reflects the write.
        {
            let guard = env_vars.lock().unwrap();
            assert_eq!(guard["DoorOpen"].value, EnvVarType::Int(1));
        }

        // GET /env returns the store and contains the key.
        let Json(store) = env::get_env(State(state)).await;
        assert!(store.contains_key("DoorOpen"));
    }

    #[tokio::test]
    async fn api_ecu_responder_serves_gui_diagnostics_and_api_uds_on_same_session() {
        let stats = Arc::new(SharedStats::default());
        let api_context = ApiBusContext::gui(Arc::clone(&stats));
        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let scripts = Arc::new(Mutex::new(ScriptController::default()));
        let mut app = crate::ui::PcanProFdApp::new_with_control_bus(
            cmd_tx,
            Arc::clone(&stats),
            scripts,
            Some(Arc::clone(&api_context)),
        );
        app.mode = crate::ui::MeasurementMode::Simulation;
        app.start_simulation().unwrap();

        let service = api_context.simulation_service().unwrap();
        let responder_cfg = crate::ecu_responder::ResponderConfig {
            channel: 1,
            request_id: 0x7E0,
            response_id: 0x7E8,
            is_extended: false,
            is_fd: false,
            brs: false,
            st_min_ms: 0,
            block_size: 8,
            rules: vec![crate::ecu_responder::ResponderRule {
                request_hex: "22 F1 90".to_string(),
                response_hex: "62 F1 90 11 22 33".to_string(),
                delay_ms: 0,
                pending_response_hex: None,
            }],
            security: None,
        };
        let responder = crate::ecu_responder::start_responder_on_simulation(
            &service,
            Arc::clone(&stats),
            [true, true],
            responder_cfg,
        )
        .unwrap();

        // 1. GUI diagnostics handle talks to the Control API ECU responder.
        let gui_diag = app.sim_session.as_ref().unwrap().diagnostics_handle();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let gui_resp = gui_diag
            .request_uds_payload(
                &cancel,
                1,
                false,
                0x7E0,
                0x7E8,
                &[0x22, 0xF1, 0x90],
                Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(gui_resp, vec![0x62, 0xF1, 0x90, 0x11, 0x22, 0x33]);

        // 2. Control API UDS route talks to the same responder on the active GUI session.
        let state = ControlApiState {
            scripts: Arc::new(Mutex::new(ScriptController::default())),
            backend: api_context,
            env_vars: Arc::clone(&stats.env_vars),
        };
        let Json(uds_resp) = uds::run_sequence(
            State(state),
            Json(uds::UdsRunRequest {
                channel: 1,
                req_id: 0x7E0,
                resp_id: 0x7E8,
                func_req_id: 0x7DF,
                is_extended: false,
                is_fd: false,
                addressing: crate::state::UdsAddressing::Physical,
                st_min_ms: 0,
                block_size: 8,
                pad_frames: true,
                filler_byte: 0x00,
                brs: false,
                security_level: 0x01,
                ecu_variant: String::new(),
                dll_options: None,
                ecu: None,
                steps: vec![uds::UdsRunStepRequest {
                    payload_hex: "22 F1 90".to_string(),
                    expected_positive: true,
                    expected_nrc: None,
                }],
            }),
        )
        .await
        .unwrap();
        assert!(uds_resp.ok);
        assert_eq!(uds_resp.passed, 1);

        responder.stop();
        app.stop_simulation();
    }

    #[tokio::test]
    async fn api_fault_rule_applies_to_gui_api_and_script_senders_identically() {
        let stats = Arc::new(SharedStats::default());
        let api_context = ApiBusContext::gui(Arc::clone(&stats));
        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let scripts = Arc::new(Mutex::new(ScriptController::default()));
        let mut app = crate::ui::PcanProFdApp::new_with_control_bus(
            cmd_tx,
            Arc::clone(&stats),
            Arc::clone(&scripts),
            Some(Arc::clone(&api_context)),
        );
        app.mode = crate::ui::MeasurementMode::Simulation;
        app.start_simulation().unwrap();

        let state = ControlApiState {
            scripts: Arc::clone(&scripts),
            backend: api_context.clone(),
            env_vars: Arc::clone(&stats.env_vars),
        };
        let _ = faults::create_fault(
            State(state.clone()),
            Json(serde_json::from_value(serde_json::json!({
                "channel": 1,
                "target_can_id": "0x101",
                "kind": { "type": "corrupt_crc", "byte_index": 7, "xor_mask": 255 },
                "enabled": true
            }))
            .unwrap()),
        )
        .await
        .unwrap();

        // 1. GUI Quick TX -> ID 0x101 byte 7 is 0x00 ^ 0xFF = 0xFF
        app.send_quick_tx(1).unwrap();
        // 2. Control API /can/send -> ID 0x101 byte 7 is 0x10 ^ 0xFF = 0xEF
        api_context
            .send_frame(1, 0x101, false, vec![1, 2, 3, 4, 5, 6, 7, 0x10])
            .unwrap();
        // 3. Script endpoint -> ID 0x101 byte 7 is 0x20 ^ 0xFF = 0xDF
        let script_ep = api_context.register_script_endpoint().unwrap();
        script_ep
            .send_can(1, 0x101, false, vec![1, 2, 3, 4, 5, 6, 7, 0x20])
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while api_context.messages(10, Some(0x101), Some(1)).unwrap().count < 3
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(5));
        }
        let msgs = api_context.messages(10, Some(0x101), Some(1)).unwrap();
        assert_eq!(msgs.count, 3);
        assert_eq!(msgs.messages[0].data[7], 0x00 ^ 0xFF);
        assert_eq!(msgs.messages[1].data[7], 0x10 ^ 0xFF);
        assert_eq!(msgs.messages[2].data[7], 0x20 ^ 0xFF);

        app.stop_simulation();
    }
}
