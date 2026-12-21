use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};

use super::PcanProFdApp;
use crate::dbc::DbcDatabase;

pub fn render_trace_with_filter(app: &mut PcanProFdApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let filter_btn = egui::Button::new(RichText::new("⧩ Analysis Filter").strong())
            .selected(app.filter.sidebar_open);

        if ui
            .add(filter_btn)
            .on_hover_text("Show/Hide Analysis Filter Tree")
            .clicked()
        {
            app.filter.sidebar_open = !app.filter.sidebar_open;
        }

        ui.separator();

        if ui.button("📂 Load DBC").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Vector DBC", &["dbc"])
                .pick_file()
            {
                match DbcDatabase::load_from_path(&path) {
                    Ok(db) => {
                        app.dbc = db;
                        app.dbc_error = None;
                    }
                    Err(e) => app.dbc_error = Some(e),
                }
            }
        }

        if let Some(name) = &app.dbc.loaded_file_name {
            ui.label(RichText::new(format!("📄 {name}")).color(Color32::LIGHT_BLUE));
        }

        ui.separator();

        ui.label("🔍");
        ui.add(
            egui::TextEdit::singleline(&mut app.filter.search_query)
                .hint_text("<Search Name, ID, or Data>")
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

    if app.filter.sidebar_open {
        egui::SidePanel::left("canoe_analysis_filter_panel")
            .resizable(true)
            .default_width(250.0)
            .min_width(200.0)
            .show_inside(ui, |ui| {
                render_filter_sidebar(app, ui);
            });
    }

    egui::CentralPanel::default().show_inside(ui, |ui| {
        render_trace_table(app, ui);
    });
}

fn render_filter_sidebar(app: &mut PcanProFdApp, ui: &mut egui::Ui) {
    let filter = &mut app.filter;
    let dbc = &app.dbc;

    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.button("➕ Add Filter Group").clicked() {
                filter.add_group();
            }
        });
        ui.separator();

        let mut group_to_remove: Option<usize> = None;

        for (idx, group) in filter.groups.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut group.enabled, "");
                egui::CollapsingHeader::new(RichText::new(&group.name).strong())
                    .id_salt(format!("filter_group_header_{idx}"))
                    .default_open(true)
                    .show(ui, |ui| {
                        render_single_group(group, dbc, idx, ui);
                    });

                // Allow deleting extra groups while keeping at least Filter Group 0
                if idx > 0 && ui.small_button("🗑").on_hover_text("Remove Group").clicked() {
                    group_to_remove = Some(idx);
                }
            });
            ui.separator();
        }

        if let Some(idx) = group_to_remove {
            filter.groups.remove(idx);
        }

        ui.add_space(6.0);
        ui.label(RichText::new("Other").strong());
        ui.checkbox(&mut filter.show_changed_only, "Show changed events only");
    });
}

fn render_single_group(
    group: &mut crate::filter::FilterGroup,
    dbc: &DbcDatabase,
    group_idx: usize,
    ui: &mut egui::Ui,
) {
    ui.add_enabled_ui(group.enabled, |ui| {
        // --- STOP FILTER ---
        ui.horizontal(|ui| {
            ui.checkbox(&mut group.stop_filter_enabled, "");
            ui.label(RichText::new("⛔ Stop filter").color(Color32::LIGHT_RED).strong());
        });

        ui.indent(format!("stop_indent_{group_idx}"), |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut group.stop_id_input)
                        .hint_text("Name or Hex ID")
                        .desired_width(110.0),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("+").clicked() || enter {
                    if let Some(id) = dbc.resolve_id_or_name(&group.stop_id_input) {
                        group.stop_ids.insert(id);
                        group.stop_id_input.clear();
                    }
                }
            });

            let mut to_remove = None;
            for &id in &group.stop_ids {
                ui.horizontal(|ui| {
                    let label = match dbc.lookup_name(id, false).or_else(|| dbc.lookup_name(id, true)) {
                        Some(name) => format!("└ {name} (0x{id:X})"),
                        None => format!("└ 0x{id:X}"),
                    };
                    ui.label(label);
                    if ui.small_button("✖").clicked() {
                        to_remove = Some(id);
                    }
                });
            }
            if let Some(id) = to_remove {
                group.stop_ids.remove(&id);
            }
        });

        ui.add_space(6.0);

        // --- PASS FILTER ---
        ui.horizontal(|ui| {
            ui.checkbox(&mut group.pass_filter_enabled, "");
            ui.label(
                RichText::new("✅ Pass filter")
                    .color(Color32::LIGHT_GREEN)
                    .strong(),
            );
        });

        ui.indent(format!("pass_indent_{group_idx}"), |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut group.pass_id_input)
                        .hint_text("Name or Hex ID")
                        .desired_width(110.0),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("+").clicked() || enter {
                    if let Some(id) = dbc.resolve_id_or_name(&group.pass_id_input) {
                        group.pass_ids.insert(id);
                        group.pass_id_input.clear();
                    }
                }
            });

            let mut to_remove = None;
            for &id in &group.pass_ids {
                ui.horizontal(|ui| {
                    let label = match dbc.lookup_name(id, false).or_else(|| dbc.lookup_name(id, true)) {
                        Some(name) => format!("└ {name} (0x{id:X})"),
                        None => format!("└ 0x{id:X}"),
                    };
                    ui.label(label);
                    if ui.small_button("✖").clicked() {
                        to_remove = Some(id);
                    }
                });
            }
            if let Some(id) = to_remove {
                group.pass_ids.remove(&id);
            }
        });
    });
}

fn render_trace_table(app: &PcanProFdApp, ui: &mut egui::Ui) {
    let Ok(frames_guard) = app.stats.trace_frames.lock() else {
        return;
    };
    let filtered = app.filter.apply(&frames_guard, &app.dbc);

    TableBuilder::new(ui)
        .striped(true)
        .resizable(true)
        .stick_to_bottom(true)
        .column(Column::initial(90.0).at_least(65.0))   // Time
        .column(Column::initial(55.0).at_least(40.0))   // Ch
        .column(Column::initial(40.0).at_least(30.0))   // Dir
        .column(Column::initial(90.0).at_least(70.0))   // ID
        .column(Column::initial(150.0).at_least(90.0))  // Name (from DBC)
        .column(Column::initial(45.0).at_least(35.0))   // DLC
        .column(Column::remainder().at_least(150.0))    // Data
        .header(22.0, |mut header| {
            header.col(|ui| { ui.strong("Time"); });
            header.col(|ui| { ui.strong("Ch"); });
            header.col(|ui| { ui.strong("Dir"); });
            header.col(|ui| { ui.strong("ID"); });
            header.col(|ui| { ui.strong("Name"); });
            header.col(|ui| { ui.strong("DLC"); });
            header.col(|ui| { ui.strong("Data (Hex)"); });
        })
        .body(|body| {
            body.rows(20.0, filtered.len(), |mut row| {
                let frame = filtered[row.index()];
                let msg_name = app
                    .dbc
                    .lookup_name(frame.id, frame.is_extended)
                    .unwrap_or("-");

                row.col(|ui| { ui.monospace(format!("{:.4}", frame.timestamp_sec)); });
                row.col(|ui| { ui.monospace(format!("CAN {}", frame.channel)); });
                row.col(|ui| { ui.monospace(if frame.is_rx { "Rx" } else { "Tx" }); });
                row.col(|ui| { ui.monospace(frame.id_hex()); });
                row.col(|ui| { ui.label(msg_name); });
                row.col(|ui| { ui.monospace(format!("{}", frame.data.len())); });
                row.col(|ui| { ui.monospace(frame.data_hex()); });
            });
        });
}
