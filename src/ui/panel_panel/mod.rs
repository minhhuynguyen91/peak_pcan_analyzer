pub mod inspector;
pub mod widgets;

use crate::panel::{DataBinding, PanelDefinition, PanelWidget, WidgetKind};
use crate::ui::panel_panel::inspector::render_inspector;
use crate::ui::panel_panel::widgets::render_widget;
use crate::ui::theme::AppColors;
use eframe::egui;
use egui::{Color32, Rect, Vec2};
use std::sync::atomic::Ordering;

pub fn render_panel_window(
    app: &mut crate::ui::PcanProFdApp,
    ctx: &egui::Context,
    _dark_mode: bool,
) {
    let show = {
        app.trace_ui.lock().unwrap().show_panel_window
    };
    if !show {
        return;
    }

    let mut show_panel = show;
    let mut edit_mode = true;
    let _ = &mut edit_mode;

    egui::Window::new("Panel Designer")
        .open(&mut show_panel)
        .default_size([1100.0, 700.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Panel Designer");
                ui.separator();
                if ui.button(if edit_mode { "Run Mode" } else { "Design Mode" }).clicked() {
                    edit_mode = !edit_mode;
                }
                ui.label("Grid:");
                ui.add(egui::DragValue::new(&mut 16.0_f32).range(4.0..=64.0));
                if ui.button("+ New Panel").clicked() {
                    // no-op placeholder; panel storage lives in app state (future work)
                }
            });
            ui.separator();
            // Canvas placeholder
            let canvas_size = ui.available_size();
            let (canvas_rect, _response) = ui.allocate_exact_size(canvas_size, egui::Sense::click_and_drag());
            let painter = ui.painter();
            // subtle grid dots
            let grid = 16.0_f32;
            let mut x = canvas_rect.left();
            while x <= canvas_rect.right() {
                let mut y = canvas_rect.top();
                while y <= canvas_rect.bottom() {
                    painter.circle_filled(egui::Pos2::new(x, y), 1.0, Color32::from_gray(60));
                    y += grid;
                }
                x += grid;
            }
            ui.label("Canvas ready. Drag widgets from palette (coming soon).");
        });

    let mut guard = app.trace_ui.lock().unwrap();
    guard.show_panel_window = show_panel;
}
