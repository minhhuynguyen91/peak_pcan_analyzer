use std::time::Instant;

use eframe::egui::{self, Color32, RichText};

use super::theme::AppColors;
use super::PcanProFdApp;
use crate::replay::{load_trace_file, ReplayFrame};
use crate::session::SessionConfig;
use crate::state::{ChannelProtocol, WorkerCommand};

pub fn render_toolbar(app: &mut PcanProFdApp, ctx: &egui::Context, is_running: bool) {
    egui::TopBottomPanel::top("canoe_analysis_ribbon").show(ctx, |ui| {
        ui.add_space(6.0);
        render_action_buttons(app, ui, is_running);
        ui.add_space(4.0);
        ui.separator();
        render_channel_config(app, ui, is_running);
        ui.add_space(4.0);
    });
}

fn render_action_buttons(app: &mut PcanProFdApp, ui: &mut egui::Ui, is_running: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.heading(RichText::new("PCAN-USB Pro FD — Analysis").strong());
        ui.separator();

        // START MEASUREMENT
        ui.label("Mode:");
        ui.selectable_value(&mut app.offline_mode, false, "Live Hardware");
        ui.add_enabled_ui(!is_running, |ui| {
            ui.selectable_value(&mut app.offline_mode, true, "Offline Log");
        });
        if ui
            .add_enabled(!is_running, egui::Button::new("📂 Open Trace"))
            .on_hover_text("Load an ASC or CSV trace for offline inspection")
            .clicked()
        {
            open_offline_trace(app);
        }

        ui.separator();

        let can_start = !app.offline_mode && !is_running && (app.can1_enabled || app.can2_enabled);
        let start_btn = egui::Button::new(RichText::new("⚡ Start").strong().color(if can_start {
            Color32::WHITE
        } else {
            Color32::GRAY
        }))
        .fill(if can_start {
            AppColors::START_GREEN
        } else {
            Color32::from_rgb(45, 55, 48)
        });

        if ui.add_enabled(can_start, start_btn).clicked() {
            app.stats.set_error(None);
            let _ = app.cmd_tx.send(WorkerCommand::StartMeasurement {
                can1_enabled: app.can1_enabled,
                can2_enabled: app.can2_enabled,
                can1_protocol: app.can1_protocol,
                can2_protocol: app.can2_protocol,
                lin1_bitrate: app.lin1_bitrate,
                lin2_bitrate: app.lin2_bitrate,
            });
            app.start_time = Some(Instant::now());
        }
        if app.offline_mode {
            ui.label(
                RichText::new("Offline mode — hardware transmission disabled")
                    .color(Color32::LIGHT_BLUE),
            );
        }

        // STOP MEASUREMENT
        let stop_btn = egui::Button::new(RichText::new("⏹ Stop").strong().color(if is_running {
            Color32::WHITE
        } else {
            Color32::GRAY
        }))
        .fill(if is_running {
            AppColors::STOP_RED
        } else {
            Color32::from_rgb(65, 45, 45)
        });

        if ui.add_enabled(is_running, stop_btn).clicked() {
            let _ = app.cmd_tx.send(WorkerCommand::StopMeasurement);
            app.start_time = None;
        }

        ui.separator();

        // Quick Test Frame Triggers
        if ui
            .add_enabled(
                !app.offline_mode
                    && is_running
                    && app.can1_enabled
                    && app.can1_protocol == ChannelProtocol::Can,
                egui::Button::new("📤 TX CAN 1 (0x101)"),
            )
            .clicked()
        {
            let _ = app.cmd_tx.send(WorkerCommand::SendTestFrame { channel: 1 });
        }

        if ui
            .add_enabled(
                !app.offline_mode
                    && is_running
                    && app.can2_enabled
                    && app.can2_protocol == ChannelProtocol::Can,
                egui::Button::new("📤 TX CAN 2 (0x102)"),
            )
            .clicked()
        {
            let _ = app.cmd_tx.send(WorkerCommand::SendTestFrame { channel: 2 });
        }

        ui.separator();

        // Session Configuration Buttons
        if ui.button("💾 Save Config").clicked() {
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
            .add_enabled(!is_running, egui::Button::new("📂 Load Config"))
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

        ui.separator();

        // Dark / Light Theme Toggle
        let theme_label = if app.dark_mode {
            "☀ Light Mode"
        } else {
            "🌙 Dark Mode"
        };
        if ui.button(theme_label).clicked() {
            app.dark_mode = !app.dark_mode;
            if let Ok(mut guard) = app.trace_ui.lock() {
                guard.dark_mode = app.dark_mode;
            }
        }
    });
}

fn render_channel_config(app: &mut PcanProFdApp, ui: &mut egui::Ui, is_running: bool) {
    let bitrates = [
        "500 kbit/s | Data: 2 Mbit/s",
        "500 kbit/s | Data: 5 Mbit/s",
        "250 kbit/s | Classic CAN",
    ];
    let lin_bitrates = [1_000, 2_400, 4_800, 9_600, 10_400, 19_200, 20_000];

    ui.add_enabled_ui(!is_running && !app.offline_mode, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut app.can1_enabled, RichText::new("Ch A").strong());
            egui::ComboBox::from_id_salt("channel1_protocol")
                .selected_text(protocol_label(app.can1_protocol))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut app.can1_protocol,
                        ChannelProtocol::Can,
                        "CAN / CAN FD",
                    );
                    ui.selectable_value(&mut app.can1_protocol, ChannelProtocol::Lin, "LIN");
                });
            if app.can1_protocol == ChannelProtocol::Can {
                egui::ComboBox::from_id_salt("can1_baud")
                    .selected_text(&app.can1_bitrate)
                    .show_ui(ui, |ui| {
                        for rate in bitrates {
                            ui.selectable_value(&mut app.can1_bitrate, rate.to_string(), rate);
                        }
                    });
            } else {
                egui::ComboBox::from_id_salt("lin1_baud")
                    .selected_text(format!("{} bit/s", app.lin1_bitrate))
                    .show_ui(ui, |ui| {
                        for rate in lin_bitrates {
                            ui.selectable_value(
                                &mut app.lin1_bitrate,
                                rate,
                                format!("{rate} bit/s"),
                            );
                        }
                    });
            }

            ui.separator();

            ui.checkbox(&mut app.can2_enabled, RichText::new("Ch B").strong());
            egui::ComboBox::from_id_salt("channel2_protocol")
                .selected_text(protocol_label(app.can2_protocol))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut app.can2_protocol,
                        ChannelProtocol::Can,
                        "CAN / CAN FD",
                    );
                    ui.selectable_value(&mut app.can2_protocol, ChannelProtocol::Lin, "LIN");
                });
            if app.can2_protocol == ChannelProtocol::Can {
                egui::ComboBox::from_id_salt("can2_baud")
                    .selected_text(&app.can2_bitrate)
                    .show_ui(ui, |ui| {
                        for rate in bitrates {
                            ui.selectable_value(&mut app.can2_bitrate, rate.to_string(), rate);
                        }
                    });
            } else {
                egui::ComboBox::from_id_salt("lin2_baud")
                    .selected_text(format!("{} bit/s", app.lin2_bitrate))
                    .show_ui(ui, |ui| {
                        for rate in lin_bitrates {
                            ui.selectable_value(
                                &mut app.lin2_bitrate,
                                rate,
                                format!("{rate} bit/s"),
                            );
                        }
                    });
            }
        });
    });
}

fn open_offline_trace(app: &mut PcanProFdApp) {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("CAN Trace", &["asc", "csv"])
        .pick_file()
    else {
        return;
    };

    match load_trace_file(&path) {
        Ok(report) if !report.frames.is_empty() => {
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
