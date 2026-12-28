mod filter_sidebar;
mod graph;
mod table;
mod toolbar;

use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, RichText, Stroke};

use super::theme::{self, AppColors};
use super::{PcanProFdApp, TraceUiState};
use crate::filter::SidebarView;
use crate::state::{ChannelProtocol, SharedStats};

const POPUP_REPAINT_INTERVAL: Duration = Duration::from_millis(50);
const POPUP_DEFAULT_SIZE: [f32; 2] = [860.0, 540.0];

// ============================================================================
// Public Entry Point
// ============================================================================

pub fn render_trace_with_filter(app: &mut PcanProFdApp, ui: &mut egui::Ui) {
    let (mut show_can1, mut show_can2, dbc1_name, dbc2_name, ldf1_name, ldf2_name, dark_mode) = {
        let guard = app.trace_ui.lock().unwrap();
        (
            guard.show_can1_window,
            guard.show_can2_window,
            guard.dbc_can1.loaded_file_name.clone(),
            guard.dbc_can2.loaded_file_name.clone(),
            guard.ldf_can1.loaded_file_name.clone(),
            guard.ldf_can2.loaded_file_name.clone(),
            guard.dark_mode,
        )
    };

    render_launcher_bar(
        app,
        &mut show_can1,
        &mut show_can2,
        dbc1_name.as_deref(),
        dbc2_name.as_deref(),
        ldf1_name.as_deref(),
        ldf2_name.as_deref(),
        ui,
    );

    ui.add_space(6.0);
    render_popup_hint(ui);

    let ctx = ui.ctx().clone();
    if show_can1 {
        show_trace_popup_window(
            &ctx,
            1,
            "popup_trace_can1",
            app.can1_protocol,
            dark_mode,
            Arc::clone(&app.stats),
            Arc::clone(&app.trace_ui),
        );
    }

    if show_can2 {
        show_trace_popup_window(
            &ctx,
            2,
            "popup_trace_can2",
            app.can2_protocol,
            dark_mode,
            Arc::clone(&app.stats),
            Arc::clone(&app.trace_ui),
        );
    }

    graph::render_graph_windows(
        &ctx,
        Arc::clone(&app.stats),
        Arc::clone(&app.trace_ui),
        dark_mode,
        app.stats.is_running.load(Ordering::Relaxed),
    );
}

// ============================================================================
// Launcher Bar (Grouped Sections)
// ============================================================================

fn render_launcher_bar(
    app: &mut PcanProFdApp,
    show_can1: &mut bool,
    show_can2: &mut bool,
    dbc1_name: Option<&str>,
    dbc2_name: Option<&str>,
    ldf1_name: Option<&str>,
    ldf2_name: Option<&str>,
    ui: &mut egui::Ui,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);

        // Row 1: Trace channels & Tools
        ui.horizontal_wrapped(|ui| {
            render_group_box(ui, "Trace channels", |ui| {
                render_channel_toggle(
                    ui,
                    1,
                    app.can1_protocol,
                    show_can1,
                    dbc1_name,
                    ldf1_name,
                    &app.trace_ui,
                );
                render_channel_toggle(
                    ui,
                    2,
                    app.can2_protocol,
                    show_can2,
                    dbc2_name,
                    ldf2_name,
                    &app.trace_ui,
                );
            });

            render_group_box(ui, "Tools", |ui| {
                if let Ok(mut tx_guard) = app.stats.tx_list.lock() {
                    ui.toggle_value(&mut tx_guard.show_tx_window, "📡 TX Generator (IG)");
                }
                if let Ok(mut lin_guard) = app.stats.lin_list.lock() {
                    ui.toggle_value(&mut lin_guard.show_lin_window, "🔌 LIN Generator (IG)");
                }
                if let Ok(mut script) = app.script.lock() {
                    ui.toggle_value(&mut script.show_window, "🐍 Python Script");
                }
                if let Ok(mut diag_guard) = app.stats.diagnostics.lock() {
                    ui.toggle_value(&mut diag_guard.show_window, "🩺 Diagnostics (CDD)");
                }
                let (mut show_console, err_count) = {
                    let show = app.trace_ui.lock().unwrap().show_console_window;
                    let errs = app
                        .stats
                        .console_logs
                        .lock()
                        .map(|logs| {
                            logs.iter()
                                .filter(|e| {
                                    matches!(
                                        e.kind,
                                        crate::state::ConsoleLogKind::CanRxErr
                                            | crate::state::ConsoleLogKind::CanTxErr
                                    )
                                })
                                .count()
                        })
                        .unwrap_or(0);
                    (show, errs)
                };
                let console_label = if err_count > 0 {
                    RichText::new(format!("🖥 Console Log ({err_count} Err)"))
                        .color(AppColors::STOP_CORAL)
                        .strong()
                } else {
                    RichText::new("🖥 Console Log")
                };
                if ui.toggle_value(&mut show_console, console_label).changed() {
                    app.trace_ui.lock().unwrap().show_console_window = show_console;
                }
                ui.separator();
                if ui.button("🧪 UDS Test Suite").clicked() {
                    app.show_test_suite_window = true;
                }
                if ui.button("📈 Add Graph").clicked() {
                    if let Ok(mut trace_guard) = app.trace_ui.lock() {
                        graph::add_graph_window(&mut trace_guard);
                    }
                }
            });
        });

        // Row 2: Actions (normal left-to-right, compact height)
        ui.horizontal(|ui| {
            // Group 3: Global Trace Actions
            render_group_box(ui, "Actions", |ui| {
                if ui.button("💾 Export Combined").clicked() {
                    toolbar::export_combined_traces(&app.stats, &app.trace_ui);
                }

                let confirm_id = ui.make_persistent_id("confirm_clear_all_traces");
                let is_confirming =
                    ui.memory(|mem| mem.data.get_temp::<bool>(confirm_id).unwrap_or(false));

                if is_confirming {
                    let confirm_btn = egui::Button::new(
                        RichText::new("⚠ Confirm Clear?")
                            .color(egui::Color32::WHITE)
                            .strong(),
                    )
                    .fill(AppColors::STOP_CORAL);

                    if ui.add(confirm_btn).clicked() {
                        clear_all_traces(&app.stats, &app.trace_ui);
                        ui.memory_mut(|mem| mem.data.remove::<bool>(confirm_id));
                    }

                    if ui.button("X").on_hover_text("Cancel").clicked() {
                        ui.memory_mut(|mem| mem.data.remove::<bool>(confirm_id));
                    }
                } else {
                    let clear_label = RichText::new("🗑 Clear All").color(AppColors::STOP_CORAL);
                    if ui.button(clear_label).clicked() {
                        ui.memory_mut(|mem| mem.data.insert_temp(confirm_id, true));
                    }
                }
            });
        });
    });
}

/// Renders a subtle bordered container with a muted header label to visually group controls.
fn render_group_box(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let visuals = ui.visuals();
    egui::Frame::group(ui.style())
        .fill(visuals.faint_bg_color) // Subtle card background contrast
        .inner_margin(egui::Margin::symmetric(10, 6))
        .corner_radius(6.0)
        .stroke(Stroke::new(
            1.0_f32,
            visuals.widgets.noninteractive.bg_stroke.color,
        ))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new(title.to_uppercase()) // Cleaner badge-style header
                        .size(10.5)
                        .strong()
                        .color(AppColors::TEXT_MUTED),
                );
                ui.add_space(2.0);
                add_contents(ui);
            });
        });
}

fn render_channel_toggle(
    ui: &mut egui::Ui,
    channel: u8,
    protocol: ChannelProtocol,
    is_open: &mut bool,
    dbc_name: Option<&str>,
    ldf_name: Option<&str>,
    trace_ui: &Mutex<TraceUiState>,
) {
    let ch_letter = if channel == 1 { 'A' } else { 'B' };
    let label = format!("🗗 {} {channel} (Ch {ch_letter})", protocol.label());

    if ui.toggle_value(is_open, label).changed() {
        let mut guard = trace_ui.lock().unwrap();
        if channel == 1 {
            guard.show_can1_window = *is_open;
        } else {
            guard.show_can2_window = *is_open;
        }
    }

    if protocol == ChannelProtocol::Can {
        if let Some(name) = dbc_name {
            ui.label(
                RichText::new(format!("[{name}]"))
                    .small()
                    .color(AppColors::DBC_NAME),
            );
        }
    } else {
        if let Some(name) = ldf_name {
            ui.label(
                RichText::new(format!("[{name}]"))
                    .small()
                    .color(AppColors::DBC_NAME),
            );
        }
    }
}

fn clear_all_traces(stats: &SharedStats, trace_ui: &Mutex<TraceUiState>) {
    // Lock `trace_ui` before `stats` to match the lock order in popup rendering
    if let Ok(mut guard) = trace_ui.lock() {
        guard.expanded_rows.clear();
        if guard.paused_can1 {
            guard.paused_frames_can1 = Some(Vec::new());
        }
        if guard.paused_can2 {
            guard.paused_frames_can2 = Some(Vec::new());
        }
    }
    if let Ok(mut trace) = stats.trace_frames.lock() {
        trace.clear();
    }
}

// ============================================================================
// Empty State / Hint View
// ============================================================================

fn render_popup_hint(ui: &mut egui::Ui) {
    ui.separator();
    ui.vertical_centered(|ui| {
        ui.add_space(60.0);
        ui.label(
            RichText::new("PCAN Pro FD Analysis")
                .strong()
                .size(26.0)
                .color(AppColors::RX_BADGE),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new("Multi-Window Trace & Analysis Workspace")
                .size(15.0)
                .color(AppColors::TEXT_MUTED),
        );
        ui.add_space(20.0);
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::symmetric(28, 18))
            .corner_radius(12.0)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(
                            "Open a channel trace, signal graph, TX Generator, Python Sequencer, or Diagnostics (CDD)\n\
                            from the launcher bar above. Each opens as its own OS popup window.\n\
                            Load an independent .dbc file directly inside each CAN trace window.",
                        )
                        .color(AppColors::TEXT_MUTED),
                    );
                });
            });
        ui.add_space(12.0);
        ui.label(
            RichText::new("Tip: toggle a channel above to start capturing frames.")
                .small()
                .italics()
                .color(AppColors::TEXT_MUTED),
        );
    });
}

// ============================================================================
// Popup OS Viewport Windows
// ============================================================================

fn show_trace_popup_window(
    ctx: &egui::Context,
    channel: u8,
    viewport_id: &'static str,
    protocol: ChannelProtocol,
    dark_mode: bool,
    stats: Arc<SharedStats>,
    trace_ui: Arc<Mutex<TraceUiState>>,
) {
    let ch_letter = if channel == 1 { 'A' } else { 'B' };
    let title = format!("Trace — {} {channel} (Ch {ch_letter})", protocol.label());

    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(viewport_id),
        egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(POPUP_DEFAULT_SIZE),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);

            if stats.is_running.load(Ordering::Relaxed) {
                popup_ctx.request_repaint_after(POPUP_REPAINT_INTERVAL);
            }

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                let mut guard = trace_ui.lock().unwrap();
                if channel == 1 {
                    guard.show_can1_window = false;
                } else {
                    guard.show_can2_window = false;
                }
            }

            render_popup_contents(channel, protocol, &stats, &trace_ui, popup_ctx);
        },
    );
}

fn render_popup_contents(
    channel: u8,
    protocol: ChannelProtocol,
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
        arxml_can1,
        arxml_can2,
        ldf_can1,
        ldf_can2,
        dbc_error,
        ldf_error,
        arxml_error,
        expanded_rows,
        paused_can1,
        paused_can2,
        paused_frames_can1,
        paused_frames_can2,
        ..
    } = &mut *ui_guard;

    let (filter, dbc, arxml_db, ldf_db, paused, paused_frames) = if channel == 1 {
        (
            filter_can1,
            dbc_can1,
            arxml_can1,
            ldf_can1,
            paused_can1,
            paused_frames_can1,
        )
    } else {
        (
            filter_can2,
            dbc_can2,
            arxml_can2,
            ldf_can2,
            paused_can2,
            paused_frames_can2,
        )
    };

    egui::TopBottomPanel::top(format!("popup_toolbar_ch_{channel}")).show(ctx, |ui| {
        toolbar::render_popup_toolbar(
            channel,
            protocol,
            filter,
            dbc,
            arxml_db,
            ldf_db,
            dbc_error,
            ldf_error,
            arxml_error,
            expanded_rows,
            paused,
            paused_frames,
            stats,
            ui,
        );
    });

    if filter.sidebar_open {
        egui::SidePanel::left(format!("popup_filter_sidebar_ch_{channel}"))
            .resizable(true)
            .default_width(220.0)
            .min_width(180.0)
            .show(ctx, |ui| match filter.sidebar_view {
                SidebarView::Inspector => {
                    filter_sidebar::render_inspector_sidebar(filter, dbc, ldf_db, ui)
                }
                SidebarView::Filter => {
                    filter_sidebar::render_filter_sidebar(filter, dbc, channel, expanded_rows, ui)
                }
            });
    }

    egui::CentralPanel::default().show(ctx, |ui| {
        table::render_channel_table(
            channel,
            filter,
            stats,
            dbc,
            ldf_db,
            paused_frames.as_deref(),
            expanded_rows,
            ui,
        );
    });
}
