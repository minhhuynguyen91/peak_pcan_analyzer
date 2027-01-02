use crate::lin_generator::LinMessageEntry;
use eframe::egui::{self, RichText};

pub(super) fn render_raw_byte_cells_lin(
    channel: u8,
    row_idx: usize,
    entry: &mut LinMessageEntry,
    ui: &mut egui::Ui,
) {
    let byte_count = entry.max_data_len();
    if byte_count == 0 {
        ui.label("Length is 0 — no payload bytes.");
        return;
    }

    let mut any_byte_changed = false;

    egui::ScrollArea::vertical()
        .id_salt(("lin_raw_bytes_scroll", channel, row_idx))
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
                        let cell_id = ui.make_persistent_id((
                            "lin_raw_byte_cell",
                            channel,
                            row_idx,
                            byte_idx,
                        ));
                        let byte_val = entry.data.get(byte_idx).copied().unwrap_or(0x00);
                        let current_hex = format!("{byte_val:02X}");

                        let mut buf = ui
                            .data_mut(|d| d.get_temp::<String>(cell_id))
                            .unwrap_or_else(|| current_hex.clone());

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
                                let filtered: String = buf
                                    .chars()
                                    .filter(|c| c.is_ascii_hexdigit())
                                    .take(2)
                                    .collect();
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
