use std::fs;
use std::sync::atomic::Ordering;

use eframe::egui::{self, Color32, RichText};

use super::theme::{self, AppColors};
use super::PcanProFdApp;

pub fn render_script_window(app: &mut PcanProFdApp, ctx: &egui::Context) {
    if !app.script.show_window {
        return;
    }

    let hw_running = app.stats.is_running.load(Ordering::Relaxed);
    let script_running = app.script.is_running.load(Ordering::Relaxed);
    let dark_mode = app.dark_mode;

    let mut open = app.script.show_window;
    let mut trigger_start = false;
    let mut trigger_stop = false;

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_script_sequencer"),
        egui::ViewportBuilder::default()
            .with_title("Test Script Sequencer (CAPL-Style Automation)")
            .with_inner_size([640.0, 480.0]),

        |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if script_running {
                popup_ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                open = false;
            }

            egui::TopBottomPanel::top("script_toolbar").show(popup_ctx, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let can_run = hw_running && !script_running;
                    let run_btn = egui::Button::new(
                        RichText::new("▶ Run Script")
                            .strong()
                            .color(if can_run { Color32::WHITE } else { Color32::GRAY }),
                    )
                    .fill(if can_run {
                        AppColors::START_GREEN
                    } else {
                        Color32::from_rgb(45, 55, 48)
                    });

                    if ui
                        .add_enabled(can_run, run_btn)
                        .on_hover_text("Start hardware measurement first")
                        .clicked()
                    {
                        trigger_start = true;
                    }

                    if ui
                        .add_enabled(script_running, egui::Button::new("⏹ Stop Script"))
                        .clicked()
                    {
                        trigger_stop = true;
                    }

                    ui.separator();

                    if ui.button("📂 Load .python").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Python CAN Script", &["py"])
                            .pick_file()
                        {
                            if let Ok(text) = fs::read_to_string(path) {
                                app.script.code = text;
                            }
                        }
                    }

                    if ui.button("💾 Save .python").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_file_name("gateway_test.rhai")
                            .add_filter("Python CAN Script", &["py"])
                            .save_file()
                        {
                            let _ = fs::write(path, &app.script.code);
                        }
                    }
                });

                if let Ok(status) = app.script.last_status.lock() {
                    ui.label(RichText::new(format!("Status: {status}")).color(AppColors::DBC_NAME));
                }
                ui.add_space(4.0);
            });

            egui::CentralPanel::default().show(popup_ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_sized(
                        ui.available_size(),
                        egui::TextEdit::multiline(&mut app.script.code)
                            .font(egui::TextStyle::Monospace)
                            .code_editor(),
                    );
                });
            });
        },
    );

    app.script.show_window = open;
    if trigger_start {
        app.script.start(app.cmd_tx.clone());
    }
    if trigger_stop {
        app.script.stop();
    }
}
