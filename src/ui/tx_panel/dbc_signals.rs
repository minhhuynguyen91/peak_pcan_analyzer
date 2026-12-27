use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::dbc::{extract_signal_bits, pack_signal_bits, raw_to_signed, EditableDbcSignal};
use crate::tx_generator::TxMessageEntry;

pub(super) fn render_dbc_signals_table(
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
