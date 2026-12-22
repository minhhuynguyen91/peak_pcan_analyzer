use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::filter::AnalysisFilter;
use crate::state::ChannelProtocol;
use crate::tx_generator::ChannelTxList;
use crate::ui::PcanProFdApp;

#[derive(Serialize, Deserialize)]
pub struct SessionConfig {
    pub version: u32,
    pub can1_enabled: bool,
    pub can2_enabled: bool,
    #[serde(default)]
    pub can1_protocol: ChannelProtocol,
    #[serde(default)]
    pub can2_protocol: ChannelProtocol,
    pub can1_bitrate: String,
    pub can2_bitrate: String,
    #[serde(default = "default_lin_bitrate")]
    pub lin1_bitrate: u16,
    #[serde(default = "default_lin_bitrate")]
    pub lin2_bitrate: u16,
    pub dbc_can1_path: Option<PathBuf>,
    pub dbc_can2_path: Option<PathBuf>,
    #[serde(default)]
    pub dbc_can1_paths: Vec<PathBuf>,
    #[serde(default)]
    pub dbc_can2_paths: Vec<PathBuf>,
    pub filter_can1: AnalysisFilter,
    pub filter_can2: AnalysisFilter,
    pub show_can1_window: bool,
    pub show_can2_window: bool,
    #[serde(default)]
    pub tx_list: ChannelTxList,
    #[serde(default)]
    pub script_paths: Vec<PathBuf>,
    #[serde(default)]
    pub active_script_path: Option<PathBuf>,
    #[serde(default)]
    pub show_script_window: bool,
}

fn default_lin_bitrate() -> u16 {
    19_200
}

impl SessionConfig {
    pub fn from_app(app: &PcanProFdApp) -> Self {
        let ui_guard = app.trace_ui.lock().unwrap();
        let tx_list = app.stats.tx_list.lock().unwrap().clone();
        let script_paths: Vec<PathBuf> = app
            .script
            .scripts
            .iter()
            .filter_map(|s| s.path.clone())
            .collect();
        let active_script_path = app.script.active_script().and_then(|s| s.path.clone());

        Self {
            version: 1,
            can1_enabled: app.can1_enabled,
            can2_enabled: app.can2_enabled,
            can1_protocol: app.can1_protocol,
            can2_protocol: app.can2_protocol,
            can1_bitrate: app.can1_bitrate.clone(),
            can2_bitrate: app.can2_bitrate.clone(),
            lin1_bitrate: app.lin1_bitrate,
            lin2_bitrate: app.lin2_bitrate,
            dbc_can1_path: ui_guard.dbc_can1.loaded_file_paths.first().cloned(),
            dbc_can2_path: ui_guard.dbc_can2.loaded_file_paths.first().cloned(),
            dbc_can1_paths: ui_guard.dbc_can1.loaded_file_paths.clone(),
            dbc_can2_paths: ui_guard.dbc_can2.loaded_file_paths.clone(),
            filter_can1: ui_guard.filter_can1.clone(),
            filter_can2: ui_guard.filter_can2.clone(),
            show_can1_window: ui_guard.show_can1_window,
            show_can2_window: ui_guard.show_can2_window,
            tx_list,
            script_paths,
            active_script_path,
            show_script_window: app.script.show_window,
        }
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize session: {e}"))?;
        fs::write(path, json).map_err(|e| format!("Failed to write session file: {e}"))
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let content =
            fs::read_to_string(path).map_err(|e| format!("Failed to read session file: {e}"))?;
        serde_json::from_str(&content).map_err(|e| format!("Invalid session file format: {e}"))
    }

    pub fn apply_to_app(self, app: &mut PcanProFdApp) {
        app.can1_enabled = self.can1_enabled;
        app.can2_enabled = self.can2_enabled;
        app.can1_protocol = self.can1_protocol;
        app.can2_protocol = self.can2_protocol;
        app.can1_bitrate = self.can1_bitrate;
        app.can2_bitrate = self.can2_bitrate;
        app.lin1_bitrate = self.lin1_bitrate;
        app.lin2_bitrate = self.lin2_bitrate;

        if let Ok(mut tx_guard) = app.stats.tx_list.lock() {
            *tx_guard = self.tx_list;
        }

        let mut ui_guard = app.trace_ui.lock().unwrap();
        ui_guard.filter_can1 = self.filter_can1;
        ui_guard.filter_can2 = self.filter_can2;
        ui_guard.show_can1_window = self.show_can1_window;
        ui_guard.show_can2_window = self.show_can2_window;
        ui_guard.dbc_error = None;

        let paths_can1 = if self.dbc_can1_paths.is_empty() {
            self.dbc_can1_path.into_iter().collect()
        } else {
            self.dbc_can1_paths
        };
        let paths_can2 = if self.dbc_can2_paths.is_empty() {
            self.dbc_can2_path.into_iter().collect()
        } else {
            self.dbc_can2_paths
        };
        let mut dbc_errors = Vec::new();
        if !paths_can1.is_empty() {
            ui_guard.dbc_can1 = Default::default();
        }
        if !paths_can2.is_empty() {
            ui_guard.dbc_can2 = Default::default();
        }
        for path in paths_can1 {
            if let Err(error) = ui_guard.dbc_can1.add_from_path(&path) {
                dbc_errors.push(format!(
                    "CAN 1 DBC reload error ({}): {error}",
                    path.display()
                ));
            }
        }
        for path in paths_can2 {
            if let Err(error) = ui_guard.dbc_can2.add_from_path(&path) {
                dbc_errors.push(format!(
                    "CAN 2 DBC reload error ({}): {error}",
                    path.display()
                ));
            }
        }
        ui_guard.dbc_error = (!dbc_errors.is_empty()).then(|| dbc_errors.join("\n"));
        drop(ui_guard);

        app.script.show_window = self.show_script_window;
        if !self.script_paths.is_empty() {
            app.script.load_from_paths(self.script_paths);
            if let Some(active_path) = self.active_script_path {
                if let Some(idx) = app
                    .script
                    .scripts
                    .iter()
                    .position(|s| s.path.as_ref() == Some(&active_path))
                {
                    app.script.active_idx = idx;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_external_script_paths_in_session_json() {
        let cfg = SessionConfig {
            version: 1,
            can1_enabled: true,
            can2_enabled: false,
            can1_protocol: ChannelProtocol::Can,
            can2_protocol: ChannelProtocol::Lin,
            can1_bitrate: "500 kbit/s | Data: 2 Mbit/s".to_string(),
            can2_bitrate: "500 kbit/s | Data: 2 Mbit/s".to_string(),
            lin1_bitrate: 19_200,
            lin2_bitrate: 9_600,
            dbc_can1_path: Some(PathBuf::from("/tmp/can1/first.dbc")),
            dbc_can2_path: Some(PathBuf::from("/tmp/can2/network.dbc")),
            dbc_can1_paths: vec![
                PathBuf::from("/tmp/can1/first.dbc"),
                PathBuf::from("/tmp/can1/second.dbc"),
            ],
            dbc_can2_paths: vec![PathBuf::from("/tmp/can2/network.dbc")],
            filter_can1: AnalysisFilter::default(),
            filter_can2: AnalysisFilter::default(),
            show_can1_window: true,
            show_can2_window: false,
            tx_list: ChannelTxList::default(),
            script_paths: vec![
                PathBuf::from("/tmp/scripts/one.py"),
                PathBuf::from("/tmp/scripts/two.py"),
            ],
            active_script_path: Some(PathBuf::from("/tmp/scripts/two.py")),
            show_script_window: true,
        };

        let json = serde_json::to_string(&cfg).unwrap();
        let loaded: SessionConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.script_paths, cfg.script_paths);
        assert_eq!(loaded.active_script_path, cfg.active_script_path);
        assert_eq!(loaded.dbc_can1_paths, cfg.dbc_can1_paths);
        assert_eq!(loaded.dbc_can2_paths, cfg.dbc_can2_paths);
        assert_eq!(loaded.dbc_can1_path, cfg.dbc_can1_path);
        assert_eq!(loaded.dbc_can2_path, cfg.dbc_can2_path);
        assert_eq!(loaded.can1_protocol, cfg.can1_protocol);
        assert_eq!(loaded.can2_protocol, cfg.can2_protocol);
        assert_eq!(loaded.lin1_bitrate, cfg.lin1_bitrate);
        assert_eq!(loaded.lin2_bitrate, cfg.lin2_bitrate);
        assert!(loaded.show_script_window);

        let mut legacy_json = serde_json::to_value(&cfg).unwrap();
        let legacy_object = legacy_json.as_object_mut().unwrap();
        legacy_object.remove("dbc_can1_paths");
        legacy_object.remove("dbc_can2_paths");
        legacy_object.remove("can1_protocol");
        legacy_object.remove("can2_protocol");
        legacy_object.remove("lin1_bitrate");
        legacy_object.remove("lin2_bitrate");
        let legacy: SessionConfig = serde_json::from_value(legacy_json).unwrap();
        assert!(legacy.dbc_can1_paths.is_empty());
        assert!(legacy.dbc_can2_paths.is_empty());
        assert_eq!(legacy.dbc_can1_path, cfg.dbc_can1_path);
        assert_eq!(legacy.dbc_can2_path, cfg.dbc_can2_path);
        assert_eq!(legacy.can1_protocol, ChannelProtocol::Can);
        assert_eq!(legacy.can2_protocol, ChannelProtocol::Can);
        assert_eq!(legacy.lin1_bitrate, 19_200);
        assert_eq!(legacy.lin2_bitrate, 19_200);
    }
}
