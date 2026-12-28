use eframe::egui;

use crate::cdd::uds_test::{parse_hex_payload, uds_service_name};
use crate::state::ChannelDiagnosticsState;
use crate::ui::theme::AppColors;

pub(super) fn render(diag: &mut ChannelDiagnosticsState, ui: &mut egui::Ui) {
    let Some(edit_id) = diag.test_suite_seq_editor_step_id else {
        return;
    };
    let mut close_editor = false;

    if let Some(step) = diag.test_queue.iter_mut().find(|s| s.id == edit_id) {
        ui.add_space(6.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "Custom Sequence for: {} ({})",
                    step.service_name,
                    step.target_label()
                ))
                .strong(),
            );
            if ui.small_button("+ Step").clicked() {
                step.custom_sequence.push(String::new());
            }
            ui.separator();
            ui.label(
                egui::RichText::new("Auto Template:")
                    .size(11.0)
                    .color(AppColors::TEXT_MUTED),
            );
            ui.add(
                egui::TextEdit::singleline(&mut diag.test_suite_fill_auto_template)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(170.0)
                    .hint_text("e.g. 10 03; 27 01"),
            );
            if ui
                .small_button("Fill Auto")
                .on_hover_text(
                    "Populate sequence from the customizable Auto Template (';'-separated PDUs)",
                )
                .clicked()
            {
                let parsed: Vec<String> = diag
                    .test_suite_fill_auto_template
                    .split([';', '\n'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                if !parsed.is_empty() {
                    step.custom_sequence = parsed;
                }
            }
            if !step.custom_sequence.is_empty() && ui.small_button("Clear").clicked() {
                step.custom_sequence.clear();
            }
            if ui.small_button("Close").clicked() {
                close_editor = true;
            }
        });

        if step.custom_sequence.is_empty() {
            ui.label(
                egui::RichText::new(
                    "No custom steps — click '+ Step', 'Fill Auto', or '→Seq' on a CDD service.",
                )
                .size(11.0)
                .color(AppColors::TEXT_MUTED),
            );
        } else {
            let mut remove_idx: Option<usize> = None;
            let mut swap_pair: Option<(usize, usize)> = None;
            let seq_len = step.custom_sequence.len();

            egui::ScrollArea::vertical()
                .id_salt(("custom_seq_scroll", edit_id))
                .max_height(130.0)
                .show(ui, |ui| {
                    for (idx, pdu_hex) in step.custom_sequence.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("{}.", idx + 1));
                            let parsed = parse_hex_payload(pdu_hex);
                            let svc_label = parsed
                                .first()
                                .map(|&sid| uds_service_name(sid))
                                .unwrap_or("Empty");
                            ui.add_sized(
                                [150.0, 18.0],
                                egui::Label::new(
                                    egui::RichText::new(svc_label)
                                        .size(11.0)
                                        .color(AppColors::TEXT_MUTED),
                                )
                                .truncate(),
                            );
                            ui.add(
                                egui::TextEdit::singleline(pdu_hex)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(240.0)
                                    .hint_text("e.g. 10 03"),
                            );
                            if ui
                                .add_enabled(idx > 0, egui::Button::new("Up").small())
                                .clicked()
                            {
                                swap_pair = Some((idx, idx - 1));
                            }
                            if ui
                                .add_enabled(idx + 1 < seq_len, egui::Button::new("Down").small())
                                .clicked()
                            {
                                swap_pair = Some((idx, idx + 1));
                            }
                            if ui
                                .small_button(egui::RichText::new("X").color(AppColors::STOP_CORAL))
                                .clicked()
                            {
                                remove_idx = Some(idx);
                            }
                        });
                    }
                });

            if let Some((a, b)) = swap_pair {
                step.custom_sequence.swap(a, b);
            }
            if let Some(idx) = remove_idx {
                step.custom_sequence.remove(idx);
            }
        }
    } else {
        close_editor = true;
    }

    if close_editor {
        diag.test_suite_seq_editor_step_id = None;
    }
}
