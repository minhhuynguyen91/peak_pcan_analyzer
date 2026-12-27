use eframe::egui::{self, RichText};
use crate::dbc::EditableDbcSignal;
use crate::tx_generator::TxMessageEntry;
use crate::ui::theme::AppColors;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    Signals,
    RawData,
}

pub(super) fn render_bottom_inspector(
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
                super::dbc_signals::render_dbc_signals_table(channel, row_idx, entry, &signals, ui);
            }
        }
        BottomTab::RawData => {
            super::raw_bytes::render_raw_byte_cells(channel, row_idx, entry, ui);
        }
    }
}
