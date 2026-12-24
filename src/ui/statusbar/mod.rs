use std::sync::atomic::Ordering;

use eframe::egui::{self, Color32, RichText};

use super::PcanProFdApp;
use crate::state::ChannelProtocol;

pub fn render_statusbar(app: &PcanProFdApp, ctx: &egui::Context, is_running: bool) {
    egui::TopBottomPanel::bottom("canoe_status_bar").show(ctx, |ui| {
        ui.horizontal(|ui| {
            if is_running {
                ui.label(RichText::new("🟢 Measurement Running").color(Color32::LIGHT_GREEN));
            } else if app.offline_mode {
                ui.label(RichText::new("📄 Offline Log").color(Color32::LIGHT_BLUE));
            } else {
                ui.label(RichText::new("🔴 Measurement Stopped").color(Color32::LIGHT_RED));
            }

            ui.separator();
            if app.offline_mode {
                ui.label(format!(
                    "{} — {} frames — {:.3}s",
                    app.offline_file_name
                        .as_deref()
                        .unwrap_or("No trace loaded"),
                    app.offline_frame_count,
                    app.offline_duration_s
                ));
                ui.separator();
            }
            ui.label(format!(
                "{} 1 — RX: {} | TX: {}",
                protocol_label(app.can1_protocol),
                app.stats.can1_rx.load(Ordering::Relaxed),
                app.stats.can1_tx.load(Ordering::Relaxed),
            ));

            ui.separator();
            ui.label(format!(
                "{} 2 — RX: {} | TX: {}",
                protocol_label(app.can2_protocol),
                app.stats.can2_rx.load(Ordering::Relaxed),
                app.stats.can2_tx.load(Ordering::Relaxed),
            ));

            if let Some(t0) = app.start_time {
                ui.separator();
                ui.label(format!("Elapsed: {:.1}s", t0.elapsed().as_secs_f32()));
            }
        });
    });
}

fn protocol_label(protocol: ChannelProtocol) -> &'static str {
    match protocol {
        ChannelProtocol::Can => "CAN",
        ChannelProtocol::Lin => "LIN",
    }
}
