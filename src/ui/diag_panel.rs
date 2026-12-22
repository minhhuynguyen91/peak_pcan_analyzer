use std::sync::atomic::Ordering;

use eframe::egui::{self, Color32, RichText};

use super::theme::{self, AppColors};
use super::PcanProFdApp;
use crate::cdd::{CddDatabase, CddTransportConfig};
use crate::state::{parse_hex_bytes, DiagnosticsState, UdsServiceEntry, WorkerCommand};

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
    let dark_mode = app.dark_mode;
    let stats = app.stats.clone();
    let cmd_tx = app.cmd_tx.clone();

    ctx.show_viewport_immediate(
    egui::ViewportId::from_hash_of("popup_diagnostics_cdd"),
    egui::ViewportBuilder::default()
    .with_title("Diagnostics Console (CDD / UDS over ISO-TP)")
    .with_inner_size([920.0, 560.0]),
    move |popup_ctx, _class| {
        theme::apply_theme(popup_ctx, dark_mode);

        if is_running {
            popup_ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        if popup_ctx.input(|i| i.viewport().close_requested()) {
            if let Ok(mut guard) = stats.diagnostics.lock() {
                guard.show_window = false;
            }
        }

        let Ok(mut diag) = stats.diagnostics.lock() else {
            return;
        };

        // Top Configuration Bar
        egui::TopBottomPanel::top("diag_top_bar").show(popup_ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("📂 Load .cdd").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Vector CANdelaStudio CDD", &["cdd", "xml"])
                    .pick_file()
                    {
                        match CddDatabase::load_from_path(&path) {
                            Ok(db) => {
                                diag.channel = db.transport.channel;
                                diag.transport = db.transport.clone();
                                diag.req_id = db.transport.req_can_id;
                                diag.resp_id = db.transport.res_can_id;
                                diag.req_id_input = format!("0x{:03X}", diag.req_id);
                                diag.resp_id_input = format!("0x{:03X}", diag.resp_id);
                                diag.is_fd = db.transport.use_can_fd;
                                diag.sync_ids_from_inputs();

                                diag.services = db
                                .services
                                .iter()
                                .map(|s| UdsServiceEntry {
                                    category: s.category.clone(),
                                    name: if s.shortcut_name.is_empty() {
                                        s.name.clone()
                                    } else {
                                        format!("{} [{}]", s.name, s.shortcut_name)
                                    },
                                    request_hex: s.pdu_hex(),
                                    description: s.description.clone(),
                                })
                                .collect();

                                diag.selected_idx = 0;
                                diag.custom_pdu_input = diag
                                .services
                                .first()
                                .map(|first| first.request_hex.clone())
                                .unwrap_or_default();

                                diag.cdd_file_name = db.loaded_file_name;
                                diag.cdd_file_path = db.loaded_file_path;
                            }
                            Err(err) => {
                                stats.set_error(Some(format!("CDD load failed: {err}")));
                            }
                        }
                    }
                }

                if let Some(name) = diag.cdd_file_name.clone() {
                    ui.label(RichText::new(format!("📄 {name}")).color(AppColors::DBC_NAME));
                    if ui
                    .small_button("✕")
                    .on_hover_text("Unload CDD and clear services")
                    .clicked()
                    {
                        diag.cdd_file_name = None;
                        diag.cdd_file_path = None;
                        diag.services.clear();
                        diag.selected_idx = 0;
                        diag.search_query.clear();
                        diag.custom_pdu_input.clear();
                        diag.transport = CddTransportConfig::default();
                    }
                } else {
                    ui.label(
                    RichText::new("No .cdd loaded")
                    .color(AppColors::TEXT_MUTED)
                    .italics(),
                    );
                }

                ui.separator();

                ui.label("Channel:");
                egui::ComboBox::from_id_salt("diag_channel_combo")
                .selected_text(if diag.channel == 1 {
                    "CAN 1 (Ch A)"
                } else {
                    "CAN 2 (Ch B)"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut diag.channel, 1, "CAN 1 (Ch A)");
                    ui.selectable_value(&mut diag.channel, 2, "CAN 2 (Ch B)");
                });

                ui.separator();

                ui.label("Req ID:");
                if ui
                .add(egui::TextEdit::singleline(&mut diag.req_id_input).desired_width(68.0))
                .changed()
                {
                    diag.sync_ids_from_inputs();
                }

                ui.label("Resp ID:");
                if ui
                .add(egui::TextEdit::singleline(&mut diag.resp_id_input).desired_width(68.0))
                .changed()
                {
                    diag.sync_ids_from_inputs();
                }

                ui.checkbox(&mut diag.is_fd, "CAN FD");
            });
            ui.add_space(4.0);
        });

        // Left Panel: CDD / UDS Service Tree
        egui::SidePanel::left("diag_service_tree_panel")
        .resizable(true)
        .default_width(310.0)
        .min_width(240.0)
        .show(popup_ctx, |ui| {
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
            ui.separator();

            if diag.cdd_file_name.is_none() {
                ui.vertical_centered(|ui| {
                    ui.add_space(36.0);
                    ui.label(
                    RichText::new("No .cdd file loaded")
                    .color(AppColors::TEXT_MUTED)
                    .strong(),
                    );
                    ui.add_space(4.0);
                    ui.label(
                    RichText::new("Click \"Load .cdd\" to list parsed UDS services.")
                    .small()
                    .color(AppColors::TEXT_MUTED),
                    );
                });
            } else if diag.services.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(36.0);
                    ui.label(
                    RichText::new("No active UDS services found in CDD.")
                    .color(AppColors::TEXT_MUTED),
                    );
                });
            } else {
                egui::ScrollArea::vertical()
                .id_salt("diag_tree_scroll")
                .show(ui, |ui| {
                    render_service_tree(&mut diag, is_running, &cmd_tx, ui);
                });
            }
        });

        // Central Panel: Request Composer + UDS Response Console
        egui::CentralPanel::default().show(popup_ctx, |ui| {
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
                .color(if is_running { Color32::WHITE } else { Color32::GRAY }),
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
                    send_current_uds_request(&diag, &cmd_tx);
                }
                if ui.button("🗑 Clear Console").clicked() {
                    diag.log.clear();
                }
            });
            ui.separator();
            ui.label(RichText::new("Diagnostic Console (Requests & Decoded Responses)").strong());
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
            .id_salt("diag_console_scroll")
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for entry in &diag.log {
                    let (tag, color) = if entry.is_request {
                        ("REQ ->", AppColors::TX_BADGE)
                    } else if entry.pdu.first() == Some(&0x7F) {
                        ("NRC <-", AppColors::STOP_CORAL)
                    } else {
                        ("POS <-", AppColors::PASS_GREEN)
                    };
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
                        RichText::new(format!(
                        "Payload ({} B): {hex_str}",
                        entry.pdu.len()
                        ))
                        .monospace()
                        .color(AppColors::TEXT_PRIMARY),
                        );
                    });
                }
            });
        });
    },
    );
}
fn render_service_tree(
diag: &mut DiagnosticsState,
is_running: bool,
cmd_tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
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
                    let resp = ui.selectable_label(selected, &svc.name);
                    if resp.clicked() {
                        diag.selected_idx = idx;
                        diag.custom_pdu_input = svc.request_hex.clone();
                    }
                    if resp.double_clicked() && is_running {
                        diag.selected_idx = idx;
                        diag.custom_pdu_input = svc.request_hex.clone();
                        send_current_uds_request(diag, cmd_tx);
                    }
                });
            }
        });
    }
}
fn send_current_uds_request(
diag: &DiagnosticsState,
cmd_tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
) {
    let pdu = parse_hex_bytes(&diag.custom_pdu_input);
    if pdu.is_empty() {
        return;
    }
    let _ = cmd_tx.send(WorkerCommand::SendUdsRequest {
        channel: diag.channel,
        req_id: diag.req_id,
        is_extended: diag.is_extended,
        is_fd: diag.is_fd,
        pdu,
        transport: diag.transport.clone(),
    });
}