use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::cdd::uds_test::UdsTestStep;
use crate::state::ChannelDiagnosticsState;
use crate::ui::theme::AppColors;

pub(super) fn alloc_step_id(queue: &[UdsTestStep]) -> u64 {
    queue
        .iter()
        .map(|step| step.id)
        .max()
        .map(|max| max + 1)
        .unwrap_or(1)
}

fn add_service_step(diag: &mut ChannelDiagnosticsState, service_name: &str, request_hex: &str) {
    let pdu = crate::state::parse_hex_bytes(request_hex);
    if pdu.is_empty() {
        return;
    }
    let Some(mut step) = UdsTestStep::from_pdu(service_name, &pdu, true) else {
        return;
    };
    step.id = alloc_step_id(&diag.test_queue);
    if let Some(existing) = diag.test_queue.iter_mut().find(|existing| {
        existing.sid == step.sid
            && existing.sub_id == step.sub_id
            && existing.did_or_routine == step.did_or_routine
            && existing.payload_hex.eq_ignore_ascii_case(&step.payload_hex)
    }) {
        existing.enabled = true;
        return;
    }
    diag.test_queue.push(step);
}

pub(super) fn render(diag: &mut ChannelDiagnosticsState, ui: &mut egui::Ui) {
    egui::SidePanel::left("cdd_services_side_panel")
        .resizable(true)
        .default_width(300.0)
        .width_range(220.0..=450.0)
        .show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("CD&D Services").strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("{} loaded", diag.services.len()))
                            .size(10.0)
                            .color(AppColors::TEXT_MUTED),
                    );
                });
            });

            ui.add(
                egui::TextEdit::singleline(&mut diag.test_suite_search)
                    .desired_width(f32::INFINITY)
                    .hint_text("Filter by service name or PDU..."),
            );

            ui.horizontal(|ui| {
                if ui.button("Add All").clicked() {
                    let services: Vec<(String, String)> = diag
                        .services
                        .iter()
                        .map(|service| (service.name.clone(), service.request_hex.clone()))
                        .collect();
                    for (name, request_hex) in services {
                        add_service_step(diag, &name, &request_hex);
                    }
                }
                if ui.button("Clear Queue").clicked() {
                    diag.test_queue.clear();
                }
            });

            ui.separator();

            let query = diag.test_suite_search.to_lowercase();
            let entries: Vec<(String, String)> = diag
                .services
                .iter()
                .filter(|service| {
                    query.is_empty()
                        || service.name.to_lowercase().contains(&query)
                        || service.request_hex.to_lowercase().contains(&query)
                })
                .map(|service| (service.name.clone(), service.request_hex.clone()))
                .collect();

            let seq_target_id = diag.test_suite_seq_editor_step_id;
            let col_w = if seq_target_id.is_some() { 64.0 } else { 28.0 };
            ui.push_id("cdd_services_table", |ui| {
                TableBuilder::new(ui)
                    .striped(true)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::exact(col_w))
                    .column(Column::remainder().clip(true))
                    .header(22.0, |mut row| {
                        row.col(|_| {});
                        row.col(|ui| {
                            ui.strong("Service / Request");
                        });
                    })
                    .body(|mut body| {
                        for (name, request_hex) in &entries {
                            body.row(36.0, |mut row| {
                                row.col(|ui| {
                                    if ui.button("+").clicked() {
                                        add_service_step(diag, name, request_hex);
                                    }
                                    if let Some(target_id) = seq_target_id {
                                        if ui
                                            .small_button("→Seq")
                                            .on_hover_text(
                                                "Append this service to the open custom sequence",
                                            )
                                            .clicked()
                                        {
                                            if let Some(step) = diag
                                                .test_queue
                                                .iter_mut()
                                                .find(|s| s.id == target_id)
                                            {
                                                step.custom_sequence.push(request_hex.clone());
                                            }
                                        }
                                    }
                                });
                                row.col(|ui| {
                                    ui.vertical(|ui| {
                                        ui.add(egui::Label::new(name).truncate());
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(request_hex)
                                                    .monospace()
                                                    .size(10.0)
                                                    .color(AppColors::TEXT_MUTED),
                                            )
                                            .truncate(),
                                        );
                                    });
                                });
                            });
                        }
                    });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: u64) -> UdsTestStep {
        let mut s = UdsTestStep::new("Test", 0x10, None, None, "10 03", true);
        s.id = id;
        s
    }

    #[test]
    fn alloc_step_id_uses_max_plus_one() {
        assert_eq!(alloc_step_id(&[]), 1);
        assert_eq!(alloc_step_id(&[step(1), step(3)]), 4);
    }
}
