use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};

use super::PcanProFdApp;
use crate::filter::AnalysisFilter;

pub fn render_trace_with_filter(app: &mut PcanProFdApp, ui: &mut egui::Ui) {
    // 1. CANoe Trace Mini-Toolbar (Filter Toggle + <Search> + Clear)
    ui.horizontal(|ui| {
        let filter_btn = egui::Button::new(
            RichText::new("⧩ Analysis Filter").strong(),
        )
        .selected(app.filter.sidebar_open);

        if ui
            .add(filter_btn)
            .on_hover_text("Show/Hide Analysis Filter Tree")
            .clicked()
        {
            app.filter.sidebar_open = !app.filter.sidebar_open;
        }

        ui.separator();

        // <Search> bar matching your CANoe screenshot
        ui.label("🔍");
        ui.add(
            egui::TextEdit::singleline(&mut app.filter.search_query)
                .hint_text("<Search ID or Data, e.g. 404>")
                .desired_width(220.0),
        );
        if !app.filter.search_query.is_empty() && ui.button("✖").clicked() {
            app.filter.search_query.clear();
        }

        ui.separator();

        if ui.button("🗑 Clear Trace").clicked() {
            if let Ok(mut trace) = app.stats.trace_frames.lock() {
                trace.clear();
            }
        }
    });

    ui.separator();

    // 2. Left Collapsible "Filter Group 0" Panel (Stop Filter & Pass Filter)
    if app.filter.sidebar_open {
        egui::SidePanel::left("canoe_analysis_filter_panel")
            .resizable(true)
            .default_width(240.0)
            .min_width(200.0)
            .show_inside(ui, |ui| {
                render_filter_sidebar(&mut app.filter, ui);
            });
    }

    // 3. Right Virtual-Scrolled Trace Table
    egui::CentralPanel::default().show_inside(ui, |ui| {
        render_trace_table(app, ui);
    });
}

fn render_filter_sidebar(filter: &mut AnalysisFilter, ui: &mut egui::Ui) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.checkbox(
            &mut filter.group_enabled,
            RichText::new("Filter Group 0").strong(),
        );
        ui.separator();

        ui.add_enabled_ui(filter.group_enabled, |ui| {
            // --- STOP FILTER (Red minus) ---
            ui.horizontal(|ui| {
                ui.checkbox(&mut filter.stop_filter_enabled, "");
                ui.label(RichText::new("⛔ Stop filter").color(Color32::LIGHT_RED).strong());
            });

            ui.indent("stop_filter_indent", |ui| {
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut filter.stop_id_input)
                            .hint_text("Hex ID (e.g. 101)")
                            .desired_width(110.0),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.button("+").clicked() || enter) {
                        if let Some(id) = AnalysisFilter::parse_can_id(&filter.stop_id_input) {
                            filter.stop_ids.insert(id);
                            filter.stop_id_input.clear();
                        }
                    }
                });

                if filter.stop_ids.is_empty() {
                    ui.label(RichText::new("Add IDs to block").weak().italics());
                } else {
                    let mut to_remove = None;
                    for &id in &filter.stop_ids {
                        ui.horizontal(|ui| {
                            ui.label(format!("└ 0x{:X}", id));
                            if ui.small_button("✖").clicked() {
                                to_remove = Some(id);
                            }
                        });
                    }
                    if let Some(id) = to_remove {
                        filter.stop_ids.remove(&id);
                    }
                }
            });

            ui.add_space(10.0);

            // --- PASS FILTER (Green plus) ---
            ui.horizontal(|ui| {
                ui.checkbox(&mut filter.pass_filter_enabled, "");
                ui.label(
                    RichText::new("✅ Pass filter")
                        .color(Color32::LIGHT_GREEN)
                        .strong(),
                );
            });

            ui.indent("pass_filter_indent", |ui| {
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut filter.pass_id_input)
                            .hint_text("Hex ID (e.g. 404)")
                            .desired_width(110.0),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.button("+").clicked() || enter) {
                        if let Some(id) = AnalysisFilter::parse_can_id(&filter.pass_id_input) {
                            filter.pass_ids.insert(id);
                            filter.pass_id_input.clear();
                        }
                    }
                });

                if filter.pass_ids.is_empty() {
                    ui.label(RichText::new("Add IDs to pass").weak().italics());
                } else {
                    let mut to_remove = None;
                    for &id in &filter.pass_ids {
                        ui.horizontal(|ui| {
                            ui.label(format!("└ 0x{:X}", id));
                            if ui.small_button("✖").clicked() {
                                to_remove = Some(id);
                            }
                        });
                    }
                    if let Some(id) = to_remove {
                        filter.pass_ids.remove(&id);
                    }
                }
            });
        });

        ui.add_space(12.0);
        ui.separator();
        ui.label(RichText::new("Other").strong());
        ui.checkbox(&mut filter.show_changed_only, "Show changed events only");
    });
}

fn render_trace_table(app: &PcanProFdApp, ui: &mut egui::Ui) {
    let Ok(frames_guard) = app.stats.trace_frames.lock() else {
        return;
    };
    let filtered = app.filter.apply(&frames_guard);

    TableBuilder::new(ui)
        .striped(true)
        .resizable(true)
        .stick_to_bottom(true)
        .column(Column::initial(95.0).at_least(70.0))  // Time
        .column(Column::initial(55.0).at_least(40.0))  // Ch
        .column(Column::initial(45.0).at_least(35.0))  // Dir
        .column(Column::initial(95.0).at_least(70.0))  // ID
        .column(Column::initial(45.0).at_least(35.0))  // DLC
        .column(Column::remainder().at_least(150.0))   // Data
        .header(22.0, |mut header| {
            header.col(|ui| { ui.strong("Time"); });
            header.col(|ui| { ui.strong("Ch"); });
            header.col(|ui| { ui.strong("Dir"); });
            header.col(|ui| { ui.strong("ID"); });
            header.col(|ui| { ui.strong("DLC"); });
            header.col(|ui| { ui.strong("Data (Hex)"); });
        })
        .body(|body| {
            body.rows(20.0, filtered.len(), |mut row| {
                let frame = filtered[row.index()];
                row.col(|ui| { ui.monospace(format!("{:.4}", frame.timestamp_sec)); });
                row.col(|ui| { ui.monospace(format!("CAN {}", frame.channel)); });
                row.col(|ui| { ui.monospace(if frame.is_rx { "Rx" } else { "Tx" }); });
                row.col(|ui| { ui.monospace(frame.id_hex()); });
                row.col(|ui| { ui.monospace(format!("{}", frame.data.len())); });
                row.col(|ui| { ui.monospace(frame.data_hex()); });
            });
        });
}
