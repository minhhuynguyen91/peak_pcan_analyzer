use std::time::Instant;

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};

use super::theme::AppColors;
use super::PcanProFdApp;
use crate::replay::{feed_bus_stats, load_trace_file, ReplayFrame};
use crate::session::SessionConfig;
use crate::state::{ChannelProtocol, WorkerCommand};

pub fn render_toolbar(app: &mut PcanProFdApp, ctx: &egui::Context, is_running: bool) {
    let panel_bg = if app.dark_mode {
        Color32::from_rgb(24, 26, 31)
    } else {
        Color32::from_rgb(242, 244, 248)
    };

    let border_color = if app.dark_mode {
        Color32::from_rgb(46, 50, 58)
    } else {
        Color32::from_rgb(210, 215, 224)
    };

    egui::TopBottomPanel::top("canoe_analysis_ribbon")
        .frame(
            egui::Frame::new()
                .fill(panel_bg)
                .inner_margin(Margin::symmetric(12, 8))
                .stroke(Stroke::new(1.0_f32, border_color)),
        )
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            ui.spacing_mut().button_padding = Vec2::new(10.0, 5.0);

            render_top_header(app, ui, is_running);
            ui.add_space(4.0);
            render_control_and_channel_deck(app, ui, is_running);
        });
}

/// Top bar: Brand title, live status badge, mode pill toggle, and file/theme utilities
fn render_top_header(app: &mut PcanProFdApp, ui: &mut egui::Ui, is_running: bool) {
    ui.horizontal_wrapped(|ui| {
        // Brand & Title
        ui.label(
            RichText::new("PCAN-USB Pro FD")
                .size(16.0)
                .strong()
                .color(if app.dark_mode {
                    Color32::from_rgb(235, 240, 248)
                } else {
                    Color32::from_rgb(25, 30, 38)
                }),
        );
        ui.label(
            RichText::new("ANALYSIS")
                .size(11.0)
                .strong()
                .color(Color32::from_rgb(120, 130, 145)),
        );

        // Live Status Pill Badge
        render_status_badge(app, ui, is_running);

        ui.separator();

        // Segmented Mode Selector
        let pill_bg = if app.dark_mode {
            Color32::from_rgb(34, 37, 44)
        } else {
            Color32::from_rgb(225, 229, 236)
        };

        egui::Frame::new()
            .fill(pill_bg)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(4, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.selectable_value(&mut app.offline_mode, false, "🔌 Live Hardware");
                    ui.add_enabled_ui(!is_running, |ui| {
                        ui.selectable_value(&mut app.offline_mode, true, "📁 Offline Log");
                    });
                });
            });

        if ui
            .add_enabled(
                !is_running,
                egui::Button::new("📂 Open Trace").corner_radius(CornerRadius::same(5)),
            )
            .on_hover_text("Load an ASC or CSV trace for offline inspection")
            .clicked()
        {
            open_offline_trace(app);
        }

        let is_streaming = app
            .stats
            .is_streaming_to_disk
            .load(std::sync::atomic::Ordering::Relaxed);
        let record_text = if is_streaming {
            RichText::new("⏹ Stop BLF").color(AppColors::stop_coral(app.dark_mode))
        } else {
            RichText::new("⏺ Record to BLF")
        };
        if ui
            .add(
                egui::Button::new(record_text)
                    .selected(is_streaming)
                    .corner_radius(CornerRadius::same(5)),
            )
            .on_hover_text("Stream captured frames directly to a .blf file on disk")
            .clicked()
        {
            if is_streaming {
                app.stats.stop_blf_streaming();
            } else if let Some(path) = rfd::FileDialog::new()
                .set_file_name("capture.blf")
                .add_filter("Vector BLF", &["blf"])
                .save_file()
            {
                if let Err(err) = app.stats.start_blf_streaming(path) {
                    app.stats.set_error(Some(err));
                }
            }
        }

        render_panels_selector(app, ui);

        ui.separator();

        // Session Config & Theme Controls (wrapped cleanly on narrow windows)
        if ui
            .add(egui::Button::new("💾 Save Config").corner_radius(CornerRadius::same(5)))
            .clicked()
        {
            if let Some(path) = rfd::FileDialog::new()
                .set_file_name("can_session.json")
                .add_filter("CAN Session Config", &["json"])
                .save_file()
            {
                let cfg = SessionConfig::from_app(app);
                if let Err(err) = cfg.save_to_path(&path) {
                    app.stats.set_error(Some(err));
                }
            }
        }

        if ui
            .add_enabled(
                !is_running,
                egui::Button::new("📂 Load Config").corner_radius(CornerRadius::same(5)),
            )
            .clicked()
        {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("CAN Session Config", &["json"])
                .pick_file()
            {
                match SessionConfig::load_from_path(&path) {
                    Ok(cfg) => match cfg.apply_to_app(app) {
                        Ok(()) => app.stats.set_error(None),
                        Err(err) => app.stats.set_error(Some(err)),
                    },
                    Err(err) => app.stats.set_error(Some(err)),
                }
            }
        }

        let theme_label = if app.dark_mode { "☀ Light" } else { "🌙 Dark" };
        if ui
            .add(egui::Button::new(theme_label).corner_radius(CornerRadius::same(5)))
            .on_hover_text("Switch color theme")
            .clicked()
        {
            app.dark_mode = !app.dark_mode;
            if let Ok(mut guard) = app.trace_ui.lock() {
                guard.dark_mode = app.dark_mode;
            }
        }
    });
}

/// Panels selector: lists every loaded/imported panel by title, flags open
/// popups with `[Open]`, and opens the selected panel's popup window in Run
/// Mode. Also provides "Import Panel..." (via `.panel.json`) and "+ New Panel"
/// (Design Mode) actions.
fn render_panels_selector(app: &mut PcanProFdApp, ui: &mut egui::Ui) {
    let active_idx = app.active_panel_idx;
    let selected_title = if app.panels.is_empty() {
        "No Panels".to_string()
    } else {
        app.panels
            .get(active_idx)
            .map(|p| p.lock().unwrap().title.clone())
            .unwrap_or_else(|| "Panels".to_string())
    };

    // Snapshot panel metadata so the popup closure can mutate `app` freely.
    let panels: Vec<(usize, u64, String, bool)> = app
        .panels
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let p = p.lock().unwrap();
            let is_open = app
                .panel_windows
                .get(&p.id)
                .map(|w| w.lock().unwrap().is_open)
                .unwrap_or(false);
            (i, p.id, p.title.clone(), is_open)
        })
        .collect();

    egui::ComboBox::from_id_salt("toolbar_panels_combo")
        .selected_text(selected_title)
        .width(220.0)
        .show_ui(ui, |ui| {
            for (i, panel_id, title, is_open) in &panels {
                let label = if *is_open {
                    format!("{title}  [Open]")
                } else {
                    title.clone()
                };
                if ui.selectable_label(*i == active_idx, label).clicked() {
                    app.active_panel_idx = *i;
                    app.open_panel(*panel_id);
                    if let Some(state) = app.panel_windows.get(panel_id) {
                        state.lock().unwrap().design_mode = false;
                    }
                }
            }
            ui.separator();
            if ui.button("+ Create New Panel").clicked() {
                let new_id = app.create_panel(true);
                if let Some(transient) = app.panel_editor_transient.get(&new_id) {
                    transient.lock().unwrap().selected_widget = None;
                }
            }
            if ui.button("Import Panel...").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Panel JSON", &["panel.json", "json"])
                    .pick_file()
                {
                    let _ = app.import_panel_from_path(&path);
                }
            }
        });
    ui.separator();
    if ui.button("Env Vars").clicked() {
        app.show_env_vars_window = true;
    }
}

/// Bottom deck: Measurement execution controls + stacked hardware channel cards with breakline
fn render_control_and_channel_deck(app: &mut PcanProFdApp, ui: &mut egui::Ui, is_running: bool) {
    let card_bg = if app.dark_mode {
        Color32::from_rgb(31, 34, 40)
    } else {
        Color32::WHITE
    };

    let card_stroke = Stroke::new(
        1.0_f32,
        if app.dark_mode {
            Color32::from_rgb(50, 55, 64)
        } else {
            Color32::from_rgb(215, 220, 228)
        },
    );

    // 1. EXECUTION & TX CONTROL CARD
    egui::Frame::new()
        .fill(card_bg)
        .stroke(card_stroke)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let can_start =
                    !app.offline_mode && !is_running && (app.can1_enabled || app.can2_enabled);

                let start_btn = egui::Button::new(
                    RichText::new("▶ Start")
                        .strong()
                        .color(if can_start {
                            Color32::WHITE
                        } else {
                            Color32::from_rgb(130, 135, 140)
                        }),
                )
                .fill(if can_start {
                    AppColors::START_GREEN
                } else {
                    Color32::from_rgb(45, 52, 48)
                })
                .corner_radius(CornerRadius::same(5));

                if ui.add_enabled(can_start, start_btn).clicked() {
                    app.stats.set_error(None);
                    let _ = app.cmd_tx.send(WorkerCommand::StartMeasurement {
                        can1_enabled: app.can1_enabled,
                        can2_enabled: app.can2_enabled,
                        can1_protocol: app.can1_protocol,
                        can2_protocol: app.can2_protocol,
                        lin1_bitrate: app.lin1_bitrate,
                        lin2_bitrate: app.lin2_bitrate,
                        can1_arb_bitrate: parse_can_arb_bitrate(&app.can1_bitrate),
                        can1_data_bitrate: parse_can_data_bitrate(&app.can1_bitrate),
                        can2_arb_bitrate: parse_can_arb_bitrate(&app.can2_bitrate),
                        can2_data_bitrate: parse_can_data_bitrate(&app.can2_bitrate),
                    });
                    app.start_time = Some(Instant::now());
                }

                let stop_btn = egui::Button::new(
                    RichText::new("⏹ Stop")
                        .strong()
                        .color(if is_running {
                            Color32::WHITE
                        } else {
                            Color32::from_rgb(130, 135, 140)
                        }),
                )
                .fill(if is_running {
                    AppColors::STOP_RED
                } else {
                    Color32::from_rgb(60, 44, 46)
                })
                .corner_radius(CornerRadius::same(5));

                if ui.add_enabled(is_running, stop_btn).clicked() {
                    let _ = app.cmd_tx.send(WorkerCommand::StopMeasurement);
                    app.start_time = None;
                }

                ui.separator();

                // Quick Test Frame Triggers
                let tx1_ready = !app.offline_mode
                    && is_running
                    && app.can1_enabled
                    && app.can1_protocol == ChannelProtocol::Can;

                if ui
                    .add_enabled(
                        tx1_ready,
                        egui::Button::new("📤 TX 1 (0x101)").corner_radius(CornerRadius::same(5)),
                    )
                    .on_hover_text("Transmit test frame 0x101 on Channel A")
                    .clicked()
                {
                    let _ = app.cmd_tx.send(WorkerCommand::SendTestFrame { channel: 1 });
                }

                let tx2_ready = !app.offline_mode
                    && is_running
                    && app.can2_enabled
                    && app.can2_protocol == ChannelProtocol::Can;

                if ui
                    .add_enabled(
                        tx2_ready,
                        egui::Button::new("📤 TX 2 (0x102)").corner_radius(CornerRadius::same(5)),
                    )
                    .on_hover_text("Transmit test frame 0x102 on Channel B")
                    .clicked()
                {
                    let _ = app.cmd_tx.send(WorkerCommand::SendTestFrame { channel: 2 });
                }

                if app.offline_mode {
                    ui.separator();
                    ui.label(
                        RichText::new("ℹ Offline inspection active — hardware TX disabled")
                            .size(12.0)
                            .color(Color32::from_rgb(110, 175, 235)),
                    );
                }
            });
        });

    ui.separator();

    // 2. CHANNEL A & CHANNEL B HARDWARE CARDS (stacked horizontally)
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!is_running && !app.offline_mode, |ui| {
            render_channel_card(
                ui,
                card_bg,
                card_stroke,
                "Ch A",
                &mut app.can1_enabled,
                &mut app.can1_protocol,
                &mut app.can1_bitrate,
                &mut app.lin1_bitrate,
                "channel1_protocol",
                "can1_baud",
                "lin1_baud",
            );
        });
        ui.add_enabled_ui(!is_running && !app.offline_mode, |ui| {
            render_channel_card(
                ui,
                card_bg,
                card_stroke,
                "Ch B",
                &mut app.can2_enabled,
                &mut app.can2_protocol,
                &mut app.can2_bitrate,
                &mut app.lin2_bitrate,
                "channel2_protocol",
                "can2_baud",
                "lin2_baud",
            );
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn render_channel_card(
    ui: &mut egui::Ui,
    card_bg: Color32,
    card_stroke: Stroke,
    label: &str,
    enabled: &mut bool,
    protocol: &mut ChannelProtocol,
    can_bitrate: &mut String,
    lin_bitrate: &mut u16,
    proto_id: &str,
    can_baud_id: &str,
    lin_baud_id: &str,
) {
    let bitrates = [
        "500 kbit/s | Data: 2 Mbit/s",
        "500 kbit/s | Data: 5 Mbit/s",
        "250 kbit/s | Classic CAN",
    ];
    let lin_bitrates: [u16; 7] = [1_000, 2_400, 4_800, 9_600, 10_400, 19_200, 20_000];

    let active_stroke = if *enabled {
        Stroke::new(1.0_f32, Color32::from_rgb(65, 130, 210))
    } else {
        card_stroke
    };

    egui::Frame::new()
        .fill(card_bg)
        .stroke(active_stroke)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(enabled, RichText::new(label).strong());

                ui.add_enabled_ui(*enabled, |ui| {
                    egui::ComboBox::from_id_salt(proto_id)
                        .width(105.0)
                        .selected_text(protocol_label(*protocol))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(protocol, ChannelProtocol::Can, "CAN / CAN FD");
                            ui.selectable_value(protocol, ChannelProtocol::Lin, "LIN");
                        });

                    if *protocol == ChannelProtocol::Can {
                        egui::ComboBox::from_id_salt(can_baud_id)
                            .width(175.0)
                            .selected_text(RichText::new(can_bitrate.as_str()).monospace())
                            .show_ui(ui, |ui| {
                                for rate in bitrates {
                                    ui.selectable_value(
                                        can_bitrate,
                                        rate.to_string(),
                                        RichText::new(rate).monospace(),
                                    );
                                }
                            });
                    } else {
                        egui::ComboBox::from_id_salt(lin_baud_id)
                            .width(100.0)
                            .selected_text(
                                RichText::new(format!("{} bit/s", *lin_bitrate)).monospace(),
                            )
                            .show_ui(ui, |ui| {
                                for rate in lin_bitrates {
                                    ui.selectable_value(
                                        lin_bitrate,
                                        rate,
                                        RichText::new(format!("{rate} bit/s")).monospace(),
                                    );
                                }
                            });
                    }
                });
            });
        });
}

fn render_status_badge(app: &PcanProFdApp, ui: &mut egui::Ui, is_running: bool) {
    let (text, dot_color, bg_color) = if app.offline_mode {
        (
            "OFFLINE",
            Color32::from_rgb(90, 170, 245),
            Color32::from_rgba_unmultiplied(90, 170, 245, 28),
        )
    } else if is_running {
        (
            "LIVE",
            AppColors::START_GREEN,
            Color32::from_rgba_unmultiplied(46, 160, 67, 32),
        )
    } else {
        (
            "STANDBY",
            Color32::from_rgb(145, 152, 165),
            Color32::from_rgba_unmultiplied(145, 152, 165, 25),
        )
    };

    egui::Frame::new()
        .fill(bg_color)
        .stroke(Stroke::new(1.0_f32, dot_color.linear_multiply(0.5)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(RichText::new("●").size(9.0).color(dot_color));
                ui.label(RichText::new(text).size(10.5).strong().color(dot_color));
            });
        });
}

fn open_offline_trace(app: &mut PcanProFdApp) {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("Trace Files", &["asc", "csv", "blf"])
        .pick_file()
    else {
        return;
    };

    match load_trace_file(&path) {
        Ok(report) if !report.frames.is_empty() => {
            feed_bus_stats(&app.stats, &report);
            let duration_s = report
                .frames
                .iter()
                .map(|frame| frame.timestamp_s)
                .fold(0.0_f64, f64::max);
            let trace_frames = report
                .frames
                .iter()
                .map(ReplayFrame::to_trace_frame)
                .collect();
            app.stats.replace_trace_frames(trace_frames);
            app.offline_mode = true;
            app.offline_file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            app.offline_frame_count = report.frames.len();
            app.offline_duration_s = duration_s;
            app.stats.set_error(if report.skipped_lines == 0 {
                None
            } else {
                Some(format!(
                    "Offline trace loaded with {} malformed line(s): {}",
                    report.skipped_lines,
                    report.warnings.join("; ")
                ))
            });
            if let Ok(mut trace_ui) = app.trace_ui.lock() {
                trace_ui.paused_can1 = false;
                trace_ui.paused_can2 = false;
                trace_ui.paused_frames_can1 = None;
                trace_ui.paused_frames_can2 = None;
                trace_ui.expanded_rows.clear();
            }
        }
        Ok(report) => {
            app.stats.set_error(Some(format!(
                "No valid CAN frames found in offline trace ({} skipped lines).",
                report.skipped_lines
            )));
        }
        Err(error) => app.stats.set_error(Some(error)),
    }
}

fn protocol_label(protocol: ChannelProtocol) -> &'static str {
    match protocol {
        ChannelProtocol::Can => "CAN / CAN FD",
        ChannelProtocol::Lin => "LIN",
    }
}

fn parse_can_arb_bitrate(text: &str) -> u32 {
    parse_bitrate_segment(text.split('|').next().unwrap_or(text))
}

fn parse_can_data_bitrate(text: &str) -> u32 {
    parse_bitrate_segment(text.split('|').nth(1).unwrap_or(text))
}

fn parse_bitrate_segment(text: &str) -> u32 {
    let mut number = 500.0f64;
    for token in text.split_whitespace() {
        if let Ok(value) = token.parse::<f64>() {
            number = value;
            break;
        }
    }
    let lower = text.to_lowercase();
    if lower.contains("mbit") {
        (number * 1_000_000.0) as u32
    } else if lower.contains("kbit") {
        (number * 1_000.0) as u32
    } else {
        number as u32
    }
}
