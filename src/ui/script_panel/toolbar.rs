use std::fs;

use eframe::egui::{self, Color32, RichText};

use crate::script_engine::ScriptController;
use crate::ui::theme::AppColors;

pub(super) fn render_toolbar(
    script: &mut ScriptController,
    hw_running: bool,
    script_running: bool,
    trigger_start: &mut bool,
    trigger_stop: &mut bool,
    ctx: &egui::Context,
) {
    egui::TopBottomPanel::top("script_toolbar").show(ctx, |ui| {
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
                *trigger_start = true;
            }

            if ui
                .add_enabled(script_running, egui::Button::new("⏹ Stop Script"))
                .clicked()
            {
                *trigger_stop = true;
            }

            ui.separator();

            if ui.button("📂 Load .python").clicked() {
                load_script_with_dialog(&mut script.code);
            }

            if ui.button("💾 Save .python").clicked() {
                save_script_with_dialog(&script.code);
            }
        });

        if let Ok(status) = script.last_status.lock() {
            ui.label(RichText::new(format!("Status: {status}")).color(AppColors::DBC_NAME));
        }
        ui.add_space(4.0);
    });
}

fn load_script_with_dialog(code: &mut String) {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("Python CAN Script", &["py"])
        .pick_file()
    else {
        return;
    };

    if let Ok(text) = fs::read_to_string(path) {
        *code = text;
    }
}

fn save_script_with_dialog(code: &str) {
    let Some(path) = rfd::FileDialog::new()
        .set_file_name("gateway_test.rhai")
        .add_filter("Python CAN Script", &["py"])
        .save_file()
    else {
        return;
    };

    let _ = fs::write(path, code);
}
