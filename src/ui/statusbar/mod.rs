use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Color32, Layout, RichText};

use super::theme::AppColors;
use super::PcanProFdApp;
use crate::state::ChannelProtocol;

pub fn render_statusbar(app: &PcanProFdApp, ctx: &egui::Context, is_running: bool) {
    let dark_mode = app.dark_mode;
    let fill = if dark_mode {
        Color32::from_rgb(28, 31, 37)
    } else {
        Color32::from_rgb(238, 240, 244)
    };
    egui::TopBottomPanel::bottom("canoe_status_bar")
        .frame(
            egui::Frame::new()
                .fill(fill)
                .stroke(egui::Stroke::new(
                    1.0_f32,
                    AppColors::border_subtle(dark_mode),
                ))
                .inner_margin(egui::Margin::symmetric(12, 5)),
        )
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.horizontal(|ui| {
                // 1. Left-aligned: Measurement Status pill + Mode badge
                let (status_label, status_color) = if app.offline_mode {
                    ("Offline Log", AppColors::rx_badge(dark_mode))
                } else if app.is_simulation_mode() && is_running {
                    ("Sim Running", AppColors::pass_green(dark_mode))
                } else if app.is_simulation_mode() {
                    ("Sim Stopped", Color32::from_rgb(230, 175, 70))
                } else if is_running {
                    ("Running", AppColors::pass_green(dark_mode))
                } else {
                    ("Stopped", AppColors::stop_coral(dark_mode))
                };
                let pill_bg = Color32::from_rgba_unmultiplied(
                    status_color.r(),
                    status_color.g(),
                    status_color.b(),
                    28,
                );
                egui::Frame::new()
                    .fill(pill_bg)
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        status_color.linear_multiply(0.5),
                    ))
                    .corner_radius(10)
                    .inner_margin(egui::Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(RichText::new("●").size(9.0).color(status_color));
                        ui.label(
                            RichText::new(status_label)
                                .size(11.0)
                                .strong()
                                .color(status_color),
                        );
                    });

                ui.separator();

                // 2. Center-left: Offline details or Live Channel Stats
                if app.offline_mode {
                    let file_name = app
                        .offline_file_name
                        .as_deref()
                        .unwrap_or("No trace loaded");
                    ui.label(
                        RichText::new(format!(
                            "{} — {} frames — {}",
                            file_name,
                            app.offline_frame_count,
                            format_dhms(Duration::from_secs_f64(app.offline_duration_s))
                        ))
                        .monospace()
                        .color(AppColors::text_primary(dark_mode)),
                    );
                    ui.separator();
                }

                render_channel_stats(
                    ui,
                    dark_mode,
                    1,
                    app.can1_protocol,
                    app.stats.can1_rx.load(Ordering::Relaxed),
                    app.stats.can1_tx.load(Ordering::Relaxed),
                );

                ui.separator();

                render_channel_stats(
                    ui,
                    dark_mode,
                    2,
                    app.can2_protocol,
                    app.stats.can2_rx.load(Ordering::Relaxed),
                    app.stats.can2_tx.load(Ordering::Relaxed),
                );

                // 3. Right-aligned: Elapsed Timer & Disk Streaming Status
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(t0) = app.start_time {
                        ui.label(
                            RichText::new(format!("⏱ {}", format_dhms(t0.elapsed())))
                                .monospace()
                                .strong()
                                .color(AppColors::text_primary(dark_mode)),
                        );
                        ui.separator();
                    }

                    if app.stats.is_streaming_to_disk.load(Ordering::Relaxed) {
                        let bytes = app.stats.stream_bytes_written.load(Ordering::Relaxed);
                        let dropped = app.stats.stream_dropped_frames.load(Ordering::Relaxed);
                        let file_name = app
                            .stats
                            .stream_file_path
                            .lock()
                            .ok()
                            .and_then(|p| {
                                p.as_ref()
                                    .and_then(|path| path.file_name())
                                    .map(|n| n.to_string_lossy().into_owned())
                            })
                            .unwrap_or_else(|| "capture.blf".to_string());

                        let size_mb = bytes as f64 / (1024.0 * 1024.0);

                        if dropped > 0 {
                            ui.label(
                                RichText::new(format!("⚠ Dropped: {dropped}"))
                                    .color(Color32::YELLOW)
                                    .monospace()
                                    .strong(),
                            );
                        }

                        ui.label(
                            RichText::new(format!("⏺ {file_name} ({size_mb:.2} MB)"))
                                .color(Color32::LIGHT_RED)
                                .monospace(),
                        );
                    }
                });
            });
        });
}

fn render_channel_stats(
    ui: &mut egui::Ui,
    dark_mode: bool,
    channel_num: u8,
    protocol: ChannelProtocol,
    rx: u64,
    tx: u64,
) {
    ui.label(
        RichText::new(format!("{} {}:", protocol_label(protocol), channel_num))
            .strong()
            .color(AppColors::text_muted(dark_mode)),
    );
    ui.label(
        RichText::new(format!("RX {rx:<6} | TX {tx:<6}"))
            .monospace()
            .color(AppColors::text_primary(dark_mode)),
    );
}

fn format_dhms(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;

    format!("{days:02}:{hours:02}:{minutes:02}:{seconds:02}")
}

fn protocol_label(protocol: ChannelProtocol) -> &'static str {
    match protocol {
        ChannelProtocol::Can => "CAN",
        ChannelProtocol::Lin => "LIN",
    }
}
