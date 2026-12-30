pub mod inspector;
pub mod widgets;

use crate::ui::theme;
use eframe::egui;

pub fn render_panel_window(app: &mut crate::ui::PcanProFdApp, ctx: &egui::Context, dark_mode: bool) {
    let show = app.trace_ui.lock().unwrap().show_panel_window;
    if !show {
        return;
    }

    let trace_ui = app.trace_ui.clone();
    let stats = app.stats.clone();

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("panel_designer_window"),
        egui::ViewportBuilder::default()
            .with_title("Panel Designer")
            .with_inner_size([1100.0, 700.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if stats.is_running.load(std::sync::atomic::Ordering::Relaxed) {
                popup_ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                trace_ui.lock().unwrap().show_panel_window = false;
            }

            egui::CentralPanel::default().show(popup_ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Panel Designer");
                    ui.separator();
                    if ui.button("Design Mode").clicked() {
                        // toggle handled via state (placeholder)
                    }
                    if ui.button("Run Mode").clicked() {
                        // toggle handled via state (placeholder)
                    }
                    ui.label("Grid:");
                    ui.add(egui::DragValue::new(&mut 16.0_f32).range(4.0..=64.0));
                    if ui.button("+ New Panel").clicked() {
                        // placeholder
                    }
                });
                ui.separator();
                let canvas_size = ui.available_size();
                let (canvas_rect, _response) =
                    ui.allocate_exact_size(canvas_size, egui::Sense::click_and_drag());
                let painter = ui.painter();
                let grid = 16.0_f32;
                let mut x = canvas_rect.left();
                while x <= canvas_rect.right() {
                    let mut y = canvas_rect.top();
                    while y <= canvas_rect.bottom() {
                        painter.circle_filled(egui::Pos2::new(x, y), 1.0, egui::Color32::from_gray(60));
                        y += grid;
                    }
                    x += grid;
                }
                ui.label("Canvas ready.");
            });
        },
    );
}
