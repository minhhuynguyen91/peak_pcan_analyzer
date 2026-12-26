use axum::extract::State;
use axum::Json;
use serde::Serialize;

use super::{ApiError, ControlApiState, SimulationSnapshot};
use crate::script_engine::ScriptEntry;

#[derive(Serialize)]
pub(super) struct HealthResponse {
    ok: bool,
    version: &'static str,
}

pub(super) async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[derive(Serialize)]
pub(super) struct ScriptStatus {
    name: String,
    path: Option<String>,
    is_running: bool,
    last_status: String,
}

#[derive(Serialize)]
pub(super) struct StatusResponse {
    sim_running: bool,
    bus_stats: SimulationSnapshot,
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

pub(super) async fn status(
    State(state): State<ControlApiState>,
) -> Result<Json<StatusResponse>, ApiError> {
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
pub(super) struct SimulationResponse {
    sim_running: bool,
    stopped_scripts: usize,
}

pub(super) async fn start_simulation(
    State(state): State<ControlApiState>,
) -> Result<Json<SimulationResponse>, ApiError> {
    state.backend.start().map_err(ApiError::internal)?;
    Ok(Json(SimulationResponse {
        sim_running: true,
        stopped_scripts: 0,
    }))
}

pub(super) async fn stop_simulation(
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
