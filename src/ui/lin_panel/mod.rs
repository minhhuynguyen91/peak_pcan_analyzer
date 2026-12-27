mod inspector;
mod ldf_signals;
mod raw_bytes;
mod table;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use eframe::egui::{self};

use super::theme;
use super::PcanProFdApp;
use crate::state::ChannelProtocol;

pub fn render_lin_generator_window(app: &mut PcanProFdApp, ctx: &egui::Context) {
    let show_lin = app
        .stats
        .lin_list
        .lock()
        .map(|g| g.show_lin_window)
        .unwrap_or(false);

    if !show_lin {
        return;
    }

    let is_running = app.stats.is_running.load(Ordering::Relaxed);
    let dark_mode = app.dark_mode;
    let stats = Arc::clone(&app.stats);
    let cmd_tx = app.cmd_tx.clone();
    let can1_enabled = app.can1_enabled;
    let can2_enabled = app.can2_enabled;
    let can1_protocol = app.can1_protocol;
    let can2_protocol = app.can2_protocol;
    let channel1_title = channel_lin_title(1, can1_protocol);
    let channel2_title = channel_lin_title(2, can2_protocol);

    // In render_lin_generator_window:
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_lin_generator"),
        egui::ViewportBuilder::default()
            .with_title("LIN Generator — Cyclic & Event TX (LIN channels)")
            .with_inner_size([1340.0, 720.0])
            .with_min_inner_size([960.0, 520.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                if let Ok(mut guard) = stats.lin_list.lock() {
                    guard.show_lin_window = false;
                }
            }

            egui::CentralPanel::default().show(popup_ctx, |ui| {
                // ── LDF file loader (framed bar) ─────────────────────────────────────
                egui::Frame::group(ui.style())
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.collapsing("LDF Database", |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Loaded file:");
                                if let Some(name) = &app.ldf_file_name {
                                    ui.strong(name);
                                } else {
                                    ui.weak("(no LDF loaded)");
                                }
                                ui.add_space(8.0);
                                if ui.button("📂 Load LDF file…").clicked() {
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter("LDF", &["ldf"])
                                        .pick_file()
                                    {
                                        if let Err(err) = app.ldf_db.add_from_path(&path) {
                                            app.stats
                                                .set_error(Some(format!("LDF load failed: {err}")));
                                        } else {
                                            app.ldf_file_name = app.ldf_db.loaded_file_name.clone();
                                        }
                                    }
                                }
                            });
                        });
                    });

                ui.add_space(4.0);

                let Ok(mut lin_guard) = stats.lin_list.lock() else {
                    return;
                };

                let mut selected = lin_guard.selected_msg;

                // ── TOP PANE: Channel LIN Tables ─────────────────────────────────────
                let top_height = (ui.available_height() * 0.54).max(200.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), top_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.columns(2, |cols| {
                            cols[0].group(|ui| {
                                table::render_channel_lin_table(
                                    1,
                                    &channel1_title,
                                    is_running
                                        && can1_enabled
                                        && can1_protocol == ChannelProtocol::Lin,
                                    lin_guard.entries_mut(1),
                                    &mut selected,
                                    &cmd_tx,
                                    ui,
                                );
                            });
                            cols[1].group(|ui| {
                                table::render_channel_lin_table(
                                    2,
                                    &channel2_title,
                                    is_running
                                        && can2_enabled
                                        && can2_protocol == ChannelProtocol::Lin,
                                    lin_guard.entries_mut(2),
                                    &mut selected,
                                    &cmd_tx,
                                    ui,
                                );
                            });
                        });
                    },
                );

                lin_guard.selected_msg = selected;
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);

                // ── BOTTOM PANE: LDF Signals OR Byte-by-Byte Raw Data Grid ──────────
                if let Some((sel_ch, sel_idx)) = lin_guard.selected_msg {
                    let entries = lin_guard.entries_mut(sel_ch);
                    if let Some(entry) = entries.get_mut(sel_idx) {
                        let ldf_frame = app.ldf_db.frame(entry.frame_id);
                        inspector::render_bottom_inspector(sel_ch, sel_idx, entry, ldf_frame, ui);
                    }
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.weak("Select a message row above to inspect LDF signals or edit raw bytes.");
                    });
                }
            });
        },
    );

}

fn channel_lin_title(channel: u8, protocol: ChannelProtocol) -> String {
    let connector = if channel == 1 { "A" } else { "B" };
    match protocol {
        ChannelProtocol::Lin => format!("LIN {channel} (Ch {connector}) — Transmit List"),
        ChannelProtocol::Can => {
            format!("CAN {channel} (Ch {connector}) — Monitor only, LIN TX unavailable")
        }
    }
}
