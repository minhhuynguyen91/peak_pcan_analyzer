use eframe::egui::{self, Color32, RichText};
use tokio::sync::mpsc::UnboundedSender;

use super::send_current_uds_request;
use crate::state::{DiagnosticsState, UdsLogEntry, WorkerCommand};
use crate::ui::theme::AppColors;

pub(super) fn render_console_panel(
    diag: &mut DiagnosticsState,
    is_running: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    ctx: &egui::Context,
) {
    egui::CentralPanel::default().show(ctx, |ui| {
        render_request_composer(diag, is_running, cmd_tx, ui);
        ui.separator();
        render_console_log(&diag.log, ui);
    });
}

fn render_request_composer(
    diag: &mut DiagnosticsState,
    is_running: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    ui: &mut egui::Ui,
) {
    ui.label(
        RichText::new("UDS Request PDU (Hex Bytes — ISO-TP Multi-Frame Supported)")
            .strong()
            .color(AppColors::DBC_NAME),
    );

    if let Some(svc) = diag.services.get(diag.selected_idx) {
        ui.label(
            RichText::new(format!("Selected: {} — {}", svc.name, svc.description))
                .color(AppColors::TEXT_MUTED),
        );
    } else {
        ui.label(
            RichText::new("Select a service from a loaded .cdd or enter raw hex bytes:")
                .color(AppColors::TEXT_MUTED),
        );
    }

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut diag.custom_pdu_input)
                .font(egui::TextStyle::Monospace)
                .hint_text("e.g. 10 01")
                .desired_width(380.0),
        );

        let send_btn = egui::Button::new(
            RichText::new("⚡ Send UDS Request")
                .strong()
                .color(if is_running {
                    Color32::WHITE
                } else {
                    Color32::GRAY
                }),
        )
        .fill(if is_running {
            AppColors::START_GREEN
        } else {
            Color32::from_rgb(45, 55, 48)
        });

        if ui
            .add_enabled(is_running, send_btn)
            .on_hover_text("Click ⚡ Start on main toolbar first")
            .clicked()
        {
            send_current_uds_request(diag, cmd_tx);
        }

        if ui.button("🗑 Clear Console").clicked() {
            diag.log.clear();
        }
    });
}

fn render_console_log(log: &[UdsLogEntry], ui: &mut egui::Ui) {
    ui.label(RichText::new("Diagnostic Console (Requests & Decoded Responses)").strong());
    ui.add_space(4.0);

    egui::ScrollArea::vertical()
        .id_salt("diag_console_scroll")
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for entry in log {
                render_log_entry(entry, ui);
            }
        });
}

fn render_log_entry(entry: &UdsLogEntry, ui: &mut egui::Ui) {
    let (tag, color) = log_entry_badge(entry);
    let hex_str = entry
        .pdu
        .iter()
        .map(|b| format!("{:02X}", b))
        .collect::<Vec<_>>()
        .join(" ");

    ui.group(|ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("[{:.4}s]", entry.timestamp_sec))
                    .monospace()
                    .color(AppColors::TIMESTAMP),
            );
            ui.label(
                RichText::new(format!(
                    "{tag} CAN {} (0x{:03X})",
                    entry.channel, entry.can_id
                ))
                .monospace()
                .strong()
                .color(color),
            );
            ui.label(RichText::new(&entry.summary).strong());
        });
        ui.label(
            RichText::new(format!("Payload ({} B): {hex_str}", entry.pdu.len()))
                .monospace()
                .color(AppColors::TEXT_PRIMARY),
        );
    });
}

fn log_entry_badge(entry: &UdsLogEntry) -> (&'static str, Color32) {
    if entry.is_request {
        ("REQ ->", AppColors::TX_BADGE)
    } else if entry.pdu.first() == Some(&0x7F) {
        ("NRC <-", AppColors::STOP_CORAL)
    } else {
        ("POS <-", AppColors::PASS_GREEN)
    }
}
