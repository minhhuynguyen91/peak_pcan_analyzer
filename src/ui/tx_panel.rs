use std::sync::atomic::Ordering;
use std::sync::Arc;

use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};

use super::theme::{self, AppColors};
use super::{PcanProFdApp, TraceUiState};
use crate::dbc::{
    extract_signal_bits, pack_signal_bits, raw_to_signed, DbcDatabase, EditableDbcSignal,
};
use crate::state::{ChannelProtocol, WorkerCommand};
use crate::tx_generator::TxMessageEntry;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    Signals,
    RawData,
}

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
                                render_channel_tx_table(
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
                                render_channel_tx_table(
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
                            lookup_dbc_in_trace_ui(&ui_guard, sel_ch, entry.id, entry.is_extended);
                        render_bottom_inspector(sel_ch, sel_idx, entry, dbc_match, ui);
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

#[allow(clippy::too_many_arguments)]
fn render_channel_tx_table(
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
                            render_vertical_stepper(ui, entry.dlc < max_dlc, entry.dlc > 0);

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

                // 8. Event Send
                row.col(|ui| {
                    if ui
                        .add_enabled(can_transmit, egui::Button::new("⚡ Send"))
                        .clicked()
                    {
                        *selected = Some((channel, idx));
                        let max_len = entry.max_data_len();
                        let payload = entry.data.iter().copied().take(max_len).collect();
                        let _ = cmd_tx.send(WorkerCommand::SendCustomFrame {
                            channel,
                            id: entry.id,
                            is_extended: entry.is_extended,
                            is_fd: entry.is_fd,
                            data: payload,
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

/// Renders vertically stacked Up (top) and Down (bottom) vector triangle buttons
/// without relying on Unicode font glyphs.
fn render_vertical_stepper(ui: &mut egui::Ui, can_inc: bool, can_dec: bool) -> (bool, bool) {
    let mut inc_clicked = false;
    let mut dec_clicked = false;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let btn_size = egui::vec2(14.0, 9.5);

        // Top button: Up triangle
        let (up_rect, up_resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
        if ui.is_rect_visible(up_rect) {
            let visuals = if can_inc {
                ui.style().interact(&up_resp)
            } else {
                &ui.visuals().widgets.noninteractive
            };
            ui.painter().rect_filled(up_rect, 2.0, visuals.bg_fill);
            ui.painter()
                .rect_stroke(up_rect, 2.0, visuals.bg_stroke, egui::StrokeKind::Inside);

            let c = up_rect.center();
            let dx = 3.2;
            let dy = 2.0;
            let points = vec![
                egui::pos2(c.x, c.y - dy),
                egui::pos2(c.x + dx, c.y + dy),
                egui::pos2(c.x - dx, c.y + dy),
            ];
            ui.painter().add(egui::Shape::convex_polygon(
                points,
                visuals.fg_stroke.color,
                egui::Stroke::NONE,
            ));
        }
        if can_inc && up_resp.clicked() {
            inc_clicked = true;
        }

        // Bottom button: Down triangle
        let (dn_rect, dn_resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
        if ui.is_rect_visible(dn_rect) {
            let visuals = if can_dec {
                ui.style().interact(&dn_resp)
            } else {
                &ui.visuals().widgets.noninteractive
            };
            ui.painter().rect_filled(dn_rect, 2.0, visuals.bg_fill);
            ui.painter()
                .rect_stroke(dn_rect, 2.0, visuals.bg_stroke, egui::StrokeKind::Inside);

            let c = dn_rect.center();
            let dx = 3.2;
            let dy = 2.0;
            let points = vec![
                egui::pos2(c.x - dx, c.y - dy),
                egui::pos2(c.x + dx, c.y - dy),
                egui::pos2(c.x, c.y + dy),
            ];
            ui.painter().add(egui::Shape::convex_polygon(
                points,
                visuals.fg_stroke.color,
                egui::Stroke::NONE,
            ));
        }
        if can_dec && dn_resp.clicked() {
            dec_clicked = true;
        }
    });

    (inc_clicked, dec_clicked)
}

fn render_bottom_inspector(
    channel: u8,
    row_idx: usize,
    entry: &mut TxMessageEntry,
    dbc_match: Option<(String, Vec<EditableDbcSignal>)>,
    ui: &mut egui::Ui,
) {
    let tab_id = ui.make_persistent_id(("tx_inspector_tab", channel, row_idx));
    let has_dbc = dbc_match.is_some();

    let mut active_tab = ui.data_mut(|d| {
        d.get_temp::<BottomTab>(tab_id).unwrap_or(if has_dbc {
            BottomTab::Signals
        } else {
            BottomTab::RawData
        })
    });

    if !has_dbc {
        active_tab = BottomTab::RawData;
    }

    ui.horizontal(|ui| {
        if let Some((ref msg_name, _)) = dbc_match {
            ui.selectable_value(&mut active_tab, BottomTab::Signals, "Signals");
            ui.selectable_value(&mut active_tab, BottomTab::RawData, "Raw Data");
            ui.separator();
            ui.label(
                RichText::new(format!("CAN {channel} • 0x{:03X} ({msg_name})", entry.id))
                    .strong()
                    .color(AppColors::DBC_NAME),
            );
        } else {
            ui.selectable_value(&mut active_tab, BottomTab::RawData, "Raw Data");
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "CAN {channel} • 0x{:03X} (Not in DBC — {} Bytes)",
                    entry.id,
                    entry.max_data_len()
                ))
                .weak(),
            );
        }

        ui.separator();
        ui.label(RichText::new("Comment:").weak());
        ui.add(
            egui::TextEdit::singleline(&mut entry.comment)
                .desired_width(ui.available_width().max(140.0))
                .hint_text("Add note to identify this message..."),
        );
    });

    ui.data_mut(|d| d.insert_temp(tab_id, active_tab));
    ui.separator();

    match active_tab {
        BottomTab::Signals => {
            if let Some((_, signals)) = dbc_match {
                render_dbc_signals_table(channel, row_idx, entry, &signals, ui);
            }
        }
        BottomTab::RawData => {
            render_raw_byte_cells(channel, row_idx, entry, ui);
        }
    }
}

fn render_dbc_signals_table(
    channel: u8,
    row_idx: usize,
    entry: &mut TxMessageEntry,
    signals: &[EditableDbcSignal],
    ui: &mut egui::Ui,
) {
    let target_len = entry.max_data_len();
    let mut padded_buffer: Vec<u8> = entry.data.iter().copied().take(target_len).collect();
    if padded_buffer.len() < target_len {
        padded_buffer.resize(target_len, 0);
    }

    TableBuilder::new(ui)
        .id_salt(("tx_dbc_signals_table", channel, row_idx))
        .striped(true)
        .column(Column::initial(190.0).resizable(true)) // Name
        .column(Column::initial(100.0)) // Raw Value
        .column(Column::initial(140.0)) // Phys Value / Enum
        .column(Column::initial(60.0)) // Unit
        .column(Column::initial(65.0)) // Start Bit
        .column(Column::remainder().at_least(55.0)) // Length
        .header(20.0, |mut header| {
            header.col(|ui| {
                ui.strong("Name");
            });
            header.col(|ui| {
                ui.strong("Raw Value");
            });
            header.col(|ui| {
                ui.strong("Phys Value");
            });
            header.col(|ui| {
                ui.strong("Unit");
            });
            header.col(|ui| {
                ui.strong("Start Bit");
            });
            header.col(|ui| {
                ui.strong("Length");
            });
        })
        .body(|body| {
            body.rows(22.0, signals.len(), |mut row| {
                let sig = &signals[row.index()];
                let mut raw_unsigned = extract_signal_bits(
                    &padded_buffer,
                    sig.start_bit,
                    sig.length,
                    sig.is_big_endian,
                );

                let numeric_raw = if sig.is_signed {
                    raw_to_signed(raw_unsigned, sig.length) as f64
                } else {
                    raw_unsigned as f64
                };
                let mut phys_val = numeric_raw * sig.factor + sig.offset;

                // Name
                row.col(|ui| {
                    ui.label(&sig.name);
                });

                // Raw Value
                row.col(|ui| {
                    let max_raw = if sig.length >= 64 {
                        u64::MAX
                    } else {
                        (1u64 << sig.length) - 1
                    };
                    if ui
                        .add(egui::DragValue::new(&mut raw_unsigned).range(0..=max_raw))
                        .changed()
                    {
                        if entry.data.len() < target_len {
                            entry.data.resize(target_len, 0);
                        }
                        pack_signal_bits(
                            &mut entry.data,
                            sig.start_bit,
                            sig.length,
                            sig.is_big_endian,
                            raw_unsigned,
                        );
                        padded_buffer = entry.data.iter().copied().take(target_len).collect();
                        entry.normalize_data_input();
                    }
                });

                // Phys Value (with ComboBox dropdown if value_descriptions exist in DBC)
                row.col(|ui| {
                    if !sig.value_descriptions.is_empty() {
                        let current_desc = sig
                            .value_descriptions
                            .iter()
                            .find(|(raw_id, _)| (*raw_id - numeric_raw).abs() < f64::EPSILON)
                            .map(|(_, desc)| desc.clone())
                            .unwrap_or_else(|| format!("{phys_val}"));

                        egui::ComboBox::from_id_salt((
                            "sig_val_desc",
                            channel,
                            row_idx,
                            &sig.name,
                        ))
                        .selected_text(current_desc)
                        .width(130.0)
                        .show_ui(ui, |ui| {
                            for (raw_id, desc) in &sig.value_descriptions {
                                let selected = (*raw_id - numeric_raw).abs() < f64::EPSILON;
                                if ui.selectable_label(selected, desc).clicked() {
                                    if entry.data.len() < target_len {
                                        entry.data.resize(target_len, 0);
                                    }
                                    let packed = if sig.is_signed {
                                        (*raw_id as i64) as u64
                                    } else {
                                        *raw_id as u64
                                    };
                                    pack_signal_bits(
                                        &mut entry.data,
                                        sig.start_bit,
                                        sig.length,
                                        sig.is_big_endian,
                                        packed,
                                    );
                                    padded_buffer =
                                        entry.data.iter().copied().take(target_len).collect();
                                    entry.normalize_data_input();
                                }
                            }
                        });
                    } else {
                        let step = if sig.factor.abs() > 0.0 {
                            sig.factor.abs()
                        } else {
                            0.1
                        };
                        if ui
                            .add(egui::DragValue::new(&mut phys_val).speed(step))
                            .changed()
                        {
                            if entry.data.len() < target_len {
                                entry.data.resize(target_len, 0);
                            }
                            let factor = if sig.factor == 0.0 { 1.0 } else { sig.factor };
                            let scaled = ((phys_val - sig.offset) / factor).round();
                            let packed = if sig.is_signed {
                                (scaled as i64) as u64
                            } else {
                                scaled.max(0.0) as u64
                            };
                            pack_signal_bits(
                                &mut entry.data,
                                sig.start_bit,
                                sig.length,
                                sig.is_big_endian,
                                packed,
                            );
                            padded_buffer = entry.data.iter().copied().take(target_len).collect();
                            entry.normalize_data_input();
                        }
                    }
                });

                // Unit
                row.col(|ui| {
                    ui.label(&sig.unit);
                });

                // Start Bit
                row.col(|ui| {
                    ui.label(sig.start_bit.to_string());
                });

                // Length
                row.col(|ui| {
                    ui.label(sig.length.to_string());
                });
            });
        });
}

fn render_raw_byte_cells(channel: u8, row_idx: usize, entry: &mut TxMessageEntry, ui: &mut egui::Ui) {
    let byte_count = entry.max_data_len();
    if byte_count == 0 {
        ui.label("DLC is 0 — no payload bytes.");
        return;
    }

    let mut any_byte_changed = false;

    egui::ScrollArea::vertical()
        .id_salt(("raw_bytes_scroll", channel, row_idx))
        .show(ui, |ui| {
            for chunk_start in (0..byte_count).step_by(8) {
                let chunk_end = (chunk_start + 8).min(byte_count);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Byte {:02}..{:02}:", chunk_start, chunk_end - 1))
                            .monospace()
                            .weak(),
                    );

                    for byte_idx in chunk_start..chunk_end {
                        let cell_id =
                            ui.make_persistent_id(("raw_byte_cell", channel, row_idx, byte_idx));
                        let byte_val = entry.data.get(byte_idx).copied().unwrap_or(0x00);
                        let current_hex = format!("{byte_val:02X}");

                        let mut buf = ui
                            .data_mut(|d| d.get_temp::<String>(cell_id))
                            .unwrap_or_else(|| current_hex.clone());

                        // Keep cell synchronized when `data` is edited externally, unless this cell is currently focused
                        let cell_has_focus = ui.ctx().memory(|m| m.has_focus(cell_id));
                        if !cell_has_focus
                            && u8::from_str_radix(buf.trim(), 16).ok() != Some(byte_val)
                        {
                            buf = current_hex;
                        }

                        ui.vertical(|ui| {
                            ui.label(RichText::new(format!("B{byte_idx}")).small().weak());
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut buf)
                                    .id(cell_id)
                                    .desired_width(26.0)
                                    .font(egui::TextStyle::Monospace),
                            );

                            if resp.changed() {
                                let filtered: String =
                                    buf.chars().filter(|c| c.is_ascii_hexdigit()).take(2).collect();
                                buf = filtered.to_uppercase();
                                if let Ok(val) = u8::from_str_radix(&buf, 16) {
                                    if entry.data.len() <= byte_idx {
                                        entry.data.resize(byte_idx + 1, 0x00);
                                    }
                                    entry.data[byte_idx] = val;
                                    any_byte_changed = true;
                                }
                            }

                            if resp.lost_focus() {
                                let latest = entry.data.get(byte_idx).copied().unwrap_or(0x00);
                                buf = format!("{latest:02X}");
                            }

                            ui.data_mut(|d| d.insert_temp(cell_id, buf));
                        });
                    }
                });
                ui.add_space(4.0);
            }
        });

    if any_byte_changed {
        entry.normalize_data_input();
    }
}

fn lookup_dbc_in_trace_ui(
    ui_guard: &TraceUiState,
    channel: u8,
    can_id: u32,
    is_extended: bool,
) -> Option<(String, Vec<EditableDbcSignal>)> {
    let primary_dbc = if channel == 1 {
        &ui_guard.dbc_can1
    } else {
        &ui_guard.dbc_can2
    };

    let find_in_db = |db: &DbcDatabase| {
        db.editable_message(can_id, is_extended)
            .or_else(|| db.editable_message(can_id, !is_extended))
    };

    find_in_db(primary_dbc).or_else(|| {
        if channel == 2 && ui_guard.dbc_can2.loaded_file_name.is_none() {
            find_in_db(&ui_guard.dbc_can1)
        } else {
            None
        }
    })
}
