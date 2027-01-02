use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

use eframe::egui::{self, RichText};

use super::table::collect_channel_frames;
use crate::arxml::ArxmlDatabase;
use crate::dbc::DbcDatabase;
use crate::export::{export_trace_frames, ExportFormat};
use crate::filter::{AnalysisFilter, TraceDisplayMode, TraceFrame};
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
    arxml_db: &mut ArxmlDatabase,
    ldf_db: &mut LdfDatabase,
    dbc_error: &mut Option<String>,
    arxml_error: &mut Option<String>,
    ldf_error: &mut Option<String>,
    expanded_rows: &mut HashSet<(u8, usize)>,
    paused: &mut bool,
    paused_frames: &mut Option<Vec<TraceFrame>>,
    stats: &SharedStats,
    dark_mode: bool,
    ui: &mut egui::Ui,
) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        // 1. Sidebar Toggle Group
        let inspector_active =
            filter.sidebar_open && filter.sidebar_view == crate::filter::SidebarView::Inspector;
        let filter_active =
            filter.sidebar_open && filter.sidebar_view == crate::filter::SidebarView::Filter;

        if ui.selectable_label(inspector_active, "Inspector").clicked() {
            if inspector_active {
                filter.sidebar_open = false;
            } else {
                filter.sidebar_view = crate::filter::SidebarView::Inspector;
                filter.sidebar_open = true;
            }
        }
        if ui.selectable_label(filter_active, "Filter").clicked() {
            if filter_active {
                filter.sidebar_open = false;
            } else {
                filter.sidebar_view = crate::filter::SidebarView::Filter;
                filter.sidebar_open = true;
            }
        }

        // Filter ON/OFF Pill
        let (filter_text, filter_color) = if filter.filter_enabled {
            ("ON", AppColors::pass_green(dark_mode))
        } else {
            ("OFF", AppColors::text_muted(dark_mode))
        };
        if ui
            .button(RichText::new(filter_text).strong().color(filter_color))
            .on_hover_text("Toggle active filters")
            .clicked()
        {
            filter.filter_enabled = !filter.filter_enabled;
        }

        ui.separator();

        // 2. Capture Controls
        let pause_label = if *paused { "▶ Resume" } else { "⏸ Pause" };
        if ui
            .add(egui::Button::new(pause_label).selected(*paused))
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

        // 3. Database Loader & Compact Status
        if protocol == ChannelProtocol::Can {
            let total_dbs = dbc.loaded_file_paths.len() + arxml_db.loaded_file_paths.len();
            let db_btn_label = if total_dbs > 0 {
                format!("📄 DB ({total_dbs})")
            } else {
                "➕ Add DB".to_string()
            };

            let resp = ui.button(db_btn_label);
            if resp.clicked() {
                load_can_db_with_dialog(channel, dbc, arxml_db, dbc_error, arxml_error, stats);
            }
            if total_dbs > 0 {
                let mut paths: Vec<String> = dbc
                    .loaded_file_paths
                    .iter()
                    .chain(arxml_db.loaded_file_paths.iter())
                    .map(|p| p.display().to_string())
                    .collect();
                paths.sort();
                resp.on_hover_text(paths.join("\n"));
            }
        } else {
            let total_ldfs = ldf_db.loaded_file_paths.len();
            let ldf_btn_label = if total_ldfs > 0 {
                format!("📄 LDF ({total_ldfs})")
            } else {
                "➕ Add LDF".to_string()
            };

            let resp = ui.button(ldf_btn_label);
            if resp.clicked() {
                load_ldf_with_dialog(channel, ldf_db, ldf_error);
            }
            if total_ldfs > 0 {
                let paths: Vec<String> = ldf_db
                    .loaded_file_paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect();
                resp.on_hover_text(paths.join("\n"));
            }
        }

        ui.separator();

        // 4. Search Input
        ui.add(
            egui::TextEdit::singleline(&mut filter.search_query)
                .hint_text("🔍 Search Name, ID, Data...")
                .desired_width(170.0),
        );
        if !filter.search_query.is_empty() && ui.small_button("✖").clicked() {
            filter.search_query.clear();
        }

        // 5. Display Mode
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

        // 6. Right-aligned Actions (Δt, Export, Clear)
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("🗑").on_hover_text("Clear trace").clicked() {
                if let Ok(mut trace) = stats.trace_frames.lock() {
                    trace.retain(|f| f.channel != channel);
                }
                if *paused {
                    *paused_frames = Some(Vec::new());
                }
                expanded_rows.retain(|(ch, _)| *ch != channel);
            }

            if ui.button("💾 Export").clicked() {
                export_channel_traces(channel, protocol, stats, dbc);
            }

            // Only show Δt badge when active or keep it compact
            let base_seq_id = stats
                .trace_frames
                .lock()
                .map(|g| g.base_seq_id())
                .unwrap_or(0);
            let t1_evicted = filter.delta_t1_seq.is_some_and(|s| s < base_seq_id);
            let t2_evicted = filter.delta_t2_seq.is_some_and(|s| s < base_seq_id);
            let evicted_suffix = if t1_evicted || t2_evicted { " [evicted]" } else { "" };
            let delta_label = match (filter.delta_t1, filter.delta_t2) {
                (Some(t1), Some(t2)) => format!("Δt: {}{}", format_delta_t(t1, t2), evicted_suffix),
                (Some(_), None) => format!("Δt: pick 2nd{evicted_suffix}"),
                _ => "Δt".to_string(),
            };
            if ui
                .button(RichText::new(delta_label).monospace())
                .on_hover_text("Click two frames or press 1 then 2 / Enter to measure Δt.\nClick or press Esc to clear Δt.")
                .clicked()
            {
                filter.delta_t1 = None;
                filter.delta_t2 = None;
                filter.delta_t1_seq = None;
                filter.delta_t2_seq = None;
            }
        });
    });
    ui.add_space(4.0);
}

fn format_delta_t(t1: f64, t2: f64) -> String {
    let delta = t2 - t1;
    let abs_delta = delta.abs();
    if abs_delta < 0.001 {
        format!("{:.3} µs", delta * 1_000_000.0)
    } else if abs_delta < 1.0 {
        format!("{:.3} ms", delta * 1_000.0)
    } else {
        format!("{delta:.3} s")
    }
}

#[cfg(test)]
mod tests {
    use super::format_delta_t;

    #[test]
    fn scales_delta_time_for_microseconds_milliseconds_and_seconds() {
        assert_eq!(format_delta_t(1.0, 1.000012345), "12.345 µs");
        assert_eq!(format_delta_t(1.0, 1.012345), "12.345 ms");
        assert_eq!(format_delta_t(1.0, 13.345), "12.345 s");
    }
}

pub(super) fn export_combined_traces(stats: &SharedStats, trace_ui: &Mutex<TraceUiState>) {
    let all_frames: Vec<_> = stats
        .trace_frames
        .lock()
        .map(|guard| guard.to_vec())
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

fn load_can_db_with_dialog(
    channel: u8,
    dbc: &mut DbcDatabase,
    arxml_db: &mut ArxmlDatabase,
    dbc_error: &mut Option<String>,
    arxml_error: &mut Option<String>,
    stats: &SharedStats,
) {
    let Some(paths) = rfd::FileDialog::new()
        .add_filter("Database Files", &["dbc", "arxml"])
        .pick_files()
    else {
        return;
    };

    let mut dbc_errors = Vec::new();
    let mut arxml_errors = Vec::new();
    for path in paths {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
        {
            Some(ext) if ext == "dbc" => {
                if let Err(error) = dbc.add_from_path(&path) {
                    dbc_errors.push(format!("{}: {error}", path.display()));
                } else if let Err(error) = stats.load_dbc_into_channel(channel, &path) {
                    dbc_errors.push(format!("{}: {error}", path.display()));
                }
            }
            Some(ext) if ext == "arxml" => {
                if let Err(error) = arxml_db.add_from_path(&path) {
                    arxml_errors.push(format!("{}: {error}", path.display()));
                }
            }
            _ => {}
        }
    }
    *dbc_error = if dbc_errors.is_empty() {
        None
    } else {
        Some(format!(
            "CAN {channel} DBC load errors:\n{}",
            dbc_errors.join("\n")
        ))
    };
    *arxml_error = if arxml_errors.is_empty() {
        None
    } else {
        Some(format!(
            "CAN {channel} ARXML load errors:\n{}",
            arxml_errors.join("\n")
        ))
    };

    let merged_cycle_times = dbc.cycle_times_ms.clone();
    if let Ok(mut bus_stats) = stats.bus_stats.lock() {
        if let Some(ch) = bus_stats.channel_mut((channel as usize).saturating_sub(1)) {
            ch.set_nominal_cycles(merged_cycle_times);
        }
    }
}

fn pick_export_path(default_file_name: &str) -> Option<(PathBuf, ExportFormat)> {
    let path = rfd::FileDialog::new()
        .set_file_name(default_file_name)
        .add_filter("Vector ASC Log", &["asc"])
        .add_filter("Vector BLF Log", &["blf"])
        .add_filter("CSV Spreadsheet", &["csv"])
        .save_file()?;

    let format = match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("csv") => ExportFormat::Csv,
        Some(ext) if ext.eq_ignore_ascii_case("blf") => ExportFormat::Blf,
        _ => ExportFormat::Asc,
    };

    Some((path, format))
}
