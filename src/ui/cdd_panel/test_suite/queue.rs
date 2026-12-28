use std::collections::HashMap;

use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::cdd::uds_test::{
    nrc_description, possible_nrcs_for_sid, TestStepStatus, UdsTestResult, UdsTestStep,
};
use crate::state::ChannelDiagnosticsState;
use crate::ui::theme::AppColors;

pub(super) enum RowAction {
    SetEnabled(usize, bool),
    SetPayload(usize, String),
    SetExpectation(usize, bool, Option<u8>),
    Remove(usize),
    Move(usize, isize),
    Select(usize),
}

pub(super) fn apply_row_actions(
    queue: Vec<UdsTestStep>,
    actions: &[RowAction],
) -> (Vec<UdsTestStep>, Option<usize>) {
    let mut cells: Vec<Option<UdsTestStep>> = queue.into_iter().map(Some).collect();
    let mut selected = None;

    for action in actions {
        match action {
            RowAction::SetEnabled(index, enabled) => {
                if let Some(step) = cells.get_mut(*index).and_then(|slot| slot.as_mut()) {
                    step.enabled = *enabled;
                }
            }
            RowAction::SetPayload(index, payload) => {
                if let Some(step) = cells.get_mut(*index).and_then(|slot| slot.as_mut()) {
                    step.payload_hex = payload.clone();
                }
            }
            RowAction::SetExpectation(index, expected_positive, expected_nrc) => {
                if let Some(step) = cells.get_mut(*index).and_then(|slot| slot.as_mut()) {
                    step.expected_positive = *expected_positive;
                    step.expected_nrc = *expected_nrc;
                }
            }
            RowAction::Remove(index) => {
                if *index < cells.len() {
                    cells[*index] = None;
                }
            }
            RowAction::Move(index, delta) => {
                let target = (*index as isize + *delta)
                    .clamp(0, cells.len().saturating_sub(1) as isize) as usize;
                if target != *index {
                    cells.swap(*index, target);
                }
            }
            RowAction::Select(index) => selected = Some(*index),
        }
    }

    (cells.into_iter().flatten().collect(), selected)
}

pub(super) fn render(
    diag: &mut ChannelDiagnosticsState,
    ui: &mut egui::Ui,
    results: &[UdsTestResult],
    running: bool,
) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Test Queue").strong());
        ui.separator();
        if ui.button("Select All").clicked() {
            for step in &mut diag.test_queue {
                step.enabled = true;
            }
        }
        if ui.button("Clear").clicked() {
            diag.test_queue.clear();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new("Edit payload hex, reorder, then run.")
                    .size(10.0)
                    .color(AppColors::TEXT_MUTED),
            );
        });
    });

    ui.separator();

    let queue: Vec<UdsTestStep> = diag.test_queue.clone();
    let mut by_parent: HashMap<u64, Vec<&UdsTestResult>> = HashMap::new();
    for result in results {
        let key = result.step.parent_step_id.unwrap_or(result.step.id);
        by_parent.entry(key).or_default().push(result);
    }
    let current_parent_id = diag
        .test_run
        .current_step()
        .map(|step| step.parent_step_id.unwrap_or(step.id));

    let show_results_pane = !results.is_empty() || running;
    let show_seq_editor = diag
        .test_suite_seq_editor_step_id
        .is_some_and(|id| queue.iter().any(|s| s.id == id));
    let queue_max_height = match (show_results_pane, show_seq_editor) {
        (true, true) => (ui.available_height() * 0.30).max(110.0),
        (true, false) | (false, true) => (ui.available_height() * 0.42).max(140.0),
        (false, false) => ui.available_height().max(180.0),
    };

    let mut actions: Vec<RowAction> = Vec::new();
    ui.push_id("uds_test_queue_table", |ui| {
        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .max_scroll_height(queue_max_height)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(28.0))
            .column(Column::exact(28.0))
            .column(Column::initial(175.0).at_least(100.0).clip(true))
            .column(Column::exact(105.0))
            .column(Column::remainder().at_least(120.0).clip(true))
            .column(Column::exact(96.0))
            .column(Column::exact(148.0))
            .header(22.0, |mut row| {
                row.col(|ui| {
                    ui.strong("En");
                });
                row.col(|ui| {
                    ui.strong("#");
                });
                row.col(|ui| {
                    ui.strong("Service / SID-Sub");
                });
                row.col(|ui| {
                    ui.strong("Expect");
                });
                row.col(|ui| {
                    ui.strong("Request payload (hex)");
                });
                row.col(|ui| {
                    ui.strong("Status");
                });
                row.col(|ui| {
                    ui.strong("Move / Remove");
                });
            })
            .body(|mut body| {
                for (index, step) in queue.iter().enumerate() {
                    let is_selected = diag.test_suite_selected_row == Some(index);
                    body.row(44.0, |mut row| {
                        row.set_selected(is_selected);

                        let mut enabled = step.enabled;
                        row.col(|ui| {
                            ui.checkbox(&mut enabled, "");
                            if enabled != step.enabled {
                                actions.push(RowAction::SetEnabled(index, enabled));
                            }
                        });
                        row.col(|ui| {
                            ui.label(format!("{}", index + 1));
                        });
                        row.col(|ui| {
                            ui.vertical(|ui| {
                                ui.add(egui::Label::new(&step.service_name).truncate());
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(step.target_label())
                                            .monospace()
                                            .size(10.0)
                                            .color(AppColors::TEXT_MUTED),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                        row.col(|ui| {
                            render_expect_cell(ui, step, index, &mut actions);
                        });
                        row.col(|ui| {
                            let mut payload = step.payload_hex.clone();
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut payload)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY),
                            );
                            if response.changed() {
                                actions.push(RowAction::SetPayload(index, payload));
                            }
                        });
                        row.col(|ui| {
                            render_status_cell(
                                ui,
                                by_parent.get(&step.id),
                                running && current_parent_id == Some(step.id),
                            );
                        });
                        row.col(|ui| {
                            render_actions_cell(
                                ui,
                                diag,
                                step,
                                index,
                                queue.len(),
                                is_selected,
                                &mut actions,
                            );
                        });
                    });
                }
            });
    });

    let (updated_queue, selected) = apply_row_actions(queue, &actions);
    diag.test_queue = updated_queue;
    if let Some(selected) = selected {
        diag.test_suite_selected_row =
            Some(selected.min(diag.test_queue.len().saturating_sub(1)));
    }
}

fn render_expect_cell(
    ui: &mut egui::Ui,
    step: &UdsTestStep,
    index: usize,
    actions: &mut Vec<RowAction>,
) {
    let mut exp_pos = step.expected_positive;
    let mut exp_nrc = step.expected_nrc;
    egui::ComboBox::from_id_salt(("step_expect", step.id, index))
        .width(95.0)
        .selected_text(step.expect_label())
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(
                    exp_pos,
                    format!("PR 0x{:02X}", step.sid.wrapping_add(0x40)),
                )
                .clicked()
            {
                exp_pos = true;
                exp_nrc = None;
            }
            if ui
                .selectable_label(!exp_pos && exp_nrc.is_none(), "Any NRC")
                .clicked()
            {
                exp_pos = false;
                exp_nrc = None;
            }
            for &nrc in possible_nrcs_for_sid(step.sid) {
                if ui
                    .selectable_label(
                        !exp_pos && exp_nrc == Some(nrc),
                        format!("NRC 0x{nrc:02X} ({})", nrc_description(nrc)),
                    )
                    .clicked()
                {
                    exp_pos = false;
                    exp_nrc = Some(nrc);
                }
            }
        });
    if exp_pos != step.expected_positive || exp_nrc != step.expected_nrc {
        actions.push(RowAction::SetExpectation(index, exp_pos, exp_nrc));
    }
}

fn render_status_cell(
    ui: &mut egui::Ui,
    group: Option<&Vec<&UdsTestResult>>,
    is_running_row: bool,
) {
    let (status_text, color) = if is_running_row {
        let done = group.map_or(0, Vec::len);
        let text = if done > 0 {
            format!("Running ({done})...")
        } else {
            "Running...".to_string()
        };
        (text, AppColors::PASS_GREEN)
    } else if let Some(group_results) = group {
        if group_results.len() == 1 {
            let r = group_results[0];
            let text = match &r.status {
                TestStepStatus::Pass => "PASS".to_string(),
                TestStepStatus::FailNrc(nrc, _) => format!("NRC 0x{nrc:02X}"),
                TestStepStatus::Timeout => "TIMEOUT".to_string(),
                TestStepStatus::Error(_) => "ERROR".to_string(),
            };
            let c = if r.is_pass() {
                AppColors::PASS_GREEN
            } else {
                AppColors::STOP_CORAL
            };
            (text, c)
        } else {
            let passed = group_results.iter().filter(|r| r.is_pass()).count();
            let total = group_results.len();
            let c = if passed == total {
                AppColors::PASS_GREEN
            } else {
                AppColors::STOP_CORAL
            };
            (format!("{passed}/{total} PASS"), c)
        }
    } else {
        ("Queued".to_string(), AppColors::TEXT_MUTED)
    };
    ui.label(egui::RichText::new(status_text).color(color));
}

fn render_actions_cell(
    ui: &mut egui::Ui,
    diag: &mut ChannelDiagnosticsState,
    step: &UdsTestStep,
    index: usize,
    total: usize,
    is_selected: bool,
    actions: &mut Vec<RowAction>,
) {
    ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
    let star = if is_selected {
        egui::RichText::new("★").color(AppColors::PASS_GREEN)
    } else {
        egui::RichText::new("☆")
    };
    if ui.small_button(star).clicked() {
        actions.push(RowAction::Select(index));
    }

    ui.vertical(|ui| {
        if ui
            .add_enabled(
                index > 0,
                egui::Button::new("Up")
                    .small()
                    .min_size(egui::vec2(42.0, 16.0)),
            )
            .clicked()
        {
            actions.push(RowAction::Move(index, -1));
        }
        if ui
            .add_enabled(
                index + 1 < total,
                egui::Button::new("Down")
                    .small()
                    .min_size(egui::vec2(42.0, 16.0)),
            )
            .clicked()
        {
            actions.push(RowAction::Move(index, 1));
        }
    });

    if ui
        .small_button(egui::RichText::new("X").color(AppColors::STOP_CORAL))
        .clicked()
    {
        actions.push(RowAction::Remove(index));
    }

    let seq_open = diag.test_suite_seq_editor_step_id == Some(step.id);
    let seq_label = if step.custom_sequence.is_empty() {
        "Seq".to_string()
    } else {
        format!("Seq({})", step.custom_sequence.len())
    };
    let seq_text = if seq_open || !step.custom_sequence.is_empty() {
        egui::RichText::new(seq_label).color(AppColors::PASS_GREEN)
    } else {
        egui::RichText::new(seq_label)
    };
    if ui
        .small_button(seq_text)
        .on_hover_text("Customize precondition sequence for this test step")
        .clicked()
    {
        diag.test_suite_seq_editor_step_id = if seq_open { None } else { Some(step.id) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: u64, payload: &str, enabled: bool) -> UdsTestStep {
        let mut step = UdsTestStep::new("Test", 0x10, None, None, payload, true);
        step.id = id;
        step.enabled = enabled;
        step
    }

    #[test]
    fn apply_row_actions_moves_removes_and_edits() {
        let queue = vec![
            step(1, "10 03", true),
            step(2, "10 06", true),
            step(3, "10 27", false),
        ];
        let actions = [
            RowAction::Move(0, 1),
            RowAction::Remove(2),
            RowAction::SetPayload(1, "10 06 AA".to_string()),
            RowAction::SetEnabled(0, false),
            RowAction::SetExpectation(1, false, Some(0x13)),
        ];
        let (updated, selected) = apply_row_actions(queue, &actions);

        assert_eq!(selected, None);
        assert_eq!(updated.len(), 2);
        assert_eq!(updated[0].id, 2);
        assert!(!updated[0].enabled);
        assert_eq!(updated[0].payload_hex, "10 06");
        assert!(updated[0].expected_positive);
        assert_eq!(updated[1].id, 1);
        assert!(updated[1].enabled);
        assert_eq!(updated[1].payload_hex, "10 06 AA");
        assert!(!updated[1].expected_positive);
        assert_eq!(updated[1].expected_nrc, Some(0x13));
    }
}
