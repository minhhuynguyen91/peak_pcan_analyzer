pub mod inspector;
pub mod widgets;

use crate::dbc::DbcDatabase;
use crate::panel::runtime::PanelValueSnapshot;
use crate::panel::{
    ChannelId, DataBinding, EnvVar, EnvVarBound, EnvVarMetadata, EnvVarStore, EnvVarType,
    EnvVarsExportFile, Orientation, PanelDefinition, PanelExportFile, PanelRuntimeState,
    PanelWidget, PanelWindowState, WidgetKind,
};
use crate::state::WorkerCommand;
use crate::ui::theme;
use eframe::egui;
use std::sync::{atomic::Ordering, Arc, Mutex};
use tokio::sync::mpsc;
use egui_extras::{Column, TableBuilder};

/// Fixed width of the Design Mode widget palette side panel.
const PALETTE_PANEL_WIDTH: f32 = 176.0;
/// Fixed width of the Design Mode property inspector side panel.
const INSPECTOR_PANEL_WIDTH: f32 = 264.0;
/// Minimum virtual canvas size so widgets can be placed beyond the nominal
/// `canvas_size` even when the window is small.
const MIN_CANVAS_WIDTH: f32 = 1600.0;
const MIN_CANVAS_HEIGHT: f32 = 1200.0;

/// Virtual canvas size: at least the panel's nominal canvas, the minimum design
/// surface, and the currently available viewport so the grid fills and scales
/// up with the panel window as it is enlarged.
fn canvas_virtual_size(panel: &PanelDefinition, available: egui::Vec2) -> egui::Vec2 {
    egui::vec2(
        panel.canvas_size[0].max(MIN_CANVAS_WIDTH).max(available.x),
        panel.canvas_size[1].max(MIN_CANVAS_HEIGHT).max(available.y),
    )
}

/// Per-panel transient editor state: drag/resize accumulators, snap setting,
/// DBC signal search query, the selected widget, and the last-known window
/// rect (used to scope keyboard shortcuts to the focused popup).
#[derive(Clone)]
pub struct PanelEditorTransientState {
    drag_origin_pos: Option<[f32; 2]>,
    drag_accumulated_delta: egui::Vec2,
    resize_origin_size: Option<[f32; 2]>,
    resize_accumulated_delta: egui::Vec2,
    snap_to_grid: bool,
    pub signal_search_query: String,
    pub selected_widget: Option<u64>,
    window_rect: Option<egui::Rect>,
    focused: bool,
    show_env_vars: bool,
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
}

impl Default for PanelEditorTransientState {
    fn default() -> Self {
        Self {
            drag_origin_pos: None,
            drag_accumulated_delta: egui::Vec2::ZERO,
            resize_origin_size: None,
            resize_accumulated_delta: egui::Vec2::ZERO,
            snap_to_grid: true,
            signal_search_query: String::new(),
            selected_widget: None,
            window_rect: None,
            focused: false,
            show_env_vars: false,
            confirm_delete: false,
            delete_requested: false,
            cached_runtime_revision: None,
            cached_env_fingerprint: 0,
            cached_values: None,
            synced_bindings_fingerprint: None,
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
                send_on_change: true,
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
                send_on_change: true,
            },
        ),
        "Radio Group" => (
            [140.0, 80.0],
            WidgetKind::RadioGroup {
                options: Vec::new(),
                label: "Mode".to_string(),
                send_on_change: true,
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
) {
    let grid_size = panel.grid_size;
    let selected_widget_id = transient.selected_widget;
    let virtual_size = canvas_virtual_size(panel, ui.available_size());
    let space_held = ctx.input(|i| i.key_down(egui::Key::Space));
    let dbc_pairs: [(ChannelId, &DbcDatabase); 2] = [(ChannelId(1), dbc_a), (ChannelId(2), dbc_b)];

    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .id_salt(("panel_canvas_scroll", panel.id))
        .show(ui, |ui| {
            let (canvas_rect, canvas_response) =
                ui.allocate_exact_size(virtual_size, egui::Sense::click_and_drag());
            let painter = ui.painter_at(canvas_rect);

            if canvas_response.dragged_by(egui::PointerButton::Middle)
                || (space_held && canvas_response.dragged_by(egui::PointerButton::Primary))
            {
                ui.scroll_with_delta(canvas_response.drag_delta());
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if space_held && canvas_response.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }

            // background grid in design mode
            if design_mode {
                painter.rect_filled(canvas_rect, 0.0, egui::Color32::from_gray(40));
                let mut x = canvas_rect.left();
                while x <= canvas_rect.right() {
                    let mut y = canvas_rect.top();
                    while y <= canvas_rect.bottom() {
                        painter.circle_filled(
                            egui::Pos2::new(x, y),
                            1.0,
                            egui::Color32::from_gray(90),
                        );
                        y += grid_size;
                    }
                    x += grid_size;
                }
            }

            let mut pending_writes: Vec<(DataBinding, f64)> = Vec::new();
            let mut pending_text_writes: Vec<(DataBinding, String)> = Vec::new();
            let mut clicked_widget_id: Option<u64> = None;

            // sort: GroupBox first (background layer), everything else on top
            let mut order: Vec<usize> = (0..panel.widgets.len()).collect();
            order.sort_by_key(|&i| {
                if matches!(panel.widgets[i].kind, WidgetKind::GroupBox { .. }) {
                    0
                } else {
                    1
                }
            });

            for &idx in &order {
                let w = &mut panel.widgets[idx];
                let widget_rect = egui::Rect::from_min_size(
                    canvas_rect.min + egui::vec2(w.pos[0], w.pos[1]),
                    egui::vec2(w.size[0], w.size[1]),
                );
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

                    if !design_mode {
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
                                Some(crate::panel::EnvVarBound::Int(value)) => Some(*value as f64),
                                None => None,
                            };
                            let max = match &var.max_value {
                                Some(crate::panel::EnvVarBound::Float(value)) => Some(*value),
                                Some(crate::panel::EnvVarBound::Int(value)) => Some(*value as f64),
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

                    if !design_mode {
                        if let Some(val) = new_val {
                            pending_writes.push((w.binding.clone(), val));
                        }
                    }
                }

                if design_mode {
                    let mut resizing = false;
                    if selected_widget_id == Some(w.id) {
                        painter.rect_stroke(
                            widget_rect,
                            0.0,
                            egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                            egui::StrokeKind::Outside,
                        );
                        let handle = egui::Rect::from_min_size(
                            widget_rect.max - egui::vec2(8.0, 8.0),
                            egui::vec2(8.0, 8.0),
                        );
                        painter.rect_filled(handle, 0.0, egui::Color32::from_rgb(0, 180, 255));
                        let hr = ui.interact(
                            handle,
                            ui.id().with(("resize", w.id)),
                            egui::Sense::drag(),
                        );
                        if hr.hovered() || hr.dragged() || hr.drag_started() {
                            resizing = true;
                            ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
                        }
                        if hr.drag_started() {
                            transient.resize_origin_size = Some(w.size);
                            transient.resize_accumulated_delta = egui::Vec2::ZERO;
                        }
                        if hr.dragged() {
                            transient.resize_accumulated_delta += hr.drag_delta();
                            if let Some(origin) = transient.resize_origin_size {
                                let raw_w = origin[0] + transient.resize_accumulated_delta.x;
                                let raw_h = origin[1] + transient.resize_accumulated_delta.y;
                                w.size[0] =
                                    snap_value(raw_w, grid_size, transient.snap_to_grid).max(24.0);
                                w.size[1] =
                                    snap_value(raw_h, grid_size, transient.snap_to_grid).max(24.0);
                            }
                        }
                        if hr.drag_stopped() {
                            transient.resize_origin_size = None;
                        }
                    }

                    let resp = ui.interact(
                        widget_rect,
                        ui.id().with(("select_w", w.id)),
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
                        if resp.clicked() || resp.drag_started() {
                            clicked_widget_id = Some(w.id);
                        }
                        if resp.drag_started() {
                            transient.drag_origin_pos = Some(w.pos);
                            transient.drag_accumulated_delta = egui::Vec2::ZERO;
                        }
                        if resp.dragged() {
                            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                            transient.drag_accumulated_delta += resp.drag_delta();
                            if let Some(origin) = transient.drag_origin_pos {
                                let raw_x = origin[0] + transient.drag_accumulated_delta.x;
                                let raw_y = origin[1] + transient.drag_accumulated_delta.y;
                                w.pos[0] =
                                    snap_value(raw_x, grid_size, transient.snap_to_grid).max(0.0);
                                w.pos[1] =
                                    snap_value(raw_y, grid_size, transient.snap_to_grid).max(0.0);
                            }
                        }
                        if resp.drag_stopped() {
                            transient.drag_origin_pos = None;
                        }
                    }
                }
            }

            if clicked_widget_id.is_some() {
                transient.selected_widget = clicked_widget_id;
                transient.signal_search_query.clear();
            } else if canvas_response.clicked() && !space_held {
                transient.selected_widget = None;
            }

            if design_mode
                && transient.selected_widget.is_some()
                && !ctx.wants_keyboard_input()
                && transient.focused
            {
                let sel_id = transient.selected_widget.unwrap();
                let mut duplicate_requested = false;
                let mut delete_requested = false;
                let mut deselect_requested = false;

                ctx.input_mut(|i| {
                    let shift = i.modifiers.shift;
                    let cmd = i.modifiers.command;
                    let step = if shift {
                        1.0
                    } else if grid_size > 0.0 {
                        grid_size
                    } else {
                        8.0
                    };
                    let arrow_mods = i.modifiers;

                    if let Some(w) = panel.widgets.iter_mut().find(|w| w.id == sel_id) {
                        if i.consume_key(arrow_mods, egui::Key::ArrowLeft) {
                            if cmd {
                                w.size[0] = (w.size[0] - step).max(24.0);
                            } else {
                                w.pos[0] = (w.pos[0] - step).max(0.0);
                            }
                        }
                        if i.consume_key(arrow_mods, egui::Key::ArrowRight) {
                            if cmd {
                                w.size[0] = (w.size[0] + step).max(24.0);
                            } else {
                                w.pos[0] = (w.pos[0] + step).max(0.0);
                            }
                        }
                        if i.consume_key(arrow_mods, egui::Key::ArrowUp) {
                            if cmd {
                                w.size[1] = (w.size[1] - step).max(24.0);
                            } else {
                                w.pos[1] = (w.pos[1] - step).max(0.0);
                            }
                        }
                        if i.consume_key(arrow_mods, egui::Key::ArrowDown) {
                            if cmd {
                                w.size[1] = (w.size[1] + step).max(24.0);
                            } else {
                                w.pos[1] = (w.pos[1] + step).max(0.0);
                            }
                        }
                    }

                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                        || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
                    {
                        delete_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                        deselect_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::D) {
                        duplicate_requested = true;
                    }
                });

                if delete_requested {
                    panel.widgets.retain(|w| w.id != sel_id);
                    transient.selected_widget = None;
                } else if deselect_requested {
                    transient.selected_widget = None;
                } else if duplicate_requested {
                    if let Some(src) = panel.widgets.iter().find(|w| w.id == sel_id).cloned() {
                        let offset = grid_size.max(16.0);
                        let new_id = panel.widgets.iter().map(|w| w.id).max().unwrap_or(0) + 1;
                        let mut dup = src;
                        dup.id = new_id;
                        dup.pos[0] += offset;
                        dup.pos[1] += offset;
                        panel.widgets.push(dup);
                        transient.selected_widget = Some(new_id);
                    }
                }
            }

            if !pending_writes.is_empty() {
                for (binding, val) in pending_writes.drain(..) {
                    let changed = runtime.write_binding_value(
                        &binding,
                        val,
                        &mut *env_vars,
                        &dbc_pairs,
                        cmd_tx,
                    );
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
        });
}

/// Renders the property inspector for the currently selected widget of a single
/// panel, handling widget deletion (removing it from that panel only).
#[allow(clippy::too_many_arguments)]
fn render_inspector_panel(
    ui: &mut egui::Ui,
    panel: &mut PanelDefinition,
    env_vars: &mut EnvVarStore,
    dbc_a: &DbcDatabase,
    dbc_b: &DbcDatabase,
    dark_mode: bool,
    transient: &mut PanelEditorTransientState,
) {
    ui.set_max_width(ui.available_width());
    let sel_id = transient.selected_widget;
    let mut delete_requested = false;
    if let Some(sel_id) = sel_id {
        if let Some(widget) = panel.widgets.iter_mut().find(|w| w.id == sel_id) {
            let env_var_names: Vec<String> = {
                let mut names: Vec<String> = env_vars.keys().cloned().collect();
                names.sort();
                names
            };
            egui::ScrollArea::vertical()
                .id_salt(("panel_inspector_scroll", sel_id))
                .show(ui, |ui| {
                    inspector::render_inspector(
                        ui,
                        widget,
                        dark_mode,
                        dbc_a,
                        dbc_b,
                        &env_var_names,
                        &mut transient.signal_search_query,
                        &mut delete_requested,
                    );
                });
        } else {
            transient.selected_widget = None;
            ui.label("Click a widget to edit properties & DBC binding");
        }
    } else {
        ui.label("Click a widget to edit properties & DBC binding");
    }

    if delete_requested {
        if let Some(sel_id) = transient.selected_widget {
            panel.widgets.retain(|w| w.id != sel_id);
            transient.selected_widget = None;
        }
    }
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
) {
    let panel_id = panel.lock().unwrap().id;
    let (title, canvas_size) = {
        let guard = panel.lock().unwrap();
        (guard.title.clone(), guard.canvas_size)
    };

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(("panel_popup", panel_id)),
        egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(canvas_size),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            let is_running = stats.is_running.load(Ordering::Relaxed);

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                win_state.lock().unwrap().is_open = false;
                stats.panel_runtime.release_panel_bindings(panel_id);
                if let Ok(mut transient_guard) = transient.lock() {
                    transient_guard.synced_bindings_fingerprint = None;
                    transient_guard.cached_values = None;
                    transient_guard.cached_runtime_revision = None;
                }
                return;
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

            let mut panel_guard = panel.lock().unwrap();
            let mut win_guard = win_state.lock().unwrap();
            let mut transient_guard = transient.lock().unwrap();

            // Each panel is its own viewport, so egui routes keyboard input to
            // the focused viewport; treat this panel as focused while drawn.
            transient_guard.focused = true;

            let mut design_mode = win_guard.design_mode && !is_running;

            // 1. Per-panel toolbar: prominent two-state mode switcher.
            egui::TopBottomPanel::top(egui::Id::new(("panel_toolbar", panel_id))).show(
                popup_ctx,
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.selectable_label(!design_mode, "Preview Mode").clicked() {
                            design_mode = false;
                        }
                        ui.add_enabled_ui(!is_running, |ui| {
                            if ui.selectable_label(design_mode, "Design Mode").clicked() {
                                design_mode = true;
                            }
                        });

                        if design_mode {
                            ui.separator();
                            ui.label("Title:");
                            ui.add(
                                egui::TextEdit::singleline(&mut panel_guard.title)
                                    .desired_width(140.0),
                            );
                            ui.separator();
                            ui.label("Grid:");
                            let mut grid = panel_guard.grid_size;
                            ui.add(egui::DragValue::new(&mut grid).range(4.0..=64.0));
                            panel_guard.grid_size = grid;
                            ui.toggle_value(&mut transient_guard.snap_to_grid, "Snap");
                            ui.separator();
                            if ui.button("Export Panel").clicked() {
                                let default_name = format!("{}.panel.json", panel_guard.title);
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Panel JSON", &["panel.json", "json"])
                                    .set_file_name(&default_name)
                                    .save_file()
                                {
                                    let export =
                                        PanelExportFile::from_panel(&*panel_guard, &*env_guard);
                                    if let Ok(json) = serde_json::to_string_pretty(&export) {
                                        let _ = std::fs::write(path, json);
                                    }
                                }
                            }
                            if ui.button("Env Vars").clicked() {
                                transient_guard.show_env_vars = !transient_guard.show_env_vars;
                            }
                            if transient_guard.confirm_delete {
                                ui.label("Delete panel?");
                                if ui.button("Yes").clicked() {
                                    transient_guard.delete_requested = true;
                                    transient_guard.confirm_delete = false;
                                }
                                if ui.button("No").clicked() {
                                    transient_guard.confirm_delete = false;
                                }
                            } else if ui.button("Delete Panel").clicked() {
                                transient_guard.confirm_delete = true;
                            }
                        }
                    });
                },
            );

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
                                                let new_id = panel_guard
                                                    .widgets
                                                    .iter()
                                                    .map(|w| w.id)
                                                    .max()
                                                    .unwrap_or(0)
                                                    + 1;
                                                panel_guard.widgets.push(PanelWidget {
                                                    id: new_id,
                                                    pos: [60.0, 60.0],
                                                    size,
                                                    binding: DataBinding::None,
                                                    kind,
                                                });
                                                transient_guard.selected_widget = Some(new_id);
                                                transient_guard.signal_search_query.clear();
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
                        );
                    });
            }

            let bindings_fingerprint = dbc_bindings_fingerprint(&panel_guard);
            if transient_guard.synced_bindings_fingerprint != Some(bindings_fingerprint) {
                runtime.sync_panel_bindings(panel_id, &panel_guard.widgets);
                transient_guard.synced_bindings_fingerprint = Some(bindings_fingerprint);
            }
            let revision = runtime.revision();
            let env_fingerprint = env_binding_fingerprint(&panel_guard, &env_guard);
            if transient_guard.cached_values.is_none()
                || transient_guard.cached_runtime_revision != Some(revision)
                || transient_guard.cached_env_fingerprint != env_fingerprint
            {
                transient_guard.cached_values =
                    Some(runtime.snapshot_panel(&panel_guard, &env_guard));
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
                );

                // Remember the content rect so keyboard shortcuts focus this
                // popup when the pointer is over it.
                transient_guard.window_rect = Some(ui.max_rect());
            });
            transient_guard.cached_values = Some(snapshot);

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
        );
        if transient.lock().unwrap().delete_requested {
            to_delete.push(id);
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
                    *error =
                        "Initial value must be a valid number for Float or Int variables.".to_string();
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
            let import_result =
                std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|contents| {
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
        .column(Column::exact(110.0))                 // Current
        .column(Column::exact(100.0))                 // Initial
        .column(Column::exact(95.0))                  // Min (Fixed width prevents jitter)
        .column(Column::exact(95.0))                  // Max (Fixed width prevents jitter)
        .column(Column::exact(45.0))                  // Reset flag
        .column(Column::exact(110.0))                 // Actions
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
                            let min = ev.min_value.as_ref().map_or(f64::NEG_INFINITY, |b| match b {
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
                            current_numeric_changed = ui
                                .add(egui::DragValue::new(v).range(min..=max))
                                .changed();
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
                                if ui.add(egui::DragValue::new(&mut value).speed(0.1)).changed() {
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
                                if ui.add(egui::DragValue::new(&mut value).speed(0.1)).changed() {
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
