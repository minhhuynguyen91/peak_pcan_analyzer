use std::collections::HashSet;

use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder, TableRow};

use crate::dbc::DbcDatabase;
use crate::filter::{AnalysisFilter, CanErrorDetail, TraceEventKind, TraceFrame};
use crate::state::SharedStats;
use crate::ui::theme::AppColors;

enum DisplayRow<'a> {
    Main {
        frame_idx: usize,
        frame: &'a TraceFrame,
        expanded: bool,
    },
    Detail {
        key: String,
        value: String,
    },
}

pub(super) fn render_channel_table(
    channel: u8,
    filter: &AnalysisFilter,
    stats: &SharedStats,
    dbc: &DbcDatabase,
    paused_frames: Option<&[TraceFrame]>,
    expanded_rows: &mut HashSet<(u8, usize)>,
    ui: &mut egui::Ui,
) {
    let live_frames = if paused_frames.is_none() {
        Some(collect_channel_frames(stats, channel))
    } else {
        None
    };
    let channel_frames = paused_frames
        .or_else(|| live_frames.as_deref())
        .unwrap_or_default();
    let filtered = filter.apply(&channel_frames, dbc);
    let rows = build_display_rows(
        channel,
        &filtered,
        dbc,
        paused_frames.is_some(),
        expanded_rows,
    );

    TableBuilder::new(ui)
        .id_salt(format!("popup_trace_table_ch_{channel}"))
        .striped(true)
        .resizable(true)
        .stick_to_bottom(true)
        .column(Column::initial(95.0).at_least(75.0)) // Time + Expander
        .column(Column::initial(50.0).at_least(40.0)) // Chn
        .column(Column::initial(65.0).at_least(50.0)) // ID
        .column(Column::initial(130.0).at_least(80.0)) // Name
        .column(Column::initial(78.0).at_least(65.0)) // Event Type
        .column(Column::initial(48.0).at_least(36.0)) // Dir
        .column(Column::initial(36.0).at_least(28.0)) // DLC
        .column(Column::remainder().at_least(180.0)) // Data / Error Summary
        .header(22.0, |mut header| render_table_header(&mut header))
        .body(|body| {
            body.rows(20.0, rows.len(), |mut row| match &rows[row.index()] {
                DisplayRow::Main {
                    frame_idx,
                    frame,
                    expanded,
                } => {
                    render_main_row(
                        &mut row,
                        channel,
                        *frame_idx,
                        frame,
                        *expanded,
                        paused_frames.is_some(),
                        dbc,
                        expanded_rows,
                    );
                }
                DisplayRow::Detail { key, value } => {
                    render_detail_row(&mut row, key, value);
                }
            });
        });
}

pub(super) fn collect_channel_frames(stats: &SharedStats, channel: u8) -> Vec<TraceFrame> {
    stats
        .trace_frames
        .lock()
        .map(|guard| {
            guard
                .iter()
                .filter(|f| f.channel == channel)
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn build_display_rows<'a>(
    channel: u8,
    filtered: &[&'a TraceFrame],
    dbc: &DbcDatabase,
    paused: bool,
    expanded_rows: &HashSet<(u8, usize)>,
) -> Vec<DisplayRow<'a>> {
    let mut rows = Vec::with_capacity(filtered.len());

    for (idx, frame) in filtered.iter().enumerate() {
        let is_error = frame.kind == TraceEventKind::CanError;
        let can_expand =
            is_error || (paused && dbc.lookup_name(frame.id, frame.is_extended).is_some());
        let is_expanded = can_expand && expanded_rows.contains(&(channel, idx));
        rows.push(DisplayRow::Main {
            frame_idx: idx,
            frame,
            expanded: is_expanded,
        });

        if is_expanded && frame.kind == TraceEventKind::CanError {
            if let Some(err) = &frame.error_detail {
                push_error_detail_rows(&mut rows, err);
            }
        } else if is_expanded {
            if let Some(signals) =
                dbc.decode_signal_values(frame.id, frame.is_extended, &frame.data)
            {
                if signals.is_empty() {
                    rows.push(DisplayRow::Detail {
                        key: "Signals".to_string(),
                        value: "No decodable signals".to_string(),
                    });
                } else {
                    for signal in signals {
                        rows.push(DisplayRow::Detail {
                            key: signal.name,
                            value: signal.value,
                        });
                    }
                }
            }
        }
    }

    rows
}

fn push_error_detail_rows(rows: &mut Vec<DisplayRow<'_>>, err: &CanErrorDetail) {
    rows.push(DisplayRow::Detail {
        key: "ECC".to_string(),
        value: err.ecc.clone(),
    });
    rows.push(DisplayRow::Detail {
        key: "Code".to_string(),
        value: err.code.clone(),
    });
    rows.push(DisplayRow::Detail {
        key: "Position".to_string(),
        value: err.position.clone(),
    });
    if let Some(rel_id) = err.related_id {
        rows.push(DisplayRow::Detail {
            key: "ID".to_string(),
            value: format!("{:011b}b ({:X})", rel_id & 0x7FF, rel_id),
        });
    }
    if let Some(rel_dlc) = err.related_dlc {
        rows.push(DisplayRow::Detail {
            key: "DLC".to_string(),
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
                key: "Data 00-07".to_string(),
                value: hex,
            });
        }
    }
}

fn render_table_header(header: &mut TableRow<'_, '_>) {
    for title in [
        "Time",
        "Chn",
        "ID",
        "Name",
        "Event Type",
        "Dir",
        "DLC",
        "Data",
    ] {
        header.col(|ui| {
            ui.strong(title);
        });
    }
}

fn render_main_row(
    row: &mut TableRow<'_, '_>,
    channel: u8,
    frame_idx: usize,
    frame: &TraceFrame,
    expanded: bool,
    paused: bool,
    dbc: &DbcDatabase,
    expanded_rows: &mut HashSet<(u8, usize)>,
) {
    let is_err = frame.kind == TraceEventKind::CanError;

    // Time + Expander
    row.col(|ui| {
        ui.horizontal(|ui| {
            let can_expand =
                is_err || (paused && dbc.lookup_name(frame.id, frame.is_extended).is_some());
            if can_expand {
                let arrow = if expanded { "▼" } else { "▶" };
                if ui.small_button(arrow).clicked() {
                    if expanded {
                        expanded_rows.remove(&(channel, frame_idx));
                    } else {
                        expanded_rows.insert((channel, frame_idx));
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

    // Chn
    row.col(|ui| {
        let ch_color = if is_err {
            AppColors::STOP_CORAL
        } else {
            AppColors::TEXT_MUTED
        };
        ui.label(RichText::new(format!("CAN {}", frame.channel)).color(ch_color));
    });

    // ID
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

    // Name
    row.col(|ui| {
        if !is_err {
            let msg_name = dbc.lookup_name(frame.id, frame.is_extended).unwrap_or("-");
            let name_color = if msg_name == "-" {
                AppColors::TEXT_MUTED
            } else {
                AppColors::DBC_NAME
            };
            ui.label(RichText::new(msg_name).color(name_color));
        }
    });

    // Event Type
    row.col(|ui| {
        if is_err {
            ui.label(
                RichText::new("CAN Error")
                    .strong()
                    .color(AppColors::STOP_CORAL),
            );
        } else {
            ui.label(RichText::new("CAN Frame").color(AppColors::TEXT_MUTED));
        }
    });

    // Dir
    row.col(|ui| {
        let (dir_text, dir_color) = direction_badge(frame, is_err);
        ui.label(
            RichText::new(dir_text)
                .monospace()
                .strong()
                .color(dir_color),
        );
    });

    // DLC
    row.col(|ui| {
        if !is_err {
            ui.label(
                RichText::new(format!("{}", frame.data.len()))
                    .monospace()
                    .color(AppColors::TEXT_MUTED),
            );
        }
    });

    // Data / Error Summary
    row.col(|ui| {
        if is_err {
            let summary = error_summary_text(frame);
            ui.add(
                egui::Label::new(
                    RichText::new(summary.clone())
                        .monospace()
                        .color(AppColors::STOP_CORAL),
                )
                .truncate(),
            )
            .on_hover_text(summary);
        } else {
            let data = frame.data_hex();
            ui.add(
                egui::Label::new(
                    RichText::new(data.clone())
                        .monospace()
                        .color(AppColors::TEXT_PRIMARY),
                )
                .truncate(),
            )
            .on_hover_text(data);
        }
    });
}

fn render_detail_row(row: &mut TableRow<'_, '_>, key: &str, value: &str) {
    row.col(|ui| {
        ui.label(
            RichText::new("    └")
                .monospace()
                .color(AppColors::TEXT_MUTED),
        );
    });
    for _ in 0..6 {
        row.col(|_| {});
    }
    row.col(|ui| {
        let detail = format!("{key}: {value}");
        ui.add(
            egui::Label::new(
                RichText::new(detail.clone())
                    .monospace()
                    .color(AppColors::TEXT_PRIMARY),
            )
            .truncate(),
        )
        .on_hover_text(detail);
    });
}

fn direction_badge(frame: &TraceFrame, is_err: bool) -> (&'static str, Color32) {
    match (is_err, frame.is_rx) {
        (true, true) => ("RxErr", AppColors::STOP_CORAL),
        (true, false) => ("TxErr", AppColors::STOP_CORAL),
        (false, true) => ("Rx", AppColors::RX_BADGE),
        (false, false) => ("Tx", AppColors::TX_BADGE),
    }
}

fn error_summary_text(frame: &TraceFrame) -> String {
    if let Some(err) = &frame.error_detail {
        format!(
            "ECC: {}, {}, Bit Position = {}",
            err.ecc, err.code, err.position
        )
    } else {
        "CAN Bus Error".to_string()
    }
}
