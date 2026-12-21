use eframe::egui::{self, Color32, RichText};

use super::PcanProFdApp;

pub fn render_workspace(app: &mut PcanProFdApp, ctx: &egui::Context) {
    egui::CentralPanel::default().show(ctx, |ui| {
        render_error_banner(app, ui);
        super::trace::render_trace_with_filter(app, ui);
    });
}

fn render_error_banner(app: &PcanProFdApp, ui: &mut egui::Ui) {
    if let Ok(err_guard) = app.stats.last_error.lock() {
        if let Some(err_msg) = err_guard.as_ref() {
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(90, 25, 25))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("⚠ Hardware Error: {err_msg}"))
                            .color(Color32::WHITE)
                            .strong(),
                    );
                });
            ui.add_space(6.0);
        }
    }

    if let Ok(ui_guard) = app.trace_ui.lock() {
        if let Some(dbc_err) = &ui_guard.dbc_error {
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(90, 60, 20))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("⚠ DBC Load Error: {dbc_err}"))
                            .color(Color32::WHITE)
                            .strong(),
                    );
                });
            ui.add_space(6.0);
        }
    }
}
