use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};

use crate::lin_generator::LinMessageEntry;
use crate::state::WorkerCommand;
use crate::ui::theme::AppColors;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_channel_lin_table(
    channel: u8,
    title: &str,
    lin_transmit: bool,
    entries: &mut Vec<LinMessageEntry>,
    selected: &mut Option<(u8, usize)>,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    ui: &mut egui::Ui,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().color(AppColors::DBC_NAME));
        if ui.small_button("+ Add Message").clicked() {
            let next_idx = entries.len() + 1;
            entries.push(LinMessageEntry::new(channel, next_idx));
            *selected = Some((channel, entries.len() - 1));
        }
    });

    ui.separator();

    let mut row_to_remove: Option<usize> = None;
    ui.spacing_mut().item_spacing.x = 4.0;

    TableBuilder::new(ui)
        .id_salt(format!("lin_gen_table_ch_{channel}"))
        .striped(true)
        .sense(egui::Sense::click())
        .column(Column::exact(18.0))                      // Radio Select
        .column(Column::exact(48.0))                      // Frame ID
        .column(Column::exact(38.0))                      // Len
        .column(Column::remainder().at_least(75.0))       // Data (Hex)
        .column(Column::exact(68.0))                      // Comment
        .column(Column::exact(54.0))                      // Cycle
        .column(Column::exact(22.0))                      // On
        .column(Column::exact(68.0))                      // Checksum
        .column(Column::exact(52.0))                      // Event
        .column(Column::exact(20.0))                      // Delete
        .header(20.0, |mut header| {
            header.col(|ui| {
                ui.strong("");
            });
            header.col(|ui| {
                ui.strong("Frame ID");
            });
            header.col(|ui| {
                ui.strong("Len");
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
                ui.strong("Checksum");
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

                // 1. Frame ID (PID)
                row.col(|ui| {
                    let resp =
                        ui.add(egui::TextEdit::singleline(&mut entry.frame_id_input).desired_width(52.0));
                    if resp.gained_focus() || resp.clicked() {
                        *selected = Some((channel, idx));
                    }
                    if resp.changed() {
                        entry.sync_frame_id_from_input();
                    }
                });

                // 2. Length
                row.col(|ui| {
                    let mut length = entry.length;
                    if length > 8 {
                        length = 8;
                    }
                    let resp = ui.add(
                        egui::DragValue::new(&mut length).range(0..=8).speed(0.1),
                    );
                    if resp.gained_focus() || resp.dragged() || resp.clicked() {
                        *selected = Some((channel, idx));
                    }
                    if resp.drag_stopped()
                        || resp.lost_focus()
                        || (resp.has_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                    {
                        entry.length = length.min(8);
                        entry.clamp_and_sync_data();
                    }
                });

                // 3. Data (Hex)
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

                // 4. Comment / Label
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

                // 5. Cycle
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

                // 6. Cyclic Active
                row.col(|ui| {
                    let resp = ui.add_enabled(
                        lin_transmit,
                        egui::Checkbox::new(&mut entry.cyclic_active, ""),
                    );
                    if resp.changed() || resp.clicked() {
                        *selected = Some((channel, idx));
                    }
                });

                // 7. Checksum type
                row.col(|ui| {
                    egui::ComboBox::from_id_salt(("checksum", channel, idx))
                        .selected_text(entry.checksum_type.label())
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut entry.checksum_type,
                                crate::state::LinChecksumType::Classic,
                                "Classic",
                            );
                            ui.selectable_value(
                                &mut entry.checksum_type,
                                crate::state::LinChecksumType::Enhanced,
                                "Enhanced",
                            );
                        });
                    if ui.ctx().input(|i| i.pointer.any_click()) {
                        *selected = Some((channel, idx));
                    }
                });

                // 8. Event Send
                row.col(|ui| {
                    if ui
                        .add_enabled(lin_transmit, egui::Button::new("⚡ Send"))
                        .clicked()
                    {
                        *selected = Some((channel, idx));
                        let _ = cmd_tx.send(WorkerCommand::SendLinFrame {
                            channel,
                            frame_id: entry.frame_id,
                            length: entry.length,
                            checksum_type: entry.checksum_type,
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
