pub mod inspector;
pub mod widgets;

use crate::dbc::DbcDatabase;
use crate::panel::editor::{
    align_selection, apply_auto_layout, match_selection_size, paste_binding_to_selection,
    reorder_selection_in_panel, smart_snap_drag, smart_snap_resize, widgets_intersecting_rect,
    AlignOp, AutoLayoutKind, PanelClipboard, PanelHistory, PanelSnapshot, ZOrderOp,
};
use crate::panel::runtime::PanelValueSnapshot;
use crate::panel::{
    ChannelId, DataBinding, EnvVar, EnvVarBound, EnvVarMetadata, EnvVarStore, EnvVarType,
    EnvVarsExportFile, Guide, GuideAxis, Orientation, PanelDefinition, PanelExportFile,
    PanelRuntimeState, PanelWidget, PanelWindowState, WidgetKind,
};
use crate::state::WorkerCommand;
use crate::ui::theme;
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::sync::{atomic::Ordering, Arc, Mutex};
use tokio::sync::mpsc;

/// Fixed width of the Design Mode widget palette side panel.
const PALETTE_PANEL_WIDTH: f32 = 176.0;
/// Fixed width of the Design Mode property inspector side panel.
const INSPECTOR_PANEL_WIDTH: f32 = 264.0;
/// Minimum virtual canvas size so widgets can be placed beyond the nominal
/// `canvas_size` even when the window is small.
const MIN_CANVAS_WIDTH: f32 = 1600.0;
const MIN_CANVAS_HEIGHT: f32 = 1200.0;
/// Screen-space thickness of the canvas rulers in Design Mode.
const RULER_SIZE: f32 = 20.0;
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 3.0;

/// Common panel canvas presets shown in the Design Mode toolbar.
const CANVAS_PRESETS: &[(&str, [f32; 2])] = &[
    ("800×480", [800.0, 480.0]),
    ("1024×600", [1024.0, 600.0]),
    ("1280×800", [1280.0, 800.0]),
];

/// Virtual canvas size: at least the panel's nominal canvas, the minimum design
/// surface, and the currently available viewport so the grid fills and scales
/// up with the panel window as it is enlarged.
fn canvas_virtual_size(panel: &PanelDefinition, available: egui::Vec2) -> egui::Vec2 {
    egui::vec2(
        panel.canvas_size[0].max(MIN_CANVAS_WIDTH).max(available.x),
        panel.canvas_size[1].max(MIN_CANVAS_HEIGHT).max(available.y),
    )
}

/// Edge/corner handle used to resize the nominal panel canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CanvasResizeHandle {
    Right,
    Bottom,
    Corner,
}

/// Active tab of the Property Inspector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Widget,
    Binding,
    Visibility,
}

/// Per-panel transient editor state: drag/resize accumulators, snap setting,
/// DBC signal search query, selection, undo history, and the last-known window
/// rect (used to scope keyboard shortcuts to the focused popup).
#[derive(Clone)]
pub struct PanelEditorTransientState {
    drag_origin_positions: Vec<(u64, [f32; 2])>,
    drag_accumulated_delta: egui::Vec2,
    resize_origin_size: Option<[f32; 2]>,
    resize_accumulated_delta: egui::Vec2,
    snap_to_grid: bool,
    pub signal_search_query: String,
    /// Ordered multi-selection; the last ID is the primary selection.
    pub selected_widgets: Vec<u64>,
    marquee_start: Option<egui::Pos2>,
    marquee_current: Option<egui::Pos2>,
    marquee_base: Vec<u64>,
    pub inspector_tab: InspectorTab,
    pub history: PanelHistory,
    pub editor_message: Option<String>,
    editor_message_until: Option<std::time::Instant>,
    /// Canvas zoom factor in Design Mode.
    pub zoom: f32,
    /// Requested scroll offset for the next ScrollArea frame (zoom/fit/minimap).
    pending_scroll: Option<egui::Vec2>,
    /// Last observed scroll offset and viewport size (screen pixels).
    scroll_offset: egui::Vec2,
    canvas_viewport_size: egui::Vec2,
    pub show_rulers: bool,
    pub show_guides: bool,
    pub show_minimap: bool,
    pub smart_guides: bool,
    /// Smart-snap indicator coordinates for the current drag/resize.
    active_snap_x: Option<f32>,
    active_snap_y: Option<f32>,
    /// Index into `panel.guides` for a guide being dragged from a ruler.
    active_guide_drag: Option<usize>,
    /// Canvas edge/corner drag state (like resizing an OS window).
    canvas_resize_handle: Option<CanvasResizeHandle>,
    canvas_resize_origin: Option<[f32; 2]>,
    canvas_resize_accumulated: egui::Vec2,
    window_rect: Option<egui::Rect>,
    focused: bool,
    env_vars_requested: bool,
    confirm_delete: bool,
    delete_requested: bool,
    /// Cached panel display values, rebuilt only when the runtime revision or
    /// bound environment-variable values change.
    pub(crate) cached_runtime_revision: Option<u64>,
    pub(crate) cached_env_fingerprint: u64,
    pub(crate) cached_values: Option<PanelValueSnapshot>,
    /// Fingerprint of the DBC bindings last synchronized into the runtime.
    /// When unchanged, no per-repaint binding registry work is done.
    pub(crate) synced_bindings_fingerprint: Option<u64>,
    /// Cached widget draw order (GroupBox layer first, then z-order) keyed by
    /// a fingerprint of widget IDs and layers.
    layer_cache_fingerprint: Option<u64>,
    layer_order: Vec<usize>,
    /// Widgets whose display value changed on the last snapshot rebuild.
    last_changed_widgets: Vec<u64>,
    /// Unsaved-changes prompt visibility for the panel close button.
    close_prompt: bool,
    /// Diagnostics overlay toggle and rolling frame metrics.
    pub show_diagnostics: bool,
    diag_last_frame: Option<std::time::Instant>,
    diag_frame_ema_ms: f32,
    diag_work_ema_ms: f32,
    diag_fps: f32,
    diag_total_widgets: usize,
    diag_drawn_widgets: usize,
    diag_culled_widgets: usize,
}

impl Default for PanelEditorTransientState {
    fn default() -> Self {
        Self {
            drag_origin_positions: Vec::new(),
            drag_accumulated_delta: egui::Vec2::ZERO,
            resize_origin_size: None,
            resize_accumulated_delta: egui::Vec2::ZERO,
            snap_to_grid: true,
            signal_search_query: String::new(),
            selected_widgets: Vec::new(),
            marquee_start: None,
            marquee_current: None,
            marquee_base: Vec::new(),
            inspector_tab: InspectorTab::default(),
            history: PanelHistory::new(),
            editor_message: None,
            editor_message_until: None,
            zoom: 1.0,
            pending_scroll: None,
            scroll_offset: egui::Vec2::ZERO,
            canvas_viewport_size: egui::vec2(800.0, 600.0),
            show_rulers: true,
            show_guides: true,
            show_minimap: true,
            smart_guides: true,
            active_snap_x: None,
            active_snap_y: None,
            active_guide_drag: None,
            canvas_resize_handle: None,
            canvas_resize_origin: None,
            canvas_resize_accumulated: egui::Vec2::ZERO,
            window_rect: None,
            focused: false,
            env_vars_requested: false,
            confirm_delete: false,
            delete_requested: false,
            cached_runtime_revision: None,
            cached_env_fingerprint: 0,
            cached_values: None,
            synced_bindings_fingerprint: None,
            layer_cache_fingerprint: None,
            layer_order: Vec::new(),
            last_changed_widgets: Vec::new(),
            close_prompt: false,
            show_diagnostics: false,
            diag_last_frame: None,
            diag_frame_ema_ms: 0.0,
            diag_work_ema_ms: 0.0,
            diag_fps: 0.0,
            diag_total_widgets: 0,
            diag_drawn_widgets: 0,
            diag_culled_widgets: 0,
        }
    }
}

impl PanelEditorTransientState {
    pub fn primary_selected(&self) -> Option<u64> {
        self.selected_widgets.last().copied()
    }

    pub fn is_selected(&self, id: u64) -> bool {
        self.selected_widgets.contains(&id)
    }

    pub fn select_only(&mut self, id: u64) {
        self.selected_widgets.clear();
        self.selected_widgets.push(id);
    }

    pub fn add_selected(&mut self, id: u64) {
        if !self.is_selected(id) {
            self.selected_widgets.push(id);
        }
    }

    pub fn toggle_selected(&mut self, id: u64) {
        if let Some(pos) = self.selected_widgets.iter().position(|&x| x == id) {
            self.selected_widgets.remove(pos);
        } else {
            self.selected_widgets.push(id);
        }
    }

    pub fn set_editor_message(&mut self, message: impl Into<String>) {
        self.editor_message = Some(message.into());
        self.editor_message_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(1400));
    }

    pub fn clear_editor_message(&mut self) {
        self.editor_message = None;
        self.editor_message_until = None;
    }

    /// Set zoom while keeping the canvas point under `focus` (viewport-local
    /// screen offset) stationary.
    pub fn set_zoom_around(&mut self, new_zoom: f32, focus: egui::Vec2) {
        let new_zoom = new_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let old_zoom = self.zoom.max(MIN_ZOOM);
        let world = (self.scroll_offset + focus) / old_zoom;
        self.zoom = new_zoom;
        let scroll = world * new_zoom - focus;
        self.pending_scroll = Some(egui::vec2(scroll.x.max(0.0), scroll.y.max(0.0)));
    }

    pub fn set_zoom_centered(&mut self, new_zoom: f32) {
        let focus = self.canvas_viewport_size / 2.0;
        self.set_zoom_around(new_zoom, focus);
    }

    pub fn fit_to_view(&mut self, canvas_size: [f32; 2]) {
        let avail = (self.canvas_viewport_size - egui::vec2(RULER_SIZE + 24.0, RULER_SIZE + 24.0))
            .max(egui::vec2(120.0, 120.0));
        let fit_x = avail.x / canvas_size[0].max(1.0);
        let fit_y = avail.y / canvas_size[1].max(1.0);
        self.zoom = fit_x.min(fit_y).clamp(MIN_ZOOM, MAX_ZOOM);
        self.pending_scroll = Some(egui::Vec2::ZERO);
    }

    fn apply_click_selection(&mut self, id: u64, shift: bool, cmd: bool, toggle: bool) {
        if cmd {
            if toggle {
                self.toggle_selected(id);
            } else {
                self.add_selected(id);
            }
        } else if shift {
            self.add_selected(id);
        } else {
            self.select_only(id);
        }
    }
}

fn fnv_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

/// Fingerprint of the DBC bindings on a panel. Used to skip rebuilding the
/// runtime binding registry when widget bindings have not changed.
fn dbc_bindings_fingerprint(panel: &PanelDefinition) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for widget in &panel.widgets {
        match &widget.binding {
            DataBinding::DbcSignal {
                channel,
                message_id,
                signal_name,
            } => {
                hash = fnv_update(hash, &[1]);
                hash = fnv_update(hash, &[channel.0]);
                hash = fnv_update(hash, &message_id.to_le_bytes());
                hash = fnv_update(hash, &[3]);
                hash = fnv_update(hash, signal_name.as_bytes());
            }
            _ => hash = fnv_update(hash, &[0]),
        }
    }
    hash
}

/// Fingerprint of widget IDs and their background layer (Group Box vs.
/// normal) so the draw order can be cached across repaints. Moving/resizing a
/// widget does not change the order; add/delete/reorder does.
fn layer_order_fingerprint(panel: &PanelDefinition) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    hash = fnv_update(hash, &(panel.widgets.len() as u64).to_le_bytes());
    for widget in &panel.widgets {
        hash = fnv_update(hash, &widget.id.to_le_bytes());
        let layer = if matches!(widget.kind, WidgetKind::GroupBox { .. }) {
            0u8
        } else {
            1u8
        };
        hash = fnv_update(hash, &[layer]);
    }
    hash
}

/// Fingerprint of environment-variable values referenced by a panel's
/// widgets. Cheap to recompute each repaint and catches all mutation paths.
fn env_binding_fingerprint(panel: &PanelDefinition, env_vars: &EnvVarStore) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for widget in &panel.widgets {
        if let DataBinding::EnvVar { name } = &widget.binding {
            hash = fnv_update(hash, name.as_bytes());
            match env_vars.get(name) {
                Some(var) => {
                    hash = fnv_update(hash, &[1]);
                    match &var.value {
                        EnvVarType::Float(v) => {
                            hash = fnv_update(hash, &[0]);
                            hash = fnv_update(hash, &v.to_le_bytes());
                        }
                        EnvVarType::Int(v) => {
                            hash = fnv_update(hash, &[1]);
                            hash = fnv_update(hash, &v.to_le_bytes());
                        }
                        EnvVarType::Bool(v) => {
                            hash = fnv_update(hash, &[2, u8::from(*v)]);
                        }
                        EnvVarType::String(v) => {
                            hash = fnv_update(hash, &[3]);
                            hash = fnv_update(hash, v.as_bytes());
                        }
                    }
                }
                None => {
                    hash = fnv_update(hash, &[0]);
                }
            }
        }
    }
    hash
}

fn snap_value(val: f32, grid_size: f32, snap: bool) -> f32 {
    if snap && grid_size > 0.0 {
        (val / grid_size).round() * grid_size
    } else {
        val
    }
}

fn default_widget_spec(name: &str) -> ([f32; 2], WidgetKind) {
    match name {
        "LED" => (
            [80.0, 50.0],
            WidgetKind::Led {
                on_value: 1.0,
                off_value: 0.0,
                on_color: [0, 255, 0, 255],
                off_color: [80, 80, 80, 255],
                label: "LED".to_string(),
            },
        ),
        "Switch" => (
            [100.0, 40.0],
            WidgetKind::Switch {
                on_value: 1.0,
                off_value: 0.0,
                label: "Switch".to_string(),
            },
        ),
        "Odometer" => (
            [120.0, 44.0],
            WidgetKind::Odometer {
                digits: 6,
                decimals: 2,
                unit: "km".to_string(),
                label: "Odometer".to_string(),
            },
        ),
        "Numeric Display" => (
            [110.0, 44.0],
            WidgetKind::NumericDisplay {
                decimals: 2,
                unit: String::new(),
                label: "Value".to_string(),
            },
        ),
        "Numeric Input" => (
            [120.0, 44.0],
            WidgetKind::NumericInput {
                min: 0.0,
                max: 100.0,
                step: 1.0,
                unit: String::new(),
                label: "Input".to_string(),
                send_on_change: true,
            },
        ),
        "Slider" => (
            [140.0, 36.0],
            WidgetKind::Slider {
                min: None,
                max: None,
                orientation: Orientation::Horizontal,
                label: "Slider".to_string(),
            },
        ),
        "Button" => (
            [90.0, 36.0],
            WidgetKind::Button {
                press_value: 1.0,
                release_value: Some(0.0),
                label: "Button".to_string(),
            },
        ),
        "Text Label" => (
            [100.0, 28.0],
            WidgetKind::TextLabel {
                text: "Label".to_string(),
                font_size: 14.0,
            },
        ),
        "Gauge" => (
            [140.0, 140.0],
            WidgetKind::Gauge {
                min: None,
                max: None,
                warn_threshold: None,
                danger_threshold: None,
                major_ticks: 5,
                unit: String::new(),
                label: "Gauge".to_string(),
            },
        ),
        "Progress Bar" => (
            [140.0, 32.0],
            WidgetKind::progress_bar(0.0, 100.0, "Progress"),
        ),
        "Enum ComboBox" => ([160.0, 36.0], WidgetKind::enum_combo_box("Mode")),
        "Hex Display" => ([100.0, 36.0], WidgetKind::hex_display(2, "Hex")),
        "Multi-State LED" => (
            [80.0, 60.0],
            WidgetKind::multi_state_led([128, 128, 128, 255], "State"),
        ),
        "Group Box" => (
            [240.0, 160.0],
            WidgetKind::group_box("Group", [100, 100, 100, 255]),
        ),
        "Text Input" => (
            [180.0, 48.0],
            WidgetKind::TextInput {
                placeholder: "Enter text...".to_string(),
                label: "Text Input".to_string(),
                send_on_enter: true,
                max_len: 128,
            },
        ),
        "Text Output" => (
            [180.0, 48.0],
            WidgetKind::TextOutput {
                prefix: String::new(),
                suffix: String::new(),
                label: "Text Output".to_string(),
                monospace: false,
            },
        ),
        "Checkbox" => (
            [120.0, 32.0],
            WidgetKind::Checkbox {
                on_value: 1.0,
                off_value: 0.0,
                label: "Checkbox".to_string(),
            },
        ),
        "Radio Group" => (
            [140.0, 80.0],
            WidgetKind::RadioGroup {
                options: Vec::new(),
                label: "Mode".to_string(),
            },
        ),
        "Dial" => (
            [110.0, 120.0],
            WidgetKind::Dial {
                min: None,
                max: None,
                unit: String::new(),
                label: "Dial".to_string(),
            },
        ),
        "Thermometer" => (
            [70.0, 150.0],
            WidgetKind::Thermometer {
                min: None,
                max: None,
                warn_threshold: None,
                danger_threshold: None,
                unit: "°C".to_string(),
                label: "Temp".to_string(),
            },
        ),
        "Tank Level" => (
            [90.0, 150.0],
            WidgetKind::TankLevel {
                min: None,
                max: None,
                fill_color: [0, 122, 255, 255],
                show_percentage: true,
                unit: "%".to_string(),
                label: "Tank".to_string(),
            },
        ),
        "Signal Tower" => (
            [70.0, 160.0],
            WidgetKind::SignalTower {
                warn_threshold: Some(70.0),
                danger_threshold: Some(90.0),
                label: "Status".to_string(),
            },
        ),
        _ => (
            [100.0, 28.0],
            WidgetKind::TextLabel {
                text: "Label".to_string(),
                font_size: 14.0,
            },
        ),
    }
}

const PALETTE_WIDGETS: &[(&str, &str)] = &[
    ("💡", "LED"),
    ("🔀", "Switch"),
    ("🚗", "Odometer"),
    ("🔢", "Numeric Display"),
    ("⌨️", "Numeric Input"),
    ("🎚️", "Slider"),
    ("🔘", "Button"),
    ("🔤", "Text Label"),
    ("📝", "Text Input"),
    ("📄", "Text Output"),
    ("⏲️", "Gauge"),
    ("📶", "Progress Bar"),
    ("🔽", "Enum ComboBox"),
    ("🔣", "Hex Display"),
    ("🚦", "Multi-State LED"),
    ("📦", "Group Box"),
    ("☑️", "Checkbox"),
    ("🎯", "Radio Group"),
    ("🎛️", "Dial"),
    ("🌡️", "Thermometer"),
    ("🛢️", "Tank Level"),
    ("🚨", "Signal Tower"),
];

mod canvas;
mod env_vars;
mod popup;

pub use popup::render_panel_popups;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_value_snaps_only_when_enabled_and_grid_positive() {
        assert_eq!(snap_value(23.0, 16.0, true), 16.0);
        assert_eq!(snap_value(24.0, 16.0, true), 32.0);
        assert_eq!(snap_value(23.0, 16.0, false), 23.0);
        assert_eq!(snap_value(23.0, 0.0, true), 23.0);
        assert_eq!(snap_value(-4.0, 0.0, false), -4.0);
    }

    #[test]
    fn canvas_virtual_size_fills_viewport_and_respects_minimum_and_panel_size() {
        let panel_with_size = |size: [f32; 2]| PanelDefinition {
            id: 1,
            title: "Panel".to_string(),
            canvas_size: size,
            grid_size: 16.0,
            guides: Vec::new(),
            widgets: Vec::new(),
        };
        let small = panel_with_size([800.0, 600.0]);

        // Small windows keep the minimum design surface.
        assert_eq!(
            canvas_virtual_size(&small, egui::vec2(400.0, 300.0)),
            egui::vec2(MIN_CANVAS_WIDTH, MIN_CANVAS_HEIGHT)
        );
        // Enlarging the window grows the canvas to fill the available area.
        assert_eq!(
            canvas_virtual_size(&small, egui::vec2(2200.0, 1300.0)),
            egui::vec2(2200.0, 1300.0)
        );
        // A panel configured larger than the window/minimum is never shrunk.
        let large = panel_with_size([3000.0, 2000.0]);
        assert_eq!(
            canvas_virtual_size(&large, egui::vec2(500.0, 400.0)),
            egui::vec2(3000.0, 2000.0)
        );
    }

    #[test]
    fn every_palette_widget_has_a_matching_default_spec() {
        assert_eq!(PALETTE_WIDGETS.len(), 22);
        for &(_icon, name) in PALETTE_WIDGETS {
            let (size, kind) = default_widget_spec(name);
            assert!(size[0] > 0.0 && size[1] > 0.0, "bad size for {name}");
            let matches_kind = matches!(
                (name, &kind),
                ("LED", WidgetKind::Led { .. })
                    | ("Switch", WidgetKind::Switch { .. })
                    | ("Odometer", WidgetKind::Odometer { .. })
                    | ("Numeric Display", WidgetKind::NumericDisplay { .. })
                    | ("Numeric Input", WidgetKind::NumericInput { .. })
                    | ("Slider", WidgetKind::Slider { .. })
                    | ("Button", WidgetKind::Button { .. })
                    | ("Text Label", WidgetKind::TextLabel { .. })
                    | ("Text Input", WidgetKind::TextInput { .. })
                    | ("Text Output", WidgetKind::TextOutput { .. })
                    | ("Gauge", WidgetKind::Gauge { .. })
                    | ("Progress Bar", WidgetKind::ProgressBar { .. })
                    | ("Enum ComboBox", WidgetKind::EnumComboBox { .. })
                    | ("Hex Display", WidgetKind::HexDisplay { .. })
                    | ("Multi-State LED", WidgetKind::MultiStateLed { .. })
                    | ("Group Box", WidgetKind::GroupBox { .. })
                    | ("Checkbox", WidgetKind::Checkbox { .. })
                    | ("Radio Group", WidgetKind::RadioGroup { .. })
                    | ("Dial", WidgetKind::Dial { .. })
                    | ("Thermometer", WidgetKind::Thermometer { .. })
                    | ("Tank Level", WidgetKind::TankLevel { .. })
                    | ("Signal Tower", WidgetKind::SignalTower { .. })
            );
            assert!(matches_kind, "palette {name} produced {kind:?}");
        }
    }
}
