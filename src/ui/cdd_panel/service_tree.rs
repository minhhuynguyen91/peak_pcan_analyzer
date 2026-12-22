use eframe::egui::{self, RichText};
use tokio::sync::mpsc::UnboundedSender;

use super::send_current_uds_request;
use crate::state::{DiagnosticsState, UdsFeedbackStatus, UdsServiceEntry, WorkerCommand};
use crate::ui::theme::AppColors;

pub(super) fn render_service_tree_panel(
    diag: &mut DiagnosticsState,
    is_running: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    ctx: &egui::Context,
) {
    egui::SidePanel::left("diag_service_tree_panel")
        .resizable(true)
        .default_width(310.0)
        .min_width(240.0)
        .show(ctx, |ui| {
            render_search_bar(diag, ui);
            ui.separator();

            if diag.cdd_file_name.is_none() {
                render_empty_state(
                    ui,
                    "No .cdd file loaded",
                    Some("Click \"Load .cdd\" to list parsed UDS services."),
                );
            } else if diag.services.is_empty() {
                render_empty_state(ui, "No active UDS services found in CDD.", None);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("diag_tree_scroll")
                    .show(ui, |ui| {
                        render_service_tree(diag, is_running, cmd_tx, ui);
                    });
            }
        });
}

fn render_search_bar(diag: &mut DiagnosticsState, ui: &mut egui::Ui) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add_enabled(
            diag.cdd_file_name.is_some(),
            egui::TextEdit::singleline(&mut diag.search_query)
                .hint_text("Search UDS service or DID...")
                .desired_width(210.0),
        );
        if !diag.search_query.is_empty() && ui.small_button("✖").clicked() {
            diag.search_query.clear();
        }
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
                            send_current_uds_request(diag, Some(idx), cmd_tx);
                        }
                    });
                }
            });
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
