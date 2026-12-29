use std::sync::atomic::Ordering;

use eframe::egui::{self, RichText};

use crate::script_engine::ScriptController;
use crate::ui::theme::AppColors;

pub(super) fn render_script_list(script: &mut ScriptController, dark_mode: bool, hw_running: bool, ctx: &egui::Context) {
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

                        ui.horizontal(|ui| {
                            if is_running {
                                ui.label(RichText::new("▶").color(AppColors::pass_green(dark_mode)));
                            }
                            let mut en = enabled;
                            let cb = ui.add_enabled(!hw_running, egui::Checkbox::new(&mut en, ""));
                            if cb.changed() {
                                script.scripts[idx].enabled.store(en, Ordering::Relaxed);
                            }
                            let resp = ui.selectable_label(is_selected, &name);
                            if resp.clicked() {
                                script.active_idx = idx;
                            }
                            if can_remove
                                && ui
                                    .small_button("✖")
                                    .on_hover_text("Close script")
                                    .clicked()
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
