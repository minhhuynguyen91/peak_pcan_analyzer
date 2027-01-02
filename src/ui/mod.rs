pub mod bus_stats;
mod cdd_panel;
mod console_panel;
mod fault_panel;
mod lin_panel;
mod panel_panel;
mod script_panel;
pub(crate) mod simulation;
mod statusbar;
pub mod theme;
mod toolbar;
mod trace;
mod tx_panel;
mod workspace;

use std::collections::{HashMap, HashSet};
use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use tokio::sync::mpsc;

use crate::arxml::ArxmlDatabase;
use crate::control_api::{ApiBusContext, SharedScriptController};
use crate::dbc::{DbcDatabase, DbcSignalInfo};
use crate::filter::{AnalysisFilter, TraceFrame};
use crate::ldf::LdfDatabase;
use crate::panel::editor::PanelClipboard;
use crate::panel::{
    DataBinding, PanelDefinition, PanelExportFile, PanelWidget, PanelWindowState, WidgetKind,
};
use crate::state::{ChannelProtocol, SharedStats, WorkerCommand};

use panel_panel::{render_panel_popups, PanelEditorTransientState};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementMode {
    #[default]
    Hardware,
    Simulation,
}

impl MeasurementMode {
    pub fn is_simulation(self) -> bool {
        matches!(self, Self::Simulation)
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum PlotStyle {
    #[default]
    Linear,
    Step,
    Points,
    StepPoints,
}

impl PlotStyle {
    pub const ALL: [PlotStyle; 4] = [
        PlotStyle::Linear,
        PlotStyle::Step,
        PlotStyle::Points,
        PlotStyle::StepPoints,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PlotStyle::Linear => "Linear",
            PlotStyle::Step => "Step",
            PlotStyle::Points => "Points",
            PlotStyle::StepPoints => "Step + Points",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) struct GraphSignalSelection {
    pub channel: u8,
    pub id: u32,
    pub is_extended: bool,
    pub message_name: String,
    pub signal_name: String,
    #[serde(default)]
    pub style: PlotStyle,
}

#[derive(Debug)]
pub(crate) struct GraphWindowState {
    pub id: u64,
    pub title: String,
    pub signal_search: String,
    pub signals: Vec<GraphSignalSelection>,
    pub paused: bool,
    pub paused_series: Option<Vec<GraphSeries>>,
    pub measure_time_enabled: bool,
    pub time_markers: [Option<f64>; 2],
    /// Cached collected series so the trace is not re-decoded on every repaint.
    pub collected_series: Option<Vec<GraphSeries>>,
    pub collected_frame_count: usize,
    pub collected_last_timestamp: f64,
    pub collected_signals: Vec<GraphSignalSelection>,
    /// Bumped whenever the displayed series data changes so presentation
    /// caches (scaled points) can be reused across marker/hover repaints.
    pub collected_version: u64,
    /// DBC generation used to build `collected_series`; a reload triggers a
    /// full rebuild so enum labels refresh.
    pub collected_dbc_generation: (u64, u64),
    /// Cached message -> selected series index built when `signals` change.
    pub collected_message_groups: Option<HashMap<(u8, u32, bool), MessageSignalGroup>>,
    /// Cached scaled points/axes for the current series version.
    pub scaled_cache: Option<GraphScaledCache>,
}

/// Selected signals grouped by the CAN message that carries them. Cached in
/// `GraphWindowState` so incremental collection does not rebuild it per batch.
#[derive(Clone, Debug, Default)]
pub(crate) struct MessageSignalGroup {
    pub names: Vec<String>,
    pub targets: Vec<(String, Vec<usize>)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GraphScaledCacheKey {
    pub data_version: u64,
    pub paused: bool,
    pub selection_signature: u64,
    pub dbc_generation_can1: u64,
    pub dbc_generation_can2: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct ScaledSeriesData {
    pub unit: String,
    pub points: Vec<[f64; 2]>,
    pub t0: f64,
    pub t1: f64,
    pub min: f64,
    pub max: f64,
    pub is_discrete: bool,
    pub style: PlotStyle,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct GraphScaledCache {
    pub key: GraphScaledCacheKey,
    pub items: Vec<ScaledSeriesData>,
}

#[derive(Clone, Debug)]
pub(crate) struct GraphSeries {
    pub label: String,
    pub color: egui::Color32,
    pub points: Vec<[f64; 2]>,
    pub latest_value: Option<String>,
    pub value_labels: Vec<(f64, String)>,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub message: String,
    pub expires_at: Instant,
    pub is_error: bool,
}

impl Toast {
    pub fn new(message: impl Into<String>, is_error: bool) -> Self {
        Self {
            message: message.into(),
            expires_at: Instant::now() + Duration::from_millis(1500),
            is_error,
        }
    }
}

pub struct TraceUiState {
    pub filter_can1: AnalysisFilter,
    pub filter_can2: AnalysisFilter,
    pub focused_row_can1: Option<usize>,
    pub focused_row_can2: Option<usize>,
    pub auto_follow_can1: bool,
    pub auto_follow_can2: bool,
    pub focus_scroll_can1: Option<usize>,
    pub focus_scroll_can2: Option<usize>,
    pub toast_can1: Option<Toast>,
    pub toast_can2: Option<Toast>,
    pub show_can1_window: bool,
    pub show_can2_window: bool,
    pub show_console_window: bool,
    pub dbc_can1: DbcDatabase,
    pub dbc_can2: DbcDatabase,
    pub arxml_can1: ArxmlDatabase,
    pub arxml_can2: ArxmlDatabase,
    pub dbc_error: Option<String>,
    pub arxml_error: Option<String>,
    pub ldf_can1: LdfDatabase,
    pub ldf_can2: LdfDatabase,
    pub ldf_error: Option<String>,
    pub dark_mode: bool,
    pub expanded_rows: HashSet<(u8, usize)>,
    pub paused_can1: bool,
    pub paused_can2: bool,
    pub paused_frames_can1: Option<Vec<TraceFrame>>,
    pub paused_frames_can2: Option<Vec<TraceFrame>>,
    pub graph_windows: Vec<GraphWindowState>,
    pub next_graph_window_id: u64,
    /// Cached DBC signal catalogs shared by graph windows, invalidated by the
    /// database's generation counter instead of rebuilt on every repaint.
    pub dbc_can1_catalog: Vec<DbcSignalInfo>,
    pub dbc_can1_catalog_generation: u64,
    pub dbc_can2_catalog: Vec<DbcSignalInfo>,
    pub dbc_can2_catalog_generation: u64,
}

impl Default for TraceUiState {
    fn default() -> Self {
        Self {
            filter_can1: AnalysisFilter::default(),
            filter_can2: AnalysisFilter::default(),
            show_can1_window: false,
            show_can2_window: false,
            show_console_window: false,
            dbc_can1: DbcDatabase::default(),
            dbc_can2: DbcDatabase::default(),
            arxml_can1: ArxmlDatabase::default(),
            arxml_can2: ArxmlDatabase::default(),
            dbc_error: None,
            arxml_error: None,
            ldf_can1: LdfDatabase::default(),
            ldf_can2: LdfDatabase::default(),
            ldf_error: None,
            dark_mode: true,
            expanded_rows: HashSet::new(),
            paused_can1: false,
            paused_can2: false,
            paused_frames_can1: None,
            paused_frames_can2: None,
            focused_row_can1: None,
            focused_row_can2: None,
            auto_follow_can1: true,
            auto_follow_can2: true,
            focus_scroll_can1: None,
            focus_scroll_can2: None,
            toast_can1: None,
            toast_can2: None,
            graph_windows: Vec::new(),
            next_graph_window_id: 1,
            dbc_can1_catalog: Vec::new(),
            dbc_can1_catalog_generation: 0,
            dbc_can2_catalog: Vec::new(),
            dbc_can2_catalog_generation: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_windows_are_closed_by_default() {
        let state = TraceUiState::default();

        assert!(!state.show_can1_window);
        assert!(!state.show_can2_window);
    }

    fn test_app() -> PcanProFdApp {
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let stats = Arc::new(SharedStats::default());
        // Keep the trace buffer tiny so these UI tests do not distort the
        // process-wide RSS measurement in the backend stress test.
        stats.set_max_trace_frames(16);
        PcanProFdApp::new(
            cmd_tx,
            stats,
            Arc::new(Mutex::new(crate::script_engine::ScriptController::default())),
        )
    }

    fn temp_panel_path(name: &str) -> std::path::PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "pcan_panel_ui_test_{}_{name}.json",
            std::process::id()
        ));
        path
    }

    #[test]
    fn create_and_remove_panel_updates_window_state_and_active_index() {
        let mut app = test_app();
        assert_eq!(app.panels.len(), 1);
        assert_eq!(app.panels[0].lock().unwrap().title, "Panel");

        let design_id = app.create_panel(true);
        assert_eq!(design_id, 2);
        assert_eq!(app.active_panel_idx, 1);
        {
            let state = app.panel_windows.get(&design_id).unwrap().lock().unwrap();
            assert!(state.is_open);
            assert!(state.design_mode);
        }

        let preview_id = app.create_panel(false);
        assert_eq!(preview_id, 3);
        {
            let state = app.panel_windows.get(&preview_id).unwrap().lock().unwrap();
            assert!(state.is_open);
            assert!(!state.design_mode);
        }

        app.close_panel(design_id);
        assert!(
            !app.panel_windows
                .get(&design_id)
                .unwrap()
                .lock()
                .unwrap()
                .is_open
        );

        app.remove_panel(preview_id);
        assert_eq!(app.panels.len(), 2);
        assert_eq!(app.active_panel_idx, 1);
        assert!(!app.panel_windows.contains_key(&preview_id));
        assert!(!app.panel_editor_transient.contains_key(&preview_id));

        app.remove_panel(design_id);
        assert_eq!(app.panels.len(), 1);
        assert_eq!(app.active_panel_idx, 0);

        app.open_panel(42);
        let state = app.panel_windows.get(&42).unwrap().lock().unwrap();
        assert!(state.is_open);
        assert!(!state.design_mode);
    }

    #[test]
    fn save_config_marks_panel_history_saved() {
        use crate::ui::panel_panel::PanelEditorTransientState;

        let mut app = test_app();
        let transient = Arc::new(Mutex::new(PanelEditorTransientState::default()));
        {
            let mut t = transient.lock().unwrap();
            let mut panel = app.panels[0].lock().unwrap();
            let mut selection = Vec::new();
            t.history
                .record_mutation(&mut panel, &mut selection, Some("test"), |p, _| {
                    p.title = "Edited".to_string();
                });
            assert!(t.history.is_dirty());
        }
        app.panel_editor_transient.insert(1, transient.clone());
        app.mark_all_panels_saved();
        assert!(!transient.lock().unwrap().history.is_dirty());
    }

    #[test]
    fn import_panel_supports_export_envelope_and_legacy_definition() {
        let mut app = test_app();
        let export = PanelExportFile::from_panel(
            &PanelDefinition {
                id: 99,
                title: "Panel".to_string(),
                canvas_size: [640.0, 480.0],
                grid_size: 8.0,
                guides: Vec::new(),
                widgets: vec![PanelWidget {
                    id: 1,
                    pos: [48.0, 48.0],
                    size: [120.0, 40.0],
                    binding: DataBinding::EnvVar {
                        name: "mode".to_string(),
                    },
                    kind: WidgetKind::default(),
                    hidden: false,
                    read_only: false,
                }],
            },
            &HashMap::from([(
                "mode".to_string(),
                crate::panel::EnvVar::new(crate::panel::EnvVarType::String("auto".to_string())),
            )]),
        );
        let envelope_path = temp_panel_path("envelope");
        std::fs::write(
            &envelope_path,
            serde_json::to_string_pretty(&export).unwrap(),
        )
        .unwrap();
        let new_id = app
            .import_panel_from_path(&envelope_path)
            .expect("export envelope imports");
        std::fs::remove_file(&envelope_path).ok();

        assert_eq!(new_id, 2);
        assert_eq!(app.active_panel_idx, 1);
        {
            let imported = app.panels[1].lock().unwrap();
            assert_eq!(imported.id, 2);
            assert_eq!(imported.title, "Panel (Imported)");
            // Existing default panel uses widget IDs 1..=3.
            assert_eq!(imported.widgets[0].id, 4);
            assert_eq!(imported.canvas_size, [640.0, 480.0]);
        }
        assert_eq!(
            app.stats.env_vars.lock().unwrap()["mode"].value,
            crate::panel::EnvVarType::String("auto".to_string())
        );
        {
            let state = app.panel_windows.get(&new_id).unwrap().lock().unwrap();
            assert!(state.is_open);
            assert!(!state.design_mode);
        }

        let legacy = PanelDefinition {
            id: 7,
            title: "Legacy".to_string(),
            canvas_size: [800.0, 600.0],
            grid_size: 16.0,
            guides: Vec::new(),
            widgets: Vec::new(),
        };
        let legacy_path = temp_panel_path("legacy");
        std::fs::write(&legacy_path, serde_json::to_string(&legacy).unwrap()).unwrap();
        let legacy_id = app
            .import_panel_from_path(&legacy_path)
            .expect("bare PanelDefinition imports");
        std::fs::remove_file(&legacy_path).ok();
        assert_eq!(legacy_id, 3);
        assert_eq!(app.active_panel_idx, 2);
        assert_eq!(app.panels[2].lock().unwrap().title, "Legacy");
        assert!(
            app.panel_windows
                .get(&legacy_id)
                .unwrap()
                .lock()
                .unwrap()
                .is_open
        );

        let invalid_path = temp_panel_path("invalid");
        std::fs::write(&invalid_path, "{ not json").unwrap();
        assert_eq!(app.import_panel_from_path(&invalid_path), None);
        std::fs::remove_file(&invalid_path).ok();
    }
}

pub struct PcanProFdApp {
    pub(crate) cmd_tx: mpsc::UnboundedSender<WorkerCommand>,
    pub(crate) stats: Arc<SharedStats>,
    pub(crate) mode: MeasurementMode,
    pub(crate) sim_session: Option<simulation::GuiSimulationSession>,
    pub(crate) start_time: Option<Instant>,
    pub(crate) show_test_suite_window: bool,
    /// Fault & Error Injection popup window visibility.
    pub(crate) show_fault_panel: bool,
    /// Pending frame selection for the Fault Injector rule builder.
    pub(crate) pending_fault_target: Option<fault_panel::FaultTargetRequest>,
    /// Brings the Fault Injector window to the front on next render.
    pub(crate) focus_fault_panel: bool,
    pub bus_stats_window: bus_stats::BusStatsWindowState,
    pub(crate) can1_enabled: bool,
    pub(crate) can2_enabled: bool,
    pub(crate) can1_protocol: ChannelProtocol,
    pub(crate) can2_protocol: ChannelProtocol,
    pub(crate) can1_bitrate: String,
    pub(crate) can2_bitrate: String,
    pub(crate) lin1_bitrate: u16,
    pub(crate) lin2_bitrate: u16,
    pub(crate) trace_ui: Arc<Mutex<TraceUiState>>,
    pub(crate) ldf_db: crate::ldf::LdfDatabase,
    pub(crate) ldf_file_name: Option<String>,
    pub(crate) lin_scheduler: crate::lin::scheduler::LinSchedulerState,
    pub(crate) lin_scheduler_table: String,
    pub(crate) lin_scheduler_channel: u8,
    pub(crate) lin_scheduler_last_tick: Option<std::time::Instant>,
    pub(crate) dark_mode: bool,
    pub(crate) script: SharedScriptController,
    pub(crate) control_bus: Option<Arc<ApiBusContext>>,
    pub(crate) offline_mode: bool,
    pub(crate) offline_file_name: Option<String>,
    pub(crate) offline_frame_count: usize,
    pub(crate) offline_duration_s: f64,
    /// The panels edited/shown in the Panel Designer window.
    pub(crate) panels: Vec<Arc<Mutex<PanelDefinition>>>,
    /// Per-panel popup window state (open/closed + Design/Preview mode).
    pub(crate) panel_windows: HashMap<u64, Arc<Mutex<PanelWindowState>>>,
    pub(crate) panel_editor_transient: HashMap<u64, Arc<Mutex<PanelEditorTransientState>>>,
    /// Shared in-process clipboard for panel widgets/styles/bindings.
    pub(crate) panel_clipboard: Arc<Mutex<PanelClipboard>>,
    pub(crate) active_panel_idx: usize,
    pub(crate) show_env_vars_window: bool,
    pub(crate) new_env_var_name: String,
    pub(crate) new_env_var_type: usize,
    pub(crate) new_env_var_value: String,
    pub(crate) new_env_var_min: String,
    pub(crate) new_env_var_max: String,
    pub(crate) new_env_var_reset_on_restart: bool,
    pub(crate) new_env_var_error: String,
    pub(crate) new_env_var_filter: String,
}

impl PcanProFdApp {
    pub fn new(
        cmd_tx: mpsc::UnboundedSender<WorkerCommand>,
        stats: Arc<SharedStats>,
        script: SharedScriptController,
    ) -> Self {
        Self::new_with_control_bus(cmd_tx, stats, script, None)
    }

    pub fn new_with_control_bus(
        cmd_tx: mpsc::UnboundedSender<WorkerCommand>,
        stats: Arc<SharedStats>,
        script: SharedScriptController,
        control_bus: Option<Arc<ApiBusContext>>,
    ) -> Self {
        Self {
            cmd_tx,
            stats,
            mode: MeasurementMode::Hardware,
            sim_session: None,
            start_time: None,
            show_test_suite_window: false,
            show_fault_panel: false,
            pending_fault_target: None,
            focus_fault_panel: false,
            bus_stats_window: bus_stats::BusStatsWindowState::default(),
            can1_enabled: true,
            can2_enabled: true,
            can1_protocol: ChannelProtocol::Can,
            can2_protocol: ChannelProtocol::Can,
            can1_bitrate: "500 kbit/s | Data: 2 Mbit/s".to_string(),
            can2_bitrate: "500 kbit/s | Data: 2 Mbit/s".to_string(),
            lin1_bitrate: 19_200,
            lin2_bitrate: 19_200,
            trace_ui: Arc::new(Mutex::new(TraceUiState::default())),
            ldf_db: crate::ldf::LdfDatabase::default(),
            ldf_file_name: None,
            lin_scheduler: crate::lin::scheduler::LinSchedulerState::default(),
            lin_scheduler_table: String::new(),
            lin_scheduler_channel: 1,
            lin_scheduler_last_tick: None,
            dark_mode: true,
            script,
            control_bus,
            offline_mode: false,
            offline_file_name: None,
            offline_frame_count: 0,
            offline_duration_s: 0.0,
            panels: {
                let panel = PanelDefinition {
                    id: 1,
                    title: "Panel".to_string(),
                    canvas_size: [800.0, 600.0],
                    grid_size: 16.0,
                    guides: Vec::new(),
                    widgets: vec![
                        PanelWidget {
                            id: 1,
                            pos: [40.0, 40.0],
                            size: [100.0, 40.0],
                            binding: DataBinding::None,
                            kind: WidgetKind::Switch {
                                on_value: 1.0,
                                off_value: 0.0,
                                label: "Switch".to_string(),
                            },
                            hidden: false,
                            read_only: false,
                        },
                        PanelWidget {
                            id: 2,
                            pos: [160.0, 40.0],
                            size: [60.0, 60.0],
                            binding: DataBinding::None,
                            kind: WidgetKind::Led {
                                on_value: 1.0,
                                off_value: 0.0,
                                on_color: [0, 255, 0, 255],
                                off_color: [80, 80, 80, 255],
                                label: "LED".to_string(),
                            },
                            hidden: false,
                            read_only: false,
                        },
                        PanelWidget {
                            id: 3,
                            pos: [40.0, 100.0],
                            size: [120.0, 30.0],
                            binding: DataBinding::None,
                            kind: WidgetKind::NumericInput {
                                min: 0.0,
                                max: 100.0,
                                step: 1.0,
                                unit: "".to_string(),
                                label: "Value".to_string(),
                                send_on_change: false,
                            },
                            hidden: false,
                            read_only: false,
                        },
                    ],
                };
                vec![Arc::new(Mutex::new(panel))]
            },
            panel_windows: HashMap::from([(1, Arc::new(Mutex::new(PanelWindowState::new(1))))]),
            active_panel_idx: 0,
            panel_editor_transient: HashMap::new(),
            panel_clipboard: Arc::new(Mutex::new(PanelClipboard::default())),
            show_env_vars_window: false,
            new_env_var_name: String::new(),
            new_env_var_type: 0,
            new_env_var_value: "0".to_string(),
            new_env_var_min: String::new(),
            new_env_var_max: String::new(),
            new_env_var_reset_on_restart: true,
            new_env_var_error: String::new(),
            new_env_var_filter: String::new(),
        }
    }

    /// Ensure a panel has an open window state, creating it with `is_open =
    /// true` and `design_mode = false` when absent.
    pub fn open_panel(&mut self, panel_id: u64) {
        self.panel_windows
            .entry(panel_id)
            .or_insert_with(|| Arc::new(Mutex::new(PanelWindowState::new(panel_id))))
            .lock()
            .unwrap()
            .is_open = true;
        if let Some(transient) = self.panel_editor_transient.get(&panel_id) {
            transient.lock().unwrap().synced_bindings_fingerprint = None;
        }
    }

    pub fn close_panel(&mut self, panel_id: u64) {
        if let Some(state) = self.panel_windows.get(&panel_id) {
            state.lock().unwrap().is_open = false;
        }
        self.stats.panel_runtime.release_panel_bindings(panel_id);
        self.stats.unregister_panel_repaint_context(panel_id);
        if let Some(transient) = self.panel_editor_transient.get(&panel_id) {
            if let Ok(mut transient_guard) = transient.lock() {
                transient_guard.synced_bindings_fingerprint = None;
                transient_guard.cached_values = None;
                transient_guard.cached_runtime_revision = None;
                transient_guard.cached_env_fingerprint = 0;
            }
        }
    }

    /// Mark every open panel's editor history as saved (workspace Save Config).
    pub fn mark_all_panels_saved(&mut self) {
        for transient in self.panel_editor_transient.values() {
            if let Ok(mut guard) = transient.lock() {
                guard.history.mark_saved();
            }
        }
    }

    /// Remove a panel and its window state, keeping `active_panel_idx` valid.
    pub fn remove_panel(&mut self, panel_id: u64) {
        self.stats.panel_runtime.release_panel_bindings(panel_id);
        self.stats.unregister_panel_repaint_context(panel_id);
        self.panels.retain(|p| p.lock().unwrap().id != panel_id);
        self.panel_windows.remove(&panel_id);
        self.panel_editor_transient.remove(&panel_id);
        if self.active_panel_idx >= self.panels.len() {
            self.active_panel_idx = self.panels.len().saturating_sub(1);
        }
    }

    /// Import a `.panel.json` export from `path`, adding it to the workspace and
    /// opening it in Run Mode (`is_open = true, design_mode = false`).
    pub fn import_panel_from_path(&mut self, path: &std::path::Path) -> Option<u64> {
        let contents = std::fs::read_to_string(path).ok()?;
        let export: PanelExportFile = serde_json::from_str(&contents)
            .or_else(|_| {
                serde_json::from_str::<PanelDefinition>(&contents).map(|panel| PanelExportFile {
                    format_version: 1,
                    panel,
                    referenced_env_vars: Default::default(),
                })
            })
            .ok()?;
        let env_vars = self.stats.env_vars.clone();
        let Ok(mut env_guard) = env_vars.lock() else {
            return None;
        };
        let imported_env_names = export
            .referenced_env_vars
            .keys()
            .filter(|name| !env_guard.contains_key(*name))
            .cloned()
            .collect::<Vec<_>>();
        let new_id = export.into_workspace(&mut self.panels, &mut env_guard);
        drop(env_guard);
        for name in imported_env_names {
            if let Err(error) = self.stats.notify_env_var_changed(&name) {
                self.stats.set_error(Some(error));
            }
        }
        self.active_panel_idx = self
            .panels
            .iter()
            .position(|p| p.lock().unwrap().id == new_id)
            .unwrap_or(0);
        self.open_panel(new_id);
        if let Some(state) = self.panel_windows.get(&new_id) {
            state.lock().unwrap().design_mode = false;
        }
        Some(new_id)
    }

    /// Create a blank panel and open its popup window, optionally in Design Mode.
    pub fn create_panel(&mut self, design_mode: bool) -> u64 {
        let new_id = self
            .panels
            .iter()
            .map(|p| p.lock().unwrap().id)
            .max()
            .unwrap_or(0)
            + 1;
        self.panels.push(Arc::new(Mutex::new(PanelDefinition {
            id: new_id,
            title: format!("Panel {}", new_id),
            canvas_size: [800.0, 600.0],
            grid_size: 16.0,
            guides: Vec::new(),
            widgets: Vec::new(),
        })));
        self.active_panel_idx = self.panels.len() - 1;
        self.open_panel(new_id);
        if let Some(state) = self.panel_windows.get(&new_id) {
            state.lock().unwrap().design_mode = design_mode;
        }
        new_id
    }
    pub fn is_simulation_mode(&self) -> bool {
        self.mode.is_simulation()
    }

    pub fn window_title(&self) -> &'static str {
        match self.mode {
            MeasurementMode::Hardware => "In-House CANoe-Style Analysis (PEAK PCAN-USB Pro FD)",
            MeasurementMode::Simulation => "In-House CANoe-Style Analysis (Simulation Mode)",
        }
    }

    /// Starts a GUI simulation session using the current channel configuration.
    pub fn start_simulation(&mut self) -> Result<(), String> {
        if self.sim_session.is_some() {
            return Ok(());
        }
        let session = simulation::GuiSimulationSession::start(
            simulation::GuiSimulationConfig {
                can1_enabled: self.can1_enabled,
                can2_enabled: self.can2_enabled,
                can1_protocol: self.can1_protocol,
                can2_protocol: self.can2_protocol,
                can1_bitrate: &self.can1_bitrate,
                can2_bitrate: &self.can2_bitrate,
                control_bus: self.control_bus.clone(),
            },
            Arc::clone(&self.stats),
            Arc::clone(&self.script),
        )?;
        self.sim_session = Some(session);
        self.start_time = Some(Instant::now());
        Ok(())
    }

    /// Starts `script` on the active simulation session. Returns an error
    /// without auto-starting if no simulation session is currently running.
    pub fn start_script_in_simulation(
        &self,
        script: &crate::script_engine::ScriptEntry,
    ) -> Result<(), String> {
        let Some(session) = self.sim_session.as_ref() else {
            return Err("Start simulation before running scripts".to_string());
        };
        session.start_script(script).map(|_| ())
    }

    /// Stops any active GUI simulation session cleanly.
    pub fn stop_simulation(&mut self) {
        if let Some(mut session) = self.sim_session.take() {
            session.stop();
        }
        self.start_time = None;
    }

    /// Transmits a Quick TX test frame on `channel` via either the active
    /// simulation session or the hardware worker.
    pub fn send_quick_tx(&self, channel: u8) -> Result<(), String> {
        if self.is_simulation_mode() {
            let Some(session) = self.sim_session.as_ref() else {
                return Err("Quick TX failed: simulation session is not running.".to_string());
            };
            session.send_quick_tx(channel)
        } else {
            self.cmd_tx
                .send(WorkerCommand::SendTestFrame { channel })
                .map_err(|err| format!("Hardware Quick TX failed: {err}"))
        }
    }

    /// Resets trace frames, channel TX/RX counters, and bus statistics without
    /// stopping an active hardware or simulation session.
    pub fn reset_measurement_counters(&self) {
        self.stats.reset_counters();
        if let Ok(mut bus_stats) = self.stats.bus_stats.lock() {
            bus_stats.reset_all();
        }
    }
}

impl eframe::App for PcanProFdApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        theme::apply_theme(ctx, self.dark_mode);
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(
            self.window_title().to_string(),
        ));

        self.stats.register_repaint_context(ctx.clone());
        self.stats.clear_view_dirty();

        let is_running = self.stats.is_running.load(Ordering::Relaxed);

        if is_running {
            // Low-frequency heartbeat only for the elapsed-time label; live data
            // views are woken by SharedStats::notify_view_data_changed.
            ctx.request_repaint_after(Duration::from_millis(500));
        } else if self.stats.fault_active_count() > 0 {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        toolbar::render_toolbar(self, ctx, is_running);
        statusbar::render_statusbar(self, ctx, is_running);
        workspace::render_workspace(self, ctx);
        workspace::render_test_suite_window(self, ctx);
        tx_panel::render_tx_generator_window(self, ctx);
        fault_panel::render_fault_window(self, ctx);
        lin_panel::render_lin_generator_window(self, ctx);
        script_panel::render_script_window(self, ctx);
        cdd_panel::render_diag_window(self, ctx);
        console_panel::render_console_window(self, ctx);

        render_panel_popups(self, ctx, self.dark_mode);

        if self.bus_stats_window.open {
            let selected_channel = self.bus_stats_window.selected_channel;
            let (dbc_names, arxml_names) = {
                let guard = self.trace_ui.lock().unwrap();
                if selected_channel == 0 {
                    (
                        guard.dbc_can1.message_names.clone(),
                        guard.arxml_can1.message_names.clone(),
                    )
                } else {
                    (
                        guard.dbc_can2.message_names.clone(),
                        guard.arxml_can2.message_names.clone(),
                    )
                }
            };
            let mut msg_names = dbc_names;
            for (key, value) in arxml_names {
                msg_names.entry(key).or_insert(value);
            }
            let mut bus_stats = self.stats.bus_stats.lock().unwrap();
            self.bus_stats_window
                .show(ctx, &mut bus_stats, &msg_names, self.dark_mode);
        }
    }
}
