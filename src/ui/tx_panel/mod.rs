mod dbc_lookup;
mod dbc_signals;
mod inspector;
mod raw_bytes;
mod stepper;
mod table;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use eframe::egui::{self};

use super::theme;
use super::PcanProFdApp;
use crate::state::ChannelProtocol;

pub fn render_tx_generator_window(app: &mut PcanProFdApp, ctx: &egui::Context) {
    let show_tx = app
        .stats
        .tx_list
        .lock()
        .map(|g| g.show_tx_window)
        .unwrap_or(false);

    if !show_tx {
        return;
    }

    let is_running = app.stats.is_running.load(Ordering::Relaxed);
    let dark_mode = app.dark_mode;
    let stats = Arc::clone(&app.stats);
    let trace_ui = Arc::clone(&app.trace_ui);
    let cmd_tx = app.cmd_tx.clone();
    let can1_enabled = app.can1_enabled;
    let can2_enabled = app.can2_enabled;
    let can1_protocol = app.can1_protocol;
    let can2_protocol = app.can2_protocol;
    let channel1_title = channel_tx_title(1, can1_protocol);
    let channel2_title = channel_tx_title(2, can2_protocol);

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_tx_generator"),
        egui::ViewportBuilder::default()
            .with_title("Interactive Generator — Cyclic & Event TX (CAN channels)")
            .with_inner_size([1180.0, 560.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                if let Ok(mut guard) = stats.tx_list.lock() {
                    guard.show_tx_window = false;
                }
            }

            egui::CentralPanel::default().show(popup_ctx, |ui| {
                // Consistent lock order: `trace_ui` before `stats`
                let Ok(ui_guard) = trace_ui.lock() else {
                    return;
                };
                let Ok(mut tx_guard) = stats.tx_list.lock() else {
                    return;
                };

                let mut selected = tx_guard.selected_msg;

                // ── TOP PANE: Channel TX Tables ─────────────────────────────────────
                let top_height = (ui.available_height() * 0.52).max(180.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), top_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.columns(2, |cols| {
                            cols[0].group(|ui| {
                                table::render_channel_tx_table(
                                    1,
                                    &channel1_title,
                                    is_running
                                        && can1_enabled
                                        && can1_protocol == ChannelProtocol::Can,
                                    tx_guard.entries_mut(1),
                                    &ui_guard.dbc_can1,
                                    &mut selected,
                                    &cmd_tx,
                                    ui,
                                );
                            });
                            cols[1].group(|ui| {
                                table::render_channel_tx_table(
                                    2,
                                    &channel2_title,
                                    is_running
                                        && can2_enabled
                                        && can2_protocol == ChannelProtocol::Can,
                                    tx_guard.entries_mut(2),
                                    &ui_guard.dbc_can2,
                                    &mut selected,
                                    &cmd_tx,
                                    ui,
                                );
                            });
                        });
                    },
                );

                tx_guard.selected_msg = selected;
                ui.separator();

                // ── BOTTOM PANE: DBC Signals OR Byte-by-Byte Raw Data Grid ──────────
                if let Some((sel_ch, sel_idx)) = tx_guard.selected_msg {
                    let entries = tx_guard.entries_mut(sel_ch);
                    if let Some(entry) = entries.get_mut(sel_idx) {
                        let dbc_match =
                            dbc_lookup::lookup_dbc_in_trace_ui(&ui_guard, sel_ch, entry.id, entry.is_extended);
                        inspector::render_bottom_inspector(sel_ch, sel_idx, entry, dbc_match, ui);
                    }
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            "Select a message row above to inspect DBC signals or edit raw bytes.",
                        );
                    });
                }
            });
        },
    );
}

fn channel_tx_title(channel: u8, protocol: ChannelProtocol) -> String {
    let connector = if channel == 1 { "A" } else { "B" };
    match protocol {
        ChannelProtocol::Can => format!("CAN {channel} (Ch {connector}) — Transmit List"),
        ChannelProtocol::Lin => {
            format!("LIN {channel} (Ch {connector}) — Monitor only, TX unavailable")
        }
    }
}
