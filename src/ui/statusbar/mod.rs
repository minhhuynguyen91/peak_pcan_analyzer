use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Color32, Layout, RichText};

use super::PcanProFdApp;
use crate::state::ChannelProtocol;

pub fn render_statusbar(app: &PcanProFdApp, ctx: &egui::Context, is_running: bool) {
    egui::TopBottomPanel::bottom("canoe_status_bar").show(ctx, |ui| {
        ui.horizontal(|ui| {
            // 1. Left-aligned: Measurement Status
            if is_running {
                ui.label(
                    RichText::new("🟢 Running")
                        .color(Color32::LIGHT_GREEN)
                        .strong(),
                );
            } else if app.offline_mode {
                ui.label(
                    RichText::new("📄 Offline Log")
                        .color(Color32::LIGHT_BLUE)
                        .strong(),
                );
            } else {
                ui.label(
                    RichText::new("🔴 Stopped")
                        .color(Color32::LIGHT_RED)
                        .strong(),
                );
            }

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
                    .monospace(),
                );
                ui.separator();
            }

            render_channel_stats(
                ui,
                1,
                app.can1_protocol,
                app.stats.can1_rx.load(Ordering::Relaxed),
                app.stats.can1_tx.load(Ordering::Relaxed),
            );

            ui.separator();

            render_channel_stats(
                ui,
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
                            .strong(),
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
    channel_num: u8,
    protocol: ChannelProtocol,
    rx: u64,
    tx: u64,
) {
    ui.label(
        RichText::new(format!("{} {}:", protocol_label(protocol), channel_num)).strong(),
    );
    ui.label(RichText::new(format!("RX {rx:<6} | TX {tx:<6}")).monospace());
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
