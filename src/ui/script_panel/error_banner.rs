use std::sync::Arc;

use eframe::egui::{self, Color32, RichText};

use crate::script_engine::{ScriptController, ScriptStatus};
use crate::ui::theme::AppColors;

/// Renders the dismissible diagnostics card for the active script tab below the
/// editor. Returns the 1-based line the user asked to jump to.
pub(super) fn render_error_banner(
    script: &mut ScriptController,
    dark_mode: bool,
    ctx: &egui::Context,
) -> Option<usize> {
    let active = script.active_script()?;
    let state = Arc::clone(&active.state);
    let error = match state.lock().ok().map(|current| current.clone()) {
        Some(ScriptStatus::Failed(error)) => error,
        _ => return None,
    };

    let accent = AppColors::stop_coral(dark_mode);
    let fill = if dark_mode {
        Color32::from_rgb(48, 27, 29)
    } else {
        Color32::from_rgb(253, 236, 234)
    };

    let mut jump_line = None;
    let mut dismissed = false;

    egui::TopBottomPanel::bottom("script_error_banner")
        .frame(
            egui::Frame::new()
                .fill(fill)
                .stroke(egui::Stroke::new(1.0_f32, accent))
                .inner_margin(egui::Margin::symmetric(10, 8)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("⚠").strong().color(accent));
                ui.label(RichText::new(&error.exc_type).strong().color(accent));
                if let Some(line) = error.line {
                    let label = match error.column {
                        Some(column) => format!("Line {line}, Col {column}"),
                        None => format!("Line {line}"),
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(label).monospace().color(accent))
                                .frame(false),
                        )
                        .on_hover_text("Jump to the failing line")
                        .clicked()
                    {
                        jump_line = Some(line);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("✖")
                        .on_hover_text("Dismiss error")
                        .clicked()
                    {
                        dismissed = true;
                    }
                    if ui
                        .small_button("📋 Copy")
                        .on_hover_text("Copy traceback")
                        .clicked()
                    {
                        ui.ctx().copy_text(error.traceback.clone());
                    }
                });
            });
            ui.add_space(2.0);
            ui.label(RichText::new(&error.message).color(AppColors::text_primary(dark_mode)));
            egui::ScrollArea::vertical()
                .id_salt("script_error_traceback")
                .max_height(130.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(error.traceback.trim_end())
                                .monospace()
                                .size(11.0),
                        )
                        .selectable(true),
                    );
                });
        });

    if dismissed {
        if let Ok(mut current) = state.lock() {
            *current = ScriptStatus::Idle;
        }
        return None;
    }

    jump_line
}
