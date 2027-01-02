use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};

use crate::dbc::DbcDatabase;
use crate::state::WorkerCommand;
use crate::tx_generator::fault::OutboundCanFrame;
use crate::tx_generator::TxMessageEntry;
use crate::ui::simulation::SimulationGeneratorHandle;
use crate::ui::theme::AppColors;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_channel_tx_table(
    channel: u8,
    title: &str,
    can_transmit: bool,
    is_simulation: bool,
    sim_gen: Option<&SimulationGeneratorHandle>,
    entries: &mut Vec<TxMessageEntry>,
    dbc: &DbcDatabase,
    selected: &mut Option<(u8, usize)>,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<WorkerCommand>,
    ui: &mut egui::Ui,
) {
    // ── Header Bar with Status Pill & Right-Aligned Action ───────────────────
    ui.horizontal(|ui| {
        let title_color = if can_transmit {
            AppColors::DBC_NAME
        } else {
            ui.visuals().weak_text_color()
        };
        ui.label(RichText::new(title).strong().color(title_color));

        let (badge_text, badge_color) = if can_transmit {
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
                entries.push(TxMessageEntry::new(channel, next_idx));
                *selected = Some((channel, entries.len() - 1));
            }
        });
    });

    ui.separator();

    let mut row_to_remove: Option<usize> = None;

    // Tighten horizontal cell spacing so all 10 columns fit cleanly without clipping
    ui.spacing_mut().item_spacing.x = 4.0;

    egui::ScrollArea::horizontal()
        .id_salt(format!("tx_gen_hscroll_ch_{channel}"))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            TableBuilder::new(ui)
                .id_salt(format!("tx_gen_table_ch_{channel}"))
                .striped(true)
                .sense(egui::Sense::click())
                .column(Column::exact(18.0)) // 0. Radio Select
                .column(Column::exact(56.0)) // 1. ID (fits 29-bit ext IDs)
                .column(Column::exact(22.0)) // 2. FD
                .column(Column::exact(52.0)) // 3. DLC + Vertical Spinner
                .column(Column::remainder().at_least(92.0)) // 4. Data (Hex)
                .column(Column::exact(76.0)) // 5. Comment
                .column(Column::exact(58.0)) // 6. Cycle (ms)
                .column(Column::exact(22.0)) // 7. Cyclic On/Off
                .column(Column::exact(54.0)) // 8. Event Send
                .column(Column::exact(22.0)) // 9. Delete
                .header(22.0, |mut header| {
                    header.col(|_| {});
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

                        // 1. ID (with DBC Message Name tooltip on hover)
                        row.col(|ui| {
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut entry.id_input)
                                    .desired_width(52.0)
                                    .font(egui::TextStyle::Monospace),
                            );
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
                            let resp = ui
                                .add(egui::Checkbox::new(&mut entry.is_fd, ""))
                                .on_hover_text("CAN FD frame (up to 64 bytes / DLC 15)");
                            if resp.changed() {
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
                                    super::stepper::render_vertical_stepper(
                                        ui,
                                        entry.dlc < max_dlc,
                                        entry.dlc > 0,
                                    );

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

                        // 5. Comment / Label
                        row.col(|ui| {
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut entry.comment)
                                    .desired_width(72.0)
                                    .hint_text("Note..."),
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
                            let disabled_tip = if is_simulation {
                                "Enable CAN protocol & start simulation to transmit"
                            } else {
                                "Enable CAN protocol & start hardware to transmit"
                            };
                            let resp = ui
                                .add_enabled(
                                    can_transmit,
                                    egui::Checkbox::new(&mut entry.cyclic_active, ""),
                                )
                                .on_disabled_hover_text(disabled_tip);
                            if resp.changed() || resp.clicked() {
                                *selected = Some((channel, idx));
                            }
                        });

                        // 8. Event Send (sends zero-padded/clamped payload matching selected DLC)
                        row.col(|ui| {
                            let disabled_tip = if is_simulation {
                                "Enable CAN protocol & start simulation to transmit"
                            } else {
                                "Enable CAN protocol & start hardware to transmit"
                            };
                            let send_btn = ui
                                .add_enabled(can_transmit, egui::Button::new("⚡ Send").small())
                                .on_disabled_hover_text(disabled_tip);
                            if send_btn.clicked() && can_transmit {
                                *selected = Some((channel, idx));
                                if is_simulation {
                                    if let Some(sim) = sim_gen {
                                        let frame = OutboundCanFrame::new(
                                            channel,
                                            entry.id,
                                            entry.is_extended,
                                            entry.is_fd,
                                            entry.payload_for_tx(),
                                        );
                                        let _ = sim.send_frame(frame);
                                    }
                                } else {
                                    let _ = cmd_tx.send(WorkerCommand::SendCustomFrame {
                                        channel,
                                        id: entry.id,
                                        is_extended: entry.is_extended,
                                        is_fd: entry.is_fd,
                                        brs: true,
                                        data: entry.payload_for_tx(),
                                    });
                                }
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
