use eframe::egui::{self, RichText};
use tokio::sync::mpsc::UnboundedSender;

use super::send_current_uds_request;
use crate::state::{
    parse_hex_bytes, DiagnosticsState, UdsFeedbackStatus, UdsServiceEntry, WorkerCommand,
};
use crate::ui::simulation::SimulationDiagnosticsHandle;
use crate::ui::theme::AppColors;

pub(super) fn render_service_tree_panel(
    diag: &mut DiagnosticsState,
    is_running: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
    ctx: &egui::Context,
) {
    egui::SidePanel::left("diag_service_tree_panel")
        .resizable(true)
        .default_width(310.0)
        .min_width(240.0)
        .show(ctx, |ui| {
            render_search_bar(diag, ui);
            render_custom_dataset_section(diag, ui);
            ui.separator();

            if diag.services.is_empty() {
                let title = if diag.cdd_file_name.is_none() {
                    "No .cdd file loaded"
                } else {
                    "No active UDS services found in CDD."
                };
                let hint = if diag.cdd_file_name.is_none() {
                    Some("Load a .cdd file or click \"➕ Add Custom Dataset\" above.")
                } else {
                    None
                };
                render_empty_state(ui, title, hint);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("diag_tree_scroll")
                    .show(ui, |ui| {
                        render_service_tree(diag, is_running, cmd_tx, diagnostics_handle, ui);
                    });
            }
        });
}

fn render_search_bar(diag: &mut DiagnosticsState, ui: &mut egui::Ui) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add_enabled(
            !diag.services.is_empty(),
            egui::TextEdit::singleline(&mut diag.search_query)
                .hint_text("Search UDS service or DID...")
                .desired_width(210.0),
        );
        if !diag.search_query.is_empty() && ui.small_button("✖").clicked() {
            diag.search_query.clear();
        }
    });
}

fn render_custom_dataset_section(diag: &mut DiagnosticsState, ui: &mut egui::Ui) {
    ui.add_space(2.0);
    if ui
        .button(if diag.show_add_custom {
            "▾ Custom Dataset"
        } else {
            "➕ Add Custom Dataset"
        })
        .clicked()
    {
        diag.show_add_custom = !diag.show_add_custom;
        if diag.show_add_custom && diag.custom_dataset_hex.is_empty() {
            diag.custom_dataset_hex = diag.custom_pdu_input.clone();
        }
    }

    if !diag.show_add_custom {
        return;
    }

    ui.group(|ui| {
        ui.horizontal(|ui| {
            ui.label("Name:");
            ui.add(
                egui::TextEdit::singleline(&mut diag.custom_dataset_name)
                    .hint_text("e.g. Write VIN")
                    .desired_width(140.0),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Group:");
            ui.add(
                egui::TextEdit::singleline(&mut diag.custom_dataset_category)
                    .hint_text("Custom")
                    .desired_width(140.0),
            );
        });
        ui.label(RichText::new("Hex PDU (ISO-TP SF / Multi-Frame):").small());
        ui.add(
            egui::TextEdit::multiline(&mut diag.custom_dataset_hex)
                .font(egui::TextStyle::Monospace)
                .hint_text("e.g. 2E F1 90 31 32 33 34 35 36 37 38")
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );

        let parsed = parse_hex_bytes(&diag.custom_dataset_hex);
        let sf_limit = if diag.is_fd { 62 } else { 7 };
        let isotp_mode = if parsed.is_empty() {
            "Enter hex bytes".to_string()
        } else if parsed.len() <= sf_limit {
            format!("{} B (ISO-TP Single Frame)", parsed.len())
        } else {
            format!("{} B (ISO-TP Multi-Frame)", parsed.len())
        };
        ui.label(
            RichText::new(isotp_mode)
                .small()
                .color(AppColors::TEXT_MUTED),
        );

        ui.horizontal(|ui| {
            if ui
                .add_enabled(!parsed.is_empty(), egui::Button::new("💾 Save"))
                .clicked()
            {
                let cat = diag.custom_dataset_category.clone();
                let name = diag.custom_dataset_name.clone();
                diag.add_custom_service(&cat, &name, &parsed);
                diag.custom_dataset_name.clear();
                diag.custom_dataset_hex.clear();
                diag.show_add_custom = false;
            }
            if ui.button("Cancel").clicked() {
                diag.show_add_custom = false;
            }
        });
    });
}

fn render_empty_state(ui: &mut egui::Ui, title: &str, hint: Option<&str>) {
    ui.vertical_centered(|ui| {
        ui.add_space(36.0);
        let title_text = RichText::new(title).color(AppColors::TEXT_MUTED);
        ui.label(if hint.is_some() {
            title_text.strong()
        } else {
            title_text
        });
        if let Some(hint_str) = hint {
            ui.add_space(4.0);
            ui.label(RichText::new(hint_str).small().color(AppColors::TEXT_MUTED));
        }
    });
}

fn render_service_tree(
    diag: &mut DiagnosticsState,
    is_running: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
    ui: &mut egui::Ui,
) {
    let grouped: Vec<(String, Vec<(usize, UdsServiceEntry)>)> = diag
        .grouped_services()
        .into_iter()
        .map(|(cat, items)| {
            (
                cat,
                items.into_iter().map(|(i, s)| (i, s.clone())).collect(),
            )
        })
        .collect();

    let mut remove_idx: Option<usize> = None;
    for (category, items) in grouped {
        egui::CollapsingHeader::new(RichText::new(&category).strong())
            .default_open(true)
            .show(ui, |ui| {
                for (idx, svc) in items {
                    let selected = diag.selected_idx == idx;
                    ui.horizontal(|ui| {
                        render_service_status_dot(svc.status, ui);
                        let label = match svc.status {
                            Some(UdsFeedbackStatus::Positive) => {
                                RichText::new(&svc.name).color(AppColors::PASS_GREEN)
                            }
                            Some(UdsFeedbackStatus::Negative) => {
                                RichText::new(&svc.name).color(AppColors::STOP_CORAL)
                            }
                            Some(UdsFeedbackStatus::Pending) => {
                                RichText::new(&svc.name).color(AppColors::TX_BADGE)
                            }
                            None => RichText::new(&svc.name),
                        };
                        let resp = ui.selectable_label(selected, label);
                        if resp.clicked() {
                            diag.selected_idx = idx;
                            diag.custom_pdu_input = svc.request_hex.clone();
                        }
                        if resp.double_clicked() && is_running {
                            diag.selected_idx = idx;
                            diag.custom_pdu_input = svc.request_hex.clone();
                            send_current_uds_request(diag, Some(idx), cmd_tx, diagnostics_handle);
                        }
                        if svc.is_custom
                            && ui
                                .small_button("🗑")
                                .on_hover_text("Remove custom dataset")
                                .clicked()
                        {
                            remove_idx = Some(idx);
                        }
                    });
                }
            });
    }
    if let Some(idx) = remove_idx {
        diag.remove_custom_service(idx);
    }
}

fn render_service_status_dot(status: Option<UdsFeedbackStatus>, ui: &mut egui::Ui) {
    let color = match status {
        Some(UdsFeedbackStatus::Positive) => AppColors::PASS_GREEN,
        Some(UdsFeedbackStatus::Negative) => AppColors::STOP_CORAL,
        Some(UdsFeedbackStatus::Pending) => AppColors::TX_BADGE,
        None => return,
    };
    ui.label(RichText::new("●").color(color));
}
