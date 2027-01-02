use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use tokio::sync::mpsc;

use super::{FaultPanelUiState, FaultStore, FaultTargetOption, PreviewPayload};
use crate::state::{SharedStats, WorkerCommand};
use crate::ui::simulation::SimulationGeneratorHandle;
use crate::ui::theme::AppColors;

enum RuleAction {
    TriggerNow,
    Duplicate,
    Delete,
}

const AMBER: Color32 = Color32::from_rgb(255, 183, 77);

#[allow(clippy::too_many_arguments)]
pub(super) fn render_rules_table(
    ui: &mut egui::Ui,
    ui_state: &mut FaultPanelUiState,
    targets: &[FaultTargetOption],
    store: &mut FaultStore,
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    stats: &SharedStats,
    is_simulation: bool,
    controls_locked: bool,
    sim_gen: Option<&SimulationGeneratorHandle>,
    dark_mode: bool,
) {
    let FaultPanelUiState { selected_rule, .. } = ui_state;
    let muted = AppColors::text_muted(dark_mode);

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("ACTIVE RULES").strong().color(muted));
        ui.label(
            RichText::new(format!("({})", store.rules.len()))
                .small()
                .color(muted),
        );
    });
    ui.add_space(4.0);

    if store.rules.is_empty() {
        ui.label(
            RichText::new(
                "No fault rules configured yet. Pick a TX Generator frame on the left, choose a fault type, then Add Rule.",
            )
            .small()
            .color(muted),
        );
        return;
    }

    let mut actions: Vec<(u64, RuleAction)> = Vec::new();
    let mut click_selected: Option<u64> = None;

    TableBuilder::new(ui)
        .id_salt("fault_rules_table")
        .striped(true)
        .sense(egui::Sense::click())
        .column(Column::exact(64.0)) // Arm
        .column(Column::exact(118.0)) // Target
        .column(Column::remainder().at_least(140.0)) // Fault
        .column(Column::exact(92.0)) // Mode / Remaining
        .column(Column::exact(44.0)) // Hits
        .column(Column::exact(82.0)) // Actions
        .header(22.0, |mut header| {
            header.col(|ui| {
                ui.strong("Arm");
            });
            header.col(|ui| {
                ui.strong("Target");
            });
            header.col(|ui| {
                ui.strong("Fault");
            });
            header.col(|ui| {
                ui.strong("Mode");
            });
            header.col(|ui| {
                ui.strong("Hits");
            });
            header.col(|ui| {
                ui.strong("Actions");
            });
        })
        .body(|body| {
            body.rows(26.0, store.rules.len(), |mut row| {
                let idx = row.index();
                let rule_id = store.rules[idx].id;
                row.set_selected(*selected_rule == Some(rule_id));
                let rule = &mut store.rules[idx];

                // 0. Arm toggle (green/amber switch)
                row.col(|ui| {
                    let armed = rule.enabled;
                    let label = if armed {
                        RichText::new("ARMED").small().strong().color(AMBER)
                    } else {
                        RichText::new("off").small().color(muted)
                    };
                    if ui
                        .add_enabled(!controls_locked, egui::Button::new(label).selected(armed))
                        .on_hover_text("Arm / disarm this fault rule")
                        .on_disabled_hover_text("Start simulation measurement to arm faults")
                        .clicked()
                        && !controls_locked
                    {
                        if !armed {
                            rule.arm();
                        } else {
                            rule.disarm();
                        }
                    }
                });

                // 1. Target
                row.col(|ui| {
                    ui.label(
                        RichText::new(rule.target_label())
                            .monospace()
                            .color(AppColors::text_primary(dark_mode)),
                    )
                    .on_hover_text(format!(
                        "{} · {}",
                        rule.name,
                        rule.kind.describe()
                    ));
                });

                // 2. Fault description
                row.col(|ui| {
                    ui.label(
                        RichText::new(rule.kind.describe())
                            .small()
                            .color(AppColors::text_primary(dark_mode)),
                    )
                    .on_hover_text(rule.name.clone());
                });

                // 3. Mode / remaining budget
                row.col(|ui| {
                    let label = RichText::new(rule.duration_label()).small().monospace();
                    let label = if rule.enabled {
                        label.color(AMBER)
                    } else {
                        label.color(muted)
                    };
                    ui.label(label);
                });
                // 4. Hits
                row.col(|ui| {
                    ui.label(
                        RichText::new(rule.injected_count.to_string())
                            .monospace()
                            .color(AppColors::text_primary(dark_mode)),
                    );
                });

                // 5. Actions
                row.col(|ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!controls_locked, egui::Button::new("▶").small())
                            .on_hover_text("Trigger Now: transmit one faulted copy immediately")
                            .on_disabled_hover_text(
                                "Start simulation measurement to trigger faults",
                            )
                            .clicked()
                            && !controls_locked
                        {
                            actions.push((rule_id, RuleAction::TriggerNow));
                        }
                        if ui
                            .small_button("⧉")
                            .on_hover_text("Duplicate rule")
                            .clicked()
                        {
                            actions.push((rule_id, RuleAction::Duplicate));
                        }
                        if ui.small_button("🗑").on_hover_text("Delete rule").clicked() {
                            actions.push((rule_id, RuleAction::Delete));
                        }
                    });
                });

                if row.response().clicked() {
                    click_selected = Some(rule_id);
                }
            });
        });

    if let Some(rule_id) = click_selected {
        *selected_rule = Some(rule_id);
    }

    for (rule_id, action) in actions {
        match action {
            RuleAction::TriggerNow => super::trigger_rule_now(
                rule_id,
                targets,
                cmd_tx,
                stats,
                store,
                is_simulation,
                sim_gen,
            ),
            RuleAction::Duplicate => {
                if let Some(cloned) = store.find(rule_id).cloned() {
                    let new_id = store.allocate_id();
                    let mut duplicated = cloned;
                    duplicated.id = new_id;
                    duplicated.name = format!("{} copy", duplicated.name);
                    duplicated.disarm();
                    duplicated.injected_count = 0;
                    store.rules.push(duplicated);
                    *selected_rule = Some(new_id);
                }
            }
            RuleAction::Delete => {
                store.rules.retain(|rule| rule.id != rule_id);
                if *selected_rule == Some(rule_id) {
                    *selected_rule = None;
                }
            }
        }
    }
}
/// Bottom Live Preview Strip: clean payload vs. corrupted payload side-by-side
/// with changed bytes highlighted in red.
pub(super) fn render_preview_strip(
    ui: &mut egui::Ui,
    preview: Option<&PreviewPayload>,
    dark_mode: bool,
) {
    let muted = AppColors::text_muted(dark_mode);
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("LIVE HEX DIFF PREVIEW")
                .strong()
                .small()
                .color(muted),
        );
        match preview {
            Some(preview) => {
                ui.label(
                    RichText::new(format!("[{}]", preview.action_tag))
                        .strong()
                        .small()
                        .color(AMBER),
                );
                ui.label(RichText::new(&preview.label).small().color(muted));
            }
            None => {
                ui.label(
                    RichText::new(
                        "Select a rule or fill the builder to preview the corrupted payload.",
                    )
                    .small()
                    .color(muted),
                );
            }
        }
    });
    if let Some(preview) = preview {
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Clean:")
                    .monospace()
                    .strong()
                    .color(AppColors::pass_green(dark_mode)),
            );
            if preview.clean.is_empty() {
                ui.label(RichText::new("<no payload>").monospace().color(muted));
            }
            for byte in &preview.clean {
                ui.label(
                    RichText::new(format!("{byte:02X}"))
                        .monospace()
                        .color(AppColors::text_primary(dark_mode)),
                );
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Fault:")
                    .monospace()
                    .strong()
                    .color(AppColors::stop_coral(dark_mode)),
            );
            if preview.dropped {
                ui.label(
                    RichText::new("frame suppressed (timeout simulated)")
                        .monospace()
                        .strong()
                        .color(AppColors::stop_coral(dark_mode)),
                );
            } else if preview.corrupted.is_empty() {
                ui.label(RichText::new("<frame suppressed>").monospace().color(muted));
            }
            let len = preview.clean.len().max(preview.corrupted.len());
            for index in 0..len {
                let clean = preview.clean.get(index).copied();
                let corrupted = preview.corrupted.get(index).copied();
                let changed = clean != corrupted;
                let text = corrupted
                    .map(|byte| format!("{byte:02X}"))
                    .unwrap_or_else(|| "--".to_string());
                let label = if changed {
                    RichText::new(text)
                        .monospace()
                        .strong()
                        .color(AppColors::stop_coral(dark_mode))
                } else {
                    RichText::new(text)
                        .monospace()
                        .color(AppColors::text_primary(dark_mode))
                };
                ui.label(label).on_hover_text(format!(
                    "Byte {index}: {} -> {}",
                    clean
                        .map(|byte| format!("0x{byte:02X}"))
                        .unwrap_or_else(|| "--".to_string()),
                    corrupted
                        .map(|byte| format!("0x{byte:02X}"))
                        .unwrap_or_else(|| "--".to_string())
                ));
            }
        });
    }
    ui.add_space(6.0);
}
