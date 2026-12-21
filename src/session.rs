use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dbc::DbcDatabase;
use crate::filter::AnalysisFilter;
use crate::tx_generator::ChannelTxList;
use crate::ui::PcanProFdApp;

#[derive(Serialize, Deserialize)]
pub struct SessionConfig {
    pub version: u32,
    pub can1_enabled: bool,
    pub can2_enabled: bool,
    pub can1_bitrate: String,
    pub can2_bitrate: String,
    pub dbc_can1_path: Option<PathBuf>,
    pub dbc_can2_path: Option<PathBuf>,
    pub filter_can1: AnalysisFilter,
    pub filter_can2: AnalysisFilter,
    pub show_can1_window: bool,
    pub show_can2_window: bool,
    #[serde(default)]
    pub tx_list: ChannelTxList,
}

impl SessionConfig {
    pub fn from_app(app: &PcanProFdApp) -> Self {
        let ui_guard = app.trace_ui.lock().unwrap();
        let tx_list = app.stats.tx_list.lock().unwrap().clone();

        Self {
            version: 1,
            can1_enabled: app.can1_enabled,
            can2_enabled: app.can2_enabled,
            can1_bitrate: app.can1_bitrate.clone(),
            can2_bitrate: app.can2_bitrate.clone(),
            dbc_can1_path: ui_guard.dbc_can1.loaded_file_path.clone(),
            dbc_can2_path: ui_guard.dbc_can2.loaded_file_path.clone(),
            filter_can1: ui_guard.filter_can1.clone(),
            filter_can2: ui_guard.filter_can2.clone(),
            show_can1_window: ui_guard.show_can1_window,
            show_can2_window: ui_guard.show_can2_window,
            tx_list,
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

        if let Ok(mut tx_guard) = app.stats.tx_list.lock() {
            *tx_guard = self.tx_list;
        }

        let mut ui_guard = app.trace_ui.lock().unwrap();
        ui_guard.filter_can1 = self.filter_can1;
        ui_guard.filter_can2 = self.filter_can2;
        ui_guard.show_can1_window = self.show_can1_window;
        ui_guard.show_can2_window = self.show_can2_window;
        ui_guard.dbc_error = None;

        if let Some(path1) = self.dbc_can1_path {
            match DbcDatabase::load_from_path(&path1) {
                Ok(db) => ui_guard.dbc_can1 = db,
                Err(e) => ui_guard.dbc_error = Some(format!("CAN 1 DBC reload error: {e}")),
            }
        }

        if let Some(path2) = self.dbc_can2_path {
            match DbcDatabase::load_from_path(&path2) {
                Ok(db) => ui_guard.dbc_can2 = db,
                Err(e) => ui_guard.dbc_error = Some(format!("CAN 2 DBC reload error: {e}")),
            }
        }
    }
}
