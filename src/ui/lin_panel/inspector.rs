use crate::ldf::LdfFrame;
use crate::lin_generator::LinMessageEntry;
use crate::ui::theme::AppColors;
use eframe::egui::{self, RichText};

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinBottomTab {
    Signals,
    RawData,
}

pub(super) fn render_bottom_inspector(
    channel: u8,
    row_idx: usize,
    entry: &mut LinMessageEntry,
    ldf_frame: Option<&LdfFrame>,
    ui: &mut egui::Ui,
) {
    let tab_id = ui.make_persistent_id(("lin_inspector_tab", channel, row_idx));
    let has_ldf = ldf_frame.is_some();

    let mut active_tab = ui.data_mut(|d| {
        d.get_temp::<LinBottomTab>(tab_id).unwrap_or(if has_ldf {
            LinBottomTab::Signals
        } else {
            LinBottomTab::RawData
        })
    });

    if !has_ldf {
        active_tab = LinBottomTab::RawData;
    }

    ui.horizontal(|ui| {
        if let Some(frame) = ldf_frame {
            ui.selectable_value(&mut active_tab, LinBottomTab::Signals, "Signals");
            ui.selectable_value(&mut active_tab, LinBottomTab::RawData, "Raw Data");
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "LIN {channel} • 0x{:02X} ({})",
                    entry.frame_id, frame.name
                ))
                .strong()
                .color(AppColors::DBC_NAME),
            );
        } else {
            ui.selectable_value(&mut active_tab, LinBottomTab::RawData, "Raw Data");
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "LIN {channel} • 0x{:02X} (Not in LDF — {} Bytes)",
                    entry.frame_id,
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
        LinBottomTab::Signals => {
            if let Some(frame) = ldf_frame {
                super::ldf_signals::render_ldf_signals_table(channel, row_idx, entry, frame, ui);
            }
        }
        LinBottomTab::RawData => {
            super::raw_bytes::render_raw_byte_cells_lin(channel, row_idx, entry, ui);
        }
    }
}
