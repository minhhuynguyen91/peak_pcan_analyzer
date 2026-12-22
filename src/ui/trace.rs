use std::collections::HashSet;
use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};

use super::theme::{self, AppColors};
use super::{PcanProFdApp, TraceUiState};
use crate::dbc::DbcDatabase;
use crate::export::{export_trace_frames, ExportFormat};
use crate::filter::{AnalysisFilter, TraceEventKind, TraceFrame};
use crate::state::SharedStats;

pub fn render_trace_with_filter(app: &mut PcanProFdApp, ui: &mut egui::Ui) {
    let (mut show_can1, mut show_can2, dbc1_name, dbc2_name, dark_mode) = {
        let guard = app.trace_ui.lock().unwrap();
        (
        guard.show_can1_window,
        guard.show_can2_window,
        guard.dbc_can1.loaded_file_name.clone(),
        guard.dbc_can2.loaded_file_name.clone(),
        guard.dark_mode,
        )
    };

    ui.horizontal(|ui| {
        ui.label(RichText::new("Popup Windows:").strong());

        if ui
        .toggle_value(&mut show_can1, "🗗 Trace — CAN 1 (Ch A)")
        .changed()
        {
            app.trace_ui.lock().unwrap().show_can1_window = show_can1;
        }
        if let Some(name) = dbc1_name {
            ui.label(RichText::new(format!("[{name}]")).color(AppColors::DBC_NAME));
        }

        ui.separator();

        if ui
        .toggle_value(&mut show_can2, "🗗 Trace — CAN 2 (Ch B)")
        .changed()
        {
            app.trace_ui.lock().unwrap().show_can2_window = show_can2;
        }
        if let Some(name) = dbc2_name {
            ui.label(RichText::new(format!("[{name}]")).color(AppColors::DBC_NAME));
        }

        ui.separator();

        if let Ok(mut tx_guard) = app.stats.tx_list.lock() {
            ui.toggle_value(&mut tx_guard.show_tx_window, "📡 TX Generator (IG)");
        }

        ui.toggle_value(&mut app.script.show_window, "🐍 Python Script");

        if let Ok(mut diag_guard) = app.stats.diagnostics.lock() {
            ui.toggle_value(&mut diag_guard.show_window, "🩺 Diagnostics (CDD)");
        }

        ui.separator();

        if ui.button("💾 Export Combined").clicked() {
            if let Some(path) = rfd::FileDialog::new()
            .set_file_name("gateway_trace.asc")
            .add_filter("Vector ASC Log", &["asc"])
            .add_filter("CSV Spreadsheet", &["csv"])
            .save_file()
            {
                let format = match path.extension().and_then(|e| e.to_str()) {
                    Some(ext) if ext.eq_ignore_ascii_case("csv") => ExportFormat::Csv,
                    _ => ExportFormat::Asc,
                };

                let all_frames: Vec<_> = app
                .stats
                .trace_frames
                .lock()
                .map(|guard| guard.clone())
                .unwrap_or_default();

                let guard = app.trace_ui.lock().unwrap();
                if let Err(err) = export_trace_frames(
                &path,
                format,
                &all_frames,
                &guard.dbc_can1,
                &guard.dbc_can2,
                ) {
                    app.stats.set_error(Some(err));
                }
            }
        }

        if ui.button("🗑 Clear All Traces").clicked() {
            if let Ok(mut trace) = app.stats.trace_frames.lock() {
                trace.clear();
            }
            if let Ok(mut guard) = app.trace_ui.lock() {
                guard.expanded_rows.clear();
            }
        }
    });

    ui.separator();
    ui.vertical_centered(|ui| {
        ui.add_space(32.0);
        ui.label(
        RichText::new(
        "CAN 1, CAN 2, TX Generator, Python Sequencer, and Diagnostics (CDD) open as separate OS popup windows.\n\
        Load an independent .dbc file inside each Trace window's toolbar.",
        )
        .color(AppColors::TEXT_MUTED),
        );
    });

    let ctx = ui.ctx().clone();

    if show_can1 {
        let stats = Arc::clone(&app.stats);
        let trace_ui = Arc::clone(&app.trace_ui);

        ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_trace_can1"),
        egui::ViewportBuilder::default()
        .with_title("Trace — CAN 1 (Ch A)")
        .with_inner_size([860.0, 540.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);
            if stats.is_running.load(Ordering::Relaxed) {
                popup_ctx.request_repaint_after(Duration::from_millis(50));
            }
            if popup_ctx.input(|i| i.viewport().close_requested()) {
                trace_ui.lock().unwrap().show_can1_window = false;
            }
            render_popup_contents(1, &stats, &trace_ui, popup_ctx);
        },
        );
    }

    if show_can2 {
        let stats = Arc::clone(&app.stats);
        let trace_ui = Arc::clone(&app.trace_ui);

        ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_trace_can2"),
        egui::ViewportBuilder::default()
        .with_title("Trace — CAN 2 (Ch B)")
        .with_inner_size([860.0, 540.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);
            if stats.is_running.load(Ordering::Relaxed) {
                popup_ctx.request_repaint_after(Duration::from_millis(50));
            }
            if popup_ctx.input(|i| i.viewport().close_requested()) {
                trace_ui.lock().unwrap().show_can2_window = false;
            }
            render_popup_contents(2, &stats, &trace_ui, popup_ctx);
        },
        );
    }
}

fn render_popup_contents(
channel: u8,
stats: &SharedStats,
trace_ui: &Mutex<TraceUiState>,
ctx: &egui::Context,
) {
    let mut ui_guard = trace_ui.lock().unwrap();
    let TraceUiState {
        filter_can1,
        filter_can2,
        dbc_can1,
        dbc_can2,
        dbc_error,
        expanded_rows,
        ..
    } = &mut *ui_guard;

    let (filter, dbc) = if channel == 1 {
        (filter_can1, dbc_can1)
    } else {
        (filter_can2, dbc_can2)
    };

    egui::TopBottomPanel::top(format!("popup_toolbar_ch_{channel}")).show(ctx, |ui| {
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
                if let Some(path) = rfd::FileDialog::new()
                .add_filter("Vector DBC", &["dbc"])
                .pick_file()
                {
                    match DbcDatabase::load_from_path(&path) {
                        Ok(db) => {
                            *dbc = db;
                            *dbc_error = None;
                        }
                        Err(e) => *dbc_error = Some(format!("CAN {channel} DBC: {e}")),
                    }
                }
            }

            if let Some(name) = &dbc.loaded_file_name {
                ui.label(RichText::new(format!("📄 {name}")).color(AppColors::DBC_NAME));
            } else {
                ui.label(RichText::new("No DBC").color(AppColors::TEXT_MUTED).italics());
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
                if let Some(path) = rfd::FileDialog::new()
                .set_file_name(format!("can{channel}_trace.asc"))
                .add_filter("Vector ASC Log", &["asc"])
                .add_filter("CSV Spreadsheet", &["csv"])
                .save_file()
                {
                    let format = match path.extension().and_then(|e| e.to_str()) {
                        Some(ext) if ext.eq_ignore_ascii_case("csv") => ExportFormat::Csv,
                        _ => ExportFormat::Asc,
                    };

                    let ch_frames: Vec<_> = stats
                    .trace_frames
                    .lock()
                    .map(|guard| {
                        guard
                        .iter()
                        .filter(|f| f.channel == channel)
                        .cloned()
                        .collect()
                    })
                    .unwrap_or_default();

                    if let Err(err) = export_trace_frames(&path, format, &ch_frames, &*dbc, &*dbc)
                    {
                        stats.set_error(Some(err));
                    }
                }
            }

            if ui.button("🗑 Clear").clicked() {
                if let Ok(mut trace) = stats.trace_frames.lock() {
                    trace.retain(|f| f.channel != channel);
                }
                expanded_rows.retain(|(ch, _)| *ch != channel);
            }
        });
        ui.add_space(4.0);
    });

    if filter.sidebar_open {
        egui::SidePanel::left(format!("popup_filter_sidebar_ch_{channel}"))
        .resizable(true)
        .default_width(220.0)
        .min_width(180.0)
        .show(ctx, |ui| {
            render_filter_sidebar(filter, dbc, channel, ui);
        });
    }
    egui::CentralPanel::default().show(ctx, |ui| {
        render_channel_table(channel, filter, stats, dbc, expanded_rows, ui);
    });
}
fn render_filter_sidebar(
filter: &mut AnalysisFilter,
dbc: &DbcDatabase,
channel: u8,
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
        ui.checkbox(&mut filter.show_changed_only, "Show changed events only");
    });
}
fn render_single_group(
group: &mut crate::filter::FilterGroup,
dbc: &DbcDatabase,
channel: u8,
group_idx: usize,
ui: &mut egui::Ui,
) {
    ui.add_enabled_ui(group.enabled, |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(&mut group.stop_filter_enabled, "");
            ui.label(
            RichText::new("⛔ Stop")
            .color(AppColors::STOP_CORAL)
            .strong(),
            );
        });
        ui.indent(format!("popup_ch_{channel}stop{group_idx}"), |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add(
                egui::TextEdit::singleline(&mut group.stop_id_input)
                .hint_text("Name / Hex ID")
                .desired_width(105.0),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.small_button("+").clicked() || enter {
                    if let Some(id) = dbc.resolve_id_or_name(&group.stop_id_input) {
                        group.stop_ids.insert(id);
                        group.stop_id_input.clear();
                    }
                }
            });
            let mut to_remove = None;
            for &id in &group.stop_ids {
                ui.horizontal(|ui| {
                    let label = match dbc
                    .lookup_name(id, false)
                    .or_else(|| dbc.lookup_name(id, true))
                    {
                        Some(name) => format!("└ {name} (0x{id:X})"),
                        None => format!("└ 0x{id:X}"),
                    };
                    ui.label(label);
                    if ui.small_button("✖").clicked() {
                        to_remove = Some(id);
                    }
                });
            }
            if let Some(id) = to_remove {
                group.stop_ids.remove(&id);
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut group.pass_filter_enabled, "");
            ui.label(
            RichText::new("✅ Pass")
            .color(AppColors::PASS_GREEN)
            .strong(),
            );
        });
        ui.indent(format!("popup_ch_{channel}pass{group_idx}"), |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add(
                egui::TextEdit::singleline(&mut group.pass_id_input)
                .hint_text("Name / Hex ID")
                .desired_width(105.0),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.small_button("+").clicked() || enter {
                    if let Some(id) = dbc.resolve_id_or_name(&group.pass_id_input) {
                        group.pass_ids.insert(id);
                        group.pass_id_input.clear();
                    }
                }
            });
            let mut to_remove = None;
            for &id in &group.pass_ids {
                ui.horizontal(|ui| {
                    let label = match dbc
                    .lookup_name(id, false)
                    .or_else(|| dbc.lookup_name(id, true))
                    {
                        Some(name) => format!("└ {name} (0x{id:X})"),
                        None => format!("└ 0x{id:X}"),
                    };
                    ui.label(label);
                    if ui.small_button("✖").clicked() {
                        to_remove = Some(id);
                    }
                });
            }
            if let Some(id) = to_remove {
                group.pass_ids.remove(&id);
            }
        });
    });
}
enum DisplayRow<'a> {
    Main {
        frame_idx: usize,
        frame: &'a TraceFrame,
        expanded: bool,
    },
    Detail {
        key: &'static str,
        value: String,
    },
}
fn render_channel_table(
channel: u8,
filter: &AnalysisFilter,
stats: &SharedStats,
dbc: &DbcDatabase,
expanded_rows: &mut HashSet<(u8, usize)>,
ui: &mut egui::Ui,
) {
    let Ok(frames_guard) = stats.trace_frames.lock() else {
        return;
    };
    let channel_frames: Vec<_> = frames_guard
    .iter()
    .filter(|f| f.channel == channel)
    .cloned()
    .collect();
    drop(frames_guard);
    let filtered = filter.apply(&channel_frames, dbc);
    let mut rows: Vec<DisplayRow<'_>> = Vec::with_capacity(filtered.len());
    for (idx, frame) in filtered.iter().enumerate() {
        let is_expanded = expanded_rows.contains(&(channel, idx));
        rows.push(DisplayRow::Main {
            frame_idx: idx,
            frame,
            expanded: is_expanded,
        });
        if is_expanded && frame.kind == TraceEventKind::CanError {
            if let Some(err) = &frame.error_detail {
                rows.push(DisplayRow::Detail {
                    key: "ECC",
                    value: err.ecc.clone(),
                });
                rows.push(DisplayRow::Detail {
                    key: "Code",
                    value: err.code.clone(),
                });
                rows.push(DisplayRow::Detail {
                    key: "Position",
                    value: err.position.clone(),
                });
                if let Some(rel_id) = err.related_id {
                    rows.push(DisplayRow::Detail {
                        key: "ID",
                        value: format!("{:011b}b ({:X})", rel_id & 0x7FF, rel_id),
                    });
                }
                if let Some(rel_dlc) = err.related_dlc {
                    rows.push(DisplayRow::Detail {
                        key: "DLC",
                        value: format!("{rel_dlc}"),
                    });
                }
                if let Some(rel_data) = &err.related_data {
                    if !rel_data.is_empty() {
                        let hex = rel_data
                        .iter()
                        .map(|b| format!("{:02X}", b))
                        .collect::<Vec<_>>()
                        .join(" ");
                        rows.push(DisplayRow::Detail {
                            key: "Data 00-07",
                            value: hex,
                        });
                    }
                }
            }
        }
    }
    TableBuilder::new(ui)
    .id_salt(format!("popup_trace_table_ch_{channel}"))
    .striped(true)
    .resizable(true)
    .stick_to_bottom(true)
    .column(Column::initial(95.0).at_least(75.0))   // Time + Expander
    .column(Column::initial(50.0).at_least(40.0))   // Chn
    .column(Column::initial(65.0).at_least(50.0))   // ID
    .column(Column::initial(130.0).at_least(80.0))  // Name
    .column(Column::initial(78.0).at_least(65.0))   // Event Type
    .column(Column::initial(48.0).at_least(36.0))   // Dir
    .column(Column::initial(36.0).at_least(28.0))   // DLC
    .column(Column::remainder().at_least(180.0))    // Data / Error Summary
    .header(22.0, |mut header| {
        header.col(|ui| { ui.strong("Time"); });
        header.col(|ui| { ui.strong("Chn"); });
        header.col(|ui| { ui.strong("ID"); });
        header.col(|ui| { ui.strong("Name"); });
        header.col(|ui| { ui.strong("Event Type"); });
        header.col(|ui| { ui.strong("Dir"); });
        header.col(|ui| { ui.strong("DLC"); });
        header.col(|ui| { ui.strong("Data"); });
    })
    .body(|body| {
        body.rows(20.0, rows.len(), |mut row| {
            match &rows[row.index()] {
                DisplayRow::Main {
                    frame_idx,
                    frame,
                    expanded,
                } => {
                    let is_err = frame.kind == TraceEventKind::CanError;
                    row.col(|ui| {
                        ui.horizontal(|ui| {
                            if is_err {
                                let arrow = if *expanded { "▼" } else { "▶" };
                                if ui.small_button(arrow).clicked() {
                                    if *expanded {
                                        expanded_rows.remove(&(channel, *frame_idx));
                                    } else {
                                        expanded_rows.insert((channel, *frame_idx));
                                    }
                                }
                            } else {
                                ui.add_space(18.0);
                            }
                            let time_color = if is_err {
                                AppColors::STOP_CORAL
                            } else {
                                AppColors::TIMESTAMP
                            };
                            ui.label(
                            RichText::new(format!("{:.6}", frame.timestamp_sec))
                            .monospace()
                            .color(time_color),
                            );
                        });
                    });
                    row.col(|ui| {
                        let ch_color = if is_err {
                            AppColors::STOP_CORAL
                        } else {
                            AppColors::TEXT_MUTED
                        };
                        ui.label(RichText::new(format!("CAN {}", frame.channel)).color(ch_color));
                    });
                    row.col(|ui| {
                        if !is_err {
                            ui.label(
                            RichText::new(frame.id_hex())
                            .monospace()
                            .strong()
                            .color(AppColors::CAN_ID),
                            );
                        }
                    });
                    row.col(|ui| {
                        if !is_err {
                            let msg_name =
                            dbc.lookup_name(frame.id, frame.is_extended).unwrap_or("-");
                            let name_color = if msg_name == "-" {
                                AppColors::TEXT_MUTED
                            } else {
                                AppColors::DBC_NAME
                            };
                            ui.label(RichText::new(msg_name).color(name_color));
                        }
                    });
                    row.col(|ui| {
                        if is_err {
                            ui.label(
                            RichText::new("CAN Error")
                            .strong()
                            .color(AppColors::STOP_CORAL),
                            );
                        } else {
                            ui.label(
                            RichText::new("CAN Frame").color(AppColors::TEXT_MUTED),
                            );
                        }
                    });
                    row.col(|ui| {
                        let (dir_text, dir_color) = if is_err {
                            if frame.is_rx {
                                ("RxErr", AppColors::STOP_CORAL)
                            } else {
                                ("TxErr", AppColors::STOP_CORAL)
                            }
                        } else if frame.is_rx {
                            ("Rx", AppColors::RX_BADGE)
                        } else {
                            ("Tx", AppColors::TX_BADGE)
                        };
                        ui.label(RichText::new(dir_text).monospace().strong().color(dir_color));
                    });
                    row.col(|ui| {
                        if !is_err {
                            ui.label(
                            RichText::new(format!("{}", frame.data.len()))
                            .monospace()
                            .color(AppColors::TEXT_MUTED),
                            );
                        }
                    });
                    row.col(|ui| {
                        if is_err {
                            let summary = if let Some(err) = &frame.error_detail {
                                format!(
                                "ECC: {}, {}, Bit Position = {}",
                                err.ecc, err.code, err.position
                                )
                            } else {
                                "CAN Bus Error".to_string()
                            };
                            ui.label(
                            RichText::new(summary)
                            .monospace()
                            .color(AppColors::STOP_CORAL),
                            );
                        } else {
                            ui.label(
                            RichText::new(frame.data_hex())
                            .monospace()
                            .color(AppColors::TEXT_PRIMARY),
                            );
                        }
                    });
                }
                DisplayRow::Detail { key, value } => {
                    row.col(|ui| {
                        ui.label(
                        RichText::new(format!("    └ {key} :"))
                        .monospace()
                        .color(AppColors::TEXT_MUTED),
                        );
                    });
                    row.col(|ui| {
                        ui.label(
                        RichText::new(value)
                        .monospace()
                        .color(AppColors::TEXT_PRIMARY),
                        );
                    });
                    row.col(|_| {});
                    row.col(|_| {});
                    row.col(|_| {});
                    row.col(|_| {});
                    row.col(|_| {});
                    row.col(|_| {});
                }
            }
        });
    });
}