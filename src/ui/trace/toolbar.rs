use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

use eframe::egui::{self, RichText};

use super::table::collect_channel_frames;
use crate::dbc::DbcDatabase;
use crate::export::{export_trace_frames, ExportFormat};
use crate::filter::{AnalysisFilter, TraceFrame};
use crate::state::ChannelProtocol;
use crate::state::SharedStats;
use crate::ui::theme::AppColors;
use crate::ui::TraceUiState;

use crate::ldf::LdfDatabase;

pub(super) fn render_popup_toolbar(
    channel: u8,
    protocol: ChannelProtocol,
    filter: &mut AnalysisFilter,
    dbc: &mut DbcDatabase,
    ldf_db: &mut LdfDatabase,
    dbc_error: &mut Option<String>,
    ldf_error: &mut Option<String>,
    expanded_rows: &mut HashSet<(u8, usize)>,
    paused: &mut bool,
    paused_frames: &mut Option<Vec<TraceFrame>>,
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

        let pause_label = if *paused { "▶ Resume" } else { "⏸ Pause" };
        if ui
            .add(egui::Button::new(pause_label).selected(*paused))
            .on_hover_text("Pause trace updates to inspect decoded signal values")
            .clicked()
        {
            if *paused {
                *paused = false;
                *paused_frames = None;
                expanded_rows.retain(|(ch, _)| *ch != channel);
            } else {
                *paused_frames = Some(collect_channel_frames(stats, channel));
                *paused = true;
            }
        }

        ui.separator();

        if protocol == ChannelProtocol::Can {
            if ui.button(format!("➕ Add CAN {channel} DBC")).clicked() {
                load_dbc_with_dialog(channel, dbc, dbc_error);
            }

            if !dbc.loaded_file_paths.is_empty() {
                ui.label(
                    RichText::new(format!("📄 {} DBC(s)", dbc.loaded_file_paths.len()))
                        .color(AppColors::DBC_NAME),
                )
                .on_hover_text(
                    dbc.loaded_file_paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            } else {
                ui.label(
                    RichText::new("No DBC")
                        .color(AppColors::TEXT_MUTED)
                        .italics(),
                );
            }
        } else {
            if ui.button(format!("➕ Add LIN {channel} LDF")).clicked() {
                load_ldf_with_dialog(channel, ldf_db, ldf_error);
            }

            if !ldf_db.loaded_file_paths.is_empty() {
                ui.label(
                    RichText::new(format!("📄 {} LDF(s)", ldf_db.loaded_file_paths.len()))
                        .color(AppColors::DBC_NAME),
                )
                .on_hover_text(
                    ldf_db.loaded_file_paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            } else {
                ui.label(
                    RichText::new("No LDF")
                        .color(AppColors::TEXT_MUTED)
                        .italics(),
                );
            }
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
            export_channel_traces(channel, protocol, stats, dbc);
        }

        if ui.button("🗑 Clear").clicked() {
            if let Ok(mut trace) = stats.trace_frames.lock() {
                trace.retain(|f| f.channel != channel);
            }
            if *paused {
                *paused_frames = Some(Vec::new());
            }
            expanded_rows.retain(|(ch, _)| *ch != channel);
        }
    });
    ui.add_space(4.0);
}

pub(super) fn export_combined_traces(stats: &SharedStats, trace_ui: &Mutex<TraceUiState>) {
    let all_frames: Vec<_> = stats
        .trace_frames
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();

    let default_name = if all_frames
        .iter()
        .any(|frame| frame.protocol == crate::filter::TraceProtocol::Lin)
    {
        "gateway_trace.csv"
    } else {
        "gateway_trace.asc"
    };
    let Some((path, format)) = pick_export_path(default_name) else {
        return;
    };

    let guard = trace_ui.lock().unwrap();
    if let Err(err) =
        export_trace_frames(&path, format, &all_frames, &guard.dbc_can1, &guard.dbc_can2)
    {
        stats.set_error(Some(err));
    }
}

fn export_channel_traces(
    channel: u8,
    protocol: ChannelProtocol,
    stats: &SharedStats,
    dbc: &DbcDatabase,
) {
    let default_name = match protocol {
        ChannelProtocol::Can => format!("can{channel}_trace.asc"),
        ChannelProtocol::Lin => format!("lin{channel}_trace.csv"),
    };
    let Some((path, format)) = pick_export_path(&default_name) else {
        return;
    };

    let ch_frames = collect_channel_frames(stats, channel);
    if let Err(err) = export_trace_frames(&path, format, &ch_frames, dbc, dbc) {
        stats.set_error(Some(err));
    }
}

fn load_dbc_with_dialog(channel: u8, dbc: &mut DbcDatabase, dbc_error: &mut Option<String>) {
    let Some(paths) = rfd::FileDialog::new()
        .add_filter("Vector DBC", &["dbc"])
        .pick_files()
    else {
        return;
    };

    let mut errors = Vec::new();
    for path in paths {
        match dbc.add_from_path(&path) {
            Ok(_) => {}
            Err(error) => errors.push(format!("{}: {error}", path.display())),
        }
    }
    *dbc_error = if errors.is_empty() {
        None
    } else {
        Some(format!(
            "CAN {channel} DBC load errors:\n{}",
            errors.join("\n")
        ))
    }
}

fn load_ldf_with_dialog(channel: u8, ldf_db: &mut LdfDatabase, ldf_error: &mut Option<String>) {
    let Some(paths) = rfd::FileDialog::new()
        .add_filter("LIN Description File", &["ldf"])
        .pick_files()
    else {
        return;
    };

    let mut errors = Vec::new();
    for path in paths {
        match ldf_db.add_from_path(&path) {
            Ok(_) => {}
            Err(error) => errors.push(format!("{}: {error}", path.display())),
        }
    }
    *ldf_error = if errors.is_empty() {
        None
    } else {
        Some(format!(
            "LIN {channel} LDF load errors:\n{}",
            errors.join("\n")
        ))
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
