use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};

use crate::dbc::DbcDatabase;
use crate::state::WorkerCommand;
use crate::tx_generator::TxMessageEntry;
use crate::ui::theme::AppColors;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_channel_tx_table(
    channel: u8,
    title: &str,
    can_transmit: bool,
    entries: &mut Vec<TxMessageEntry>,
    dbc: &DbcDatabase,
    selected: &mut Option<(u8, usize)>,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    ui: &mut egui::Ui,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().color(AppColors::DBC_NAME));
        if ui.small_button("+ Add Message").clicked() {
            let next_idx = entries.len() + 1;
            entries.push(TxMessageEntry::new(channel, next_idx));
            *selected = Some((channel, entries.len() - 1));
        }
    });

    ui.separator();

    let mut row_to_remove: Option<usize> = None;

    TableBuilder::new(ui)
        .id_salt(format!("tx_gen_table_ch_{channel}"))
        .striped(true)
        .sense(egui::Sense::click())
        .column(Column::initial(22.0)) // Radio Select
        .column(Column::initial(60.0)) // ID
        .column(Column::initial(24.0)) // FD
        .column(Column::initial(54.0)) // DLC + Vertical Spinner
        .column(Column::remainder().at_least(85.0)) // Data
        .column(Column::initial(85.0)) // Comment
        .column(Column::initial(62.0)) // Cycle (ms)
        .column(Column::initial(26.0)) // Cyclic On/Off
        .column(Column::initial(56.0)) // Event Send
        .column(Column::initial(22.0)) // Delete
        .header(20.0, |mut header| {
            header.col(|ui| {
                ui.strong("");
            });
            header.col(|ui| {
                ui.strong("ID");
            });
            header.col(|ui| {
                ui.strong("FD");
            });
            header.col(|ui| {
                ui.strong("DLC");
            });
            header.col(|ui| {
                ui.strong("Data (Hex)");
            });
            header.col(|ui| {
                ui.strong("Comment");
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
                let is_selected = *selected == Some((channel, idx));
                row.set_selected(is_selected);

                let entry = &mut entries[idx];

                // 0. Radio Select
                row.col(|ui| {
                    if ui.radio(is_selected, "").clicked() {
                        *selected = Some((channel, idx));
                    }
                });

                // 1. ID (with DBC Message Name tooltip on hover)
                row.col(|ui| {
                    let resp =
                        ui.add(egui::TextEdit::singleline(&mut entry.id_input).desired_width(52.0));
                    if let Some(msg_name) = dbc.lookup_name(entry.id, entry.is_extended) {
                        resp.clone().on_hover_text(msg_name);
                    }
                    if resp.gained_focus() || resp.clicked() {
                        *selected = Some((channel, idx));
                    }
                    if resp.changed() {
                        entry.sync_id_from_input();
                    }
                });

                // 2. FD
                row.col(|ui| {
                    if ui.checkbox(&mut entry.is_fd, "").changed() {
                        *selected = Some((channel, idx));
                        entry.clamp_and_sync_data();
                    }
                });

                // 3. DLC with Vertically Stacked Up/Down Spinner Buttons
                row.col(|ui| {
                    let max_dlc = if entry.is_fd { 15 } else { 8 };
                    if entry.dlc > max_dlc {
                        entry.dlc = max_dlc;
                    }

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;

                        let resp = ui.add(
                            egui::DragValue::new(&mut entry.dlc)
                                .range(0..=max_dlc)
                                .speed(0.1),
                        );
                        if resp.gained_focus() || resp.dragged() || resp.clicked() {
                            *selected = Some((channel, idx));
                        }
                        if resp.drag_stopped()
                            || resp.lost_focus()
                            || (resp.has_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                        {
                            entry.dlc = entry.dlc.min(max_dlc);
                            entry.clamp_and_sync_data();
                        }

                        let (inc_clicked, dec_clicked) =
                            super::stepper::render_vertical_stepper(ui, entry.dlc < max_dlc, entry.dlc > 0);

                        if inc_clicked {
                            *selected = Some((channel, idx));
                            entry.dlc = (entry.dlc + 1).min(max_dlc);
                            entry.clamp_and_sync_data();
                        }
                        if dec_clicked {
                            *selected = Some((channel, idx));
                            entry.dlc = entry.dlc.saturating_sub(1);
                            entry.clamp_and_sync_data();
                        }
                    });
                });

                // 4. Data (Hex) — unlocked while typing; final `entry.data` is capped to DLC
                row.col(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut entry.data_input).desired_width(90.0),
                    );
                    if resp.gained_focus() || resp.clicked() {
                        *selected = Some((channel, idx));
                    }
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

                // 5. Comment / Label
                row.col(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut entry.comment)
                            .desired_width(80.0)
                            .hint_text("Comment..."),
                    );
                    if !entry.comment.is_empty() {
                        resp.clone().on_hover_text(&entry.comment);
                    }
                    if resp.gained_focus() || resp.clicked() {
                        *selected = Some((channel, idx));
                    }
                });

                // 6. Cycle
                row.col(|ui| {
                    let resp = ui.add(
                        egui::DragValue::new(&mut entry.cycle_ms)
                            .range(1..=60_000)
                            .suffix(" ms"),
                    );
                    if resp.gained_focus() || resp.dragged() || resp.clicked() {
                        *selected = Some((channel, idx));
                    }
                });

                // 7. Cyclic Active
                row.col(|ui| {
                    let resp = ui.add_enabled(
                        can_transmit,
                        egui::Checkbox::new(&mut entry.cyclic_active, ""),
                    );
                    if resp.changed() || resp.clicked() {
                        *selected = Some((channel, idx));
                    }
                });

                // 8. Event Send (sends zero-padded/clamped payload matching selected DLC)
                row.col(|ui| {
                    if ui
                        .add_enabled(can_transmit, egui::Button::new("⚡ Send"))
                        .clicked()
                    {
                        *selected = Some((channel, idx));
                        let _ = cmd_tx.send(WorkerCommand::SendCustomFrame {
                            channel,
                            id: entry.id,
                            is_extended: entry.is_extended,
                            is_fd: entry.is_fd,
                            data: entry.payload_for_tx(),
                        });
                    }
                });

                // 9. Delete
                row.col(|ui| {
                    if entries.len() > 1 && ui.small_button("×").clicked() {
                        row_to_remove = Some(idx);
                    }
                });

                if row.response().clicked() {
                    *selected = Some((channel, idx));
                }
            });
        });

    if let Some(idx) = row_to_remove {
        entries.remove(idx);
        if *selected == Some((channel, idx)) {
            *selected = Some((channel, idx.saturating_sub(1)));
        }
    }
}
