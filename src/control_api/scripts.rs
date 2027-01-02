use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::{ApiError, ControlApiState};
use crate::script_engine::{ScriptError, SimulationScriptRunner};

#[derive(Deserialize)]
pub(super) struct RunScriptRequest {
    name: String,
    code: Option<String>,
    path: Option<String>,
}

#[derive(Serialize)]
pub(super) struct RunScriptResponse {
    script_id: String,
    name: String,
    path: Option<String>,
    is_running: bool,
    /// `idle` | `running` | `stopped` | `failed`
    status: String,
    last_status: String,
    /// Structured failure details, present when `status == "failed"`.
    error: Option<ScriptError>,
}

pub(super) async fn run_script(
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
    if let Some(service) = state.backend.simulation_service() {
        let runner =
            SimulationScriptRunner::new(service, state.backend.stats(), state.scripts.clone());
        if let Err(error) = runner.start(script) {
            script.stop();
            return Err(ApiError::conflict(error.to_string()));
        }
    } else {
        script.start(
            state.backend.script_command_sender(),
            state.backend.stats(),
            state.scripts.clone(),
        );
    }
    let script_state = script.status();
    let response = RunScriptResponse {
        script_id: script_id_for(script_index),
        name: script.name.clone(),
        path: script
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        is_running: script.is_running.load(std::sync::atomic::Ordering::Relaxed),
        status: script_state.as_str().to_string(),
        error: script_state.error().cloned(),
        last_status: script
            .last_status
            .lock()
            .map_err(|_| ApiError::internal("script status lock is poisoned"))?
            .clone(),
    };
    Ok(Json(response))
}

/// Stable identifier for a script tab, used by external test suites.
pub(super) fn script_id_for(index: usize) -> String {
    format!("tab_{index}")
}

#[derive(Deserialize)]
pub(super) struct StopScriptRequest {
    name: String,
}

#[derive(Serialize)]
pub(super) struct StopScriptResponse {
    stopped: Vec<String>,
}

pub(super) async fn stop_script(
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
