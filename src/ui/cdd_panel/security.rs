//! "Security Access (0x27)" configuration bar for the CDD/UDS panel.
//!
//! Runs the RequestSeed -> ComputeKey -> SendKey exchange on a background
//! thread so the egui UI thread is never blocked.

use std::path::PathBuf;
use std::sync::{atomic::AtomicBool, mpsc as std_mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use eframe::egui;
use rfd::FileDialog;
use tokio::sync::mpsc::UnboundedSender;

use crate::isotp::{receive_uds_payload, send_uds_payload};
use crate::script_engine::ScriptController;
use crate::state::{
    decode_uds_summary, SecurityProviderType, SharedStats, UdsLogEntry, WorkerCommand,
};
use crate::uds_security::{
    perform_security_access, PythonProvider, SecurityAccessOutcome, SecurityError, SeedKeyProvider,
    VectorDllProvider,
};
use crate::ui::simulation::SimulationDiagnosticsHandle;
use crate::ui::theme::AppColors;

pub(super) fn render_security_access_panel(
    stats: &Arc<SharedStats>,
    script_ctrl: &Arc<Mutex<ScriptController>>,
    channel: &mut crate::state::ChannelDiagnosticsState,
    channel_id: u8,
    is_running: bool,
    cmd_tx: &UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<&SimulationDiagnosticsHandle>,
    ui: &mut egui::Ui,
) {
    egui::CollapsingHeader::new("Security Access (0x27) — UDS Service 0x27")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(
                    "Provider, SeedKey DLL or Python script, variant and security level for the \
                     RequestSeed / ComputeKey / SendKey exchange.",
                )
                .small()
                .color(AppColors::TEXT_MUTED),
            );
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Provider:").small());
                egui::ComboBox::from_id_salt("security_provider_type")
                    .selected_text(channel.security_provider_type.label())
                    .show_ui(ui, |ui| {
                        for provider in SecurityProviderType::VARIANTS {
                            ui.selectable_value(
                                &mut channel.security_provider_type,
                                provider,
                                provider.label(),
                            );
                        }
                    });
            });

            match channel.security_provider_type {
                SecurityProviderType::VectorDll => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("DLL path:").small());
                        let mut path_text = channel
                            .seed_key_dll_path
                            .as_deref()
                            .map(|path| path.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let path_response = ui.text_edit_singleline(&mut path_text);
                        if path_response.lost_focus() && !path_text.is_empty() {
                            channel.seed_key_dll_path = Some(PathBuf::from(path_text));
                        }
                        if ui.button("Browse…").clicked() {
                            if let Some(path) =
                                FileDialog::new().add_filter("dll", &["dll"]).pick_file()
                            {
                                channel.seed_key_dll_path = Some(path);
                            }
                        }
                        if ui.button("Clear").clicked() {
                            channel.seed_key_dll_path = None;
                        }
                        if channel.seed_key_dll_path.is_none() {
                            ui.label(
                                egui::RichText::new("no Vector DLL selected")
                                    .small()
                                    .color(AppColors::STOP_CORAL),
                            );
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Options:").small());
                        ui.text_edit_singleline(&mut channel.dll_options);
                        ui.label(
                            egui::RichText::new("optional DLL options string")
                                .small()
                                .color(AppColors::TEXT_MUTED),
                        );
                    });
                }
                SecurityProviderType::PythonScript => {
                    ui.label(
                        egui::RichText::new(
                            "Runs the active Python script tab's generate_key(seed, level, variant) function.",
                        )
                        .small()
                        .color(AppColors::TEXT_MUTED),
                    );
                }
            }

            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Variant:").small());
                ui.text_edit_singleline(&mut channel.ecu_variant);
                ui.label(
                    egui::RichText::new("passed to the provider as the key variant")
                        .small()
                        .color(AppColors::TEXT_MUTED),
                );
            });

            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Security level:").small());
                let mut level_text = format!("0x{:02X}", channel.security_level);
                ui.text_edit_singleline(&mut level_text);
                if let Ok(value) = u32::from_str_radix(level_text.trim_start_matches("0x"), 16) {
                    if crate::uds_security::is_valid_seed_level(value) {
                        channel.security_level = value;
                    }
                }
                if !channel.cdd_security_levels.is_empty() {
                    ui.label(
                        egui::RichText::new(format!(
                            "CDD levels: {}",
                            channel
                                .cdd_security_levels
                                .iter()
                                .map(|l| format!("0x{l:02X}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                        .small()
                        .color(AppColors::TEXT_MUTED),
                    );
                }
            });

            ui.add_space(6.0);

            let dll_ready = match channel.security_provider_type {
                SecurityProviderType::VectorDll => channel.seed_key_dll_path.is_some(),
                SecurityProviderType::PythonScript => true,
            };
            let unlock_enabled = is_running && dll_ready;
            let clicked = ui
                .add_enabled(
                    unlock_enabled,
                    egui::Button::new(egui::RichText::new("Unlock ECU").strong()),
                )
                .clicked();
            if !is_running {
                ui.label(
                    egui::RichText::new("start measurement on the main toolbar first")
                        .small()
                        .color(AppColors::TEXT_MUTED),
                );
            } else if !dll_ready {
                ui.label(
                    egui::RichText::new("select a SeedKey provider configuration first")
                        .small()
                        .color(AppColors::TEXT_MUTED),
                );
            }

            if clicked {
                let is_fd = channel.is_fd;
                let (tx_id, _is_extended) = channel.outgoing_request_target();
                let rx_id = channel.resp_id;
                let level = channel.security_level;
                let variant = channel.ecu_variant.clone();
                let options = if channel.dll_options.trim().is_empty() {
                    None
                } else {
                    Some(channel.dll_options.clone())
                };
                let provider_type = channel.security_provider_type;
                let dll_path = channel.seed_key_dll_path.clone();
                let stats = stats.clone();
                let script_ctrl = script_ctrl.clone();
                let cmd_tx = cmd_tx.clone();
                let diagnostics_handle = diagnostics_handle.cloned();

                thread::spawn(move || {
                    run_security_access(
                        channel_id,
                        is_fd,
                        tx_id,
                        rx_id,
                        level,
                        variant,
                        options,
                        provider_type,
                        dll_path,
                        stats,
                        script_ctrl,
                        cmd_tx,
                        diagnostics_handle,
                    );
                });
            }

            if !channel.security_status.is_empty() {
                let color = if channel.security_status.starts_with("Unlocked") {
                    AppColors::PASS_GREEN
                } else if channel.security_status.starts_with("Already") {
                    AppColors::TX_BADGE
                } else {
                    AppColors::STOP_CORAL
                };
                ui.label(
                    egui::RichText::new(&channel.security_status)
                        .strong()
                        .color(color),
                );
            }
        });
}

fn run_security_access(
    channel: u8,
    is_fd: bool,
    tx_id: u32,
    rx_id: u32,
    level: u32,
    variant: String,
    options: Option<String>,
    provider_type: SecurityProviderType,
    dll_path: Option<PathBuf>,
    stats: Arc<SharedStats>,
    script_ctrl: Arc<Mutex<crate::script_engine::ScriptController>>,
    cmd_tx: UnboundedSender<WorkerCommand>,
    diagnostics_handle: Option<SimulationDiagnosticsHandle>,
) {
    let cancel = Arc::new(AtomicBool::new(false));

    let provider: Box<dyn SeedKeyProvider> = match provider_type {
        SecurityProviderType::VectorDll => match dll_path {
            Some(path) => match VectorDllProvider::new(path) {
                Ok(provider) => Box::new(provider) as Box<dyn SeedKeyProvider>,
                Err(error) => {
                    set_security_status(&stats, channel, format!("Failed: {error}"));
                    return;
                }
            },
            None => {
                set_security_status(
                    &stats,
                    channel,
                    "Failed: no SeedKey DLL path selected".into(),
                );
                return;
            }
        },
        SecurityProviderType::PythonScript => {
            Box::new(PythonProvider::new(script_ctrl)) as Box<dyn SeedKeyProvider>
        }
    };

    let (msg_tx, msg_rx) = std_mpsc::sync_channel(512);
    let sub_id = if diagnostics_handle.is_none() {
        match stats.subscribe_script_messages(msg_tx) {
            Ok((sub_id, _dropped)) => Some(sub_id),
            Err(error) => {
                set_security_status(
                    &stats,
                    channel,
                    format!("Failed: CAN message subscription: {error}"),
                );
                return;
            }
        }
    } else {
        None
    };

    let mut send = |pdu: &[u8]| -> Result<(), SecurityError> {
        let result = if let Some(handle) = diagnostics_handle.as_ref() {
            handle.send_uds_payload(cancel.as_ref(), channel, is_fd, tx_id, rx_id, pdu)
        } else {
            send_uds_payload(
                &cmd_tx,
                &stats,
                &cancel,
                channel,
                is_fd,
                tx_id,
                rx_id,
                Some(&msg_rx),
                pdu,
            )
        };
        if result.is_ok() {
            if let Ok(mut diagnostics) = stats.diagnostics.lock() {
                diagnostics.push_log(UdsLogEntry {
                    timestamp_sec: stats.elapsed_sec(),
                    channel,
                    is_request: true,
                    can_id: tx_id,
                    pdu: pdu.to_vec(),
                    summary: decode_uds_summary(pdu, true),
                });
            }
        }
        result.map_err(|e| SecurityError::Transport(e))
    };

    let mut recv = |timeout: Duration| -> Result<Vec<u8>, SecurityError> {
        let result = if let Some(handle) = diagnostics_handle.as_ref() {
            handle.receive_uds_payload(cancel.as_ref(), channel, is_fd, tx_id, rx_id, timeout)
        } else {
            receive_uds_payload(
                &cmd_tx, &stats, &cancel, channel, is_fd, tx_id, rx_id, &msg_rx, timeout,
            )
        };
        if let Ok(ref pdu) = result {
            if let Ok(mut diagnostics) = stats.diagnostics.lock() {
                diagnostics.push_log(UdsLogEntry {
                    timestamp_sec: stats.elapsed_sec(),
                    channel,
                    is_request: false,
                    can_id: rx_id,
                    pdu: pdu.clone(),
                    summary: decode_uds_summary(pdu, false),
                });
            }
        }
        result.map_err(|e| SecurityError::Transport(e))
    };

    let result = perform_security_access(
        provider.as_ref(),
        level,
        &variant,
        options.as_deref(),
        &mut send,
        &mut recv,
        Duration::from_secs(10),
    );

    if let Some(sub_id) = sub_id {
        let _ = stats.unsubscribe_script_messages(sub_id);
    }

    if let Ok(mut diagnostics) = stats.diagnostics.lock() {
        if let Some(state) = diagnostics.channel_state_mut(channel) {
            state.security_status = match &result {
                Ok(SecurityAccessOutcome::AlreadyUnlocked { seed }) => {
                    format!("Already unlocked — all-zero seed ({} B)", seed.len())
                }
                Ok(SecurityAccessOutcome::Unlocked { seed, key }) => {
                    let seed_hex: String = seed
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let key_hex: String = key
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    format!("Unlocked — seed [{seed_hex}], key [{key_hex}]")
                }
                Err(error) => format!("Failed: {error}"),
            };
        }
    }
}

fn set_security_status(stats: &Arc<SharedStats>, channel: u8, status: String) {
    if let Ok(mut diagnostics) = stats.diagnostics.lock() {
        if let Some(state) = diagnostics.channel_state_mut(channel) {
            state.security_status = status;
        }
    }
}
