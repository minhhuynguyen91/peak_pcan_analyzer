use crate::stats::{BusStatsManager, ChannelBusStats, IdTimingStats};
use eframe::egui;
use egui::{Color32, CornerRadius, Frame, Grid, Label, Margin, RichText, ScrollArea, Ui};
use std::collections::HashMap;

#[derive(PartialEq, Eq, Clone, Copy)]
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
    pub min_jitter_ms: f64,
    pub search_query: String,
    pub only_violations: bool,
    pub show_help: bool,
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
            err_pct: 50.0,
            min_jitter_ms: 2.0,
            search_query: String::new(),
            only_violations: false,
            show_help: false,
            frozen_snapshot: None,
        }
    }
}

impl BusStatsWindowState {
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
                .with_inner_size([960.0, 580.0]),
            |popup_ctx, _class| {
                crate::ui::theme::apply_theme(popup_ctx, dark_mode);
                if popup_ctx.input(|i| i.viewport().close_requested()) {
                    self.open = false;
                    return;
                }

                egui::CentralPanel::default().show(popup_ctx, |ui| {
                    // Top toolbar: channel switch, pause, reset, export, thresholds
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

                        let pause_label = if self.paused {
                            "▶ Resume UI"
                        } else {
                            "⏸ Pause UI"
                        };
                        if ui.button(pause_label).clicked() {
                            self.paused = !self.paused;
                            if self.paused {
                                self.frozen_snapshot =
                                    manager.channel(self.selected_channel).cloned();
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
                                        &path, label, stats, msg_names,
                                    );
                                }
                            }
                        }

                        ui.separator();

                        if ui.button("Help").clicked() {
                            self.show_help = !self.show_help;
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

                        ui.label("Min Jitter (ms):");
                        ui.add(
                            egui::DragValue::new(&mut self.min_jitter_ms)
                                .range(0.0..=50.0)
                                .speed(0.1),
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
                        self.render_help_window(popup_ctx);
                        return;
                    };

                    self.render_summary_cards(ui, stats);
                    ui.add_space(6.0);
                    ui.separator();

                    // Filter & search bar
                    ui.horizontal(|ui| {
                        ui.label("Filter:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search_query)
                                .hint_text("ID (0x123) or message name...")
                                .desired_width(220.0),
                        );
                        if !self.search_query.is_empty() && ui.small_button("✕").clicked() {
                            self.search_query.clear();
                        }

                        ui.separator();

                        ui.checkbox(&mut self.only_violations, "Only Warnings / Violations");
                    });
                    ui.add_space(4.0);

                    self.render_id_table(ui, stats, msg_names);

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

                    self.render_help_window(popup_ctx);
                });
            },
        );
    }

    fn render_summary_cards(&self, ui: &mut egui::Ui, stats: &ChannelBusStats) {
        ui.columns(4, |cols| {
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

            cols[1].group(|ui| {
                ui.strong("Throughput");
                ui.label(format!("{:.0} fps", stats.fps));
                ui.small(format!(
                    "Total: {} | Burst(10ms): {}",
                    stats.total_frames, stats.peak_burst_10ms
                ));
            });

            cols[2].group(|ui| {
                ui.strong("Frame Types");
                ui.label(format!(
                    "Std: {} | Ext: {}",
                    stats.std_frames, stats.ext_frames
                ));
                ui.small(format!("CAN FD: {}", stats.fd_frames));
            });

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
        let query = self.search_query.trim().to_ascii_lowercase();
        let mut rows: Vec<((u32, bool), &IdTimingStats)> = stats
            .ids
            .iter()
            .filter(|(&(id, is_ext), s)| {
                let dev_pct = s.deviation_pct();
                let is_flagged = s.timeout_count > 0
                    || (dev_pct >= self.warn_pct && s.max_jitter_ms() >= self.min_jitter_ms);
                if self.only_violations && !is_flagged {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                let id_hex = if is_ext {
                    format!("0x{:08x}", id)
                } else {
                    format!("0x{:03x}", id)
                };
                let id_plain = format!("{:x}", id);
                let name = msg_names
                    .get(&(id, is_ext))
                    .map(|n| n.to_ascii_lowercase())
                    .unwrap_or_default();
                id_hex.contains(&query)
                    || id_plain.contains(&query)
                    || id.to_string().contains(&query)
                    || name.contains(&query)
            })
            .map(|(&k, v)| (k, v))
            .collect();
        rows.sort_by(|a, b| {
            let ord = match self.sort_col {
                SortColumn::Id => a.0.cmp(&b.0),
                SortColumn::Count => a.1.count.cmp(&b.1.count),
                SortColumn::Freq => a.1.frequency_hz().total_cmp(&b.1.frequency_hz()),
                SortColumn::Nominal => {
                    a.1.nominal_cycle_ms
                        .unwrap_or(0.0)
                        .total_cmp(&b.1.nominal_cycle_ms.unwrap_or(0.0))
                }
                SortColumn::Last => a.1.last_dt_ms.total_cmp(&b.1.last_dt_ms),
                SortColumn::Min => a.1.min_dt_ms.total_cmp(&b.1.min_dt_ms),
                SortColumn::Avg => a.1.mean_dt_ms.total_cmp(&b.1.mean_dt_ms),
                SortColumn::Max => a.1.max_dt_ms.total_cmp(&b.1.max_dt_ms),
                SortColumn::Jitter => a.1.max_jitter_ms().total_cmp(&b.1.max_jitter_ms()),
                SortColumn::StdDev => a.1.std_dev_ms().total_cmp(&b.1.std_dev_ms()),
                SortColumn::Timeouts => a.1.timeout_count.cmp(&b.1.timeout_count),
            };
            if self.sort_asc {
                ord
            } else {
                ord.reverse()
            }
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
                            let row_color = if s.timeout_count > 0
                                || (dev_pct >= self.err_pct
                                    && s.max_jitter_ms() >= self.min_jitter_ms)
                            {
                                Some(egui::Color32::from_rgb(230, 75, 75))
                            } else if dev_pct >= self.warn_pct
                                && s.max_jitter_ms() >= self.min_jitter_ms
                            {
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
                            self.colored_cell(ui, &format!("{:.1}", s.frequency_hz()), row_color);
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
                            self.colored_cell(ui, &format!("{:.2}", s.max_jitter_ms()), row_color);
                            self.colored_cell(ui, &format!("{:.3}", s.std_dev_ms()), row_color);
                            self.colored_cell(ui, &s.timeout_count.to_string(), row_color);
                            ui.end_row();
                        }
                    });
            });
    }
    fn render_help_window(&mut self, ctx: &egui::Context) {
        if !self.show_help {
            return;
        }
        let green = Color32::from_rgb(60, 185, 95);
        let yellow = Color32::from_rgb(235, 180, 45);
        let red = Color32::from_rgb(230, 75, 75);
        let mut open = self.show_help;
        egui::Window::new("Bus Statistics & Cycle-Time Jitter — Help")
    .open(&mut open)
    .default_width(640.0)
    .default_height(480.0)
    .resizable(true)
    .collapsible(false)
    .show(ctx, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                    Frame::new()
                    .inner_margin(Margin {
                            right: 12,
                            ..Margin::ZERO
                        })
                    .show(ui, |ui| {
                            ui.heading(
                                RichText::new("Bus Statistics & Cycle-Time Jitter Guide").strong(),
                            );
                            ui.add_space(2.0);
                            ui.add(
                                Label::new(
                                    RichText::new(
                                        "Monitors real-time bus utilization and verifies whether ECUs transmit cyclic
                                        messages on schedule. All timing calculations run continuously in the background
                                        with O(1) memory per CAN ID.",
                                    )
                                    .color(ui.visuals().weak_text_color()),
                                )
                                .wrap(),
                            );
                            ui.add_space(8.0);
                            section_card(ui, "1. Top Summary Cards (250 ms Rolling Window)", |ui| {
                                    kv_grid(ui, "guide_summary_grid", |ui| {
                                            grid_row_rich(ui, "Bus Load (%)", |ui| {
                                                    ui.horizontal_wrapped(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 4.0;
                                                            ui.label("Estimated wire occupancy from bitrates, payload length, CAN FD BRS, and average bit-stuffing. Peak shows the highest 250 ms load since reset:");
                                                            ui.label(RichText::new("<50% Green").color(green).strong());
                                                            ui.label("·");
                                                            ui.label(RichText::new("50–75% Yellow").color(yellow).strong());
                                                            ui.label("·");
                                                            ui.label(RichText::new(">75% Red").color(red).strong());
                                                        });
                                                });
                                            grid_row(
                                                ui,
                                                "Throughput",
                                                "Live frames per second (fps), total frames captured, and Burst (10 ms) — the highest frame count seen in any 10 ms window (useful for spotting message bunching).",
                                            );
                                            grid_row(
                                                ui,
                                                "Frame Types",
                                                "Breakdown of Classic Standard (11-bit), Classic Extended (29-bit), and CAN FD frames.",
                                            );
                                            grid_row(
                                                ui,
                                                "Error Frames",
                                                "Total CAN error frames and live error rate (err/s). Non-zero counts indicate wiring, termination, or bitrate mismatches.",
                                            );
                                        });
                                });
                            ui.add_space(8.0);
                            section_card(ui, "2. Toolbar Controls & Thresholds", |ui| {
                                    kv_grid(ui, "guide_toolbar_grid", |ui| {
                                            grid_row(
                                                ui,
                                                "Channel A / B",
                                                "Switches the active view between PCAN channels.",
                                            );
                                            grid_row(
                                                ui,
                                                "Pause / Resume UI",
                                                "Freezes the table and cards for inspection while background capture continues uninterrupted.",
                                            );
                                            grid_row(
                                                ui,
                                                "Reset Stats",
                                                "Clears Min/Max, Jitter, Timeouts, Peak Load, and Histograms. Always click Reset after ECUs finish booting or after bus pauses.",
                                            );
                                            grid_row(
                                                ui,
                                                "Export CSV",
                                                "Exports the currently displayed per-ID table (uses the frozen snapshot if UI is paused).",
                                            );
                                            grid_row(
                                                ui,
                                                "Warn % / Error %",
                                                "Percentage deviation from Nominal cycle time required to highlight a row yellow or red.",
                                            );
                                            grid_row(
                                                ui,
                                                "Min Jitter (ms)",
                                                "Minimum absolute jitter floor (default 2.0 ms). Prevents normal ~1 ms Windows/USB polling latency from falsely flagging fast 1–5 ms cyclic frames.",
                                            );
                                        });
                                });
                            ui.add_space(8.0);
                            section_card(ui, "3. Per-ID Table Columns Explained", |ui| {
                                    kv_grid(ui, "guide_columns_grid", |ui| {
                                            grid_row(
                                                ui,
                                                "ID / Name / Type",
                                                "Hex CAN ID, DBC/ARXML message name, and protocol (CAN or CAN FD).",
                                            );
                                            grid_row(
                                                ui,
                                                "Count & Rate (Hz)",
                                                "Total frames received for this ID and average frequency (1000 / Avg ms).",
                                            );
                                            grid_row(
                                                ui,
                                                "Nom (ms)",
                                                "Expected cycle time from DBC 'GenMsgCycleTime' (applied only to cyclic frames where GenMsgSendType == 0). Shows '-' for event-driven messages.",
                                            );
                                            grid_row(
                                                ui,
                                                "Last / Min / Avg / Max",
                                                "Time interval (Δt in ms) between consecutive arrivals of this ID.",
                                            );
                                            grid_row(
                                                ui,
                                                "Jitter (±ms)",
                                                "Worst-case deviation from Nominal: max(|Max - Nom|, |Min - Nom|). For event frames without a nominal time, shows half the peak-to-peak spread: (Max - Min) / 2.",
                                            );
                                            grid_row(
                                                ui,
                                                "StdDev (ms)",
                                                "Standard deviation of Δt (Welford's online algorithm). Low StdDev with high Max means rare occasional spikes; high StdDev means constant timing instability.",
                                            );
                                            grid_row(
                                                ui,
                                                "Timeouts",
                                                "Number of times a frame arrived later than max(1.8 × Nom, Nom + 3.0 ms), indicating a dropped or delayed cyclic transmission.",
                                            );
                                        });
                                });
                            ui.add_space(8.0);
                            section_card(ui, "4. Row Highlighting & Histogram Drawer", |ui| {
kv_grid(ui, "guide_highlighting_grid", |ui| {
                            grid_row_colored(
                                ui,
                                "● Red Row",
                                red,
                                "Timeouts > 0, OR (Deviation % >= Error % AND Jitter >= Min Jitter ms).",
                            );
                            grid_row_colored(
                                ui,
                                "● Yellow Row",
                                yellow,
                                "Deviation % >= Warn % AND Jitter >= Min Jitter ms.",
                            );
                            grid_row_colored(
                                ui,
                                "○ Uncolored Row",
                                ui.visuals().text_color(),
                                "Within tolerance, or event-triggered message (no nominal cycle time).",
                            );
                            grid_row(
                                ui,
                                "Cycle-Time Histogram",
                                "Click any ID row to open a 21-bucket distribution chart spanning ±25% around Nominal (or Avg). Green center bars = on-time; outer amber bars = early/late jitter.",
                            );
                        });
                });
        });
});
});
        self.show_help = open;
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
fn section_card(ui: &mut Ui, title: &str, add_contents: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(title)
                    .size(14.5)
                    .strong()
                    .color(ui.visuals().strong_text_color()),
            );
            ui.separator();
            ui.add_space(2.0);
            add_contents(ui);
        });
}
fn kv_grid(ui: &mut Ui, id_salt: &str, add_rows: impl FnOnce(&mut Ui)) {
    Grid::new(id_salt)
        .num_columns(2)
        .spacing([14.0, 6.0])
        .striped(true)
        .show(ui, add_rows);
}
fn grid_row(ui: &mut Ui, key: &str, desc: &str) {
    ui.label(RichText::new(key).strong());
    ui.add(Label::new(desc).wrap());
    ui.end_row();
}
fn grid_row_colored(ui: &mut Ui, key: &str, color: Color32, desc: &str) {
    ui.label(RichText::new(key).strong().color(color));
    ui.add(Label::new(desc).wrap());
    ui.end_row();
}
fn grid_row_rich(ui: &mut Ui, key: &str, add_desc: impl FnOnce(&mut Ui)) {
    ui.label(RichText::new(key).strong());
    add_desc(ui);
    ui.end_row();
}
