pub mod inspector;
pub mod widgets;

use crate::dbc::DbcDatabase;
use crate::panel::{
    ChannelId, DataBinding, EnvVar, EnvVarMetadata, EnvVarStore, EnvVarType, Orientation,
    PanelDefinition, PanelExportFile, PanelWidget, WidgetKind,
};
use crate::ui::theme;
use eframe::egui;
use std::sync::atomic::Ordering;
use std::time::Duration;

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
                min: 0.0,
                max: 100.0,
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
        "Gauge" => ([140.0, 140.0], WidgetKind::gauge(0.0, 100.0, "", "Gauge")),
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
    ("⏲️", "Gauge"),
    ("📶", "Progress Bar"),
    ("🔽", "Enum ComboBox"),
    ("🔣", "Hex Display"),
    ("🚦", "Multi-State LED"),
    ("📦", "Group Box"),
];

pub fn render_panel_window(app: &mut crate::ui::PcanProFdApp, ctx: &egui::Context, dark_mode: bool) {
    let show = app.trace_ui.lock().unwrap().show_panel_window;
    if !show {
        return;
    }

    let trace_ui = app.trace_ui.clone();
    let stats = app.stats.clone();
    let cmd_tx = app.cmd_tx.clone();

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("panel_designer_window"),
        egui::ViewportBuilder::default()
            .with_title("Panel Designer")
            .with_inner_size([1100.0, 700.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if stats.is_running.load(Ordering::Relaxed) {
                popup_ctx.request_repaint_after(Duration::from_millis(100));
            }

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                trace_ui.lock().unwrap().show_panel_window = false;
            }

            let env_vars = stats.env_vars.clone();
            let runtime_state = &stats.panel_runtime;

            if app.panels.is_empty() {
                app.panels.push(PanelDefinition {
                    id: 1,
                    title: "Panel 1".to_string(),
                    canvas_size: [800.0, 600.0],
                    grid_size: 16.0,
                    widgets: Vec::new(),
                });
            }
            if app.active_panel_idx >= app.panels.len() {
                app.active_panel_idx = app.panels.len() - 1;
            }

            // 1. Top toolbar first.
            egui::TopBottomPanel::top("panel_toolbar").show(popup_ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.heading("Panel Designer");
                    ui.separator();
                    if ui
                        .selectable_label(app.panel_design_mode, "Design Mode")
                        .clicked()
                    {
                        app.panel_design_mode = true;
                    }
                    if ui
                        .selectable_label(!app.panel_design_mode, "Run Mode")
                        .clicked()
                    {
                        app.panel_design_mode = false;
                    }
                    ui.separator();
                    ui.label("Panel:");
                    let active_title = app.panels[app.active_panel_idx].title.clone();
                    egui::ComboBox::from_id_salt("active_panel_combo")
                        .selected_text(&active_title)
                        .show_ui(ui, |ui| {
                            for (i, p) in app.panels.iter().enumerate() {
                                if ui
                                    .selectable_value(&mut app.active_panel_idx, i, &p.title)
                                    .clicked()
                                {
                                    app.panel_selected_widget = None;
                                }
                            }
                        });
                    ui.add(
                        egui::TextEdit::singleline(&mut app.panels[app.active_panel_idx].title)
                            .desired_width(110.0),
                    );
                    if ui.button("+ New Panel").clicked() {
                        let new_id = app.panels.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                        app.panels.push(PanelDefinition {
                            id: new_id,
                            title: format!("Panel {}", new_id),
                            canvas_size: [800.0, 600.0],
                            grid_size: 16.0,
                            widgets: Vec::new(),
                        });
                        app.active_panel_idx = app.panels.len() - 1;
                        app.panel_selected_widget = None;
                    }
                    ui.separator();
                    ui.label("Grid:");
                    let mut grid = app.panels[app.active_panel_idx].grid_size;
                    ui.add(egui::DragValue::new(&mut grid).range(4.0..=64.0));
                    app.panels[app.active_panel_idx].grid_size = grid;
                    ui.separator();
                    if ui.button("Export Panel").clicked() {
                        let panel_ref = &app.panels[app.active_panel_idx];
                        let default_name = format!("{}.panel.json", panel_ref.title);
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Panel JSON", &["panel.json", "json"])
                            .set_file_name(&default_name)
                            .save_file()
                        {
                            let env_guard = env_vars.lock().unwrap();
                            let export = PanelExportFile::from_panel(panel_ref, &env_guard);
                            if let Ok(json) = serde_json::to_string_pretty(&export) {
                                let _ = std::fs::write(path, json);
                            }
                        }
                    }
                    if ui.button("Load Panel").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Panel JSON", &["panel.json", "json"])
                            .pick_file()
                        {
                            if let Ok(contents) = std::fs::read_to_string(&path) {
                                let parsed = serde_json::from_str::<PanelExportFile>(&contents)
                                    .or_else(|_| {
                                        serde_json::from_str::<PanelDefinition>(&contents).map(
                                            |panel| PanelExportFile {
                                                format_version: 1,
                                                panel,
                                                referenced_env_vars: Default::default(),
                                            },
                                        )
                                    });
                                if let Ok(export) = parsed {
                                    let mut env_guard = env_vars.lock().unwrap();
                                    let new_id =
                                        export.into_workspace(&mut app.panels, &mut env_guard);
                                    if let Some(idx) =
                                        app.panels.iter().position(|p| p.id == new_id)
                                    {
                                        app.active_panel_idx = idx;
                                    }
                                    app.panel_selected_widget = None;
                                }
                            }
                        }
                    }
                    ui.separator();
                    ui.toggle_value(&mut app.show_env_vars_window, "Env Vars");
                });
            });

            if app.show_env_vars_window {
                let mut open = app.show_env_vars_window;
                egui::Window::new("Environment Variables")
                    .open(&mut open)
                    .default_width(380.0)
                    .show(popup_ctx, |ui| {
                        render_env_vars_editor(
                            ui,
                            &env_vars,
                            &mut app.new_env_var_name,
                            &mut app.new_env_var_type,
                            &mut app.new_env_var_value,
                        );
                    });
                app.show_env_vars_window = open;
            }

            let design_mode = app.panel_design_mode;

            // 2. Left widget palette & right property inspector in Design Mode (before CentralPanel).
            if design_mode {
                egui::SidePanel::left("panel_palette")
                    .default_width(170.0)
                    .show(popup_ctx, |ui| {
                        ui.heading("Widgets");
                        ui.separator();
                        egui::ScrollArea::vertical().show(ui, |ui| {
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
                                            let active_panel =
                                                &mut app.panels[app.active_panel_idx];
                                            let new_id = active_panel
                                                .widgets
                                                .iter()
                                                .map(|w| w.id)
                                                .max()
                                                .unwrap_or(0)
                                                + 1;
                                            active_panel.widgets.push(PanelWidget {
                                                id: new_id,
                                                pos: [60.0, 60.0],
                                                size,
                                                binding: DataBinding::None,
                                                kind,
                                            });
                                            app.panel_selected_widget = Some(new_id);
                                        }
                                    }
                                },
                            );
                        });
                    });

                egui::SidePanel::right("panel_inspector")
                    .default_width(260.0)
                    .show(popup_ctx, |ui| {
                        let mut delete_requested = false;
                        let active_panel = &mut app.panels[app.active_panel_idx];
                        if let Some(sel_id) = app.panel_selected_widget {
                            if let Some(widget) =
                                active_panel.widgets.iter_mut().find(|w| w.id == sel_id)
                            {
                                let dbc_can1 = stats.dbc_can1.lock().unwrap();
                                let dbc_can2 = stats.dbc_can2.lock().unwrap();
                                let env_var_names: Vec<String> = {
                                    let env_guard = env_vars.lock().unwrap();
                                    let mut names: Vec<String> =
                                        env_guard.keys().cloned().collect();
                                    names.sort();
                                    names
                                };
                                egui::ScrollArea::vertical().show(ui, |ui| {
                                    inspector::render_inspector(
                                        ui,
                                        widget,
                                        dark_mode,
                                        &dbc_can1,
                                        &dbc_can2,
                                        &env_var_names,
                                        &mut delete_requested,
                                    );
                                });
                            } else {
                                ui.label("Click a widget to edit properties & DBC binding");
                            }
                        } else {
                            ui.label("Click a widget to edit properties & DBC binding");
                        }

                        if delete_requested {
                            if let Some(sel_id) = app.panel_selected_widget {
                                active_panel.widgets.retain(|w| w.id != sel_id);
                                app.panel_selected_widget = None;
                            }
                        }
                    });
            }

            // 3. Grid canvas inside CentralPanel AFTER sidebars.
            egui::CentralPanel::default().show(popup_ctx, |ui| {
                let available_size = ui.available_size();
                let (canvas_rect, canvas_response) =
                    ui.allocate_exact_size(available_size, egui::Sense::click_and_drag());
                let active_panel = &mut app.panels[app.active_panel_idx];
                active_panel.canvas_size = [canvas_rect.width(), canvas_rect.height()];
                let painter = ui.painter_at(canvas_rect);

                let grid_size = active_panel.grid_size;
                let canvas_size = active_panel.canvas_size;
                let selected_widget_id = app.panel_selected_widget;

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
                let mut clicked_widget_id: Option<u64> = None;

                // sort: GroupBox first (background layer), everything else on top
                let mut order: Vec<usize> = (0..active_panel.widgets.len()).collect();
                order.sort_by_key(|&i| {
                    if matches!(active_panel.widgets[i].kind, WidgetKind::GroupBox { .. }) {
                        0
                    } else {
                        1
                    }
                });

                for &idx in &order {
                    let w = &mut active_panel.widgets[idx];
                    let widget_rect = egui::Rect::from_min_size(
                        canvas_rect.min + egui::vec2(w.pos[0], w.pos[1]),
                        egui::vec2(w.size[0], w.size[1]),
                    );
                    let env_guard = env_vars.lock().unwrap();
                    let current_val = runtime_state
                        .read_binding_value(&w.binding, &env_guard)
                        .unwrap_or(0.0);
                    drop(env_guard);

                    let new_val = ui
                        .allocate_new_ui(egui::UiBuilder::new().max_rect(widget_rect), |ui| {
                            crate::ui::panel_panel::widgets::render_widget(
                                ui,
                                widget_rect,
                                w,
                                current_val,
                                dark_mode,
                                design_mode,
                            )
                        })
                        .inner;

                    if !design_mode {
                        if let Some(val) = new_val {
                            pending_writes.push((w.binding.clone(), val));
                        }
                    }

                    if design_mode {
                        let resp = ui.interact(
                            widget_rect,
                            ui.id().with(("select_w", w.id)),
                            egui::Sense::click_and_drag(),
                        );
                        if resp.clicked() || resp.drag_started() {
                            clicked_widget_id = Some(w.id);
                        }
                        if resp.dragged() {
                            w.pos[0] += resp.drag_delta().x;
                            w.pos[1] += resp.drag_delta().y;
                            w.pos[0] = (w.pos[0] / grid_size).round() * grid_size;
                            w.pos[1] = (w.pos[1] / grid_size).round() * grid_size;
                            w.pos[0] = w.pos[0].clamp(0.0, (canvas_size[0] - w.size[0]).max(0.0));
                            w.pos[1] = w.pos[1].clamp(0.0, (canvas_size[1] - w.size[1]).max(0.0));
                        }
                        if selected_widget_id == Some(w.id) {
                            painter.rect_stroke(
                                widget_rect,
                                0.0,
                                egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                                egui::StrokeKind::Outside,
                            );
                            let handle = egui::Rect::from_min_size(
                                widget_rect.right_bottom() - egui::vec2(8.0, 8.0),
                                egui::vec2(8.0, 8.0),
                            );
                            painter.rect_filled(
                                handle,
                                0.0,
                                egui::Color32::from_rgb(0, 180, 255),
                            );
                            let hr = ui.interact(
                                handle,
                                ui.id().with(("resize", w.id)),
                                egui::Sense::drag(),
                            );
                            if hr.dragged() {
                                w.size[0] = (w.size[0] + hr.drag_delta().x).max(20.0);
                                w.size[1] = (w.size[1] + hr.drag_delta().y).max(20.0);
                                w.size[0] = (w.size[0] / grid_size).round() * grid_size;
                                w.size[1] = (w.size[1] / grid_size).round() * grid_size;
                            }
                        }
                    }
                }

                if clicked_widget_id.is_some() {
                    app.panel_selected_widget = clicked_widget_id;
                } else if canvas_response.clicked() {
                    app.panel_selected_widget = None;
                }

                if design_mode
                    && (popup_ctx.input(|i| {
                        i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)
                    }))
                {
                    if !popup_ctx.wants_keyboard_input() {
                        if let Some(sid) = app.panel_selected_widget {
                            active_panel.widgets.retain(|w| w.id != sid);
                            app.panel_selected_widget = None;
                        }
                    }
                }

                let dbc_can1 = stats.dbc_can1.lock().unwrap();
                let dbc_can2 = stats.dbc_can2.lock().unwrap();
                let dbc_databases: [(ChannelId, &DbcDatabase); 2] =
                    [(ChannelId(1), &*dbc_can1), (ChannelId(2), &*dbc_can2)];

                for (binding, val) in pending_writes.drain(..) {
                    let mut env_guard = env_vars.lock().unwrap();
                    runtime_state.write_binding_value(
                        &binding,
                        val,
                        &mut env_guard,
                        &dbc_databases,
                        &cmd_tx,
                    );
                }
            });
        },
    );
}

fn render_env_vars_editor(
    ui: &mut egui::Ui,
    env_vars: &std::sync::Arc<std::sync::Mutex<EnvVarStore>>,
    new_name: &mut String,
    new_type: &mut usize,
    new_value: &mut String,
) {
    ui.horizontal(|ui| {
        ui.label("Name:");
        ui.add(egui::TextEdit::singleline(new_name).desired_width(100.0));
        egui::ComboBox::from_id_salt("new_env_var_type")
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
        ui.add(egui::TextEdit::singleline(new_value).desired_width(70.0));
        if ui.button("+ Add").clicked() {
            let trimmed = new_name.trim().to_string();
            if !trimmed.is_empty() {
                let val = match *new_type {
                    0 => EnvVarType::Float(new_value.trim().parse::<f64>().unwrap_or(0.0)),
                    1 => EnvVarType::Int(new_value.trim().parse::<i64>().unwrap_or(0)),
                    2 => EnvVarType::Bool(matches!(
                        new_value.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )),
                    _ => EnvVarType::String(new_value.clone()),
                };
                let mut guard = env_vars.lock().unwrap();
                guard.insert(
                    trimmed,
                    EnvVar {
                        value: val.clone(),
                        metadata: EnvVarMetadata {
                            initial: val,
                            ..Default::default()
                        },
                    },
                );
                new_name.clear();
            }
        }
    });
    ui.separator();

    let mut guard = env_vars.lock().unwrap();
    let mut keys: Vec<String> = guard.keys().cloned().collect();
    keys.sort();
    let mut to_delete: Option<String> = None;

    egui::ScrollArea::vertical()
        .max_height(260.0)
        .show(ui, |ui| {
            for key in keys {
                if let Some(ev) = guard.get_mut(&key) {
                    ui.horizontal(|ui| {
                        ui.label(&key);
                        match &mut ev.value {
                            EnvVarType::Float(v) => {
                                ui.add(egui::DragValue::new(v).speed(0.1));
                            }
                            EnvVarType::Int(v) => {
                                ui.add(egui::DragValue::new(v));
                            }
                            EnvVarType::Bool(v) => {
                                ui.checkbox(v, "");
                            }
                            EnvVarType::String(s) => {
                                ui.add(egui::TextEdit::singleline(s).desired_width(120.0));
                            }
                        }
                        if ui.button("Delete").clicked() {
                            to_delete = Some(key);
                        }
                    });
                }
            }
        });

    if let Some(k) = to_delete {
        guard.remove(&k);
    }
}
