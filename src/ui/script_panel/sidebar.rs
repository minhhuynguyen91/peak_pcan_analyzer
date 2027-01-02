use std::sync::atomic::Ordering;

use eframe::egui::{self, RichText};

use crate::script_engine::{ScriptController, ScriptStatus};
use crate::ui::theme::AppColors;

pub(super) fn render_script_list(
    script: &mut ScriptController,
    dark_mode: bool,
    hw_running: bool,
    is_simulation: bool,
    ctx: &egui::Context,
) {
    egui::SidePanel::left("script_list_panel")
        .resizable(true)
        .default_width(190.0)
        .min_width(140.0)
        .show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Loaded Scripts").strong());
                ui.label(
                    RichText::new(format!("({})", script.scripts.len()))
                        .small()
                        .color(AppColors::text_muted(dark_mode)),
                );
            });
            ui.separator();

            let mut to_remove: Option<usize> = None;
            let can_remove = script.scripts.len() > 1;

            egui::ScrollArea::vertical()
                .id_salt("script_list_scroll")
                .show(ui, |ui| {
                    for idx in 0..script.scripts.len() {
                        let is_selected = script.active_idx == idx;
                        let is_running = script.scripts[idx].is_running.load(Ordering::Relaxed);
                        let name = script.scripts[idx].name.clone();
                        let enabled = script.scripts[idx].enabled.load(Ordering::Relaxed);
                        let status = script.scripts[idx].status();

                        ui.horizontal(|ui| {
                            render_status_badge(ui, &status, is_running, dark_mode);
                            let mut en = enabled;
                            let disabled_tip = if is_simulation {
                                "Scripts are not available in simulation yet"
                            } else {
                                "Stop measurement before changing script enable state"
                            };
                            let cb = ui
                                .add_enabled(
                                    !hw_running && !is_simulation,
                                    egui::Checkbox::new(&mut en, ""),
                                )
                                .on_disabled_hover_text(disabled_tip);
                            if cb.changed() && !is_simulation {
                                script.scripts[idx].enabled.store(en, Ordering::Relaxed);
                            }
                            let resp = ui.selectable_label(is_selected, &name);
                            if resp.clicked() {
                                script.active_idx = idx;
                            }
                            if can_remove
                                && ui.small_button("✖").on_hover_text("Close script").clicked()
                            {
                                to_remove = Some(idx);
                            }
                        });
                    }
                });

            if let Some(idx) = to_remove {
                script.remove_script(idx);
            }
        });
}

/// Tab header status badge: green dot when running, red warning when the tab
/// failed (e.g. inside a `@bus.on_message` callback), neutral otherwise.
fn render_status_badge(
    ui: &mut egui::Ui,
    status: &ScriptStatus,
    is_running: bool,
    dark_mode: bool,
) {
    match status {
        ScriptStatus::Failed(error) => {
            let mut hover = error.summary();
            let location = error.location_label();
            if !location.is_empty() {
                hover.push_str(&format!("\n{location}"));
            }
            ui.label(
                RichText::new("⚠ Error")
                    .small()
                    .strong()
                    .color(AppColors::stop_coral(dark_mode)),
            )
            .on_hover_text(hover);
        }
        ScriptStatus::Running => {
            ui.label(RichText::new("●").color(AppColors::pass_green(dark_mode)))
                .on_hover_text("Running");
        }
        _ if is_running => {
            ui.label(RichText::new("●").color(AppColors::pass_green(dark_mode)))
                .on_hover_text("Running");
        }
        _ => {
            ui.label(
                RichText::new("Stopped")
                    .small()
                    .color(AppColors::text_muted(dark_mode)),
            );
        }
    }
}
