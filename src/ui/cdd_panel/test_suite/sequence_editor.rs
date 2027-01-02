use eframe::egui;

use crate::cdd::uds_test::{parse_hex_payload, uds_service_name};
use crate::state::{ChannelDiagnosticsState, SecurityProviderType};
use crate::ui::theme::AppColors;

fn normalized_seed_level(level: u32) -> u8 {
    let byte = level as u8;
    if byte % 2 == 1 {
        byte
    } else {
        byte.saturating_sub(1).max(1)
    }
}

fn sync_security_into_template(template: &str, security_level: u8) -> String {
    let target = format!("27 {security_level:02X}");
    let mut parts: Vec<String> = template
        .split([';', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();

    let mut replaced = false;
    for part in &mut parts {
        let parsed = parse_hex_payload(part);
        if parsed.first() == Some(&0x27) && parsed.get(1).is_some_and(|sub| sub % 2 == 1) {
            *part = target.clone();
            replaced = true;
        }
    }
    if !replaced {
        parts.push(target);
    }
    parts.join("; ")
}

pub(super) fn render(diag: &mut ChannelDiagnosticsState, ui: &mut egui::Ui) {
    let Some(edit_id) = diag.test_suite_seq_editor_step_id else {
        return;
    };
    let mut close_editor = false;
    let mut apply_to_all: Option<Vec<String>> = None;

    let sec_level = normalized_seed_level(diag.security_level);
    let provider_label = match diag.security_provider_type {
        SecurityProviderType::VectorDll => diag
            .seed_key_dll_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| format!("DLL: {} (0x27 {sec_level:02X})", n.to_string_lossy()))
            .unwrap_or_else(|| format!("DLL: not selected (0x27 {sec_level:02X})")),
        SecurityProviderType::PythonScript => format!("Python SeedKey (0x27 {sec_level:02X})"),
    };
    let provider_ready = match diag.security_provider_type {
        SecurityProviderType::VectorDll => diag.seed_key_dll_path.is_some(),
        SecurityProviderType::PythonScript => true,
    };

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
            if ui
                .small_button(format!("+ 0x27 {sec_level:02X} (Security)"))
                .on_hover_text(
                    "Import Security Unlock (0x27) using the configured CDD Security Access provider & level, and sync Auto Template",
                )
                .clicked()
            {
                step.custom_sequence.push(format!("27 {sec_level:02X}"));
                diag.test_suite_fill_auto_template =
                    sync_security_into_template(&diag.test_suite_fill_auto_template, sec_level);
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
            if !step.custom_sequence.is_empty() {
                if ui
                    .small_button("Apply to All")
                    .on_hover_text("Copy this custom sequence to all enabled test steps")
                    .clicked()
                {
                    apply_to_all = Some(step.custom_sequence.clone());
                }
                if ui.small_button("Clear").clicked() {
                    step.custom_sequence.clear();
                }
            }
            if ui.small_button("Close").clicked() {
                close_editor = true;
            }
        });

        ui.label(
            egui::RichText::new(format!("Security Unlock: {provider_label}"))
                .size(11.0)
                .color(if provider_ready {
                    AppColors::PASS_GREEN
                } else {
                    AppColors::STOP_CORAL
                }),
        );

        if step.custom_sequence.is_empty() {
            ui.label(
                egui::RichText::new(
                    "No custom steps — click '+ Step', '+ 0x27 (Security)', 'Fill Auto', or '→Seq' on a CDD service.",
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
                            let svc_label = match parsed.first().copied() {
                                Some(0x27) if parsed.get(1).is_some_and(|sub| sub % 2 == 1) => {
                                    match diag.security_provider_type {
                                        SecurityProviderType::VectorDll => {
                                            "SecurityAccess (DLL)".to_string()
                                        }
                                        SecurityProviderType::PythonScript => {
                                            "SecurityAccess (Python)".to_string()
                                        }
                                    }
                                }
                                Some(sid) => uds_service_name(sid).to_string(),
                                None => "Empty".to_string(),
                            };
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

    if let Some(seq) = apply_to_all {
        for s in &mut diag.test_queue {
            if s.enabled {
                s.custom_sequence = seq.clone();
            }
        }
    }

    if close_editor {
        diag.test_suite_seq_editor_step_id = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_security_into_template_replaces_or_appends_seed_level() {
        assert_eq!(
            sync_security_into_template("10 03; 27 01", 0x03),
            "10 03; 27 03"
        );
        assert_eq!(sync_security_into_template("10 03", 0x05), "10 03; 27 05");
        assert_eq!(sync_security_into_template("", 0x01), "27 01");
    }
}
