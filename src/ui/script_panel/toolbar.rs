use std::fs;

use eframe::egui::{self, Color32, RichText};

use crate::script_engine::ScriptController;
use crate::ui::theme::AppColors;

pub(super) fn render_toolbar(
    script: &mut ScriptController,
    hw_running: bool,
    active_running: bool,
    trigger_start: &mut bool,
    trigger_stop: &mut bool,
    ctx: &egui::Context,
) {
    egui::TopBottomPanel::top("script_toolbar").show(ctx, |ui| {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let can_run = hw_running && !active_running;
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
                .add_enabled(active_running, egui::Button::new("⏹ Stop Script"))
                .clicked()
            {
                *trigger_stop = true;
            }

            ui.separator();

            if ui.button("➕ New").clicked() {
                script.add_new_script();
            }

            if ui.button("📂 Load .py").clicked() {
                load_scripts_with_dialog(script);
            }

            if ui.button("💾 Save .py").clicked() {
                save_active_script_with_dialog(script);
            }
        });

        if let Some(active) = script.active_script() {
            if let Ok(status) = active.last_status.lock() {
                ui.label(
                    RichText::new(format!("[{}] Status: {status}", active.name))
                        .color(AppColors::DBC_NAME),
                );
            }
        }
        ui.add_space(4.0);
    });
}

fn load_scripts_with_dialog(script: &mut ScriptController) {
    let Some(paths) = rfd::FileDialog::new()
        .add_filter("Python CAN Script", &["py"])
        .pick_files()
    else {
        return;
    };

    script.load_from_paths(paths);
}

fn save_active_script_with_dialog(script: &mut ScriptController) {
    let Some(active) = script.active_script_mut() else {
        return;
    };

    let Some(path) = rfd::FileDialog::new()
        .set_file_name(&active.name)
        .add_filter("Python CAN Script", &["py"])
        .save_file()
    else {
        return;
    };

    if fs::write(&path, &active.code).is_ok() {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            active.name = name.to_string();
        }
        active.path = Some(path);
    }
}
