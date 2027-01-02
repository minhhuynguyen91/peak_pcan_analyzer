mod console;
mod dtc_view;
mod security;
mod service_tree;
mod test_suite;
mod toolbar;

pub(super) use test_suite::render_test_suite_panel;

use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;
use tokio::sync::mpsc::UnboundedSender;

use super::theme;
use super::PcanProFdApp;
use std::sync::Arc;

use crate::state::{
    normalize_hex_bytes_input, parse_hex_bytes, ChannelProtocol, DiagTab, DiagnosticsState,
    WorkerCommand,
};
use crate::ui::simulation::SimulationDiagnosticsHandle;
use crate::ui::theme::AppColors;

pub fn render_diag_window(app: &mut PcanProFdApp, ctx: &egui::Context) {
    let show_diag = app
        .stats
        .diagnostics
        .lock()
        .map(|g| g.show_window)
        .unwrap_or(false);

    if !show_diag {
        return;
    }

    let is_running = app.stats.is_running.load(Ordering::Relaxed);
    let is_simulation = app.is_simulation_mode();
    let dark_mode = app.dark_mode;
    let stats = app.stats.clone();
    let cmd_tx = app.cmd_tx.clone();
    let script_ctrl = app.script.clone();
    let diagnostics_handle = app
        .sim_session
        .as_ref()
        .filter(|_| is_simulation)
        .map(|session| session.diagnostics_handle());
    let can1_protocol = app.can1_protocol;
    let can2_protocol = app.can2_protocol;

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_diagnostics_cdd"),
        egui::ViewportBuilder::default()
            .with_title("Diagnostics Console (CDD / UDS over ISO-TP)")
            .with_inner_size([1280.0, 600.0])
            .with_min_inner_size([1160.0, 560.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if is_running {
                popup_ctx.request_repaint_after(Duration::from_millis(50));
            }

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                if let Ok(mut guard) = stats.diagnostics.lock() {
                    guard.show_window = false;
                }
            }

            let Ok(mut diag) = stats.diagnostics.lock() else {
                return;
            };

            let channel_protocol = if diag.channel == 1 {
                can1_protocol
            } else {
                can2_protocol
            };
            let can_send = is_running && channel_protocol == ChannelProtocol::Can;
            let diag_is_running = is_running;
            toolbar::render_top_bar(&mut diag, &stats, can1_protocol, can2_protocol, popup_ctx);
            service_tree::render_service_tree_panel(
                &mut diag,
                can_send,
                &cmd_tx,
                diagnostics_handle.as_ref(),
                popup_ctx,
            );
            egui::CentralPanel::default().show(popup_ctx, |ui| {
                let channel_id = diag.channel;
                security::render_security_access_panel(
                    &stats,
                    &script_ctrl,
                    &mut diag,
                    channel_id,
                    diag_is_running,
                    &cmd_tx,
                    diagnostics_handle.as_ref(),
                    ui,
                );
                ui.separator();
                ui.label(
                    egui::RichText::new("View:")
                        .strong()
                        .small()
                        .color(AppColors::TEXT_MUTED),
                );
                egui::ComboBox::from_id_salt("diag_view_tab")
                    .selected_text(match diag.diag_view_tab {
                        DiagTab::Console => "Console",
                        DiagTab::FaultMemory => "Fault Memory",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut diag.diag_view_tab, DiagTab::Console, "Console");
                        ui.selectable_value(
                            &mut diag.diag_view_tab,
                            DiagTab::FaultMemory,
                            "Fault Memory",
                        );
                    });
                ui.separator();
                match diag.diag_view_tab {
                    DiagTab::Console => console::render_console_panel(
                        &mut diag,
                        diag_is_running,
                        &cmd_tx,
                        diagnostics_handle.as_ref(),
                        ui,
                    ),
                    DiagTab::FaultMemory => dtc_view::render_dtc_view(
                        &mut diag,
                        diag_is_running,
                        can_send,
                        is_simulation,
                        &cmd_tx,
                        popup_ctx,
                        ui,
                        &stats,
                        diagnostics_handle.as_ref(),
                    ),
                }
            });
        },
    );
}

pub(super) fn send_current_uds_request(
    diag: &mut DiagnosticsState,
    service_idx: Option<usize>,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
) {
    if let Some(normalized) = normalize_hex_bytes_input(&diag.custom_pdu_input) {
        diag.custom_pdu_input = normalized;
    }
    let pdu = parse_hex_bytes(&diag.custom_pdu_input);
    let Some(&req_sid) = pdu.first() else {
        return;
    };

    let resolved_idx = service_idx.or_else(|| {
        let trimmed = diag.custom_pdu_input.trim();
        diag.services
            .get(diag.selected_idx)
            .filter(|svc| svc.request_hex.trim().eq_ignore_ascii_case(trimmed))
            .map(|_| diag.selected_idx)
    });

    diag.transport.use_can_fd = diag.is_fd;
    diag.mark_request_sent(req_sid, resolved_idx);
    let (req_id, is_extended) = diag.outgoing_request_target();

    if let Some(handle) = diagnostics_handle {
        let handle = handle.clone();
        let _ = handle.send_uds_payload(
            &std::sync::atomic::AtomicBool::new(false),
            diag.channel,
            diag.is_fd,
            req_id,
            diag.resp_id,
            &pdu,
        );
    } else {
        let _ = cmd_tx.send(WorkerCommand::SendUdsRequest {
            channel: diag.channel,
            req_id,
            is_extended,
            is_fd: diag.is_fd,
            brs: diag.transport.brs,
            pdu,
            transport: diag.transport.clone(),
        });
    }
}
