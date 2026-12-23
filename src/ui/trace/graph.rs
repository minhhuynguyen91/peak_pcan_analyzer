use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, RichText};
use egui_plot::{Legend, Line, Plot, PlotPoints};

use super::super::theme::{self, AppColors};
use super::super::{GraphSignalSelection, GraphWindowState, TraceUiState};
use crate::dbc::{DbcDatabase, DbcSignalInfo};
use crate::filter::{TraceEventKind, TraceProtocol};
use crate::state::SharedStats;

const MAX_GRAPH_POINTS: usize = 5_000;

struct GraphSeries {
    label: String,
    points: Vec<[f64; 2]>,
    latest_value: Option<String>,
    value_labels: Vec<(f64, String)>,
}

pub(super) fn add_graph_window(trace_ui: &mut TraceUiState) {
    let id = trace_ui.next_graph_window_id;
    trace_ui.next_graph_window_id = id.wrapping_add(1).max(1);
    trace_ui.graph_windows.push(GraphWindowState {
        id,
        title: format!("Signal Graph {id}"),
        signal_search: String::new(),
        signals: Vec::new(),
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
    let series = collect_graph_series(stats, &graph.signals, dbc_can1, dbc_can2);

    egui::TopBottomPanel::top(format!("graph_title_bar_{id}")).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label("Graph title:");
            ui.add(
                egui::TextEdit::singleline(&mut graph.title)
                    .desired_width(300.0)
                    .hint_text("Enter a graph window title"),
            );
        });
    });

    egui::SidePanel::left(format!("graph_signals_{id}"))
        .resizable(true)
        .default_width(340.0)
        .min_width(260.0)
        .show(ctx, |ui| {
            ui.heading("Signals");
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
                    if ui.small_button("✖").clicked() {
                        remove_index = Some(index);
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
            ui.add(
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

        if series.iter().all(|item| item.points.is_empty()) {
            ui.label(
                RichText::new("Waiting for frames matching the selected signals.")
                    .color(AppColors::TEXT_MUTED),
            );
        }

        Plot::new(format!("signal_graph_plot_{id}"))
            .legend(Legend::default())
            .x_axis_label("Time (s)")
            .y_axis_label("Signal value")
            .label_formatter(|name, point| {
                let value = series
                    .iter()
                    .find(|item| item.label == name)
                    .and_then(|item| {
                        item.value_labels
                            .iter()
                            .find(|(numeric, _)| (*numeric - point.y).abs() < 1e-6)
                    })
                    .map(|(_, description)| description.clone())
                    .unwrap_or_else(|| format!("{:.3}", point.y));
                format!("{name}\nTime: {:.3} s\nValue: {value}", point.x)
            })
            .show(ui, |plot_ui| {
                for item in &series {
                    if !item.points.is_empty() {
                        plot_ui.line(
                            Line::new(PlotPoints::from(item.points.clone())).name(&item.label),
                        );
                    }
                }
            });
    });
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
                            !selected,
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
        .map(|signal| GraphSeries {
            label: graph_signal_label(signal),
            points: Vec::new(),
            latest_value: None,
            value_labels: Vec::new(),
        })
        .collect::<Vec<_>>();
    if series.is_empty() {
        return series;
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
        if indexes
            .iter()
            .all(|&index| series[index].points.len() >= MAX_GRAPH_POINTS)
        {
            continue;
        }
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
            if series[index].points.len() >= MAX_GRAPH_POINTS {
                continue;
            }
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
            if let Some(description) = &value.value_description {
                if !series[index]
                    .value_labels
                    .iter()
                    .any(|(numeric, _)| (*numeric - value.numeric_value).abs() < 1e-6)
                {
                    series[index]
                        .value_labels
                        .push((value.numeric_value, description.clone()));
                }
            }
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
    }
    series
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
}
