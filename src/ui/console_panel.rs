use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, Color32, RichText};

use super::theme::{self, AppColors};
use super::{PcanProFdApp, TraceUiState};
use crate::state::{ConsoleLogEntry, ConsoleLogKind, SharedStats};

#[derive(Clone)]
struct ConsoleFilterState {
    show_script_print: bool,
    show_script_errors: bool,
    show_can_errors: bool,
    show_hardware_errors: bool,
    show_fault_events: bool,
    search: String,
}

impl Default for ConsoleFilterState {
    fn default() -> Self {
        Self {
            show_script_print: true,
            show_script_errors: true,
            show_can_errors: true,
            show_hardware_errors: true,
            show_fault_events: true,
            search: String::new(),
        }
    }
}

pub fn render_console_window(app: &mut PcanProFdApp, ctx: &egui::Context) {
    let (show_console, dark_mode) = {
        let guard = app.trace_ui.lock().unwrap();
        (guard.show_console_window, guard.dark_mode)
    };

    if !show_console {
        return;
    }

    let stats = Arc::clone(&app.stats);
    let trace_ui = Arc::clone(&app.trace_ui);

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popup_console_log"),
        egui::ViewportBuilder::default()
            .with_title("Console Log — Script Print & CAN Errors")
            .with_inner_size([760.0, 420.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);
            if stats.is_running.load(Ordering::Relaxed) {
                popup_ctx.request_repaint_after(Duration::from_millis(50));
            }
            if popup_ctx.input(|i| i.viewport().close_requested()) {
                trace_ui.lock().unwrap().show_console_window = false;
            }
            render_console_contents(&stats, &trace_ui, popup_ctx, dark_mode);
        },
    );
}

fn render_console_contents(
    stats: &SharedStats,
    _trace_ui: &Mutex<TraceUiState>,
    ctx: &egui::Context,
    dark_mode: bool,
) {
    let filter_id = egui::Id::new("console_log_filter_state");
    let mut filter = ctx
        .data(|d| d.get_temp::<ConsoleFilterState>(filter_id))
        .unwrap_or_default();

    egui::TopBottomPanel::top("console_log_toolbar").show(ctx, |ui| {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut filter.show_script_print, "🐍 Script print()");
            ui.checkbox(&mut filter.show_script_errors, "❗ Script errors");
            ui.checkbox(&mut filter.show_can_errors, "⚠ CAN TxErr / RxErr");
            ui.checkbox(&mut filter.show_hardware_errors, "🔌 Hardware / driver");
            ui.checkbox(&mut filter.show_fault_events, "⚡ [FAULT] injections");

            ui.separator();

            ui.label("🔍");
            ui.add(
                egui::TextEdit::singleline(&mut filter.search)
                    .hint_text("Filter console...")
                    .desired_width(180.0),
            );
            if !filter.search.is_empty() && ui.small_button("✖").clicked() {
                filter.search.clear();
            }

            ui.separator();

            if ui.button("🗑 Clear").clicked() {
                stats.clear_console_logs();
            }
        });
        ui.add_space(4.0);
    });

    ctx.data_mut(|d| d.insert_temp(filter_id, filter.clone()));

    egui::CentralPanel::default().show(ctx, |ui| {
        let entries: Vec<ConsoleLogEntry> = stats
            .console_logs
            .lock()
            .map(|logs| logs.clone())
            .unwrap_or_default();

        let query = filter.search.trim().to_ascii_lowercase();
        let filtered: Vec<&ConsoleLogEntry> = entries
            .iter()
            .filter(|entry| match entry.kind {
                ConsoleLogKind::ScriptPrint => filter.show_script_print,
                ConsoleLogKind::ScriptError => filter.show_script_errors,
                ConsoleLogKind::CanRxErr | ConsoleLogKind::CanTxErr => filter.show_can_errors,
                ConsoleLogKind::HardwareError => filter.show_hardware_errors,
                ConsoleLogKind::FaultInjection => filter.show_fault_events,
            })
            .filter(|entry| {
                if query.is_empty() {
                    return true;
                }
                entry.source.to_ascii_lowercase().contains(&query)
                    || entry.message.to_ascii_lowercase().contains(&query)
            })
            .collect();

        if filtered.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(36.0);
                ui.label(
                    RichText::new("No console log entries yet.")
                        .color(AppColors::text_muted(dark_mode))
                        .strong(),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Python print(...) output and CAN TxErr/RxErr notifications will appear here.")
                        .small()
                        .color(AppColors::text_muted(dark_mode)),
                );
            });
            return;
        }

        egui::ScrollArea::vertical()
            .id_salt("console_log_scroll")
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entry in filtered {
                    render_log_row(entry, dark_mode, ui);
                }
            });
    });
}

fn render_log_row(entry: &ConsoleLogEntry, dark_mode: bool, ui: &mut egui::Ui) {
    let (badge, color) = match entry.kind {
        ConsoleLogKind::ScriptPrint => ("[PRINT]", AppColors::dbc_name(dark_mode)),
        ConsoleLogKind::ScriptError => ("[ERROR]", AppColors::stop_coral(dark_mode)),
        ConsoleLogKind::CanRxErr => ("[RxErr]", AppColors::stop_coral(dark_mode)),
        ConsoleLogKind::CanTxErr => ("[TxErr]", AppColors::stop_coral(dark_mode)),
        ConsoleLogKind::HardwareError => ("[HW]", AppColors::stop_coral(dark_mode)),
        ConsoleLogKind::FaultInjection => ("[FAULT]", Color32::from_rgb(255, 183, 77)),
    };
    let is_error = matches!(
        entry.kind,
        ConsoleLogKind::ScriptError
            | ConsoleLogKind::CanRxErr
            | ConsoleLogKind::CanTxErr
            | ConsoleLogKind::HardwareError
    );
    let message_color = if is_error {
        AppColors::stop_coral(dark_mode)
    } else {
        AppColors::text_primary(dark_mode)
    };

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("[{:>8.4}s]", entry.timestamp_sec))
                .monospace()
                .color(AppColors::timestamp(dark_mode)),
        );
        ui.label(RichText::new(badge).monospace().strong().color(color));
        ui.label(
            RichText::new(format!("{}:", entry.source))
                .monospace()
                .strong()
                .color(if is_error {
                    color
                } else {
                    AppColors::text_muted(dark_mode)
                }),
        );
        ui.label(
            RichText::new(&entry.message)
                .monospace()
                .color(message_color),
        );
    });
}
