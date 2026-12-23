mod filter_sidebar;
mod graph;
mod table;
mod toolbar;

use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, RichText};

use super::theme::{self, AppColors};
use super::{PcanProFdApp, TraceUiState};
use crate::state::{ChannelProtocol, SharedStats};

pub fn render_trace_with_filter(app: &mut PcanProFdApp, ui: &mut egui::Ui) {
    let (mut show_can1, mut show_can2, dbc1_name, dbc2_name, protocol1, protocol2, dark_mode) = {
        let guard = app.trace_ui.lock().unwrap();
        (
            guard.show_can1_window,
            guard.show_can2_window,
            guard.dbc_can1.loaded_file_name.clone(),
            guard.dbc_can2.loaded_file_name.clone(),
            app.can1_protocol,
            app.can2_protocol,
            guard.dark_mode,
        )
    };

    render_launcher_bar(
        app,
        &mut show_can1,
        &mut show_can2,
        protocol1,
        protocol2,
        dbc1_name.as_deref(),
        dbc2_name.as_deref(),
        ui,
    );
    render_popup_hint(ui);

    let ctx = ui.ctx().clone();
    if show_can1 {
        show_trace_popup_window(
            &ctx,
            1,
            "popup_trace_can1",
            format!("Trace — {} 1 (Ch A)", protocol1.label()),
            protocol1,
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
            format!("Trace — {} 2 (Ch B)", protocol2.label()),
            protocol2,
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

fn render_launcher_bar(
    app: &mut PcanProFdApp,
    show_can1: &mut bool,
    show_can2: &mut bool,
    protocol1: ChannelProtocol,
    protocol2: ChannelProtocol,
    dbc1_name: Option<&str>,
    dbc2_name: Option<&str>,
    ui: &mut egui::Ui,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Popup Windows:").strong());

        if ui
            .toggle_value(
                show_can1,
                format!("🗗 Trace — {} 1 (Ch A)", protocol1.label()),
            )
            .changed()
        {
            app.trace_ui.lock().unwrap().show_can1_window = *show_can1;
        }
        render_dbc_badge(ui, dbc1_name);

        ui.separator();

        if ui
            .toggle_value(
                show_can2,
                format!("🗗 Trace — {} 2 (Ch B)", protocol2.label()),
            )
            .changed()
        {
            app.trace_ui.lock().unwrap().show_can2_window = *show_can2;
        }
        render_dbc_badge(ui, dbc2_name);

        ui.separator();

        if let Ok(mut tx_guard) = app.stats.tx_list.lock() {
            ui.toggle_value(&mut tx_guard.show_tx_window, "📡 TX Generator (IG)");
        }

        if let Ok(mut script) = app.script.lock() {
            ui.toggle_value(&mut script.show_window, "🐍 Python Script");
        }

        if let Ok(mut diag_guard) = app.stats.diagnostics.lock() {
            ui.toggle_value(&mut diag_guard.show_window, "🩺 Diagnostics (CDD)");
        }

        if ui.button("📈 Add Graph").clicked() {
            if let Ok(mut trace_guard) = app.trace_ui.lock() {
                graph::add_graph_window(&mut trace_guard);
            }
        }

        ui.separator();

        if ui.button("💾 Export Combined").clicked() {
            toolbar::export_combined_traces(&app.stats, &app.trace_ui);
        }

        if ui.button("🗑 Clear All Traces").clicked() {
            if let Ok(mut trace) = app.stats.trace_frames.lock() {
                trace.clear();
            }
            if let Ok(mut guard) = app.trace_ui.lock() {
                guard.expanded_rows.clear();
                if guard.paused_can1 {
                    guard.paused_frames_can1 = Some(Vec::new());
                }
                if guard.paused_can2 {
                    guard.paused_frames_can2 = Some(Vec::new());
                }
            }
        }
    });
}

fn render_dbc_badge(ui: &mut egui::Ui, dbc_name: Option<&str>) {
    if let Some(name) = dbc_name {
        ui.label(RichText::new(format!("[{name}]")).color(AppColors::DBC_NAME));
    }
}

fn render_popup_hint(ui: &mut egui::Ui) {
    ui.separator();
    ui.vertical_centered(|ui| {
        ui.add_space(32.0);
        ui.label(
            RichText::new(
                "Channel traces, signal graphs, TX Generator, Python Sequencer, and Diagnostics (CDD) open as separate OS popup windows.\n\
                Load an independent .dbc file in CAN trace windows.",
            )
            .color(AppColors::TEXT_MUTED),
        );
    });
}

fn show_trace_popup_window(
    ctx: &egui::Context,
    channel: u8,
    viewport_id: &'static str,
    title: String,
    protocol: ChannelProtocol,
    dark_mode: bool,
    stats: Arc<SharedStats>,
    trace_ui: Arc<Mutex<TraceUiState>>,
) {
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(viewport_id),
        egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([860.0, 540.0]),
        move |popup_ctx, _class| {
            theme::apply_theme(popup_ctx, dark_mode);
            if stats.is_running.load(Ordering::Relaxed) {
                popup_ctx.request_repaint_after(Duration::from_millis(50));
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
        dbc_error,
        expanded_rows,
        paused_can1,
        paused_can2,
        paused_frames_can1,
        paused_frames_can2,
        ..
    } = &mut *ui_guard;

    let (filter, dbc, paused, paused_frames) = if channel == 1 {
        (filter_can1, dbc_can1, paused_can1, paused_frames_can1)
    } else {
        (filter_can2, dbc_can2, paused_can2, paused_frames_can2)
    };

    egui::TopBottomPanel::top(format!("popup_toolbar_ch_{channel}")).show(ctx, |ui| {
        toolbar::render_popup_toolbar(
            channel,
            protocol,
            filter,
            dbc,
            dbc_error,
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
            .show(ctx, |ui| {
                filter_sidebar::render_filter_sidebar(filter, dbc, channel, expanded_rows, ui);
            });
    }

    egui::CentralPanel::default().show(ctx, |ui| {
        table::render_channel_table(
            channel,
            filter,
            stats,
            dbc,
            paused_frames.as_deref(),
            expanded_rows,
            ui,
        );
    });
}
