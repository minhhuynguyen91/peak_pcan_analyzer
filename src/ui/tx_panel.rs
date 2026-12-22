use std::sync::atomic::Ordering;

use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};

use super::theme::{self, AppColors};
use super::PcanProFdApp;
use crate::state::{ChannelProtocol, WorkerCommand};
use crate::tx_generator::TxMessageEntry;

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
    let stats = app.stats.clone();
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
            .with_inner_size([900.0, 400.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                if let Ok(mut guard) = stats.tx_list.lock() {
                    guard.show_tx_window = false;
                }
            }

            egui::CentralPanel::default().show(popup_ctx, |ui| {
                let Ok(mut tx_guard) = stats.tx_list.lock() else {
                    return;
                };

                ui.columns(2, |cols| {
                    cols[0].group(|ui| {
                        render_channel_tx_table(
                            1,
                            &channel1_title,
                            is_running && can1_enabled && can1_protocol == ChannelProtocol::Can,
                            tx_guard.entries_mut(1),
                            &cmd_tx,
                            ui,
                        );
                    });
                    cols[1].group(|ui| {
                        render_channel_tx_table(
                            2,
                            &channel2_title,
                            is_running && can2_enabled && can2_protocol == ChannelProtocol::Can,
                            tx_guard.entries_mut(2),
                            &cmd_tx,
                            ui,
                        );
                    });
                });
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

fn render_channel_tx_table(
    channel: u8,
    title: &str,
    can_transmit: bool,
    entries: &mut Vec<TxMessageEntry>,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    ui: &mut egui::Ui,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().color(AppColors::DBC_NAME));
        if ui.small_button("➕ Add Message").clicked() {
            let next_idx = entries.len() + 1;
            entries.push(TxMessageEntry::new(channel, next_idx));
        }
    });

    ui.separator();

    let mut row_to_remove: Option<usize> = None;

    TableBuilder::new(ui)
        .id_salt(format!("tx_gen_table_ch_{channel}"))
        .striped(true)
        .column(Column::initial(60.0)) // ID
        .column(Column::initial(26.0)) // FD
        .column(Column::remainder().at_least(105.0)) // Data
        .column(Column::initial(68.0)) // Cycle (ms)
        .column(Column::initial(34.0)) // Cyclic On/Off
        .column(Column::initial(60.0)) // Event Send
        .column(Column::initial(24.0)) // Delete
        .header(20.0, |mut header| {
            header.col(|ui| {
                ui.strong("ID");
            });
            header.col(|ui| {
                ui.strong("FD");
            });
            header.col(|ui| {
                ui.strong("Data (Hex)");
            });
            header.col(|ui| {
                ui.strong("Cycle");
            });
            header.col(|ui| {
                ui.strong("On");
            });
            header.col(|ui| {
                ui.strong("Event");
            });
            header.col(|ui| {
                ui.strong("");
            });
        })
        .body(|body| {
            body.rows(24.0, entries.len(), |mut row| {
                let idx = row.index();
                let entry = &mut entries[idx];

                row.col(|ui| {
                    let resp =
                        ui.add(egui::TextEdit::singleline(&mut entry.id_input).desired_width(52.0));
                    if resp.changed() {
                        entry.sync_id_from_input();
                    }
                });

                row.col(|ui| {
                    ui.checkbox(&mut entry.is_fd, "");
                });

                row.col(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut entry.data_input).desired_width(110.0),
                    );
                    if resp.changed() {
                        entry.sync_data_from_input();
                    }
                    if resp.lost_focus()
                        || (resp.has_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                    {
                        entry.normalize_data_input();
                    }
                });

                row.col(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut entry.cycle_ms)
                            .range(1..=60_000)
                            .suffix(" ms"),
                    );
                });

                row.col(|ui| {
                    ui.add_enabled(
                        can_transmit,
                        egui::Checkbox::new(&mut entry.cyclic_active, ""),
                    );
                });

                row.col(|ui| {
                    if ui
                        .add_enabled(can_transmit, egui::Button::new("⚡ Send"))
                        .clicked()
                    {
                        let _ = cmd_tx.send(WorkerCommand::SendCustomFrame {
                            channel,
                            id: entry.id,
                            is_extended: entry.is_extended,
                            is_fd: entry.is_fd,
                            data: entry.data.clone(),
                        });
                    }
                });

                row.col(|ui| {
                    if entries.len() > 1 && ui.small_button("✖").clicked() {
                        row_to_remove = Some(idx);
                    }
                });
            });
        });

    if let Some(idx) = row_to_remove {
        entries.remove(idx);
    }
}
