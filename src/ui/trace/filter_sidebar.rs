use std::collections::{BTreeSet, HashSet};

use eframe::egui::{self, Color32, RichText};

use crate::dbc::DbcDatabase;
use crate::filter::{AnalysisFilter, FilterGroup, TraceDisplayMode};
use crate::ui::theme::AppColors;

pub(super) fn render_filter_sidebar(
    filter: &mut AnalysisFilter,
    dbc: &DbcDatabase,
    channel: u8,
    expanded_rows: &mut HashSet<(u8, usize)>,
    ui: &mut egui::Ui,
) {
    egui::ScrollArea::vertical()
        .id_salt(format!("popup_filter_scroll_ch_{channel}"))
        .show(ui, |ui| {
            if ui.button("➕ Add Filter Group").clicked() {
                filter.add_group();
            }
            ui.separator();

            let mut group_to_remove: Option<usize> = None;
            for (idx, group) in filter.groups.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut group.enabled, "");
                    egui::CollapsingHeader::new(RichText::new(&group.name).strong())
                        .id_salt(format!("popup_ch_{channel}fg{idx}"))
                        .default_open(true)
                        .show(ui, |ui| {
                            render_single_group(group, dbc, channel, idx, ui);
                        });
                    if idx > 0 && ui.small_button("🗑").clicked() {
                        group_to_remove = Some(idx);
                    }
                });
                ui.separator();
            }
            if let Some(idx) = group_to_remove {
                filter.groups.remove(idx);
            }

            let previous_mode = filter.display_mode;
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Display:");
                egui::ComboBox::from_id_salt(("trace_display_mode", channel))
                    .selected_text(match filter.display_mode {
                        TraceDisplayMode::Chronological => "Time order",
                        TraceDisplayMode::GroupByMessage => "Group by message",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut filter.display_mode,
                            TraceDisplayMode::Chronological,
                            "Time order",
                        );
                        ui.selectable_value(
                            &mut filter.display_mode,
                            TraceDisplayMode::GroupByMessage,
                            "Group by message",
                        );
                    });
            });
            if filter.display_mode != previous_mode {
                expanded_rows.retain(|(ch, _)| *ch != channel);
            }
        });
}

fn render_single_group(
    group: &mut FilterGroup,
    dbc: &DbcDatabase,
    channel: u8,
    group_idx: usize,
    ui: &mut egui::Ui,
) {
    ui.add_enabled_ui(group.enabled, |ui| {
        render_id_filter_section(
            ui,
            format!("popup_ch_{channel}stop{group_idx}"),
            &mut group.stop_filter_enabled,
            "⛔ Stop",
            AppColors::STOP_CORAL,
            &mut group.stop_id_input,
            &mut group.stop_ids,
            dbc,
        );
        render_id_filter_section(
            ui,
            format!("popup_ch_{channel}pass{group_idx}"),
            &mut group.pass_filter_enabled,
            "✅ Pass",
            AppColors::PASS_GREEN,
            &mut group.pass_id_input,
            &mut group.pass_ids,
            dbc,
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn render_id_filter_section(
    ui: &mut egui::Ui,
    id_salt: String,
    enabled: &mut bool,
    header_label: &str,
    header_color: Color32,
    id_input: &mut String,
    ids: &mut BTreeSet<u32>,
    dbc: &DbcDatabase,
) {
    ui.horizontal(|ui| {
        ui.checkbox(enabled, "");
        ui.label(RichText::new(header_label).color(header_color).strong());
    });

    ui.indent(id_salt, |ui| {
        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(id_input)
                    .hint_text("Name / Hex ID")
                    .desired_width(105.0),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.small_button("+").clicked() || enter {
                if let Some(id) = dbc.resolve_id_or_name(id_input) {
                    ids.insert(id);
                    id_input.clear();
                }
            }
        });

        let mut to_remove = None;
        for &id in ids.iter() {
            ui.horizontal(|ui| {
                ui.label(format_filter_id_label(dbc, id));
                if ui.small_button("✖").clicked() {
                    to_remove = Some(id);
                }
            });
        }
        if let Some(id) = to_remove {
            ids.remove(&id);
        }
    });
}

fn format_filter_id_label(dbc: &DbcDatabase, id: u32) -> String {
    match dbc
        .lookup_name(id, false)
        .or_else(|| dbc.lookup_name(id, true))
    {
        Some(name) => format!("└ {name} (0x{id:X})"),
        None => format!("└ 0x{id:X}"),
    }
}
