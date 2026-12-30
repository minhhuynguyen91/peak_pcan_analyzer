use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Color32, Id, RichText};
use egui_extras::{Column, TableBuilder, TableRow};

use crate::dbc::DbcDatabase;
use crate::filter::{
    AnalysisFilter, CanErrorDetail, InspectedFrame, SidebarView, TraceDisplayMode, TraceEventKind,
    TraceFrame, TraceProtocol,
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
    ErrorDetail {
        key: &'static str,
        value: String,
    },
    SignalDetail {
        frame: &'a TraceFrame,
        signal_idx: usize,
    },
    EmptyDetail {
        key: &'static str,
        value: &'static str,
    },
}

#[derive(Clone, Copy)]
struct DisplayFrame<'a> {
    frame: &'a TraceFrame,
    occurrences: usize,
}

pub(super) struct NavState<'a> {
    pub focused_row: &'a mut Option<usize>,
    pub auto_follow: &'a mut bool,
    pub scroll_request: &'a mut Option<usize>,
}

struct BuiltRows<'a> {
    rows: Vec<DisplayRow<'a>>,
    main_to_table: Vec<usize>,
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
    filter: &mut AnalysisFilter,
    stats: &SharedStats,
    dbc: &DbcDatabase,
    ldf_db: &LdfDatabase,
    paused_frames: Option<&[TraceFrame]>,
    expanded_rows: &mut HashSet<(u8, usize)>,
    dark_mode: bool,
    nav: &mut NavState<'_>,
    ui: &mut egui::Ui,
) {
    if let Some(paused) = paused_frames {
        let channel_frames: Vec<&TraceFrame> =
            paused.iter().filter(|f| f.channel == channel).collect();
        render_filtered_channel_table(
            channel,
            &channel_frames,
            true,
            filter,
            dbc,
            ldf_db,
            expanded_rows,
            dark_mode,
            nav,
            ui,
        );
        return;
    }

    if let Ok(mut guard) = stats.trace_frames.lock() {
        if filter.display_mode == TraceDisplayMode::Chronological {
            guard.sync_channel_filter(channel, filter, dbc);
            render_virtual_chronological_table(
                channel,
                &guard,
                filter,
                dbc,
                ldf_db,
                expanded_rows,
                dark_mode,
                nav,
                ui,
            );
            return;
        }
        let channel_frames: Vec<&TraceFrame> =
            guard.iter().filter(|f| f.channel == channel).collect();
        render_filtered_channel_table(
            channel,
            &channel_frames,
            false,
            filter,
            dbc,
            ldf_db,
            expanded_rows,
            dark_mode,
            nav,
            ui,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_virtual_chronological_table(
    channel: u8,
    buffer: &crate::filter::TraceBuffer,
    filter: &mut AnalysisFilter,
    dbc: &DbcDatabase,
    ldf_db: &LdfDatabase,
    expanded_rows: &mut HashSet<(u8, usize)>,
    dark_mode: bool,
    nav: &mut NavState<'_>,
    ui: &mut egui::Ui,
) {
    let Some(seq_ids) = buffer.filtered_seq_ids(channel) else {
        return;
    };
    let row_count = seq_ids.len();

    if row_count == 0 {
        *nav.focused_row = None;
    } else if let Some(focused) = *nav.focused_row {
        if focused >= row_count {
            let last_idx = row_count - 1;
            *nav.focused_row = Some(last_idx);
            if let Some(frame) = seq_ids.get(last_idx).and_then(|&s| buffer.get_by_seq(s)) {
                filter.inspected_frame = Some(frame.clone());
                filter.inspected_seq_id = Some(frame.seq_id);
            }
        }
    }

    handle_virtual_keyboard_navigation(
        ui.ctx(),
        filter,
        row_count,
        |idx| seq_ids.get(idx).and_then(|&s| buffer.get_by_seq(s)),
        &mut *nav.focused_row,
        &mut *nav.auto_follow,
        &mut *nav.scroll_request,
        dbc,
        ldf_db,
    );

    let scroll_row = (*nav.scroll_request).take();
    let focused_table_row = *nav.focused_row;
    let auto_follow = *nav.auto_follow;

    egui::ScrollArea::horizontal()
        .id_salt(format!("popup_trace_hscroll_ch_{channel}"))
        .show(ui, |ui| {
            let mut table_builder = TableBuilder::new(ui)
                .id_salt(format!("popup_trace_table_ch_{channel}"))
                .sense(egui::Sense::click())
                .striped(true)
                .resizable(true)
                .stick_to_bottom(auto_follow)
                .column(Column::initial(95.0).at_least(85.0))
                .column(Column::initial(55.0).at_least(45.0))
                .column(Column::initial(65.0).at_least(55.0))
                .column(Column::initial(120.0).at_least(70.0))
                .column(Column::initial(80.0).at_least(65.0))
                .column(Column::initial(42.0).at_least(35.0))
                .column(Column::initial(38.0).at_least(30.0))
                .column(Column::remainder().at_least(200.0));
            if let Some(row) = scroll_row {
                table_builder = table_builder.scroll_to_row(row, None);
            }
            let table = table_builder.header(24.0, |mut header| render_table_header(&mut header));
            table.body(|body| {
                body.rows(20.0, row_count, |mut row| {
                    let row_idx = row.index();
                    let Some(&seq_id) = seq_ids.get(row_idx) else {
                        return;
                    };
                    let Some(frame) = buffer.get_by_seq(seq_id) else {
                        return;
                    };
                    let row_is_focused = focused_table_row == Some(row_idx);
                    render_main_row(
                        &mut row,
                        channel,
                        row_idx,
                        frame,
                        false,
                        false,
                        1,
                        dbc,
                        ldf_db,
                        filter,
                        expanded_rows,
                        &mut *nav.focused_row,
                        row_is_focused,
                        dark_mode,
                    );
                });
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn render_filtered_channel_table(
    channel: u8,
    channel_frames: &[&TraceFrame],
    is_paused: bool,
    filter: &mut AnalysisFilter,
    dbc: &DbcDatabase,
    ldf_db: &LdfDatabase,
    expanded_rows: &mut HashSet<(u8, usize)>,
    dark_mode: bool,
    nav: &mut NavState<'_>,
    ui: &mut egui::Ui,
) {
    let order_id = channel_order_id(channel);
    let mut seen_order = ui.data_mut(|data| {
        data.get_temp::<Vec<MessageKey>>(order_id)
            .unwrap_or_default()
    });

    if channel_frames.is_empty() && !seen_order.is_empty() {
        seen_order.clear();
    }

    let filtered: Vec<&TraceFrame> = channel_frames
        .iter()
        .copied()
        .filter(|f| filter.matches_frame(f, dbc))
        .collect();
    let display_frames = prepare_display_frames(&filtered, filter.display_mode, &mut seen_order);

    ui.data_mut(|data| {
        data.insert_temp(order_id, seen_order);
    });

    let group_by_message = filter.display_mode == TraceDisplayMode::GroupByMessage;
    let built = build_display_rows(
        channel,
        &display_frames,
        dbc,
        ldf_db,
        is_paused,
        group_by_message,
        expanded_rows,
    );
    let rows = &built.rows;
    let main_to_table = &built.main_to_table;

    if display_frames.is_empty() {
        *nav.focused_row = None;
        filter.inspected_frame = None;
        filter.inspected_seq_id = None;
    } else if let Some(focused) = *nav.focused_row {
        if focused >= display_frames.len() {
            *nav.focused_row = Some(display_frames.len() - 1);
            let f = display_frames[display_frames.len() - 1].frame;
            filter.inspected_frame = Some(f.clone());
            filter.inspected_seq_id = Some(f.seq_id);
        }
    }

    handle_keyboard_navigation(
        ui.ctx(),
        filter,
        &display_frames,
        &mut *nav.focused_row,
        &mut *nav.auto_follow,
        &mut *nav.scroll_request,
        main_to_table,
        dbc,
        ldf_db,
    );

    let scroll_row = (*nav.scroll_request).take();
    let focused_table_row = (*nav.focused_row).and_then(|idx| main_to_table.get(idx).copied());
    let auto_follow = *nav.auto_follow;

    let mut signal_cache: HashMap<usize, Vec<(String, String)>> = HashMap::new();
    let table_clip_rect = ui.clip_rect();

    egui::ScrollArea::horizontal()
        .id_salt(format!("popup_trace_hscroll_ch_{channel}"))
        .show(ui, |ui| {
            let mut table_builder = TableBuilder::new(ui)
                .id_salt(format!("popup_trace_table_ch_{channel}"))
                .sense(egui::Sense::click())
                .striped(true)
                .resizable(true)
                .stick_to_bottom(!group_by_message && auto_follow)
                .column(Column::initial(95.0).at_least(85.0))   // Time + Expander
                .column(Column::initial(55.0).at_least(45.0))   // Chn
                .column(Column::initial(65.0).at_least(55.0))   // ID
                .column(Column::initial(120.0).at_least(70.0))  // Name
                .column(Column::initial(80.0).at_least(65.0))   // Event Type
                .column(Column::initial(42.0).at_least(35.0))   // Dir
                .column(Column::initial(38.0).at_least(30.0))   // DLC
                .column(Column::remainder().at_least(200.0))    // Data / Error Summary
            ;
            if let Some(row) = scroll_row {
                table_builder = table_builder.scroll_to_row(row, None);
            }
            let table = table_builder.header(24.0, |mut header| render_table_header(&mut header));
            table.body(|body| {
                // Account for the 22px header height so overlay detail rows don't paint over the header
                let mut body_clip_rect = table_clip_rect;
                body_clip_rect.min.y = (body_clip_rect.min.y + 22.0).min(body_clip_rect.max.y);

                body.rows(20.0, rows.len(), |mut row| match &rows[row.index()] {
                    DisplayRow::Main {
                        frame_idx,
                        frame,
                        expanded,
                        occurrences,
                    } => {
                        let row_is_focused = focused_table_row == Some(row.index());
                        render_main_row(
                            &mut row,
                            channel,
                            *frame_idx,
                            frame,
                            *expanded,
                            is_paused || group_by_message,
                            *occurrences,
                            dbc,
                            ldf_db,
                            filter,
                            expanded_rows,
                            &mut *nav.focused_row,
                            row_is_focused,
                            dark_mode,
                        );
                    }
                    DisplayRow::ErrorDetail { key, value } => {
                        render_detail_row(&mut row, body_clip_rect, key, value, dark_mode);
                    }
                    DisplayRow::EmptyDetail { key, value } => {
                        render_detail_row(&mut row, body_clip_rect, key, value, dark_mode);
                    }
                    DisplayRow::SignalDetail { frame, signal_idx } => {
                        let frame_ptr = *frame as *const TraceFrame as usize;
                        let signals = signal_cache
                            .entry(frame_ptr)
                            .or_insert_with(|| decode_frame_signals(frame, dbc, ldf_db));

                        if let Some((name, value)) = signals.get(*signal_idx) {
                            render_detail_row(&mut row, body_clip_rect, name, value, dark_mode);
                        }
                    }
                });
            });
        });
}

fn decode_frame_signals(
    frame: &TraceFrame,
    dbc: &DbcDatabase,
    ldf_db: &LdfDatabase,
) -> Vec<(String, String)> {
    match frame.protocol {
        TraceProtocol::Can => dbc
            .decode_signal_values(frame.id, frame.is_extended, &frame.data)
            .map(|signals| signals.into_iter().map(|s| (s.name, s.value)).collect())
            .unwrap_or_default(),
        TraceProtocol::Lin => ldf_db
            .decode_signal_values(frame.id as u8, &frame.data)
            .unwrap_or_default(),
    }
}

fn count_frame_signals(frame: &TraceFrame, dbc: &DbcDatabase, ldf_db: &LdfDatabase) -> usize {
    match frame.protocol {
        TraceProtocol::Can => dbc
            .decode_signal_values(frame.id, frame.is_extended, &frame.data)
            .map(|s| s.len())
            .unwrap_or(0),
        TraceProtocol::Lin => ldf_db
            .decode_signal_values(frame.id as u8, &frame.data)
            .map(|s| s.len())
            .unwrap_or(0),
    }
}

#[allow(dead_code)]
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
) -> BuiltRows<'a> {
    let mut rows = Vec::with_capacity(display_frames.len());
    let mut main_to_table = Vec::with_capacity(display_frames.len());

    for (idx, display_frame) in display_frames.iter().enumerate() {
        main_to_table.push(rows.len());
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
            let signal_count = count_frame_signals(frame, dbc, ldf_db);
            if signal_count == 0 {
                rows.push(DisplayRow::EmptyDetail {
                    key: "Signals",
                    value: "No decodable signals",
                });
            } else {
                for signal_idx in 0..signal_count {
                    rows.push(DisplayRow::SignalDetail { frame, signal_idx });
                }
            }
        }
    }

    BuiltRows {
        rows,
        main_to_table,
    }
}

fn push_error_detail_rows(rows: &mut Vec<DisplayRow<'_>>, err: &CanErrorDetail) {
    rows.push(DisplayRow::ErrorDetail {
        key: "ECC",
        value: err.ecc.clone(),
    });
    rows.push(DisplayRow::ErrorDetail {
        key: "Code",
        value: err.code.clone(),
    });
    rows.push(DisplayRow::ErrorDetail {
        key: "Position",
        value: err.position.clone(),
    });
    if let Some(rel_id) = err.related_id {
        rows.push(DisplayRow::ErrorDetail {
            key: "ID",
            value: format!("{:011b}b ({:X})", rel_id & 0x7FF, rel_id),
        });
    }
    if let Some(rel_dlc) = err.related_dlc {
        rows.push(DisplayRow::ErrorDetail {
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
            rows.push(DisplayRow::ErrorDetail {
                key: "Data 00-07",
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

#[allow(clippy::too_many_arguments)]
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
    filter: &mut AnalysisFilter,
    expanded_rows: &mut HashSet<(u8, usize)>,
    focused_row: &mut Option<usize>,
    focused: bool,
    dark_mode: bool,
) {
    let is_err = frame.kind == TraceEventKind::CanError;
    let is_anchor = filter
        .delta_t1_seq
        .map_or(filter.delta_t1 == Some(frame.timestamp_sec), |seq| seq == frame.seq_id)
        || filter
            .delta_t2_seq
            .map_or(filter.delta_t2 == Some(frame.timestamp_sec), |seq| seq == frame.seq_id);

    let is_group_mode = filter.display_mode == TraceDisplayMode::GroupByMessage;
    let is_inspected = filter.inspected_frame.as_ref().is_some_and(|inspected| {
        let same_msg = inspected.channel == frame.channel
            && inspected.protocol == frame.protocol
            && inspected.id == frame.id
            && inspected.is_extended == frame.is_extended;

        if is_group_mode {
            same_msg
        } else if let Some(seq) = filter.inspected_seq_id {
            seq == frame.seq_id
        } else {
            same_msg && inspected.timestamp_sec == frame.timestamp_sec
        }
    });

    row.set_selected(is_anchor || is_inspected);

    // Helper to bold text when this row is actively inspected
    let style_text = |rt: RichText| -> RichText {
        if is_inspected {
            rt.strong()
        } else {
            rt
        }
    };

    // Time + Expander
    row.col(|ui| {
        if focused {
            let rect = ui.max_rect();
            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(rect.min.x, rect.min.y),
                    egui::pos2(rect.min.x + 3.0, rect.max.y),
                ),
                0.0,
                AppColors::rx_badge(dark_mode),
            );
        }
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
            } else if can_expand_message {
                // Only pad when other rows in this view have expander arrows
                ui.add_space(18.0);
            }

            let time_color = if is_err {
                AppColors::stop_coral(dark_mode)
            } else if focused || is_inspected {
                AppColors::text_primary(dark_mode)
            } else {
                AppColors::timestamp(dark_mode)
            };
            ui.label(style_text(
                RichText::new(format!("{:.6}", frame.timestamp_sec))
                    .monospace()
                    .color(time_color),
            ));
        });
    });

    // Chn
    row.col(|ui| {
        let ch_color = if is_err {
            AppColors::stop_coral(dark_mode)
        } else {
            AppColors::text_muted(dark_mode)
        };
        ui.label(style_text(
            RichText::new(format!("{} {}", frame.protocol.label(), frame.channel)).color(ch_color),
        ));
    });

    // ID
    row.col(|ui| {
        if !is_err {
            ui.label(
                RichText::new(frame.id_hex())
                    .monospace()
                    .strong()
                    .color(AppColors::can_id(dark_mode)),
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
                AppColors::text_muted(dark_mode)
            } else {
                AppColors::dbc_name(dark_mode)
            };
            let resp = ui.add(
                egui::Label::new(style_text(RichText::new(msg_name).color(name_color))).truncate(),
            );
            if msg_name != "-" {
                resp.on_hover_text(msg_name);
            }
        }
    });

    // Event Type
    row.col(|ui| {
        if is_err {
            ui.label(
                RichText::new("CAN Error")
                    .strong()
                    .color(AppColors::stop_coral(dark_mode)),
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
                egui::Label::new(style_text(
                    RichText::new(event_type).color(AppColors::text_muted(dark_mode)),
                ))
                .truncate(),
            );
            if let Some(hover_text) = hover_text {
                let _ = response.on_hover_text(hover_text);
            }
        }
    });

    // Dir
    row.col(|ui| {
        let (dir_text, dir_color) = direction_badge(frame, is_err, dark_mode);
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
            ui.label(style_text(
                RichText::new(format!("{}", frame.data.len()))
                    .monospace()
                    .color(AppColors::text_muted(dark_mode)),
            ));
        }
    });

    // Data / Error Summary
    row.col(|ui| {
        if is_err {
            let summary = error_summary_text(frame);
            ui.add(
                egui::Label::new(style_text(
                    RichText::new(summary.clone())
                        .monospace()
                        .color(AppColors::stop_coral(dark_mode)),
                ))
                .truncate(),
            )
            .on_hover_text(summary);
        } else {
            let data = frame.data_hex();
            ui.add(
                egui::Label::new(style_text(
                    RichText::new(data.clone())
                        .monospace()
                        .color(AppColors::text_primary(dark_mode)),
                ))
                .truncate(),
            )
            .on_hover_text(data);
        }
    });

    // Toggle inspection on click; ctrl+click groups two messages for Δt
    let row_resp = row.response();
    if row_resp.clicked() {
        let is_ctrl = row_resp.ctx.input(|i| i.modifiers.ctrl);
        *focused_row = Some(frame_idx);

        if is_ctrl {
            advance_delta_t(filter, frame.timestamp_sec, frame.seq_id);
        } else if is_inspected {
            filter.inspected_frame = None;
            filter.inspected_seq_id = None;
            *focused_row = None;
        } else {
            filter.inspected_frame = Some(frame.clone());
            filter.inspected_seq_id = Some(frame.seq_id);
            filter.sidebar_open = true;
            filter.sidebar_view = SidebarView::Inspector;
        }
    }
}

fn advance_delta_t(filter: &mut AnalysisFilter, timestamp: f64, seq_id: u64) {
    if filter.delta_t1.is_none() && filter.delta_t2.is_none() {
        filter.delta_t1 = Some(timestamp);
        filter.delta_t1_seq = Some(seq_id);
    } else {
        if let Some(previous_t2) = filter.delta_t2.take() {
            filter.delta_t1 = Some(previous_t2);
        }
        filter.delta_t1_seq = filter.delta_t2_seq.take().or(filter.delta_t1_seq);
        filter.delta_t2 = Some(timestamp);
        filter.delta_t2_seq = Some(seq_id);
    }
}

struct KeyInput {
    up: bool,
    down: bool,
    page_up: bool,
    page_down: bool,
    home: bool,
    end: bool,
    num1: bool,
    num2: bool,
    enter: bool,
    space: bool,
    escape: bool,
    copy: bool,
}

fn handle_virtual_keyboard_navigation<'a, F>(
    ctx: &egui::Context,
    filter: &mut AnalysisFilter,
    len: usize,
    get_frame: F,
    focused_row: &mut Option<usize>,
    auto_follow: &mut bool,
    scroll_request: &mut Option<usize>,
    dbc: &DbcDatabase,
    ldf_db: &LdfDatabase,
) where
    F: Fn(usize) -> Option<&'a TraceFrame>,
{
    if ctx.wants_keyboard_input() || len == 0 {
        return;
    }

    let keys = ctx.input(|i| KeyInput {
        up: i.key_pressed(egui::Key::ArrowUp),
        down: i.key_pressed(egui::Key::ArrowDown),
        page_up: i.key_pressed(egui::Key::PageUp),
        page_down: i.key_pressed(egui::Key::PageDown),
        home: i.key_pressed(egui::Key::Home),
        end: i.key_pressed(egui::Key::End),
        num1: i.key_pressed(egui::Key::Num1),
        num2: i.key_pressed(egui::Key::Num2),
        enter: i.key_pressed(egui::Key::Enter),
        space: i.key_pressed(egui::Key::Space),
        escape: i.key_pressed(egui::Key::Escape),
        copy: i.modifiers.command && i.key_pressed(egui::Key::C),
    });

    let mut focus_changed = false;
    if keys.up {
        *focused_row = Some(focused_row.map_or(len - 1, |f| f.saturating_sub(1)));
        focus_changed = true;
    } else if keys.down {
        *focused_row = Some(focused_row.map_or(0, |f| (f + 1).min(len - 1)));
        focus_changed = true;
    } else if keys.page_up {
        *focused_row = Some(focused_row.map_or(0, |f| f.saturating_sub(20)));
        focus_changed = true;
    } else if keys.page_down {
        *focused_row = Some(focused_row.map_or(len - 1, |f| (f + 20).min(len - 1)));
        focus_changed = true;
    } else if keys.home {
        *focused_row = Some(0);
        focus_changed = true;
    } else if keys.end {
        *focused_row = Some(len - 1);
        focus_changed = true;
    } else if keys.copy {
        if let Some(frame) = (*focused_row).and_then(&get_frame) {
            let snapshot = InspectedFrame::new(frame, dbc, ldf_db);
            ctx.copy_text(snapshot.to_summary_text());
        }
    } else if keys.num1 || keys.num2 || keys.enter || keys.space {
        if let Some(frame) = (*focused_row).and_then(&get_frame) {
            if keys.num1 {
                filter.delta_t1 = Some(frame.timestamp_sec);
                filter.delta_t1_seq = Some(frame.seq_id);
            } else if keys.num2 {
                filter.delta_t2 = Some(frame.timestamp_sec);
                filter.delta_t2_seq = Some(frame.seq_id);
            } else {
                advance_delta_t(filter, frame.timestamp_sec, frame.seq_id);
            }
        }
    } else if keys.escape {
        if filter.delta_t1.is_some() || filter.delta_t2.is_some() {
            filter.delta_t1 = None;
            filter.delta_t2 = None;
            filter.delta_t1_seq = None;
            filter.delta_t2_seq = None;
        } else if filter.inspected_frame.is_some() || focused_row.is_some() {
            filter.inspected_frame = None;
            filter.inspected_seq_id = None;
            *focused_row = None;
        }
    }

    if focus_changed {
        *auto_follow = false;
        if let Some(main) = *focused_row {
            if let Some(frame) = get_frame(main) {
                filter.inspected_frame = Some(frame.clone());
                filter.inspected_seq_id = Some(frame.seq_id);
            }
            *scroll_request = Some(main);
        }
    }
}

fn handle_keyboard_navigation(
    ctx: &egui::Context,
    filter: &mut AnalysisFilter,
    display_frames: &[DisplayFrame<'_>],
    focused_row: &mut Option<usize>,
    auto_follow: &mut bool,
    scroll_request: &mut Option<usize>,
    main_to_table: &[usize],
    dbc: &DbcDatabase,
    ldf_db: &LdfDatabase,
) {
    if ctx.wants_keyboard_input() || display_frames.is_empty() {
        return;
    }

    let keys = ctx.input(|i| KeyInput {
        up: i.key_pressed(egui::Key::ArrowUp),
        down: i.key_pressed(egui::Key::ArrowDown),
        page_up: i.key_pressed(egui::Key::PageUp),
        page_down: i.key_pressed(egui::Key::PageDown),
        home: i.key_pressed(egui::Key::Home),
        end: i.key_pressed(egui::Key::End),
        num1: i.key_pressed(egui::Key::Num1),
        num2: i.key_pressed(egui::Key::Num2),
        enter: i.key_pressed(egui::Key::Enter),
        space: i.key_pressed(egui::Key::Space),
        escape: i.key_pressed(egui::Key::Escape),
        copy: i.modifiers.command && i.key_pressed(egui::Key::C),
    });

    let len = display_frames.len();
    let mut focus_changed = false;

    if keys.up {
        let target = match *focused_row {
            Some(focused) => focused.saturating_sub(1),
            None => len - 1,
        };
        *focused_row = Some(target);
        focus_changed = true;
    } else if keys.down {
        let target = match *focused_row {
            Some(focused) => (focused + 1).min(len - 1),
            None => 0,
        };
        *focused_row = Some(target);
        focus_changed = true;
    } else if keys.page_up {
        let target = match *focused_row {
            Some(focused) => focused.saturating_sub(20),
            None => 0,
        };
        *focused_row = Some(target);
        focus_changed = true;
    } else if keys.page_down {
        let target = match *focused_row {
            Some(focused) => (focused + 20).min(len - 1),
            None => len - 1,
        };
        *focused_row = Some(target);
        focus_changed = true;
    } else if keys.home {
        *focused_row = Some(0);
        focus_changed = true;
    } else if keys.end {
        *focused_row = Some(len - 1);
        focus_changed = true;
    } else if keys.copy {
        if let Some(index) = *focused_row {
            if let Some(frame) = display_frames.get(index).map(|entry| entry.frame) {
                let snapshot = InspectedFrame::new(frame, dbc, ldf_db);
                ctx.copy_text(snapshot.to_summary_text());
            }
        }
    } else if keys.num1 || keys.num2 || keys.enter || keys.space {
        if let Some(index) = *focused_row {
            if let Some(frame) = display_frames.get(index).map(|entry| entry.frame) {
                if keys.num1 {
                    filter.delta_t1 = Some(frame.timestamp_sec);
                    filter.delta_t1_seq = Some(frame.seq_id);
                } else if keys.num2 {
                    filter.delta_t2 = Some(frame.timestamp_sec);
                    filter.delta_t2_seq = Some(frame.seq_id);
                } else {
                    advance_delta_t(filter, frame.timestamp_sec, frame.seq_id);
                }
            }
        }
    } else if keys.escape {
        if filter.delta_t1.is_some() || filter.delta_t2.is_some() {
            filter.delta_t1 = None;
            filter.delta_t2 = None;
            filter.delta_t1_seq = None;
            filter.delta_t2_seq = None;
        } else if filter.inspected_frame.is_some() || focused_row.is_some() {
            filter.inspected_frame = None;
            filter.inspected_seq_id = None;
            *focused_row = None;
        }
    }

    if focus_changed {
        *auto_follow = false;
        if let Some(main) = *focused_row {
            if let Some(frame) = display_frames.get(main).map(|entry| entry.frame) {
                filter.inspected_frame = Some(frame.clone());
                filter.inspected_seq_id = Some(frame.seq_id);
            }
            if let Some(table_row) = main_to_table.get(main) {
                *scroll_request = Some(*table_row);
            }
        }
    }
}

fn row_opaque_bg(ui: &egui::Ui, row_idx: usize) -> Color32 {
    let base = ui.visuals().window_fill;
    if row_idx % 2 == 1 {
        let stripe = ui.visuals().faint_bg_color;
        let a = stripe.a() as f32 / 255.0;
        let blend = |b: u8, s: u8| -> u8 {
            ((b as f32 * (1.0 - a) + s as f32 * a).round()).clamp(0.0, 255.0) as u8
        };
        Color32::from_rgb(
            blend(base.r(), stripe.r()),
            blend(base.g(), stripe.g()),
            blend(base.b(), stripe.b()),
        )
    } else {
        base
    }
}

fn render_detail_row(
    row: &mut TableRow<'_, '_>,
    table_clip_rect: egui::Rect,
    key: &str,
    value: &str,
    dark_mode: bool,
) {
    let row_idx = row.index();
    let mut start_x = 0.0;
    row.col(|ui| {
        start_x = ui.max_rect().min.x;
    });
    for _ in 0..5 {
        row.col(|_| {});
    }
    row.col(|ui| {
        let end_x = ui.max_rect().max.x;
        let span_rect = egui::Rect::from_min_max(
            egui::pos2(start_x, ui.max_rect().min.y),
            egui::pos2(end_x, ui.max_rect().max.y),
        );
        let clipped_span = table_clip_rect.intersect(span_rect);
        if clipped_span.is_positive() {
            let overlay_layer = egui::LayerId::new(
                ui.layer_id().order,
                ui.id().with("trace_detail_row_overlay"),
            );
            let painter = egui::Painter::new(ui.ctx().clone(), overlay_layer, clipped_span);

            painter.rect_filled(span_rect, 0.0, row_opaque_bg(ui, row_idx));

            let font_id = egui::FontId::new(
                ui.text_style_height(&egui::TextStyle::Body),
                egui::FontFamily::Monospace,
            );
            painter.text(
                egui::pos2(span_rect.min.x + 6.0, span_rect.center().y),
                egui::Align2::LEFT_CENTER,
                format!("└ {key}"),
                font_id,
                AppColors::dbc_name(dark_mode),
            );
        }

        let response = ui.interact(
            span_rect,
            ui.id().with(("detail_key", row_idx, key)),
            egui::Sense::hover(),
        );
        response.on_hover_text(key);
    });
    row.col(|ui| {
        ui.add(
            egui::Label::new(
                RichText::new(value)
                    .monospace()
                    .color(AppColors::text_primary(dark_mode)),
            )
            .truncate(),
        )
        .on_hover_text(value);
    });
}

fn direction_badge(frame: &TraceFrame, is_err: bool, dark_mode: bool) -> (&'static str, Color32) {
    match (is_err, frame.is_rx) {
        (true, true) => ("RxErr", AppColors::stop_coral(dark_mode)),
        (true, false) => ("TxErr", AppColors::stop_coral(dark_mode)),
        (false, true) => ("Rx", AppColors::rx_badge(dark_mode)),
        (false, false) => ("Tx", AppColors::tx_badge(dark_mode)),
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

        let batch1 = vec![
            TraceFrame::new_frame(1.0, 1, 0x100, false, true, vec![1]),
            TraceFrame::new_frame(2.0, 1, 0x200, false, true, vec![2]),
        ];
        let refs1: Vec<_> = batch1.iter().collect();
        let grouped1 =
            prepare_display_frames(&refs1, TraceDisplayMode::GroupByMessage, &mut seen_order);
        assert_eq!(grouped1[0].frame.id, 0x100);
        assert_eq!(grouped1[1].frame.id, 0x200);

        let batch2 = vec![
            TraceFrame::new_frame(2.0, 1, 0x200, false, true, vec![2]),
            TraceFrame::new_frame(3.0, 1, 0x100, false, true, vec![9]),
            TraceFrame::new_frame(4.0, 1, 0x300, false, true, vec![3]),
        ];
        let refs2: Vec<_> = batch2.iter().collect();
        let grouped2 =
            prepare_display_frames(&refs2, TraceDisplayMode::GroupByMessage, &mut seen_order);

        assert_eq!(grouped2.len(), 3);
        assert_eq!(grouped2[0].frame.id, 0x100);
        assert_eq!(grouped2[0].frame.data, vec![9]);
        assert_eq!(grouped2[1].frame.id, 0x200);
        assert_eq!(grouped2[2].frame.id, 0x300);
    }

    #[test]
    fn chronological_mode_keeps_every_frame() {
        let frames = vec![
            TraceFrame::new_frame(1.0, 1, 0x123, false, true, vec![1]),
            TraceFrame::new_frame(2.0, 1, 0x123, false, true, vec![2]),
        ];
        let frame_refs: Vec<_> = frames.iter().collect();
        let mut seen_order = Vec::new();

        let display_frames = prepare_display_frames(
            &frame_refs,
            TraceDisplayMode::Chronological,
            &mut seen_order,
        );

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

    #[test]
    fn advance_delta_t_shifts_previous_second_anchor() {
        let mut filter = AnalysisFilter::default();

        advance_delta_t(&mut filter, 1.0, 10);
        assert_eq!(filter.delta_t1, Some(1.0));
        assert_eq!(filter.delta_t1_seq, Some(10));
        assert_eq!(filter.delta_t2, None);

        advance_delta_t(&mut filter, 2.0, 20);
        assert_eq!(filter.delta_t1, Some(1.0));
        assert_eq!(filter.delta_t1_seq, Some(10));
        assert_eq!(filter.delta_t2, Some(2.0));
        assert_eq!(filter.delta_t2_seq, Some(20));

        advance_delta_t(&mut filter, 3.0, 30);
        assert_eq!(filter.delta_t1, Some(2.0));
        assert_eq!(filter.delta_t1_seq, Some(20));
        assert_eq!(filter.delta_t2, Some(3.0));
        assert_eq!(filter.delta_t2_seq, Some(30));
    }
}
