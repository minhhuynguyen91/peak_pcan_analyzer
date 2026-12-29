use crate::stats::{BusStatsManager, ChannelBusStats, IdTimingStats};
use eframe::egui;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SortColumn {
    Id,
    Count,
    Freq,
    Nominal,
    Last,
    Min,
    Avg,
    Max,
    Jitter,
    StdDev,
    Timeouts,
}

pub struct BusStatsWindowState {
    pub open: bool,
    pub selected_channel: usize,
    pub paused: bool,
    pub selected_id: Option<(u32, bool)>,
    pub sort_col: SortColumn,
    pub sort_asc: bool,
    pub warn_pct: f64,
    pub err_pct: f64,
    frozen_snapshot: Option<ChannelBusStats>,
}

impl Default for BusStatsWindowState {
    fn default() -> Self {
        Self {
            open: false,
            selected_channel: 0,
            paused: false,
            selected_id: None,
            sort_col: SortColumn::Id,
            sort_asc: true,
            warn_pct: 10.0,
            err_pct: 25.0,
            frozen_snapshot: None,
        }
    }
}

impl BusStatsWindowState {
    /// Renders the Bus Statistics & Cycle-Time Jitter window.
    /// `msg_names` maps `(can_id, is_extended)` -> DBC/ARXML message name.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        manager: &mut BusStatsManager,
        msg_names: &HashMap<(u32, bool), String>,
        dark_mode: bool,
    ) {
        if !self.open {
            return;
        }

        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("bus_stats_window"),
            egui::ViewportBuilder::default()
                .with_title("Bus Statistics & Cycle-Time Jitter")
                .with_inner_size([960.0, 560.0]),
            |popup_ctx, _class| {
                crate::ui::theme::apply_theme(popup_ctx, dark_mode);

                if popup_ctx.input(|i| i.viewport().close_requested()) {
                    self.open = false;
                    return;
                }

                egui::CentralPanel::default().show(popup_ctx, |ui| {
                // --- Top Toolbar ---
                ui.horizontal(|ui| {
                    ui.label("Channel:");
                    for (idx, label) in [(0, "Channel A"), (1, "Channel B")] {
                        if ui
                            .selectable_label(self.selected_channel == idx, label)
                            .clicked()
                        {
                            self.selected_channel = idx;
                            self.selected_id = None;
                            self.frozen_snapshot = None;
                        }
                    }

                    ui.separator();
                    let pause_label = if self.paused { "▶ Resume UI" } else { "⏸ Pause UI" };
                    if ui.button(pause_label).clicked() {
                        self.paused = !self.paused;
                        if self.paused {
                            self.frozen_snapshot = manager.channel(self.selected_channel).cloned();
                        } else {
                            self.frozen_snapshot = None;
                        }
                    }

                    if ui.button("Reset Stats").clicked() {
                        if let Some(ch) = manager.channel_mut(self.selected_channel) {
                            ch.reset();
                        }
                        self.frozen_snapshot = None;
                        self.selected_id = None;
                    }

                    if ui.button("Export CSV").clicked() {
                        let active_stats = if self.paused {
                            self.frozen_snapshot.as_ref()
                        } else {
                            manager.channel(self.selected_channel)
                        };
                        if let Some(stats) = active_stats {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("CSV", &["csv"])
                                .set_file_name("bus_stats.csv")
                                .save_file()
                            {
                                let label = if self.selected_channel == 0 {
                                    "Channel A"
                                } else {
                                    "Channel B"
                                };
                                let _ = crate::export::export_bus_stats_csv(
                                    &path,
                                    label,
                                    stats,
                                    msg_names,
                                );
                            }
                        }
                    }

                    ui.separator();
                    ui.label("Warn %:");
                    ui.add(
                        egui::DragValue::new(&mut self.warn_pct)
                            .range(1.0..=100.0)
                            .speed(0.5),
                    );
                    ui.label("Error %:");
                    ui.add(
                        egui::DragValue::new(&mut self.err_pct)
                            .range(1.0..=200.0)
                            .speed(0.5),
                    );
                });

                ui.separator();

                let active_stats = if self.paused {
                    self.frozen_snapshot.clone()
                } else {
                    manager.channel(self.selected_channel).cloned()
                };

                let Some(stats) = active_stats.as_ref() else {
                    ui.label("Channel statistics unavailable.");
                    return;
                };

                // --- Summary Health Cards ---
                self.render_summary_cards(ui, stats);
                ui.add_space(6.0);
                ui.separator();

                // --- Per-ID Cycle-Time & Jitter Table ---
                self.render_id_table(ui, stats, msg_names);

                // --- Selected ID Jitter Histogram Drawer ---
                if let Some(sel_key) = self.selected_id {
                    if let Some(id_stats) = stats.ids.get(&sel_key) {
                        ui.separator();
                        let name = msg_names
                            .get(&sel_key)
                            .map(|s| s.as_str())
                            .unwrap_or("Unknown");
                        self.render_histogram_drawer(ui, sel_key, name, id_stats);
                    }
                }
            });
            });
    }

    fn render_summary_cards(&self, ui: &mut egui::Ui, stats: &ChannelBusStats) {
        ui.columns(4, |cols| {
            // Card 1: Bus Load
            cols[0].group(|ui| {
                ui.strong("Bus Load");
                let load = stats.bus_load_pct as f32;
                let color = if load > 75.0 {
                    egui::Color32::from_rgb(220, 60, 60)
                } else if load > 50.0 {
                    egui::Color32::from_rgb(230, 175, 40)
                } else {
                    egui::Color32::from_rgb(60, 185, 95)
                };
                ui.add(
                    egui::ProgressBar::new((load / 100.0).clamp(0.0, 1.0))
                        .fill(color)
                        .text(format!("{:.1}%", stats.bus_load_pct)),
                );
                ui.small(format!("Peak: {:.1}%", stats.peak_bus_load_pct));
            });

            // Card 2: Frame Rate
            cols[1].group(|ui| {
                ui.strong("Throughput");
                ui.label(format!("{:.0} fps", stats.fps));
                ui.small(format!(
                    "Total: {} | Burst(10ms): {}",
                    stats.total_frames, stats.peak_burst_10ms
                ));
            });

            // Card 3: Frame Breakdown
            cols[2].group(|ui| {
                ui.strong("Frame Types");
                ui.label(format!(
                    "Std: {} | Ext: {}",
                    stats.std_frames, stats.ext_frames
                ));
                ui.small(format!("CAN FD: {}", stats.fd_frames));
            });

            // Card 4: Errors
            cols[3].group(|ui| {
                ui.strong("Error Frames");
                let err_color = if stats.error_frames > 0 {
                    egui::Color32::from_rgb(225, 70, 70)
                } else {
                    ui.visuals().text_color()
                };
                ui.colored_label(err_color, format!("Total: {}", stats.error_frames));
                ui.small(format!("Rate: {:.1} err/s", stats.error_fps));
            });
        });
    }

    fn render_id_table(
        &mut self,
        ui: &mut egui::Ui,
        stats: &ChannelBusStats,
        msg_names: &HashMap<(u32, bool), String>,
    ) {
        let mut rows: Vec<((u32, bool), &IdTimingStats)> =
            stats.ids.iter().map(|(&k, v)| (k, v)).collect();

        rows.sort_by(|a, b| {
            let ord = match self.sort_col {
                SortColumn::Id => a.0.cmp(&b.0),
                SortColumn::Count => a.1.count.cmp(&b.1.count),
                SortColumn::Freq => a.1.frequency_hz().total_cmp(&b.1.frequency_hz()),
                SortColumn::Nominal => a
                    .1
                    .nominal_cycle_ms
                    .unwrap_or(0.0)
                    .total_cmp(&b.1.nominal_cycle_ms.unwrap_or(0.0)),
                SortColumn::Last => a.1.last_dt_ms.total_cmp(&b.1.last_dt_ms),
                SortColumn::Min => a.1.min_dt_ms.total_cmp(&b.1.min_dt_ms),
                SortColumn::Avg => a.1.mean_dt_ms.total_cmp(&b.1.mean_dt_ms),
                SortColumn::Max => a.1.max_dt_ms.total_cmp(&b.1.max_dt_ms),
                SortColumn::Jitter => a.1.max_jitter_ms().total_cmp(&b.1.max_jitter_ms()),
                SortColumn::StdDev => a.1.std_dev_ms().total_cmp(&b.1.std_dev_ms()),
                SortColumn::Timeouts => a.1.timeout_count.cmp(&b.1.timeout_count),
            };
            if self.sort_asc { ord } else { ord.reverse() }
        });

        let table_height = if self.selected_id.is_some() {
            ui.available_height() - 140.0
        } else {
            ui.available_height()
        }
        .max(160.0);

        egui::ScrollArea::vertical()
            .max_height(table_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("bus_stats_id_grid")
                    .num_columns(13)
                    .striped(true)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        self.sort_header(ui, "ID", SortColumn::Id);
                        ui.strong("Name");
                        ui.strong("Type");
                        self.sort_header(ui, "Count", SortColumn::Count);
                        self.sort_header(ui, "Rate (Hz)", SortColumn::Freq);
                        self.sort_header(ui, "Nom (ms)", SortColumn::Nominal);
                        self.sort_header(ui, "Last (ms)", SortColumn::Last);
                        self.sort_header(ui, "Min (ms)", SortColumn::Min);
                        self.sort_header(ui, "Avg (ms)", SortColumn::Avg);
                        self.sort_header(ui, "Max (ms)", SortColumn::Max);
                        self.sort_header(ui, "Jitter (±ms)", SortColumn::Jitter);
                        self.sort_header(ui, "StdDev", SortColumn::StdDev);
                        self.sort_header(ui, "Timeouts", SortColumn::Timeouts);
                        ui.end_row();

                        for ((id, is_ext), s) in rows {
                            let dev_pct = s.deviation_pct();
                            let row_color = if s.timeout_count > 0 || dev_pct >= self.err_pct {
                                Some(egui::Color32::from_rgb(230, 75, 75))
                            } else if dev_pct >= self.warn_pct {
                                Some(egui::Color32::from_rgb(235, 180, 45))
                            } else {
                                None
                            };

                            let id_str = if is_ext {
                                format!("0x{:08X}", id)
                            } else {
                                format!("0x{:03X}", id)
                            };
                            let selected = self.selected_id == Some((id, is_ext));
                            if ui.selectable_label(selected, id_str).clicked() {
                                self.selected_id = if selected { None } else { Some((id, is_ext)) };
                            }

                            let name = msg_names
                                .get(&(id, is_ext))
                                .map(|n| n.as_str())
                                .unwrap_or("-");
                            self.colored_cell(ui, name, row_color);
                            self.colored_cell(
                                ui,
                                if s.is_fd { "CAN FD" } else { "CAN" },
                                row_color,
                            );
                            self.colored_cell(ui, &s.count.to_string(), row_color);
                            self.colored_cell(
                                ui,
                                &format!("{:.1}", s.frequency_hz()),
                                row_color,
                            );
                            self.colored_cell(
                                ui,
                                &s.nominal_cycle_ms
                                    .map(|n| format!("{:.2}", n))
                                    .unwrap_or_else(|| "-".into()),
                                row_color,
                            );
                            self.colored_cell(ui, &format!("{:.2}", s.last_dt_ms), row_color);
                            self.colored_cell(ui, &format!("{:.2}", s.min_dt_ms), row_color);
                            self.colored_cell(ui, &format!("{:.2}", s.mean_dt_ms), row_color);
                            self.colored_cell(ui, &format!("{:.2}", s.max_dt_ms), row_color);
                            self.colored_cell(
                                ui,
                                &format!("{:.2}", s.max_jitter_ms()),
                                row_color,
                            );
                            self.colored_cell(ui, &format!("{:.3}", s.std_dev_ms()), row_color);
                            self.colored_cell(ui, &s.timeout_count.to_string(), row_color);
                            ui.end_row();
                        }
                    });
            });
    }

    fn sort_header(&mut self, ui: &mut egui::Ui, label: &str, col: SortColumn) {
        let text = if self.sort_col == col {
            if self.sort_asc {
                format!("{} ▲", label)
            } else {
                format!("{} ▼", label)
            }
        } else {
            label.to_string()
        };
        if ui.button(text).clicked() {
            if self.sort_col == col {
                self.sort_asc = !self.sort_asc;
            } else {
                self.sort_col = col;
                self.sort_asc = true;
            }
        }
    }

    fn colored_cell(&self, ui: &mut egui::Ui, text: &str, color: Option<egui::Color32>) {
        if let Some(c) = color {
            ui.colored_label(c, text);
        } else {
            ui.label(text);
        }
    }

    fn render_histogram_drawer(
        &mut self,
        ui: &mut egui::Ui,
        key: (u32, bool),
        name: &str,
        stats: &IdTimingStats,
    ) {
        let center = stats.nominal_cycle_ms.unwrap_or(stats.mean_dt_ms);
        ui.horizontal(|ui| {
            ui.strong(format!(
                "Cycle-Time Distribution: 0x{:X} ({}) — Center: {:.2} ms (±25% span)",
                key.0, name, center
            ));
            if ui.small_button("Close").clicked() {
                self.selected_id = None;
            }
        });

        let desired_size = egui::vec2(ui.available_width(), 90.0);
        let (rect, _response) = ui.allocate_exact_size(desired_size, egui::Sense::hover());
        let painter = ui.painter_at(rect);

        painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);

        let max_bucket = (*stats.histogram.iter().max().unwrap_or(&1)).max(1) as f32;
        let bar_w = rect.width() / 21.0;

        for (i, &count) in stats.histogram.iter().enumerate() {
            let frac = count as f32 / max_bucket;
            let bar_h = frac * (rect.height() - 12.0);
            let x0 = rect.left() + i as f32 * bar_w + 1.5;
            let x1 = x0 + (bar_w - 3.0).max(2.0);
            let y1 = rect.bottom() - 4.0;
            let y0 = y1 - bar_h;

            // Center bucket (index 10) highlighted green, outer buckets amber/red
            let dist = (i as isize - 10).abs();
            let color = if dist <= 1 {
                egui::Color32::from_rgb(65, 190, 100)
            } else if dist <= 4 {
                egui::Color32::from_rgb(75, 155, 230)
            } else {
                egui::Color32::from_rgb(230, 165, 50)
            };

            if count > 0 {
                painter.rect_filled(
                    egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1)),
                    2.0,
                    color,
                );
            }
        }

        // Center nominal vertical line
        let center_x = rect.center().x;
        painter.line_segment(
            [
                egui::pos2(center_x, rect.top()),
                egui::pos2(center_x, rect.bottom()),
            ],
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(160)),
        );
    }
}
