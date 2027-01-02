use std::time::Instant;

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};

use super::theme::{self, AppColors};
use super::{MeasurementMode, PcanProFdApp};
use crate::replay::{feed_bus_stats, load_trace_file, ReplayFrame};
use crate::session::SessionConfig;
use crate::state::{ChannelProtocol, WorkerCommand};

pub fn render_toolbar(app: &mut PcanProFdApp, ctx: &egui::Context, is_running: bool) {
    let dark_mode = app.dark_mode;
    egui::TopBottomPanel::top("canoe_analysis_ribbon")
        .frame(
            egui::Frame::new()
                .fill(AppColors::bg_primary(dark_mode))
                .inner_margin(Margin::symmetric(12, 8))
                .stroke(Stroke::new(1.0_f32, AppColors::border_subtle(dark_mode))),
        )
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            ui.spacing_mut().button_padding = Vec2::new(10.0, 5.0);

            render_top_header(app, ui, is_running);
            ui.add_space(6.0);
            render_control_and_channel_deck(app, ui, is_running);
        });
}

/// Top bar: Brand/status on the left, then labeled cards for mode, trace
/// files, panels, and session/view actions.
fn render_top_header(app: &mut PcanProFdApp, ui: &mut egui::Ui, is_running: bool) {
    let dark_mode = app.dark_mode;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(
                    RichText::new("PCAN-USB Pro FD")
                        .size(17.0)
                        .strong()
                        .color(AppColors::text_primary(dark_mode)),
                );
                ui.label(
                    RichText::new("ANALYSIS SUITE")
                        .size(9.5)
                        .strong()
                        .color(AppColors::text_muted(dark_mode)),
                );
            });
        });
        render_status_badge(app, ui, is_running);
        ui.add_space(4.0);

        // Mode selector
        theme::card(ui, "MODE", dark_mode, |ui| {
            let pill_bg = if dark_mode {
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
                        ui.selectable_value(&mut app.offline_mode, false, "🔌 Live");
                        ui.add_enabled_ui(!is_running, |ui| {
                            ui.selectable_value(&mut app.offline_mode, true, "📁 Offline");
                        });
                    });
                });
        });

        // Trace file actions
        theme::card(ui, "TRACE FILE", dark_mode, |ui| {
            if ui
                .add_enabled(
                    !is_running,
                    egui::Button::new("📂 Open Trace").corner_radius(CornerRadius::same(5)),
                )
                .on_hover_text("Load an ASC, CSV, or BLF trace for offline inspection")
                .clicked()
            {
                open_offline_trace(app);
            }

            let is_streaming = app
                .stats
                .is_streaming_to_disk
                .load(std::sync::atomic::Ordering::Relaxed);
            let record_text = if is_streaming {
                RichText::new("⏹ Stop BLF").color(AppColors::stop_coral(dark_mode))
            } else {
                RichText::new("⏺ Record BLF")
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
        });

        // Session config / theme
        theme::card(ui, "SESSION & VIEW", dark_mode, |ui| {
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
                    } else {
                        app.mark_all_panels_saved();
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

            let theme_label = if app.dark_mode {
                "☀ Light"
            } else {
                "🌙 Dark"
            };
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
    });
}

/// Panels selector: lists every loaded/imported panel by title, flags open
/// popups with `[Open]`, and opens the selected panel's popup window in Run
/// Mode. Also provides "Import Panel..." (via `.panel.json`) and "+ New Panel"
/// (Design Mode) actions.
pub(super) fn render_panels_selector(app: &mut PcanProFdApp, ui: &mut egui::Ui) {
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
        .width(135.0)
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
                    transient.lock().unwrap().selected_widgets.clear();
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
    if ui
        .button("Open")
        .on_hover_text("Open the selected panel window")
        .clicked()
    {
        if !app.panels.is_empty() {
            let panel_id = app.panels[app.active_panel_idx].lock().unwrap().id;
            app.open_panel(panel_id);
        }
    }
    if ui
        .button("Env Vars")
        .on_hover_text("Edit workspace environment variables")
        .clicked()
    {
        app.show_env_vars_window = true;
    }
}

fn render_control_and_channel_deck(app: &mut PcanProFdApp, ui: &mut egui::Ui, is_running: bool) {
    let dark_mode = app.dark_mode;

    // 1. Center MEASUREMENT row horizontally
    let meas_id = ui.make_persistent_id("measurement_row_width");
    let last_meas_w: f32 = ui.data(|d| d.get_temp(meas_id)).unwrap_or(0.0);
    let meas_pad = ((ui.available_width() - last_meas_w) * 0.5).max(0.0);

    let meas_resp = ui.horizontal(|ui| {
        ui.add_space(meas_pad);
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);

        // Measurement execution & quick TX
        theme::card(ui, "MEASUREMENT", dark_mode, |ui| {
            ui.add_enabled_ui(!is_running && !app.offline_mode, |ui| {
                ui.selectable_value(&mut app.mode, MeasurementMode::Hardware, "Hardware")
                    .on_hover_text("Connect to physical PCAN/PLIN hardware");
                ui.selectable_value(&mut app.mode, MeasurementMode::Simulation, "Simulation")
                    .on_hover_text("Run software-only deterministic CAN bus simulation");
            });

            ui.separator();

            let has_enabled_channel = if app.is_simulation_mode() {
                (app.can1_enabled && app.can1_protocol == ChannelProtocol::Can)
                    || (app.can2_enabled && app.can2_protocol == ChannelProtocol::Can)
            } else {
                app.can1_enabled || app.can2_enabled
            };
            let can_start = !app.offline_mode && !is_running && has_enabled_channel;

            let start_btn =
                egui::Button::new(RichText::new("▶ Start").strong().color(if can_start {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(130, 135, 140)
                }))
                .fill(if can_start {
                    AppColors::START_GREEN
                } else {
                    Color32::from_rgb(45, 52, 48)
                })
                .corner_radius(CornerRadius::same(5));

            if ui.add_enabled(can_start, start_btn).clicked() {
                if app.is_simulation_mode() {
                    if let Err(err) = app.start_simulation() {
                        app.stats.set_error(Some(err));
                    }
                } else {
                    app.stats.set_error(None);
                    app.stats.reset_env_vars_on_restart();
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
            }

            let stop_btn =
                egui::Button::new(RichText::new("⏹ Stop").strong().color(if is_running {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(130, 135, 140)
                }))
                .fill(if is_running {
                    AppColors::STOP_RED
                } else {
                    Color32::from_rgb(60, 44, 46)
                })
                .corner_radius(CornerRadius::same(5));

            if ui.add_enabled(is_running, stop_btn).clicked() {
                if app.is_simulation_mode() {
                    app.stop_simulation();
                } else {
                    let _ = app.cmd_tx.send(WorkerCommand::StopMeasurement);
                    app.start_time = None;
                }
            }

            if ui
                .add_enabled(
                    !app.offline_mode,
                    egui::Button::new("↺ Reset Counters").corner_radius(CornerRadius::same(5)),
                )
                .on_hover_text("Clear trace, TX/RX counters, and bus statistics")
                .clicked()
            {
                app.reset_measurement_counters();
            }

            ui.separator();

            // Quick test-frame triggers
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
                if let Err(err) = app.send_quick_tx(1) {
                    app.stats.set_error(Some(err));
                }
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
                if let Err(err) = app.send_quick_tx(2) {
                    app.stats.set_error(Some(err));
                }
            }

            if app.offline_mode {
                ui.separator();
                ui.label(
                    RichText::new("Offline — TX disabled")
                        .size(11.5)
                        .color(AppColors::rx_badge(dark_mode)),
                );
            }
        });
    });

    let actual_meas_w = meas_resp.response.rect.width() - meas_pad;
    if actual_meas_w > 0.0 {
        ui.data_mut(|d| d.insert_temp(meas_id, actual_meas_w));
    }

    // 2. Center CHANNEL A / CHANNEL B row horizontally
    let chan_id = ui.make_persistent_id("channel_row_width");
    let last_chan_w: f32 = ui.data(|d| d.get_temp(chan_id)).unwrap_or(0.0);
    let chan_pad = ((ui.available_width() - last_chan_w) * 0.5).max(0.0);

    let chan_resp = ui.horizontal(|ui| {
        ui.add_space(chan_pad);
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
        ui.add_enabled_ui(!is_running && !app.offline_mode, |ui| {
            render_channel_card(
                ui,
                dark_mode,
                "CHANNEL A",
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
                dark_mode,
                "CHANNEL B",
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

    let actual_chan_w = chan_resp.response.rect.width() - chan_pad;
    if actual_chan_w > 0.0 {
        ui.data_mut(|d| d.insert_temp(chan_id, actual_chan_w));
    }
}


#[allow(clippy::too_many_arguments)]
fn render_channel_card(
    ui: &mut egui::Ui,
    dark_mode: bool,
    title: &str,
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

    let active_border = if *enabled {
        Some(Color32::from_rgb(65, 130, 210))
    } else {
        None
    };

    theme::card_with_border(ui, title, dark_mode, active_border, |ui| {
        ui.checkbox(enabled, RichText::new("Active").strong());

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
                    .selected_text(RichText::new(format!("{} bit/s", *lin_bitrate)).monospace())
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
}

fn render_status_badge(app: &PcanProFdApp, ui: &mut egui::Ui, is_running: bool) {
    let (text, dot_color, bg_color) = if app.offline_mode {
        (
            "OFFLINE",
            Color32::from_rgb(90, 170, 245),
            Color32::from_rgba_unmultiplied(90, 170, 245, 28),
        )
    } else if app.is_simulation_mode() && is_running {
        (
            "SIM LIVE",
            AppColors::START_GREEN,
            Color32::from_rgba_unmultiplied(46, 160, 67, 32),
        )
    } else if app.is_simulation_mode() {
        (
            "SIM STANDBY",
            Color32::from_rgb(230, 175, 70),
            Color32::from_rgba_unmultiplied(230, 175, 70, 28),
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

pub(crate) fn parse_can_arb_bitrate(text: &str) -> u32 {
    parse_bitrate_segment(text.split('|').next().unwrap_or(text))
}

pub(crate) fn parse_can_data_bitrate(text: &str) -> u32 {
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
