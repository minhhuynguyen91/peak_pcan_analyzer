use super::*;

pub(super) fn render_env_vars_window(app: &mut crate::ui::PcanProFdApp, ctx: &egui::Context) {
    if !app.show_env_vars_window {
        return;
    }

    let viewport_id = egui::ViewportId::from_hash_of("env_vars_os_viewport");
    let viewport_builder = egui::ViewportBuilder::default()
        .with_title("Environment Variables")
        .with_inner_size([800.0, 540.0])
        .with_min_inner_size([640.0, 320.0]);

    ctx.show_viewport_immediate(viewport_id, viewport_builder, |ctx, class| {
        // Fallback to an embedded egui::Window if the backend/platform
        // (e.g., WebAssembly or certain Wayland setups) doesn't support multi-viewports.
        if class == egui::ViewportClass::Embedded {
            let mut open = app.show_env_vars_window;
            egui::Window::new("Environment Variables")
                .open(&mut open)
                .default_width(780.0)
                .show(ctx, |ui| {
                    render_env_vars_editor_from_app(app, ui);
                });
            app.show_env_vars_window = open;
            return;
        }

        // Handle the user clicking the native OS window close button ('X')
        if ctx.input(|i| i.viewport().close_requested()) {
            app.show_env_vars_window = false;
            return;
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            render_env_vars_editor_from_app(app, ui);
        });
    });
}

fn render_env_vars_editor_from_app(app: &mut crate::ui::PcanProFdApp, ui: &mut egui::Ui) {
    let env_vars = app.stats.env_vars.clone();
    let stats = Arc::clone(&app.stats);

    render_env_vars_editor(
        ui,
        &stats,
        &env_vars,
        &mut app.new_env_var_name,
        &mut app.new_env_var_type,
        &mut app.new_env_var_value,
        &mut app.new_env_var_min,
        &mut app.new_env_var_max,
        &mut app.new_env_var_reset_on_restart,
        &mut app.new_env_var_filter,
        &mut app.new_env_var_error,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_env_vars_editor(
    ui: &mut egui::Ui,
    stats: &Arc<crate::state::SharedStats>,
    env_vars: &std::sync::Arc<std::sync::Mutex<EnvVarStore>>,
    new_name: &mut String,
    new_type: &mut usize,
    new_value: &mut String,
    new_min: &mut String,
    new_max: &mut String,
    reset_on_restart: &mut bool,
    filter: &mut String,
    error: &mut String,
) {
    // 1. Creation Form Grid
    egui::Grid::new("new_env_var_form_grid")
        .num_columns(6)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(new_name).desired_width(120.0));
            ui.label("Type");
            egui::ComboBox::from_id_salt("new_env_var_type")
                .width(85.0)
                .selected_text(match *new_type {
                    0 => "Float",
                    1 => "Int",
                    2 => "Bool",
                    _ => "String",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(new_type, 0, "Float");
                    ui.selectable_value(new_type, 1, "Int");
                    ui.selectable_value(new_type, 2, "Bool");
                    ui.selectable_value(new_type, 3, "String");
                });
            ui.label("Initial");
            ui.add(egui::TextEdit::singleline(new_value).desired_width(90.0));
            ui.end_row();

            let numeric = *new_type <= 1;
            ui.add_enabled(numeric, egui::Label::new("Min"));
            ui.add_enabled(
                numeric,
                egui::TextEdit::singleline(new_min).desired_width(120.0),
            );
            ui.add_enabled(numeric, egui::Label::new("Max"));
            ui.add_enabled(
                numeric,
                egui::TextEdit::singleline(new_max).desired_width(85.0),
            );
            ui.checkbox(reset_on_restart, "Reset on Restart");
            if ui.button("+ Add").clicked() {
                let name = new_name.trim().to_string();
                let parsed = match *new_type {
                    0 => new_value
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                        .map(EnvVarType::Float),
                    1 => new_value.trim().parse::<i64>().ok().map(EnvVarType::Int),
                    2 => Some(EnvVarType::Bool(matches!(
                        new_value.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    ))),
                    _ => Some(EnvVarType::String(new_value.clone())),
                };
                if name.is_empty() {
                    *error = "Name cannot be empty.".to_string();
                } else if let Some(initial) = parsed {
                    let (min, max, valid_bounds) = match &initial {
                        EnvVarType::Float(value) => {
                            let min = parse_optional_bound(new_min);
                            let max = parse_optional_bound(new_max);
                            let valid = min.is_ok()
                                && max.is_ok()
                                && min
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| *v)
                                    .is_none_or(|v| v <= *value)
                                && max
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| *v)
                                    .is_none_or(|v| *value <= v);
                            (
                                min.ok().flatten().map(EnvVarBound::Float),
                                max.ok().flatten().map(EnvVarBound::Float),
                                valid,
                            )
                        }
                        EnvVarType::Int(value) => {
                            let min = parse_optional_int_bound(new_min);
                            let max = parse_optional_int_bound(new_max);
                            let valid = min.is_ok()
                                && max.is_ok()
                                && min
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| *v)
                                    .is_none_or(|v| v <= *value)
                                && max
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| *v)
                                    .is_none_or(|v| *value <= v);
                            (
                                min.ok().flatten().map(EnvVarBound::Int),
                                max.ok().flatten().map(EnvVarBound::Int),
                                valid,
                            )
                        }
                        _ => (None, None, true),
                    };
                    if !valid_bounds {
                        *error = "Bounds must satisfy Min <= Initial <= Max and be valid numbers."
                            .to_string();
                    } else {
                        let mut var = EnvVar::new(initial.clone());
                        var.min_value = min;
                        var.max_value = max;
                        var.reset_on_restart = *reset_on_restart;
                        var.metadata.min = var.min_value.as_ref().map_or(0.0, |v| match v {
                            EnvVarBound::Float(v) => *v,
                            EnvVarBound::Int(v) => *v as f64,
                        });
                        var.metadata.max = var.max_value.as_ref().map_or(0.0, |v| match v {
                            EnvVarBound::Float(v) => *v,
                            EnvVarBound::Int(v) => *v as f64,
                        });
                        match env_vars.lock() {
                            Ok(mut guard) => {
                                guard.insert(name.clone(), var);
                            }
                            Err(_) => {
                                *error = "Env Var store lock is poisoned.".to_string();
                                return;
                            }
                        }
                        if let Err(notification_error) = stats.notify_env_var_changed(&name) {
                            stats.set_error(Some(notification_error));
                        }
                        new_name.clear();
                        new_min.clear();
                        new_max.clear();
                        *error = String::new();
                    }
                } else {
                    *error = "Initial value must be a valid number for Float or Int variables."
                        .to_string();
                }
            }
            ui.end_row();
        });

    if !error.is_empty() {
        ui.colored_label(egui::Color32::LIGHT_RED, error.as_str());
    }

    ui.separator();

    // 2. Search Filter & Global Actions Bar
    let mut reset_all = false;
    let mut export_requested = false;
    let mut import_requested = false;
    ui.horizontal(|ui| {
        ui.label("Filter:");
        ui.add(
            egui::TextEdit::singleline(filter)
                .hint_text("Search variables...")
                .desired_width(180.0),
        );
        if !filter.is_empty() && ui.button("X").on_hover_text("Clear filter").clicked() {
            filter.clear();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Import JSON...").clicked() {
                import_requested = true;
            }
            if ui.button("Export JSON").clicked() {
                export_requested = true;
            }
            if ui.button("Reset All to Initial").clicked() {
                reset_all = true;
            }
        });
    });

    if export_requested {
        // Snapshot the store (lock dropped before the modal file dialog runs).
        let snapshot = {
            let guard = match env_vars.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            EnvVarsExportFile::from_store(&guard)
        };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Env Vars JSON", &["env.json", "json"])
            .set_file_name("env_vars.json")
            .save_file()
        {
            let result = serde_json::to_string_pretty(&snapshot)
                .map_err(|e| e.to_string())
                .and_then(|json| std::fs::write(&path, json).map_err(|e| e.to_string()));
            if let Err(e) = result {
                stats.set_error(Some(format!(
                    "Failed to export env vars to {}: {e}",
                    path.display()
                )));
            }
        }
    }

    if import_requested {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Env Vars JSON", &["env.json", "json"])
            .pick_file()
        {
            let import_result = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|contents| {
                    // Accept the envelope or a legacy bare { "name": variable } map.
                    serde_json::from_str::<EnvVarsExportFile>(&contents)
                        .or_else(|_| {
                            serde_json::from_str::<std::collections::BTreeMap<String, EnvVar>>(
                                &contents,
                            )
                            .map(|env_vars| EnvVarsExportFile {
                                format_version: 1,
                                env_vars,
                            })
                        })
                        .map(|export| {
                            // Imported variables overwrite existing ones.
                            let mut guard = match env_vars.lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            export.into_store_overwriting(&mut guard)
                        })
                        .map_err(|e| e.to_string())
                });
            match import_result {
                Ok(names) => {
                    for name in names {
                        if let Err(e) = stats.notify_env_var_changed(&name) {
                            stats.set_error(Some(e));
                        }
                    }
                }
                Err(e) => {
                    *error = format!("Failed to import env vars from {}: {e}", path.display());
                }
            }
        }
    }

    ui.add_space(4.0);

    let Ok(mut guard) = env_vars.lock() else {
        ui.colored_label(egui::Color32::LIGHT_RED, "Env Var store lock is poisoned.");
        return;
    };

    let filter_lower = filter.trim().to_ascii_lowercase();
    let mut keys: Vec<String> = guard
        .keys()
        .filter(|k| filter_lower.is_empty() || k.to_ascii_lowercase().contains(&filter_lower))
        .cloned()
        .collect();
    keys.sort();

    let mut to_delete: Option<String> = None;
    let mut changed_names = Vec::new();

    // 3. Fixed-Column Table with Sticky Header (Prevents Column Jitter)
    TableBuilder::new(ui)
        .id_salt("env_vars_table")
        .striped(true)
        .resizable(true)
        .max_scroll_height(400.0)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(140.0).at_least(80.0)) // Name
        .column(Column::exact(110.0)) // Current
        .column(Column::exact(100.0)) // Initial
        .column(Column::exact(95.0)) // Min (Fixed width prevents jitter)
        .column(Column::exact(95.0)) // Max (Fixed width prevents jitter)
        .column(Column::exact(45.0)) // Reset flag
        .column(Column::exact(110.0)) // Actions
        .header(22.0, |mut header| {
            header.col(|ui| {
                ui.strong("Name");
            });
            header.col(|ui| {
                ui.strong("Current");
            });
            header.col(|ui| {
                ui.strong("Initial");
            });
            header.col(|ui| {
                ui.strong("Min");
            });
            header.col(|ui| {
                ui.strong("Max");
            });
            header.col(|ui| {
                ui.strong("Reset");
            });
            header.col(|ui| {
                ui.strong("Actions");
            });
        })
        .body(|mut body| {
            for key in keys {
                let Some(ev) = guard.get_mut(&key) else {
                    continue;
                };

                body.row(24.0, |mut row| {
                    let previous_value = ev.value.clone();
                    let previous_initial = ev.initial_value.clone();
                    let previous_min = ev.min_value.clone();
                    let previous_max = ev.max_value.clone();
                    let mut current_numeric_changed = false;

                    // Col 1: Name (highlight if modified from initial)
                    row.col(|ui| {
                        let is_modified = ev.value != ev.initial_value;
                        let mut text = egui::RichText::new(&key);
                        if is_modified {
                            text = text.color(egui::Color32::LIGHT_BLUE).strong();
                        }
                        ui.add(egui::Label::new(text).truncate());
                    });

                    // Col 2: Current (clamped to min/max bounds if present)
                    row.col(|ui| match &mut ev.value {
                        EnvVarType::Float(v) => {
                            let min =
                                ev.min_value
                                    .as_ref()
                                    .map_or(f64::NEG_INFINITY, |b| match b {
                                        EnvVarBound::Float(x) => *x,
                                        EnvVarBound::Int(x) => *x as f64,
                                    });
                            let max = ev.max_value.as_ref().map_or(f64::INFINITY, |b| match b {
                                EnvVarBound::Float(x) => *x,
                                EnvVarBound::Int(x) => *x as f64,
                            });
                            current_numeric_changed = ui
                                .add(egui::DragValue::new(v).speed(0.1).range(min..=max))
                                .changed();
                        }
                        EnvVarType::Int(v) => {
                            let min = ev.min_value.as_ref().map_or(i64::MIN, |b| match b {
                                EnvVarBound::Float(x) => *x as i64,
                                EnvVarBound::Int(x) => *x,
                            });
                            let max = ev.max_value.as_ref().map_or(i64::MAX, |b| match b {
                                EnvVarBound::Float(x) => *x as i64,
                                EnvVarBound::Int(x) => *x,
                            });
                            current_numeric_changed =
                                ui.add(egui::DragValue::new(v).range(min..=max)).changed();
                        }
                        EnvVarType::Bool(v) => {
                            ui.checkbox(v, "");
                        }
                        EnvVarType::String(s) => {
                            ui.add(egui::TextEdit::singleline(s).desired_width(100.0));
                        }
                    });

                    // Col 3: Initial
                    row.col(|ui| match &mut ev.initial_value {
                        EnvVarType::Float(value) => {
                            ui.add(egui::DragValue::new(value).speed(0.1));
                        }
                        EnvVarType::Int(value) => {
                            ui.add(egui::DragValue::new(value));
                        }
                        EnvVarType::Bool(value) => {
                            ui.checkbox(value, "");
                        }
                        EnvVarType::String(value) => {
                            ui.add(egui::TextEdit::singleline(value).desired_width(90.0));
                        }
                    });

                    let is_float = matches!(&ev.value, EnvVarType::Float(_));
                    let is_int = matches!(&ev.value, EnvVarType::Int(_));
                    let initial_num = match &ev.initial_value {
                        EnvVarType::Float(value) => *value,
                        EnvVarType::Int(value) => *value as f64,
                        _ => 0.0,
                    };

                    // Col 4: Min
                    row.col(|ui| {
                        if is_float || is_int {
                            let mut min_enabled = ev.min_value.is_some();
                            ui.checkbox(&mut min_enabled, "");
                            if min_enabled {
                                let mut value = ev.min_value.as_ref().map_or(0.0, |v| match v {
                                    EnvVarBound::Float(v) => *v,
                                    EnvVarBound::Int(v) => *v as f64,
                                });
                                if ui
                                    .add(egui::DragValue::new(&mut value).speed(0.1))
                                    .changed()
                                {
                                    ev.min_value = Some(if is_float {
                                        EnvVarBound::Float(value)
                                    } else {
                                        EnvVarBound::Int(value as i64)
                                    });
                                } else if ev.min_value.is_none() {
                                    ev.min_value = Some(if is_float {
                                        EnvVarBound::Float(initial_num)
                                    } else {
                                        EnvVarBound::Int(initial_num as i64)
                                    });
                                }
                            } else {
                                ev.min_value = None;
                            }
                        } else {
                            ui.label("—");
                        }
                    });

                    // Col 5: Max
                    row.col(|ui| {
                        if is_float || is_int {
                            let mut max_enabled = ev.max_value.is_some();
                            ui.checkbox(&mut max_enabled, "");
                            if max_enabled {
                                let mut value = ev.max_value.as_ref().map_or(0.0, |v| match v {
                                    EnvVarBound::Float(v) => *v,
                                    EnvVarBound::Int(v) => *v as f64,
                                });
                                if ui
                                    .add(egui::DragValue::new(&mut value).speed(0.1))
                                    .changed()
                                {
                                    ev.max_value = Some(if is_float {
                                        EnvVarBound::Float(value)
                                    } else {
                                        EnvVarBound::Int(value as i64)
                                    });
                                } else if ev.max_value.is_none() {
                                    ev.max_value = Some(if is_float {
                                        EnvVarBound::Float(initial_num)
                                    } else {
                                        EnvVarBound::Int(initial_num as i64)
                                    });
                                }
                            } else {
                                ev.max_value = None;
                            }
                        } else {
                            ui.label("—");
                        }
                    });

                    // Col 6: Reset on Restart
                    row.col(|ui| {
                        ui.checkbox(&mut ev.reset_on_restart, "");
                    });

                    // Col 7: Actions
                    row.col(|ui| {
                        if ui.button("Reset").clicked() && ev.value != ev.initial_value {
                            ev.value = ev.initial_value.clone();
                        }
                        if ui.button("Delete").clicked() {
                            to_delete = Some(key.clone());
                        }
                    });

                    // Validation & Change Tracking
                    if current_numeric_changed {
                        let numeric_value = match &ev.value {
                            EnvVarType::Float(value) => Some(*value),
                            EnvVarType::Int(value) => Some(*value as f64),
                            _ => None,
                        };
                        if let Some(value) = numeric_value {
                            ev.set_numeric_value(value);
                        }
                    }
                    let valid_range = ev.has_valid_bounds();
                    if !valid_range {
                        ev.initial_value = previous_initial;
                        ev.min_value = previous_min;
                        ev.max_value = previous_max;
                        *error = format!("{key}: bounds must satisfy Min <= Initial <= Max.");
                    } else {
                        let current = match &ev.value {
                            EnvVarType::Float(value) => Some(*value),
                            EnvVarType::Int(value) => Some(*value as f64),
                            _ => None,
                        };
                        if let Some(current) = current {
                            ev.set_numeric_value(current);
                        }
                        ev.metadata.initial = ev.initial_value.clone();
                        ev.metadata.min = ev.min_value.as_ref().map_or(0.0, |v| match v {
                            EnvVarBound::Float(v) => *v,
                            EnvVarBound::Int(v) => *v as f64,
                        });
                        ev.metadata.max = ev.max_value.as_ref().map_or(0.0, |v| match v {
                            EnvVarBound::Float(v) => *v,
                            EnvVarBound::Int(v) => *v as f64,
                        });
                    }
                    if ev.value != previous_value {
                        changed_names.push(key);
                    }
                });
            }
        });

    if let Some(k) = to_delete {
        guard.remove(&k);
    }
    drop(guard);

    if reset_all {
        stats.reset_all_env_vars_to_initial();
    }
    for name in changed_names {
        if let Err(error) = stats.notify_env_var_changed(&name) {
            stats.set_error(Some(error));
        }
    }
}

fn parse_optional_bound(value: &str) -> Result<Option<f64>, ()> {
    if value.trim().is_empty() {
        Ok(None)
    } else {
        value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(Some)
            .ok_or(())
    }
}

fn parse_optional_int_bound(value: &str) -> Result<Option<i64>, ()> {
    if value.trim().is_empty() {
        Ok(None)
    } else {
        value.trim().parse::<i64>().map(Some).map_err(|_| ())
    }
}
