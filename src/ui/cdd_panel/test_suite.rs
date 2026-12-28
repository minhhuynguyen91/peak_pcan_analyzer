//! CANdelaStudio Lite test-queue editor and runner integration.
//!
//! The queue is editable in-place, runs in a background thread through the
//! normal worker/ISO-TP pipeline, and publishes results to
//! [`crate::cdd::uds_test::TestRunHandle`] so the UI stays responsive.

use std::path::Path;
use std::sync::{Arc, Mutex};

use eframe::egui;
use egui_extras::{Column, TableBuilder};
use tokio::sync::mpsc::UnboundedSender;

use crate::cdd::uds_test::{
    run_uds_sequence, TestStepStatus, UdsTestResult, UdsTestStep, UdsTestTransport,
};
use crate::export::uds_report::{export_uds_html_report, ReportMetadata};
use crate::script_engine::ScriptController;
use crate::state::{ChannelDiagnosticsState, SecurityProviderType, SharedStats, UdsAddressing, WorkerCommand};
use crate::uds_security::{PythonProvider, SeedKeyProvider, VectorDllProvider};
use crate::ui::theme::AppColors;

enum RowAction {
    SetEnabled(usize, bool),
    SetPayload(usize, String),
    Remove(usize),
    Move(usize, isize),
    Select(usize),
}

fn provider_for(
    provider_type: SecurityProviderType,
    dll_path: Option<&Path>,
    script_ctrl: Arc<Mutex<ScriptController>>,
) -> Option<Box<dyn SeedKeyProvider>> {
    match provider_type {
        SecurityProviderType::VectorDll => dll_path
            .and_then(|path| VectorDllProvider::new(path.to_path_buf()).ok())
            .map(|provider| Box::new(provider) as Box<dyn SeedKeyProvider>),
        SecurityProviderType::PythonScript => {
            Some(Box::new(PythonProvider::new(script_ctrl)))
        }
    }
}

fn alloc_step_id(queue: &[UdsTestStep]) -> u64 {
    queue
        .iter()
        .map(|step| step.id)
        .max()
        .map(|max| max + 1)
        .unwrap_or(1)
}

fn add_service_step(
    diag: &mut ChannelDiagnosticsState,
    service_name: &str,
    request_hex: &str,
) {
    let pdu = crate::state::parse_hex_bytes(request_hex);
    if pdu.is_empty() {
        return;
    }
    let Some(mut step) = UdsTestStep::from_pdu(service_name, &pdu, true) else {
        return;
    };
    step.id = alloc_step_id(&diag.test_queue);
    let duplicate = diag.test_queue.iter().any(|existing| {
        existing.sid == step.sid
            && existing.sub_id == step.sub_id
            && existing.did_or_routine == step.did_or_routine
            && existing.payload_hex.eq_ignore_ascii_case(&step.payload_hex)
    });
    if duplicate {
        if let Some(existing) = diag.test_queue.iter_mut().find(|existing| {
            existing.sid == step.sid
                && existing.sub_id == step.sub_id
                && existing.did_or_routine == step.did_or_routine
                && existing.payload_hex.eq_ignore_ascii_case(&step.payload_hex)
        }) {
            existing.enabled = true;
        }
        return;
    }
    diag.test_queue.push(step);
}

fn start_run(
    diag: &mut ChannelDiagnosticsState,
    stats: Arc<SharedStats>,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    script_ctrl: &Arc<Mutex<ScriptController>>,
    from_row: Option<usize>,
) {
    let selected = diag.test_suite_selected_row;
    let mut steps: Vec<UdsTestStep> = diag.test_queue.clone();
    if let Some(start) = from_row.or(selected) {
        steps = steps.into_iter().skip(start).collect();
    }
    steps.retain(|step| step.enabled);
    if steps.is_empty() {
        *diag.export_status.lock().unwrap() = "No enabled test steps to run.".to_string();
        return;
    }

    diag.test_run.reset();
    diag.test_results.clear();
    diag.test_run_error.clear();

    let handle = diag.test_run.clone();
    let cmd_tx = cmd_tx.clone();
    let script_ctrl = Arc::clone(script_ctrl);
    let channel = diag.transport.channel;

    std::thread::spawn(move || {
        let mut config = || -> UdsTestTransport {
            let Ok(diag) = stats.diagnostics.lock() else {
                return UdsTestTransport::default();
            };
            let Some(state) = diag.channel_state(channel) else {
                return UdsTestTransport::default();
            };
            let mut transport = state.transport.clone();
            transport.use_can_fd = state.is_fd;
            UdsTestTransport::new(
                state.transport.channel,
                state.req_id,
                state.resp_id,
                state.transport.func_can_id,
                state.is_extended,
                state.is_fd,
                state.uds_addressing,
                transport,
                state.security_level,
                state.ecu_variant.clone(),
                if state.dll_options.trim().is_empty() {
                    None
                } else {
                    Some(state.dll_options.clone())
                },
            )
        };

        let mut provider_factory = || {
            let Ok(diag) = stats.diagnostics.lock() else {
                return None;
            };
            let Some(state) = diag.channel_state(channel) else {
                return None;
            };
            provider_for(
                state.security_provider_type,
                state.seed_key_dll_path.as_deref(),
                Arc::clone(&script_ctrl),
            )
        };

        run_uds_sequence(steps, &stats, &cmd_tx, &mut config, &mut provider_factory, &handle);
    });
}

fn build_report_metadata(diag: &ChannelDiagnosticsState) -> ReportMetadata {
    let cdd_filename = diag
        .cdd_file_name
        .clone()
        .or_else(|| {
            diag.cdd_file_path
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().to_string())
        });
    let dll_filename = diag
        .seed_key_dll_path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().to_string());
    let addressing = match diag.uds_addressing {
        UdsAddressing::Physical => "Physical".to_string(),
        UdsAddressing::Functional => "Functional".to_string(),
    };
    let mut transport = diag.transport.clone();
    transport.use_can_fd = diag.is_fd;

    ReportMetadata::new(
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        env!("CARGO_PKG_VERSION").to_string(),
        diag.transport.channel,
        cdd_filename,
        dll_filename,
        diag.req_id,
        diag.resp_id,
        transport.func_can_id,
        addressing,
        diag.is_fd,
        transport.brs,
        diag.tester_present.enabled,
        format!("0x{:02X}", diag.tester_present.subfunction as u8),
        diag.tester_present.interval_ms,
        transport,
    )
}

fn export_html(
    diag: &mut ChannelDiagnosticsState,
) {
    let results = diag.test_run.snapshot_results();
    if results.is_empty() {
        *diag.export_status.lock().unwrap() = "No results to export.".to_string();
        return;
    }

    let metadata = build_report_metadata(diag);
    let default_name = format!(
        "uds_report_{}.html",
        chrono::Local::now().format("%Y%m%d_%H%M%S")
    );
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(default_name)
        .add_filter("HTML report", &["html"])
        .save_file()
    else {
        return;
    };

    let status = Arc::clone(&diag.export_status);
    *status.lock().unwrap() = format!("Exporting report to {}...", path.display());
    let metadata = metadata.clone();
    let results = results.clone();
    std::thread::spawn(move || {
        match export_uds_html_report(&path, &metadata, &results) {
            Ok(()) => {
                let _ = status.lock().map(|mut value| {
                    *value = format!("Report exported: {}", path.display())
                });
            }
            Err(error) => {
                let _ = status.lock().map(|mut value| {
                    *value = format!("Export failed: {error}")
                });
            }
        }
    });
}

fn apply_row_actions(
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

pub fn render_test_suite_panel(
    diag: &mut ChannelDiagnosticsState,
    ui: &mut egui::Ui,
    stats: &Arc<SharedStats>,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    script_ctrl: &Arc<Mutex<ScriptController>>,
) {
    let running = diag.test_run.is_running();
    let results = diag.test_run.snapshot_results();
    if !running {
        diag.test_results = results.clone();
        if let Some(error) = diag.test_run.take_error() {
            diag.test_run_error = error;
        }
    }

    // Header + Metadata
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("CANdelaStudio Lite - Test Sequence")
                .strong()
                .size(15.0),
        );
        ui.separator();
        ui.label(format!("{} queued", diag.test_queue.len()));
        ui.separator();
        ui.label(format!("{} results", results.len()));
        ui.separator();

        let cdd = diag
            .cdd_file_name
            .clone()
            .or_else(|| {
                diag.cdd_file_path
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().to_string())
            })
            .unwrap_or_else(|| "not loaded".to_string());
        let provider = match diag.security_provider_type {
            SecurityProviderType::VectorDll => diag
                .seed_key_dll_path
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "Vector DLL not selected".to_string()),
            SecurityProviderType::PythonScript => "Python callback".to_string(),
        };
        ui.label(
            egui::RichText::new(format!(
                "CDD: {cdd} | Provider: {provider} | Req/Resp: 0x{:03X}/0x{:03X} | Func: 0x{:03X} | {} | {} | BRS: {} | TP: {}",
                diag.req_id,
                diag.resp_id,
                diag.transport.func_can_id,
                if diag.uds_addressing == UdsAddressing::Physical {
                    "Physical"
                } else {
                    "Functional"
                },
                if diag.is_fd { "CAN FD" } else { "CAN" },
                if diag.transport.brs { "on" } else { "off" },
                if diag.tester_present.enabled {
                    format!(
                        "active (0x{:02X}, {} ms)",
                        diag.tester_present.subfunction as u8,
                        diag.tester_present.interval_ms
                    )
                } else {
                    "disabled".to_string()
                },
            ))
            .size(11.0)
            .color(AppColors::TEXT_MUTED),
        );
    });
    ui.add_space(4.0);

    // Run Toolbar
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(!running, egui::Button::new("Run Selected"))
            .clicked()
        {
            start_run(diag, Arc::clone(stats), cmd_tx, script_ctrl, diag.test_suite_selected_row);
        }
        if ui
            .add_enabled(!running, egui::Button::new("Run All Enabled"))
            .clicked()
        {
            start_run(diag, Arc::clone(stats), cmd_tx, script_ctrl, None);
        }
        if ui
            .add_enabled(running, egui::Button::new("Stop"))
            .clicked()
        {
            diag.test_run.request_stop();
            diag.test_run_error.clear();
        }
        if ui
            .add_enabled(!running, egui::Button::new("Clear Results"))
            .clicked()
        {
            diag.test_run.reset();
            diag.test_results.clear();
            diag.test_run_error.clear();
        }
        if ui.button("Export HTML Report").clicked() {
            export_html(diag);
        }

        ui.separator();

        if running {
            let current = diag.test_run.current_step();
            ui.spinner();
            ui.label(
                egui::RichText::new(format!(
                    "Running{}",
                    current
                        .as_ref()
                        .map(|step| format!(" - {} ({})", step.service_name, step.target_label()))
                        .unwrap_or_default()
                ))
                .color(AppColors::PASS_GREEN),
            );
        } else if !diag.test_run_error.is_empty() {
            ui.label(egui::RichText::new(&diag.test_run_error).color(AppColors::STOP_CORAL));
        } else if let Ok(status) = diag.export_status.lock() {
            if !status.is_empty() {
                ui.label(egui::RichText::new(status.as_str()).size(11.0));
            }
        }
    });

    ui.separator();

    // Left Panel: CD&D Services (uses show_inside for clean height filling in egui 0.31)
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

            ui.push_id("cdd_services_table", |ui| {
                TableBuilder::new(ui)
                    .striped(true)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::exact(28.0))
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

    // Right Area: Test Queue
    egui::CentralPanel::default().show_inside(ui, |ui| {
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
        let mut latest: std::collections::HashMap<u64, &UdsTestResult> =
            std::collections::HashMap::new();
        for result in &results {
            latest.insert(result.step.id, result);
        }
        let current_id = diag.test_run.current_step().map(|step| step.id);
        let mut actions: Vec<RowAction> = Vec::new();

        ui.push_id("uds_test_queue_table", |ui| {
            TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::exact(28.0))
                .column(Column::exact(28.0))
                .column(Column::initial(190.0).at_least(110.0).clip(true))
                .column(Column::remainder().at_least(130.0).clip(true))
                .column(Column::exact(88.0))
                .column(Column::exact(106.0))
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
                                let status_text = if running && current_id == Some(step.id) {
                                    "Running...".to_string()
                                } else if let Some(result) = latest.get(&step.id) {
                                    match &result.status {
                                        TestStepStatus::Pass => "PASS".to_string(),
                                        TestStepStatus::FailNrc(nrc, _) => {
                                            format!("NRC 0x{nrc:02X}")
                                        }
                                        TestStepStatus::Timeout => "TIMEOUT".to_string(),
                                        TestStepStatus::Error(_) => "ERROR".to_string(),
                                    }
                                } else {
                                    "Queued".to_string()
                                };
                                let color = if running && current_id == Some(step.id) {
                                    AppColors::PASS_GREEN
                                } else {
                                    match latest.get(&step.id).map(|result| &result.status) {
                                        Some(TestStepStatus::Pass) => AppColors::PASS_GREEN,
                                        Some(TestStepStatus::FailNrc(_, _))
                                        | Some(TestStepStatus::Timeout)
                                        | Some(TestStepStatus::Error(_)) => AppColors::STOP_CORAL,
                                        None => AppColors::TEXT_MUTED,
                                    }
                                };
                                ui.label(egui::RichText::new(status_text).color(color));
                            });
                            row.col(|ui| {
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
                                            index + 1 < queue.len(),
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
                                    .small_button(
                                        egui::RichText::new("X").color(AppColors::STOP_CORAL),
                                    )
                                    .clicked()
                                {
                                    actions.push(RowAction::Remove(index));
                                }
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
    });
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
    fn alloc_step_id_uses_max_plus_one() {
        assert_eq!(alloc_step_id(&[]), 1);
        assert_eq!(
            alloc_step_id(&[step(1, "10 03", true), step(3, "10 06", false)]),
            4
        );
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
        ];
        let (updated, selected) = apply_row_actions(queue, &actions);

        assert_eq!(selected, None);
        assert_eq!(updated.len(), 2);
        assert_eq!(updated[0].id, 2);
        assert!(!updated[0].enabled);
        assert_eq!(updated[0].payload_hex, "10 06");
        assert_eq!(updated[1].id, 1);
        assert!(updated[1].enabled);
        assert_eq!(updated[1].payload_hex, "10 06 AA");
    }
}
