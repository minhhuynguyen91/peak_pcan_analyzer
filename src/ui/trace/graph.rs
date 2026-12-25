use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, Color32, RichText};
use egui_plot::{GridInput, GridMark, Line, Plot, PlotPoints, VLine};

use super::super::theme::{self, AppColors};
use super::super::{GraphSeries, GraphSignalSelection, GraphWindowState, TraceUiState};
use crate::dbc::{DbcDatabase, DbcSignalInfo};
use crate::filter::{TraceEventKind, TraceProtocol};
use crate::state::SharedStats;

struct NormalizedSeries<'a> {
    series: &'a GraphSeries,
    points: Vec<[f64; 2]>,
    min: f64,
    max: f64,
}


const MAX_GRAPH_POINTS: usize = 100_000;
const SIGNAL_COLORS: [Color32; 10] = [
    Color32::from_rgb(46, 134, 193),
    Color32::from_rgb(230, 126, 34),
    Color32::from_rgb(39, 174, 96),
    Color32::from_rgb(190, 75, 145),
    Color32::from_rgb(183, 142, 35),
    Color32::from_rgb(126, 94, 190),
    Color32::from_rgb(214, 75, 75),
    Color32::from_rgb(25, 150, 155),
    Color32::from_rgb(185, 91, 52),
    Color32::from_rgb(70, 145, 105),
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
        measure_time_enabled: false,
        time_markers: [None, None],
    });
}

pub(super) fn render_graph_windows(
    ctx: &egui::Context,
    stats: Arc<SharedStats>,
    trace_ui: Arc<Mutex<TraceUiState>>,
    dark_mode: bool,
    is_running: bool,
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
                .with_inner_size([1_000.0, 620.0]),
            move |popup_ctx, _class| {
                theme::apply_theme(popup_ctx, dark_mode);
                if is_running {
                    popup_ctx.request_repaint_after(Duration::from_millis(100));
                }

                if popup_ctx.input(|input| input.viewport().close_requested()) {
                    if let Ok(mut state) = trace_ui.lock() {
                        state.graph_windows.retain(|window| window.id != id);
                    }
                    return;
                }

                render_graph_contents(id, &stats, &trace_ui, popup_ctx);
            },
        );
    }
}

fn normalize_series(series: &[GraphSeries]) -> Vec<NormalizedSeries<'_>> {
    series
        .iter()
        .map(|item| {
            let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
            for &[_, y] in &item.points {
                min = min.min(y);
                max = max.max(y);
            }

            let points = if !min.is_finite() || !max.is_finite() {
                Vec::new()
            } else if (max - min).abs() <= f64::EPSILON {
                // Flat/constant signal: place cleanly at 50% (0.5)
                item.points.iter().map(|&[x, _]| [x, 0.5]).collect()
            } else {
                let span = max - min;
                item.points
                    .iter()
                    .map(|&[x, y]| [x, (y - min) / span])
                    .collect()
            };

            NormalizedSeries {
                series: item,
                points,
                min,
                max,
            }
        })
        .collect()
}

fn render_graph_contents(
    id: u64,
    stats: &SharedStats,
    trace_ui: &Mutex<TraceUiState>,
    ctx: &egui::Context,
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
        ..
    } = &mut *state;
    let graph = &mut graph_windows[window_index];
    let catalog_can1 = dbc_can1.signal_catalog();
    let catalog_can2 = dbc_can2.signal_catalog();
    let mut series = if graph.paused {
        graph
            .paused_series
            .clone()
            .unwrap_or_else(|| collect_graph_series(stats, &graph.signals, dbc_can1, dbc_can2))
    } else {
        collect_graph_series(stats, &graph.signals, dbc_can1, dbc_can2)
    };
    if graph.paused && graph.paused_series.is_none() {
        graph.paused_series = Some(series.clone());
    }

    let mut pause_clicked = false;
    let mut clear_time_markers = false;
    egui::TopBottomPanel::top(format!("graph_title_bar_{id}")).show(ctx, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Graph title:");
            ui.add(
                egui::TextEdit::singleline(&mut graph.title)
                    .desired_width(300.0)
                    .hint_text("Enter a graph window title"),
            );
            let pause_label = if graph.paused {
                "▶ Resume Plot"
            } else {
                "⏸ Pause Plot"
            };
            if ui
                .add(egui::Button::new(pause_label).selected(graph.paused))
                .on_hover_text("Pause or resume updates to the plotted signal data")
                .clicked()
            {
                pause_clicked = true;
            }

            ui.separator();
            ui.checkbox(&mut graph.measure_time_enabled, "Measure Δt")
                .on_hover_text(
                    "Click the graph twice to place time markers and measure the interval.",
                );
            if graph.measure_time_enabled {
                ui.label("Click once for T1, then again for T2");
            }
            if let Some((t1, t2, delta)) = time_measurement(graph.time_markers) {
                ui.strong(format!(
                    "T1 {t1:.6}s   T2 {t2:.6}s   Δt {delta:.6}s ({:.3}ms)",
                    delta * 1_000.0
                ));
            } else if let Some(t1) = graph.time_markers[0] {
                ui.strong(format!("T1 {t1:.6}s"));
            }
            if graph.time_markers[0].is_some() && ui.button("Clear marks").clicked() {
                clear_time_markers = true;
            }
            ui.label(
                RichText::new("Drag: pan · Wheel: zoom at cursor · double-click: fit")
                    .small()
                    .color(AppColors::TEXT_MUTED),
            );

        });
    });
    if clear_time_markers {
        graph.time_markers = [None, None];
    }
    if pause_clicked {
        if graph.paused {
            set_graph_paused(graph, false, &[]);
            series = collect_graph_series(stats, &graph.signals, dbc_can1, dbc_can2);
        } else {
            set_graph_paused(graph, true, &series);
        }
    }

    egui::SidePanel::left(format!("graph_signals_{id}"))
        .resizable(true)
        .default_width(340.0)
        .min_width(260.0)
        .show(ctx, |ui| {
            ui.heading("Signals");
            if graph.paused {
                ui.label(
                    RichText::new("Plot updates paused")
                        .strong()
                        .color(AppColors::TX_BADGE),
                );
            }
            ui.separator();

            ui.label(RichText::new("Selected signals").strong());
            if graph.signals.is_empty() {
                ui.label(
                    RichText::new("Add signals from either CAN trace DBC below.")
                        .color(AppColors::TEXT_MUTED),
                );
            }

            let mut remove_index = None;
            for (index, signal) in graph.signals.iter().enumerate() {
                let label = graph_signal_label(signal);
                let value = series
                    .get(index)
                    .and_then(|item| item.latest_value.as_deref())
                    .unwrap_or("No data");
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!graph.paused, egui::Button::new("✖"))
                        .clicked()
                    {
                        remove_index = Some(index);
                    }
                    if let Some(item) = series.get(index) {
                        ui.colored_label(item.color, "●");
                    }
                    ui.label(RichText::new(label.clone()).color(AppColors::DBC_NAME))
                        .on_hover_text(label);
                    ui.label(value);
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
                render_signal_catalog(ui, graph, 1, &catalog_can1, &query);
                render_signal_catalog(ui, graph, 2, &catalog_can2, &query);
            });
        });

    egui::CentralPanel::default().show(ctx, |ui| {
        if graph.signals.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label("Add one or more signals from the CAN 1 or CAN 2 DBC.");
            });
            return;
        }

        let normalize = series.len() > 1;
        let normalized = if normalize {
            normalize_series(&series)
        } else {
            Vec::new()
        };

        // Lookup map so the hover tooltip can unscale Y back to the real value
        let ranges: HashMap<String, (f64, f64)> = normalized
            .iter()
            .map(|n| (n.series.label.clone(), (n.min, n.max)))
            .collect();

        let mut clicked_time = None;
        let mut plot = Plot::new(format!("signal_graph_plot_{id}"))
            .legend(egui_plot::Legend::default())
            .allow_zoom(true)
            .allow_scroll(false)
            .allow_drag(true)
            .x_axis_label("Time (s)")
            .y_axis_label(if normalize { "Normalized (%)" } else { "Value" });


        if normalize {
            plot = plot
                .y_axis_formatter(|mark, _range| format!("{:.0}%", mark.value * 100.0))
                .label_formatter(move |name, value| {
                    if name.is_empty() {
                        return format!("t = {:.4} s", value.x);
                    }
                    if let Some(&(min, max)) = ranges.get(name) {
                        let actual = if (max - min).abs() <= f64::EPSILON {
                            min
                        } else {
                            min + value.y * (max - min)
                        };
                        format!("{name}\nt = {:.4} s\nValue = {actual:.3}", value.x)
                    } else {
                        format!("{name}\nt = {:.4} s\ny = {:.3}", value.x, value.y)
                    }
                });
        } else if !series[0].value_labels.is_empty() {
            let grid_labels = series[0].value_labels.clone();
            let axis_labels = series[0].value_labels.clone();
            plot = plot
                .y_grid_spacer(move |input| enum_grid_marks(input, &grid_labels))
                .y_axis_formatter(move |mark, _range| enum_axis_label(mark.value, &axis_labels));
        }

        plot.show(ui, |plot_ui| {
            if normalize {
                for item in &normalized {
                    if !item.points.is_empty() {
                        let legend_name = if item.min.is_finite() && item.max.is_finite() {
                            format!(
                                "{} [{:.2} .. {:.2}]",
                                item.series.label, item.min, item.max
                            )
                        } else {
                            item.series.label.clone()
                        };
                        plot_ui.line(
                            Line::new(PlotPoints::from(item.points.clone()))
                                .name(legend_name)
                                .color(item.series.color),
                        );
                    }
                }
            } else if let Some(single) = series.first() {
                if !single.points.is_empty() {
                    plot_ui.line(
                        Line::new(PlotPoints::from(single.points.clone()))
                            .name(&single.label)
                            .color(single.color),
                    );
                }
            }

            for (idx, time) in graph.time_markers.iter().enumerate() {
                if let Some(time) = time {
                    plot_ui.vline(
                        VLine::new(*time)
                            .name(format!("T{}", idx + 1))
                            .color(if idx == 0 {
                                Color32::from_rgb(255, 190, 40)
                            } else {
                                Color32::from_rgb(30, 210, 230)
                            })
                            .width(2.0_f32),
                    );
                }
            }

            if graph.measure_time_enabled && plot_ui.response().clicked() {
                clicked_time = plot_ui.pointer_coordinate().map(|point| point.x);
            }

            if plot_ui.response().hovered() {
                let zoom_factor = plot_ui.ctx().input(|input| {
                    let z = input.zoom_delta();
                    if (z - 1.0).abs() > f32::EPSILON {
                        z
                    } else if input.smooth_scroll_delta.y != 0.0 {
                        (input.smooth_scroll_delta.y * 0.003).exp()
                    } else {
                        1.0
                    }
                });

                if (zoom_factor - 1.0).abs() > f32::EPSILON {
                    plot_ui.zoom_bounds_around_hovered(egui::Vec2::splat(zoom_factor));
                }
            }


        });

        if let Some(time) = clicked_time {
            add_time_marker(&mut graph.time_markers, time);
        }
    });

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

fn enum_grid_marks(input: GridInput, labels: &[(f64, String)]) -> Vec<GridMark> {
    let mut marks = labels
        .iter()
        .filter(|(value, _)| *value >= input.bounds.0 && *value <= input.bounds.1)
        .map(|(value, _)| GridMark {
            value: *value,
            step_size: 1.0,
        })
        .collect::<Vec<_>>();
    marks.sort_by(|left, right| left.value.total_cmp(&right.value));
    marks.dedup_by(|left, right| axis_values_match(left.value, right.value));
    marks
}

fn enum_axis_label(value: f64, labels: &[(f64, String)]) -> String {
    labels
        .iter()
        .find(|(numeric, _)| axis_values_match(*numeric, value))
        .map(|(_, description)| description.clone())
        .unwrap_or_else(|| format!("{value:.3}"))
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
}

fn render_signal_catalog(
    ui: &mut egui::Ui,
    graph: &mut GraphWindowState,
    channel: u8,
    catalog: &[DbcSignalInfo],
    query: &str,
) {
    let channel_label = if channel == 1 { "CAN 1" } else { "CAN 2" };
    egui::CollapsingHeader::new(format!("{channel_label} — Trace {channel} DBC"))
        .default_open(true)
        .show(ui, |ui| {
            if catalog.is_empty() {
                ui.label(RichText::new("No DBC signals loaded").color(AppColors::TEXT_MUTED));
                return;
            }

            for info in catalog {
                let display = format!(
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
                if !query.is_empty() && !display.to_ascii_lowercase().contains(query) {
                    continue;
                }

                let selection = GraphSignalSelection {
                    channel,
                    id: info.id,
                    is_extended: info.is_extended,
                    message_name: info.message_name.clone(),
                    signal_name: info.signal_name.clone(),
                };
                let selected = graph.signals.contains(&selection);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !selected && !graph.paused,
                            egui::Button::new(if selected { "Added" } else { "Add" }),
                        )
                        .clicked()
                    {
                        graph.signals.push(selection);
                    }
                    ui.label(display.clone()).on_hover_text(display);
                });
            }
        });
}

fn collect_graph_series(
    stats: &SharedStats,
    signals: &[GraphSignalSelection],
    dbc_can1: &DbcDatabase,
    dbc_can2: &DbcDatabase,
) -> Vec<GraphSeries> {
    let mut series = signals
        .iter()
        .enumerate()
        .map(|(index, signal)| GraphSeries {
            label: graph_signal_label(signal),
            color: signal_color(index),
            points: Vec::new(),
            latest_value: None,
            value_labels: Vec::new(),
        })
        .collect::<Vec<_>>();
    if series.is_empty() {
        return series;
    }
    for (index, signal) in signals.iter().enumerate() {
        let dbc = if signal.channel == 1 {
            dbc_can1
        } else {
            dbc_can2
        };
        series[index].value_labels =
            dbc.signal_value_descriptions(signal.id, signal.is_extended, &signal.signal_name);
    }

    let mut signal_indexes: HashMap<(u8, u32, bool), Vec<usize>> = HashMap::new();
    for (index, signal) in signals.iter().enumerate() {
        signal_indexes
            .entry((signal.channel, signal.id, signal.is_extended))
            .or_default()
            .push(index);
    }

    let Ok(frames) = stats.trace_frames.lock() else {
        return series;
    };
    for frame in frames.iter().rev() {
        if frame.kind != TraceEventKind::Frame || frame.protocol != TraceProtocol::Can {
            continue;
        }
        let Some(indexes) = signal_indexes.get(&(frame.channel, frame.id, frame.is_extended))
        else {
            continue;
        };
        let dbc = if frame.channel == 1 {
            dbc_can1
        } else {
            dbc_can2
        };
        let Some(decoded) = dbc.decode_signal_values(frame.id, frame.is_extended, &frame.data)
        else {
            continue;
        };

        for &index in indexes {
            let Some(value) = decoded
                .iter()
                .find(|value| value.name == signals[index].signal_name)
            else {
                continue;
            };
            if !value.numeric_value.is_finite() {
                continue;
            }
            series[index]
                .points
                .push([frame.timestamp_sec, value.numeric_value]);
            if series[index].latest_value.is_none() {
                series[index].latest_value = Some(
                    value
                        .value_description
                        .clone()
                        .unwrap_or_else(|| value.value.clone()),
                );
            }
        }
    }

    for item in &mut series {
        item.points.reverse();
        if item.points.len() > MAX_GRAPH_POINTS {
            item.points = min_max_decimate(&item.points, MAX_GRAPH_POINTS);
        }
    }
    series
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
    fn enum_y_axis_uses_descriptions_for_visible_values() {
        let labels = vec![
            (1.0, "On".to_string()),
            (0.0, "Off".to_string()),
            (1.0, "On".to_string()),
        ];
        let marks = enum_grid_marks(
            GridInput {
                bounds: (-0.5, 1.5),
                base_step_size: 0.1,
            },
            &labels,
        );

        assert_eq!(marks.len(), 2);
        assert_eq!(enum_axis_label(marks[0].value, &labels), "Off");
        assert_eq!(enum_axis_label(marks[1].value, &labels), "On");
        assert_eq!(enum_axis_label(0.5, &labels), "0.500");
    }
}
