use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Color32, Id, RichText};
use egui_extras::{Column, TableBuilder, TableRow};

use crate::dbc::DbcDatabase;
use crate::filter::{
    AnalysisFilter, CanErrorDetail, TraceDisplayMode, TraceEventKind, TraceFrame, TraceProtocol,
};
use crate::ldf::LdfDatabase;
use crate::state::SharedStats;
use crate::ui::theme::AppColors;

pub type MessageKey = (TraceProtocol, u32, bool);

enum DisplayRow<'a> {
    Main {
        frame_idx: usize,
        frame: &'a TraceFrame,
        expanded: bool,
        occurrences: usize,
    },
    Detail {
        key: String,
        value: String,
    },
}

#[derive(Clone, Copy)]
struct DisplayFrame<'a> {
    frame: &'a TraceFrame,
    occurrences: usize,
}

fn channel_order_id(channel: u8) -> Id {
    Id::new(("popup_trace_message_order_ch", channel))
}

/// Optional helper: call this from your "Clear Trace" button handler to reset row order.
pub(super) fn clear_channel_message_order(ui: &mut egui::Ui, channel: u8) {
    ui.data_mut(|data| {
        data.remove::<Vec<MessageKey>>(channel_order_id(channel));
    });
}

pub(super) fn render_channel_table(
    channel: u8,
    filter: &AnalysisFilter,
    stats: &SharedStats,
    dbc: &DbcDatabase,
    ldf_db: &LdfDatabase,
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

    let order_id = channel_order_id(channel);
    let mut seen_order = ui.data_mut(|data| {
        data.get_temp::<Vec<MessageKey>>(order_id)
            .unwrap_or_default()
    });

    // If the underlying trace buffer was cleared, reset the remembered order automatically
    if channel_frames.is_empty() && !seen_order.is_empty() {
        seen_order.clear();
    }

    let filtered = filter.apply(&channel_frames, dbc);
    let display_frames =
        prepare_display_frames(&filtered, filter.display_mode, &mut seen_order);

    ui.data_mut(|data| {
        data.insert_temp(order_id, seen_order);
    });

    let group_by_message = filter.display_mode == TraceDisplayMode::GroupByMessage;
    let rows = build_display_rows(
        channel,
        &display_frames,
        dbc,
        ldf_db,
        paused_frames.is_some(),
        group_by_message,
        expanded_rows,
    );

    TableBuilder::new(ui)
        .id_salt(format!("popup_trace_table_ch_{channel}"))
        .striped(true)
        .resizable(true)
        .stick_to_bottom(!group_by_message)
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
                    occurrences,
                } => {
                    render_main_row(
                        &mut row,
                        channel,
                        *frame_idx,
                        frame,
                        *expanded,
                        paused_frames.is_some() || group_by_message,
                        *occurrences,
                        dbc,
                        ldf_db,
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

fn prepare_display_frames<'a>(
    frames: &[&'a TraceFrame],
    display_mode: TraceDisplayMode,
    seen_order: &mut Vec<MessageKey>,
) -> Vec<DisplayFrame<'a>> {
    if display_mode == TraceDisplayMode::Chronological {
        return frames
            .iter()
            .map(|frame| DisplayFrame {
                frame,
                occurrences: 1,
            })
            .collect();
    }

    let mut grouped: HashMap<MessageKey, DisplayFrame<'a>> = HashMap::new();
    let mut error_frames = Vec::new();

    for frame in frames {
        if frame.kind == TraceEventKind::CanError {
            error_frames.push(DisplayFrame {
                frame,
                occurrences: 1,
            });
            continue;
        }

        let key = (frame.protocol, frame.id, frame.is_extended);
        if !seen_order.contains(&key) {
            seen_order.push(key);
        }

        grouped
            .entry(key)
            .and_modify(|entry| {
                entry.frame = frame;
                entry.occurrences += 1;
            })
            .or_insert(DisplayFrame {
                frame,
                occurrences: 1,
            });
    }

    let mut display_frames = Vec::with_capacity(seen_order.len() + error_frames.len());
    for key in seen_order.iter() {
        if let Some(entry) = grouped.remove(key) {
            display_frames.push(entry);
        }
    }
    display_frames.extend(error_frames);

    display_frames
}

fn build_display_rows<'a>(
    channel: u8,
    display_frames: &[DisplayFrame<'a>],
    dbc: &DbcDatabase,
    ldf_db: &LdfDatabase,
    paused: bool,
    group_by_message: bool,
    expanded_rows: &HashSet<(u8, usize)>,
) -> Vec<DisplayRow<'a>> {
    let mut rows = Vec::with_capacity(display_frames.len());

    for (idx, display_frame) in display_frames.iter().enumerate() {
        let frame = display_frame.frame;
        let is_error = frame.kind == TraceEventKind::CanError;
        let can_expand = is_error
            || ((frame.protocol == TraceProtocol::Can
                && (paused || group_by_message)
                && dbc.lookup_name(frame.id, frame.is_extended).is_some())
                || (frame.protocol == TraceProtocol::Lin
                    && (paused || group_by_message)
                    && ldf_db.frame(frame.id as u8).is_some()));
        let is_expanded = can_expand && expanded_rows.contains(&(channel, idx));
        rows.push(DisplayRow::Main {
            frame_idx: idx,
            frame,
            expanded: is_expanded,
            occurrences: display_frame.occurrences,
        });

        if is_expanded && frame.kind == TraceEventKind::CanError {
            if let Some(err) = &frame.error_detail {
                push_error_detail_rows(&mut rows, err);
            }
        } else if is_expanded {
            if frame.protocol == TraceProtocol::Can {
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
            } else if frame.protocol == TraceProtocol::Lin {
                if let Some(signals) = ldf_db.decode_signal_values(frame.id as u8, &frame.data) {
                    if signals.is_empty() {
                        rows.push(DisplayRow::Detail {
                            key: "Signals".to_string(),
                            value: "No decodable signals".to_string(),
                        });
                    } else {
                        for (name, value) in signals {
                            rows.push(DisplayRow::Detail { key: name, value });
                        }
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
    can_expand_message: bool,
    occurrences: usize,
    dbc: &DbcDatabase,
    ldf_db: &LdfDatabase,
    expanded_rows: &mut HashSet<(u8, usize)>,
) {
    let is_err = frame.kind == TraceEventKind::CanError;

    // Time + Expander
    row.col(|ui| {
        ui.horizontal(|ui| {
            let can_expand = is_err
                || (frame.protocol == TraceProtocol::Can
                    && can_expand_message
                    && dbc.lookup_name(frame.id, frame.is_extended).is_some())
                || (frame.protocol == TraceProtocol::Lin
                    && can_expand_message
                    && ldf_db.frame(frame.id as u8).is_some());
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
        ui.label(
            RichText::new(format!("{} {}", frame.protocol.label(), frame.channel)).color(ch_color),
        );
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
            let msg_name = if frame.protocol == TraceProtocol::Can {
                dbc.lookup_name(frame.id, frame.is_extended).unwrap_or("-")
            } else {
                ldf_db
                    .frame(frame.id as u8)
                    .map(|f| f.name.as_str())
                    .unwrap_or("-")
            };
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
            let (event_type, hover_text) = if occurrences > 1 {
                (
                    format!("×{occurrences}"),
                    Some(format!(
                        "{occurrences} {} frames grouped by ID",
                        frame.protocol.label()
                    )),
                )
            } else {
                (format!("{} Frame", frame.protocol.label()), None)
            };
            let response = ui.add(
                egui::Label::new(RichText::new(event_type).color(AppColors::TEXT_MUTED)).truncate(),
            );
            if let Some(hover_text) = hover_text {
                let _ = response.on_hover_text(hover_text);
            }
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
        let signal = format!("└ {key}");
        ui.add(
            egui::Label::new(
                RichText::new(signal)
                    .monospace()
                    .color(AppColors::DBC_NAME),
            )
            .truncate(),
        )
        .on_hover_text(key);
    });
    for _ in 0..6 {
        row.col(|_| {});
    }
    row.col(|ui| {
        ui.add(
            egui::Label::new(
                RichText::new(value)
                    .monospace()
                    .color(AppColors::TEXT_PRIMARY),
            )
            .truncate(),
        )
        .on_hover_text(value);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_repeated_ids_using_the_latest_payload() {
        let frames = vec![
            TraceFrame::new_frame(1.0, 1, 0x123, false, true, vec![1]),
            TraceFrame::new_frame(2.0, 1, 0x123, false, true, vec![2]),
            TraceFrame::new_frame(3.0, 1, 0x123, true, true, vec![3]),
        ];
        let frame_refs: Vec<_> = frames.iter().collect();
        let mut seen_order = Vec::new();

        let grouped = prepare_display_frames(
            &frame_refs,
            TraceDisplayMode::GroupByMessage,
            &mut seen_order,
        );

        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].occurrences, 2);
        assert_eq!(grouped[0].frame.data, vec![2]);
        assert_eq!(grouped[1].occurrences, 1);
        assert!(grouped[1].frame.is_extended);
    }

    #[test]
    fn preserves_existing_row_order_when_earlier_frames_are_evicted() {
        let mut seen_order = Vec::new();

        // First batch: 0x100 appears before 0x200
        let batch1 = vec![
            TraceFrame::new_frame(1.0, 1, 0x100, false, true, vec![1]),
            TraceFrame::new_frame(2.0, 1, 0x200, false, true, vec![2]),
        ];
        let refs1: Vec<_> = batch1.iter().collect();
        let grouped1 =
            prepare_display_frames(&refs1, TraceDisplayMode::GroupByMessage, &mut seen_order);
        assert_eq!(grouped1[0].frame.id, 0x100);
        assert_eq!(grouped1[1].frame.id, 0x200);

        // Second batch: old 0x100 frame evicted from ring buffer, new 0x100 arrives after 0x200, plus new 0x300
        let batch2 = vec![
            TraceFrame::new_frame(2.0, 1, 0x200, false, true, vec![2]),
            TraceFrame::new_frame(3.0, 1, 0x100, false, true, vec![9]),
            TraceFrame::new_frame(4.0, 1, 0x300, false, true, vec![3]),
        ];
        let refs2: Vec<_> = batch2.iter().collect();
        let grouped2 =
            prepare_display_frames(&refs2, TraceDisplayMode::GroupByMessage, &mut seen_order);

        assert_eq!(grouped2.len(), 3);
        assert_eq!(grouped2[0].frame.id, 0x100); // Stays in row 0
        assert_eq!(grouped2[0].frame.data, vec![9]);
        assert_eq!(grouped2[1].frame.id, 0x200); // Stays in row 1
        assert_eq!(grouped2[2].frame.id, 0x300); // Appended at the end
    }

    #[test]
    fn chronological_mode_keeps_every_frame() {
        let frames = vec![
            TraceFrame::new_frame(1.0, 1, 0x123, false, true, vec![1]),
            TraceFrame::new_frame(2.0, 1, 0x123, false, true, vec![2]),
        ];
        let frame_refs: Vec<_> = frames.iter().collect();
        let mut seen_order = Vec::new();

        let display_frames =
            prepare_display_frames(&frame_refs, TraceDisplayMode::Chronological, &mut seen_order);

        assert_eq!(display_frames.len(), 2);
        assert!(display_frames.iter().all(|frame| frame.occurrences == 1));
    }

    #[test]
    fn grouped_mode_keeps_can_and_lin_ids_separate() {
        let frames = vec![
            TraceFrame::new_frame(1.0, 1, 0x12, false, true, vec![1]),
            TraceFrame::new_lin_frame(2.0, 1, 0x12, vec![2]),
        ];
        let frame_refs: Vec<_> = frames.iter().collect();
        let mut seen_order = Vec::new();

        let grouped = prepare_display_frames(
            &frame_refs,
            TraceDisplayMode::GroupByMessage,
            &mut seen_order,
        );

        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].occurrences, 1);
        assert_eq!(grouped[1].occurrences, 1);
    }
}
