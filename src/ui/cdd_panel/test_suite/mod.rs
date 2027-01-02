//! CANdelaStudio Lite test-queue editor and runner integration.
//!
//! The queue is editable in-place, runs in a background thread through the
//! normal worker/ISO-TP pipeline, and publishes results to
//! [`crate::cdd::uds_test::TestRunHandle`] so the UI stays responsive.

mod help;
mod queue;
mod results;
mod runner;
mod sequence_editor;
mod services_panel;

use std::sync::{Arc, Mutex};

use eframe::egui;
use tokio::sync::mpsc::UnboundedSender;

use crate::cdd::uds_test::TestSuiteRunMode;
use crate::script_engine::ScriptController;
use crate::state::{
    ChannelDiagnosticsState, SecurityProviderType, SharedStats, UdsAddressing, WorkerCommand,
};
use crate::ui::simulation::SimulationDiagnosticsHandle;
use crate::ui::theme::AppColors;

pub fn render_test_suite_panel(
    diag: &mut ChannelDiagnosticsState,
    ui: &mut egui::Ui,
    stats: &Arc<SharedStats>,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    script_ctrl: &Arc<Mutex<ScriptController>>,
    is_simulation: bool,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
) {
    let running = diag.test_run.is_running();
    let results = diag.test_run.snapshot_results();
    if !running {
        diag.test_results = results.clone();
        if let Some(error) = diag.test_run.take_error() {
            diag.test_run_error = error;
        }
    }

    render_header(diag, ui, results.len());
    ui.add_space(4.0);
    render_toolbar(
        diag,
        ui,
        stats,
        cmd_tx,
        script_ctrl,
        running,
        is_simulation,
        diagnostics_handle,
    );
    help::render(diag, ui);
    ui.separator();

    services_panel::render(diag, ui);

    egui::CentralPanel::default().show_inside(ui, |ui| {
        queue::render(diag, ui, &results, running);
        sequence_editor::render(diag, ui);
        if !results.is_empty() || running {
            results::render(ui, &results);
        }
    });
}

fn render_header(diag: &ChannelDiagnosticsState, ui: &mut egui::Ui, result_count: usize) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("CANdelaStudio Lite - Test Sequence")
                .strong()
                .size(15.0),
        );
        ui.separator();
        ui.label(format!("{} queued", diag.test_queue.len()));
        ui.separator();
        ui.label(format!("{result_count} results"));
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
}

fn render_toolbar(
    diag: &mut ChannelDiagnosticsState,
    ui: &mut egui::Ui,
    stats: &Arc<SharedStats>,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    script_ctrl: &Arc<Mutex<ScriptController>>,
    running: bool,
    is_simulation: bool,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
) {
    ui.horizontal_wrapped(|ui| {
        let can_run_suite = !running;
        let disabled_tip = if is_simulation {
            "UDS Test Suite is not available in simulation yet"
        } else {
            "Test suite is already running"
        };
        if ui
            .add_enabled(can_run_suite, egui::Button::new("Run Selected"))
            .on_disabled_hover_text(disabled_tip)
            .clicked()
            && can_run_suite
        {
            runner::start_run(
                diag,
                Arc::clone(stats),
                cmd_tx,
                script_ctrl,
                diag.test_suite_selected_row,
                diagnostics_handle.cloned(),
            );
        }
        if ui
            .add_enabled(can_run_suite, egui::Button::new("Run All Enabled"))
            .on_disabled_hover_text(disabled_tip)
            .clicked()
            && can_run_suite
        {
            runner::start_run(
                diag,
                Arc::clone(stats),
                cmd_tx,
                script_ctrl,
                None,
                diagnostics_handle.cloned(),
            );
        }
        if ui.add_enabled(running, egui::Button::new("Stop")).clicked() {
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
            runner::export_html(diag);
        }
        if ui
            .selectable_label(diag.test_suite_show_help, "? Help")
            .on_hover_text(
                "Open UDS Test Suite guide, execution steps, and Security Access (0x27) usage",
            )
            .clicked()
        {
            diag.test_suite_show_help = !diag.test_suite_show_help;
        }

        ui.separator();
        ui.label(
            egui::RichText::new("Mode:")
                .size(11.0)
                .color(AppColors::TEXT_MUTED),
        );
        egui::ComboBox::from_id_salt("test_suite_run_mode")
            .selected_text(diag.test_suite_run_mode.label())
            .show_ui(ui, |ui| {
                for mode in [
                    TestSuiteRunMode::PrAndPossibleNrcs,
                    TestSuiteRunMode::PrOnly,
                    TestSuiteRunMode::PossibleNrcsOnly,
                    TestSuiteRunMode::QueueOnly,
                ] {
                    ui.selectable_value(&mut diag.test_suite_run_mode, mode, mode.label());
                }
            });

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
}
