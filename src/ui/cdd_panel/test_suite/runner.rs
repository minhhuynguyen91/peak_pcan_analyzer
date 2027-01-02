use std::path::Path;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc::UnboundedSender;

use crate::cdd::uds_test::{
    expand_steps_with_preconditions, run_uds_sequence, SequencePreconditions, UdsTestStep,
    UdsTestTransport,
};
use crate::export::uds_report::{export_uds_html_report, ReportMetadata};
use crate::script_engine::ScriptController;
use crate::state::{
    ChannelDiagnosticsState, SecurityProviderType, SharedStats, UdsAddressing, WorkerCommand,
};
use crate::uds_security::{PythonProvider, SeedKeyProvider, VectorDllProvider};
use crate::ui::simulation::SimulationDiagnosticsHandle;

fn provider_for(
    provider_type: SecurityProviderType,
    dll_path: Option<&Path>,
    script_ctrl: Arc<Mutex<ScriptController>>,
) -> Option<Box<dyn SeedKeyProvider>> {
    match provider_type {
        SecurityProviderType::VectorDll => dll_path
            .and_then(|path| VectorDllProvider::new(path.to_path_buf()).ok())
            .map(|provider| Box::new(provider) as Box<dyn SeedKeyProvider>),
        SecurityProviderType::PythonScript => Some(Box::new(PythonProvider::new(script_ctrl))),
    }
}

pub(super) fn start_run(
    diag: &mut ChannelDiagnosticsState,
    stats: Arc<SharedStats>,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    script_ctrl: &Arc<Mutex<ScriptController>>,
    from_row: Option<usize>,
    diagnostics_handle: Option<SimulationDiagnosticsHandle>,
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

    let steps = expand_steps_with_preconditions(
        &steps,
        diag.test_suite_run_mode,
        &SequencePreconditions::disabled(),
    );

    diag.test_run.reset();
    diag.test_results.clear();
    diag.test_run_error.clear();

    let handle = diag.test_run.clone();
    let diagnostics_handle_for_thread = diagnostics_handle.clone();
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

        run_uds_sequence(
            steps,
            &stats,
            &cmd_tx,
            &mut config,
            &mut provider_factory,
            &handle,
            diagnostics_handle_for_thread
                .as_ref()
                .map(|h| h as &dyn crate::isotp::IsoTpTransport),
        );
    });
}

fn build_report_metadata(diag: &ChannelDiagnosticsState) -> ReportMetadata {
    let cdd_filename = diag.cdd_file_name.clone().or_else(|| {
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
        chrono::Local::now()
            .format("%Y-%m-%d %H:%M:%S%.3f")
            .to_string(),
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

pub(super) fn export_html(diag: &mut ChannelDiagnosticsState) {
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
    std::thread::spawn(
        move || match export_uds_html_report(&path, &metadata, &results) {
            Ok(()) => {
                let _ = status
                    .lock()
                    .map(|mut value| *value = format!("Report exported: {}", path.display()));
            }
            Err(error) => {
                let _ = status
                    .lock()
                    .map(|mut value| *value = format!("Export failed: {error}"));
            }
        },
    );
}
