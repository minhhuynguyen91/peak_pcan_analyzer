use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dbc::DbcDatabase;
use crate::filter::AnalysisFilter;
use crate::ui::PcanProFdApp;

#[derive(Serialize, Deserialize)]
pub struct SessionConfig {
    pub version: u32,
    pub can1_enabled: bool,
    pub can2_enabled: bool,
    pub can1_bitrate: String,
    pub can2_bitrate: String,
    pub dbc_path: Option<PathBuf>,
    pub filter: AnalysisFilter,
}

impl SessionConfig {
    pub fn from_app(app: &PcanProFdApp) -> Self {
        Self {
            version: 1,
            can1_enabled: app.can1_enabled,
            can2_enabled: app.can2_enabled,
            can1_bitrate: app.can1_bitrate.clone(),
            can2_bitrate: app.can2_bitrate.clone(),
            dbc_path: app.dbc.loaded_file_path.clone(),
            filter: app.filter.clone(),
        }
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize session: {e}"))?;
        fs::write(path, json).map_err(|e| format!("Failed to write session file: {e}"))
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read session file: {e}"))?;
        serde_json::from_str(&content)
            .map_err(|e| format!("Invalid session file format: {e}"))
    }

    pub fn apply_to_app(self, app: &mut PcanProFdApp) {
        app.can1_enabled = self.can1_enabled;
        app.can2_enabled = self.can2_enabled;
        app.can1_bitrate = self.can1_bitrate;
        app.can2_bitrate = self.can2_bitrate;
        app.filter = self.filter;

        // Automatically reload the linked .dbc file if it still exists
        if let Some(dbc_path) = self.dbc_path {
            match DbcDatabase::load_from_path(&dbc_path) {
                Ok(db) => {
                    app.dbc = db;
                    app.dbc_error = None;
                }
                Err(e) => {
                    app.dbc_error = Some(format!("Saved DBC could not be reloaded: {e}"));
                }
            }
        }
    }
}
