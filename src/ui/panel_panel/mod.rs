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

/// Renders the canvas of a single panel: the grid backdrop, every widget (in
/// run/design mode), selection handles, keyboard shortcuts, and dispatches any
/// pending value/text writes to the runtime. All per-panel editor state lives
/// in `transient`; the panel definition is mutated in place.
#[allow(clippy::too_many_arguments)]
fn render_panel_canvas(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    panel: &mut PanelDefinition,
    runtime: &PanelRuntimeState,
    stats: &crate::state::SharedStats,
    snapshot: &PanelValueSnapshot,
    env_vars: &mut EnvVarStore,
    dbc_a: &DbcDatabase,
    dbc_b: &DbcDatabase,
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    dark_mode: bool,
    design_mode: bool,
    transient: &mut PanelEditorTransientState,
    clipboard: &mut PanelClipboard,
) {
    let viewport_hint = ui.available_rect_before_wrap();

    // Cmd/Ctrl + mouse wheel zooms around the pointer in Design Mode.
    if design_mode {
        let pointer = ctx.pointer_hover_pos();
        let scroll_wheel = ctx.input(|i| i.smooth_scroll_delta.y);
        let zoom_gesture = ctx.input(|i| i.zoom_delta());
        let mods = ctx.input(|i| i.modifiers);
        if pointer.is_some_and(|p| viewport_hint.contains(p)) {
            let factor = if (scroll_wheel.abs() > 0.01) && (mods.command || mods.ctrl) {
                ctx.input_mut(|i| {
                    i.smooth_scroll_delta = egui::Vec2::ZERO;
                    i.raw_scroll_delta = egui::Vec2::ZERO;
                });
                (scroll_wheel * 0.0025).exp()
            } else if (zoom_gesture - 1.0).abs() > 0.001 {
                zoom_gesture
            } else {
                1.0
            };
            if (factor - 1.0).abs() > 0.0001 {
                let pointer = pointer.unwrap();
                let focus = pointer - viewport_hint.min;
                transient.set_zoom_around(transient.zoom * factor, focus);
                ctx.request_repaint();
            }
        }
    }

    let zoom = if design_mode {
        transient.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    };
    let grid_size = panel.grid_size;
    let available_world = viewport_hint.size() / zoom;
    let virtual_world = canvas_virtual_size(panel, available_world);
    let virtual_size = virtual_world * zoom;
    let space_held = ctx.input(|i| i.key_down(egui::Key::Space));
    let dbc_pairs: [(ChannelId, &DbcDatabase); 2] = [(ChannelId(1), dbc_a), (ChannelId(2), dbc_b)];

    let mut scroll_area = egui::ScrollArea::both()
        .auto_shrink([false, false])
        .id_salt(("panel_canvas_scroll", panel.id));
    if let Some(offset) = transient.pending_scroll.take() {
        scroll_area = scroll_area.scroll_offset(offset);
    }

    let scroll_out = scroll_area.show(ui, |ui| {
        let (canvas_rect, canvas_response) =
            ui.allocate_exact_size(virtual_size, egui::Sense::click_and_drag());
        let canvas_origin = canvas_rect.min;
        let painter = ui.painter_at(canvas_rect);
        // Visible viewport in screen coordinates, used to skip painting and
        // interacting with widgets outside the visible canvas area.
        let visible_rect = canvas_rect.intersect(ui.clip_rect());
        let to_screen =
            |x: f32, y: f32| egui::pos2(canvas_origin.x + x * zoom, canvas_origin.y + y * zoom);
        let to_world = |p: egui::Pos2| {
            [
                (p.x - canvas_origin.x) / zoom,
                (p.y - canvas_origin.y) / zoom,
            ]
        };

        let panning = canvas_response.dragged_by(egui::PointerButton::Middle)
            || (space_held && canvas_response.dragged_by(egui::PointerButton::Primary));
        if panning {
            ui.scroll_with_delta(canvas_response.drag_delta());
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if space_held && canvas_response.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }

        let panel_rect = egui::Rect::from_min_size(
            canvas_origin,
            egui::vec2(panel.canvas_size[0] * zoom, panel.canvas_size[1] * zoom),
        );

        // background grid and nominal panel bounds in design mode
        if design_mode {
            painter.rect_filled(canvas_rect, 0.0, egui::Color32::from_gray(30));
            painter.rect_filled(panel_rect, 0.0, egui::Color32::from_gray(40));
            let step = grid_size * zoom;
            if step >= 3.0 && visible_rect.is_positive() {
                let mut x = canvas_origin.x
                    + ((visible_rect.left() - canvas_origin.x) / step).floor() * step;
                let y_start = canvas_origin.y
                    + ((visible_rect.top() - canvas_origin.y) / step).floor() * step;
                while x <= visible_rect.right() {
                    let mut y = y_start;
                    while y <= visible_rect.bottom() {
                        painter.circle_filled(
                            egui::Pos2::new(x, y),
                            1.0,
                            egui::Color32::from_gray(85),
                        );
                        y += step;
                    }
                    x += step;
                }
            }
            painter.rect_stroke(
                panel_rect,
                0.0,
                egui::Stroke::new(1.5_f32, egui::Color32::from_gray(120)),
                egui::StrokeKind::Inside,
            );
        }

        let mut pending_writes: Vec<(DataBinding, f64)> = Vec::new();
        let mut pending_text_writes: Vec<(DataBinding, String)> = Vec::new();
        let mut widget_interaction_this_frame = false;
        let mut widget_clicked_this_frame = false;

        // GroupBox first (background layer), everything else on top. Within
        // each layer the Vec order is the z-order (undoable). The order is
        // cached and only recomputed when widget IDs/layers change.
        let layer_fp = layer_order_fingerprint(panel);
        if transient.layer_cache_fingerprint != Some(layer_fp)
            || transient.layer_order.len() != panel.widgets.len()
        {
            let mut order: Vec<usize> = (0..panel.widgets.len()).collect();
            order.sort_by_key(|&i| {
                if matches!(panel.widgets[i].kind, WidgetKind::GroupBox { .. }) {
                    0
                } else {
                    1
                }
            });
            transient.layer_cache_fingerprint = Some(layer_fp);
            transient.layer_order = order;
        }
        let order_len = transient.layer_order.len();
        let mut drawn_widgets = 0usize;
        let mut culled_widgets = 0usize;

        for order_pos in 0..order_len {
            let idx = transient.layer_order[order_pos];
            if idx >= panel.widgets.len() {
                continue;
            }
            let (widget_id, pos, size, hidden) = {
                let w = &panel.widgets[idx];
                (w.id, w.pos, w.size, w.hidden)
            };
            let widget_rect = egui::Rect::from_min_size(
                to_screen(pos[0], pos[1]),
                egui::vec2(size[0] * zoom, size[1] * zoom),
            );
            if !widget_rect.intersects(visible_rect) {
                culled_widgets += 1;
                continue;
            }
            drawn_widgets += 1;

            // Render the widget (or hide it). Hidden widgets are omitted
            // from Preview Mode and shown as a ghost outline in Design Mode.
            if !(hidden && !design_mode) {
                if hidden {
                    painter.rect_filled(
                        widget_rect,
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(120, 120, 120, 28),
                    );
                    painter.rect_stroke(
                        widget_rect,
                        0.0,
                        egui::Stroke::new(1.0_f32, egui::Color32::from_gray(140)),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        widget_rect.min + egui::vec2(4.0, 2.0),
                        egui::Align2::LEFT_TOP,
                        "Hidden",
                        egui::FontId::proportional(10.0),
                        egui::Color32::from_gray(160),
                    );
                } else {
                    let w = &panel.widgets[idx];
                    let is_text_widget = matches!(
                        w.kind,
                        WidgetKind::TextInput { .. } | WidgetKind::TextOutput { .. }
                    );
                    if is_text_widget {
                        let current_text = snapshot.text(w.id);
                        let new_text = ui
                            .allocate_new_ui(
                                egui::UiBuilder::new()
                                    .max_rect(widget_rect)
                                    .id_salt(("panel_widget_ui", w.id)),
                                |ui| {
                                    crate::ui::panel_panel::widgets::render_text_widget(
                                        ui,
                                        widget_rect,
                                        w,
                                        current_text,
                                        dark_mode,
                                        design_mode,
                                    )
                                },
                            )
                            .inner;
                        if w.can_write_binding(design_mode) {
                            if let Some(txt) = new_text {
                                pending_text_writes.push((w.binding.clone(), txt));
                            }
                        }
                    } else {
                        let current_val = snapshot.numeric(w.id);
                        let env_range = if let DataBinding::EnvVar { name } = &w.binding {
                            env_vars.get(name).map(|var| {
                                let min = match &var.min_value {
                                    Some(crate::panel::EnvVarBound::Float(value)) => Some(*value),
                                    Some(crate::panel::EnvVarBound::Int(value)) => {
                                        Some(*value as f64)
                                    }
                                    None => None,
                                };
                                let max = match &var.max_value {
                                    Some(crate::panel::EnvVarBound::Float(value)) => Some(*value),
                                    Some(crate::panel::EnvVarBound::Int(value)) => {
                                        Some(*value as f64)
                                    }
                                    None => None,
                                };
                                (min, max)
                            })
                        } else {
                            None
                        };
                        let new_val = ui
                            .allocate_new_ui(
                                egui::UiBuilder::new()
                                    .max_rect(widget_rect)
                                    .id_salt(("panel_widget_ui", w.id)),
                                |ui| {
                                    crate::ui::panel_panel::widgets::render_widget(
                                        ui,
                                        widget_rect,
                                        w,
                                        current_val,
                                        env_range,
                                        dark_mode,
                                        design_mode,
                                    )
                                },
                            )
                            .inner;
                        if w.can_write_binding(design_mode) {
                            if let Some(val) = new_val {
                                pending_writes.push((w.binding.clone(), val));
                            }
                        }
                    }
                }
            }

            if design_mode {
                let is_selected = transient.is_selected(widget_id);
                let single_selection = transient.selected_widgets.len() == 1;
                let mut resizing = false;
                if is_selected {
                    painter.rect_stroke(
                        widget_rect,
                        0.0,
                        egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                        egui::StrokeKind::Outside,
                    );
                    if single_selection {
                        let handle = egui::Rect::from_min_size(
                            widget_rect.max - egui::vec2(8.0, 8.0),
                            egui::vec2(8.0, 8.0),
                        );
                        painter.rect_filled(handle, 0.0, egui::Color32::from_rgb(0, 180, 255));
                        let hr = ui.interact(
                            handle,
                            ui.id().with(("resize", widget_id)),
                            egui::Sense::drag(),
                        );
                        if hr.hovered() || hr.dragged() || hr.drag_started() {
                            resizing = true;
                            ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
                        }
                        if hr.drag_started() {
                            transient
                                .history
                                .begin_transaction(panel, &transient.selected_widgets);
                            transient.resize_origin_size = Some(panel.widgets[idx].size);
                            transient.resize_accumulated_delta = egui::Vec2::ZERO;
                            transient.active_snap_x = None;
                            transient.active_snap_y = None;
                        }
                        if hr.dragged() {
                            transient.resize_accumulated_delta += hr.drag_delta() / zoom;
                            if let Some(origin) = transient.resize_origin_size {
                                let snap = smart_snap_resize(
                                    panel,
                                    widget_id,
                                    pos,
                                    origin,
                                    [
                                        transient.resize_accumulated_delta.x,
                                        transient.resize_accumulated_delta.y,
                                    ],
                                    grid_size,
                                    transient.snap_to_grid,
                                    transient.smart_guides,
                                    6.0 / zoom,
                                );
                                panel.widgets[idx].size = snap.size;
                                transient.active_snap_x = snap.guide_x;
                                transient.active_snap_y = snap.guide_y;
                            }
                        }
                        if hr.drag_stopped() {
                            transient.resize_origin_size = None;
                            transient.active_snap_x = None;
                            transient.active_snap_y = None;
                            transient
                                .history
                                .commit_transaction(panel, &transient.selected_widgets);
                        }
                    }
                }

                let resp = ui.interact(
                    widget_rect,
                    ui.id().with(("select_w", widget_id)),
                    if resizing || space_held {
                        egui::Sense::hover()
                    } else {
                        egui::Sense::click_and_drag()
                    },
                );
                if !resizing && !space_held {
                    if resp.hovered() && !resp.dragged() {
                        ctx.set_cursor_icon(egui::CursorIcon::Grab);
                    }
                    if resp.drag_started() {
                        widget_interaction_this_frame = true;
                        let mods = ctx.input(|i| i.modifiers);
                        if !transient.is_selected(widget_id) {
                            if mods.command || mods.shift {
                                transient.add_selected(widget_id);
                            } else {
                                transient.select_only(widget_id);
                            }
                        }
                        transient.signal_search_query.clear();
                        transient.drag_origin_positions = panel
                            .widgets
                            .iter()
                            .filter(|w| transient.selected_widgets.contains(&w.id))
                            .map(|w| (w.id, w.pos))
                            .collect();
                        transient.drag_accumulated_delta = egui::Vec2::ZERO;
                        transient.active_snap_x = None;
                        transient.active_snap_y = None;
                        transient
                            .history
                            .begin_transaction(panel, &transient.selected_widgets);
                    }
                    if resp.dragged() {
                        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                        transient.drag_accumulated_delta += resp.drag_delta() / zoom;
                        let raw = [
                            transient.drag_accumulated_delta.x,
                            transient.drag_accumulated_delta.y,
                        ];
                        let origins = transient.drag_origin_positions.clone();
                        let moving_ids: Vec<u64> = origins.iter().map(|(id, _)| *id).collect();
                        let snap = smart_snap_drag(
                            panel,
                            &moving_ids,
                            &origins,
                            raw,
                            grid_size,
                            transient.snap_to_grid,
                            transient.smart_guides,
                            6.0 / zoom,
                        );
                        for (wide, origin) in &origins {
                            if let Some(w) = panel.widgets.iter_mut().find(|w| w.id == *wide) {
                                w.pos[0] = (origin[0] + snap.delta[0]).max(0.0);
                                w.pos[1] = (origin[1] + snap.delta[1]).max(0.0);
                            }
                        }
                        transient.active_snap_x = snap.guide_x;
                        transient.active_snap_y = snap.guide_y;
                    }
                    if resp.drag_stopped() {
                        transient.drag_origin_positions.clear();
                        transient.drag_accumulated_delta = egui::Vec2::ZERO;
                        transient.active_snap_x = None;
                        transient.active_snap_y = None;
                        transient
                            .history
                            .commit_transaction(panel, &transient.selected_widgets);
                    }
                    if resp.clicked() {
                        widget_interaction_this_frame = true;
                        widget_clicked_this_frame = true;
                        let mods = ctx.input(|i| i.modifiers);
                        transient.apply_click_selection(widget_id, mods.shift, mods.command, true);
                        transient.signal_search_query.clear();
                        transient.marquee_start = None;
                        transient.marquee_current = None;
                        transient.marquee_base.clear();
                    }
                }
            }
        }

        // Canvas edge/corner resize handles (like window borders). The
        // nominal panel bounds are anchored at the canvas origin, so dragging
        // the right edge changes width, the bottom edge changes height, and
        // the bottom-right corner changes both.
        if design_mode {
            const EDGE_HANDLE: f32 = 10.0;
            const CORNER_HANDLE: f32 = 16.0;
            let right_edge = egui::Rect::from_min_max(
                egui::pos2(
                    panel_rect.right() - EDGE_HANDLE * 0.5,
                    panel_rect.top() + CORNER_HANDLE.min(panel_rect.height() * 0.3),
                ),
                egui::pos2(
                    panel_rect.right() + EDGE_HANDLE * 0.5,
                    panel_rect.bottom() - CORNER_HANDLE.min(panel_rect.height() * 0.3),
                ),
            );
            let bottom_edge = egui::Rect::from_min_max(
                egui::pos2(
                    panel_rect.left() + CORNER_HANDLE.min(panel_rect.width() * 0.3),
                    panel_rect.bottom() - EDGE_HANDLE * 0.5,
                ),
                egui::pos2(
                    panel_rect.right() - CORNER_HANDLE.min(panel_rect.width() * 0.3),
                    panel_rect.bottom() + EDGE_HANDLE * 0.5,
                ),
            );
            let corner_edge = egui::Rect::from_min_max(
                egui::pos2(
                    panel_rect.right() - CORNER_HANDLE,
                    panel_rect.bottom() - CORNER_HANDLE,
                ),
                egui::pos2(panel_rect.right(), panel_rect.bottom()),
            );
            let handles = [
                (
                    CanvasResizeHandle::Right,
                    right_edge,
                    egui::CursorIcon::ResizeHorizontal,
                    "Drag to resize canvas width",
                ),
                (
                    CanvasResizeHandle::Bottom,
                    bottom_edge,
                    egui::CursorIcon::ResizeVertical,
                    "Drag to resize canvas height",
                ),
                (
                    CanvasResizeHandle::Corner,
                    corner_edge,
                    egui::CursorIcon::ResizeNwSe,
                    "Drag to resize canvas width and height",
                ),
            ];
            let accent = egui::Color32::from_rgb(0, 190, 255);
            let idle_handle = egui::Color32::from_rgba_unmultiplied(0, 180, 255, 150);
            let mut canvas_resize_active = false;

            for (kind, hit_rect, cursor, hint) in handles {
                let id_salt = match kind {
                    CanvasResizeHandle::Right => 0u8,
                    CanvasResizeHandle::Bottom => 1,
                    CanvasResizeHandle::Corner => 2,
                };
                let resp = ui
                    .interact(
                        hit_rect,
                        ui.id().with(("canvas_resize", panel.id, id_salt)),
                        egui::Sense::drag(),
                    )
                    .on_hover_text(hint);
                let hot =
                    resp.hovered() || resp.dragged() || resp.drag_started() || resp.drag_stopped();
                if hot {
                    canvas_resize_active = true;
                    ctx.set_cursor_icon(cursor);
                }
                if resp.drag_started() {
                    transient
                        .history
                        .begin_transaction(panel, &transient.selected_widgets);
                    transient.canvas_resize_handle = Some(kind);
                    transient.canvas_resize_origin = Some(panel.canvas_size);
                    transient.canvas_resize_accumulated = egui::Vec2::ZERO;
                }
                if resp.dragged() {
                    transient.canvas_resize_accumulated += resp.drag_delta() / zoom;
                    if let (Some(origin), Some(active_handle)) = (
                        transient.canvas_resize_origin,
                        transient.canvas_resize_handle,
                    ) {
                        let delta = transient.canvas_resize_accumulated;
                        let mut new_size = origin;
                        if matches!(
                            active_handle,
                            CanvasResizeHandle::Right | CanvasResizeHandle::Corner
                        ) {
                            new_size[0] = (origin[0] + delta.x).clamp(240.0, 4096.0).round();
                        }
                        if matches!(
                            active_handle,
                            CanvasResizeHandle::Bottom | CanvasResizeHandle::Corner
                        ) {
                            new_size[1] = (origin[1] + delta.y).clamp(240.0, 4096.0).round();
                        }
                        panel.canvas_size = new_size;
                    }
                }
                if resp.drag_stopped() {
                    transient.canvas_resize_handle = None;
                    transient.canvas_resize_origin = None;
                    transient.canvas_resize_accumulated = egui::Vec2::ZERO;
                    transient
                        .history
                        .commit_transaction(panel, &transient.selected_widgets);
                }

                let handle_color = if hot { accent } else { idle_handle };
                match kind {
                    CanvasResizeHandle::Right => {
                        if hot {
                            painter.line_segment(
                                [panel_rect.right_top(), panel_rect.right_bottom()],
                                egui::Stroke::new(2.0_f32, accent),
                            );
                        }
                        let grip = egui::Rect::from_center_size(
                            egui::pos2(panel_rect.right() - 2.0, panel_rect.center().y),
                            egui::vec2(3.0, 34.0),
                        );
                        painter.rect_filled(grip, 1.5, handle_color);
                    }
                    CanvasResizeHandle::Bottom => {
                        if hot {
                            painter.line_segment(
                                [panel_rect.left_bottom(), panel_rect.right_bottom()],
                                egui::Stroke::new(2.0_f32, accent),
                            );
                        }
                        let grip = egui::Rect::from_center_size(
                            egui::pos2(panel_rect.center().x, panel_rect.bottom() - 2.0),
                            egui::vec2(34.0, 3.0),
                        );
                        painter.rect_filled(grip, 1.5, handle_color);
                    }
                    CanvasResizeHandle::Corner => {
                        if hot {
                            painter.rect_filled(
                                corner_edge,
                                0.0,
                                egui::Color32::from_rgba_unmultiplied(0, 180, 255, 35),
                            );
                            painter.rect_stroke(
                                corner_edge,
                                0.0,
                                egui::Stroke::new(1.5_f32, accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let corner = panel_rect.right_bottom();
                        for i in 0..3 {
                            let offset = 5.0 + i as f32 * 4.0;
                            painter.line_segment(
                                [
                                    egui::pos2(corner.x - offset, corner.y - 3.0),
                                    egui::pos2(corner.x - 3.0, corner.y - offset),
                                ],
                                egui::Stroke::new(1.5_f32, handle_color),
                            );
                        }
                    }
                }
            }
            if canvas_resize_active {
                widget_interaction_this_frame = true;
            }
        }

        transient.diag_total_widgets = panel.widgets.len();
        transient.diag_drawn_widgets = drawn_widgets;
        transient.diag_culled_widgets = culled_widgets;

        // Rubber-band marquee selection on empty canvas.
        if design_mode && !space_held && !widget_interaction_this_frame {
            let widget_dragging = !transient.drag_origin_positions.is_empty()
                || transient.resize_origin_size.is_some();
            if !widget_dragging && canvas_response.drag_started_by(egui::PointerButton::Primary) {
                if let Some(pos) = canvas_response.interact_pointer_pos() {
                    let mods = ctx.input(|i| i.modifiers);
                    transient.marquee_start = Some(pos);
                    transient.marquee_current = Some(pos);
                    if mods.shift || mods.command {
                        transient.marquee_base = transient.selected_widgets.clone();
                    } else {
                        transient.marquee_base.clear();
                        transient.selected_widgets.clear();
                    }
                }
            }
            if transient.marquee_start.is_some() {
                if let Some(pos) = ctx.pointer_interact_pos() {
                    transient.marquee_current = Some(pos);
                }
                if canvas_response.dragged_by(egui::PointerButton::Primary) {
                    if let (Some(start), Some(cur)) =
                        (transient.marquee_start, transient.marquee_current)
                    {
                        let a = to_world(start);
                        let b = to_world(cur);
                        let min = [a[0].min(b[0]).max(0.0), a[1].min(b[1]).max(0.0)];
                        let max = [a[0].max(b[0]).max(0.0), a[1].max(b[1]).max(0.0)];
                        let hits = widgets_intersecting_rect(panel, min, max);
                        let mods = ctx.input(|i| i.modifiers);
                        if mods.command {
                            let mut sel = transient.marquee_base.clone();
                            for id in hits {
                                if let Some(p) = sel.iter().position(|x| *x == id) {
                                    sel.remove(p);
                                } else {
                                    sel.push(id);
                                }
                            }
                            transient.selected_widgets = sel;
                        } else {
                            let mut sel = transient.marquee_base.clone();
                            for id in hits {
                                if !sel.contains(&id) {
                                    sel.push(id);
                                }
                            }
                            transient.selected_widgets = sel;
                        }
                        transient.signal_search_query.clear();
                    }
                }
                let released = canvas_response.drag_stopped_by(egui::PointerButton::Primary)
                    || !ctx.input(|i| i.pointer.primary_down());
                if released {
                    transient.marquee_start = None;
                    transient.marquee_current = None;
                    transient.marquee_base.clear();
                }
            }
            if canvas_response.clicked()
                && !widget_clicked_this_frame
                && transient.marquee_start.is_none()
            {
                let mods = ctx.input(|i| i.modifiers);
                if !(mods.shift || mods.command) {
                    transient.selected_widgets.clear();
                    transient.signal_search_query.clear();
                }
            }
        } else if panning {
            transient.marquee_start = None;
            transient.marquee_current = None;
            transient.marquee_base.clear();
        }

        if let (Some(a), Some(b)) = (transient.marquee_start, transient.marquee_current) {
            let rect = egui::Rect::from_two_pos(a, b);
            painter.rect_filled(
                rect,
                0.0,
                egui::Color32::from_rgba_unmultiplied(0, 120, 255, 35),
            );
            painter.rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                egui::StrokeKind::Inside,
            );
        }

        if design_mode && !ctx.wants_keyboard_input() && transient.focused {
            let ids = transient.selected_widgets.clone();
            let mut undo_requested = false;
            let mut redo_requested = false;
            let mut duplicate_requested = false;
            let mut delete_requested = false;
            let mut deselect_requested = false;
            let mut copy_requested = false;
            let mut cut_requested = false;
            let mut paste_requested = false;
            let mut select_all_requested = false;
            let mut move_delta = egui::Vec2::ZERO;
            let mut resize_single: Option<(f32, f32)> = None;
            let step = if ctx.input(|i| i.modifiers.shift) {
                1.0
            } else if grid_size > 0.0 {
                grid_size
            } else {
                8.0
            };
            let redo_mods = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
            ctx.input_mut(|i| {
                if i.consume_key(redo_mods, egui::Key::Z)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::Y)
                {
                    redo_requested = true;
                } else if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z) {
                    undo_requested = true;
                }

                let arrow_mods = i.modifiers;
                let left = i.consume_key(arrow_mods, egui::Key::ArrowLeft);
                let right = i.consume_key(arrow_mods, egui::Key::ArrowRight);
                let up = i.consume_key(arrow_mods, egui::Key::ArrowUp);
                let down = i.consume_key(arrow_mods, egui::Key::ArrowDown);
                if !ids.is_empty() {
                    if arrow_mods.command {
                        let mut dw = 0.0;
                        let mut dh = 0.0;
                        if left {
                            dw -= step;
                        }
                        if right {
                            dw += step;
                        }
                        if up {
                            dh -= step;
                        }
                        if down {
                            dh += step;
                        }
                        resize_single = Some((dw, dh));
                    } else {
                        if left {
                            move_delta.x -= step;
                        }
                        if right {
                            move_delta.x += step;
                        }
                        if up {
                            move_delta.y -= step;
                        }
                        if down {
                            move_delta.y += step;
                        }
                    }
                }

                if !ids.is_empty() {
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                        || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
                    {
                        delete_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                        deselect_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::D)
                        || i.consume_key(egui::Modifiers::CTRL, egui::Key::D)
                    {
                        duplicate_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::C)
                        || i.consume_key(egui::Modifiers::CTRL, egui::Key::C)
                    {
                        copy_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::X)
                        || i.consume_key(egui::Modifiers::CTRL, egui::Key::X)
                    {
                        cut_requested = true;
                    }
                }
                if i.consume_key(egui::Modifiers::COMMAND, egui::Key::V)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::V)
                {
                    paste_requested = true;
                }
                if i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::A)
                {
                    select_all_requested = true;
                }
            });

            if select_all_requested {
                transient.selected_widgets = panel.widgets.iter().map(|w| w.id).collect();
                transient.signal_search_query.clear();
            }
            if undo_requested {
                transient
                    .history
                    .undo(panel, &mut transient.selected_widgets);
                transient.clear_editor_message();
            }
            if redo_requested {
                transient
                    .history
                    .redo(panel, &mut transient.selected_widgets);
                transient.clear_editor_message();
            }

            if !ids.is_empty() && (move_delta != egui::Vec2::ZERO || resize_single.is_some()) {
                let key = format!("edit:{:?}", ids);
                if let Some((dw, dh)) = resize_single {
                    if ids.len() == 1 {
                        transient.history.record_mutation(
                            panel,
                            &mut transient.selected_widgets,
                            Some(&key),
                            |p, _| {
                                if let Some(w) = p.widgets.iter_mut().find(|w| w.id == ids[0]) {
                                    w.size[0] = (w.size[0] + dw).max(24.0);
                                    w.size[1] = (w.size[1] + dh).max(24.0);
                                }
                            },
                        );
                    }
                } else {
                    transient.history.record_mutation(
                        panel,
                        &mut transient.selected_widgets,
                        Some(&key),
                        |p, _| {
                            for w in &mut p.widgets {
                                if ids.contains(&w.id) {
                                    w.pos[0] = (w.pos[0] + move_delta.x).max(0.0);
                                    w.pos[1] = (w.pos[1] + move_delta.y).max(0.0);
                                }
                            }
                        },
                    );
                }
            }

            if delete_requested {
                transient.history.record_mutation(
                    panel,
                    &mut transient.selected_widgets,
                    None,
                    |p, sel| {
                        p.widgets.retain(|w| !ids.contains(&w.id));
                        sel.clear();
                    },
                );
            } else if deselect_requested {
                transient.selected_widgets.clear();
            } else if duplicate_requested && !ids.is_empty() {
                let grid = panel.grid_size;
                transient.history.record_mutation(
                    panel,
                    &mut transient.selected_widgets,
                    None,
                    |p, sel| {
                        let new_ids = PanelClipboard::duplicate_widgets(p, &ids, grid);
                        if !new_ids.is_empty() {
                            *sel = new_ids;
                        }
                    },
                );
            } else if copy_requested && !ids.is_empty() {
                if clipboard.copy_widgets(panel, &ids) {
                    transient.set_editor_message("Copied");
                }
            } else if cut_requested && !ids.is_empty() {
                if clipboard.copy_widgets(panel, &ids) {
                    transient.history.record_mutation(
                        panel,
                        &mut transient.selected_widgets,
                        None,
                        |p, sel| {
                            p.widgets.retain(|w| !ids.contains(&w.id));
                            sel.clear();
                        },
                    );
                    transient.set_editor_message("Cut");
                }
            } else if paste_requested && clipboard.has_widgets() {
                let grid = panel.grid_size;
                transient.history.record_mutation(
                    panel,
                    &mut transient.selected_widgets,
                    None,
                    |p, sel| {
                        let new_ids = clipboard.paste_widgets(p, grid);
                        if !new_ids.is_empty() {
                            *sel = new_ids;
                        }
                    },
                );
                transient.set_editor_message("Pasted");
            }
        }

        if !pending_writes.is_empty() {
            for (binding, val) in pending_writes.drain(..) {
                let changed =
                    runtime.write_binding_value(&binding, val, &mut *env_vars, &dbc_pairs, cmd_tx);
                if changed {
                    if let DataBinding::EnvVar { name } = binding {
                        if let Err(error) = stats.notify_env_var_changed(&name) {
                            stats.set_error(Some(error));
                        }
                    }
                }
            }
        }

        for (binding, text) in pending_text_writes.drain(..) {
            if runtime.write_binding_text(&binding, text, &mut *env_vars) {
                if let DataBinding::EnvVar { name } = binding {
                    if let Err(error) = stats.notify_env_var_changed(&name) {
                        stats.set_error(Some(error));
                    }
                }
            }
        }

        canvas_origin
    });

    let canvas_origin = scroll_out.inner;
    let viewport = scroll_out.inner_rect;
    transient.canvas_viewport_size = viewport.size();
    transient.scroll_offset = scroll_out.state.offset;

    if !design_mode || viewport.width() <= 1.0 || viewport.height() <= 1.0 {
        return;
    }

    // Rulers, guide lines, minimap, and smart-snap indicators are rendered as
    // an overlay in screen space so they stay crisp and fixed while zooming.
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(viewport), |ui| {
        ui.set_clip_rect(viewport);
        let painter = ui.painter().with_clip_rect(viewport);
        let world_to_screen =
            |x: f32, y: f32| egui::pos2(canvas_origin.x + x * zoom, canvas_origin.y + y * zoom);
        let pointer_world = |ui: &egui::Ui| -> Option<[f32; 2]> {
            ui.ctx().pointer_interact_pos().map(|p| {
                [
                    (p.x - canvas_origin.x) / zoom,
                    (p.y - canvas_origin.y) / zoom,
                ]
            })
        };
        let guide_pos = |world: f32, max: f32| {
            let snapped = if transient.snap_to_grid {
                snap_value(world, grid_size, true)
            } else {
                world
            };
            snapped.clamp(0.0, max)
        };

        // Active smart alignment guides.
        if let Some(x) = transient.active_snap_x {
            let sx = world_to_screen(x, 0.0).x;
            painter.line_segment(
                [
                    egui::pos2(sx, viewport.top()),
                    egui::pos2(sx, viewport.bottom()),
                ],
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(255, 0, 200)),
            );
        }
        if let Some(y) = transient.active_snap_y {
            let sy = world_to_screen(0.0, y).y;
            painter.line_segment(
                [
                    egui::pos2(viewport.left(), sy),
                    egui::pos2(viewport.right(), sy),
                ],
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(255, 0, 200)),
            );
        }

        // Existing draggable guides.
        let guides = panel.guides.clone();
        let mut remove_guide: Option<usize> = None;
        let overlay_inset = if transient.show_rulers {
            RULER_SIZE
        } else {
            0.0
        };
        if transient.show_guides {
            for (idx, guide) in guides.iter().enumerate() {
                let (line_start, line_end, hit_rect) = match guide.axis {
                    GuideAxis::Vertical => {
                        let sx = world_to_screen(guide.position, 0.0).x;
                        (
                            egui::pos2(sx, viewport.top() + overlay_inset),
                            egui::pos2(sx, viewport.bottom()),
                            egui::Rect::from_min_max(
                                egui::pos2(sx - 4.0, viewport.top() + overlay_inset),
                                egui::pos2(sx + 4.0, viewport.bottom()),
                            ),
                        )
                    }
                    GuideAxis::Horizontal => {
                        let sy = world_to_screen(0.0, guide.position).y;
                        (
                            egui::pos2(viewport.left() + overlay_inset, sy),
                            egui::pos2(viewport.right(), sy),
                            egui::Rect::from_min_max(
                                egui::pos2(viewport.left() + overlay_inset, sy - 4.0),
                                egui::pos2(viewport.right(), sy + 4.0),
                            ),
                        )
                    }
                };
                let resp = ui.interact(
                    hit_rect,
                    ui.id().with(("guide", panel.id, idx)),
                    egui::Sense::click_and_drag(),
                );
                let hovered = resp.hovered() || resp.dragged();
                painter.line_segment(
                    [line_start, line_end],
                    egui::Stroke::new(
                        if hovered { 2.0_f32 } else { 1.0_f32 },
                        if hovered {
                            egui::Color32::from_rgb(0, 220, 255)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(0, 180, 255, 150)
                        },
                    ),
                );
                if resp.drag_started() {
                    transient
                        .history
                        .begin_transaction(panel, &transient.selected_widgets);
                }
                if resp.dragged() {
                    if let Some(world) = pointer_world(ui) {
                        let pos = match guide.axis {
                            GuideAxis::Vertical => guide_pos(world[0], panel.canvas_size[0]),
                            GuideAxis::Horizontal => guide_pos(world[1], panel.canvas_size[1]),
                        };
                        if let Some(target) = panel.guides.get_mut(idx) {
                            target.position = pos;
                        }
                    }
                }
                if resp.drag_stopped() {
                    transient
                        .history
                        .commit_transaction(panel, &transient.selected_widgets);
                }
                if resp.secondary_clicked() {
                    remove_guide = Some(idx);
                }
            }
        }
        if let Some(idx) = remove_guide {
            transient.history.record_mutation(
                panel,
                &mut transient.selected_widgets,
                None,
                |p, _| {
                    if idx < p.guides.len() {
                        p.guides.remove(idx);
                    }
                },
            );
        }

        // Rulers and drag-to-create guides.
        if transient.show_rulers {
            let top_rect = egui::Rect::from_min_max(
                egui::pos2(viewport.left() + RULER_SIZE, viewport.top()),
                egui::pos2(viewport.right(), viewport.top() + RULER_SIZE),
            );
            let left_rect = egui::Rect::from_min_max(
                egui::pos2(viewport.left(), viewport.top() + RULER_SIZE),
                egui::pos2(viewport.left() + RULER_SIZE, viewport.bottom()),
            );
            let ruler_bg = egui::Color32::from_rgba_unmultiplied(24, 26, 30, 235);
            let ruler_fg = egui::Color32::from_gray(190);
            let ticks = [10.0_f32, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0];
            let tick_step = ticks
                .iter()
                .copied()
                .find(|step| step * zoom >= 46.0)
                .unwrap_or(1000.0);
            let visible_world_left = (viewport.left() - canvas_origin.x) / zoom;
            let visible_world_right = (viewport.right() - canvas_origin.x) / zoom;
            let visible_world_top = (viewport.top() - canvas_origin.y) / zoom;
            let visible_world_bottom = (viewport.bottom() - canvas_origin.y) / zoom;

            painter.rect_filled(top_rect, 0.0, ruler_bg);
            painter.rect_filled(left_rect, 0.0, ruler_bg);
            painter.rect_filled(
                egui::Rect::from_min_size(viewport.min, egui::vec2(RULER_SIZE, RULER_SIZE)),
                0.0,
                ruler_bg,
            );
            painter.line_segment(
                [top_rect.left_bottom(), top_rect.right_bottom()],
                egui::Stroke::new(1.0_f32, egui::Color32::from_gray(80)),
            );
            painter.line_segment(
                [left_rect.right_top(), left_rect.right_bottom()],
                egui::Stroke::new(1.0_f32, egui::Color32::from_gray(80)),
            );

            let mut wx = (visible_world_left / tick_step).floor() * tick_step;
            while wx <= visible_world_right + tick_step {
                let sx = world_to_screen(wx, 0.0).x;
                if sx >= top_rect.left() && sx <= top_rect.right() {
                    painter.line_segment(
                        [
                            egui::pos2(sx, viewport.top() + RULER_SIZE - 6.0),
                            egui::pos2(sx, viewport.top() + RULER_SIZE),
                        ],
                        egui::Stroke::new(1.0_f32, ruler_fg),
                    );
                    painter.text(
                        egui::pos2(sx + 2.0, viewport.top() + 1.0),
                        egui::Align2::LEFT_TOP,
                        format!("{wx:.0}"),
                        egui::FontId::monospace(9.0),
                        ruler_fg,
                    );
                }
                wx += tick_step;
            }
            let mut wy = (visible_world_top / tick_step).floor() * tick_step;
            while wy <= visible_world_bottom + tick_step {
                let sy = world_to_screen(0.0, wy).y;
                if sy >= left_rect.top() && sy <= left_rect.bottom() {
                    painter.line_segment(
                        [
                            egui::pos2(viewport.left() + RULER_SIZE - 6.0, sy),
                            egui::pos2(viewport.left() + RULER_SIZE, sy),
                        ],
                        egui::Stroke::new(1.0_f32, ruler_fg),
                    );
                    painter.text(
                        egui::pos2(viewport.left() + 1.0, sy + 1.0),
                        egui::Align2::LEFT_TOP,
                        format!("{wy:.0}"),
                        egui::FontId::monospace(9.0),
                        ruler_fg,
                    );
                }
                wy += tick_step;
            }

            let top_resp = ui.interact(
                top_rect,
                ui.id().with(("ruler_top", panel.id)),
                egui::Sense::click_and_drag(),
            );
            let left_resp = ui.interact(
                left_rect,
                ui.id().with(("ruler_left", panel.id)),
                egui::Sense::click_and_drag(),
            );
            let top_started = top_resp.drag_started();
            let left_started = left_resp.drag_started();
            if top_started && transient.show_guides {
                if let Some(world) = pointer_world(ui) {
                    transient
                        .history
                        .begin_transaction(panel, &transient.selected_widgets);
                    panel.guides.push(Guide {
                        axis: GuideAxis::Vertical,
                        position: guide_pos(world[0], panel.canvas_size[0]),
                    });
                    transient.active_guide_drag = Some(panel.guides.len() - 1);
                }
            }
            if left_started && transient.show_guides {
                if let Some(world) = pointer_world(ui) {
                    transient
                        .history
                        .begin_transaction(panel, &transient.selected_widgets);
                    panel.guides.push(Guide {
                        axis: GuideAxis::Horizontal,
                        position: guide_pos(world[1], panel.canvas_size[1]),
                    });
                    transient.active_guide_drag = Some(panel.guides.len() - 1);
                }
            }
            if top_resp.dragged() || left_resp.dragged() {
                if let Some(idx) = transient.active_guide_drag {
                    if let Some(world) = pointer_world(ui) {
                        if let Some(guide) = panel.guides.get_mut(idx) {
                            guide.position = match guide.axis {
                                GuideAxis::Vertical => guide_pos(world[0], panel.canvas_size[0]),
                                GuideAxis::Horizontal => guide_pos(world[1], panel.canvas_size[1]),
                            };
                        }
                    }
                }
            }
            if top_resp.drag_stopped() || left_resp.drag_stopped() {
                if transient.active_guide_drag.take().is_some() {
                    transient
                        .history
                        .commit_transaction(panel, &transient.selected_widgets);
                }
            }
        }

        // Minimap overlay.
        if transient.show_minimap && viewport.width() > 260.0 && viewport.height() > 200.0 {
            let max_widget_x = panel
                .widgets
                .iter()
                .map(|w| w.pos[0] + w.size[0] + 16.0)
                .fold(panel.canvas_size[0], f32::max);
            let max_widget_y = panel
                .widgets
                .iter()
                .map(|w| w.pos[1] + w.size[1] + 16.0)
                .fold(panel.canvas_size[1], f32::max);
            let world_extent = [max_widget_x.max(1.0), max_widget_y.max(1.0)];
            let map_w = 172.0_f32.min(viewport.width() * 0.28).max(100.0);
            let map_h = 116.0_f32.min(viewport.height() * 0.28).max(72.0);
            let map_rect = egui::Rect::from_min_size(
                egui::pos2(
                    viewport.right() - map_w - 10.0,
                    viewport.bottom() - map_h - 10.0,
                ),
                egui::vec2(map_w, map_h),
            );
            let inner = map_rect.shrink(4.0);
            let scale = (inner.width() / world_extent[0])
                .min(inner.height() / world_extent[1])
                .max(0.0001);
            let map_content = egui::vec2(world_extent[0] * scale, world_extent[1] * scale);
            let map_origin = inner.min + (inner.size() - map_content) / 2.0;
            let map_point = |wx: f32, wy: f32| -> egui::Pos2 {
                egui::pos2(map_origin.x + wx * scale, map_origin.y + wy * scale)
            };

            painter.rect_filled(
                map_rect,
                3.0,
                egui::Color32::from_rgba_unmultiplied(18, 20, 24, 230),
            );
            painter.rect_stroke(
                map_rect,
                3.0,
                egui::Stroke::new(1.0_f32, egui::Color32::from_gray(105)),
                egui::StrokeKind::Inside,
            );
            let panel_map = egui::Rect::from_min_size(
                map_origin,
                egui::vec2(panel.canvas_size[0] * scale, panel.canvas_size[1] * scale),
            );
            painter.rect_filled(
                panel_map,
                0.0,
                egui::Color32::from_rgba_unmultiplied(70, 74, 82, 180),
            );
            for w in &panel.widgets {
                let r = egui::Rect::from_min_size(
                    map_point(w.pos[0], w.pos[1]),
                    egui::vec2((w.size[0] * scale).max(2.0), (w.size[1] * scale).max(2.0)),
                );
                let color = if transient.is_selected(w.id) {
                    egui::Color32::from_rgb(0, 180, 255)
                } else if w.hidden {
                    egui::Color32::from_gray(120)
                } else {
                    egui::Color32::from_gray(175)
                };
                painter.rect_filled(r, 0.0, color);
            }
            if transient.show_guides {
                for guide in &panel.guides {
                    match guide.axis {
                        GuideAxis::Vertical => {
                            let x = map_point(guide.position, 0.0).x;
                            painter.line_segment(
                                [
                                    egui::pos2(x, panel_map.top()),
                                    egui::pos2(x, panel_map.bottom()),
                                ],
                                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                            );
                        }
                        GuideAxis::Horizontal => {
                            let y = map_point(0.0, guide.position).y;
                            painter.line_segment(
                                [
                                    egui::pos2(panel_map.left(), y),
                                    egui::pos2(panel_map.right(), y),
                                ],
                                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                            );
                        }
                    }
                }
            }
            let vis_min_x = (viewport.left() - canvas_origin.x) / zoom;
            let vis_min_y = (viewport.top() - canvas_origin.y) / zoom;
            let vis_max_x = (viewport.right() - canvas_origin.x) / zoom;
            let vis_max_y = (viewport.bottom() - canvas_origin.y) / zoom;
            let vis_rect = egui::Rect::from_min_max(
                map_point(vis_min_x.max(0.0), vis_min_y.max(0.0)),
                map_point(
                    vis_max_x.min(world_extent[0]),
                    vis_max_y.min(world_extent[1]),
                ),
            );
            painter.rect_stroke(
                vis_rect,
                0.0,
                egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(255, 200, 0)),
                egui::StrokeKind::Inside,
            );

            let map_resp = ui.interact(
                map_rect,
                ui.id().with(("minimap", panel.id)),
                egui::Sense::click_and_drag(),
            );
            if map_resp.clicked() || map_resp.dragged() {
                if let Some(p) = map_resp.interact_pointer_pos() {
                    let wx = ((p.x - map_origin.x) / scale).clamp(0.0, world_extent[0]);
                    let wy = ((p.y - map_origin.y) / scale).clamp(0.0, world_extent[1]);
                    let target = egui::vec2(
                        (wx * zoom - viewport.width() / 2.0).max(0.0),
                        (wy * zoom - viewport.height() / 2.0).max(0.0),
                    );
                    transient.pending_scroll = Some(target);
                    ui.ctx().request_repaint();
                }
            }
        }
    });
}

/// Renders the property inspector for the selected widget(s) of a single
/// panel, including multi-selection actions, binding copy, alignment,
/// z-order, and undoable property edits.
#[allow(clippy::too_many_arguments)]
fn render_inspector_panel(
    ui: &mut egui::Ui,
    panel: &mut PanelDefinition,
    env_vars: &mut EnvVarStore,
    dbc_a: &DbcDatabase,
    dbc_b: &DbcDatabase,
    dark_mode: bool,
    transient: &mut PanelEditorTransientState,
    clipboard: &mut PanelClipboard,
) {
    use crate::panel::editor::normalize_selection;
    normalize_selection(&mut transient.selected_widgets, panel);
    ui.set_max_width(ui.available_width());

    if transient.selected_widgets.len() > 1 {
        let ids = transient.selected_widgets.clone();
        ui.heading("Property Inspector");
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(("panel_inspector_multi_scroll", panel.id))
            .show(ui, |ui| {
                ui.label(format!("{} widgets selected", ids.len()));
                ui.add_space(4.0);
                if ui.button("Delete Selected").clicked() {
                    transient.history.record_mutation(
                        panel,
                        &mut transient.selected_widgets,
                        None,
                        |p, sel| {
                            p.widgets.retain(|w| !ids.contains(&w.id));
                            sel.clear();
                        },
                    );
                }
                if ui.button("Duplicate Selected").clicked() {
                    let grid = panel.grid_size;
                    transient.history.record_mutation(
                        panel,
                        &mut transient.selected_widgets,
                        None,
                        |p, sel| {
                            let new_ids = PanelClipboard::duplicate_widgets(p, &ids, grid);
                            if !new_ids.is_empty() {
                                *sel = new_ids;
                            }
                        },
                    );
                }

                ui.separator();
                ui.label("Clipboard");
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Copy Binding").clicked() {
                        if let Some(primary) = ids.last().copied() {
                            if clipboard.copy_binding(panel, primary) {
                                transient.set_editor_message("Binding copied");
                            }
                        }
                    }
                    if ui
                        .add_enabled(clipboard.has_binding(), egui::Button::new("Paste Binding"))
                        .clicked()
                    {
                        let (applied, skipped) = transient.history.record_mutation(
                            panel,
                            &mut transient.selected_widgets,
                            None,
                            |p, sel| paste_binding_to_selection(clipboard, p, sel),
                        );
                        if applied > 0 || skipped > 0 {
                            transient.set_editor_message(format!(
                                "Binding applied to {applied}, skipped {skipped}"
                            ));
                        }
                    }
                });

                ui.separator();
                ui.label("Align");
                ui.horizontal_wrapped(|ui| {
                    let buttons = [
                        ("Left", AlignOp::Left),
                        ("Right", AlignOp::Right),
                        ("Top", AlignOp::Top),
                        ("Bottom", AlignOp::Bottom),
                        ("Center H", AlignOp::CenterHorizontal),
                        ("Center V", AlignOp::CenterVertical),
                    ];
                    for (label, op) in buttons {
                        if ui.button(label).clicked() {
                            transient.history.record_mutation(
                                panel,
                                &mut transient.selected_widgets,
                                None,
                                |p, sel| {
                                    align_selection(p, sel, op);
                                },
                            );
                        }
                    }
                });

                ui.separator();
                ui.label("Auto Layout");
                ui.horizontal_wrapped(|ui| {
                    let layouts = [
                        ("Row", AutoLayoutKind::Row),
                        ("Column", AutoLayoutKind::Column),
                        ("Grid", AutoLayoutKind::Grid),
                        ("Stack", AutoLayoutKind::Stack),
                        ("Form", AutoLayoutKind::Form),
                    ];
                    for (label, kind) in layouts {
                        if ui.button(label).clicked() {
                            transient.history.record_mutation(
                                panel,
                                &mut transient.selected_widgets,
                                None,
                                |p, sel| {
                                    apply_auto_layout(p, sel, kind);
                                },
                            );
                        }
                    }
                });

                ui.separator();
                ui.label("Size");
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("Match Size")
                        .on_hover_text("Set all selected widgets to the primary selection's size")
                        .clicked()
                    {
                        transient.history.record_mutation(
                            panel,
                            &mut transient.selected_widgets,
                            None,
                            |p, sel| {
                                match_selection_size(p, sel);
                            },
                        );
                    }
                });

                ui.separator();
                ui.label("Z-Order");
                ui.horizontal_wrapped(|ui| {
                    let buttons = [
                        ("Front", ZOrderOp::BringToFront),
                        ("Forward", ZOrderOp::BringForward),
                        ("Backward", ZOrderOp::SendBackward),
                        ("Back", ZOrderOp::SendToBack),
                    ];
                    for (label, op) in buttons {
                        if ui.button(label).clicked() {
                            transient.history.record_mutation(
                                panel,
                                &mut transient.selected_widgets,
                                None,
                                |p, sel| {
                                    reorder_selection_in_panel(p, sel, op);
                                },
                            );
                        }
                    }
                });

                if let Some(message) = transient.editor_message.as_deref() {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(message).small().weak());
                }
            });
        return;
    }

    let sel_id = transient.primary_selected();
    let mut delete_requested = false;
    if let Some(sel_id) = sel_id {
        // Only the edited widget is cloned so inspector edits avoid cloning
        // the whole panel every repaint and history entries stay deltas.
        let before_widget = panel.widgets.iter().find(|w| w.id == sel_id).cloned();
        let sel_before = transient.selected_widgets.clone();
        let env_var_names: Vec<String> = {
            let mut names: Vec<String> = env_vars.keys().cloned().collect();
            names.sort();
            names
        };

        ui.horizontal_wrapped(|ui| {
            if ui.button("Copy Binding").clicked() {
                if clipboard.copy_binding(panel, sel_id) {
                    transient.set_editor_message("Binding copied");
                }
            }
            if ui
                .add_enabled(clipboard.has_binding(), egui::Button::new("Paste Binding"))
                .clicked()
            {
                let target = transient.selected_widgets.clone();
                let (applied, skipped) = transient.history.record_mutation(
                    panel,
                    &mut transient.selected_widgets,
                    None,
                    |p, _| paste_binding_to_selection(clipboard, p, &target),
                );
                if applied > 0 || skipped > 0 {
                    transient.set_editor_message(format!(
                        "Binding applied to {applied}, skipped {skipped}"
                    ));
                }
            }
        });

        let mut changed = false;
        if let Some(widget) = panel.widgets.iter_mut().find(|w| w.id == sel_id) {
            egui::ScrollArea::vertical()
                .id_salt(("panel_inspector_scroll", sel_id))
                .show(ui, |ui| {
                    changed = inspector::render_inspector(
                        ui,
                        widget,
                        dark_mode,
                        dbc_a,
                        dbc_b,
                        &env_var_names,
                        &mut transient.signal_search_query,
                        &mut delete_requested,
                        &mut transient.inspector_tab,
                    );
                });
        } else {
            transient.selected_widgets.clear();
            ui.label("Click a widget to edit properties & DBC binding");
        }

        if delete_requested {
            transient.history.record_mutation(
                panel,
                &mut transient.selected_widgets,
                None,
                |p, sel| {
                    p.widgets.retain(|w| w.id != sel_id);
                    sel.clear();
                },
            );
        } else if changed {
            if let Some(before_widget) = before_widget {
                let key = format!("inspector:{sel_id}");
                transient.history.record_widget_change(
                    panel,
                    &before_widget,
                    sel_before,
                    transient.selected_widgets.clone(),
                    Some(&key),
                );
            }
        }
        if let Some(message) = transient.editor_message.as_deref() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(message).small().weak());
        }
    } else {
        ui.heading("Property Inspector");
        ui.separator();
        ui.label("Click a widget to edit properties & DBC binding");
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("Shift/Cmd+click adds to selection; drag on empty canvas to marquee-select. Cmd/Ctrl+C/X/V copy, cut, paste; Cmd/Ctrl+Z undoes.")
                .small()
                .weak(),
        );
    }
}

/// Render the content of the panel diagnostics window. The diagnostics live in
/// their own draggable OS viewport (with an embedded floating-window fallback)
/// so the overlay never permanently obscures the panel or its sidebars.
#[allow(clippy::too_many_arguments)]
fn render_panel_diagnostics(
    ui: &mut egui::Ui,
    fps: f32,
    frame_ms: f32,
    work_ms: f32,
    total_widgets: usize,
    drawn_widgets: usize,
    culled_widgets: usize,
    changed_widgets: usize,
) {
    ui.label(
        egui::RichText::new(format!("{fps:.1} FPS  |  {frame_ms:.1} ms"))
            .strong()
            .monospace(),
    );
    ui.label(
        egui::RichText::new(format!(
            "UI work: {work_ms:.2} ms  |  Changed: {changed_widgets}"
        ))
        .small()
        .monospace(),
    );
    ui.label(
        egui::RichText::new(format!(
            "Widgets: {total_widgets}  Drawn: {drawn_widgets}  Culled: {culled_widgets}"
        ))
        .small()
        .monospace(),
    );
}

/// Renders a single panel's popup window as its own OS viewport (like the CAN
/// trace windows). The viewport id is derived from the panel id so each open
/// panel gets its own independently movable/resizable window; closing the
/// viewport clears `win_state.is_open` without deleting the panel from the
/// workspace.
#[allow(clippy::too_many_arguments)]
pub fn show_panel_popup(
    ctx: &egui::Context,
    panel: Arc<Mutex<PanelDefinition>>,
    win_state: Arc<Mutex<PanelWindowState>>,
    stats: Arc<crate::state::SharedStats>,
    trace_ui: Arc<Mutex<crate::ui::TraceUiState>>,
    cmd_tx: mpsc::UnboundedSender<WorkerCommand>,
    dark_mode: bool,
    transient: Arc<Mutex<PanelEditorTransientState>>,
    clipboard: Arc<Mutex<PanelClipboard>>,
) {
    let panel_id = panel.lock().unwrap().id;
    let (title, canvas_size) = {
        let guard = panel.lock().unwrap();
        (guard.title.clone(), guard.canvas_size)
    };

    let popup_viewport_id = egui::ViewportId::from_hash_of(("panel_popup", panel_id));
    // Only apply the canvas size as the initial OS window size. Passing it on
    // every frame would make eframe resize the panel window whenever the
    // canvas is resized with its edge/corner grips, shifting the palette and
    // inspector side panels.
    let mut popup_builder = egui::ViewportBuilder::default().with_title(title);
    if !ctx.input(|i| i.raw.viewports.contains_key(&popup_viewport_id)) {
        popup_builder = popup_builder.with_inner_size(canvas_size);
    }
    ctx.show_viewport_immediate(
        popup_viewport_id,
        popup_builder,
        move |popup_ctx, _class| {
            let frame_start = std::time::Instant::now();
            theme::apply_theme(popup_ctx, dark_mode);
            stats.register_panel_repaint_context(panel_id, popup_ctx.clone());

            let is_running = stats.is_running.load(Ordering::Relaxed);

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                let dirty = transient
                    .lock()
                    .map(|guard| guard.history.is_dirty())
                    .unwrap_or(false);
                if dirty {
                    // Intercept the OS close request and let the user decide
                    // whether to save, discard, or keep editing.
                    popup_ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    if let Ok(mut guard) = transient.lock() {
                        guard.close_prompt = true;
                    }
                } else {
                    win_state.lock().unwrap().is_open = false;
                    stats.panel_runtime.release_panel_bindings(panel_id);
                    stats.unregister_panel_repaint_context(panel_id);
                    if let Ok(mut transient_guard) = transient.lock() {
                        transient_guard.synced_bindings_fingerprint = None;
                        transient_guard.cached_values = None;
                        transient_guard.cached_runtime_revision = None;
                        transient_guard.cached_env_fingerprint = 0;
                    }
                    return;
                }
            }

            let mut env_guard = match stats.env_vars.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            let trace_guard = match trace_ui.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            let dbc_a = &trace_guard.dbc_can1;
            let dbc_b = &trace_guard.dbc_can2;
            let runtime = &stats.panel_runtime;

            let mut clipboard_guard = match clipboard.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            let mut panel_guard = panel.lock().unwrap();
            let mut win_guard = win_state.lock().unwrap();
            let mut transient_guard = transient.lock().unwrap();

            // Each panel is its own viewport, so egui routes keyboard input to
            // the focused viewport; treat this panel as focused while drawn.
            transient_guard.focused = true;

            // Design Mode stays available while acquisition is running so
            // designers can calibrate thresholds against live read-only values.
            let mut design_mode = win_guard.design_mode;

            // 1. Per-panel toolbar: prominent two-state mode switcher.
            // Editable toolbar values are copied locally and committed only
            // when they actually changed, avoiding a full snapshot clone every
            // frame.
            let mut toolbar_title = panel_guard.title.clone();
            let mut toolbar_grid = panel_guard.grid_size;
            let mut toolbar_canvas = panel_guard.canvas_size;
            let mut undo_clicked = false;
            let mut redo_clicked = false;
            egui::TopBottomPanel::top(egui::Id::new(("panel_toolbar", panel_id))).show(
                popup_ctx,
                |ui| {
                    ui.vertical(|ui| {
                        // Row 1: mode switcher, diagnostics, history and title.
                        ui.horizontal_wrapped(|ui| {
                            if ui.selectable_label(!design_mode, "Preview Mode").clicked() {
                                design_mode = false;
                            }
                            if ui
                                .selectable_label(design_mode, "Design Mode")
                                .on_hover_text(
                                    "Edit layout while live bound values update read-only",
                                )
                                .clicked()
                            {
                                design_mode = true;
                            }
                            if design_mode && is_running {
                                ui.label(
                                    egui::RichText::new("● Live (read-only)")
                                        .small()
                                        .color(egui::Color32::from_rgb(46, 160, 67)),
                                )
                                .on_hover_text(
                                    "Bound widgets show live values while Design Mode is active",
                                );
                            }
                            ui.toggle_value(
                                &mut transient_guard.show_diagnostics,
                                "Diagnostics",
                            )
                            .on_hover_text(
                                "Show FPS, frame/CPU timing, culling and value-change stats",
                            );

                            if design_mode {
                                ui.separator();
                                if ui
                                    .add_enabled(
                                        transient_guard.history.can_undo(),
                                        egui::Button::new("↶ Undo"),
                                    )
                                    .on_hover_text("Undo (Cmd/Ctrl+Z)")
                                    .clicked()
                                {
                                    undo_clicked = true;
                                }
                                if ui
                                    .add_enabled(
                                        transient_guard.history.can_redo(),
                                        egui::Button::new("↷ Redo"),
                                    )
                                    .on_hover_text("Redo (Cmd/Ctrl+Shift+Z)")
                                    .clicked()
                                {
                                    redo_clicked = true;
                                }
                                ui.separator();
                                ui.label("Title:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut toolbar_title)
                                        .desired_width(160.0),
                                );
                            }
                        });

                        if design_mode {
                            ui.separator();
                            // Row 2: canvas/grid settings and view overlays.
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Canvas:");
                                ui.add(
                                    egui::DragValue::new(&mut toolbar_canvas[0])
                                        .range(240.0..=4096.0)
                                        .speed(1.0)
                                        .prefix("W "),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut toolbar_canvas[1])
                                        .range(240.0..=4096.0)
                                        .speed(1.0)
                                        .prefix("H "),
                                );
                                let current_preset = CANVAS_PRESETS
                                    .iter()
                                    .find(|(_, size)| {
                                        (size[0] - toolbar_canvas[0]).abs() < 0.5
                                            && (size[1] - toolbar_canvas[1]).abs() < 0.5
                                    })
                                    .map(|(label, _)| *label)
                                    .unwrap_or("Custom");
                                let mut chosen_preset: Option<[f32; 2]> = None;
                                egui::ComboBox::from_id_salt(("canvas_preset", panel_id))
                                    .selected_text(current_preset)
                                    .width(84.0)
                                    .show_ui(ui, |ui| {
                                        for &(label, size) in CANVAS_PRESETS {
                                            if ui
                                                .selectable_label(current_preset == label, label)
                                                .clicked()
                                            {
                                                chosen_preset = Some(size);
                                            }
                                        }
                                    });
                                if let Some(size) = chosen_preset {
                                    toolbar_canvas = size;
                                }
                                ui.separator();
                                ui.label("Grid:");
                                ui.add(egui::DragValue::new(&mut toolbar_grid).range(4.0..=64.0));
                                ui.toggle_value(&mut transient_guard.snap_to_grid, "Snap");
                                ui.toggle_value(&mut transient_guard.smart_guides, "Smart Snaps")
                                    .on_hover_text("Snap to widget edges/centers and guide lines");
                                ui.separator();
                                ui.toggle_value(&mut transient_guard.show_rulers, "Rulers");
                                ui.toggle_value(&mut transient_guard.show_guides, "Guides");
                                ui.toggle_value(&mut transient_guard.show_minimap, "Minimap");
                            });

                            ui.separator();
                            // Row 3: zoom, export, environment variables, delete.
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Zoom:");
                                if ui.small_button("−").on_hover_text("Zoom out").clicked() {
                                    let zoom = transient_guard.zoom / 1.25;
                                    transient_guard.set_zoom_centered(zoom);
                                }
                                if ui
                                    .button(format!("{:.0}%", transient_guard.zoom * 100.0))
                                    .on_hover_text("Reset zoom to 100%")
                                    .clicked()
                                {
                                    transient_guard.set_zoom_centered(1.0);
                                }
                                if ui.small_button("+").on_hover_text("Zoom in").clicked() {
                                    let zoom = transient_guard.zoom * 1.25;
                                    transient_guard.set_zoom_centered(zoom);
                                }
                                if ui
                                    .button("Fit")
                                    .on_hover_text("Fit canvas to view")
                                    .clicked()
                                {
                                    transient_guard.fit_to_view(toolbar_canvas);
                                }
                                ui.separator();
                                if ui.button("Export Panel").clicked() {
                                    let default_name = format!("{}.panel.json", panel_guard.title);
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter("Panel JSON", &["panel.json", "json"])
                                        .set_file_name(&default_name)
                                        .save_file()
                                    {
                                        let export = PanelExportFile::from_panel(
                                            &*panel_guard,
                                            &*env_guard,
                                        );
                                        if let Ok(json) = serde_json::to_string_pretty(&export) {
                                            if std::fs::write(path, json).is_ok() {
                                                transient_guard.history.mark_saved();
                                                transient_guard.set_editor_message("Panel saved");
                                            }
                                        }
                                    }
                                }
                                if ui.button("Env Vars").clicked() {
                                    transient_guard.env_vars_requested = true;
                                }
                                ui.separator();
                                if transient_guard.confirm_delete {
                                    ui.label(
                                        egui::RichText::new("⚠ Delete panel?")
                                            .strong()
                                            .color(egui::Color32::from_rgb(235, 80, 80)),
                                    );
                                    let yes_button = egui::Button::new(
                                        egui::RichText::new("Yes").color(egui::Color32::WHITE),
                                    )
                                    .fill(egui::Color32::from_rgb(170, 45, 50));
                                    if ui.add(yes_button).clicked() {
                                        transient_guard.delete_requested = true;
                                        transient_guard.confirm_delete = false;
                                    }
                                    if ui.button("No").clicked() {
                                        transient_guard.confirm_delete = false;
                                    }
                                } else {
                                    let delete_button = egui::Button::new(
                                        egui::RichText::new("⚠ Delete Panel")
                                            .strong()
                                            .color(egui::Color32::from_rgb(235, 80, 80)),
                                    )
                                    .fill(egui::Color32::from_rgba_unmultiplied(170, 45, 50, 40));
                                    if ui
                                        .add(delete_button)
                                        .on_hover_text("Remove this panel from the workspace")
                                        .clicked()
                                    {
                                        transient_guard.confirm_delete = true;
                                    }
                                }
                            });
                        }
                    });
                },
            );
            if undo_clicked {
                let t = &mut *transient_guard;
                let history = &mut t.history;
                let selection = &mut t.selected_widgets;
                history.undo(&mut *panel_guard, selection);
                transient_guard.clear_editor_message();
            } else if redo_clicked {
                let t = &mut *transient_guard;
                let history = &mut t.history;
                let selection = &mut t.selected_widgets;
                history.redo(&mut *panel_guard, selection);
                transient_guard.clear_editor_message();
            } else if panel_guard.title != toolbar_title
                || panel_guard.grid_size != toolbar_grid
                || panel_guard.canvas_size != toolbar_canvas
            {
                let t = &mut *transient_guard;
                let history = &mut t.history;
                let selection = &mut t.selected_widgets;
                history.record_mutation(&mut *panel_guard, selection, Some("toolbar"), |p, _| {
                    p.title = toolbar_title;
                    p.grid_size = toolbar_grid;
                    p.canvas_size = toolbar_canvas;
                });
            }

            // 2. Body: fixed-width palette and inspector side panels in Design
            //    Mode; the canvas fills the remaining window width in both
            //    modes and its grid expands as the OS window is enlarged.
            if design_mode {
                egui::SidePanel::left(egui::Id::new(("panel_palette_panel", panel_id)))
                    .resizable(false)
                    .exact_width(PALETTE_PANEL_WIDTH)
                    .show(popup_ctx, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("panel_palette_scroll")
                            .show(ui, |ui| {
                                ui.heading("Widgets");
                                ui.separator();
                                ui.with_layout(
                                    egui::Layout::top_down_justified(egui::Align::LEFT),
                                    |ui| {
                                        for &(icon, widget_name) in PALETTE_WIDGETS {
                                            let label = format!("{}  {}", icon, widget_name);
                                            if ui
                                                .add_sized(
                                                    [ui.available_width(), 26.0],
                                                    egui::Button::new(label)
                                                        .wrap_mode(egui::TextWrapMode::Extend),
                                                )
                                                .clicked()
                                            {
                                                let (size, kind) = default_widget_spec(widget_name);
                                                let t = &mut *transient_guard;
                                                let history = &mut t.history;
                                                let selection = &mut t.selected_widgets;
                                                history.record_mutation(
                                                    &mut *panel_guard,
                                                    selection,
                                                    None,
                                                    |p, sel| {
                                                        let new_id = p
                                                            .widgets
                                                            .iter()
                                                            .map(|w| w.id)
                                                            .max()
                                                            .unwrap_or(0)
                                                            + 1;
                                                        p.widgets.push(PanelWidget {
                                                            id: new_id,
                                                            pos: [60.0, 60.0],
                                                            size,
                                                            binding: DataBinding::None,
                                                            kind,
                                                            hidden: false,
                                                            read_only: false,
                                                        });
                                                        *sel = vec![new_id];
                                                    },
                                                );
                                                transient_guard.signal_search_query.clear();
                                                transient_guard.clear_editor_message();
                                            }
                                        }
                                    },
                                );
                            });
                    });

                egui::SidePanel::right(egui::Id::new(("panel_inspector_panel", panel_id)))
                    .resizable(false)
                    .exact_width(INSPECTOR_PANEL_WIDTH)
                    .show(popup_ctx, |ui| {
                        render_inspector_panel(
                            ui,
                            &mut *panel_guard,
                            &mut *env_guard,
                            dbc_a,
                            dbc_b,
                            dark_mode,
                            &mut *transient_guard,
                            &mut *clipboard_guard,
                        );
                    });
            }

            let bindings_fingerprint = dbc_bindings_fingerprint(&panel_guard);
            if transient_guard.synced_bindings_fingerprint != Some(bindings_fingerprint) {
                runtime.sync_panel_bindings(panel_id, &panel_guard.widgets);
                transient_guard.synced_bindings_fingerprint = Some(bindings_fingerprint);
                // Newly bound/rebound widgets must resolve their current value
                // on the next snapshot rebuild.
                transient_guard.cached_runtime_revision = None;
            }
            let revision = runtime.panel_revision(panel_id);
            let env_fingerprint = env_binding_fingerprint(&panel_guard, &env_guard);
            if transient_guard.cached_values.is_none()
                || transient_guard.cached_runtime_revision != Some(revision)
                || transient_guard.cached_env_fingerprint != env_fingerprint
            {
                let previous = transient_guard.cached_values.take().unwrap_or_default();
                let next = runtime.snapshot_panel(&panel_guard, &env_guard);
                transient_guard.last_changed_widgets = next.changed_widget_ids(&previous);
                transient_guard.cached_values = Some(next);
                transient_guard.cached_runtime_revision = Some(revision);
                transient_guard.cached_env_fingerprint = env_fingerprint;
            }
            // Move the snapshot out for the canvas draw and put it back after,
            // avoiding a deep clone (including strings) on every repaint.
            let snapshot = transient_guard.cached_values.take().unwrap_or_default();

            egui::CentralPanel::default().show(popup_ctx, |ui| {
                render_panel_canvas(
                    ui,
                    popup_ctx,
                    &mut *panel_guard,
                    runtime,
                    &stats,
                    &snapshot,
                    &mut *env_guard,
                    dbc_a,
                    dbc_b,
                    &cmd_tx,
                    dark_mode,
                    design_mode,
                    &mut *transient_guard,
                    &mut *clipboard_guard,
                );

                // Remember the content rect so keyboard shortcuts focus this
                // popup when the pointer is over it.
                transient_guard.window_rect = Some(ui.max_rect());
            });
            transient_guard.cached_values = Some(snapshot);

            if let Some(until) = transient_guard.editor_message_until {
                if std::time::Instant::now() >= until {
                    transient_guard.clear_editor_message();
                }
            }
            if let Some(message) = transient_guard.editor_message.clone() {
                egui::Area::new(egui::Id::new(("panel_editor_toast", panel_id)))
                    .order(egui::Order::Foreground)
                    .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 56.0))
                    .interactable(false)
                    .show(popup_ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.label(egui::RichText::new(message).strong());
                        });
                    });
                popup_ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }

            // Diagnostics overlay: FPS/frame timing, UI work estimate, widget
            // counts, culling and live value-change tracking.
            let diag_snapshot = if transient_guard.show_diagnostics {
                let now = std::time::Instant::now();
                if let Some(last) = transient_guard.diag_last_frame {
                    let dt_ms = now.duration_since(last).as_secs_f32() * 1000.0;
                    if dt_ms > 0.0001 {
                        let clamped = dt_ms.min(1000.0);
                        transient_guard.diag_frame_ema_ms = if transient_guard.diag_frame_ema_ms
                            <= 0.0
                        {
                            clamped
                        } else {
                            transient_guard.diag_frame_ema_ms * 0.85 + clamped * 0.15
                        };
                        transient_guard.diag_fps =
                            1000.0 / transient_guard.diag_frame_ema_ms.max(0.001);
                    }
                }
                transient_guard.diag_last_frame = Some(now);
                let work_ms = now.duration_since(frame_start).as_secs_f32() * 1000.0;
                transient_guard.diag_work_ema_ms = if transient_guard.diag_work_ema_ms <= 0.0 {
                    work_ms
                } else {
                    transient_guard.diag_work_ema_ms * 0.85 + work_ms * 0.15
                };
                Some((
                    transient_guard.diag_fps,
                    transient_guard.diag_frame_ema_ms,
                    transient_guard.diag_work_ema_ms,
                    transient_guard.diag_total_widgets,
                    transient_guard.diag_drawn_widgets,
                    transient_guard.diag_culled_widgets,
                    transient_guard.last_changed_widgets.len(),
                ))
            } else {
                transient_guard.diag_last_frame = None;
                None
            };
            if let Some((
                fps,
                frame_ms,
                work_ms,
                total_widgets,
                drawn_widgets,
                culled_widgets,
                changed_widgets,
            )) = diag_snapshot
            {
                let mut diag_open = true;
                let diag_title = format!("Diagnostics — {}", panel_guard.title);
                let diag_viewport_id =
                    egui::ViewportId::from_hash_of(("panel_diagnostics_popup", panel_id));
                let diag_builder = egui::ViewportBuilder::default()
                    .with_title(&diag_title)
                    .with_inner_size([320.0, 110.0])
                    .with_min_inner_size([220.0, 90.0])
                    .with_resizable(true);
                popup_ctx.show_viewport_immediate(
                    diag_viewport_id,
                    diag_builder,
                    |diag_ctx, class| {
                        theme::apply_theme(diag_ctx, dark_mode);
                        if class == egui::ViewportClass::Embedded {
                            // Fallback for platforms without multi-viewport
                            // support: use a draggable floating egui window.
                            egui::Window::new(&diag_title)
                                .open(&mut diag_open)
                                .default_pos([80.0, 80.0])
                                .default_width(300.0)
                                .resizable(true)
                                .show(diag_ctx, |ui| {
                                    render_panel_diagnostics(
                                        ui,
                                        fps,
                                        frame_ms,
                                        work_ms,
                                        total_widgets,
                                        drawn_widgets,
                                        culled_widgets,
                                        changed_widgets,
                                    );
                                });
                            return;
                        }

                        if diag_ctx.input(|i| i.viewport().close_requested()) {
                            diag_open = false;
                            return;
                        }

                        egui::CentralPanel::default().show(diag_ctx, |ui| {
                            render_panel_diagnostics(
                                ui,
                                fps,
                                frame_ms,
                                work_ms,
                                total_widgets,
                                drawn_widgets,
                                culled_widgets,
                                changed_widgets,
                            );
                        });
                        diag_ctx.request_repaint_after(std::time::Duration::from_millis(250));
                    },
                );
                if !diag_open {
                    transient_guard.show_diagnostics = false;
                }
                popup_ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }

            if transient_guard.close_prompt {
                let mut save_clicked = false;
                let mut discard_clicked = false;
                let mut cancel_clicked = false;
                egui::Modal::new(egui::Id::new(("panel_close_prompt", panel_id))).show(
                    popup_ctx,
                    |ui| {
                        ui.set_max_width(420.0);
                        ui.heading("Unsaved panel changes");
                        ui.add_space(4.0);
                        ui.label(
                            "This panel has unsaved design changes. Save a panel file before closing?",
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .button("Save Panel...")
                                .on_hover_text("Export the panel to a .panel.json file")
                                .clicked()
                            {
                                save_clicked = true;
                            }
                            if ui
                                .button("Discard")
                                .on_hover_text("Close without saving design changes")
                                .clicked()
                            {
                                discard_clicked = true;
                            }
                            if ui.button("Cancel").clicked() {
                                cancel_clicked = true;
                            }
                        });
                    },
                );

                let mut close_now = false;
                if save_clicked {
                    let default_name = format!("{}.panel.json", panel_guard.title);
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Panel JSON", &["panel.json", "json"])
                        .set_file_name(&default_name)
                        .save_file()
                    {
                        let export = PanelExportFile::from_panel(&*panel_guard, &*env_guard);
                        if let Ok(json) = serde_json::to_string_pretty(&export) {
                            if std::fs::write(path, json).is_ok() {
                                transient_guard.history.mark_saved();
                                close_now = true;
                            } else {
                                transient_guard.set_editor_message("Failed to save panel");
                            }
                        }
                    }
                } else if discard_clicked {
                    close_now = true;
                } else if cancel_clicked {
                    transient_guard.close_prompt = false;
                }

                if close_now {
                    transient_guard.close_prompt = false;
                    win_guard.is_open = false;
                    stats.panel_runtime.release_panel_bindings(panel_id);
                    stats.unregister_panel_repaint_context(panel_id);
                    transient_guard.synced_bindings_fingerprint = None;
                    transient_guard.cached_values = None;
                    transient_guard.cached_runtime_revision = None;
                    transient_guard.cached_env_fingerprint = 0;
                    return;
                }
            }

            win_guard.design_mode = design_mode;
        },
    );
}

/// Orchestrates all open panel popups: renders the global environment-variable
/// editor (when enabled) and one OS viewport per panel whose
/// `panel_windows[id].is_open` is true. Each panel pops out into its own
/// independently movable/resizable window, like the CAN trace windows.
pub fn render_panel_popups(
    app: &mut crate::ui::PcanProFdApp,
    ctx: &egui::Context,
    dark_mode: bool,
) {
    if app.show_env_vars_window {
        render_env_vars_window(app, ctx);
    }

    let open_ids: Vec<u64> = app
        .panel_windows
        .iter()
        .filter(|(_, w)| w.lock().unwrap().is_open)
        .map(|(id, _)| *id)
        .collect();
    if open_ids.is_empty() {
        return;
    }

    let stats = Arc::clone(&app.stats);
    let trace_ui = Arc::clone(&app.trace_ui);
    let cmd_tx = app.cmd_tx.clone();
    let clipboard = Arc::clone(&app.panel_clipboard);

    let mut to_delete: Vec<u64> = Vec::new();
    for id in open_ids {
        let Some(idx) = app.panels.iter().position(|p| p.lock().unwrap().id == id) else {
            continue;
        };
        let panel = app.panels[idx].clone();
        let Some(win_state) = app.panel_windows.get(&id) else {
            continue;
        };
        let win_state = win_state.clone();
        let transient = app
            .panel_editor_transient
            .entry(id)
            .or_insert_with(|| Arc::new(Mutex::new(PanelEditorTransientState::default())))
            .clone();
        show_panel_popup(
            ctx,
            panel,
            win_state,
            stats.clone(),
            trace_ui.clone(),
            cmd_tx.clone(),
            dark_mode,
            transient.clone(),
            clipboard.clone(),
        );
        {
            let mut t = transient.lock().unwrap();
            if t.env_vars_requested {
                t.env_vars_requested = false;
                app.show_env_vars_window = true;
            }
            if t.delete_requested {
                to_delete.push(id);
                t.delete_requested = false;
            }
        }
    }
    for id in to_delete {
        stats.panel_runtime.release_panel_bindings(id);
        app.remove_panel(id);
    }
}

fn render_env_vars_window(app: &mut crate::ui::PcanProFdApp, ctx: &egui::Context) {
    if !app.show_env_vars_window {
        return;
    }

    let viewport_id = egui::ViewportId::from_hash_of("env_vars_os_viewport");
    let viewport_builder = egui::ViewportBuilder::default()
        .with_title("Environment Variables")
        .with_inner_size([800.0, 540.0])
        .with_min_inner_size([640.0, 320.0]);

    ctx.show_viewport_immediate(viewport_id, viewport_builder, |ctx, class| {
        // Fallback to an embedded egui::Window if the backend/platform
        // (e.g., WebAssembly or certain Wayland setups) doesn't support multi-viewports.
        if class == egui::ViewportClass::Embedded {
            let mut open = app.show_env_vars_window;
            egui::Window::new("Environment Variables")
                .open(&mut open)
                .default_width(780.0)
                .show(ctx, |ui| {
                    render_env_vars_editor_from_app(app, ui);
                });
            app.show_env_vars_window = open;
            return;
        }

        // Handle the user clicking the native OS window close button ('X')
        if ctx.input(|i| i.viewport().close_requested()) {
            app.show_env_vars_window = false;
            return;
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            render_env_vars_editor_from_app(app, ui);
        });
    });
}

fn render_env_vars_editor_from_app(app: &mut crate::ui::PcanProFdApp, ui: &mut egui::Ui) {
    let env_vars = app.stats.env_vars.clone();
    let stats = Arc::clone(&app.stats);

    render_env_vars_editor(
        ui,
        &stats,
        &env_vars,
        &mut app.new_env_var_name,
        &mut app.new_env_var_type,
        &mut app.new_env_var_value,
        &mut app.new_env_var_min,
        &mut app.new_env_var_max,
        &mut app.new_env_var_reset_on_restart,
        &mut app.new_env_var_filter,
        &mut app.new_env_var_error,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_env_vars_editor(
    ui: &mut egui::Ui,
    stats: &Arc<crate::state::SharedStats>,
    env_vars: &std::sync::Arc<std::sync::Mutex<EnvVarStore>>,
    new_name: &mut String,
    new_type: &mut usize,
    new_value: &mut String,
    new_min: &mut String,
    new_max: &mut String,
    reset_on_restart: &mut bool,
    filter: &mut String,
    error: &mut String,
) {
    // 1. Creation Form Grid
    egui::Grid::new("new_env_var_form_grid")
        .num_columns(6)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(new_name).desired_width(120.0));
            ui.label("Type");
            egui::ComboBox::from_id_salt("new_env_var_type")
                .width(85.0)
                .selected_text(match *new_type {
                    0 => "Float",
                    1 => "Int",
                    2 => "Bool",
                    _ => "String",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(new_type, 0, "Float");
                    ui.selectable_value(new_type, 1, "Int");
                    ui.selectable_value(new_type, 2, "Bool");
                    ui.selectable_value(new_type, 3, "String");
                });
            ui.label("Initial");
            ui.add(egui::TextEdit::singleline(new_value).desired_width(90.0));
            ui.end_row();

            let numeric = *new_type <= 1;
            ui.add_enabled(numeric, egui::Label::new("Min"));
            ui.add_enabled(
                numeric,
                egui::TextEdit::singleline(new_min).desired_width(120.0),
            );
            ui.add_enabled(numeric, egui::Label::new("Max"));
            ui.add_enabled(
                numeric,
                egui::TextEdit::singleline(new_max).desired_width(85.0),
            );
            ui.checkbox(reset_on_restart, "Reset on Restart");
            if ui.button("+ Add").clicked() {
                let name = new_name.trim().to_string();
                let parsed = match *new_type {
                    0 => new_value
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                        .map(EnvVarType::Float),
                    1 => new_value.trim().parse::<i64>().ok().map(EnvVarType::Int),
                    2 => Some(EnvVarType::Bool(matches!(
                        new_value.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    ))),
                    _ => Some(EnvVarType::String(new_value.clone())),
                };
                if name.is_empty() {
                    *error = "Name cannot be empty.".to_string();
                } else if let Some(initial) = parsed {
                    let (min, max, valid_bounds) = match &initial {
                        EnvVarType::Float(value) => {
                            let min = parse_optional_bound(new_min);
                            let max = parse_optional_bound(new_max);
                            let valid = min.is_ok()
                                && max.is_ok()
                                && min
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| *v)
                                    .is_none_or(|v| v <= *value)
                                && max
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| *v)
                                    .is_none_or(|v| *value <= v);
                            (
                                min.ok().flatten().map(EnvVarBound::Float),
                                max.ok().flatten().map(EnvVarBound::Float),
                                valid,
                            )
                        }
                        EnvVarType::Int(value) => {
                            let min = parse_optional_int_bound(new_min);
                            let max = parse_optional_int_bound(new_max);
                            let valid = min.is_ok()
                                && max.is_ok()
                                && min
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| *v)
                                    .is_none_or(|v| v <= *value)
                                && max
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| *v)
                                    .is_none_or(|v| *value <= v);
                            (
                                min.ok().flatten().map(EnvVarBound::Int),
                                max.ok().flatten().map(EnvVarBound::Int),
                                valid,
                            )
                        }
                        _ => (None, None, true),
                    };
                    if !valid_bounds {
                        *error = "Bounds must satisfy Min <= Initial <= Max and be valid numbers."
                            .to_string();
                    } else {
                        let mut var = EnvVar::new(initial.clone());
                        var.min_value = min;
                        var.max_value = max;
                        var.reset_on_restart = *reset_on_restart;
                        var.metadata.min = var.min_value.as_ref().map_or(0.0, |v| match v {
                            EnvVarBound::Float(v) => *v,
                            EnvVarBound::Int(v) => *v as f64,
                        });
                        var.metadata.max = var.max_value.as_ref().map_or(0.0, |v| match v {
                            EnvVarBound::Float(v) => *v,
                            EnvVarBound::Int(v) => *v as f64,
                        });
                        match env_vars.lock() {
                            Ok(mut guard) => {
                                guard.insert(name.clone(), var);
                            }
                            Err(_) => {
                                *error = "Env Var store lock is poisoned.".to_string();
                                return;
                            }
                        }
                        if let Err(notification_error) = stats.notify_env_var_changed(&name) {
                            stats.set_error(Some(notification_error));
                        }
                        new_name.clear();
                        new_min.clear();
                        new_max.clear();
                        *error = String::new();
                    }
                } else {
                    *error = "Initial value must be a valid number for Float or Int variables."
                        .to_string();
                }
            }
            ui.end_row();
        });

    if !error.is_empty() {
        ui.colored_label(egui::Color32::LIGHT_RED, error.as_str());
    }

    ui.separator();

    // 2. Search Filter & Global Actions Bar
    let mut reset_all = false;
    let mut export_requested = false;
    let mut import_requested = false;
    ui.horizontal(|ui| {
        ui.label("Filter:");
        ui.add(
            egui::TextEdit::singleline(filter)
                .hint_text("Search variables...")
                .desired_width(180.0),
        );
        if !filter.is_empty() && ui.button("X").on_hover_text("Clear filter").clicked() {
            filter.clear();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Import JSON...").clicked() {
                import_requested = true;
            }
            if ui.button("Export JSON").clicked() {
                export_requested = true;
            }
            if ui.button("Reset All to Initial").clicked() {
                reset_all = true;
            }
        });
    });

    if export_requested {
        // Snapshot the store (lock dropped before the modal file dialog runs).
        let snapshot = {
            let guard = match env_vars.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            EnvVarsExportFile::from_store(&guard)
        };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Env Vars JSON", &["env.json", "json"])
            .set_file_name("env_vars.json")
            .save_file()
        {
            let result = serde_json::to_string_pretty(&snapshot)
                .map_err(|e| e.to_string())
                .and_then(|json| std::fs::write(&path, json).map_err(|e| e.to_string()));
            if let Err(e) = result {
                stats.set_error(Some(format!(
                    "Failed to export env vars to {}: {e}",
                    path.display()
                )));
            }
        }
    }

    if import_requested {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Env Vars JSON", &["env.json", "json"])
            .pick_file()
        {
            let import_result = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|contents| {
                    // Accept the envelope or a legacy bare { "name": variable } map.
                    serde_json::from_str::<EnvVarsExportFile>(&contents)
                        .or_else(|_| {
                            serde_json::from_str::<std::collections::BTreeMap<String, EnvVar>>(
                                &contents,
                            )
                            .map(|env_vars| EnvVarsExportFile {
                                format_version: 1,
                                env_vars,
                            })
                        })
                        .map(|export| {
                            // Imported variables overwrite existing ones.
                            let mut guard = match env_vars.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            export.into_store_overwriting(&mut guard)
                        })
                        .map_err(|e| e.to_string())
                });
            match import_result {
                Ok(names) => {
                    for name in names {
                        if let Err(e) = stats.notify_env_var_changed(&name) {
                            stats.set_error(Some(e));
                        }
                    }
                }
                Err(e) => {
                    *error = format!("Failed to import env vars from {}: {e}", path.display());
                }
            }
        }
    }

    ui.add_space(4.0);

    let Ok(mut guard) = env_vars.lock() else {
        ui.colored_label(egui::Color32::LIGHT_RED, "Env Var store lock is poisoned.");
        return;
    };

    let filter_lower = filter.trim().to_ascii_lowercase();
    let mut keys: Vec<String> = guard
        .keys()
        .filter(|k| filter_lower.is_empty() || k.to_ascii_lowercase().contains(&filter_lower))
        .cloned()
        .collect();
    keys.sort();

    let mut to_delete: Option<String> = None;
    let mut changed_names = Vec::new();

    // 3. Fixed-Column Table with Sticky Header (Prevents Column Jitter)
    TableBuilder::new(ui)
        .id_salt("env_vars_table")
        .striped(true)
        .resizable(true)
        .max_scroll_height(400.0)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(140.0).at_least(80.0)) // Name
        .column(Column::exact(110.0)) // Current
        .column(Column::exact(100.0)) // Initial
        .column(Column::exact(95.0)) // Min (Fixed width prevents jitter)
        .column(Column::exact(95.0)) // Max (Fixed width prevents jitter)
        .column(Column::exact(45.0)) // Reset flag
        .column(Column::exact(110.0)) // Actions
        .header(22.0, |mut header| {
            header.col(|ui| {
                ui.strong("Name");
            });
            header.col(|ui| {
                ui.strong("Current");
            });
            header.col(|ui| {
                ui.strong("Initial");
            });
            header.col(|ui| {
                ui.strong("Min");
            });
            header.col(|ui| {
                ui.strong("Max");
            });
            header.col(|ui| {
                ui.strong("Reset");
            });
            header.col(|ui| {
                ui.strong("Actions");
            });
        })
        .body(|mut body| {
            for key in keys {
                let Some(ev) = guard.get_mut(&key) else {
                    continue;
                };

                body.row(24.0, |mut row| {
                    let previous_value = ev.value.clone();
                    let previous_initial = ev.initial_value.clone();
                    let previous_min = ev.min_value.clone();
                    let previous_max = ev.max_value.clone();
                    let mut current_numeric_changed = false;

                    // Col 1: Name (highlight if modified from initial)
                    row.col(|ui| {
                        let is_modified = ev.value != ev.initial_value;
                        let mut text = egui::RichText::new(&key);
                        if is_modified {
                            text = text.color(egui::Color32::LIGHT_BLUE).strong();
                        }
                        ui.add(egui::Label::new(text).truncate());
                    });

                    // Col 2: Current (clamped to min/max bounds if present)
                    row.col(|ui| match &mut ev.value {
                        EnvVarType::Float(v) => {
                            let min =
                                ev.min_value
                                    .as_ref()
                                    .map_or(f64::NEG_INFINITY, |b| match b {
                                        EnvVarBound::Float(x) => *x,
                                        EnvVarBound::Int(x) => *x as f64,
                                    });
                            let max = ev.max_value.as_ref().map_or(f64::INFINITY, |b| match b {
                                EnvVarBound::Float(x) => *x,
                                EnvVarBound::Int(x) => *x as f64,
                            });
                            current_numeric_changed = ui
                                .add(egui::DragValue::new(v).speed(0.1).range(min..=max))
                                .changed();
                        }
                        EnvVarType::Int(v) => {
                            let min = ev.min_value.as_ref().map_or(i64::MIN, |b| match b {
                                EnvVarBound::Float(x) => *x as i64,
                                EnvVarBound::Int(x) => *x,
                            });
                            let max = ev.max_value.as_ref().map_or(i64::MAX, |b| match b {
                                EnvVarBound::Float(x) => *x as i64,
                                EnvVarBound::Int(x) => *x,
                            });
                            current_numeric_changed =
                                ui.add(egui::DragValue::new(v).range(min..=max)).changed();
                        }
                        EnvVarType::Bool(v) => {
                            ui.checkbox(v, "");
                        }
                        EnvVarType::String(s) => {
                            ui.add(egui::TextEdit::singleline(s).desired_width(100.0));
                        }
                    });

                    // Col 3: Initial
                    row.col(|ui| match &mut ev.initial_value {
                        EnvVarType::Float(value) => {
                            ui.add(egui::DragValue::new(value).speed(0.1));
                        }
                        EnvVarType::Int(value) => {
                            ui.add(egui::DragValue::new(value));
                        }
                        EnvVarType::Bool(value) => {
                            ui.checkbox(value, "");
                        }
                        EnvVarType::String(value) => {
                            ui.add(egui::TextEdit::singleline(value).desired_width(90.0));
                        }
                    });

                    let is_float = matches!(&ev.value, EnvVarType::Float(_));
                    let is_int = matches!(&ev.value, EnvVarType::Int(_));
                    let initial_num = match &ev.initial_value {
                        EnvVarType::Float(value) => *value,
                        EnvVarType::Int(value) => *value as f64,
                        _ => 0.0,
                    };

                    // Col 4: Min
                    row.col(|ui| {
                        if is_float || is_int {
                            let mut min_enabled = ev.min_value.is_some();
                            ui.checkbox(&mut min_enabled, "");
                            if min_enabled {
                                let mut value = ev.min_value.as_ref().map_or(0.0, |v| match v {
                                    EnvVarBound::Float(v) => *v,
                                    EnvVarBound::Int(v) => *v as f64,
                                });
                                if ui
                                    .add(egui::DragValue::new(&mut value).speed(0.1))
                                    .changed()
                                {
                                    ev.min_value = Some(if is_float {
                                        EnvVarBound::Float(value)
                                    } else {
                                        EnvVarBound::Int(value as i64)
                                    });
                                } else if ev.min_value.is_none() {
                                    ev.min_value = Some(if is_float {
                                        EnvVarBound::Float(initial_num)
                                    } else {
                                        EnvVarBound::Int(initial_num as i64)
                                    });
                                }
                            } else {
                                ev.min_value = None;
                            }
                        } else {
                            ui.label("—");
                        }
                    });

                    // Col 5: Max
                    row.col(|ui| {
                        if is_float || is_int {
                            let mut max_enabled = ev.max_value.is_some();
                            ui.checkbox(&mut max_enabled, "");
                            if max_enabled {
                                let mut value = ev.max_value.as_ref().map_or(0.0, |v| match v {
                                    EnvVarBound::Float(v) => *v,
                                    EnvVarBound::Int(v) => *v as f64,
                                });
                                if ui
                                    .add(egui::DragValue::new(&mut value).speed(0.1))
                                    .changed()
                                {
                                    ev.max_value = Some(if is_float {
                                        EnvVarBound::Float(value)
                                    } else {
                                        EnvVarBound::Int(value as i64)
                                    });
                                } else if ev.max_value.is_none() {
                                    ev.max_value = Some(if is_float {
                                        EnvVarBound::Float(initial_num)
                                    } else {
                                        EnvVarBound::Int(initial_num as i64)
                                    });
                                }
                            } else {
                                ev.max_value = None;
                            }
                        } else {
                            ui.label("—");
                        }
                    });

                    // Col 6: Reset on Restart
                    row.col(|ui| {
                        ui.checkbox(&mut ev.reset_on_restart, "");
                    });

                    // Col 7: Actions
                    row.col(|ui| {
                        if ui.button("Reset").clicked() && ev.value != ev.initial_value {
                            ev.value = ev.initial_value.clone();
                        }
                        if ui.button("Delete").clicked() {
                            to_delete = Some(key.clone());
                        }
                    });

                    // Validation & Change Tracking
                    if current_numeric_changed {
                        let numeric_value = match &ev.value {
                            EnvVarType::Float(value) => Some(*value),
                            EnvVarType::Int(value) => Some(*value as f64),
                            _ => None,
                        };
                        if let Some(value) = numeric_value {
                            ev.set_numeric_value(value);
                        }
                    }
                    let valid_range = ev.has_valid_bounds();
                    if !valid_range {
                        ev.initial_value = previous_initial;
                        ev.min_value = previous_min;
                        ev.max_value = previous_max;
                        *error = format!("{key}: bounds must satisfy Min <= Initial <= Max.");
                    } else {
                        let current = match &ev.value {
                            EnvVarType::Float(value) => Some(*value),
                            EnvVarType::Int(value) => Some(*value as f64),
                            _ => None,
                        };
                        if let Some(current) = current {
                            ev.set_numeric_value(current);
                        }
                        ev.metadata.initial = ev.initial_value.clone();
                        ev.metadata.min = ev.min_value.as_ref().map_or(0.0, |v| match v {
                            EnvVarBound::Float(v) => *v,
                            EnvVarBound::Int(v) => *v as f64,
                        });
                        ev.metadata.max = ev.max_value.as_ref().map_or(0.0, |v| match v {
                            EnvVarBound::Float(v) => *v,
                            EnvVarBound::Int(v) => *v as f64,
                        });
                    }
                    if ev.value != previous_value {
                        changed_names.push(key);
                    }
                });
            }
        });

    if let Some(k) = to_delete {
        guard.remove(&k);
    }
    drop(guard);

    if reset_all {
        stats.reset_all_env_vars_to_initial();
    }
    for name in changed_names {
        if let Err(error) = stats.notify_env_var_changed(&name) {
            stats.set_error(Some(error));
        }
    }
}

fn parse_optional_bound(value: &str) -> Result<Option<f64>, ()> {
    if value.trim().is_empty() {
        Ok(None)
    } else {
        value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(Some)
            .ok_or(())
    }
}

fn parse_optional_int_bound(value: &str) -> Result<Option<i64>, ()> {
    if value.trim().is_empty() {
        Ok(None)
    } else {
        value.trim().parse::<i64>().map(Some).map_err(|_| ())
    }
}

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
