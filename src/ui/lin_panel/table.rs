use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};

use crate::lin_generator::LinMessageEntry;
use crate::state::WorkerCommand;
use crate::ui::theme::AppColors;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_channel_lin_table(
    channel: u8,
    title: &str,
    lin_transmit: bool,
    is_simulation: bool,
    entries: &mut Vec<LinMessageEntry>,
    selected: &mut Option<(u8, usize)>,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    ui: &mut egui::Ui,
) {
    // ── Header Bar with Status Pill & Right-Aligned Action ───────────────────
    ui.horizontal(|ui| {
        let title_color = if lin_transmit {
            AppColors::DBC_NAME
        } else {
            ui.visuals().weak_text_color()
        };
        ui.label(RichText::new(title).strong().color(title_color));

        // Status badge
        let (badge_text, badge_color) = if lin_transmit {
            ("TX ACTIVE", Color32::from_rgb(76, 175, 80))
        } else {
            ("TX DISABLED", Color32::from_rgb(158, 158, 158))
        };
        ui.label(
            RichText::new(format!("[{badge_text}]"))
                .small()
                .strong()
                .color(badge_color),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("+ Add Message").clicked() {
                let next_idx = entries.len() + 1;
                entries.push(LinMessageEntry::new(channel, next_idx));
                *selected = Some((channel, entries.len() - 1));
            }
        });
    });

    ui.separator();

    let mut row_to_remove: Option<usize> = None;

    // Tighten horizontal cell spacing so all 10 columns fit cleanly without clipping
    ui.spacing_mut().item_spacing.x = 4.0;

    egui::ScrollArea::horizontal()
        .id_salt(format!("lin_gen_hscroll_ch_{channel}"))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            TableBuilder::new(ui)
                .id_salt(format!("lin_gen_table_ch_{channel}"))
                .striped(true)
                .sense(egui::Sense::click())
                .column(Column::exact(18.0)) // 0. Radio Select
                .column(Column::exact(50.0)) // 1. Frame ID
                .column(Column::exact(38.0)) // 2. Len
                .column(Column::remainder().at_least(92.0)) // 3. Data (Hex)
                .column(Column::exact(74.0)) // 4. Comment
                .column(Column::exact(58.0)) // 5. Cycle
                .column(Column::exact(22.0)) // 6. On
                .column(Column::exact(76.0)) // 7. Checksum
                .column(Column::exact(54.0)) // 8. Event
                .column(Column::exact(22.0)) // 9. Delete
                .header(22.0, |mut header| {
                    header.col(|_| {});
                    header.col(|ui| {
                        ui.strong("ID");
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
                    header.col(|_| {});
                })
                .body(|body| {
                    body.rows(25.0, entries.len(), |mut row| {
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
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut entry.frame_id_input)
                                    .desired_width(46.0)
                                    .font(egui::TextStyle::Monospace),
                            );
                            if resp.gained_focus() || resp.clicked() {
                                *selected = Some((channel, idx));
                            }
                            if resp.changed() {
                                entry.sync_frame_id_from_input();
                            }
                        });

                        // 2. Length
                        row.col(|ui| {
                            let mut length = entry.length.min(8);
                            let resp =
                                ui.add(egui::DragValue::new(&mut length).range(0..=8).speed(0.1));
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
                                egui::TextEdit::singleline(&mut entry.data_input)
                                    .desired_width(ui.available_width())
                                    .font(egui::TextStyle::Monospace),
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
                                    .desired_width(70.0)
                                    .hint_text("Note..."),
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
                            let disabled_tip = if is_simulation {
                                "LIN Generator is not available in simulation yet"
                            } else {
                                "Enable LIN protocol & start hardware to transmit"
                            };
                            let resp = ui
                                .add_enabled(
                                    lin_transmit,
                                    egui::Checkbox::new(&mut entry.cyclic_active, ""),
                                )
                                .on_disabled_hover_text(disabled_tip);
                            if resp.changed() || resp.clicked() {
                                *selected = Some((channel, idx));
                            }
                        });

                        // 7. Checksum type (explicit width prevents column overflow)
                        row.col(|ui| {
                            let combo_resp =
                                egui::ComboBox::from_id_salt(("checksum", channel, idx))
                                    .width(72.0)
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
                            if combo_resp.response.clicked() {
                                *selected = Some((channel, idx));
                            }
                        });

                        // 8. Event Send
                        row.col(|ui| {
                            let disabled_tip = if is_simulation {
                                "LIN Generator is not available in simulation yet"
                            } else {
                                "Enable LIN protocol & start hardware to transmit"
                            };
                            let send_btn = ui
                                .add_enabled(lin_transmit, egui::Button::new("⚡ Send").small())
                                .on_disabled_hover_text(disabled_tip);
                            if send_btn.clicked() && lin_transmit {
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
                            if entries.len() > 1
                                && ui
                                    .add(egui::Button::new("×").small())
                                    .on_hover_text("Remove message")
                                    .clicked()
                            {
                                row_to_remove = Some(idx);
                            }
                        });

                        if row.response().clicked() {
                            *selected = Some((channel, idx));
                        }
                    });
                });
        });

    if let Some(idx) = row_to_remove {
        entries.remove(idx);
        if *selected == Some((channel, idx)) {
            *selected = Some((channel, idx.saturating_sub(1)));
        }
    }
}
