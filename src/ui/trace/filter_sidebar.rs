use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use crate::dbc::DbcDatabase;
use crate::export::export_frame_csv;
use crate::filter::{
    AnalysisFilter, FilterGroup, InspectedFrame, TraceEventKind, TraceFrame, TraceProtocol,
};
use crate::ui::theme::AppColors;
use crate::ui::Toast;

pub(super) fn render_filter_sidebar(
    filter: &mut AnalysisFilter,
    dbc: &DbcDatabase,
    channel: u8,
    _expanded_rows: &mut HashSet<(u8, usize)>,
    dark_mode: bool,
    ui: &mut egui::Ui,
) {
    egui::ScrollArea::vertical()
        .id_salt(format!("popup_filter_scroll_ch_{channel}"))
        .show(ui, |ui| {
            let label = if filter.filter_enabled {
                RichText::new("Filter Active: ON")
                    .strong()
                    .color(AppColors::pass_green(dark_mode))
            } else {
                RichText::new("Filter Active: OFF").color(AppColors::text_muted(dark_mode))
            };
            if ui.button(label).clicked() {
                filter.filter_enabled = !filter.filter_enabled;
            }
            ui.separator();
            if ui.button("➕ Add Filter Group").clicked() {
                filter.add_group();
            }
            ui.separator();

            ui.add_enabled_ui(filter.filter_enabled, |ui| {
                let mut group_to_remove: Option<usize> = None;
                for (idx, group) in filter.groups.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut group.enabled, "");
                        egui::CollapsingHeader::new(RichText::new(&group.name).strong())
                            .id_salt(format!("popup_ch_{channel}fg{idx}"))
                            .default_open(true)
                            .show(ui, |ui| {
                                render_single_group(group, dbc, channel, idx, dark_mode, ui);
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
            });
        });
}

pub(super) fn render_inspector_sidebar(
    filter: &AnalysisFilter,
    dbc: &DbcDatabase,
    ldf_db: &crate::ldf::LdfDatabase,
    base_seq_id: u64,
    dark_mode: bool,
    toast: &mut Option<Toast>,
    ui: &mut egui::Ui,
) {
    egui::ScrollArea::vertical()
        .id_salt("trace_result_inspector")
        .show(ui, |ui| {
            ui.heading("Result Inspector");
            render_toast(toast, dark_mode, ui);
            let Some(frame) = filter.inspected_frame.as_ref() else {
                ui.add_space(12.0);
                ui.label(
                    RichText::new("Click any message row to inspect its payload and signals.\nCtrl + Click two rows to measure Δt.\nKeyboard: ↑/↓ select, 1/2 or Enter set Δt, Esc clears.")
                        .color(AppColors::text_muted(dark_mode)),
                );
                return;
            };
            if filter.inspected_seq_id.is_some_and(|seq| seq < base_seq_id) {
                ui.label(
                    RichText::new("⚠ Evicted from ring buffer (showing snapshot)")
                        .small()
                        .color(AppColors::stop_coral(dark_mode)),
                );
            }

            render_action_bar(frame, dbc, ldf_db, toast, ui);
            ui.separator();
            render_frame_metadata(frame, dbc, ldf_db, dark_mode, ui);
            ui.separator();
            render_payload(frame, dark_mode, ui);
            ui.separator();
            if frame.kind == TraceEventKind::CanError {
                render_error_details(frame, ui);
            } else {
                render_decoded_signals(frame, dbc, ldf_db, ui);
            }
        });
}

fn render_toast(toast: &mut Option<Toast>, dark_mode: bool, ui: &mut egui::Ui) {
    let now = Instant::now();
    let mut expired = false;
    let mut active = None;

    if let Some(current) = toast.as_ref() {
        if now >= current.expires_at {
            expired = true;
        } else {
            active = Some(current.clone());
        }
    }

    if expired {
        *toast = None;
    }

    let Some(active) = active else {
        return;
    };

    let color = if active.is_error {
        AppColors::stop_coral(dark_mode)
    } else {
        AppColors::pass_green(dark_mode)
    };
    ui.label(RichText::new(&active.message).color(color).strong());
    ui.ctx()
        .request_repaint_after((active.expires_at - now).min(Duration::from_millis(50)));
}

fn render_action_bar(
    frame: &TraceFrame,
    dbc: &DbcDatabase,
    ldf_db: &crate::ldf::LdfDatabase,
    toast: &mut Option<Toast>,
    ui: &mut egui::Ui,
) {
    let snapshot = InspectedFrame::new(frame, dbc, ldf_db);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;

        if ui
            .small_button("📋 Copy Payload")
            .on_hover_text("Copy the raw payload as hex")
            .clicked()
        {
            ui.ctx().copy_text(snapshot.to_hex_string());
            *toast = Some(Toast::new("Copied payload!", false));
        }
        if ui
            .small_button("🧾 Copy Frame")
            .on_hover_text("Copy the full frame summary (Cmd+C when a row is focused)")
            .clicked()
        {
            ui.ctx().copy_text(snapshot.to_summary_text());
            *toast = Some(Toast::new("Copied frame!", false));
        }
        if ui
            .small_button("🧾 Copy JSON")
            .on_hover_text("Copy the frame as JSON")
            .clicked()
        {
            ui.ctx().copy_text(snapshot.to_json_string());
            *toast = Some(Toast::new("Copied JSON!", false));
        }
        if ui
            .small_button("💾 Export Frame...")
            .on_hover_text("Export this frame as CSV or JSON")
            .clicked()
        {
            export_frame(frame, dbc, ldf_db, toast, ui);
        }
    });
}

fn export_frame(
    frame: &TraceFrame,
    dbc: &DbcDatabase,
    ldf_db: &crate::ldf::LdfDatabase,
    toast: &mut Option<Toast>,
    ui: &mut egui::Ui,
) {
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(default_frame_name(frame))
        .add_filter("CSV Spreadsheet", &["csv"])
        .add_filter("JSON Data", &["json"])
        .save_file()
    else {
        return;
    };

    let snapshot = InspectedFrame::new(frame, dbc, ldf_db);
    let result = match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("json") => {
            std::fs::write(&path, snapshot.to_json_string()).map_err(|error| error.to_string())
        }
        _ => export_frame_csv(&path, frame, dbc).map(|_| ()),
    };

    *toast = Some(match result {
        Ok(()) => Toast::new("Frame exported!", false),
        Err(error) => Toast::new(format!("Export failed: {error}"), true),
    });
    ui.ctx().request_repaint_after(Duration::from_millis(1600));
}

fn default_frame_name(frame: &TraceFrame) -> String {
    let id = if frame.kind == TraceEventKind::CanError {
        "error".to_string()
    } else {
        frame.id_hex().trim_start_matches("0x").to_string()
    };
    format!("frame_{id}_{}.csv", frame.timestamp_sec)
}

fn render_frame_metadata(
    frame: &TraceFrame,
    dbc: &DbcDatabase,
    ldf_db: &crate::ldf::LdfDatabase,
    dark_mode: bool,
    ui: &mut egui::Ui,
) {
    let message_name = if frame.kind == TraceEventKind::CanError {
        Some("CAN Error")
    } else if frame.protocol == TraceProtocol::Can {
        dbc.lookup_name(frame.id, frame.is_extended)
    } else {
        ldf_db.frame(frame.id as u8).map(|info| info.name.as_str())
    };

    let id = frame
        .error_detail
        .as_ref()
        .and_then(|error| error.related_id)
        .map(|id| format!("0x{id:X}"))
        .unwrap_or_else(|| frame.id_hex());

    // Show Message Name as main title if known, otherwise show the Hex ID prominently
    if let Some(name) = message_name {
        ui.label(
            RichText::new(name)
                .size(15.0)
                .strong()
                .color(AppColors::dbc_name(dark_mode)),
        );
    } else {
        ui.label(RichText::new(format!("Frame {id}")).size(15.0).strong());
    }

    ui.add_space(6.0);

    egui::Grid::new("inspector_meta_grid")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            ui.label(RichText::new("ID").color(AppColors::text_muted(dark_mode)));
            ui.label(RichText::new(id).monospace());
            ui.end_row();

            ui.label(RichText::new("Channel").color(AppColors::text_muted(dark_mode)));
            ui.label(format!(
                "{}{} {}",
                frame.protocol.label(),
                if frame.is_fd { " FD" } else { "" },
                frame.channel
            ));
            ui.end_row();

            ui.label(RichText::new("Direction").color(AppColors::text_muted(dark_mode)));
            ui.label(if frame.is_rx { "Rx" } else { "Tx" });
            ui.end_row();

            ui.label(RichText::new("DLC").color(AppColors::text_muted(dark_mode)));
            ui.label(format!("{} bytes", frame.data.len()));
            ui.end_row();

            ui.label(RichText::new("Time").color(AppColors::text_muted(dark_mode)));
            ui.label(RichText::new(format!("{:.6} s", frame.timestamp_sec)).monospace());
            ui.end_row();
        });
}

fn render_payload(frame: &TraceFrame, dark_mode: bool, ui: &mut egui::Ui) {
    ui.label(
        RichText::new("Payload")
            .strong()
            .color(AppColors::text_muted(dark_mode)),
    );
    ui.add_space(4.0);

    if frame.data.is_empty() {
        ui.label(
            RichText::new("(empty)")
                .italics()
                .color(AppColors::text_muted(dark_mode)),
        );
        return;
    }

    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            for (row_idx, bytes) in frame.data.chunks(8).enumerate() {
                let hex = bytes
                    .iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                let ascii = bytes
                    .iter()
                    .map(|byte| {
                        if byte.is_ascii_graphic() || *byte == b' ' {
                            *byte as char
                        } else {
                            '.'
                        }
                    })
                    .collect::<String>();
                ui.label(
                    RichText::new(format!("{:02X}: {hex:<23}  {ascii}", row_idx * 8))
                        .monospace()
                        .size(12.0)
                        .color(AppColors::text_primary(dark_mode)),
                );
            }
        });
}

fn render_decoded_signals(
    frame: &TraceFrame,
    dbc: &DbcDatabase,
    ldf_db: &crate::ldf::LdfDatabase,
    ui: &mut egui::Ui,
) {
    ui.strong("Decoded Signals");
    match frame.protocol {
        TraceProtocol::Can => {
            let Some(signals) = dbc.decode_signal_values(frame.id, frame.is_extended, &frame.data)
            else {
                ui.label("No decoded signals for this message.");
                return;
            };
            if signals.is_empty() {
                ui.label("No decoded signals in this frame.");
                return;
            }
            for signal in signals {
                ui.label(RichText::new(signal.name).strong());
                ui.label(format!(
                    "Value: {}    Raw: {} (0x{:X})",
                    signal.value, signal.raw_value, signal.raw_value
                ));
            }
        }
        TraceProtocol::Lin => {
            let Some(signals) = ldf_db.decode_signal_values(frame.id as u8, &frame.data) else {
                ui.label("No decoded signals for this message.");
                return;
            };
            let raw_signals = ldf_db
                .decode_signal_values_raw(frame.id as u8, &frame.data)
                .unwrap_or_default();
            for (idx, (name, value)) in signals.iter().enumerate() {
                let raw = raw_signals
                    .get(idx)
                    .map(|(_, raw)| raw.as_str())
                    .unwrap_or("?");
                let unit = ldf_db
                    .frame_signal_metadata(frame.id as u8, idx)
                    .map(|metadata| metadata.unit.as_str())
                    .filter(|unit| !unit.is_empty())
                    .unwrap_or("");
                ui.label(RichText::new(name).strong());
                ui.label(format!(
                    "Value: {value}{unit}    Raw: {raw} (0x{})",
                    raw.parse::<u64>()
                        .map(|value| format!("{value:X}"))
                        .unwrap_or_else(|_| "?".to_string())
                ));
            }
        }
    }
}

fn render_error_details(frame: &TraceFrame, ui: &mut egui::Ui) {
    ui.strong("CAN Error Details");
    let Some(error) = frame.error_detail.as_ref() else {
        ui.label("No error details available.");
        return;
    };
    ui.label(format!("ECC: {}", error.ecc));
    ui.label(format!("Code: {}", error.code));
    ui.label(format!("Position: {}", error.position));
    ui.label(format!(
        "Related ID: {}",
        error
            .related_id
            .map(|id| format!("0x{id:X}"))
            .unwrap_or_else(|| "-".to_string())
    ));
    ui.label(format!(
        "Related DLC: {}",
        error
            .related_dlc
            .map(|dlc| dlc.to_string())
            .unwrap_or_else(|| "-".to_string())
    ));
    let related_data = error
        .related_data
        .as_ref()
        .map(|data| {
            data.iter()
                .map(|byte| format!("{byte:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_else(|| "-".to_string());
    ui.label(RichText::new(format!("Data 00-07: {related_data}")).monospace());
}

fn render_single_group(
    group: &mut FilterGroup,
    dbc: &DbcDatabase,
    channel: u8,
    group_idx: usize,
    dark_mode: bool,
    ui: &mut egui::Ui,
) {
    ui.add_enabled_ui(group.enabled, |ui| {
        render_id_filter_section(
            ui,
            format!("popup_ch_{channel}stop{group_idx}"),
            &mut group.stop_filter_enabled,
            "⛔ Stop",
            AppColors::stop_coral(dark_mode),
            &mut group.stop_id_input,
            &mut group.stop_ids,
            dbc,
        );
        render_id_filter_section(
            ui,
            format!("popup_ch_{channel}pass{group_idx}"),
            &mut group.pass_filter_enabled,
            "✅ Pass",
            AppColors::pass_green(dark_mode),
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
