use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::lin_generator::LinMessageEntry;
use crate::ldf::LdfFrame;

pub(super) fn render_ldf_signals_table(
    channel: u8,
    row_idx: usize,
    entry: &mut LinMessageEntry,
    frame: &LdfFrame,
    ui: &mut egui::Ui,
) {
    let target_len = entry.max_data_len();
    let mut padded_buffer: Vec<u8> = entry.data.iter().copied().take(target_len).collect();
    if padded_buffer.len() < target_len {
        padded_buffer.resize(target_len, 0);
    }

    TableBuilder::new(ui)
        .id_salt(("lin_ldf_signals_table", channel, row_idx))
        .striped(true)
        .column(Column::initial(190.0).resizable(true)) // Name
        .column(Column::initial(100.0)) // Raw Value
        .column(Column::initial(140.0)) // Start Bit
        .column(Column::initial(60.0)) // Length
        .column(Column::remainder().at_least(55.0)) // Bit Order
        .header(20.0, |mut header| {
            header.col(|ui| {
                ui.strong("Name");
            });
            header.col(|ui| {
                ui.strong("Raw Value");
            });
            header.col(|ui| {
                ui.strong("Start Bit");
            });
            header.col(|ui| {
                ui.strong("Length");
            });
            header.col(|ui| {
                ui.strong("Order");
            });
        })
        .body(|body| {
            body.rows(22.0, frame.signals.len(), |mut row| {
                let sig = &frame.signals[row.index()];
                let mut raw_unsigned = extract_signal_bits(
                    &padded_buffer,
                    sig.start_bit,
                    sig.length,
                    sig.is_big_endian,
                );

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

                // Start Bit
                row.col(|ui| {
                    ui.label(sig.start_bit.to_string());
                });

                // Length
                row.col(|ui| {
                    ui.label(sig.length.to_string());
                });

                // Bit Order
                row.col(|ui| {
                    ui.label(if sig.is_big_endian {
                        "Motorola"
                    } else {
                        "Intel"
                    });
                });
            });
        });
}

fn extract_signal_bits(buffer: &[u8], start_bit: u64, length: u64, is_big_endian: bool) -> u64 {
    if length == 0 || length > 64 {
        return 0;
    }
    let mut value: u64 = 0;
    for i in 0..length {
        let bit = if is_big_endian {
            start_bit + i
        } else {
            start_bit + (length - 1 - i)
        };
        let byte_idx = (bit / 8) as usize;
        let bit_idx = 7 - (bit % 8);
        if byte_idx < buffer.len() && (buffer[byte_idx] >> bit_idx) & 1 == 1 {
            value |= 1 << i;
        }
    }
    value
}

fn pack_signal_bits(
    buffer: &mut [u8],
    start_bit: u64,
    length: u64,
    is_big_endian: bool,
    value: u64,
) {
    if length == 0 || length > 64 {
        return;
    }
    for i in 0..length {
        let bit = if is_big_endian {
            start_bit + i
        } else {
            start_bit + (length - 1 - i)
        };
        let byte_idx = (bit / 8) as usize;
        let bit_idx = 7 - (bit % 8);
        if byte_idx < buffer.len() {
            let bit_val = (value >> i) & 1;
            if bit_val == 1 {
                buffer[byte_idx] |= 1 << bit_idx;
            } else {
                buffer[byte_idx] &= !(1 << bit_idx);
            }
        }
    }
}
