use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

use eframe::egui::{self, RichText};

use super::table::collect_channel_frames;
use crate::dbc::DbcDatabase;
use crate::export::{export_trace_frames, ExportFormat};
use crate::filter::AnalysisFilter;
use crate::state::SharedStats;
use crate::ui::theme::AppColors;
use crate::ui::TraceUiState;

pub(super) fn render_popup_toolbar(
    channel: u8,
    filter: &mut AnalysisFilter,
    dbc: &mut DbcDatabase,
    dbc_error: &mut Option<String>,
    expanded_rows: &mut HashSet<(u8, usize)>,
    stats: &SharedStats,
    ui: &mut egui::Ui,
) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let filter_btn = egui::Button::new("⧩ Filter").selected(filter.sidebar_open);
        if ui
            .add(filter_btn)
            .on_hover_text("Show/Hide Analysis Filter Tree")
            .clicked()
        {
            filter.sidebar_open = !filter.sidebar_open;
        }

        ui.separator();

        if ui.button(format!("📂 Load CAN {channel} DBC")).clicked() {
            load_dbc_with_dialog(channel, dbc, dbc_error);
        }

        if let Some(name) = &dbc.loaded_file_name {
            ui.label(RichText::new(format!("📄 {name}")).color(AppColors::DBC_NAME));
        } else {
            ui.label(
                RichText::new("No DBC")
                    .color(AppColors::TEXT_MUTED)
                    .italics(),
            );
        }

        ui.separator();

        ui.label("🔍");
        ui.add(
            egui::TextEdit::singleline(&mut filter.search_query)
                .hint_text("<Search Name, ID, Data>")
                .desired_width(150.0),
        );
        if !filter.search_query.is_empty() && ui.small_button("✖").clicked() {
            filter.search_query.clear();
        }

        ui.separator();

        if ui.button("💾 Export").clicked() {
            export_channel_traces(channel, stats, dbc);
        }

        if ui.button("🗑 Clear").clicked() {
            if let Ok(mut trace) = stats.trace_frames.lock() {
                trace.retain(|f| f.channel != channel);
            }
            expanded_rows.retain(|(ch, _)| *ch != channel);
        }
    });
    ui.add_space(4.0);
}

pub(super) fn export_combined_traces(stats: &SharedStats, trace_ui: &Mutex<TraceUiState>) {
    let Some((path, format)) = pick_export_path("gateway_trace.asc") else {
        return;
    };

    let all_frames: Vec<_> = stats
        .trace_frames
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();

    let guard = trace_ui.lock().unwrap();
    if let Err(err) =
        export_trace_frames(&path, format, &all_frames, &guard.dbc_can1, &guard.dbc_can2)
    {
        stats.set_error(Some(err));
    }
}

fn export_channel_traces(channel: u8, stats: &SharedStats, dbc: &DbcDatabase) {
    let Some((path, format)) = pick_export_path(&format!("can{channel}_trace.asc")) else {
        return;
    };

    let ch_frames = collect_channel_frames(stats, channel);
    if let Err(err) = export_trace_frames(&path, format, &ch_frames, dbc, dbc) {
        stats.set_error(Some(err));
    }
}

fn load_dbc_with_dialog(channel: u8, dbc: &mut DbcDatabase, dbc_error: &mut Option<String>) {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("Vector DBC", &["dbc"])
        .pick_file()
    else {
        return;
    };

    match DbcDatabase::load_from_path(&path) {
        Ok(db) => {
            *dbc = db;
            *dbc_error = None;
        }
        Err(e) => *dbc_error = Some(format!("CAN {channel} DBC: {e}")),
    }
}

fn pick_export_path(default_file_name: &str) -> Option<(PathBuf, ExportFormat)> {
    let path = rfd::FileDialog::new()
        .set_file_name(default_file_name)
        .add_filter("Vector ASC Log", &["asc"])
        .add_filter("CSV Spreadsheet", &["csv"])
        .save_file()?;

    let format = match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("csv") => ExportFormat::Csv,
        _ => ExportFormat::Asc,
    };

    Some((path, format))
}
