mod inspector;
mod ldf_signals;
mod raw_bytes;
mod table;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use eframe::egui::{self};

use super::theme;
use super::PcanProFdApp;
use crate::filter::TraceFrame;
use crate::state::ChannelProtocol;

impl PcanProFdApp {
    /// Advances the LIN Master Scheduler.
    /// Call this from your main `eframe::App::update` loop so scheduling continues
    /// reliably even when the LIN Generator window is closed or collapsed.
    pub fn tick_lin_scheduler(&mut self, ctx: &egui::Context) {
        if self.is_simulation_mode() || !self.lin_scheduler.running {
            return;
        }

        // Keep the UI loop active so schedule timing remains accurate while idle.
        ctx.request_repaint();

        let now = std::time::Instant::now();
        if let Some(frame) = self.lin_scheduler.tick(&self.ldf_db, now) {
            let ch = self.lin_scheduler_channel;
            self.stats.push_trace(TraceFrame::new_lin_frame(
                self.stats.elapsed_sec(),
                ch,
                u32::from(frame.frame_id),
                frame.data.clone(),
            ));

            if ch == 1 {
                self.stats.can1_tx.fetch_add(1, Ordering::Relaxed);
            } else {
                self.stats.can2_tx.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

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
    let is_simulation = app.is_simulation_mode();
    let dark_mode = app.dark_mode;
    let stats = Arc::clone(&app.stats);
    let cmd_tx = app.cmd_tx.clone();
    let can1_enabled = app.can1_enabled;
    let can2_enabled = app.can2_enabled;
    let can1_protocol = app.can1_protocol;
    let can2_protocol = app.can2_protocol;
    let channel1_title = channel_lin_title(1, can1_protocol);
    let channel2_title = channel_lin_title(2, can2_protocol);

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

                // ── Master Scheduler ─────────────────────────────────────────────
                egui::Frame::group(ui.style())
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        egui::CollapsingHeader::new("LIN Master Scheduler (LDF)")
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label("Channel:");
                                    ui.radio_value(&mut app.lin_scheduler_channel, 1, "Ch1");
                                    ui.radio_value(&mut app.lin_scheduler_channel, 2, "Ch2");
                                });

                                let table_names: Vec<String> = app
                                    .ldf_db
                                    .schedule_tables
                                    .iter()
                                    .map(|t| t.name.clone())
                                    .collect();

                                if app.lin_scheduler_table.is_empty() && !table_names.is_empty() {
                                    app.lin_scheduler_table = table_names[0].clone();
                                }

                                egui::ComboBox::from_label("Schedule table")
                                    .selected_text(if app.lin_scheduler_table.is_empty() {
                                        "(none)"
                                    } else {
                                        &app.lin_scheduler_table
                                    })
                                    .show_ui(ui, |ui| {
                                        for name in &table_names {
                                            ui.selectable_value(
                                                &mut app.lin_scheduler_table,
                                                name.clone(),
                                                name,
                                            );
                                        }
                                    });

                                ui.horizontal(|ui| {
                                    if !app.lin_scheduler.running {
                                        if ui
                                            .add_enabled(!is_simulation, egui::Button::new("Start"))
                                            .on_disabled_hover_text(
                                                "LIN Master Scheduler is not available in simulation yet",
                                            )
                                            .clicked()
                                            && !is_simulation
                                        {
                                            let _ = app
                                                .lin_scheduler
                                                .select_table(&app.lin_scheduler_table, &app.ldf_db);
                                            let _ = app.lin_scheduler.start(&app.ldf_db);
                                        }
                                    } else if ui.button("Stop").clicked() {
                                        app.lin_scheduler.stop();
                                    }
                                    ui.label(if app.lin_scheduler.running {
                                        "RUNNING"
                                    } else {
                                        "stopped"
                                    });
                                });

                                ui.label(format!(
                                    "Current entry index: {}",
                                    app.lin_scheduler.current_entry_idx
                                ));
                                ui.label(format!(
                                    "TX overrides: {}",
                                    app.lin_scheduler.master_tx_overrides.len()
                                ));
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
                                    !is_simulation
                                        && is_running
                                        && can1_enabled
                                        && can1_protocol == ChannelProtocol::Lin,
                                    is_simulation,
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
                                    !is_simulation
                                        && is_running
                                        && can2_enabled
                                        && can2_protocol == ChannelProtocol::Lin,
                                    is_simulation,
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
