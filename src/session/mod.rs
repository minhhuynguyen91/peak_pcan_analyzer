use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering, Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::cdd::uds_test::{TestStepStatus, TestSuiteRunMode, UdsTestResult, UdsTestStep};
use crate::cdd::CddDatabase;
use crate::filter::{AnalysisFilter, DEFAULT_MAX_TRACE_FRAMES};
use crate::lin_generator::{ChannelLinList, LinMessageEntry};
use crate::panel::{EnvVarStore, PanelDefinition, PanelWindowState};
use crate::script_engine::{ScriptController, ScriptEntry};
use crate::state::{
    parse_hex_bytes, ChannelDiagnosticsState, ChannelProtocol, LinMode, SecurityProviderType,
    TesterPresentConfig, UdsAddressing, UdsServiceEntry,
};
use crate::tx_generator::fault::FaultRule;
use crate::tx_generator::{ChannelTxList, TxMessageEntry};
use crate::ui::{GraphSignalSelection, GraphWindowState, MeasurementMode, PcanProFdApp, PlotStyle};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct GraphWindowConfig {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub signals: Vec<GraphSignalSelection>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomCddServiceConfig {
    #[serde(default)]
    pub category: String,
    pub name: String,
    pub request_hex: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScriptSnapshot {
    pub name: String,
    pub path: Option<PathBuf>,
    pub code: String,
    #[serde(default = "default_script_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub last_status: String,
    #[serde(default)]
    pub is_running: bool,
}

fn default_script_enabled() -> bool {
    true
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScriptControllerSnapshot {
    #[serde(default)]
    pub scripts: Vec<ScriptSnapshot>,
    #[serde(default)]
    pub active_idx: usize,
    #[serde(default)]
    pub next_untitled_idx: usize,
    #[serde(default)]
    pub show_window: bool,
    #[serde(default)]
    pub show_help_window: bool,
}

impl ScriptControllerSnapshot {
    pub fn from_controller(controller: &ScriptController) -> Self {
        Self {
            scripts: controller
                .scripts
                .iter()
                .map(|script| ScriptSnapshot {
                    name: script.name.clone(),
                    path: script.path.clone(),
                    code: script.code.clone(),
                    enabled: script.enabled.load(Ordering::Relaxed),
                    last_status: script
                        .last_status
                        .lock()
                        .map(|status| status.clone())
                        .unwrap_or_default(),
                    is_running: script.is_running.load(Ordering::Relaxed),
                })
                .collect(),
            active_idx: controller.active_idx,
            next_untitled_idx: controller.next_untitled_idx,
            show_window: controller.show_window,
            show_help_window: controller.show_help_window,
        }
    }

    pub fn apply_to_controller(&self, controller: &mut ScriptController) {
        if self.scripts.is_empty() {
            *controller = ScriptController::default();
            controller.show_window = self.show_window;
            controller.show_help_window = self.show_help_window;
            return;
        }

        for script in &controller.scripts {
            if script.is_running.load(Ordering::Relaxed) {
                script.stop();
            }
        }

        controller.scripts = self
            .scripts
            .iter()
            .map(|script| {
                let entry = ScriptEntry::new(
                    script.name.clone(),
                    script.path.clone(),
                    script.code.clone(),
                );
                entry.enabled.store(script.enabled, Ordering::Relaxed);
                if let Ok(mut status) = entry.last_status.lock() {
                    *status = if script.last_status.is_empty() {
                        "Idle".to_string()
                    } else {
                        script.last_status.clone()
                    };
                }
                entry
            })
            .collect();
        controller.active_idx = self.active_idx.min(controller.scripts.len() - 1);
        let next_untitled_idx = controller.scripts.len() + 1;
        controller.next_untitled_idx = if self.next_untitled_idx == 0 {
            next_untitled_idx
        } else {
            self.next_untitled_idx.max(next_untitled_idx)
        };
        controller.show_window = self.show_window;
        controller.show_help_window = self.show_help_window;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TestSuiteSnapshot {
    #[serde(default)]
    pub queue: Vec<UdsTestStep>,
    #[serde(default)]
    pub results: Vec<UdsTestResult>,
    #[serde(default)]
    pub selected_row: Option<usize>,
    #[serde(default)]
    pub run_mode: TestSuiteRunMode,
    #[serde(default)]
    pub fill_auto_template: String,
    #[serde(default)]
    pub seq_editor_step_id: Option<u64>,
    #[serde(default)]
    pub show_help: bool,
    #[serde(default)]
    pub search: String,
    #[serde(default)]
    pub run_error: String,
    #[serde(default)]
    pub is_running: bool,
    #[serde(default)]
    pub current_step: Option<UdsTestStep>,
}

impl TestSuiteSnapshot {
    pub fn from_channel(state: &ChannelDiagnosticsState) -> Self {
        let results = if state.test_run.is_running() {
            state.test_run.snapshot_results()
        } else {
            state.test_results.clone()
        };
        Self {
            queue: state.test_queue.clone(),
            results,
            selected_row: state.test_suite_selected_row,
            run_mode: state.test_suite_run_mode,
            fill_auto_template: state.test_suite_fill_auto_template.clone(),
            seq_editor_step_id: state.test_suite_seq_editor_step_id,
            show_help: state.test_suite_show_help,
            search: state.test_suite_search.clone(),
            run_error: state.test_run_error.clone(),
            is_running: state.test_run.is_running(),
            current_step: state.test_run.current_step(),
        }
    }

    pub fn apply_to_channel(&self, state: &mut ChannelDiagnosticsState) {
        state.test_queue = self.queue.clone();
        state.test_results = self.results.clone();
        state.test_suite_selected_row = self
            .selected_row
            .filter(|row| *row < state.test_queue.len());
        state.test_suite_run_mode = self.run_mode;
        state.test_suite_fill_auto_template = self.fill_auto_template.clone();
        state.test_suite_seq_editor_step_id = self
            .seq_editor_step_id
            .filter(|id| state.test_queue.iter().any(|step| step.id == *id));
        state.test_suite_show_help = self.show_help;
        state.test_suite_search = self.search.clone();
        state.test_run_error = self.run_error.clone();
        if state.test_run.is_running() {
            state.test_run.request_stop();
        }
        state.test_run.restore(
            self.results.clone(),
            self.current_step.clone(),
            if self.run_error.is_empty() {
                None
            } else {
                Some(self.run_error.clone())
            },
        );
    }
}

fn default_bus_stats_warn_pct() -> f64 {
    10.0
}

fn default_bus_stats_err_pct() -> f64 {
    50.0
}

fn default_max_trace_frames() -> usize {
    DEFAULT_MAX_TRACE_FRAMES
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionConfig {
    pub version: u32,
    #[serde(default)]
    pub mode: MeasurementMode,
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
    #[serde(default)]
    pub lin1_mode: LinMode,
    #[serde(default)]
    pub lin2_mode: LinMode,
    #[serde(default)]
    pub lin1_active_table: String,
    #[serde(default)]
    pub lin2_active_table: String,
    pub dbc_can1_path: Option<PathBuf>,
    pub dbc_can2_path: Option<PathBuf>,
    #[serde(default)]
    pub ldf_can1_path: Option<PathBuf>,
    #[serde(default)]
    pub ldf_can2_path: Option<PathBuf>,
    #[serde(default)]
    pub cdd_can1_path: Option<PathBuf>,
    #[serde(default)]
    pub cdd_can2_path: Option<PathBuf>,
    #[serde(default)]
    pub uds_addressing_can1: UdsAddressing,
    #[serde(default)]
    pub uds_addressing_can2: UdsAddressing,
    #[serde(default)]
    pub tester_present_can1: TesterPresentConfig,
    #[serde(default)]
    pub tester_present_can2: TesterPresentConfig,
    #[serde(default)]
    pub seed_key_dll_path_can1: Option<PathBuf>,
    #[serde(default)]
    pub seed_key_dll_path_can2: Option<PathBuf>,
    #[serde(default)]
    pub ecu_variant_can1: String,
    #[serde(default)]
    pub ecu_variant_can2: String,
    #[serde(default)]
    pub dll_options_can1: String,
    #[serde(default)]
    pub dll_options_can2: String,
    #[serde(default)]
    pub security_level_can1: u32,
    #[serde(default)]
    pub security_level_can2: u32,
    #[serde(default)]
    pub security_provider_type_can1: SecurityProviderType,
    #[serde(default)]
    pub security_provider_type_can2: SecurityProviderType,
    #[serde(default)]
    pub uds_test_queue_can1: Vec<UdsTestStep>,
    #[serde(default)]
    pub uds_test_results_can1: Vec<UdsTestResult>,
    #[serde(default)]
    pub uds_test_queue_can2: Vec<UdsTestStep>,
    #[serde(default)]
    pub uds_test_results_can2: Vec<UdsTestResult>,
    #[serde(default)]
    pub script_state: Option<ScriptControllerSnapshot>,
    #[serde(default)]
    pub uds_test_suite_can1: Option<TestSuiteSnapshot>,
    #[serde(default)]
    pub uds_test_suite_can2: Option<TestSuiteSnapshot>,
    #[serde(default)]
    pub bus_stats_open: bool,
    #[serde(default = "default_bus_stats_warn_pct")]
    pub bus_stats_warn_pct: f64,
    #[serde(default = "default_bus_stats_err_pct")]
    pub bus_stats_err_pct: f64,
    #[serde(default)]
    pub custom_cdd_services_can1: Vec<CustomCddServiceConfig>,
    #[serde(default)]
    pub custom_cdd_services_can2: Vec<CustomCddServiceConfig>,
    #[serde(default)]
    pub custom_pdu_can1: String,
    #[serde(default)]
    pub custom_pdu_can2: String,
    #[serde(default)]
    pub dbc_can1_paths: Vec<PathBuf>,
    #[serde(default)]
    pub dbc_can2_paths: Vec<PathBuf>,
    #[serde(default)]
    pub ldf_can1_paths: Vec<PathBuf>,
    #[serde(default)]
    pub ldf_can2_paths: Vec<PathBuf>,
    pub filter_can1: AnalysisFilter,
    pub filter_can2: AnalysisFilter,
    pub show_can1_window: bool,
    pub show_can2_window: bool,
    #[serde(default)]
    pub tx_list: ChannelTxList,
    /// Persisted fault-injection rules. Always restored disarmed so opening a
    /// saved workspace never immediately corrupts a live vehicle bus.
    #[serde(default)]
    pub fault_rules: Vec<FaultRule>,
    #[serde(default)]
    pub lin_list: ChannelLinList,
    #[serde(default)]
    pub script_paths: Vec<PathBuf>,
    #[serde(default)]
    pub active_script_path: Option<PathBuf>,
    #[serde(default)]
    pub show_script_window: bool,
    #[serde(default)]
    pub graph_windows: Vec<GraphWindowConfig>,
    #[serde(default)]
    pub panels: Vec<PanelDefinition>,
    #[serde(default)]
    pub panel_windows: Vec<PanelWindowState>,
    #[serde(default)]
    pub env_vars: EnvVarStore,
    #[serde(default = "default_max_trace_frames")]
    pub max_trace_frames: usize,
}

fn default_lin_bitrate() -> u16 {
    19_200
}

impl SessionConfig {
    pub fn from_app(app: &PcanProFdApp) -> Self {
        let ui_guard = app.trace_ui.lock().unwrap();
        let tx_list = app.stats.tx_list.lock().unwrap().clone();
        let fault_rules = app
            .stats
            .faults
            .lock()
            .map(|store| store.rules.clone())
            .unwrap_or_default();
        let lin_list = app.stats.lin_list.lock().unwrap().clone();
        let diagnostics = app.stats.diagnostics.lock().unwrap();
        let script = app.script.lock().unwrap();
        let script_state = ScriptControllerSnapshot::from_controller(&script);
        let script_paths: Vec<PathBuf> = script_state
            .scripts
            .iter()
            .filter_map(|s| s.path.clone())
            .collect();
        let active_script_path = script.active_script().and_then(|s| s.path.clone());
        let show_script_window = script_state.show_window;

        Self {
            version: 1,
            mode: app.mode,
            can1_enabled: app.can1_enabled,
            can2_enabled: app.can2_enabled,
            can1_protocol: app.can1_protocol,
            can2_protocol: app.can2_protocol,
            can1_bitrate: app.can1_bitrate.clone(),
            can2_bitrate: app.can2_bitrate.clone(),
            lin1_bitrate: app.lin1_bitrate,
            lin2_bitrate: app.lin2_bitrate,
            lin1_mode: app.stats.lin_modes.lock().map(|g| g[0]).unwrap_or_default(),
            lin2_mode: app.stats.lin_modes.lock().map(|g| g[1]).unwrap_or_default(),
            lin1_active_table: app
                .stats
                .lin_active_tables
                .lock()
                .map(|g| g[0].clone())
                .unwrap_or_default(),
            lin2_active_table: app
                .stats
                .lin_active_tables
                .lock()
                .map(|g| g[1].clone())
                .unwrap_or_default(),
            dbc_can1_path: ui_guard.dbc_can1.loaded_file_paths.first().cloned(),
            dbc_can2_path: ui_guard.dbc_can2.loaded_file_paths.first().cloned(),
            cdd_can1_path: diagnostics
                .channel_state(1)
                .and_then(|state| state.cdd_file_path.clone()),
            cdd_can2_path: diagnostics
                .channel_state(2)
                .and_then(|state| state.cdd_file_path.clone()),
            uds_addressing_can1: diagnostics
                .channel_state(1)
                .map_or(UdsAddressing::default(), |state| state.uds_addressing),
            uds_addressing_can2: diagnostics
                .channel_state(2)
                .map_or(UdsAddressing::default(), |state| state.uds_addressing),
            tester_present_can1: diagnostics
                .channel_state(1)
                .map_or_else(TesterPresentConfig::default, |state| state.tester_present),
            tester_present_can2: diagnostics
                .channel_state(2)
                .map_or_else(TesterPresentConfig::default, |state| state.tester_present),
            custom_cdd_services_can1: collect_custom_cdd_services(diagnostics.channel_state(1)),
            custom_cdd_services_can2: collect_custom_cdd_services(diagnostics.channel_state(2)),
            custom_pdu_can1: diagnostics
                .channel_state(1)
                .map(|state| state.custom_pdu_input.clone())
                .unwrap_or_default(),
            custom_pdu_can2: diagnostics
                .channel_state(2)
                .map(|state| state.custom_pdu_input.clone())
                .unwrap_or_default(),
            seed_key_dll_path_can1: diagnostics
                .channel_state(1)
                .and_then(|state| state.seed_key_dll_path.clone()),
            seed_key_dll_path_can2: diagnostics
                .channel_state(2)
                .and_then(|state| state.seed_key_dll_path.clone()),
            ecu_variant_can1: diagnostics
                .channel_state(1)
                .map(|state| state.ecu_variant.clone())
                .unwrap_or_default(),
            ecu_variant_can2: diagnostics
                .channel_state(2)
                .map(|state| state.ecu_variant.clone())
                .unwrap_or_default(),
            dll_options_can1: diagnostics
                .channel_state(1)
                .map(|state| state.dll_options.clone())
                .unwrap_or_default(),
            dll_options_can2: diagnostics
                .channel_state(2)
                .map(|state| state.dll_options.clone())
                .unwrap_or_default(),
            security_level_can1: diagnostics
                .channel_state(1)
                .map(|state| state.security_level)
                .unwrap_or_default(),
            security_level_can2: diagnostics
                .channel_state(2)
                .map(|state| state.security_level)
                .unwrap_or_default(),
            security_provider_type_can1: diagnostics
                .channel_state(1)
                .map(|state| state.security_provider_type)
                .unwrap_or_default(),
            security_provider_type_can2: diagnostics
                .channel_state(2)
                .map(|state| state.security_provider_type)
                .unwrap_or_default(),
            uds_test_queue_can1: diagnostics
                .channel_state(1)
                .map(|state| state.test_queue.clone())
                .unwrap_or_default(),
            uds_test_results_can1: diagnostics
                .channel_state(1)
                .map(|state| state.test_results.clone())
                .unwrap_or_default(),
            uds_test_queue_can2: diagnostics
                .channel_state(2)
                .map(|state| state.test_queue.clone())
                .unwrap_or_default(),
            uds_test_results_can2: diagnostics
                .channel_state(2)
                .map(|state| state.test_results.clone())
                .unwrap_or_default(),
            script_state: Some(script_state),
            uds_test_suite_can1: Some(test_suite_snapshot(diagnostics.channel_state(1))),
            uds_test_suite_can2: Some(test_suite_snapshot(diagnostics.channel_state(2))),
            bus_stats_open: app.bus_stats_window.open,
            bus_stats_warn_pct: app.bus_stats_window.warn_pct,
            bus_stats_err_pct: app.bus_stats_window.err_pct,
            dbc_can1_paths: ui_guard.dbc_can1.loaded_file_paths.clone(),
            dbc_can2_paths: ui_guard.dbc_can2.loaded_file_paths.clone(),
            ldf_can1_path: ui_guard.ldf_can1.loaded_file_paths.first().cloned(),
            ldf_can2_path: ui_guard.ldf_can2.loaded_file_paths.first().cloned(),
            ldf_can1_paths: ui_guard.ldf_can1.loaded_file_paths.clone(),
            ldf_can2_paths: ui_guard.ldf_can2.loaded_file_paths.clone(),
            filter_can1: ui_guard.filter_can1.clone(),
            filter_can2: ui_guard.filter_can2.clone(),
            show_can1_window: ui_guard.show_can1_window,
            show_can2_window: ui_guard.show_can2_window,
            tx_list,
            fault_rules,
            lin_list,
            script_paths,
            active_script_path,
            show_script_window,
            graph_windows: ui_guard
                .graph_windows
                .iter()
                .map(|window| GraphWindowConfig {
                    title: window.title.clone(),
                    signals: window.signals.clone(),
                })
                .collect(),
            panels: app
                .panels
                .iter()
                .map(|p| p.lock().unwrap().clone())
                .collect(),
            panel_windows: app
                .panel_windows
                .values()
                .map(|w| w.lock().unwrap().clone())
                .collect(),
            env_vars: app
                .stats
                .env_vars
                .lock()
                .map(|guard| guard.clone())
                .unwrap_or_default(),
            max_trace_frames: app.stats.max_trace_frames(),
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

    pub fn apply_to_app(self, app: &mut PcanProFdApp) -> Result<(), String> {
        let cdd_can1_path = self.cdd_can1_path;
        let cdd_can2_path = self.cdd_can2_path;
        let uds_addressing_can1 = self.uds_addressing_can1;
        let uds_addressing_can2 = self.uds_addressing_can2;
        let tester_present_can1 = self.tester_present_can1;
        let tester_present_can2 = self.tester_present_can2;
        let custom_cdd_services_can1 = self.custom_cdd_services_can1;
        let custom_cdd_services_can2 = self.custom_cdd_services_can2;
        let custom_pdu_can1 = self.custom_pdu_can1;
        let custom_pdu_can2 = self.custom_pdu_can2;
        let seed_key_dll_path_can1 = self.seed_key_dll_path_can1;
        let seed_key_dll_path_can2 = self.seed_key_dll_path_can2;
        let ecu_variant_can1 = self.ecu_variant_can1;
        let ecu_variant_can2 = self.ecu_variant_can2;
        let dll_options_can1 = self.dll_options_can1;
        let dll_options_can2 = self.dll_options_can2;
        let security_level_can1 = self.security_level_can1;
        let security_level_can2 = self.security_level_can2;
        let security_provider_type_can1 = self.security_provider_type_can1;
        let security_provider_type_can2 = self.security_provider_type_can2;
        let uds_test_queue_can1 = self.uds_test_queue_can1.clone();
        let uds_test_results_can1 = self.uds_test_results_can1.clone();
        let uds_test_queue_can2 = self.uds_test_queue_can2.clone();
        let uds_test_results_can2 = self.uds_test_results_can2.clone();
        let script_state = self.script_state.clone();
        let uds_test_suite_can1 = self.uds_test_suite_can1.clone();
        let uds_test_suite_can2 = self.uds_test_suite_can2.clone();
        app.mode = self.mode;
        app.can1_enabled = self.can1_enabled;
        app.can2_enabled = self.can2_enabled;
        app.can1_protocol = self.can1_protocol;
        app.can2_protocol = self.can2_protocol;
        app.can1_bitrate = self.can1_bitrate;
        app.can2_bitrate = self.can2_bitrate;
        app.lin1_bitrate = self.lin1_bitrate;
        app.lin2_bitrate = self.lin2_bitrate;
        if let Ok(mut modes) = app.stats.lin_modes.lock() {
            modes[0] = self.lin1_mode;
            modes[1] = self.lin2_mode;
        }
        if let Ok(mut tables) = app.stats.lin_active_tables.lock() {
            tables[0] = self.lin1_active_table.clone();
            tables[1] = self.lin2_active_table.clone();
        }

        if let Ok(mut tx_guard) = app.stats.tx_list.lock() {
            *tx_guard = self.tx_list;
        }

        if let Ok(mut fault_store) = app.stats.faults.lock() {
            fault_store.rules = self
                .fault_rules
                .into_iter()
                .map(|mut rule| {
                    // Safety: loading a workspace must never arm a rule that
                    // corrupts a live bus. Rules are restored disarmed with a
                    // fresh telemetry counter and burst budget.
                    rule.disarm();
                    rule.injected_count = 0;
                    if let crate::tx_generator::fault::InjectionDuration::ShotCount {
                        remaining,
                        total,
                    } = &mut rule.duration
                    {
                        *remaining = *total;
                    }
                    rule
                })
                .collect();
            fault_store.master_enabled = true;
            fault_store.total_injected = 0;
            fault_store.next_rule_id = fault_store
                .rules
                .iter()
                .map(|rule| rule.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1)
                .max(1);
        }

        if let Ok(mut lin_guard) = app.stats.lin_list.lock() {
            *lin_guard = self.lin_list;
        }

        let mut ui_guard = app.trace_ui.lock().unwrap();
        ui_guard.filter_can1 = self.filter_can1;
        ui_guard.filter_can2 = self.filter_can2;
        ui_guard.show_can1_window = self.show_can1_window;
        ui_guard.show_can2_window = self.show_can2_window;
        ui_guard.graph_windows = self
            .graph_windows
            .into_iter()
            .enumerate()
            .map(|(index, config)| {
                let id = index as u64 + 1;
                GraphWindowState {
                    id,
                    title: config.title,
                    signal_search: String::new(),
                    signals: config.signals,
                    paused: false,
                    paused_series: None,
                    collected_series: None,
                    collected_frame_count: 0,
                    collected_last_timestamp: 0.0,
                    collected_signals: Vec::new(),
                    collected_version: 0,
                    collected_dbc_generation: (0, 0),
                    collected_message_groups: None,
                    scaled_cache: None,
                    measure_time_enabled: false,
                    time_markers: [None, None],
                }
            })
            .collect();
        let next_graph_window_id = ui_guard.graph_windows.len() as u64 + 1;
        ui_guard.next_graph_window_id = next_graph_window_id;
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

        if let Ok(mut bus_stats) = app.stats.bus_stats.lock() {
            if let Some(ch) = bus_stats.channel_mut(0) {
                ch.set_nominal_cycles(ui_guard.dbc_can1.cycle_times_ms.clone());
            }
            if let Some(ch) = bus_stats.channel_mut(1) {
                ch.set_nominal_cycles(ui_guard.dbc_can2.cycle_times_ms.clone());
            }
        }

        let ldf_paths_can1 = if self.ldf_can1_paths.is_empty() {
            self.ldf_can1_path.into_iter().collect()
        } else {
            self.ldf_can1_paths
        };
        let ldf_paths_can2 = if self.ldf_can2_paths.is_empty() {
            self.ldf_can2_path.into_iter().collect()
        } else {
            self.ldf_can2_paths
        };
        if !ldf_paths_can1.is_empty() {
            ui_guard.ldf_can1 = Default::default();
        }
        if !ldf_paths_can2.is_empty() {
            ui_guard.ldf_can2 = Default::default();
        }
        for path in ldf_paths_can1 {
            let _ = ui_guard.ldf_can1.add_from_path(&path);
        }
        for path in ldf_paths_can2 {
            let _ = ui_guard.ldf_can2.add_from_path(&path);
        }
        drop(ui_guard);

        let mut cdd_errors = Vec::new();
        let mut diagnostics = app
            .stats
            .diagnostics
            .lock()
            .map_err(|_| "Diagnostics state lock is poisoned".to_string())?;
        restore_channel_cdd(
            &mut diagnostics,
            1,
            cdd_can1_path,
            custom_cdd_services_can1,
            custom_pdu_can1,
            &mut cdd_errors,
        );
        restore_channel_cdd(
            &mut diagnostics,
            2,
            cdd_can2_path,
            custom_cdd_services_can2,
            custom_pdu_can2,
            &mut cdd_errors,
        );
        if let Some(state) = diagnostics.channel_state_mut(1) {
            state.uds_addressing = uds_addressing_can1;
            state.tester_present = tester_present_can1;
            state.seed_key_dll_path = seed_key_dll_path_can1;
            state.ecu_variant = ecu_variant_can1;
            state.dll_options = dll_options_can1;
            state.security_level = security_level_can1;
            state.security_provider_type = security_provider_type_can1;
            restore_test_suite(
                state,
                uds_test_suite_can1.clone(),
                uds_test_queue_can1.clone(),
                uds_test_results_can1.clone(),
            );
        }
        if let Some(state) = diagnostics.channel_state_mut(2) {
            state.uds_addressing = uds_addressing_can2;
            state.tester_present = tester_present_can2;
            state.seed_key_dll_path = seed_key_dll_path_can2;
            state.ecu_variant = ecu_variant_can2;
            state.dll_options = dll_options_can2;
            state.security_level = security_level_can2;
            state.security_provider_type = security_provider_type_can2;
            restore_test_suite(
                state,
                uds_test_suite_can2.clone(),
                uds_test_queue_can2.clone(),
                uds_test_results_can2.clone(),
            );
        }
        drop(diagnostics);

        let mut script = app
            .script
            .lock()
            .map_err(|_| "Script controller lock is poisoned".to_string())?;
        if let Some(state) = &script_state {
            state.apply_to_controller(&mut script);
        } else {
            script.show_window = self.show_script_window;
            if !self.script_paths.is_empty() {
                script.load_from_paths(self.script_paths);
                if let Some(active_path) = self.active_script_path {
                    if let Some(idx) = script
                        .scripts
                        .iter()
                        .position(|s| s.path.as_ref() == Some(&active_path))
                    {
                        script.active_idx = idx;
                    }
                }
            }
        }

        app.bus_stats_window.open = self.bus_stats_open;
        app.bus_stats_window.warn_pct = if self.bus_stats_warn_pct == 0.0 {
            10.0
        } else {
            self.bus_stats_warn_pct
        };
        app.bus_stats_window.err_pct = if self.bus_stats_err_pct == 0.0 {
            25.0
        } else {
            self.bus_stats_err_pct
        };
        let max_trace_frames = if self.max_trace_frames == 0 {
            DEFAULT_MAX_TRACE_FRAMES
        } else {
            self.max_trace_frames
        };
        app.stats.set_max_trace_frames(max_trace_frames);

        // Restore persisted environment variables into the live store.
        let mut env_vars = app
            .stats
            .env_vars
            .lock()
            .map_err(|_| "Env Var store lock is poisoned".to_string())?;
        let changed_names = env_vars
            .keys()
            .chain(self.env_vars.keys())
            .cloned()
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .filter(|name| {
                env_vars.get(name).map(|var| &var.value)
                    != self.env_vars.get(name).map(|var| &var.value)
            })
            .collect::<Vec<_>>();
        *env_vars = self.env_vars;
        drop(env_vars);
        for name in changed_names {
            app.stats
                .notify_env_var_changed(&name)
                .map_err(|error| format!("Failed to notify Env Var change: {error}"))?;
        }

        // Restore panels and their per-window state. Legacy sessions may omit
        // panel_windows entirely; populate any missing entries with closed
        // Run/Preview windows so previously saved panels still render.
        app.panels = self
            .panels
            .into_iter()
            .map(|p| Arc::new(Mutex::new(p)))
            .collect();
        if app.panels.is_empty() {
            app.panels.push(Arc::new(Mutex::new(PanelDefinition {
                id: 1,
                title: "Panel".to_string(),
                canvas_size: [800.0, 600.0],
                grid_size: 16.0,
                guides: Vec::new(),
                widgets: Vec::new(),
            })));
        }
        if app.active_panel_idx >= app.panels.len() {
            app.active_panel_idx = 0;
        }
        let mut panel_windows = HashMap::new();
        for panel in &app.panels {
            let pid = panel.lock().unwrap().id;
            let state = self
                .panel_windows
                .iter()
                .find(|state| state.panel_id == pid)
                .cloned()
                .unwrap_or_else(|| PanelWindowState {
                    panel_id: pid,
                    is_open: false,
                    design_mode: false,
                });
            panel_windows.insert(pid, Arc::new(Mutex::new(state)));
        }
        app.panel_windows = panel_windows;
        // Panels were just replaced by persisted definitions; drop stale
        // editor history/selection/cache from any previously open panel IDs.
        app.panel_editor_transient.clear();

        if cdd_errors.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "CDD session restore failed:\n{}",
                cdd_errors.join("\n")
            ))
        }
    }
}

fn collect_custom_cdd_services(
    channel_state: Option<&crate::state::ChannelDiagnosticsState>,
) -> Vec<CustomCddServiceConfig> {
    let Some(state) = channel_state else {
        return Vec::new();
    };
    state
        .services
        .iter()
        .filter(|service| service.is_custom)
        .map(|service| CustomCddServiceConfig {
            category: service.category.clone(),
            name: service.name.clone(),
            request_hex: service.request_hex.clone(),
            description: service.description.clone(),
        })
        .collect()
}

fn restore_channel_cdd(
    diagnostics: &mut crate::state::DiagnosticsState,
    channel: u8,
    path: Option<PathBuf>,
    custom_services: Vec<CustomCddServiceConfig>,
    custom_pdu_input: String,
    errors: &mut Vec<String>,
) {
    let Some(channel_state) = diagnostics.channel_state_mut(channel) else {
        return;
    };
    channel_state.clear_loaded_cdd();
    channel_state.services.clear();
    if let Some(path) = path {
        match CddDatabase::load_from_path(&path) {
            Ok(database) => channel_state.apply_cdd_database(database),
            Err(error) => errors.push(format!(
                "CAN {channel} CDD reload error ({}): {error}",
                path.display()
            )),
        }
    }

    for custom in custom_services {
        let parsed = parse_hex_bytes(&custom.request_hex);
        let request_hex = if parsed.is_empty() {
            custom.request_hex.trim().to_string()
        } else {
            parsed
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let category = if custom.category.trim().is_empty() {
            "Custom".to_string()
        } else {
            custom.category
        };
        let description = if custom.description.is_empty() {
            format!("Custom ISO-TP dataset ({} B)", parsed.len())
        } else {
            custom.description
        };
        channel_state.services.push(UdsServiceEntry {
            category,
            name: custom.name,
            request_hex,
            description,
            status: None,
            is_custom: true,
        });
    }

    if !custom_pdu_input.trim().is_empty() {
        channel_state.custom_pdu_input = custom_pdu_input;
    } else if channel_state.custom_pdu_input.is_empty() {
        channel_state.custom_pdu_input = channel_state
            .services
            .first()
            .map(|first| first.request_hex.clone())
            .unwrap_or_default();
    }
}

fn test_suite_snapshot(state: Option<&ChannelDiagnosticsState>) -> TestSuiteSnapshot {
    state
        .map(TestSuiteSnapshot::from_channel)
        .unwrap_or_default()
}

fn restore_test_suite(
    state: &mut ChannelDiagnosticsState,
    snapshot: Option<TestSuiteSnapshot>,
    queue: Vec<UdsTestStep>,
    results: Vec<UdsTestResult>,
) {
    let snapshot = snapshot.unwrap_or_else(|| TestSuiteSnapshot {
        queue,
        results,
        fill_auto_template: state.test_suite_fill_auto_template.clone(),
        ..Default::default()
    });
    snapshot.apply_to_channel(state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn sample_session_config() -> SessionConfig {
        SessionConfig {
            version: 1,
            mode: MeasurementMode::Hardware,
            can1_enabled: true,
            can2_enabled: false,
            can1_protocol: ChannelProtocol::Can,
            can2_protocol: ChannelProtocol::Lin,
            can1_bitrate: "500 kbit/s | Data: 2 Mbit/s".to_string(),
            can2_bitrate: "500 kbit/s | Data: 2 Mbit/s".to_string(),
            lin1_bitrate: 19_200,
            lin2_bitrate: 9_600,
            lin1_mode: crate::state::LinMode::Monitor,
            lin2_mode: crate::state::LinMode::Monitor,
            lin1_active_table: String::new(),
            lin2_active_table: String::new(),
            dbc_can1_path: Some(PathBuf::from("/tmp/can1/first.dbc")),
            dbc_can2_path: Some(PathBuf::from("/tmp/can2/network.dbc")),
            ldf_can1_path: Some(PathBuf::from("/tmp/can1/first.ldf")),
            ldf_can2_path: Some(PathBuf::from("/tmp/can2/network.ldf")),
            cdd_can1_path: Some(PathBuf::from("/tmp/can1/engine.cdd")),
            cdd_can2_path: Some(PathBuf::from("/tmp/can2/body.cdd")),
            uds_addressing_can1: UdsAddressing::Functional,
            uds_addressing_can2: UdsAddressing::Physical,
            tester_present_can1: TesterPresentConfig {
                enabled: true,
                addressing: UdsAddressing::Functional,
                subfunction: crate::state::TesterPresentSubfunction::SuppressPositiveResponse,
                interval_ms: 1_500,
            },
            tester_present_can2: TesterPresentConfig::default(),
            custom_cdd_services_can1: vec![CustomCddServiceConfig {
                category: "Custom".to_string(),
                name: "Write VIN".to_string(),
                request_hex: "2E F1 90 31 32 33".to_string(),
                description: "Custom ISO-TP dataset (6 B)".to_string(),
            }],
            custom_cdd_services_can2: Vec::new(),
            custom_pdu_can1: "2E F1 90 31 32 33".to_string(),
            custom_pdu_can2: String::new(),
            seed_key_dll_path_can1: Some(PathBuf::from("/tmp/seedkey.dll")),
            seed_key_dll_path_can2: None,
            ecu_variant_can1: "CommonDiagnostics".to_string(),
            ecu_variant_can2: String::new(),
            dll_options_can1: "OptA=1".to_string(),
            dll_options_can2: String::new(),
            security_level_can1: 0x11,
            security_level_can2: 0x03,
            security_provider_type_can1: SecurityProviderType::VectorDll,
            security_provider_type_can2: SecurityProviderType::PythonScript,
            uds_test_queue_can1: vec![UdsTestStep::new(
                "Read VIN",
                0x22,
                None,
                Some(0xF190),
                "22 F1 90".to_string(),
                true,
            )],
            uds_test_results_can1: vec![UdsTestResult {
                step: UdsTestStep::new(
                    "Read VIN",
                    0x22,
                    None,
                    Some(0xF190),
                    "22 F1 90".to_string(),
                    true,
                ),
                timestamp: "2026-12-29 12:00:00.000".to_string(),
                duration_ms: 12.5,
                tx_pdu: vec![0x22, 0xF1, 0x90],
                rx_pdu: Some(vec![0x62, 0xF1, 0x90, 0x01]),
                status: TestStepStatus::Pass,
                decoded_signals: vec![("DID".to_string(), "0xF190".to_string())],
            }],
            uds_test_queue_can2: Vec::new(),
            uds_test_results_can2: Vec::new(),
            dbc_can1_paths: vec![
                PathBuf::from("/tmp/can1/first.dbc"),
                PathBuf::from("/tmp/can1/second.dbc"),
            ],
            dbc_can2_paths: vec![PathBuf::from("/tmp/can2/network.dbc")],
            ldf_can1_paths: vec![PathBuf::from("/tmp/can1/first.ldf")],
            ldf_can2_paths: vec![PathBuf::from("/tmp/can2/network.ldf")],
            filter_can1: AnalysisFilter::default(),
            filter_can2: AnalysisFilter::default(),
            show_can1_window: true,
            show_can2_window: false,
            tx_list: ChannelTxList {
                can1_entries: vec![TxMessageEntry {
                    id_input: "0x123".to_string(),
                    id: 0x123,
                    is_extended: false,
                    is_fd: true,
                    data_input: "AA BB CC DD".to_string(),
                    data: vec![0xAA, 0xBB, 0xCC, 0xDD],
                    cycle_ms: 200,
                    cyclic_active: true,
                    dlc: 8,
                    comment: "Engine RPM".to_string(),
                    last_sent: None,
                }],
                can2_entries: vec![TxMessageEntry {
                    id_input: "0x456".to_string(),
                    id: 0x456,
                    is_extended: true,
                    is_fd: false,
                    data_input: "01 02 03".to_string(),
                    data: vec![0x01, 0x02, 0x03],
                    cycle_ms: 500,
                    cyclic_active: false,
                    dlc: 4,
                    comment: String::new(),
                    last_sent: None,
                }],
                show_tx_window: true,
                selected_msg: None,
            },
            fault_rules: Vec::new(),
            lin_list: ChannelLinList {
                lin1_entries: vec![LinMessageEntry::new(1, 1)],
                lin2_entries: vec![LinMessageEntry::new(2, 1)],
                show_lin_window: true,
                selected_msg: None,
            },
            script_paths: vec![
                PathBuf::from("/tmp/scripts/one.py"),
                PathBuf::from("/tmp/scripts/two.py"),
            ],
            active_script_path: Some(PathBuf::from("/tmp/scripts/two.py")),
            show_script_window: true,
            bus_stats_open: true,
            bus_stats_warn_pct: 12.0,
            bus_stats_err_pct: 50.0,
            max_trace_frames: DEFAULT_MAX_TRACE_FRAMES,
            script_state: Some(ScriptControllerSnapshot {
                scripts: vec![
                    ScriptSnapshot {
                        name: "gateway_test.py".to_string(),
                        path: None,
                        code: "print('default script')".to_string(),
                        enabled: true,
                        last_status: "Idle".to_string(),
                        is_running: false,
                    },
                    ScriptSnapshot {
                        name: "unsaved_test.py".to_string(),
                        path: None,
                        code: "sleep_ms(100)".to_string(),
                        enabled: false,
                        last_status: "Stopped".to_string(),
                        is_running: false,
                    },
                ],
                active_idx: 1,
                next_untitled_idx: 3,
                show_window: true,
                show_help_window: true,
            }),
            uds_test_suite_can1: Some(TestSuiteSnapshot {
                queue: vec![{
                    let mut step = UdsTestStep::new(
                        "Read VIN",
                        0x22,
                        None,
                        Some(0xF190),
                        "22 F1 90".to_string(),
                        true,
                    );
                    step.id = 7;
                    step.custom_sequence = vec!["10 03".to_string()];
                    step.expected_nrc = Some(0x13);
                    step
                }],
                results: vec![UdsTestResult {
                    step: UdsTestStep::new(
                        "Read VIN",
                        0x22,
                        None,
                        Some(0xF190),
                        "22 F1 90".to_string(),
                        true,
                    ),
                    timestamp: "2026-12-29 12:00:00.000".to_string(),
                    duration_ms: 12.5,
                    tx_pdu: vec![0x22, 0xF1, 0x90],
                    rx_pdu: Some(vec![0x62, 0xF1, 0x90, 0x01]),
                    status: TestStepStatus::Pass,
                    decoded_signals: vec![("DID".to_string(), "0xF190".to_string())],
                }],
                selected_row: Some(0),
                run_mode: TestSuiteRunMode::QueueOnly,
                fill_auto_template: "10 03; 27 01".to_string(),
                seq_editor_step_id: Some(7),
                show_help: true,
                search: "VIN".to_string(),
                run_error: String::new(),
                is_running: false,
                current_step: None,
            }),
            uds_test_suite_can2: None,
            graph_windows: vec![GraphWindowConfig {
                title: "Powertrain".to_string(),
                signals: vec![GraphSignalSelection {
                    channel: 2,
                    id: 0x123,
                    is_extended: false,
                    message_name: "EngineStatus".to_string(),
                    signal_name: "Speed".to_string(),
                    style: PlotStyle::Linear,
                }],
            }],
            panels: Vec::new(),
            panel_windows: Vec::new(),
            env_vars: HashMap::new(),
        }
    }

    #[test]
    fn round_trips_external_script_paths_in_session_json() {
        let cfg = sample_session_config();
        let json = serde_json::to_string(&cfg).unwrap();
        let loaded: SessionConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.script_paths, cfg.script_paths);
        assert_eq!(loaded.lin_list, cfg.lin_list);
        assert_eq!(loaded.tx_list, cfg.tx_list);
        assert_eq!(loaded.active_script_path, cfg.active_script_path);
        assert_eq!(loaded.dbc_can1_paths, cfg.dbc_can1_paths);
        assert_eq!(loaded.dbc_can2_paths, cfg.dbc_can2_paths);
        assert_eq!(loaded.dbc_can1_path, cfg.dbc_can1_path);
        assert_eq!(loaded.dbc_can2_path, cfg.dbc_can2_path);
        assert_eq!(loaded.cdd_can1_path, cfg.cdd_can1_path);
        assert_eq!(loaded.cdd_can2_path, cfg.cdd_can2_path);
        assert_eq!(loaded.uds_addressing_can1, cfg.uds_addressing_can1);
        assert_eq!(loaded.uds_addressing_can2, cfg.uds_addressing_can2);
        assert_eq!(loaded.tester_present_can1, cfg.tester_present_can1);
        assert_eq!(loaded.tester_present_can2, cfg.tester_present_can2);
        assert_eq!(
            loaded.custom_cdd_services_can1,
            cfg.custom_cdd_services_can1
        );
        assert_eq!(
            loaded.custom_cdd_services_can2,
            cfg.custom_cdd_services_can2
        );
        assert_eq!(loaded.custom_pdu_can1, cfg.custom_pdu_can1);
        assert_eq!(loaded.custom_pdu_can2, cfg.custom_pdu_can2);
        assert_eq!(loaded.seed_key_dll_path_can1, cfg.seed_key_dll_path_can1);
        assert_eq!(loaded.seed_key_dll_path_can2, cfg.seed_key_dll_path_can2);
        assert_eq!(loaded.ecu_variant_can1, cfg.ecu_variant_can1);
        assert_eq!(loaded.ecu_variant_can2, cfg.ecu_variant_can2);
        assert_eq!(loaded.dll_options_can1, cfg.dll_options_can1);
        assert_eq!(loaded.dll_options_can2, cfg.dll_options_can2);
        assert_eq!(loaded.security_level_can1, cfg.security_level_can1);
        assert_eq!(loaded.security_level_can2, cfg.security_level_can2);
        assert_eq!(
            loaded.security_provider_type_can1,
            cfg.security_provider_type_can1
        );
        assert_eq!(
            loaded.security_provider_type_can2,
            cfg.security_provider_type_can2
        );
        assert_eq!(loaded.graph_windows, cfg.graph_windows);
        assert_eq!(loaded.bus_stats_open, cfg.bus_stats_open);
        assert_eq!(loaded.bus_stats_warn_pct, cfg.bus_stats_warn_pct);
        assert_eq!(loaded.bus_stats_err_pct, cfg.bus_stats_err_pct);
        assert_eq!(loaded.script_state, cfg.script_state);
        assert_eq!(loaded.uds_test_suite_can1, cfg.uds_test_suite_can1);
        assert_eq!(loaded.uds_test_suite_can2, cfg.uds_test_suite_can2);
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
        legacy_object.remove("cdd_can1_path");
        legacy_object.remove("cdd_can2_path");
        legacy_object.remove("uds_addressing_can1");
        legacy_object.remove("uds_addressing_can2");
        legacy_object.remove("tester_present_can1");
        legacy_object.remove("tester_present_can2");
        legacy_object.remove("custom_cdd_services_can1");
        legacy_object.remove("custom_cdd_services_can2");
        legacy_object.remove("custom_pdu_can1");
        legacy_object.remove("custom_pdu_can2");
        legacy_object.remove("graph_windows");
        let legacy: SessionConfig = serde_json::from_value(legacy_json).unwrap();
        assert!(legacy.dbc_can1_paths.is_empty());
        assert!(legacy.dbc_can2_paths.is_empty());
        assert_eq!(legacy.dbc_can1_path, cfg.dbc_can1_path);
        assert_eq!(legacy.dbc_can2_path, cfg.dbc_can2_path);
        assert_eq!(legacy.can1_protocol, ChannelProtocol::Can);
        assert_eq!(legacy.can2_protocol, ChannelProtocol::Can);
        assert_eq!(legacy.lin1_bitrate, 19_200);
        assert_eq!(legacy.lin2_bitrate, 19_200);
        assert_eq!(legacy.cdd_can1_path, None);
        assert_eq!(legacy.cdd_can2_path, None);
        assert_eq!(legacy.uds_addressing_can1, UdsAddressing::Physical);
        assert_eq!(legacy.uds_addressing_can2, UdsAddressing::Physical);
        assert_eq!(legacy.tester_present_can1, TesterPresentConfig::default());
        assert_eq!(legacy.tester_present_can2, TesterPresentConfig::default());
        assert!(legacy.custom_cdd_services_can1.is_empty());
        assert!(legacy.custom_cdd_services_can2.is_empty());
        assert!(legacy.custom_pdu_can1.is_empty());
        assert!(legacy.custom_pdu_can2.is_empty());
        assert!(legacy.graph_windows.is_empty());
    }

    #[test]
    fn round_trips_uds_test_queue_with_security_settings() {
        let mut cfg = sample_session_config();
        let step = UdsTestStep::new(
            "Routine Control",
            0x31,
            Some(0x01),
            Some(0xFF00),
            "31 01 FF 00 AA BB".to_string(),
            true,
        );
        let expected_queue1 = vec![step.clone()];
        let expected_queue2 = vec![step.clone()];
        let result = UdsTestResult {
            step: step.clone(),
            timestamp: "2026-12-29 12:05:00.000".to_string(),
            duration_ms: 33.25,
            tx_pdu: vec![0x31, 0x01, 0xFF, 0x00, 0xAA, 0xBB],
            rx_pdu: Some(vec![0x71, 0x01, 0xFF, 0x00, 0x00]),
            status: TestStepStatus::Pass,
            decoded_signals: vec![
                ("RoutineID".to_string(), "0xFF00".to_string()),
                ("Outcome".to_string(), "Pass".to_string()),
            ],
        };
        let expected_result = result.clone();
        cfg.uds_test_queue_can1 = expected_queue1.clone();
        cfg.uds_test_results_can1 = vec![expected_result.clone()];
        cfg.uds_test_queue_can2 = expected_queue2.clone();
        cfg.seed_key_dll_path_can1 = Some(PathBuf::from("/tmp/SeedKey.dll"));
        cfg.tester_present_can1 = TesterPresentConfig {
            enabled: true,
            interval_ms: 2_000,
            ..Default::default()
        };

        let json = serde_json::to_string(&cfg).unwrap();
        let loaded: SessionConfig = serde_json::from_str(&json).unwrap();

        assert_eq!(loaded.uds_test_queue_can1, expected_queue1);
        assert_eq!(loaded.uds_test_results_can1, vec![expected_result]);
        assert_eq!(loaded.uds_test_queue_can2, expected_queue2);
        assert_eq!(
            loaded.seed_key_dll_path_can1,
            Some(PathBuf::from("/tmp/SeedKey.dll"))
        );
        assert!(loaded.tester_present_can1.enabled);
        assert_eq!(loaded.tester_present_can1.interval_ms, 2_000);
    }

    #[test]
    fn captures_and_restores_script_engine_and_test_suite_state() {
        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let stats = Arc::new(crate::state::SharedStats::default());
        let mut controller = crate::script_engine::ScriptController::default();
        controller.show_help_window = true;
        let unsaved_idx = controller.add_new_script();
        {
            let entry = &mut controller.scripts[unsaved_idx];
            entry.code = "print('unsaved script')".to_string();
            entry
                .enabled
                .store(false, std::sync::atomic::Ordering::Relaxed);
            entry
                .is_running
                .store(true, std::sync::atomic::Ordering::Relaxed);
            *entry.last_status.lock().unwrap() = "Running unsaved script".to_string();
        }
        let app = PcanProFdApp::new(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(controller)),
        );

        let step = {
            let mut step = UdsTestStep::new(
                "Routine Control",
                0x31,
                Some(0x01),
                Some(0xFF00),
                "31 01 FF 00 AA BB".to_string(),
                true,
            );
            step.id = 42;
            step.custom_sequence = vec!["10 03".to_string(), "27 01".to_string()];
            step
        };
        let result = UdsTestResult {
            step: step.clone(),
            timestamp: "2026-12-29 12:05:00.000".to_string(),
            duration_ms: 33.25,
            tx_pdu: vec![0x31, 0x01, 0xFF, 0x00, 0xAA, 0xBB],
            rx_pdu: Some(vec![0x71, 0x01, 0xFF, 0x00, 0x00]),
            status: TestStepStatus::Pass,
            decoded_signals: vec![("RoutineID".to_string(), "0xFF00".to_string())],
        };

        {
            let mut diagnostics = stats.diagnostics.lock().unwrap();
            let state = diagnostics.channel_state_mut(1).unwrap();
            state.test_queue = vec![step.clone()];
            state.test_results = vec![result.clone()];
            state.test_suite_selected_row = Some(0);
            state.test_suite_run_mode = TestSuiteRunMode::PossibleNrcsOnly;
            state.test_suite_fill_auto_template = "10 03; 27 03".to_string();
            state.test_suite_seq_editor_step_id = Some(step.id);
            state.test_suite_show_help = true;
            state.test_suite_search = "routine".to_string();
            state.test_run_error = "previous failure".to_string();
            *state.test_run.current.lock().unwrap() = Some(step.clone());
        }

        let cfg = SessionConfig::from_app(&app);
        let script_state = cfg.script_state.as_ref().unwrap();
        assert_eq!(script_state.scripts.len(), 2);
        assert_eq!(script_state.active_idx, 1);
        assert_eq!(script_state.scripts[1].name, "script_1.py");
        assert_eq!(script_state.scripts[1].code, "print('unsaved script')");
        assert!(!script_state.scripts[1].enabled);
        assert_eq!(
            script_state.scripts[1].last_status,
            "Running unsaved script"
        );
        assert!(script_state.scripts[1].is_running);
        assert!(script_state.show_help_window);

        let suite = cfg.uds_test_suite_can1.as_ref().unwrap();
        assert_eq!(suite.queue, vec![step.clone()]);
        assert_eq!(suite.results, vec![result.clone()]);
        assert_eq!(suite.selected_row, Some(0));
        assert_eq!(suite.run_mode, TestSuiteRunMode::PossibleNrcsOnly);
        assert_eq!(suite.fill_auto_template, "10 03; 27 03");
        assert_eq!(suite.seq_editor_step_id, Some(step.id));
        assert!(suite.show_help);
        assert_eq!(suite.search, "routine");
        assert_eq!(suite.run_error, "previous failure");
        assert_eq!(suite.current_step, Some(step.clone()));

        let restored_stats = Arc::new(crate::state::SharedStats::default());
        let (restored_cmd_tx, _restored_cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut restored_app = PcanProFdApp::new(
            restored_cmd_tx,
            Arc::clone(&restored_stats),
            Arc::new(std::sync::Mutex::new(
                crate::script_engine::ScriptController::default(),
            )),
        );
        cfg.apply_to_app(&mut restored_app).unwrap();

        {
            let restored_script = restored_app.script.lock().unwrap();
            assert_eq!(restored_script.scripts.len(), 2);
            assert_eq!(restored_script.active_idx, 1);
            assert_eq!(restored_script.scripts[1].code, "print('unsaved script')");
            assert!(!restored_script.scripts[1]
                .enabled
                .load(std::sync::atomic::Ordering::Relaxed));
            assert!(!restored_script.scripts[1]
                .is_running
                .load(std::sync::atomic::Ordering::Relaxed));
            assert_eq!(
                *restored_script.scripts[1].last_status.lock().unwrap(),
                "Running unsaved script"
            );
            assert!(restored_script.show_help_window);
        }

        let restored_diagnostics = restored_stats.diagnostics.lock().unwrap();
        let state = restored_diagnostics.channel_state(1).unwrap();
        assert_eq!(state.test_queue, vec![step.clone()]);
        assert_eq!(state.test_results, vec![result.clone()]);
        assert_eq!(state.test_suite_selected_row, Some(0));
        assert_eq!(
            state.test_suite_run_mode,
            TestSuiteRunMode::PossibleNrcsOnly
        );
        assert_eq!(state.test_suite_fill_auto_template, "10 03; 27 03");
        assert_eq!(state.test_suite_seq_editor_step_id, Some(step.id));
        assert!(state.test_suite_show_help);
        assert_eq!(state.test_suite_search, "routine");
        assert_eq!(state.test_run_error, "previous failure");
        assert_eq!(state.test_run.snapshot_results(), vec![result.clone()]);
        assert_eq!(state.test_run.current_step(), Some(step));
        assert!(!state.test_run.is_running());
    }

    #[test]
    fn restores_legacy_script_and_test_suite_fields() {
        let directory =
            std::env::temp_dir().join(format!("pcan_session_legacy_{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let script_path = directory.join("legacy.py");
        fs::write(&script_path, "print('legacy')\n").unwrap();

        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let stats = Arc::new(crate::state::SharedStats::default());
        let mut app = PcanProFdApp::new(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(
                crate::script_engine::ScriptController::default(),
            )),
        );

        let step = UdsTestStep::new(
            "Read VIN",
            0x22,
            None,
            Some(0xF190),
            "22 F1 90".to_string(),
            true,
        );
        let mut cfg = sample_session_config();
        cfg.script_paths = vec![script_path.clone()];
        cfg.active_script_path = Some(script_path.clone());
        cfg.show_script_window = true;
        cfg.uds_test_queue_can1 = vec![step.clone()];
        cfg.uds_test_results_can1 = Vec::new();
        cfg.uds_test_queue_can2 = Vec::new();
        cfg.uds_test_results_can2 = Vec::new();
        cfg.cdd_can1_path = None;
        cfg.cdd_can2_path = None;
        cfg.dbc_can1_paths = Vec::new();
        cfg.dbc_can2_paths = Vec::new();
        cfg.ldf_can1_paths = Vec::new();
        cfg.ldf_can2_paths = Vec::new();

        let mut legacy_json = serde_json::to_value(&cfg).unwrap();
        let legacy_object = legacy_json.as_object_mut().unwrap();
        legacy_object.remove("script_state");
        legacy_object.remove("uds_test_suite_can1");
        legacy_object.remove("uds_test_suite_can2");
        legacy_object.remove("bus_stats_open");
        legacy_object.remove("bus_stats_warn_pct");
        legacy_object.remove("bus_stats_err_pct");
        let cfg: SessionConfig = serde_json::from_value(legacy_json).unwrap();

        cfg.apply_to_app(&mut app).unwrap();

        {
            let script = app.script.lock().unwrap();
            assert!(script.show_window);
            assert_eq!(script.scripts.len(), 2);
            assert_eq!(script.active_idx, 1);
            assert_eq!(script.scripts[1].path, Some(script_path.clone()));
            assert_eq!(script.scripts[1].code, "print('legacy')\n");
        }

        let diagnostics = stats.diagnostics.lock().unwrap();
        let state = diagnostics.channel_state(1).unwrap();
        assert_eq!(state.test_queue, vec![step.clone()]);
        assert!(state.test_results.is_empty());
        assert!(state.test_run.snapshot_results().is_empty());
    }

    #[test]
    fn captures_and_restores_graphs_and_per_channel_cdd_paths() {
        let cdd_path = std::env::temp_dir().join(format!(
            "pcan_session_{}_{}.cdd",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(&cdd_path, "<ROOT/>").unwrap();

        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let stats = Arc::new(crate::state::SharedStats::default());
        let app = PcanProFdApp::new(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(
                crate::script_engine::ScriptController::default(),
            )),
        );
        {
            let mut trace_ui = app.trace_ui.lock().unwrap();
            trace_ui.graph_windows.push(GraphWindowState {
                id: 8,
                title: "Powertrain".to_string(),
                signal_search: String::new(),
                signals: vec![GraphSignalSelection {
                    channel: 2,
                    id: 0x123,
                    is_extended: false,
                    message_name: "EngineStatus".to_string(),
                    signal_name: "Speed".to_string(),
                    style: PlotStyle::Linear,
                }],
                paused: false,
                paused_series: None,
                collected_series: None,
                collected_frame_count: 0,
                collected_last_timestamp: 0.0,
                collected_signals: Vec::new(),
                collected_version: 0,
                collected_dbc_generation: (0, 0),
                collected_message_groups: None,
                scaled_cache: None,
                measure_time_enabled: false,
                time_markers: [None, None],
            });
        }
        {
            let mut diagnostics = stats.diagnostics.lock().unwrap();
            diagnostics.channel_state_mut(1).unwrap().cdd_file_path = Some(cdd_path.clone());
            diagnostics.channel_state_mut(2).unwrap().cdd_file_path = Some(cdd_path.clone());
            diagnostics.channel_state_mut(1).unwrap().uds_addressing = UdsAddressing::Functional;
            diagnostics.channel_state_mut(1).unwrap().tester_present = TesterPresentConfig {
                enabled: true,
                interval_ms: 1_000,
                ..Default::default()
            };
            diagnostics
                .channel_state_mut(1)
                .unwrap()
                .add_custom_service("Custom", "Write VIN", &[0x2E, 0xF1, 0x90, 0x31, 0x32]);
            diagnostics.channel_state_mut(2).unwrap().custom_pdu_input = "3E 00".to_string();
        }

        let config = SessionConfig::from_app(&app);
        assert_eq!(config.cdd_can1_path, Some(cdd_path.clone()));
        assert_eq!(config.cdd_can2_path, Some(cdd_path.clone()));
        assert_eq!(config.uds_addressing_can1, UdsAddressing::Functional);
        assert!(config.tester_present_can1.enabled);
        assert_eq!(config.graph_windows.len(), 1);
        assert_eq!(config.graph_windows[0].title, "Powertrain");

        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let restored_stats = Arc::new(crate::state::SharedStats::default());
        let mut restored_app = PcanProFdApp::new(
            cmd_tx,
            Arc::clone(&restored_stats),
            Arc::new(std::sync::Mutex::new(
                crate::script_engine::ScriptController::default(),
            )),
        );
        config.apply_to_app(&mut restored_app).unwrap();

        let trace_ui = restored_app.trace_ui.lock().unwrap();
        assert_eq!(trace_ui.graph_windows.len(), 1);
        assert_eq!(trace_ui.graph_windows[0].id, 1);
        assert_eq!(trace_ui.graph_windows[0].title, "Powertrain");
        assert_eq!(trace_ui.graph_windows[0].signals[0].signal_name, "Speed");
        assert!(!trace_ui.graph_windows[0].paused);
        drop(trace_ui);

        let diagnostics = restored_stats.diagnostics.lock().unwrap();
        assert_eq!(
            diagnostics.channel_state(1).unwrap().cdd_file_path,
            Some(cdd_path.clone())
        );
        assert_eq!(diagnostics.channel_state(1).unwrap().transport.channel, 1);
        assert_eq!(
            diagnostics.channel_state(1).unwrap().uds_addressing,
            UdsAddressing::Functional
        );
        assert!(diagnostics.channel_state(1).unwrap().tester_present.enabled);
        let ch1_custom: Vec<_> = diagnostics
            .channel_state(1)
            .unwrap()
            .services
            .iter()
            .filter(|s| s.is_custom)
            .collect();
        assert_eq!(ch1_custom.len(), 1);
        assert_eq!(ch1_custom[0].name, "Write VIN");
        assert_eq!(ch1_custom[0].request_hex, "2E F1 90 31 32");
        assert_eq!(
            diagnostics.channel_state(1).unwrap().custom_pdu_input,
            "2E F1 90 31 32"
        );
        assert_eq!(
            diagnostics.channel_state(2).unwrap().cdd_file_path,
            Some(cdd_path.clone())
        );
        assert_eq!(diagnostics.channel_state(2).unwrap().transport.channel, 2);
        assert_eq!(
            diagnostics.channel_state(2).unwrap().custom_pdu_input,
            "3E 00"
        );
        drop(diagnostics);
        fs::remove_file(cdd_path).unwrap();
    }

    #[test]
    fn round_trips_panels_and_panel_windows() {
        let panel = PanelDefinition {
            id: 7,
            title: "Imported Panel".to_string(),
            canvas_size: [800.0, 600.0],
            grid_size: 16.0,
            guides: Vec::new(),
            widgets: vec![],
        };
        let mut cfg = sample_session_config();
        cfg.panels = vec![panel.clone()];
        cfg.panel_windows = vec![
            PanelWindowState {
                panel_id: 7,
                is_open: true,
                design_mode: false,
            },
            PanelWindowState {
                panel_id: 3,
                is_open: false,
                design_mode: true,
            },
        ];
        let mut rpm = crate::panel::EnvVar::new(crate::panel::EnvVarType::Int(1200));
        rpm.initial_value = crate::panel::EnvVarType::Int(0);
        rpm.min_value = Some(crate::panel::EnvVarBound::Int(0));
        rpm.max_value = Some(crate::panel::EnvVarBound::Int(9000));
        rpm.metadata = crate::panel::EnvVarMetadata {
            min: 0.0,
            max: 9000.0,
            initial: crate::panel::EnvVarType::Int(0),
            unit: "rpm".to_string(),
        };
        cfg.env_vars.insert("rpm".to_string(), rpm);

        let json = serde_json::to_string(&cfg).unwrap();
        let loaded: SessionConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.panels, vec![panel.clone()]);
        assert_eq!(loaded.panel_windows, cfg.panel_windows);
        assert_eq!(loaded.env_vars, cfg.env_vars);

        // Backwards compatibility: a session with panels but no panel_windows
        // entries auto-populates closed Run/Preview windows on apply.
        let mut legacy_json = serde_json::to_value(&cfg).unwrap();
        legacy_json.as_object_mut().unwrap().remove("panel_windows");
        let mut legacy: SessionConfig = serde_json::from_value(legacy_json).unwrap();
        assert!(legacy.panel_windows.is_empty());
        assert_eq!(legacy.panels, vec![panel.clone()]);
        legacy.cdd_can1_path = None;
        legacy.cdd_can2_path = None;

        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let stats = Arc::new(crate::state::SharedStats::default());
        let mut app = PcanProFdApp::new(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(
                crate::script_engine::ScriptController::default(),
            )),
        );
        legacy.apply_to_app(&mut app).unwrap();
        assert_eq!(
            app.panels
                .iter()
                .map(|p| p.lock().unwrap().clone())
                .collect::<Vec<_>>(),
            vec![panel.clone()]
        );
        assert_eq!(app.panel_windows.len(), 1);
        let window = app.panel_windows.get(&7).unwrap();
        assert!(!window.lock().unwrap().is_open);
        assert!(!window.lock().unwrap().design_mode);
        assert_eq!(
            app.stats.env_vars.lock().unwrap()["rpm"].value,
            crate::panel::EnvVarType::Int(1200)
        );
    }

    #[test]
    fn fault_rules_are_saved_but_restored_disarmed() {
        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let stats = Arc::new(crate::state::SharedStats::default());
        let app = PcanProFdApp::new(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        {
            let mut store = stats.faults.lock().unwrap();
            let id = store.allocate_id();
            let mut rule = FaultRule::new(
                id,
                "CRC invert",
                1,
                0x321,
                false,
                crate::tx_generator::fault::FaultKind::CorruptCrc {
                    byte_index: 7,
                    xor_mask: 0xFF,
                },
                crate::tx_generator::fault::InjectionDuration::shot(5),
            );
            rule.arm();
            rule.injected_count = 4;
            store.rules.push(rule);
            store.total_injected = 4;
        }

        let cfg = SessionConfig::from_app(&app);
        assert_eq!(cfg.fault_rules.len(), 1);
        assert!(
            cfg.fault_rules[0].enabled,
            "saved state reflects live arming"
        );

        let json = serde_json::to_string(&cfg).unwrap();
        let loaded: SessionConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.fault_rules.len(), 1);

        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let restored_stats = Arc::new(crate::state::SharedStats::default());
        let mut restored_app = PcanProFdApp::new(
            cmd_tx,
            Arc::clone(&restored_stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        loaded.apply_to_app(&mut restored_app).unwrap();

        let store = restored_stats.faults.lock().unwrap();
        assert_eq!(store.rules.len(), 1);
        assert_eq!(store.rules[0].name, "CRC invert");
        assert_eq!(store.rules[0].target_can_id, 0x321);
        assert!(!store.rules[0].enabled, "reloaded rules must be disarmed");
        assert_eq!(store.rules[0].injected_count, 0);
        assert_eq!(store.total_injected, 0);
        assert!(store.master_enabled);
        assert_eq!(store.next_rule_id, 2);
        assert_eq!(
            store.rules[0].duration,
            crate::tx_generator::fault::InjectionDuration::ShotCount {
                remaining: 5,
                total: 5
            }
        );
    }

    #[test]
    fn round_trips_measurement_mode_and_defaults_legacy_to_hardware() {
        let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let stats = Arc::new(crate::state::SharedStats::default());
        let mut app = PcanProFdApp::new(
            cmd_tx,
            Arc::clone(&stats),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        app.mode = MeasurementMode::Simulation;

        let cfg = SessionConfig::from_app(&app);
        assert_eq!(cfg.mode, MeasurementMode::Simulation);
        let json = serde_json::to_string(&cfg).unwrap();
        let loaded: SessionConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.mode, MeasurementMode::Simulation);

        let (cmd_tx2, _cmd_rx2) = tokio::sync::mpsc::unbounded_channel();
        let mut restored = PcanProFdApp::new(
            cmd_tx2,
            Arc::new(crate::state::SharedStats::default()),
            Arc::new(std::sync::Mutex::new(ScriptController::default())),
        );
        loaded.apply_to_app(&mut restored).unwrap();
        assert_eq!(restored.mode, MeasurementMode::Simulation);

        // Legacy session JSON without `mode` must default to Hardware.
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value.as_object_mut().unwrap().remove("mode");
        let legacy: SessionConfig = serde_json::from_value(value).unwrap();
        assert_eq!(legacy.mode, MeasurementMode::Hardware);
    }
}
