use eframe::egui::{self, Color32, RichText};

use super::PcanProFdApp;

pub fn render_workspace(app: &PcanProFdApp, ctx: &egui::Context, is_running: bool) {
    egui::CentralPanel::default().show(ctx, |ui| {
        render_error_banner(app, ui);

        ui.group(|ui| {
            ui.set_min_size(ui.available_size());
            ui.vertical_centered(|ui| {
                ui.add_space(90.0);
                ui.heading("Analysis Workspace");
                ui.add_space(8.0);
                ui.label(
                    RichText::new("CAN Trace table (CAN 1 & CAN 2) will be docked here.")
                        .color(Color32::GRAY),
                );
                ui.add_space(16.0);
                if is_running {
                    ui.label(
                        RichText::new("Capturing frames from PCAN-USB Pro FD...")
                            .color(Color32::LIGHT_GREEN),
                    );
                } else {
                    ui.label("Select active channels above and click '⚡ Start' to begin.");
                }
            });
        });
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
            ui.add_space(8.0);
        }
    }
}
