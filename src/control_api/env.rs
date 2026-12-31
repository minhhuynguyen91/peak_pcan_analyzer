use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;

use super::{ApiError, ControlApiState};
use crate::panel::{EnvVar, EnvVarStore, EnvVarType};

#[derive(Deserialize)]
pub(super) struct SetEnvRequest {
    pub(super) value: serde_json::Value,
}

pub(super) async fn get_env(State(state): State<ControlApiState>) -> Json<EnvVarStore> {
    let guard = state.env_vars.lock().expect("env store lock is poisoned");
    Json(guard.clone())
}

pub(super) async fn set_env(
    State(state): State<ControlApiState>,
    Path(name): Path<String>,
    Json(payload): Json<SetEnvRequest>,
) -> Result<Json<EnvVar>, ApiError> {
    let value = json_value_to_env_var(&payload.value)?;
    let mut guard = state
        .env_vars
        .lock()
        .map_err(|_| ApiError::internal("env store lock is poisoned"))?;
    let (var, changed) = if let Some(var) = guard.get_mut(&name) {
        let changed = var.set_value_preserving_type(value);
        (var.clone(), changed)
    } else {
        let var = EnvVar::new(value);
        guard.insert(name.clone(), var.clone());
        (var, true)
    };
    drop(guard);
    if changed {
        state
            .backend
            .stats()
            .notify_env_var_changed(&name)
            .map_err(ApiError::internal)?;
    }
    Ok(Json(var))
}

fn json_value_to_env_var(value: &serde_json::Value) -> Result<EnvVarType, ApiError> {
    match value {
        serde_json::Value::String(s) => Ok(EnvVarType::String(s.clone())),
        serde_json::Value::Bool(b) => Ok(EnvVarType::Bool(*b)),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(EnvVarType::Int(i))
            } else if let Some(u) = n.as_u64() {
                Ok(EnvVarType::Int(u as i64))
            } else if let Some(f) = n.as_f64() {
                Ok(EnvVarType::Float(f))
            } else {
                Err(ApiError::bad_request(
                    "env value must be a number, string, or boolean",
                ))
            }
        }
        _ => Err(ApiError::bad_request(
            "env value must be a number, string, or boolean",
        )),
    }
}
