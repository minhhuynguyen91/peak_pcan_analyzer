use eframe::egui::{self, Color32, RichText};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use super::{theme, PcanProFdApp};

pub fn render_workspace(app: &mut PcanProFdApp, ctx: &egui::Context) {
    egui::CentralPanel::default().show(ctx, |ui| {
        render_error_banner(app, ui);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                super::trace::render_trace_with_filter(app, ui);
            });
    });
}

pub fn render_test_suite_window(app: &mut PcanProFdApp, ctx: &egui::Context) {
    if !app.show_test_suite_window {
        return;
    }

    let stats = Arc::clone(&app.stats);
    let cmd_tx = app.cmd_tx.clone();
    let script = app.script.clone();
    let is_running = app.stats.is_running.load(Ordering::Relaxed);
    let is_simulation = app.is_simulation_mode();
    let diagnostics_handle = app
        .sim_session
        .as_ref()
        .filter(|_| is_simulation)
        .map(|session| session.diagnostics_handle());
    let dark_mode = app.dark_mode;
    let is_open = Arc::new(AtomicBool::new(true));
    let viewport_is_open = Arc::clone(&is_open);

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_uds_test_suite"),
        egui::ViewportBuilder::default()
            .with_title("UDS Test Suite")
            .with_inner_size([1180.0, 680.0])
            .with_min_inner_size([860.0, 500.0]),
        move |popup_ctx, class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                viewport_is_open.store(false, Ordering::Relaxed);
                return;
            }

            let channel_id = egui::Id::new("uds_test_suite_channel");
            let mut channel = popup_ctx
                .data(|data| data.get_temp::<u8>(channel_id))
                .unwrap_or(1);

            let render_contents = |ui: &mut egui::Ui| {
                ui.horizontal(|ui| {
                    ui.label("Channel:");
                    ui.selectable_value(&mut channel, 1, "Ch A (CAN)");
                    ui.selectable_value(&mut channel, 2, "Ch B (CAN)");
                });
                ui.separator();

                let Ok(mut diagnostics) = stats.diagnostics.lock() else {
                    return;
                };
                let Some(channel_state) = diagnostics.channel_state_mut(channel) else {
                    return;
                };
                if is_running || channel_state.test_run.is_running() {
                    popup_ctx.request_repaint_after(Duration::from_millis(50));
                }
                super::cdd_panel::render_test_suite_panel(
                    channel_state,
                    ui,
                    &stats,
                    &cmd_tx,
                    &script,
                    is_simulation,
                    diagnostics_handle.as_ref(),
                );
            };

            if class == egui::ViewportClass::Embedded {
                let mut open = viewport_is_open.load(Ordering::Relaxed);
                egui::Window::new("UDS Test Suite")
                    .open(&mut open)
                    .default_size([1100.0, 640.0])
                    .show(popup_ctx, render_contents);
                viewport_is_open.store(open, Ordering::Relaxed);
            } else {
                egui::CentralPanel::default().show(popup_ctx, render_contents);
            }

            popup_ctx.data_mut(|data| data.insert_temp(channel_id, channel));
        },
    );

    app.show_test_suite_window = is_open.load(Ordering::Relaxed);
}

fn render_error_banner(app: &PcanProFdApp, ui: &mut egui::Ui) {
    if let Ok(err_guard) = app.stats.last_error.lock() {
        if let Some(err_msg) = err_guard.as_ref() {
            let summary = if err_msg.contains("PCAN-Basic shared library") {
                Some(
                    "PCAN-Basic could not be loaded. To run without hardware, choose Simulation in the Mode card before pressing Start. Live capture requires the MacCAN PCAN-Basic library.",
                )
            } else if err_msg.contains("Channel B is not available on macOS") {
                Some("Live capture on macOS supports Channel A only. Disable Channel B.")
            } else {
                None
            };
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(90, 25, 25))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("⚠ Hardware Error")
                            .color(Color32::WHITE)
                            .strong(),
                    );
                    if let Some(summary) = summary {
                        ui.label(RichText::new(summary).color(Color32::WHITE));
                    } else {
                        ui.label(
                            RichText::new("Expand Details for diagnostic information.")
                                .color(Color32::WHITE),
                        );
                    }
                    egui::CollapsingHeader::new("Details")
                        .id_salt("hardware_error_details")
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(err_msg).monospace().color(Color32::WHITE),
                                )
                                .wrap(),
                            );
                        });
                });
            ui.add_space(6.0);
        }
    }

    if let Ok(ui_guard) = app.trace_ui.lock() {
        if let Some(dbc_err) = &ui_guard.dbc_error {
            egui::Frame::group(ui.style())
                .fill(Color32::from_rgb(90, 60, 20))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("⚠ DBC Load Error: {dbc_err}"))
                            .color(Color32::WHITE)
                            .strong(),
                    );
                });
            ui.add_space(6.0);
        }
    }
}
