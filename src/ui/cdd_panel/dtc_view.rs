use std::sync::atomic::AtomicBool;
use std::time::Duration;

use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use tokio::sync::mpsc::UnboundedSender;

use crate::state::{DiagnosticsState, DtcRecord, SharedStats, WorkerCommand};
use crate::uds_dtc::dtc_raw_bytes;
use crate::ui::simulation::SimulationDiagnosticsHandle;
use crate::ui::theme::AppColors;

const STATUS_MASK_ALL: u8 = 0xFF;
const STATUS_MASK_CONFIRMED_ACTIVE: u8 = 0x09;
const STATUS_MASK_PENDING: u8 = 0x04;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_dtc_view(
    diag: &mut DiagnosticsState,
    is_running: bool,
    can_send: bool,
    is_simulation: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    stats: &SharedStats,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
) {
    render_dtc_toolbar(
        diag,
        is_running,
        can_send,
        is_simulation,
        cmd_tx,
        ctx,
        ui,
        stats,
        diagnostics_handle,
    );
    ui.add_space(8.0);

    let new_selection = render_dtc_table(diag, ui);
    if let Some(raw) = new_selection {
        diag.dtc_state.selected_dtc = Some(raw);
    }

    ui.add_space(8.0);
    if let Some(selected_raw) = diag.dtc_state.selected_dtc {
        if let Some(rec) = diag
            .dtc_state
            .dtcs
            .iter()
            .find(|r| r.raw_code == selected_raw)
            .cloned()
        {
            render_dtc_detail(
                diag,
                is_running && can_send,
                is_simulation,
                cmd_tx,
                diagnostics_handle,
                rec,
                ui,
            );
        }
    }

    handle_auto_refresh(diag, is_running, can_send, cmd_tx, diagnostics_handle, ctx);
}

#[allow(clippy::too_many_arguments)]
fn render_dtc_toolbar(
    diag: &mut DiagnosticsState,
    is_running: bool,
    can_send: bool,
    is_simulation: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    stats: &SharedStats,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
) {
    let read_enabled = is_running && can_send;
    let disabled_tip = if is_simulation {
        "Diagnostics is not available in simulation yet"
    } else {
        "Start CAN measurement on the main toolbar first"
    };

    ui.group(|ui| {
        // Ensure the group shrinks/expands cleanly with the parent container
        ui.set_max_width(ui.available_width());

        ui.label(RichText::new("Fault Memory (UDS 0x19 / 0x14)").strong());
        ui.add_space(4.0);

        // Row 1: Manual DTC actions (wraps if window is narrow)
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    read_enabled,
                    egui::Button::new(RichText::new("Read DTCs (19 02)").strong()),
                )
                .on_disabled_hover_text(disabled_tip)
                .clicked()
                && read_enabled
            {
                let mask = diag.dtc_state.filter_mask;
                send_uds_request(
                    diag,
                    cmd_tx,
                    diagnostics_handle,
                    vec![0x19, 0x02, mask],
                    0x19,
                );
            }

            ui.label("Status mask:");
            egui::ComboBox::from_id_salt("dtc_status_mask_combo")
                .selected_text(format!("0x{:02X}", diag.dtc_state.filter_mask))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut diag.dtc_state.filter_mask,
                        STATUS_MASK_ALL,
                        "All (0xFF)",
                    );
                    ui.selectable_value(
                        &mut diag.dtc_state.filter_mask,
                        STATUS_MASK_CONFIRMED_ACTIVE,
                        "Confirmed + Active (0x09)",
                    );
                    ui.selectable_value(
                        &mut diag.dtc_state.filter_mask,
                        STATUS_MASK_PENDING,
                        "Pending (0x04)",
                    );
                });

            if ui
                .add_enabled(read_enabled, egui::Button::new("Read Supported (19 0A)"))
                .on_disabled_hover_text(disabled_tip)
                .clicked()
                && read_enabled
            {
                send_uds_request(
                    diag,
                    cmd_tx,
                    diagnostics_handle,
                    vec![0x19, 0x0A, 0xFF],
                    0x19,
                );
            }

            if ui
                .add_enabled(
                    read_enabled,
                    egui::Button::new("Clear All DTCs (14 FF FF FF)"),
                )
                .on_disabled_hover_text(disabled_tip)
                .clicked()
                && read_enabled
            {
                diag.dtc_state.show_clear_confirm = true;
            }
        });

        ui.add_space(4.0);

        // Row 2: Auto-Refresh & Cyclic Read on a new line (also wraps if narrow)
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled(
                true,
                egui::Checkbox::new(&mut diag.dtc_state.auto_refresh, "Auto-Refresh (1 s)"),
            );
            ui.add_space(8.0);
            ui.add_enabled(
                true,
                egui::Checkbox::new(
                    &mut diag.dtc_state.dtc_cyclic.enabled,
                    "Cyclic Read (19 02)",
                ),
            );
            ui.add_enabled(
                diag.dtc_state.dtc_cyclic.enabled,
                egui::DragValue::new(&mut diag.dtc_state.dtc_cyclic.interval_ms)
                    .range(100..=60_000)
                    .speed(100)
                    .suffix(" ms"),
            )
            .on_hover_text(
                "Periodically send Read DTCs over the active channel's ISO-TP transport.",
            );
        });

        render_clear_confirm_dialog(diag, cmd_tx, diagnostics_handle, ctx);
        render_export_button(diag, stats, ui);
    });
}

fn render_clear_confirm_dialog(
    diag: &mut DiagnosticsState,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
    ctx: &egui::Context,
) {
    if !diag.dtc_state.show_clear_confirm {
        return;
    }
    egui::Window::new("Confirm Clear All DTCs")
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.label(
                "Clearing removes all Diagnostic Trouble Codes from the ECU fault memory. \
                 This cannot be undone.",
            );
            ui.add_space(4.0);
            ui.checkbox(
                &mut diag.dtc_state.clear_confirm_safety,
                "I understand and want to clear all DTCs",
            );
            ui.add_space(4.0);
            let safety = diag.dtc_state.clear_confirm_safety;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(safety, egui::Button::new("Clear All DTCs"))
                    .clicked()
                {
                    send_uds_request(
                        diag,
                        cmd_tx,
                        diagnostics_handle,
                        vec![0x14, 0xFF, 0xFF, 0xFF],
                        0x14,
                    );
                    diag.dtc_state.show_clear_confirm = false;
                    diag.dtc_state.clear_confirm_safety = false;
                }
                if ui.button("Cancel").clicked() {
                    diag.dtc_state.show_clear_confirm = false;
                    diag.dtc_state.clear_confirm_safety = false;
                }
            });
        });
}

fn render_export_button(diag: &DiagnosticsState, stats: &SharedStats, ui: &mut egui::Ui) {
    if diag.dtc_state.dtcs.is_empty() {
        return;
    }
    if ui.button("Export CSV").clicked() {
        let csv = build_csv(&diag.dtc_state.dtcs);
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Comma Separated Values", &["csv"])
            .save_file()
        {
            if let Err(error) = std::fs::write(&path, csv) {
                stats.set_error(Some(format!("Failed to export DTC CSV: {error}")));
            }
        }
    }
}

fn send_uds_request(
    diag: &mut DiagnosticsState,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
    pdu: Vec<u8>,
    req_sid: u8,
) {
    diag.transport.use_can_fd = diag.is_fd;
    diag.mark_request_sent(req_sid, None);
    let (req_id, is_extended) = diag.outgoing_request_target();
    if let Some(handle) = diagnostics_handle {
        let cancel = AtomicBool::new(false);
        let _ = handle.request_uds_payload(
            &cancel,
            diag.channel,
            diag.is_fd,
            req_id,
            diag.resp_id,
            &pdu,
            Duration::from_secs(1),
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

fn handle_auto_refresh(
    diag: &mut DiagnosticsState,
    is_running: bool,
    can_send: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
    ctx: &egui::Context,
) {
    let (should_send, mask) = {
        let dtc_state = &diag.dtc_state;
        if !dtc_state.auto_refresh || !is_running || !can_send {
            return;
        }
        let due = dtc_state
            .last_auto_read
            .map_or(true, |last| last.elapsed() >= Duration::from_secs(1));
        if !due {
            return;
        }
        (true, dtc_state.filter_mask)
    };
    let _ = should_send;
    send_uds_request(
        diag,
        cmd_tx,
        diagnostics_handle,
        vec![0x19, 0x02, mask],
        0x19,
    );
    diag.dtc_state.last_auto_read = Some(std::time::Instant::now());
    ctx.request_repaint_after(Duration::from_millis(100));
}

fn render_dtc_table(diag: &DiagnosticsState, ui: &mut egui::Ui) -> Option<u32> {
    let dtc_state = &diag.dtc_state;
    let mut new_selection: Option<u32> = None;

    ui.label(RichText::new("Diagnostic Trouble Codes").strong());
    ui.add_space(4.0);

    TableBuilder::new(ui)
        .id_salt("dtc_fault_memory_table")
        .striped(true)
        .column(Column::auto().at_least(110.0))
        .column(Column::auto().at_least(100.0))
        .column(Column::auto().at_least(90.0))
        .column(Column::auto().at_least(170.0))
        .column(Column::remainder().at_least(200.0))
        .body(|body| {
            body.rows(18.0, dtc_state.dtcs.len(), |mut row| {
                let i = row.index();
                let rec = &dtc_state.dtcs[i];
                let selected = dtc_state.selected_dtc == Some(rec.raw_code);
                row.set_selected(selected);
                let bg = row_tint(rec);
                let bytes = dtc_raw_bytes(rec.raw_code);
                let raw_hex = format!("{:02X} {:02X} {:02X}", bytes[0], bytes[1], bytes[2]);

                row.col(|ui| {
                    if let Some(color) = bg {
                        ui.painter()
                            .rect_filled(ui.available_rect_before_wrap(), 0.0, color);
                    }
                    if ui
                        .selectable_label(
                            selected,
                            RichText::new(&rec.formatted_code).monospace().strong(),
                        )
                        .clicked()
                    {
                        new_selection = Some(rec.raw_code);
                    }
                });
                row.col(|ui| {
                    if let Some(color) = bg {
                        ui.painter()
                            .rect_filled(ui.available_rect_before_wrap(), 0.0, color);
                    }
                    ui.label(RichText::new(raw_hex).monospace());
                });
                row.col(|ui| {
                    if let Some(color) = bg {
                        ui.painter()
                            .rect_filled(ui.available_rect_before_wrap(), 0.0, color);
                    }
                    ui.label(RichText::new(format!("0x{:02X}", rec.status.bits())).monospace());
                });
                row.col(|ui| {
                    if let Some(color) = bg {
                        ui.painter()
                            .rect_filled(ui.available_rect_before_wrap(), 0.0, color);
                    }
                    render_state_badges(rec, ui);
                });
                row.col(|ui| {
                    if let Some(color) = bg {
                        ui.painter()
                            .rect_filled(ui.available_rect_before_wrap(), 0.0, color);
                    }
                    let description = dtc_description(rec);
                    ui.label(RichText::new(description).color(AppColors::TEXT_MUTED));
                    if let Some(ftb) = ftb_hint(rec) {
                        ui.label(
                            RichText::new(format!("({ftb})"))
                                .small()
                                .color(AppColors::TEXT_MUTED),
                        );
                    }
                });
            });
        });

    new_selection
}

fn row_tint(rec: &DtcRecord) -> Option<Color32> {
    if rec.status.test_failed() {
        return Some(Color32::from_rgb(76, 32, 32));
    }
    if rec.status.confirmed_dtc() || rec.status.pending_dtc() {
        return Some(Color32::from_rgb(76, 60, 20));
    }
    if rec.status.warning_indicator_requested() {
        return Some(Color32::from_rgb(32, 36, 46));
    }
    None
}

fn render_state_badges(rec: &DtcRecord, ui: &mut egui::Ui) {
    let mut any = false;
    let badges: &[(&str, bool, Color32)] = &[
        (
            "CONFIRMED",
            rec.status.confirmed_dtc(),
            AppColors::PASS_GREEN,
        ),
        (
            "ACTIVE",
            rec.status.test_failed_this_operation_cycle(),
            Color32::from_rgb(255, 140, 60),
        ),
        ("PENDING", rec.status.pending_dtc(), AppColors::TX_BADGE),
        (
            "MIL",
            rec.status.warning_indicator_requested(),
            Color32::from_rgb(255, 60, 60),
        ),
    ];
    for (label, active, color) in badges {
        if *active {
            if any {
                ui.add_space(4.0);
            }
            ui.label(RichText::new(format!("[{label}]")).strong().color(*color));
            any = true;
        }
    }
    if !any {
        ui.label(RichText::new("-").color(AppColors::TEXT_MUTED));
    }
}

fn dtc_description(rec: &DtcRecord) -> String {
    match &rec.cdd_description {
        Some(description) if !description.is_empty() => description.clone(),
        _ => rec.ftb_description.clone(),
    }
}

fn ftb_hint(rec: &DtcRecord) -> Option<String> {
    if rec.cdd_description.is_some() {
        Some(rec.ftb_description.clone())
    } else {
        None
    }
}

fn render_dtc_detail(
    diag: &mut DiagnosticsState,
    can_send: bool,
    is_simulation: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
    rec: DtcRecord,
    ui: &mut egui::Ui,
) {
    let availability_mask = diag.dtc_state.availability_mask.unwrap_or(0);
    let bytes = dtc_raw_bytes(rec.raw_code);
    let cdd_entry = diag.dtc_state.cdd_dtc_entries.get(&rec.raw_code).cloned();
    let snapshot_did_labels: Vec<String> = cdd_entry
        .as_ref()
        .map(|entry| {
            entry
                .snapshot_dids
                .iter()
                .map(|did| {
                    let service_name = diag
                        .services
                        .iter()
                        .find(|service| {
                            let bytes = crate::state::parse_hex_bytes(&service.request_hex);
                            bytes.len() >= 3 && bytes[0] == 0x22 && bytes[1..3] == did.to_be_bytes()
                        })
                        .map(|service| service.name.as_str())
                        .unwrap_or("");
                    if service_name.is_empty() {
                        format!("{did:04X}")
                    } else {
                        format!("{did:04X} ({service_name})")
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    ui.group(|ui| {
        ui.label(
            RichText::new(format!("Fault detail — {}", rec.formatted_code))
                .strong()
                .color(AppColors::DBC_NAME),
        );
        ui.add_space(4.0);

        ui.label("Raw DTC bytes:");
        ui.label(
            RichText::new(format!(
                "{:02X} {:02X} {:02X}  (raw 0x{:06X})",
                bytes[0], bytes[1], bytes[2], rec.raw_code
            ))
            .monospace(),
        );
        ui.add_space(4.0);

        ui.label("Status byte breakdown (ISO 14229-1):");
        egui::Grid::new("dtc_status_grid")
            .striped(true)
            .show(ui, |ui| {
                for (name, bit, supported) in rec.status.supported_labels(availability_mask) {
                    let mut checked = bit;
                    ui.add_enabled(false, egui::Checkbox::new(&mut checked, name));
                    ui.label(if supported {
                        "supported"
                    } else {
                        "not reported by ECU"
                    });
                    ui.end_row();
                }
            });
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            let enabled = can_send;
            let disabled_tip = if is_simulation {
                "Diagnostics is not available in simulation yet"
            } else {
                "Start CAN measurement on the main toolbar first"
            };
            if ui
                .add_enabled(
                    enabled,
                    egui::Button::new("Read Snapshot Record (19 04 <DTC> FF)"),
                )
                .on_disabled_hover_text(disabled_tip)
                .clicked()
                && enabled
            {
                let pdu = [0x19, 0x04, bytes[0], bytes[1], bytes[2], 0xFF].to_vec();
                send_uds_request(diag, cmd_tx, diagnostics_handle, pdu, 0x19);
            }
            if ui
                .add_enabled(
                    enabled,
                    egui::Button::new("Read Extended Data (19 06 <DTC> FF)"),
                )
                .on_disabled_hover_text(disabled_tip)
                .clicked()
                && enabled
            {
                let pdu = [0x19, 0x06, bytes[0], bytes[1], bytes[2], 0xFF].to_vec();
                send_uds_request(diag, cmd_tx, diagnostics_handle, pdu, 0x19);
            }
        });

        if !snapshot_did_labels.is_empty() {
            ui.label(
                RichText::new(format!(
                    "Expected snapshot DIDs: {}",
                    snapshot_did_labels.join(" ")
                ))
                .small()
                .color(AppColors::TEXT_MUTED),
            );
        }

        if !rec.snapshots.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("Snapshot records (0x19 04):").strong());
            for snapshot in &rec.snapshots {
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "Record {} — {} DID(s)",
                        snapshot.record_number, snapshot.num_dids
                    ));
                    ui.add_space(8.0);
                    ui.label(RichText::new(hex_bytes(&snapshot.data)).monospace().small());
                });
            }
        }

        if !rec.extended_data.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("Extended data records (0x19 06):").strong());
            for extended in &rec.extended_data {
                ui.horizontal(|ui| {
                    ui.label(format!("Record {}", extended.record_number));
                    ui.add_space(8.0);
                    ui.label(RichText::new(hex_bytes(&extended.data)).monospace().small());
                });
            }
        }

        if let Some(entry) = &cdd_entry {
            ui.add_space(6.0);
            ui.label("CDD description:");
            ui.label(RichText::new(&entry.description).color(AppColors::TEXT_MUTED));
            if let Some(display) = &entry.display_code {
                ui.label(RichText::new(format!("OEM display code: {display}")).small());
            }
        }
    });
}

fn hex_bytes(data: &[u8]) -> String {
    data.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn build_csv(records: &[DtcRecord]) -> String {
    let mut out = String::new();
    out.push_str("Code,RawHex,StatusByte,TestFailed,TestFailedThisCycle,PendingDTC,ConfirmedDTC,TestNotCompletedSinceClear,TestFailedSinceClear,TestNotCompletedThisCycle,WarningIndicator,CDDDescription,FTB\n");
    for rec in records {
        let bytes = dtc_raw_bytes(rec.raw_code);
        out.push_str(&rec.formatted_code);
        out.push(',');
        out.push_str(&format!(
            "{:02X} {:02X} {:02X}",
            bytes[0], bytes[1], bytes[2]
        ));
        out.push(',');
        out.push_str(&format!("0x{:02X}", rec.status.bits()));
        out.push_str(&format!(
            ",{},{},{},{},{},{},{},{}",
            rec.status.test_failed(),
            rec.status.test_failed_this_operation_cycle(),
            rec.status.pending_dtc(),
            rec.status.confirmed_dtc(),
            rec.status.test_not_completed_since_last_clear(),
            rec.status.test_failed_since_last_clear(),
            rec.status.test_not_completed_this_operation_cycle(),
            rec.status.warning_indicator_requested()
        ));
        out.push(',');
        out.push_str(&csv_escape(rec.cdd_description.as_deref().unwrap_or("")));
        out.push(',');
        out.push_str(&csv_escape(&rec.ftb_description));
        out.push('\n');
    }
    out
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}
