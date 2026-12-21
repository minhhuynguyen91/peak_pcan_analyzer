use std::time::Instant;

use eframe::egui::{self, Color32, RichText};

use super::PcanProFdApp;
use crate::state::WorkerCommand;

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
    ui.horizontal(|ui| {
        ui.heading(RichText::new("PCAN-USB Pro FD — Analysis").strong());
        ui.separator();

        // START MEASUREMENT (CANoe Lightning Bolt)
        let can_start = !is_running && (app.can1_enabled || app.can2_enabled);
        let start_btn = egui::Button::new(
            RichText::new("⚡ Start")
                .strong()
                .color(if can_start { Color32::WHITE } else { Color32::GRAY }),
        )
        .fill(if can_start {
            Color32::from_rgb(34, 139, 34)
        } else {
            Color32::from_rgb(45, 55, 48)
        });

        if ui.add_enabled(can_start, start_btn).clicked() {
            app.stats.set_error(None);
            let _ = app.cmd_tx.send(WorkerCommand::StartMeasurement {
                can1_enabled: app.can1_enabled,
                can2_enabled: app.can2_enabled,
            });
            app.start_time = Some(Instant::now());
        }

        // STOP MEASUREMENT (CANoe Red Square)
        let stop_btn = egui::Button::new(
            RichText::new("⏹ Stop")
                .strong()
                .color(if is_running { Color32::WHITE } else { Color32::GRAY }),
        )
        .fill(if is_running {
            Color32::from_rgb(200, 40, 40)
        } else {
            Color32::from_rgb(65, 45, 45)
        });

        if ui.add_enabled(is_running, stop_btn).clicked() {
            let _ = app.cmd_tx.send(WorkerCommand::StopMeasurement);
            app.start_time = None;
        }

        ui.separator();

        // Quick Test Frame Triggers for CAN 1 & CAN 2
        if ui
            .add_enabled(
                is_running && app.can1_enabled,
                egui::Button::new("📤 TX CAN 1 (0x101)"),
            )
            .clicked()
        {
            let _ = app.cmd_tx.send(WorkerCommand::SendTestFrame { channel: 1 });
        }

        if ui
            .add_enabled(
                is_running && app.can2_enabled,
                egui::Button::new("📤 TX CAN 2 (0x102)"),
            )
            .clicked()
        {
            let _ = app.cmd_tx.send(WorkerCommand::SendTestFrame { channel: 2 });
        }
    });
}

fn render_channel_config(app: &mut PcanProFdApp, ui: &mut egui::Ui, is_running: bool) {
    let bitrates = [
        "500 kbit/s | Data: 2 Mbit/s",
        "500 kbit/s | Data: 5 Mbit/s",
        "250 kbit/s | Classic CAN",
    ];

    ui.add_enabled_ui(!is_running, |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(&mut app.can1_enabled, RichText::new("CAN 1 (Ch A)").strong());
            egui::ComboBox::from_id_salt("can1_baud")
                .selected_text(&app.can1_bitrate)
                .show_ui(ui, |ui| {
                    for rate in bitrates {
                        ui.selectable_value(&mut app.can1_bitrate, rate.to_string(), rate);
                    }
                });

            ui.separator();

            ui.checkbox(&mut app.can2_enabled, RichText::new("CAN 2 (Ch B)").strong());
            egui::ComboBox::from_id_salt("can2_baud")
                .selected_text(&app.can2_bitrate)
                .show_ui(ui, |ui| {
                    for rate in bitrates {
                        ui.selectable_value(&mut app.can2_bitrate, rate.to_string(), rate);
                    }
                });
        });
    });
}
