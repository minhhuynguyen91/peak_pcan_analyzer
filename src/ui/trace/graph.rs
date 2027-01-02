use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use egui_plot::{Line, Plot, PlotPoint, PlotPoints, Points, Text, VLine};

use super::super::theme::{self, AppColors};
use super::super::{
    GraphScaledCache, GraphScaledCacheKey, GraphSeries, GraphSignalSelection, GraphWindowState,
    MessageSignalGroup, PlotStyle, ScaledSeriesData, TraceUiState,
};
use crate::dbc::{DbcDatabase, DbcSignalInfo};
use crate::filter::{TraceEventKind, TraceFrame, TraceProtocol};
use crate::state::SharedStats;

struct ScaledSeries<'a> {
    series: &'a GraphSeries,
    unit: &'a str,
    points: &'a [[f64; 2]],
    t0: f64,
    t1: f64,
    min: f64,
    max: f64,
    is_discrete: bool,
    style: PlotStyle,
}

/// Builds owned scaled data for each series; the UI caches this keyed on the
/// series/selection/DBC versions so marker/hover repaints do not copy points.
fn compute_scaled_series(
    series: &[GraphSeries],
    signals: &[GraphSignalSelection],
    cat1: &[DbcSignalInfo],
    cat2: &[DbcSignalInfo],
) -> Vec<ScaledSeriesData> {
    series
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let unit = signals
                .get(idx)
                .map(|s| find_signal_unit(s, cat1, cat2))
                .unwrap_or_default();
            let is_discrete = !item.value_labels.is_empty();
            let (t0, t1) = series_time_bounds(&item.points).unwrap_or((0.0, 0.0));

            let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
            for &[_, y] in &item.points {
                min = min.min(y);
                max = max.max(y);
            }
            for &(val, _) in &item.value_labels {
                min = min.min(val);
                max = max.max(val);
            }

            let usable = 1.0 - 2.0 * Y_PAD_FRAC;
            let points = if !min.is_finite() || !max.is_finite() {
                Vec::new()
            } else if (max - min).abs() <= f64::EPSILON {
                item.points.iter().map(|&[x, _]| [x - t0, 0.5]).collect()
            } else {
                let span = max - min;
                item.points
                    .iter()
                    .map(|&[x, y]| [x - t0, Y_PAD_FRAC + ((y - min) / span) * usable])
                    .collect()
            };

            let style = signals.get(idx).map(|s| s.style).unwrap_or_default();

            ScaledSeriesData {
                unit,
                points,
                t0,
                t1,
                min,
                max,
                is_discrete,
                style,
            }
        })
        .collect()
}

fn scaled_selection_signature(signals: &[GraphSignalSelection]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for signal in signals {
        signal.channel.hash(&mut hasher);
        signal.id.hash(&mut hasher);
        signal.is_extended.hash(&mut hasher);
        signal.message_name.hash(&mut hasher);
        signal.signal_name.hash(&mut hasher);
        signal.style.hash(&mut hasher);
    }
    hasher.finish()
}

const MAX_GRAPH_POINTS: usize = 4_000;
/// Incremental decimation trigger (hysteresis above the nominal point cap).
const GRAPH_DECIMATE_TRIGGER_POINTS: usize = MAX_GRAPH_POINTS + MAX_GRAPH_POINTS / 4;
const MARKER_GRAB_RADIUS_PX: f32 = 8.0;
const Y_AXIS_STRIP_WIDTH: f32 = 58.0;
const Y_PAD_FRAC: f64 = 0.05; // 5% top/bottom margin so peaks & enum labels don't clip
const COLOR_T1: Color32 = Color32::from_rgb(245, 165, 35);
const COLOR_T2: Color32 = Color32::from_rgb(30, 195, 220);

const SIGNAL_COLORS: [Color32; 10] = [
    Color32::from_rgb(35, 95, 185), // Deep Blue (like EngSpeed)
    Color32::from_rgb(165, 45, 45), // Crimson Red (like CarSpeed)
    Color32::from_rgb(40, 135, 55), // Forest Green (like Gear)
    Color32::from_rgb(190, 75, 145),
    Color32::from_rgb(210, 125, 25),
    Color32::from_rgb(126, 94, 190),
    Color32::from_rgb(25, 150, 155),
    Color32::from_rgb(185, 91, 52),
    Color32::from_rgb(70, 145, 105),
    Color32::from_rgb(120, 120, 140),
];

pub(super) fn add_graph_window(trace_ui: &mut TraceUiState) {
    let id = trace_ui.next_graph_window_id;
    trace_ui.next_graph_window_id = id.wrapping_add(1).max(1);
    trace_ui.graph_windows.push(GraphWindowState {
        id,
        title: format!("Signal Graph {id}"),
        signal_search: String::new(),
        signals: Vec::new(),
        paused: false,
        paused_series: None,
        collected_series: None,
        collected_frame_count: 0,
        collected_last_timestamp: 0.0,
        collected_signals: Vec::new(),
        collected_version: 0,
        collected_dbc_generation: (0, 0),
        collected_message_groups: None,
        scaled_cache: None,
        measure_time_enabled: false,
        time_markers: [None, None],
    });
}

pub(super) fn render_graph_windows(
    ctx: &egui::Context,
    stats: Arc<SharedStats>,
    trace_ui: Arc<Mutex<TraceUiState>>,
    dark_mode: bool,
) {
    let windows = match trace_ui.lock() {
        Ok(state) => state
            .graph_windows
            .iter()
            .map(|window| {
                let title = if window.title.trim().is_empty() {
                    format!("Signal Graph {}", window.id)
                } else {
                    window.title.clone()
                };
                (window.id, title)
            })
            .collect::<Vec<_>>(),
        Err(_) => return,
    };

    for (id, title) in windows {
        let stats = Arc::clone(&stats);
        let trace_ui = Arc::clone(&trace_ui);
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(("signal_graph", id)),
            egui::ViewportBuilder::default()
                .with_title(title)
                .with_inner_size([1_140.0, 680.0]),
            move |popup_ctx, _class| {
                theme::apply_theme(popup_ctx, dark_mode);

                if popup_ctx.input(|input| input.viewport().close_requested()) {
                    if let Ok(mut state) = trace_ui.lock() {
                        state.graph_windows.retain(|window| window.id != id);
                    }
                    return;
                }

                render_graph_contents(id, &stats, &trace_ui, popup_ctx, dark_mode);
            },
        );
    }
}

fn find_signal_unit(
    signal: &GraphSignalSelection,
    cat1: &[DbcSignalInfo],
    cat2: &[DbcSignalInfo],
) -> String {
    let catalog = if signal.channel == 1 { cat1 } else { cat2 };
    catalog
        .iter()
        .find(|info| {
            info.id == signal.id
                && info.is_extended == signal.is_extended
                && info.signal_name == signal.signal_name
        })
        .map(|info| info.unit.clone())
        .unwrap_or_default()
}

fn series_time_bounds(points: &[[f64; 2]]) -> Option<(f64, f64)> {
    let mut t0 = f64::INFINITY;
    let mut t1 = f64::NEG_INFINITY;
    for &[x, _] in points {
        if x.is_finite() {
            t0 = t0.min(x);
            t1 = t1.max(x);
        }
    }
    if t0.is_finite() && t1.is_finite() {
        Some((t0, t1))
    } else {
        None
    }
}

fn value_to_norm_y(val: f64, min: f64, max: f64) -> f64 {
    if !min.is_finite() || !max.is_finite() || (max - min).abs() <= f64::EPSILON {
        0.5
    } else {
        let usable = 1.0 - 2.0 * Y_PAD_FRAC;
        Y_PAD_FRAC + ((val - min) / (max - min)) * usable
    }
}

fn norm_y_to_value(norm_y: f64, min: f64, max: f64) -> f64 {
    if !min.is_finite() || !max.is_finite() || (max - min).abs() <= f64::EPSILON {
        min
    } else {
        let usable = 1.0 - 2.0 * Y_PAD_FRAC;
        min + ((norm_y - Y_PAD_FRAC) / usable) * (max - min)
    }
}

fn render_graph_contents(
    id: u64,
    stats: &SharedStats,
    trace_ui: &Mutex<TraceUiState>,
    ctx: &egui::Context,
    dark_mode: bool,
) {
    let Ok(mut state) = trace_ui.lock() else {
        return;
    };
    let Some(window_index) = state
        .graph_windows
        .iter()
        .position(|window| window.id == id)
    else {
        return;
    };
    let TraceUiState {
        graph_windows,
        dbc_can1,
        dbc_can2,
        dbc_can1_catalog,
        dbc_can1_catalog_generation,
        dbc_can2_catalog,
        dbc_can2_catalog_generation,
        ..
    } = &mut *state;
    let dbc_gen1 = dbc_can1.generation();
    if *dbc_can1_catalog_generation != dbc_gen1 {
        *dbc_can1_catalog = dbc_can1.signal_catalog();
        *dbc_can1_catalog_generation = dbc_gen1;
    }
    let dbc_gen2 = dbc_can2.generation();
    if *dbc_can2_catalog_generation != dbc_gen2 {
        *dbc_can2_catalog = dbc_can2.signal_catalog();
        *dbc_can2_catalog_generation = dbc_gen2;
    }
    let graph = &mut graph_windows[window_index];
    let catalog_can1: &[DbcSignalInfo] = dbc_can1_catalog;
    let catalog_can2: &[DbcSignalInfo] = dbc_can2_catalog;
    let dbc_generation = (dbc_gen1, dbc_gen2);
    if !graph.paused || graph.paused_series.is_none() {
        if graph.collected_dbc_generation != dbc_generation {
            // Force a full rebuild so DBC enum labels refresh on reload.
            graph.collected_frame_count = usize::MAX;
            graph.collected_dbc_generation = dbc_generation;
        }
        if ensure_graph_series_cached(
            stats,
            &graph.signals,
            &mut graph.collected_signals,
            &mut graph.collected_series,
            &mut graph.collected_frame_count,
            &mut graph.collected_last_timestamp,
            &mut graph.collected_message_groups,
            dbc_can1,
            dbc_can2,
        ) {
            graph.collected_version = graph.collected_version.wrapping_add(1);
        }
    }
    if graph.paused && graph.paused_series.is_none() {
        graph.paused_series = Some(graph.collected_series.clone().unwrap_or_default());
    }

    let drag_state_id = egui::Id::new(("graph_marker_drag", id));
    let hover_state_id = egui::Id::new(("graph_marker_hover", id));
    let help_state_id = egui::Id::new(("graph_controls_help_open", id));
    let mut dragging_marker: Option<usize> = ctx.data(|d| d.get_temp::<usize>(drag_state_id));
    let prev_hovered_marker: Option<usize> = ctx.data(|d| d.get_temp::<usize>(hover_state_id));
    let mut show_controls_help: bool = ctx
        .data(|d| d.get_temp::<bool>(help_state_id))
        .unwrap_or(false);

    let mut pause_clicked = false;
    let mut clear_time_markers = false;
    let mut fit_view_clicked = false;

    if !ctx.wants_keyboard_input() {
        ctx.input(|input| {
            if input.key_pressed(egui::Key::Space) {
                pause_clicked = true;
            }
            if input.key_pressed(egui::Key::F) {
                fit_view_clicked = true;
            }
            if input.key_pressed(egui::Key::M) {
                graph.measure_time_enabled = !graph.measure_time_enabled;
            }
            if input.key_pressed(egui::Key::Escape) && graph.time_markers[0].is_some() {
                clear_time_markers = true;
            }
        });
    }

    egui::TopBottomPanel::top(format!("graph_title_bar_{id}")).show(ctx, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Graph title:");
            ui.add(
                egui::TextEdit::singleline(&mut graph.title)
                    .desired_width(210.0)
                    .hint_text("Enter a graph window title"),
            );
            let pause_label = if graph.paused {
                "▶ Resume [Space]"
            } else {
                "⏸ Pause [Space]"
            };
            if ui
                .add(egui::Button::new(pause_label).selected(graph.paused))
                .on_hover_text("Pause or resume updates (Shortcut: Space)")
                .clicked()
            {
                pause_clicked = true;
            }

            if ui
                .button("⛶ Fit View [F]")
                .on_hover_text("Reset zoom to fit all signal points (Shortcut: F or Double-Click)")
                .clicked()
            {
                fit_view_clicked = true;
            }

            ui.separator();
            ui.label("Style:");
            for style in PlotStyle::ALL {
                let all_match =
                    !graph.signals.is_empty() && graph.signals.iter().all(|s| s.style == style);
                if ui.selectable_label(all_match, style.label()).clicked() {
                    for signal in &mut graph.signals {
                        signal.style = style;
                    }
                }
            }

            ui.separator();
            ui.checkbox(&mut graph.measure_time_enabled, "📏 Measure Δt [M]")
                .on_hover_text(
                    "Click the graph twice to place T1/T2 markers, then drag either line or tab.",
                );

            if let Some((t1, t2, delta)) = time_measurement(graph.time_markers) {
                ui.label(
                    RichText::new(format!("T1: {t1:.4}s"))
                        .strong()
                        .color(COLOR_T1),
                );
                ui.label(
                    RichText::new(format!("T2: {t2:.4}s"))
                        .strong()
                        .color(COLOR_T2),
                );
                ui.strong(format!("Δt: {delta:.6}s ({:.3} ms)", delta * 1_000.0));
            } else if let Some(t1) = graph.time_markers[0] {
                ui.label(
                    RichText::new(format!("T1: {t1:.4}s"))
                        .strong()
                        .color(COLOR_T1),
                );
            }

            if graph.time_markers[0].is_some()
                && ui
                    .button("Clear [Esc]")
                    .on_hover_text("Remove T1 and T2 markers (Shortcut: Esc)")
                    .clicked()
            {
                clear_time_markers = true;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new("⌨ Controls & Shortcuts").selected(show_controls_help))
                    .on_hover_text("Show or hide full mouse and keyboard guide")
                    .clicked()
                {
                    show_controls_help = !show_controls_help;
                }
            });
        });
    });

    ctx.data_mut(|d| d.insert_temp(help_state_id, show_controls_help));

    if clear_time_markers {
        graph.time_markers = [None, None];
        dragging_marker = None;
    }
    if pause_clicked {
        if graph.paused {
            set_graph_paused(graph, false, &[]);
            if ensure_graph_series_cached(
                stats,
                &graph.signals,
                &mut graph.collected_signals,
                &mut graph.collected_series,
                &mut graph.collected_frame_count,
                &mut graph.collected_last_timestamp,
                &mut graph.collected_message_groups,
                dbc_can1,
                dbc_can2,
            ) {
                graph.collected_version = graph.collected_version.wrapping_add(1);
            }
        } else {
            let current = graph.collected_series.as_deref().unwrap_or(&[]).to_vec();
            set_graph_paused(graph, true, &current);
        }
    }

    struct SignalSidebarSummary {
        color: Color32,
        latest_value: String,
        t1_text: Option<String>,
        t2_text: Option<String>,
        dy_text: Option<String>,
    }

    let signal_summaries: Vec<SignalSidebarSummary> = {
        let series_slice: &[GraphSeries] = if graph.paused {
            graph.paused_series.as_deref().unwrap_or(&[])
        } else {
            graph.collected_series.as_deref().unwrap_or(&[])
        };
        graph
            .signals
            .iter()
            .enumerate()
            .filter_map(|(index, _)| {
                let s = series_slice.get(index)?;
                let time_bounds = series_time_bounds(&s.points);
                let y1 = time_bounds.and_then(|(t0, _)| {
                    graph.time_markers[0].and_then(|t| sample_value_at_time(&s.points, t + t0))
                });
                let y2 = time_bounds.and_then(|(t0, _)| {
                    graph.time_markers[1].and_then(|t| sample_value_at_time(&s.points, t + t0))
                });
                let (t1_text, t2_text, dy_text) = match (y1, y2) {
                    (Some(v1), Some(v2)) => (
                        Some(format_signal_sample(v1, &s.value_labels)),
                        Some(format_signal_sample(v2, &s.value_labels)),
                        Some(format!("{:+.3}", v2 - v1)),
                    ),
                    (Some(v1), None) => {
                        (Some(format_signal_sample(v1, &s.value_labels)), None, None)
                    }
                    _ => (None, None, None),
                };
                Some(SignalSidebarSummary {
                    color: s.color,
                    latest_value: s
                        .latest_value
                        .clone()
                        .unwrap_or_else(|| "No data".to_string()),
                    t1_text,
                    t2_text,
                    dy_text,
                })
            })
            .collect()
    };

    egui::SidePanel::left(format!("graph_signals_{id}"))
        .resizable(true)
        .default_width(340.0)
        .min_width(260.0)
        .show(ctx, |ui| {
            ui.heading("Signals");
            if graph.paused {
                ui.label(
                    RichText::new("⏸ Plot updates paused")
                        .strong()
                        .color(AppColors::tx_badge(dark_mode)),
                );
            }
            ui.separator();

            ui.label(RichText::new("Selected signals").strong());
            if graph.signals.is_empty() {
                ui.label(
                    RichText::new("Add signals from either CAN trace DBC below.")
                        .color(AppColors::text_muted(dark_mode)),
                );
            }

            let mut remove_index = None;
            for (index, signal) in graph.signals.iter_mut().enumerate() {
                let label = graph_signal_label(signal);
                let summary = signal_summaries.get(index);
                let value = summary
                    .map(|s| s.latest_value.as_str())
                    .unwrap_or("No data");

                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!graph.paused, egui::Button::new("✖"))
                            .clicked()
                        {
                            remove_index = Some(index);
                        }
                        if let Some(s) = summary {
                            ui.colored_label(s.color, "●");
                        }
                        egui::ComboBox::from_id_salt(("signal_style", id, index))
                            .selected_text(signal.style.label())
                            .width(92.0)
                            .show_ui(ui, |ui| {
                                for style in PlotStyle::ALL {
                                    ui.selectable_value(&mut signal.style, style, style.label());
                                }
                            });
                        ui.label(
                            RichText::new(label.clone()).color(AppColors::dbc_name(dark_mode)),
                        )
                        .on_hover_text(label);
                        ui.label(value);
                    });

                    if let Some(s) = summary {
                        match (&s.t1_text, &s.t2_text, &s.dy_text) {
                            (Some(s1), Some(s2), Some(dy)) => {
                                ui.horizontal_wrapped(|ui| {
                                    ui.add_space(24.0);
                                    ui.label(
                                        RichText::new(format!("T1: {s1}"))
                                            .small()
                                            .monospace()
                                            .color(COLOR_T1),
                                    );
                                    ui.label(
                                        RichText::new(format!("T2: {s2}"))
                                            .small()
                                            .monospace()
                                            .color(COLOR_T2),
                                    );
                                    ui.label(
                                        RichText::new(format!("ΔY: {dy}"))
                                            .small()
                                            .strong()
                                            .monospace(),
                                    );
                                });
                            }
                            (Some(s1), None, _) => {
                                ui.horizontal(|ui| {
                                    ui.add_space(24.0);
                                    ui.label(
                                        RichText::new(format!("T1: {s1}"))
                                            .small()
                                            .monospace()
                                            .color(COLOR_T1),
                                    );
                                });
                            }
                            _ => {}
                        }
                    }
                });
            }
            if let Some(index) = remove_index {
                graph.signals.remove(index);
            }

            ui.separator();
            ui.label(RichText::new("Add from DBC").strong());
            ui.add_enabled(
                !graph.paused,
                egui::TextEdit::singleline(&mut graph.signal_search)
                    .hint_text("Search messages and signals"),
            );
            let query = graph.signal_search.trim().to_ascii_lowercase();

            egui::ScrollArea::vertical().show(ui, |ui| {
                render_signal_catalog(ui, graph, 1, dbc_can1, catalog_can1, &query, dark_mode);
                render_signal_catalog(ui, graph, 2, dbc_can2, catalog_can2, &query, dark_mode);
            });
        });

    // High-visibility bordered keycap bar at the bottom of the window
    egui::TopBottomPanel::bottom(format!("graph_controls_bar_{id}"))
        .frame(
            egui::Frame::side_top_panel(ctx.style().as_ref())
                .inner_margin(egui::Margin::symmetric(10, 6)),
        )
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.spacing_mut().item_spacing.y = 4.0;
                render_keycap_hint(ui, "Left-Drag", "Pan");
                render_keycap_hint(ui, "Wheel", "Zoom Time (X)");
                render_keycap_hint(ui, "Shift + Wheel", "Zoom Value (Y)");
                render_keycap_hint(ui, "Ctrl/Cmd + Wheel", "Zoom Both");
                render_keycap_hint(ui, "Right-Drag", "Box Zoom");
                render_keycap_hint(ui, "Double-Click / F", "Fit All");
                render_keycap_hint(ui, "Space", "Pause");
                render_keycap_hint(ui, "M", "Measure Δt");
            });
        });

    egui::CentralPanel::default().show(ctx, |ui| {
        if show_controls_help {
            egui::Frame::group(ui.style())
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong("⌨ Graph Navigation & Measurement Guide");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("✖ Close").clicked() {
                                show_controls_help = false;
                                ctx.data_mut(|d| d.insert_temp(help_state_id, false));
                            }
                        });
                    });
                    ui.separator();
                    egui::Grid::new(format!("graph_help_grid_{id}"))
                        .num_columns(4)
                        .spacing([18.0, 6.0])
                        .show(ui, |ui| {
                            render_keycap_badge(ui, "Left-Drag");
                            ui.label("Pan around the graph");
                            render_keycap_badge(ui, "Space");
                            ui.label("Pause / Resume live updates");
                            ui.end_row();

                            render_keycap_badge(ui, "Mouse Wheel");
                            ui.label("Zoom Time axis (X) at cursor");
                            render_keycap_badge(ui, "F  /  Double-Click");
                            ui.label("Reset zoom to fit all data");
                            ui.end_row();

                            render_keycap_badge(ui, "Shift + Wheel");
                            ui.label("Zoom Value axis (Y) at cursor");
                            render_keycap_badge(ui, "M");
                            ui.label("Toggle Measure Δt marker placement");
                            ui.end_row();

                            render_keycap_badge(ui, "Ctrl/Cmd + Wheel");
                            ui.label("Zoom both X and Y axes together");
                            render_keycap_badge(ui, "Drag T1 / T2");
                            ui.label("Slide yellow/cyan lines or Marker Bar tabs");
                            ui.end_row();

                            render_keycap_badge(ui, "Right-Drag");
                            ui.label("Draw a box to zoom into an area");
                            render_keycap_badge(ui, "Esc");
                            ui.label("Clear T1 & T2 markers");
                            ui.end_row();
                        });
                });
            ui.add_space(4.0);
        }

        if graph.signals.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label("Add one or more signals from the CAN 1 or CAN 2 DBC.");
            });
            return;
        }

        if graph.measure_time_enabled || graph.time_markers[0].is_some() {
            egui::Frame::group(ui.style())
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let status_text = match (
                            graph.measure_time_enabled,
                            graph.time_markers[0],
                            graph.time_markers[1],
                        ) {
                            (true, None, _) => {
                                "📏 Measure Δt active: Click anywhere on the graph to place marker T1."
                            }
                            (true, Some(_), None) => {
                                "📏 T1 placed: Click again to place T2, or drag the yellow T1 line/tab."
                            }
                            (_, Some(_), Some(_)) => {
                                "↔ Drag T1 (yellow) or T2 (cyan) lines or Marker Bar tabs to measure Δt and ΔY."
                            }
                            (false, Some(_), None) => {
                                "↔ Drag T1 (yellow) to adjust, or enable Measure Δt [M] to place T2."
                            }
                            _ => "",
                        };
                        ui.label(RichText::new(status_text).small().strong());
                    });
                });
            ui.add_space(2.0);
        }

        let series_slice: &[GraphSeries] = if graph.paused {
            graph.paused_series.as_deref().unwrap_or(&[])
        } else {
            graph.collected_series.as_deref().unwrap_or(&[])
        };
        let scaled_key = GraphScaledCacheKey {
            data_version: graph.collected_version,
            paused: graph.paused,
            selection_signature: scaled_selection_signature(&graph.signals),
            dbc_generation_can1: dbc_gen1,
            dbc_generation_can2: dbc_gen2,
        };
        let cache_matches = graph
            .scaled_cache
            .as_ref()
            .is_some_and(|cache| cache.key == scaled_key);
        if !cache_matches {
            graph.scaled_cache = Some(GraphScaledCache {
                key: scaled_key,
                items: compute_scaled_series(
                    series_slice,
                    &graph.signals,
                    catalog_can1,
                    catalog_can2,
                ),
            });
        }
        let scaled_data = &graph.scaled_cache.as_ref().unwrap().items;
        let scaled: Vec<ScaledSeries<'_>> = series_slice
            .iter()
            .enumerate()
            .filter_map(|(idx, series)| {
                let data = scaled_data.get(idx)?;
                Some(ScaledSeries {
                    series,
                    unit: data.unit.as_str(),
                    points: &data.points,
                    t0: data.t0,
                    t1: data.t1,
                    min: data.min,
                    max: data.max,
                    is_discrete: data.is_discrete,
                    style: data.style,
                })
            })
            .collect();

        // Split axes like Vector CANoe: discrete/enum signals on the right, numeric signals on the left
        let mut left_axes: Vec<usize> = Vec::new();
        let mut right_axes: Vec<usize> = Vec::new();
        for (idx, item) in scaled.iter().enumerate() {
            if item.is_discrete && !left_axes.is_empty() {
                right_axes.push(idx);
            } else {
                left_axes.push(idx);
            }
        }
        // Keep left axes ordered outer-to-inner (first signal outermost on the left)
        left_axes.reverse();

        // Lookup map so hover tooltip unscales normalized Y and relative X back to real values/timestamps
        let meta_map: HashMap<String, (f64, f64, f64, f64, String, Vec<(f64, String)>)> = scaled
            .iter()
            .map(|item| {
                (
                    item.series.label.clone(),
                    (
                        item.t0,
                        item.t1,
                        item.min,
                        item.max,
                        item.unit.to_string(),
                        item.series.value_labels.clone(),
                    ),
                )
            })
            .collect();

        let total_avail = ui.available_rect_before_wrap();
        let marker_bar_h = 24.0;
        let left_strip_w = left_axes.len() as f32 * Y_AXIS_STRIP_WIDTH;
        let right_strip_w = right_axes.len() as f32 * Y_AXIS_STRIP_WIDTH;

        let plot_outer_rect = Rect::from_min_max(
            Pos2::new(total_avail.min.x + left_strip_w, total_avail.min.y),
            Pos2::new(
                (total_avail.max.x - right_strip_w).max(total_avail.min.x + left_strip_w + 120.0),
                (total_avail.max.y - marker_bar_h).max(total_avail.min.y + 120.0),
            ),
        );
        let marker_bar_rect = Rect::from_min_max(
            Pos2::new(plot_outer_rect.min.x, plot_outer_rect.max.y),
            Pos2::new(plot_outer_rect.max.x, total_avail.max.y),
        );

        let lock_plot_drag = dragging_marker.is_some() || prev_hovered_marker.is_some();
        let mut clicked_time = None;
        let mut current_hovered_marker = None;

        let plot = Plot::new(format!("signal_graph_plot_{id}"))
            .legend(egui_plot::Legend::default())
            .show_axes([true, false]) // Hide built-in single Y-axis; we draw dedicated per-signal Y-axes
            .allow_zoom(false)
            .allow_scroll(false)
            .allow_drag(!lock_plot_drag)
            .x_axis_label("Time (t - t0) [s]")
            .label_formatter(move |name, value| {
                if name.is_empty() {
                    return format!("t = {:.6} s", value.x);
                }
                if let Some((t0, t1, min, max, unit, labels)) = meta_map.get(name) {
                    let actual = norm_y_to_value(value.y, *min, *max);
                    let formatted = format_signal_sample(actual, labels);
                    let raw_t = t0 + value.x;
                    if unit.is_empty() {
                        format!(
                            "{name}\nΔt = {:.6} s (t = {raw_t:.6} s, [{t0:.3}..{t1:.3}])\nValue = {formatted}",
                            value.x
                        )
                    } else {
                        format!(
                            "{name}\nΔt = {:.6} s (t = {raw_t:.6} s, [{t0:.3}..{t1:.3}])\nValue = {formatted} [{unit}]",
                            value.x
                        )
                    }
                } else {
                    format!("{name}\nt = {:.6} s", value.x)
                }
            });

        let mut plot_child_ui = ui.new_child(egui::UiBuilder::new().max_rect(plot_outer_rect));
        let plot_inner = plot.show(&mut plot_child_ui, |plot_ui| {
            if fit_view_clicked {
                plot_ui.set_auto_bounds(egui::Vec2b::TRUE);
            }

            let bounds = plot_ui.plot_bounds();
            let x_min = bounds.min()[0];
            let x_max = bounds.max()[0];
            let slice_to_viewport = !fit_view_clicked
                && !plot_ui.auto_bounds().x
                && x_min.is_finite()
                && x_max.is_finite()
                && x_min < x_max;

            for item in &scaled {
                if item.points.is_empty() {
                    continue;
                }
                let visible: &[[f64; 2]] = if slice_to_viewport {
                    let start = item
                        .points
                        .partition_point(|p| p[0] < x_min)
                        .saturating_sub(1);
                    let end = (item.points.partition_point(|p| p[0] <= x_max) + 1)
                        .min(item.points.len());
                    if start < end {
                        &item.points[start..end]
                    } else {
                        &[]
                    }
                } else {
                    &item.points
                };

                if visible.is_empty() {
                    continue;
                }

                match item.style {
                    PlotStyle::Linear => {
                        plot_ui.line(
                            Line::new(PlotPoints::from(visible.to_vec()))
                                .name(&item.series.label)
                                .color(item.series.color)
                                .width(1.6_f32),
                        );
                    }
                    PlotStyle::Step => {
                        plot_ui.line(
                            Line::new(PlotPoints::from(build_step_points(visible)))
                                .name(&item.series.label)
                                .color(item.series.color)
                                .width(1.6_f32),
                        );
                    }
                    PlotStyle::Points => {
                        plot_ui.points(
                            Points::new(PlotPoints::from(visible.to_vec()))
                                .name(&item.series.label)
                                .color(item.series.color)
                                .radius(2.5_f32),
                        );
                    }
                    PlotStyle::StepPoints => {
                        plot_ui.line(
                            Line::new(PlotPoints::from(build_step_points(visible)))
                                .name(&item.series.label)
                                .color(item.series.color)
                                .width(1.6_f32),
                        );
                        plot_ui.points(
                            Points::new(PlotPoints::from(visible.to_vec()))
                                .name("")
                                .color(item.series.color)
                                .radius(2.5_f32),
                        );
                    }
                }
            }

            // Detect hover over existing T1/T2 markers inside plot
            current_hovered_marker =
                hovered_marker_index(plot_ui, graph.time_markers, MARKER_GRAB_RADIUS_PX);
            if current_hovered_marker.is_some() || dragging_marker.is_some() {
                plot_ui
                    .ctx()
                    .set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }

            let (primary_pressed, primary_down) = plot_ui
                .ctx()
                .input(|input| (input.pointer.primary_pressed(), input.pointer.primary_down()));

            if primary_pressed {
                if let Some(idx) = current_hovered_marker {
                    dragging_marker = Some(idx);
                }
            }

            if let Some(drag_idx) = dragging_marker {
                if primary_down {
                    if let Some(ptr) = plot_ui.pointer_coordinate() {
                        if ptr.x.is_finite() {
                            graph.time_markers[drag_idx] = Some(ptr.x);
                        }
                    }
                } else {
                    dragging_marker = None;
                }
            } else if graph.measure_time_enabled
                && current_hovered_marker.is_none()
                && plot_ui.response().clicked()
            {
                clicked_time = plot_ui.pointer_coordinate().map(|point| point.x);
            }

            // Draw T1 and T2 vertical lines + floating callout boxes
            let bounds = plot_ui.plot_bounds();
            let top_y = bounds.max()[1];
            let span_y = (bounds.max()[1] - bounds.min()[1]).max(1e-9);
            let label_y = top_y - span_y * 0.04;

            for (idx, time) in graph.time_markers.iter().enumerate() {
                if let Some(time) = time {
                    let is_active =
                        dragging_marker == Some(idx) || current_hovered_marker == Some(idx);
                    let color = if idx == 0 { COLOR_T1 } else { COLOR_T2 };
                    let tag = if idx == 0 { "T1" } else { "T2" };

                    plot_ui.vline(
                        VLine::new(*time)
                            .name(tag)
                            .color(color)
                            .width(if is_active { 3.0_f32 } else { 1.8_f32 }),
                    );

                    if label_y.is_finite() {
                        let badge = format!(" {tag} = {time:.6}s ");
                        plot_ui.text(
                            Text::new(
                                PlotPoint::new(*time, label_y),
                                RichText::new(badge).strong().monospace(),
                            )
                            .color(color)
                            .anchor(Align2::LEFT_TOP),
                        );
                    }
                }
            }

            // Axis-locked wheel/pinch zoom: X by default, Y with Shift, XY with Ctrl
            if plot_ui.response().hovered() {
                let (zoom_delta, scroll_y, modifiers) = plot_ui.ctx().input(|input| {
                    (
                        input.zoom_delta(),
                        input.smooth_scroll_delta.y,
                        input.modifiers,
                    )
                });

                let zoom_factor = if (zoom_delta - 1.0).abs() > f32::EPSILON {
                    zoom_delta
                } else if scroll_y != 0.0 {
                    (scroll_y * 0.003).exp()
                } else {
                    1.0
                };

                if (zoom_factor - 1.0).abs() > f32::EPSILON {
                    let zoom_vec = if modifiers.ctrl || modifiers.command {
                        egui::Vec2::splat(zoom_factor)
                    } else if modifiers.shift {
                        egui::Vec2::new(1.0, zoom_factor)
                    } else {
                        egui::Vec2::new(zoom_factor, 1.0)
                    };
                    plot_ui.zoom_bounds_around_hovered(zoom_vec);
                }
            }

            // Capture plot screen rect & Y mapping for custom multi-axes and Marker Bar
            let plot_rect = plot_ui.response().rect;
            let bounds = plot_ui.plot_bounds();
            let y_top_px = plot_ui
                .screen_from_plot(PlotPoint::new(bounds.min()[0], 1.0))
                .y;
            let y_bot_px = plot_ui
                .screen_from_plot(PlotPoint::new(bounds.min()[0], 0.0))
                .y;
            let x_markers_px = [
                graph.time_markers[0]
                    .map(|t| plot_ui.screen_from_plot(PlotPoint::new(t, 0.5)).x),
                graph.time_markers[1]
                    .map(|t| plot_ui.screen_from_plot(PlotPoint::new(t, 0.5)).x),
            ];
            let x_min = bounds.min()[0];
            let x_max = bounds.max()[0];

            (plot_rect, y_top_px, y_bot_px, x_markers_px, x_min, x_max)
        });

        let (plot_rect, y_top_px, y_bot_px, x_markers_px, x_min, x_max) = plot_inner.inner;

        // Draw dedicated color-coded Y-axis strips on the left
        for (slot, &sig_idx) in left_axes.iter().enumerate() {
            let strip_min_x = total_avail.min.x + slot as f32 * Y_AXIS_STRIP_WIDTH;
            let strip_rect = Rect::from_min_max(
                Pos2::new(strip_min_x, plot_rect.min.y),
                Pos2::new(strip_min_x + Y_AXIS_STRIP_WIDTH, plot_rect.max.y),
            );
            draw_custom_y_axis(
                ui.painter(),
                strip_rect,
                y_top_px,
                y_bot_px,
                &scaled[sig_idx],
                true,
            );
        }

        // Draw dedicated color-coded Y-axis strips on the right (e.g. discrete/enum Gear states)
        for (slot, &sig_idx) in right_axes.iter().enumerate() {
            let strip_min_x = plot_outer_rect.max.x + slot as f32 * Y_AXIS_STRIP_WIDTH;
            let strip_rect = Rect::from_min_max(
                Pos2::new(strip_min_x, plot_rect.min.y),
                Pos2::new(strip_min_x + Y_AXIS_STRIP_WIDTH, plot_rect.max.y),
            );
            draw_custom_y_axis(
                ui.painter(),
                strip_rect,
                y_top_px,
                y_bot_px,
                &scaled[sig_idx],
                false,
            );
        }

        // Draw CANoe-style "Marker Bar" strip underneath the X-axis with draggable T1/T2 tabs
        draw_marker_bar(
            ui,
            marker_bar_rect,
            plot_rect,
            &mut graph.time_markers,
            x_markers_px,
            x_min,
            x_max,
            &mut dragging_marker,
        );

        // Advance layout cursor past our manually placed canvas + axes
        ui.allocate_rect(total_avail, Sense::hover());

        ctx.data_mut(|d| {
            if let Some(idx) = dragging_marker {
                d.insert_temp(drag_state_id, idx);
            } else {
                d.remove::<usize>(drag_state_id);
            }
            if let Some(idx) = current_hovered_marker {
                d.insert_temp(hover_state_id, idx);
            } else {
                d.remove::<usize>(hover_state_id);
            }
        });

        if let Some(time) = clicked_time {
            add_time_marker(&mut graph.time_markers, time);
        }
    });
}

/// Renders a CANoe-style dedicated Y-axis column with spine, ticks, values/enums, and vertical title.
fn draw_custom_y_axis(
    painter: &egui::Painter,
    strip_rect: Rect,
    y_top_px: f32,
    y_bot_px: f32,
    item: &ScaledSeries<'_>,
    is_left: bool,
) {
    let color = item.series.color;
    let spine_x = if is_left {
        strip_rect.max.x - 4.0
    } else {
        strip_rect.min.x + 4.0
    };

    // Vertical axis spine
    painter.line_segment(
        [
            Pos2::new(spine_x, strip_rect.min.y),
            Pos2::new(spine_x, strip_rect.max.y),
        ],
        Stroke::new(1.5_f32, color),
    );

    let clipped = painter.with_clip_rect(strip_rect);
    let tick_font = FontId::monospace(10.5);

    if item.is_discrete {
        // Draw ticks & enum labels (e.g., Gear_1, Gear_2, Gear_3, Gear_4)
        let mut sorted_labels = item.series.value_labels.clone();
        sorted_labels.sort_by(|a, b| a.0.total_cmp(&b.0));
        sorted_labels.dedup_by(|a, b| axis_values_match(a.0, b.0));

        for (val, desc) in &sorted_labels {
            let norm = value_to_norm_y(*val, item.min, item.max);
            let py = y_bot_px + (y_top_px - y_bot_px) * (norm as f32);
            if py < strip_rect.min.y - 2.0 || py > strip_rect.max.y + 2.0 {
                continue;
            }
            let tick_end_x = if is_left {
                spine_x - 5.0
            } else {
                spine_x + 5.0
            };
            clipped.line_segment(
                [Pos2::new(spine_x, py), Pos2::new(tick_end_x, py)],
                Stroke::new(1.2_f32, color),
            );
            let text_pos = if is_left {
                Pos2::new(tick_end_x - 2.0, py)
            } else {
                Pos2::new(tick_end_x + 3.0, py)
            };
            let align = if is_left {
                Align2::RIGHT_CENTER
            } else {
                Align2::LEFT_CENTER
            };
            clipped.text(text_pos, align, desc, tick_font.clone(), color);
        }
    } else if item.min.is_finite() && item.max.is_finite() {
        // Draw 6 evenly spaced engineering-unit ticks across the signal's range
        let tick_count = 6;
        for step in 0..=tick_count {
            let frac = step as f64 / tick_count as f64;
            let val = item.min + frac * (item.max - item.min);
            let norm = value_to_norm_y(val, item.min, item.max);
            let py = y_bot_px + (y_top_px - y_bot_px) * (norm as f32);
            if py < strip_rect.min.y - 2.0 || py > strip_rect.max.y + 2.0 {
                continue;
            }
            let tick_end_x = if is_left {
                spine_x - 5.0
            } else {
                spine_x + 5.0
            };
            clipped.line_segment(
                [Pos2::new(spine_x, py), Pos2::new(tick_end_x, py)],
                Stroke::new(1.2_f32, color),
            );

            let label_str = format_tick_number(val, item.max - item.min);
            let text_pos = if is_left {
                Pos2::new(tick_end_x - 2.0, py)
            } else {
                Pos2::new(tick_end_x + 3.0, py)
            };
            let align = if is_left {
                Align2::RIGHT_CENTER
            } else {
                Align2::LEFT_CENTER
            };
            clipped.text(text_pos, align, label_str, tick_font.clone(), color);
        }
    }

    // Rotated vertical axis title (e.g., "EngSpeed [rpm]" or "CarSpeed [km/h]")
    let short_name = item
        .series
        .label
        .split('.')
        .last()
        .unwrap_or(&item.series.label);
    let title = if item.unit.is_empty() {
        short_name.to_string()
    } else {
        format!("{short_name} [{}]", item.unit)
    };

    let galley = clipped.layout_no_wrap(title, FontId::proportional(11.0), color);
    let title_pos = if is_left {
        Pos2::new(
            strip_rect.min.x + 2.0,
            strip_rect.center().y + galley.size().x * 0.5,
        )
    } else {
        Pos2::new(
            strip_rect.max.x - 14.0,
            strip_rect.center().y + galley.size().x * 0.5,
        )
    };
    clipped.add(
        egui::epaint::TextShape::new(title_pos, galley, color)
            .with_angle(-std::f32::consts::FRAC_PI_2),
    );
}

/// Renders the CANoe-style Marker Bar below the X-axis with draggable T1 and T2 tabs.
#[allow(clippy::too_many_arguments)]
fn draw_marker_bar(
    ui: &mut egui::Ui,
    bar_rect: Rect,
    plot_rect: Rect,
    markers: &mut [Option<f64>; 2],
    x_markers_px: [Option<f32>; 2],
    x_min: f64,
    x_max: f64,
    dragging_marker: &mut Option<usize>,
) {
    let visuals = ui.visuals();
    let painter = ui.painter();

    painter.rect_filled(bar_rect, 2.0, visuals.extreme_bg_color);
    painter.rect_stroke(
        bar_rect,
        2.0,
        visuals.widgets.noninteractive.bg_stroke,
        egui::StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(bar_rect.min.x + 8.0, bar_rect.center().y),
        Align2::LEFT_CENTER,
        "Marker Bar",
        FontId::proportional(11.0),
        visuals.weak_text_color(),
    );

    for (idx, marker_px) in x_markers_px.iter().enumerate() {
        let Some(px) = marker_px else {
            continue;
        };
        if *px < plot_rect.min.x || *px > plot_rect.max.x {
            continue;
        }
        let color = if idx == 0 { COLOR_T1 } else { COLOR_T2 };
        let tag = if idx == 0 { "T1" } else { "T2" };
        let tab_rect = Rect::from_center_size(
            Pos2::new(*px, bar_rect.center().y),
            Vec2::new(24.0, bar_rect.height() - 4.0),
        );

        let resp = ui.interact(
            tab_rect,
            ui.id().with(("marker_bar_tab", idx)),
            Sense::drag(),
        );
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if resp.dragged() {
            *dragging_marker = Some(idx);
            if let Some(ptr) = ui.ctx().pointer_latest_pos() {
                let frac = ((ptr.x - plot_rect.min.x) / plot_rect.width().max(1.0)) as f64;
                let new_t = x_min + frac.clamp(0.0, 1.0) * (x_max - x_min);
                if new_t.is_finite() {
                    markers[idx] = Some(new_t);
                }
            }
        }

        painter.rect_filled(tab_rect, 3.0, color);
        painter.rect_stroke(
            tab_rect,
            3.0,
            Stroke::new(1.0_f32, Color32::BLACK),
            egui::StrokeKind::Inside,
        );
        painter.text(
            tab_rect.center(),
            Align2::CENTER_CENTER,
            tag,
            FontId::monospace(10.5),
            Color32::BLACK,
        );
    }
}

fn format_tick_number(val: f64, span: f64) -> String {
    if span.abs() >= 50.0 {
        format!("{val:.0}")
    } else if span.abs() >= 5.0 {
        format!("{val:.1}")
    } else {
        format!("{val:.2}")
    }
}

fn render_keycap_badge(ui: &mut egui::Ui, key: &str) {
    let (bg_fill, bg_stroke, text_color) = {
        let visuals = ui.visuals();
        (
            visuals.widgets.inactive.bg_fill,
            visuals.widgets.noninteractive.bg_stroke,
            visuals.strong_text_color(),
        )
    };

    egui::Frame::NONE
        .fill(bg_fill)
        .stroke(bg_stroke)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(key)
                    .small()
                    .strong()
                    .monospace()
                    .color(text_color),
            );
        });
}

fn render_keycap_hint(ui: &mut egui::Ui, key: &str, action: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        render_keycap_badge(ui, key);
        ui.label(RichText::new(action).small());
    });
}

fn hovered_marker_index(
    plot_ui: &egui_plot::PlotUi,
    markers: [Option<f64>; 2],
    grab_radius_px: f32,
) -> Option<usize> {
    let pointer_screen = plot_ui.ctx().pointer_hover_pos()?;
    let bounds = plot_ui.plot_bounds();
    if !bounds.min()[0].is_finite() || !bounds.max()[0].is_finite() {
        return None;
    }

    let mut best: Option<(usize, f32)> = None;
    for (idx, time) in markers.iter().enumerate() {
        let Some(t) = time else {
            continue;
        };
        let screen_x = plot_ui.screen_from_plot(PlotPoint::new(*t, 0.5)).x;
        let dist = (pointer_screen.x - screen_x).abs();
        if dist <= grab_radius_px && best.map_or(true, |(_, d)| dist < d) {
            best = Some((idx, dist));
        }
    }
    best.map(|(idx, _)| idx)
}

fn sample_value_at_time(points: &[[f64; 2]], target_t: f64) -> Option<f64> {
    if points.is_empty() || !target_t.is_finite() {
        return None;
    }
    if target_t <= points[0][0] {
        return Some(points[0][1]);
    }
    let last = points[points.len() - 1];
    if target_t >= last[0] {
        return Some(last[1]);
    }

    match points.binary_search_by(|p| p[0].total_cmp(&target_t)) {
        Ok(idx) => Some(points[idx][1]),
        Err(idx) => {
            let [t0, y0] = points[idx - 1];
            let [t1, y1] = points[idx];
            let dt = t1 - t0;
            if dt.abs() <= f64::EPSILON {
                Some(y0)
            } else {
                let alpha = (target_t - t0) / dt;
                Some(y0 + alpha * (y1 - y0))
            }
        }
    }
}

fn format_signal_sample(val: f64, value_labels: &[(f64, String)]) -> String {
    if !value_labels.is_empty() {
        if let Some((_, desc)) = value_labels
            .iter()
            .find(|(num, _)| axis_values_match(*num, val))
        {
            return desc.clone();
        }
    }
    format!("{val:.3}")
}

fn add_time_marker(markers: &mut [Option<f64>; 2], time: f64) {
    if !time.is_finite() {
        return;
    }
    match markers {
        [None, _] => *markers = [Some(time), None],
        [Some(_), None] => markers[1] = Some(time),
        [Some(_), Some(_)] => *markers = [Some(time), None],
    }
}

fn time_measurement(markers: [Option<f64>; 2]) -> Option<(f64, f64, f64)> {
    match markers {
        [Some(t1), Some(t2)] => Some((t1, t2, (t2 - t1).abs())),
        _ => None,
    }
}

fn axis_values_match(left: f64, right: f64) -> bool {
    (left - right).abs() <= 1e-6 * left.abs().max(right.abs()).max(1.0)
}

fn signal_color(index: usize) -> Color32 {
    SIGNAL_COLORS[index % SIGNAL_COLORS.len()]
}

fn set_graph_paused(graph: &mut GraphWindowState, paused: bool, series: &[GraphSeries]) {
    graph.paused = paused;
    graph.paused_series = paused.then(|| series.to_vec());
    graph.collected_version = graph.collected_version.wrapping_add(1);
}

fn build_step_points(samples: &[[f64; 2]]) -> Vec<[f64; 2]> {
    if samples.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(samples.len() * 2);
    out.push(samples[0]);
    for w in samples.windows(2) {
        let [_, y0] = w[0];
        let [x1, y1] = w[1];
        out.push([x1, y0]); // Hold previous Y until x1
        out.push([x1, y1]); // Vertical step at x1
    }
    out
}

fn same_signal_identities(a: &[GraphSignalSelection], b: &[GraphSignalSelection]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            x.channel == y.channel
                && x.id == y.id
                && x.is_extended == y.is_extended
                && x.message_name == y.message_name
                && x.signal_name == y.signal_name
        })
}

fn render_signal_catalog(
    ui: &mut egui::Ui,
    graph: &mut GraphWindowState,
    channel: u8,
    dbc: &DbcDatabase,
    catalog: &[DbcSignalInfo],
    query: &str,
    dark_mode: bool,
) {
    let channel_label = if channel == 1 { "CAN 1" } else { "CAN 2" };
    let is_searching = !query.is_empty();

    // Group and filter signals first so we know whether this channel has matches
    let mut grouped: BTreeMap<(u32, bool, &str), Vec<&DbcSignalInfo>> = BTreeMap::new();

    for info in catalog {
        let full_display = format!(
            "{}.{}{}  [{}]",
            info.message_name,
            info.signal_name,
            if info.unit.is_empty() {
                String::new()
            } else {
                format!(" ({})", info.unit)
            },
            format_can_id(info.id, info.is_extended)
        );

        // `query` is already trimmed and lowercased by the caller
        if is_searching && !full_display.to_ascii_lowercase().contains(query) {
            continue;
        }

        grouped
            .entry((info.id, info.is_extended, info.message_name.as_str()))
            .or_default()
            .push(info);
    }

    // Only force-open the channel header if we are searching AND it has matching signals
    let open_channel = if is_searching && !grouped.is_empty() {
        Some(true)
    } else {
        None
    };

    egui::CollapsingHeader::new(format!("{channel_label} — Trace {channel} DBC"))
        .id_salt(("dbc_channel", channel))
        .default_open(false)
        .open(open_channel)
        .show(ui, |ui| {
            if catalog.is_empty() {
                ui.label(
                    RichText::new("No DBC signals loaded").color(AppColors::text_muted(dark_mode)),
                );
                return;
            }

            if grouped.is_empty() {
                ui.label(
                    RichText::new("No matching signals").color(AppColors::text_muted(dark_mode)),
                );
                return;
            }

            // Render Message -> Matched Signals hierarchy
            for ((id, is_extended, msg_name), signals) in grouped {
                let msg_header = format!("{}  [{}]", msg_name, format_can_id(id, is_extended));

                egui::CollapsingHeader::new(msg_header)
                    .id_salt(("dbc_msg", channel, id, is_extended))
                    .default_open(false)
                    .open(if is_searching { Some(true) } else { None })
                    .show(ui, |ui| {
                        for info in signals {
                            let sig_display = if info.unit.is_empty() {
                                info.signal_name.clone()
                            } else {
                                format!("{} ({})", info.signal_name, info.unit)
                            };

                            let selected = graph.signals.iter().any(|s| {
                                s.channel == channel
                                    && s.id == info.id
                                    && s.is_extended == info.is_extended
                                    && s.signal_name == info.signal_name
                            });

                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        !selected && !graph.paused,
                                        egui::Button::new(if selected { "Added" } else { "Add" }),
                                    )
                                    .clicked()
                                {
                                    let has_val_table = !dbc
                                        .signal_value_descriptions(
                                            info.id,
                                            info.is_extended,
                                            &info.signal_name,
                                        )
                                        .is_empty();
                                    let style = if has_val_table {
                                        PlotStyle::Step
                                    } else {
                                        PlotStyle::Linear
                                    };
                                    graph.signals.push(GraphSignalSelection {
                                        channel,
                                        id: info.id,
                                        is_extended: info.is_extended,
                                        message_name: info.message_name.clone(),
                                        signal_name: info.signal_name.clone(),
                                        style,
                                    });
                                }
                                ui.label(&sig_display).on_hover_text(&sig_display);
                            });
                        }
                    });
            }
        });
}

fn ensure_graph_series_cached(
    stats: &SharedStats,
    signals: &[GraphSignalSelection],
    cached_signals: &mut Vec<GraphSignalSelection>,
    cache: &mut Option<Vec<GraphSeries>>,
    frame_count: &mut usize,
    collected_last_timestamp: &mut f64,
    groups_cache: &mut Option<HashMap<(u8, u32, bool), MessageSignalGroup>>,
    dbc_can1: &DbcDatabase,
    dbc_can2: &DbcDatabase,
) -> bool {
    let Ok(frames) = stats.trace_frames.lock() else {
        return false;
    };
    let next_seq = frames.next_seq_id() as usize;
    let last_ts = frames.back().map(|f| f.timestamp_sec).unwrap_or(0.0);

    let identities_match = same_signal_identities(cached_signals.as_slice(), signals);
    let needs_full = cache.is_none()
        || !identities_match
        || next_seq < *frame_count
        || (next_seq == *frame_count && last_ts > *collected_last_timestamp);

    if needs_full {
        let groups = if identities_match {
            if groups_cache.is_none() {
                *groups_cache = Some(build_message_signal_groups(signals));
            }
            groups_cache.as_ref().unwrap().clone()
        } else {
            let built = build_message_signal_groups(signals);
            *groups_cache = Some(built.clone());
            built
        };
        let mut series = build_series(signals, dbc_can1, dbc_can2);
        if !series.is_empty() {
            for frame in frames.iter().rev() {
                collect_frame_points(frame, &groups, dbc_can1, dbc_can2, &mut series, true);
            }
            for item in &mut series {
                item.points.reverse();
                decimate_full(item);
            }
        }
        *frame_count = next_seq;
        *collected_last_timestamp = last_ts;
        *cached_signals = signals.to_vec();
        *cache = Some(series);
        return true;
    }

    if next_seq == *frame_count {
        return false;
    }

    if groups_cache.is_none() {
        *groups_cache = Some(build_message_signal_groups(signals));
    }
    let groups = groups_cache.as_ref().unwrap();
    let cache = cache.as_mut().unwrap();
    let start_seq = (*frame_count as u64).max(frames.base_seq_id());
    for seq in start_seq..(next_seq as u64) {
        if let Some(frame) = frames.get_by_seq(seq) {
            collect_frame_points(frame, groups, dbc_can1, dbc_can2, cache, false);
        }
    }
    for item in cache.iter_mut() {
        decimate_if_needed(item);
    }
    *frame_count = next_seq;
    *collected_last_timestamp = last_ts;
    true
}

#[cfg(test)]
fn collect_graph_series(
    stats: &SharedStats,
    signals: &[GraphSignalSelection],
    cached_signals: &mut Vec<GraphSignalSelection>,
    cache: &mut Option<Vec<GraphSeries>>,
    frame_count: &mut usize,
    collected_last_timestamp: &mut f64,
    dbc_can1: &DbcDatabase,
    dbc_can2: &DbcDatabase,
) -> Vec<GraphSeries> {
    let mut groups = None;
    ensure_graph_series_cached(
        stats,
        signals,
        cached_signals,
        cache,
        frame_count,
        collected_last_timestamp,
        &mut groups,
        dbc_can1,
        dbc_can2,
    );
    cache.clone().unwrap_or_default()
}

/// Build one `GraphSeries` per selected signal, with DBC value labels filled in.
fn build_series(
    signals: &[GraphSignalSelection],
    dbc_can1: &DbcDatabase,
    dbc_can2: &DbcDatabase,
) -> Vec<GraphSeries> {
    signals
        .iter()
        .enumerate()
        .map(|(index, signal)| {
            let dbc = if signal.channel == 1 {
                dbc_can1
            } else {
                dbc_can2
            };
            GraphSeries {
                label: graph_signal_label(signal),
                color: signal_color(index),
                points: Vec::new(),
                latest_value: None,
                value_labels: dbc.signal_value_descriptions(
                    signal.id,
                    signal.is_extended,
                    &signal.signal_name,
                ),
            }
        })
        .collect()
}

fn build_message_signal_groups(
    signals: &[GraphSignalSelection],
) -> HashMap<(u8, u32, bool), MessageSignalGroup> {
    let mut groups: HashMap<(u8, u32, bool), MessageSignalGroup> = HashMap::new();
    for (index, signal) in signals.iter().enumerate() {
        let group = groups
            .entry((signal.channel, signal.id, signal.is_extended))
            .or_insert_with(|| MessageSignalGroup {
                names: Vec::new(),
                targets: Vec::new(),
            });
        if let Some((_, indexes)) = group
            .targets
            .iter_mut()
            .find(|(name, _)| *name == signal.signal_name)
        {
            indexes.push(index);
        } else {
            group.names.push(signal.signal_name.clone());
            group
                .targets
                .push((signal.signal_name.clone(), vec![index]));
        }
    }
    groups
}

/// Decode one trace frame and append matching signal points into `series`.
///
/// `newest_first` is used for a full collection (walking newest→oldest) so the
/// first hit per signal becomes `latest_value`; incremental appends walk
/// oldest→newest so the last hit wins.
fn collect_frame_points(
    frame: &TraceFrame,
    groups: &HashMap<(u8, u32, bool), MessageSignalGroup>,
    dbc_can1: &DbcDatabase,
    dbc_can2: &DbcDatabase,
    series: &mut [GraphSeries],
    newest_first: bool,
) {
    if frame.kind != TraceEventKind::Frame || frame.protocol != TraceProtocol::Can {
        return;
    }
    let Some(group) = groups.get(&(frame.channel, frame.id, frame.is_extended)) else {
        return;
    };
    let dbc = if frame.channel == 1 {
        dbc_can1
    } else {
        dbc_can2
    };
    let Some(decoded) = dbc.decode_signal_numeric_samples_for_names(
        frame.id,
        frame.is_extended,
        &frame.data,
        &group.names,
    ) else {
        return;
    };
    for scalar in decoded {
        if !scalar.numeric_value.is_finite() {
            continue;
        }
        let Some((_, indexes)) = group.targets.iter().find(|(name, _)| name == scalar.name) else {
            continue;
        };
        let label = match scalar.value_description {
            Some(description) => description.to_string(),
            None if scalar.unit.is_empty() => format!("{}", scalar.numeric_value),
            None => format!("{} {}", scalar.numeric_value, scalar.unit),
        };
        for &index in indexes {
            let item = &mut series[index];
            item.points
                .push([frame.timestamp_sec, scalar.numeric_value]);
            if newest_first {
                if item.latest_value.is_none() {
                    item.latest_value = Some(label.clone());
                }
            } else {
                item.latest_value = Some(label.clone());
            }
        }
    }
}

/// Full rebuilds keep the displayed series at or under the nominal point cap.
fn decimate_full(item: &mut GraphSeries) {
    if item.points.len() > MAX_GRAPH_POINTS {
        item.points = min_max_decimate(&item.points, MAX_GRAPH_POINTS);
    }
}

/// Incremental updates use hysteresis: append points in O(1) until the raw
/// buffer crosses the trigger, then decimate once back to the nominal cap.
/// This avoids running an O(points) decimation pass on every new frame/batch
/// while still bounding the plotted point count.
fn decimate_if_needed(item: &mut GraphSeries) -> bool {
    if item.points.len() >= GRAPH_DECIMATE_TRIGGER_POINTS {
        item.points = min_max_decimate(&item.points, MAX_GRAPH_POINTS);
        true
    } else {
        false
    }
}

fn min_max_decimate(points: &[[f64; 2]], max_points: usize) -> Vec<[f64; 2]> {
    if points.len() <= max_points || max_points < 4 {
        return points.to_vec();
    }

    let bucket_count = (max_points - 2) / 2;
    let bucket_width = (points.len() - 2) as f64 / bucket_count as f64;
    let mut selected = Vec::with_capacity(max_points);
    selected.push(0);
    for bucket in 0..bucket_count {
        let start = 1 + (bucket as f64 * bucket_width).floor() as usize;
        let end = (1 + ((bucket + 1) as f64 * bucket_width).ceil() as usize).min(points.len() - 1);
        if start >= end {
            continue;
        }
        let mut min_index = start;
        let mut max_index = start;
        for index in start + 1..end {
            if points[index][1] < points[min_index][1] {
                min_index = index;
            }
            if points[index][1] > points[max_index][1] {
                max_index = index;
            }
        }
        if min_index < max_index {
            selected.push(min_index);
            if max_index != min_index {
                selected.push(max_index);
            }
        } else {
            selected.push(max_index);
            if min_index != max_index {
                selected.push(min_index);
            }
        }
    }
    selected.push(points.len() - 1);
    selected.sort_unstable();
    selected.dedup();
    selected.into_iter().map(|index| points[index]).collect()
}

fn graph_signal_label(signal: &GraphSignalSelection) -> String {
    let channel = if signal.channel == 1 { "A" } else { "B" };
    format!(
        "Ch {channel} — {}.{}",
        signal.message_name, signal.signal_name
    )
}

fn format_can_id(id: u32, is_extended: bool) -> String {
    if is_extended {
        format!("0x{id:08X}")
    } else {
        format!("0x{id:03X}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_windows_receive_unique_ids_and_default_titles() {
        let mut trace_ui = TraceUiState::default();

        add_graph_window(&mut trace_ui);
        add_graph_window(&mut trace_ui);

        assert_eq!(trace_ui.graph_windows.len(), 2);
        assert_eq!(trace_ui.graph_windows[0].id, 1);
        assert_eq!(trace_ui.graph_windows[0].title, "Signal Graph 1");
        assert!(!trace_ui.graph_windows[0].paused);
        assert_eq!(trace_ui.graph_windows[1].id, 2);
        assert_eq!(trace_ui.graph_windows[1].title, "Signal Graph 2");
    }

    #[test]
    fn graph_signal_labels_include_the_trace_channel() {
        let signal = GraphSignalSelection {
            channel: 2,
            id: 0x123,
            is_extended: false,
            message_name: "EngineStatus".to_string(),
            signal_name: "Speed".to_string(),
            style: PlotStyle::Linear,
        };

        assert_eq!(graph_signal_label(&signal), "Ch B — EngineStatus.Speed");
    }

    #[test]
    fn graph_decimation_preserves_endpoints_and_signal_extrema() {
        let points: Vec<_> = (0..1_000)
            .map(|index| {
                let value = match index {
                    501 => 100.0,
                    502 => -100.0,
                    _ => 0.0,
                };
                [index as f64, value]
            })
            .collect();

        let reduced = min_max_decimate(&points, 100);

        assert!(reduced.len() <= 100);
        assert_eq!(reduced.first(), points.first());
        assert_eq!(reduced.last(), points.last());
        assert!(reduced.iter().any(|point| point[1] == 100.0));
        assert!(reduced.iter().any(|point| point[1] == -100.0));
    }

    #[test]
    fn pausing_graph_freezes_the_current_series_snapshot() {
        let mut trace_ui = TraceUiState::default();
        add_graph_window(&mut trace_ui);
        let graph = &mut trace_ui.graph_windows[0];
        let mut live_series = vec![GraphSeries {
            label: "Ch A — EngineStatus.Speed".to_string(),
            color: SIGNAL_COLORS[0],
            points: vec![[1.0, 20.0]],
            latest_value: Some("20 km/h".to_string()),
            value_labels: Vec::new(),
        }];

        set_graph_paused(graph, true, &live_series);
        live_series[0].points.push([2.0, 40.0]);

        assert!(graph.paused);
        assert_eq!(
            graph.paused_series.as_ref().unwrap()[0].points,
            vec![[1.0, 20.0]]
        );

        set_graph_paused(graph, false, &[]);
        assert!(!graph.paused);
        assert!(graph.paused_series.is_none());
    }

    #[test]
    fn time_markers_measure_an_absolute_delta_and_restart_after_two_points() {
        let mut markers = [None, None];
        add_time_marker(&mut markers, 4.25);
        assert_eq!(time_measurement(markers), None);

        add_time_marker(&mut markers, 1.5);
        assert_eq!(time_measurement(markers), Some((4.25, 1.5, 2.75)));
        add_time_marker(&mut markers, 8.0);
        assert_eq!(markers, [Some(8.0), None]);
        assert_eq!(time_measurement(markers), None);
    }

    #[test]
    fn sample_value_at_time_interpolates_and_clamps_endpoints() {
        let points = vec![[1.0, 10.0], [3.0, 30.0], [5.0, 20.0]];
        assert_eq!(sample_value_at_time(&[], 2.0), None);
        assert_eq!(sample_value_at_time(&points, 0.5), Some(10.0));
        assert_eq!(sample_value_at_time(&points, 2.0), Some(20.0));
        assert_eq!(sample_value_at_time(&points, 3.0), Some(30.0));
        assert_eq!(sample_value_at_time(&points, 4.0), Some(25.0));
        assert_eq!(sample_value_at_time(&points, 9.0), Some(20.0));
    }

    #[test]
    fn build_scaled_series_aligns_each_signal_to_its_own_t0_and_t1() {
        let signals = vec![
            GraphSignalSelection {
                channel: 1,
                id: 0x100,
                is_extended: false,
                message_name: "MsgA".to_string(),
                signal_name: "SigA".to_string(),
                style: PlotStyle::Linear,
            },
            GraphSignalSelection {
                channel: 1,
                id: 0x200,
                is_extended: false,
                message_name: "MsgB".to_string(),
                signal_name: "SigB".to_string(),
                style: PlotStyle::Linear,
            },
        ];
        let series = vec![
            GraphSeries {
                label: "Ch A — MsgA.SigA".to_string(),
                color: Color32::RED,
                points: vec![[10.0, 0.0], [12.5, 50.0], [15.0, 100.0]],
                latest_value: None,
                value_labels: Vec::new(),
            },
            GraphSeries {
                label: "Ch A — MsgB.SigB".to_string(),
                color: Color32::BLUE,
                points: vec![[100.0, 5.0], [103.0, 5.0]],
                latest_value: None,
                value_labels: Vec::new(),
            },
        ];

        let scaled = compute_scaled_series(&series, &signals, &[], &[]);

        assert_eq!(scaled[0].t0, 10.0);
        assert_eq!(scaled[0].t1, 15.0);
        assert_eq!(scaled[0].points[0][0], 0.0);
        assert_eq!(scaled[0].points[1][0], 2.5);
        assert_eq!(scaled[0].points[2][0], 5.0);

        assert_eq!(scaled[1].t0, 100.0);
        assert_eq!(scaled[1].t1, 103.0);
        assert_eq!(scaled[1].points, vec![[0.0, 0.5], [3.0, 0.5]]);
    }

    #[test]
    fn build_step_points_handles_empty_single_and_multi_sample() {
        assert!(build_step_points(&[]).is_empty());

        assert_eq!(build_step_points(&[[1.0, 5.0]]), vec![[1.0, 5.0]]);

        assert_eq!(
            build_step_points(&[[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]]),
            vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [2.0, 1.0], [2.0, 0.0],]
        );
    }

    #[test]
    fn plot_style_serde_round_trip_and_legacy_default() {
        for style in PlotStyle::ALL {
            let signal = GraphSignalSelection {
                channel: 1,
                id: 0x123,
                is_extended: false,
                message_name: "Msg".to_string(),
                signal_name: "Sig".to_string(),
                style,
            };
            let json = serde_json::to_string(&signal).unwrap();
            let decoded: GraphSignalSelection = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded.style, style);
        }

        let legacy_json = r#"{
            "channel": 1,
            "id": 291,
            "is_extended": false,
            "message_name": "Msg",
            "signal_name": "Sig"
        }"#;
        let decoded: GraphSignalSelection = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(decoded.style, PlotStyle::Linear);
    }

    const GRAPH_DBC: &str = r#"
VERSION ""
NS_ :
BS_:
BU_: Node
BO_ 291 TestMessage: 8 Node
  SG_ Speed : 0|8@1+ (0.5,1) [0|127.5] "km/h" Node
  SG_ Mode : 8|2@1+ (2,1) [0|7] "" Node
  SG_ Other : 16|8@1+ (1,0) [0|255] "" Node
VAL_ 291 Mode 0 "Off" 1 "On";
"#;

    fn graph_test_dbc() -> DbcDatabase {
        DbcDatabase::from_text(GRAPH_DBC).expect("graph test DBC parses")
    }

    fn selection(id: u32, message_name: &str, signal_name: &str) -> GraphSignalSelection {
        GraphSignalSelection {
            channel: 1,
            id,
            is_extended: false,
            message_name: message_name.to_string(),
            signal_name: signal_name.to_string(),
            style: PlotStyle::Linear,
        }
    }

    fn push_graph_batch(stats: &SharedStats, start: usize, count: usize) {
        for i in start..start + count {
            let speed_raw = (i % 256) as u8;
            let mode_raw = (i % 4) as u8;
            let other_raw = ((i * 7) % 256) as u8;
            stats.push_trace(TraceFrame::new_frame(
                i as f64 * 0.01,
                1,
                291,
                false,
                true,
                vec![speed_raw, mode_raw, other_raw, 0, 0, 0, 0, 0],
            ));
        }
    }

    #[test]
    fn incremental_targeted_graph_collection_matches_full_rebuild_under_cap() {
        let dbc = graph_test_dbc();
        let stats = SharedStats::default();
        let signals = vec![
            selection(291, "TestMessage", "Speed"),
            selection(291, "TestMessage", "Mode"),
            // Duplicate selection must receive the same samples.
            selection(291, "TestMessage", "Speed"),
        ];

        let mut cached_signals = Vec::new();
        let mut cache = None;
        let mut frame_count = 0usize;
        let mut last_timestamp = 0.0;
        for batch in 0..5 {
            push_graph_batch(&stats, batch * 2, 2);
            ensure_graph_series_cached(
                &stats,
                &signals,
                &mut cached_signals,
                &mut cache,
                &mut frame_count,
                &mut last_timestamp,
                &mut None,
                &dbc,
                &dbc,
            );
        }
        let incremental = cache.clone().expect("incremental cache");

        let mut full_signals = Vec::new();
        let mut full_cache = None;
        let mut full_count = 0usize;
        let mut full_timestamp = 0.0;
        ensure_graph_series_cached(
            &stats,
            &signals,
            &mut full_signals,
            &mut full_cache,
            &mut full_count,
            &mut full_timestamp,
            &mut None,
            &dbc,
            &dbc,
        );
        let full = full_cache.expect("full cache");

        assert_eq!(incremental.len(), 3);
        for index in 0..3 {
            assert_eq!(incremental[index].points, full[index].points);
            assert_eq!(incremental[index].latest_value, full[index].latest_value);
            assert_eq!(incremental[index].value_labels, full[index].value_labels);
        }
        // Unselected Other signal does not produce a series; selected Speed
        // values use the DBC factor/offset and Mode uses VAL_ descriptions.
        assert_eq!(incremental[0].points.len(), 10);
        assert_eq!(incremental[0].points[0], [0.0, 1.0]);
        assert_eq!(
            incremental[1].value_labels,
            vec![(1.0, "Off".into()), (3.0, "On".into())]
        );
        assert_eq!(incremental[2].points, incremental[0].points);
    }

    #[test]
    fn incremental_decimation_has_hysteresis_and_bounds_points() {
        let mut item = GraphSeries {
            label: "s".to_string(),
            color: Color32::RED,
            points: (0..GRAPH_DECIMATE_TRIGGER_POINTS - 1)
                .map(|i| [i as f64, 0.0])
                .collect(),
            latest_value: None,
            value_labels: Vec::new(),
        };
        assert!(!decimate_if_needed(&mut item));
        assert_eq!(item.points.len(), GRAPH_DECIMATE_TRIGGER_POINTS - 1);

        item.points
            .push([GRAPH_DECIMATE_TRIGGER_POINTS as f64, 1.0]);
        assert!(decimate_if_needed(&mut item));
        assert!(item.points.len() <= MAX_GRAPH_POINTS);
        assert_eq!(item.points.first().unwrap(), &[0.0, 0.0]);
        assert_eq!(
            item.points.last().unwrap(),
            &[GRAPH_DECIMATE_TRIGGER_POINTS as f64, 1.0]
        );
        // Below the trigger, repeated appends do no decimation work.
        assert!(!decimate_if_needed(&mut item));
    }

    #[test]
    fn incremental_graph_updates_decimate_far_less_often_than_batches() {
        let dbc = graph_test_dbc();
        let stats = SharedStats::default();
        let signals = vec![selection(291, "TestMessage", "Speed")];
        let mut cached_signals = Vec::new();
        let mut cache = None;
        let mut frame_count = 0usize;
        let mut last_timestamp = 0.0;

        let batch_size = 100;
        let total_frames = 20_000;
        let mut shrink_events = 0usize;
        let mut previous_len = 0usize;
        for batch in 0..(total_frames / batch_size) {
            push_graph_batch(&stats, batch * batch_size, batch_size);
            ensure_graph_series_cached(
                &stats,
                &signals,
                &mut cached_signals,
                &mut cache,
                &mut frame_count,
                &mut last_timestamp,
                &mut None,
                &dbc,
                &dbc,
            );
            let len = cache.as_ref().unwrap()[0].points.len();
            if len < previous_len {
                shrink_events += 1;
            }
            previous_len = len;
            assert!(len <= GRAPH_DECIMATE_TRIGGER_POINTS);
        }

        let final_series = cache.as_ref().unwrap()[0].clone();
        let batch_updates = total_frames / batch_size;
        assert!(
            shrink_events < batch_updates / 10,
            "expected fewer than {} decimations, got {shrink_events}",
            batch_updates / 10
        );
        assert!(final_series.points.len() <= MAX_GRAPH_POINTS);
        assert_eq!(
            final_series.points.first().unwrap()[0],
            0.0,
            "oldest endpoint is preserved"
        );
        assert_eq!(
            final_series.points.last().unwrap()[0],
            (total_frames - 1) as f64 * 0.01,
            "newest endpoint is preserved"
        );
        assert!(final_series.latest_value.is_some());
        assert!(final_series
            .points
            .iter()
            .all(|point| point[0].is_finite() && point[1].is_finite()));
    }
}
