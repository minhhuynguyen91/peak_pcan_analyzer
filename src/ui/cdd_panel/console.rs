use eframe::egui::{self, Color32, RichText};
use tokio::sync::mpsc::UnboundedSender;

use super::send_current_uds_request;
use crate::state::{
    classify_uds_response, normalize_hex_bytes_input, parse_hex_bytes, DiagnosticsState,
    UdsFeedbackStatus, UdsLogEntry, UdsResponseKind, WorkerCommand,
};
use crate::ui::simulation::SimulationDiagnosticsHandle;
use crate::ui::theme::AppColors;

pub(super) fn render_console_panel(
    diag: &mut DiagnosticsState,
    is_running: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
    ui: &mut egui::Ui,
) {
    render_request_composer(diag, is_running, cmd_tx, diagnostics_handle, ui);
    ui.separator();
    render_console_log(&diag.log, ui);
}

fn render_request_composer(
    diag: &mut DiagnosticsState,
    is_running: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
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
    let (request_id, _) = diag.outgoing_request_target();
    let addressing = match diag.uds_addressing {
        crate::state::UdsAddressing::Physical => "Physical",
        crate::state::UdsAddressing::Functional => "Functional",
    };
    let request_target = if diag.services.get(diag.selected_idx).is_some() {
        "Selected service"
    } else {
        "Next request"
    };
    ui.label(
        RichText::new(format!(
            "{request_target} will use {addressing} request ID 0x{request_id:X}"
        ))
        .strong()
        .color(AppColors::TX_BADGE),
    );

    ui.add_space(4.0);
    let parsed_pdu = parse_hex_bytes(&diag.custom_pdu_input);
    let sf_limit = if diag.is_fd { 62 } else { 7 };
    let isotp_hint = if parsed_pdu.is_empty() {
        "0 B".to_string()
    } else if parsed_pdu.len() <= sf_limit {
        format!("{} B — ISO-TP Single Frame", parsed_pdu.len())
    } else {
        format!("{} B — ISO-TP Multi-Frame (FF+CF)", parsed_pdu.len())
    };
    ui.label(
        RichText::new(isotp_hint)
            .small()
            .color(AppColors::TEXT_MUTED),
    );

    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        let input_width = ui.available_width().min(360.0);
        let input_response = ui.add(
            egui::TextEdit::multiline(&mut diag.custom_pdu_input)
                .font(egui::TextStyle::Monospace)
                .hint_text("e.g. 0x10 01 or 0x2E, 0xF1, 0x90")
                .desired_rows(2)
                .desired_width(input_width),
        );
        if input_response.lost_focus() {
            if let Some(normalized) = normalize_hex_bytes_input(&diag.custom_pdu_input) {
                diag.custom_pdu_input = normalized;
            }
        }

        let send_btn = egui::Button::new(RichText::new("⚡ Send UDS Request").strong().color(
            if is_running {
                Color32::WHITE
            } else {
                Color32::GRAY
            },
        ))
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
            send_current_uds_request(diag, None, cmd_tx, diagnostics_handle);
        }

        if ui.button("🗑 Clear Console").clicked() {
            diag.log.clear();
            diag.last_feedback = None;
        }

        render_feedback_status(diag.last_feedback, ui);
    });
}

fn render_feedback_status(status: Option<UdsFeedbackStatus>, ui: &mut egui::Ui) {
    match status {
        Some(UdsFeedbackStatus::Positive) => {
            ui.label(
                RichText::new("● Positive")
                    .color(AppColors::PASS_GREEN)
                    .strong(),
            );
        }
        Some(UdsFeedbackStatus::Negative) => {
            ui.label(
                RichText::new("● Negative")
                    .color(AppColors::STOP_CORAL)
                    .strong(),
            );
        }
        Some(UdsFeedbackStatus::Pending) => {
            ui.label(RichText::new("⏳ Pending").color(AppColors::TX_BADGE));
        }
        None => {}
    }
}

fn render_console_log(log: &[UdsLogEntry], ui: &mut egui::Ui) {
    ui.label(RichText::new("Diagnostic Console (Requests & Decoded Responses)").strong());
    ui.add_space(4.0);

    egui::ScrollArea::vertical()
        .id_salt("diag_console_scroll")
        .stick_to_bottom(true)
        .show(ui, |ui| {
            let mut last_req_sid: Option<u8> = None;
            for entry in log {
                if entry.is_request {
                    last_req_sid = entry.pdu.first().copied();
                }
                render_log_entry(entry, last_req_sid, ui);
            }
        });
}

fn render_log_entry(entry: &UdsLogEntry, last_req_sid: Option<u8>, ui: &mut egui::Ui) {
    let (tag, color) = log_entry_badge(entry, last_req_sid);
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

fn log_entry_badge(entry: &UdsLogEntry, last_req_sid: Option<u8>) -> (&'static str, Color32) {
    if entry.is_request {
        return ("REQ ->", AppColors::TX_BADGE);
    }

    match classify_uds_response(&entry.pdu, last_req_sid) {
        UdsResponseKind::Positive => ("POS <-", AppColors::PASS_GREEN),
        UdsResponseKind::PendingNrc78 => ("NRC78 <-", AppColors::TX_BADGE),
        UdsResponseKind::Negative => ("NRC <-", AppColors::STOP_CORAL),
        UdsResponseKind::Unexpected => ("RX <-", AppColors::TEXT_MUTED),
    }
}
