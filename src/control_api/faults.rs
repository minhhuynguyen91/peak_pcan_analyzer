use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::{ensure_gui_route_unavailable, parse_can_id_value, ApiError, ControlApiState};
use crate::tx_generator::fault::{FaultKind, FaultRule, InjectionDuration};

#[derive(Serialize)]
pub(super) struct FaultListResponse {
    master_enabled: bool,
    active_count: usize,
    total_injected: u64,
    rules: Vec<FaultRule>,
}

pub(super) async fn list_faults(
    State(state): State<ControlApiState>,
) -> Result<Json<FaultListResponse>, ApiError> {
    ensure_gui_route_unavailable(&state)?;
    let stats = state.backend.stats();
    let store = stats
        .faults
        .lock()
        .map_err(|_| ApiError::internal("fault rule store lock is poisoned"))?;
    Ok(Json(FaultListResponse {
        master_enabled: store.master_enabled,
        active_count: store.active_count(),
        total_injected: store.total_injected,
        rules: store.rules.clone(),
    }))
}

fn default_channel() -> u8 {
    1
}

#[derive(Deserialize)]
pub(super) struct CreateFaultRequest {
    /// Optional label; defaults to `<FaultType> @ 0x<ID>`.
    name: Option<String>,
    #[serde(default = "default_channel")]
    channel: u8,
    target_can_id: serde_json::Value,
    /// Defaults to `true` for 29-bit IDs (> 0x7FF).
    is_extended: Option<bool>,
    kind: FaultKind,
    /// Defaults to `Continuous`.
    duration: Option<InjectionDuration>,
    /// Armed immediately when true (default).
    enabled: Option<bool>,
}

#[derive(Serialize)]
pub(super) struct CreateFaultResponse {
    rule: FaultRule,
    active_count: usize,
}

pub(super) async fn create_fault(
    State(state): State<ControlApiState>,
    Json(request): Json<CreateFaultRequest>,
) -> Result<Json<CreateFaultResponse>, ApiError> {
    ensure_gui_route_unavailable(&state)?;
    if !(1..=2).contains(&request.channel) {
        return Err(ApiError::bad_request("channel must be 1 or 2"));
    }
    let target_can_id =
        parse_can_id_value(&request.target_can_id).map_err(ApiError::bad_request)?;
    let is_extended = request.is_extended.unwrap_or(target_can_id > 0x7FF);
    let duration = request.duration.unwrap_or(InjectionDuration::Continuous);
    let name = request
        .name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| format!("{} @ 0x{:X}", request.kind.short_name(), target_can_id));

    let stats = state.backend.stats();
    let mut store = stats
        .faults
        .lock()
        .map_err(|_| ApiError::internal("fault rule store lock is poisoned"))?;
    let id = store.allocate_id();
    let mut rule = FaultRule::new(
        id,
        name,
        request.channel,
        target_can_id,
        is_extended,
        request.kind,
        duration,
    );
    if request.enabled.unwrap_or(true) {
        rule.arm();
    }
    let response_rule = rule.clone();
    store.rules.push(rule);
    let active_count = store.active_count();
    Ok(Json(CreateFaultResponse {
        rule: response_rule,
        active_count,
    }))
}

#[derive(Serialize)]
pub(super) struct ClearFaultsResponse {
    disarmed: usize,
    cleared: usize,
}

/// Emergency stop + clear: disarms every armed rule, then removes all rules.
pub(super) async fn clear_faults(
    State(state): State<ControlApiState>,
) -> Result<Json<ClearFaultsResponse>, ApiError> {
    ensure_gui_route_unavailable(&state)?;
    let stats = state.backend.stats();
    let mut store = stats
        .faults
        .lock()
        .map_err(|_| ApiError::internal("fault rule store lock is poisoned"))?;
    let disarmed = store.stop_all();
    let cleared = store.rules.len();
    store.clear();
    Ok(Json(ClearFaultsResponse { disarmed, cleared }))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_api::{SimulationBackend, VirtualCanBackend};
    use crate::script_engine::ScriptController;
    use crate::state::SharedStats;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn test_state(backend: Arc<VirtualCanBackend>) -> ControlApiState {
        ControlApiState {
            scripts: Arc::new(Mutex::new(ScriptController::default())),
            backend,
            env_vars: Arc::default(),
        }
    }

    #[tokio::test]
    async fn cyclic_tx_with_corrupt_crc_rule_corrupts_captured_frames_on_virtual_bus() {
        let stats = Arc::new(SharedStats::default());
        let backend = VirtualCanBackend::new(Arc::clone(&stats));
        backend.start().unwrap();

        // Configure a cyclic TX frame on Channel A with a known payload.
        {
            let mut tx_list = stats.tx_list.lock().unwrap();
            let entry = &mut tx_list.can1_entries[0];
            entry.id = 0x321;
            entry.id_input = "0x321".to_string();
            entry.is_extended = false;
            entry.is_fd = false;
            entry.dlc = 8;
            entry.data = vec![0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0xC0];
            entry.data_input = "10 20 30 40 50 60 70 C0".to_string();
            entry.cycle_ms = 5;
            entry.cyclic_active = true;
            entry.last_sent = None;
        }

        let state = test_state(backend.clone());
        let Json(created) = create_fault(
            State(state.clone()),
            Json(CreateFaultRequest {
                name: Some("CRC invert".to_string()),
                channel: 1,
                target_can_id: serde_json::json!("0x321"),
                is_extended: Some(false),
                kind: FaultKind::CorruptCrc {
                    byte_index: 7,
                    xor_mask: 0xFF,
                },
                duration: None,
                enabled: Some(true),
            }),
        )
        .await
        .unwrap();
        assert!(created.rule.enabled);
        assert_eq!(created.active_count, 1);

        // Capture at least 5 cyclic frames dispatched *after* the rule was armed.
        backend.clear_messages().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let query = loop {
            let query = backend.messages(50, Some(0x321), Some(1)).unwrap();
            if query.count >= 5 {
                break query;
            }
            assert!(
                Instant::now() < deadline,
                "virtual bus did not capture 5 cyclic frames"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        };

        for frame in query.messages.iter().take(5) {
            assert_eq!(frame.data.len(), 8);
            assert_eq!(
                frame.data[7],
                0xC0 ^ 0xFF,
                "CRC byte must be corrupted by the armed rule"
            );
            assert_eq!(
                &frame.data[..7],
                &[0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70],
                "the rest of the payload must match the valid frame"
            );
        }

        // Telemetry + trace badge reflect the injection.
        {
            let store = stats.faults.lock().unwrap();
            assert!(store.total_injected >= 5);
            assert_eq!(store.rules[0].injected_count, store.total_injected);
        }
        {
            let trace = stats.trace_frames.lock().unwrap();
            let tagged = trace
                .iter()
                .filter(|frame| frame.fault_tagged && frame.id == 0x321)
                .count();
            assert!(tagged >= 5, "injected TX frames must be fault-tagged");
        }

        // Cleanup: stop the cyclic TX pump before the backend stops.
        stats.tx_list.lock().unwrap().can1_entries[0].cyclic_active = false;
        let Json(cleared) = clear_faults(State(state)).await.unwrap();
        assert_eq!(cleared.disarmed, 1);
        assert_eq!(cleared.cleared, 1);
        backend.stop().unwrap();
    }
    #[tokio::test]
    async fn list_and_create_fault_endpoints_round_trip_and_validate_input() {
        let stats = Arc::new(SharedStats::default());
        let backend = VirtualCanBackend::new(Arc::clone(&stats));
        backend.start().unwrap();
        let state = test_state(backend);

        let Json(created) = create_fault(
            State(state.clone()),
            Json(CreateFaultRequest {
                name: None,
                channel: 2,
                target_can_id: serde_json::json!("0x1ABCDEF"),
                is_extended: None,
                kind: FaultKind::DlcMismatch { forced_dlc: 3 },
                duration: Some(InjectionDuration::shot(2)),
                enabled: Some(false),
            }),
        )
        .await
        .unwrap();
        assert_eq!(created.rule.channel, 2);
        assert!(created.rule.is_extended);
        assert!(
            !created.rule.enabled,
            "enabled=false creates a disarmed rule"
        );
        assert_eq!(created.active_count, 0);

        let Json(list) = list_faults(State(state.clone())).await.unwrap();
        assert!(list.master_enabled);
        assert_eq!(list.rules.len(), 1);
        assert_eq!(list.rules[0].name, "DLC Mismatch @ 0x1ABCDEF");
        assert_eq!(
            list.rules[0].duration,
            InjectionDuration::ShotCount {
                remaining: 2,
                total: 2
            }
        );

        // Invalid channel / oversized id are rejected with 400.
        assert!(create_fault(
            State(state.clone()),
            Json(CreateFaultRequest {
                name: None,
                channel: 3,
                target_can_id: serde_json::json!("0x123"),
                is_extended: None,
                kind: FaultKind::DropFrame,
                duration: None,
                enabled: Some(true),
            }),
        )
        .await
        .is_err());
        assert!(create_fault(
            State(state),
            Json(CreateFaultRequest {
                name: None,
                channel: 1,
                target_can_id: serde_json::json!("0x20000001"),
                is_extended: None,
                kind: FaultKind::DropFrame,
                duration: None,
                enabled: Some(true),
            }),
        )
        .await
        .is_err());
    }
}
