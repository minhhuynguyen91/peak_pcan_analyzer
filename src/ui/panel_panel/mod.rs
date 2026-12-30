pub mod inspector;
pub mod widgets;

use crate::dbc::DbcDatabase;
use crate::panel::{ChannelId, DataBinding, WidgetKind};
use crate::ui::theme;
use eframe::egui;
use std::sync::atomic::Ordering;
use std::time::Duration;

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

            egui::CentralPanel::default().show(popup_ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Panel Designer");
                    ui.separator();
                    if ui.button("Design Mode").clicked() {
                        app.panel_design_mode = true;
                    }
                    if ui.button("Run Mode").clicked() {
                        app.panel_design_mode = false;
                    }
                    ui.separator();
                    ui.label("Grid:");
                    let mut grid = app.panel.grid_size;
                    ui.add(egui::DragValue::new(&mut grid).range(4.0..=64.0));
                    app.panel.grid_size = grid;
                    if ui.button("+ New Panel").clicked() {}
                });
                ui.separator();

                let available_size = ui.available_size();
                let (canvas_rect, canvas_response) =
                    ui.allocate_exact_size(available_size, egui::Sense::click_and_drag());
                app.panel.canvas_size = [canvas_rect.width(), canvas_rect.height()];
                let painter = ui.painter_at(canvas_rect);

                let design_mode = app.panel_design_mode;
                let grid_size = app.panel.grid_size;
                let canvas_size = app.panel.canvas_size;
                let selected_widget_id = app.panel_selected_widget;

                // background grid in design mode
                if design_mode {
                    painter.rect_filled(canvas_rect, 0.0, egui::Color32::from_gray(40));
                    let mut x = canvas_rect.left();
                    while x <= canvas_rect.right() {
                        let mut y = canvas_rect.top();
                        while y <= canvas_rect.bottom() {
                            painter.circle_filled(egui::Pos2::new(x, y), 1.0, egui::Color32::from_gray(90));
                            y += grid_size;
                        }
                        x += grid_size;
                    }
                }

                let mut pending_writes: Vec<(DataBinding, f64)> = Vec::new();
                let mut clicked_widget_id: Option<u64> = None;

                // sort: GroupBox first (background layer), everything else on top
                let mut order: Vec<usize> = (0..app.panel.widgets.len()).collect();
                order.sort_by_key(|&i| {
                    if matches!(app.panel.widgets[i].kind, WidgetKind::GroupBox { .. }) {
                        0
                    } else {
                        1
                    }
                });

                for &idx in &order {
                    let w = &mut app.panel.widgets[idx];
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
                            ui.id().with(("panel_w", w.id)),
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
                            w.pos[0] = w.pos[0].clamp(0.0, canvas_size[0] - w.size[0]);
                            w.pos[1] = w.pos[1].clamp(0.0, canvas_size[1] - w.size[1]);
                        }
                        if selected_widget_id == Some(w.id) {
                            painter.rect_stroke(
                                widget_rect,
                                0.0,
                                egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(0, 122, 255)),
                                egui::StrokeKind::Outside,
                            );
                            let handle = egui::Rect::from_min_size(
                                widget_rect.right_bottom() - egui::vec2(8.0, 8.0),
                                egui::vec2(8.0, 8.0),
                            );
                            painter.rect_filled(handle, 0.0, egui::Color32::from_rgb(0, 122, 255));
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
                    && (popup_ctx.input(|i| i.key_pressed(egui::Key::Delete)
                        || i.key_pressed(egui::Key::Backspace)))
                {
                    if !popup_ctx.wants_keyboard_input() {
                        if let Some(sid) = app.panel_selected_widget {
                            app.panel.widgets.retain(|w| w.id != sid);
                            app.panel_selected_widget = None;
                        }
                    }
                }

                let dbc_can1 = stats.dbc_can1.lock().unwrap();
                let dbc_can2 = stats.dbc_can2.lock().unwrap();
                let dbc_databases: [(ChannelId, &DbcDatabase); 2] = [
                    (ChannelId(1), &*dbc_can1),
                    (ChannelId(2), &*dbc_can2),
                ];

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
