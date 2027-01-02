use super::*;

/// Renders the property inspector for the selected widget(s) of a single
/// panel, including multi-selection actions, binding copy, alignment,
/// z-order, and undoable property edits.
#[allow(clippy::too_many_arguments)]
fn render_inspector_panel(
    ui: &mut egui::Ui,
    panel: &mut PanelDefinition,
    env_vars: &mut EnvVarStore,
    dbc_a: &DbcDatabase,
    dbc_b: &DbcDatabase,
    dark_mode: bool,
    transient: &mut PanelEditorTransientState,
    clipboard: &mut PanelClipboard,
) {
    use crate::panel::editor::normalize_selection;
    normalize_selection(&mut transient.selected_widgets, panel);
    ui.set_max_width(ui.available_width());

    if transient.selected_widgets.len() > 1 {
        let ids = transient.selected_widgets.clone();
        ui.heading("Property Inspector");
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(("panel_inspector_multi_scroll", panel.id))
            .show(ui, |ui| {
                ui.label(format!("{} widgets selected", ids.len()));
                ui.add_space(4.0);
                if ui.button("Delete Selected").clicked() {
                    transient.history.record_mutation(
                        panel,
                        &mut transient.selected_widgets,
                        None,
                        |p, sel| {
                            p.widgets.retain(|w| !ids.contains(&w.id));
                            sel.clear();
                        },
                    );
                }
                if ui.button("Duplicate Selected").clicked() {
                    let grid = panel.grid_size;
                    transient.history.record_mutation(
                        panel,
                        &mut transient.selected_widgets,
                        None,
                        |p, sel| {
                            let new_ids = PanelClipboard::duplicate_widgets(p, &ids, grid);
                            if !new_ids.is_empty() {
                                *sel = new_ids;
                            }
                        },
                    );
                }

                ui.separator();
                ui.label("Clipboard");
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Copy Binding").clicked() {
                        if let Some(primary) = ids.last().copied() {
                            if clipboard.copy_binding(panel, primary) {
                                transient.set_editor_message("Binding copied");
                            }
                        }
                    }
                    if ui
                        .add_enabled(clipboard.has_binding(), egui::Button::new("Paste Binding"))
                        .clicked()
                    {
                        let (applied, skipped) = transient.history.record_mutation(
                            panel,
                            &mut transient.selected_widgets,
                            None,
                            |p, sel| paste_binding_to_selection(clipboard, p, sel),
                        );
                        if applied > 0 || skipped > 0 {
                            transient.set_editor_message(format!(
                                "Binding applied to {applied}, skipped {skipped}"
                            ));
                        }
                    }
                });

                ui.separator();
                ui.label("Align");
                ui.horizontal_wrapped(|ui| {
                    let buttons = [
                        ("Left", AlignOp::Left),
                        ("Right", AlignOp::Right),
                        ("Top", AlignOp::Top),
                        ("Bottom", AlignOp::Bottom),
                        ("Center H", AlignOp::CenterHorizontal),
                        ("Center V", AlignOp::CenterVertical),
                    ];
                    for (label, op) in buttons {
                        if ui.button(label).clicked() {
                            transient.history.record_mutation(
                                panel,
                                &mut transient.selected_widgets,
                                None,
                                |p, sel| {
                                    align_selection(p, sel, op);
                                },
                            );
                        }
                    }
                });

                ui.separator();
                ui.label("Auto Layout");
                ui.horizontal_wrapped(|ui| {
                    let layouts = [
                        ("Row", AutoLayoutKind::Row),
                        ("Column", AutoLayoutKind::Column),
                        ("Grid", AutoLayoutKind::Grid),
                        ("Stack", AutoLayoutKind::Stack),
                        ("Form", AutoLayoutKind::Form),
                    ];
                    for (label, kind) in layouts {
                        if ui.button(label).clicked() {
                            transient.history.record_mutation(
                                panel,
                                &mut transient.selected_widgets,
                                None,
                                |p, sel| {
                                    apply_auto_layout(p, sel, kind);
                                },
                            );
                        }
                    }
                });

                ui.separator();
                ui.label("Size");
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("Match Size")
                        .on_hover_text("Set all selected widgets to the primary selection's size")
                        .clicked()
                    {
                        transient.history.record_mutation(
                            panel,
                            &mut transient.selected_widgets,
                            None,
                            |p, sel| {
                                match_selection_size(p, sel);
                            },
                        );
                    }
                });

                ui.separator();
                ui.label("Z-Order");
                ui.horizontal_wrapped(|ui| {
                    let buttons = [
                        ("Front", ZOrderOp::BringToFront),
                        ("Forward", ZOrderOp::BringForward),
                        ("Backward", ZOrderOp::SendBackward),
                        ("Back", ZOrderOp::SendToBack),
                    ];
                    for (label, op) in buttons {
                        if ui.button(label).clicked() {
                            transient.history.record_mutation(
                                panel,
                                &mut transient.selected_widgets,
                                None,
                                |p, sel| {
                                    reorder_selection_in_panel(p, sel, op);
                                },
                            );
                        }
                    }
                });

                if let Some(message) = transient.editor_message.as_deref() {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(message).small().weak());
                }
            });
        return;
    }

    let sel_id = transient.primary_selected();
    let mut delete_requested = false;
    if let Some(sel_id) = sel_id {
        // Only the edited widget is cloned so inspector edits avoid cloning
        // the whole panel every repaint and history entries stay deltas.
        let before_widget = panel.widgets.iter().find(|w| w.id == sel_id).cloned();
        let sel_before = transient.selected_widgets.clone();
        let env_var_names: Vec<String> = {
            let mut names: Vec<String> = env_vars.keys().cloned().collect();
            names.sort();
            names
        };

        ui.horizontal_wrapped(|ui| {
            if ui.button("Copy Binding").clicked() {
                if clipboard.copy_binding(panel, sel_id) {
                    transient.set_editor_message("Binding copied");
                }
            }
            if ui
                .add_enabled(clipboard.has_binding(), egui::Button::new("Paste Binding"))
                .clicked()
            {
                let target = transient.selected_widgets.clone();
                let (applied, skipped) = transient.history.record_mutation(
                    panel,
                    &mut transient.selected_widgets,
                    None,
                    |p, _| paste_binding_to_selection(clipboard, p, &target),
                );
                if applied > 0 || skipped > 0 {
                    transient.set_editor_message(format!(
                        "Binding applied to {applied}, skipped {skipped}"
                    ));
                }
            }
        });

        let mut changed = false;
        if let Some(widget) = panel.widgets.iter_mut().find(|w| w.id == sel_id) {
            egui::ScrollArea::vertical()
                .id_salt(("panel_inspector_scroll", sel_id))
                .show(ui, |ui| {
                    changed = inspector::render_inspector(
                        ui,
                        widget,
                        dark_mode,
                        dbc_a,
                        dbc_b,
                        &env_var_names,
                        &mut transient.signal_search_query,
                        &mut delete_requested,
                        &mut transient.inspector_tab,
                    );
                });
        } else {
            transient.selected_widgets.clear();
            ui.label("Click a widget to edit properties & DBC binding");
        }

        if delete_requested {
            transient.history.record_mutation(
                panel,
                &mut transient.selected_widgets,
                None,
                |p, sel| {
                    p.widgets.retain(|w| w.id != sel_id);
                    sel.clear();
                },
            );
        } else if changed {
            if let Some(before_widget) = before_widget {
                let key = format!("inspector:{sel_id}");
                transient.history.record_widget_change(
                    panel,
                    &before_widget,
                    sel_before,
                    transient.selected_widgets.clone(),
                    Some(&key),
                );
            }
        }
        if let Some(message) = transient.editor_message.as_deref() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(message).small().weak());
        }
    } else {
        ui.heading("Property Inspector");
        ui.separator();
        ui.label("Click a widget to edit properties & DBC binding");
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("Shift/Cmd+click adds to selection; drag on empty canvas to marquee-select. Cmd/Ctrl+C/X/V copy, cut, paste; Cmd/Ctrl+Z undoes.")
                .small()
                .weak(),
        );
    }
}

/// Render the content of the panel diagnostics window. The diagnostics live in
/// their own draggable OS viewport (with an embedded floating-window fallback)
/// so the overlay never permanently obscures the panel or its sidebars.
#[allow(clippy::too_many_arguments)]
fn render_panel_diagnostics(
    ui: &mut egui::Ui,
    fps: f32,
    frame_ms: f32,
    work_ms: f32,
    total_widgets: usize,
    drawn_widgets: usize,
    culled_widgets: usize,
    changed_widgets: usize,
) {
    ui.label(
        egui::RichText::new(format!("{fps:.1} FPS  |  {frame_ms:.1} ms"))
            .strong()
            .monospace(),
    );
    ui.label(
        egui::RichText::new(format!(
            "UI work: {work_ms:.2} ms  |  Changed: {changed_widgets}"
        ))
        .small()
        .monospace(),
    );
    ui.label(
        egui::RichText::new(format!(
            "Widgets: {total_widgets}  Drawn: {drawn_widgets}  Culled: {culled_widgets}"
        ))
        .small()
        .monospace(),
    );
}

/// Renders a single panel's popup window as its own OS viewport (like the CAN
/// trace windows). The viewport id is derived from the panel id so each open
/// panel gets its own independently movable/resizable window; closing the
/// viewport clears `win_state.is_open` without deleting the panel from the
/// workspace.
#[allow(clippy::too_many_arguments)]
pub fn show_panel_popup(
    ctx: &egui::Context,
    panel: Arc<Mutex<PanelDefinition>>,
    win_state: Arc<Mutex<PanelWindowState>>,
    stats: Arc<crate::state::SharedStats>,
    trace_ui: Arc<Mutex<crate::ui::TraceUiState>>,
    cmd_tx: mpsc::UnboundedSender<WorkerCommand>,
    is_simulation: bool,
    dark_mode: bool,
    transient: Arc<Mutex<PanelEditorTransientState>>,
    clipboard: Arc<Mutex<PanelClipboard>>,
) {
    let panel_id = panel.lock().unwrap().id;
    let (title, canvas_size) = {
        let guard = panel.lock().unwrap();
        (guard.title.clone(), guard.canvas_size)
    };

    let popup_viewport_id = egui::ViewportId::from_hash_of(("panel_popup", panel_id));
    // Only apply the canvas size as the initial OS window size. Passing it on
    // every frame would make eframe resize the panel window whenever the
    // canvas is resized with its edge/corner grips, shifting the palette and
    // inspector side panels.
    let mut popup_builder = egui::ViewportBuilder::default().with_title(title);
    if !ctx.input(|i| i.raw.viewports.contains_key(&popup_viewport_id)) {
        popup_builder = popup_builder.with_inner_size(canvas_size);
    }
    ctx.show_viewport_immediate(
        popup_viewport_id,
        popup_builder,
        move |popup_ctx, _class| {
            let frame_start = std::time::Instant::now();
            theme::apply_theme(popup_ctx, dark_mode);
            stats.register_panel_repaint_context(panel_id, popup_ctx.clone());

            let is_running = stats.is_running.load(Ordering::Relaxed);

            if popup_ctx.input(|i| i.viewport().close_requested()) {
                let dirty = transient
                    .lock()
                    .map(|guard| guard.history.is_dirty())
                    .unwrap_or(false);
                if dirty {
                    // Intercept the OS close request and let the user decide
                    // whether to save, discard, or keep editing.
                    popup_ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    if let Ok(mut guard) = transient.lock() {
                        guard.close_prompt = true;
                    }
                } else {
                    win_state.lock().unwrap().is_open = false;
                    stats.panel_runtime.release_panel_bindings(panel_id);
                    stats.unregister_panel_repaint_context(panel_id);
                    if let Ok(mut transient_guard) = transient.lock() {
                        transient_guard.synced_bindings_fingerprint = None;
                        transient_guard.cached_values = None;
                        transient_guard.cached_runtime_revision = None;
                        transient_guard.cached_env_fingerprint = 0;
                    }
                    return;
                }
            }

            let mut env_guard = match stats.env_vars.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            let trace_guard = match trace_ui.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            let dbc_a = &trace_guard.dbc_can1;
            let dbc_b = &trace_guard.dbc_can2;
            let runtime = &stats.panel_runtime;

            let mut clipboard_guard = match clipboard.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            let mut panel_guard = panel.lock().unwrap();
            let mut win_guard = win_state.lock().unwrap();
            let mut transient_guard = transient.lock().unwrap();

            // Each panel is its own viewport, so egui routes keyboard input to
            // the focused viewport; treat this panel as focused while drawn.
            transient_guard.focused = true;

            // Design Mode stays available while acquisition is running so
            // designers can calibrate thresholds against live read-only values.
            let mut design_mode = win_guard.design_mode;

            // 1. Per-panel toolbar: prominent two-state mode switcher.
            // Editable toolbar values are copied locally and committed only
            // when they actually changed, avoiding a full snapshot clone every
            // frame.
            let mut toolbar_title = panel_guard.title.clone();
            let mut toolbar_grid = panel_guard.grid_size;
            let mut toolbar_canvas = panel_guard.canvas_size;
            let mut undo_clicked = false;
            let mut redo_clicked = false;
            egui::TopBottomPanel::top(egui::Id::new(("panel_toolbar", panel_id))).show(
                popup_ctx,
                |ui| {
                    ui.vertical(|ui| {
                        // Row 1: mode switcher, diagnostics, history and title.
                        ui.horizontal_wrapped(|ui| {
                            if ui.selectable_label(!design_mode, "Preview Mode").clicked() {
                                design_mode = false;
                            }
                            if ui
                                .selectable_label(design_mode, "Design Mode")
                                .on_hover_text(
                                    "Edit layout while live bound values update read-only",
                                )
                                .clicked()
                            {
                                design_mode = true;
                            }
                            if design_mode && is_running {
                                ui.label(
                                    egui::RichText::new("● Live (read-only)")
                                        .small()
                                        .color(egui::Color32::from_rgb(46, 160, 67)),
                                )
                                .on_hover_text(
                                    "Bound widgets show live values while Design Mode is active",
                                );
                            }
                            ui.toggle_value(
                                &mut transient_guard.show_diagnostics,
                                "Diagnostics",
                            )
                            .on_hover_text(
                                "Show FPS, frame/CPU timing, culling and value-change stats",
                            );

                            if design_mode {
                                ui.separator();
                                if ui
                                    .add_enabled(
                                        transient_guard.history.can_undo(),
                                        egui::Button::new("↶ Undo"),
                                    )
                                    .on_hover_text("Undo (Cmd/Ctrl+Z)")
                                    .clicked()
                                {
                                    undo_clicked = true;
                                }
                                if ui
                                    .add_enabled(
                                        transient_guard.history.can_redo(),
                                        egui::Button::new("↷ Redo"),
                                    )
                                    .on_hover_text("Redo (Cmd/Ctrl+Shift+Z)")
                                    .clicked()
                                {
                                    redo_clicked = true;
                                }
                                ui.separator();
                                ui.label("Title:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut toolbar_title)
                                        .desired_width(160.0),
                                );
                            }
                        });

                        if design_mode {
                            ui.separator();
                            // Row 2: canvas/grid settings and view overlays.
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Canvas:");
                                ui.add(
                                    egui::DragValue::new(&mut toolbar_canvas[0])
                                        .range(240.0..=4096.0)
                                        .speed(1.0)
                                        .prefix("W "),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut toolbar_canvas[1])
                                        .range(240.0..=4096.0)
                                        .speed(1.0)
                                        .prefix("H "),
                                );
                                let current_preset = CANVAS_PRESETS
                                    .iter()
                                    .find(|(_, size)| {
                                        (size[0] - toolbar_canvas[0]).abs() < 0.5
                                            && (size[1] - toolbar_canvas[1]).abs() < 0.5
                                    })
                                    .map(|(label, _)| *label)
                                    .unwrap_or("Custom");
                                let mut chosen_preset: Option<[f32; 2]> = None;
                                egui::ComboBox::from_id_salt(("canvas_preset", panel_id))
                                    .selected_text(current_preset)
                                    .width(84.0)
                                    .show_ui(ui, |ui| {
                                        for &(label, size) in CANVAS_PRESETS {
                                            if ui
                                                .selectable_label(current_preset == label, label)
                                                .clicked()
                                            {
                                                chosen_preset = Some(size);
                                            }
                                        }
                                    });
                                if let Some(size) = chosen_preset {
                                    toolbar_canvas = size;
                                }
                                ui.separator();
                                ui.label("Grid:");
                                ui.add(egui::DragValue::new(&mut toolbar_grid).range(4.0..=64.0));
                                ui.toggle_value(&mut transient_guard.snap_to_grid, "Snap");
                                ui.toggle_value(&mut transient_guard.smart_guides, "Smart Snaps")
                                    .on_hover_text("Snap to widget edges/centers and guide lines");
                                ui.separator();
                                ui.toggle_value(&mut transient_guard.show_rulers, "Rulers");
                                ui.toggle_value(&mut transient_guard.show_guides, "Guides");
                                ui.toggle_value(&mut transient_guard.show_minimap, "Minimap");
                            });

                            ui.separator();
                            // Row 3: zoom, export, environment variables, delete.
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Zoom:");
                                if ui.small_button("−").on_hover_text("Zoom out").clicked() {
                                    let zoom = transient_guard.zoom / 1.25;
                                    transient_guard.set_zoom_centered(zoom);
                                }
                                if ui
                                    .button(format!("{:.0}%", transient_guard.zoom * 100.0))
                                    .on_hover_text("Reset zoom to 100%")
                                    .clicked()
                                {
                                    transient_guard.set_zoom_centered(1.0);
                                }
                                if ui.small_button("+").on_hover_text("Zoom in").clicked() {
                                    let zoom = transient_guard.zoom * 1.25;
                                    transient_guard.set_zoom_centered(zoom);
                                }
                                if ui
                                    .button("Fit")
                                    .on_hover_text("Fit canvas to view")
                                    .clicked()
                                {
                                    transient_guard.fit_to_view(toolbar_canvas);
                                }
                                ui.separator();
                                if ui.button("Export Panel").clicked() {
                                    let default_name = format!("{}.panel.json", panel_guard.title);
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter("Panel JSON", &["panel.json", "json"])
                                        .set_file_name(&default_name)
                                        .save_file()
                                    {
                                        let export = PanelExportFile::from_panel(
                                            &*panel_guard,
                                            &*env_guard,
                                        );
                                        if let Ok(json) = serde_json::to_string_pretty(&export) {
                                            if std::fs::write(path, json).is_ok() {
                                                transient_guard.history.mark_saved();
                                                transient_guard.set_editor_message("Panel saved");
                                            }
                                        }
                                    }
                                }
                                if ui.button("Env Vars").clicked() {
                                    transient_guard.env_vars_requested = true;
                                }
                                ui.separator();
                                if transient_guard.confirm_delete {
                                    ui.label(
                                        egui::RichText::new("⚠ Delete panel?")
                                            .strong()
                                            .color(egui::Color32::from_rgb(235, 80, 80)),
                                    );
                                    let yes_button = egui::Button::new(
                                        egui::RichText::new("Yes").color(egui::Color32::WHITE),
                                    )
                                    .fill(egui::Color32::from_rgb(170, 45, 50));
                                    if ui.add(yes_button).clicked() {
                                        transient_guard.delete_requested = true;
                                        transient_guard.confirm_delete = false;
                                    }
                                    if ui.button("No").clicked() {
                                        transient_guard.confirm_delete = false;
                                    }
                                } else {
                                    let delete_button = egui::Button::new(
                                        egui::RichText::new("⚠ Delete Panel")
                                            .strong()
                                            .color(egui::Color32::from_rgb(235, 80, 80)),
                                    )
                                    .fill(egui::Color32::from_rgba_unmultiplied(170, 45, 50, 40));
                                    if ui
                                        .add(delete_button)
                                        .on_hover_text("Remove this panel from the workspace")
                                        .clicked()
                                    {
                                        transient_guard.confirm_delete = true;
                                    }
                                }
                            });
                        }
                    });
                },
            );
            if undo_clicked {
                let t = &mut *transient_guard;
                let history = &mut t.history;
                let selection = &mut t.selected_widgets;
                history.undo(&mut *panel_guard, selection);
                transient_guard.clear_editor_message();
            } else if redo_clicked {
                let t = &mut *transient_guard;
                let history = &mut t.history;
                let selection = &mut t.selected_widgets;
                history.redo(&mut *panel_guard, selection);
                transient_guard.clear_editor_message();
            } else if panel_guard.title != toolbar_title
                || panel_guard.grid_size != toolbar_grid
                || panel_guard.canvas_size != toolbar_canvas
            {
                let t = &mut *transient_guard;
                let history = &mut t.history;
                let selection = &mut t.selected_widgets;
                history.record_mutation(&mut *panel_guard, selection, Some("toolbar"), |p, _| {
                    p.title = toolbar_title;
                    p.grid_size = toolbar_grid;
                    p.canvas_size = toolbar_canvas;
                });
            }

            // 2. Body: fixed-width palette and inspector side panels in Design
            //    Mode; the canvas fills the remaining window width in both
            //    modes and its grid expands as the OS window is enlarged.
            if design_mode {
                egui::SidePanel::left(egui::Id::new(("panel_palette_panel", panel_id)))
                    .resizable(false)
                    .exact_width(PALETTE_PANEL_WIDTH)
                    .show(popup_ctx, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("panel_palette_scroll")
                            .show(ui, |ui| {
                                ui.heading("Widgets");
                                ui.separator();
                                ui.with_layout(
                                    egui::Layout::top_down_justified(egui::Align::LEFT),
                                    |ui| {
                                        for &(icon, widget_name) in PALETTE_WIDGETS {
                                            let label = format!("{}  {}", icon, widget_name);
                                            if ui
                                                .add_sized(
                                                    [ui.available_width(), 26.0],
                                                    egui::Button::new(label)
                                                        .wrap_mode(egui::TextWrapMode::Extend),
                                                )
                                                .clicked()
                                            {
                                                let (size, kind) = default_widget_spec(widget_name);
                                                let t = &mut *transient_guard;
                                                let history = &mut t.history;
                                                let selection = &mut t.selected_widgets;
                                                history.record_mutation(
                                                    &mut *panel_guard,
                                                    selection,
                                                    None,
                                                    |p, sel| {
                                                        let new_id = p
                                                            .widgets
                                                            .iter()
                                                            .map(|w| w.id)
                                                            .max()
                                                            .unwrap_or(0)
                                                            + 1;
                                                        p.widgets.push(PanelWidget {
                                                            id: new_id,
                                                            pos: [60.0, 60.0],
                                                            size,
                                                            binding: DataBinding::None,
                                                            kind,
                                                            hidden: false,
                                                            read_only: false,
                                                        });
                                                        *sel = vec![new_id];
                                                    },
                                                );
                                                transient_guard.signal_search_query.clear();
                                                transient_guard.clear_editor_message();
                                            }
                                        }
                                    },
                                );
                            });
                    });

                egui::SidePanel::right(egui::Id::new(("panel_inspector_panel", panel_id)))
                    .resizable(false)
                    .exact_width(INSPECTOR_PANEL_WIDTH)
                    .show(popup_ctx, |ui| {
                        render_inspector_panel(
                            ui,
                            &mut *panel_guard,
                            &mut *env_guard,
                            dbc_a,
                            dbc_b,
                            dark_mode,
                            &mut *transient_guard,
                            &mut *clipboard_guard,
                        );
                    });
            }

            let bindings_fingerprint = dbc_bindings_fingerprint(&panel_guard);
            if transient_guard.synced_bindings_fingerprint != Some(bindings_fingerprint) {
                runtime.sync_panel_bindings(panel_id, &panel_guard.widgets);
                transient_guard.synced_bindings_fingerprint = Some(bindings_fingerprint);
                // Newly bound/rebound widgets must resolve their current value
                // on the next snapshot rebuild.
                transient_guard.cached_runtime_revision = None;
            }
            let revision = runtime.panel_revision(panel_id);
            let env_fingerprint = env_binding_fingerprint(&panel_guard, &env_guard);
            if transient_guard.cached_values.is_none()
                || transient_guard.cached_runtime_revision != Some(revision)
                || transient_guard.cached_env_fingerprint != env_fingerprint
            {
                let previous = transient_guard.cached_values.take().unwrap_or_default();
                let next = runtime.snapshot_panel(&panel_guard, &env_guard);
                transient_guard.last_changed_widgets = next.changed_widget_ids(&previous);
                transient_guard.cached_values = Some(next);
                transient_guard.cached_runtime_revision = Some(revision);
                transient_guard.cached_env_fingerprint = env_fingerprint;
            }
            // Move the snapshot out for the canvas draw and put it back after,
            // avoiding a deep clone (including strings) on every repaint.
            let snapshot = transient_guard.cached_values.take().unwrap_or_default();

            egui::CentralPanel::default().show(popup_ctx, |ui| {
                super::canvas::render_panel_canvas(
                    ui,
                    popup_ctx,
                    &mut *panel_guard,
                    runtime,
                    &stats,
                    &snapshot,
                    &mut *env_guard,
                    dbc_a,
                    dbc_b,
                    &cmd_tx,
                    is_simulation,
                    dark_mode,
                    design_mode,
                    &mut *transient_guard,
                    &mut *clipboard_guard,
                );

                // Remember the content rect so keyboard shortcuts focus this
                // popup when the pointer is over it.
                transient_guard.window_rect = Some(ui.max_rect());
            });
            transient_guard.cached_values = Some(snapshot);

            if let Some(until) = transient_guard.editor_message_until {
                if std::time::Instant::now() >= until {
                    transient_guard.clear_editor_message();
                }
            }
            if let Some(message) = transient_guard.editor_message.clone() {
                egui::Area::new(egui::Id::new(("panel_editor_toast", panel_id)))
                    .order(egui::Order::Foreground)
                    .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 56.0))
                    .interactable(false)
                    .show(popup_ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.label(egui::RichText::new(message).strong());
                        });
                    });
                popup_ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }

            // Diagnostics overlay: FPS/frame timing, UI work estimate, widget
            // counts, culling and live value-change tracking.
            let diag_snapshot = if transient_guard.show_diagnostics {
                let now = std::time::Instant::now();
                if let Some(last) = transient_guard.diag_last_frame {
                    let dt_ms = now.duration_since(last).as_secs_f32() * 1000.0;
                    if dt_ms > 0.0001 {
                        let clamped = dt_ms.min(1000.0);
                        transient_guard.diag_frame_ema_ms = if transient_guard.diag_frame_ema_ms
                            <= 0.0
                        {
                            clamped
                        } else {
                            transient_guard.diag_frame_ema_ms * 0.85 + clamped * 0.15
                        };
                        transient_guard.diag_fps =
                            1000.0 / transient_guard.diag_frame_ema_ms.max(0.001);
                    }
                }
                transient_guard.diag_last_frame = Some(now);
                let work_ms = now.duration_since(frame_start).as_secs_f32() * 1000.0;
                transient_guard.diag_work_ema_ms = if transient_guard.diag_work_ema_ms <= 0.0 {
                    work_ms
                } else {
                    transient_guard.diag_work_ema_ms * 0.85 + work_ms * 0.15
                };
                Some((
                    transient_guard.diag_fps,
                    transient_guard.diag_frame_ema_ms,
                    transient_guard.diag_work_ema_ms,
                    transient_guard.diag_total_widgets,
                    transient_guard.diag_drawn_widgets,
                    transient_guard.diag_culled_widgets,
                    transient_guard.last_changed_widgets.len(),
                ))
            } else {
                transient_guard.diag_last_frame = None;
                None
            };
            if let Some((
                fps,
                frame_ms,
                work_ms,
                total_widgets,
                drawn_widgets,
                culled_widgets,
                changed_widgets,
            )) = diag_snapshot
            {
                let mut diag_open = true;
                let diag_title = format!("Diagnostics — {}", panel_guard.title);
                let diag_viewport_id =
                    egui::ViewportId::from_hash_of(("panel_diagnostics_popup", panel_id));
                let diag_builder = egui::ViewportBuilder::default()
                    .with_title(&diag_title)
                    .with_inner_size([320.0, 110.0])
                    .with_min_inner_size([220.0, 90.0])
                    .with_resizable(true);
                popup_ctx.show_viewport_immediate(
                    diag_viewport_id,
                    diag_builder,
                    |diag_ctx, class| {
                        theme::apply_theme(diag_ctx, dark_mode);
                        if class == egui::ViewportClass::Embedded {
                            // Fallback for platforms without multi-viewport
                            // support: use a draggable floating egui window.
                            egui::Window::new(&diag_title)
                                .open(&mut diag_open)
                                .default_pos([80.0, 80.0])
                                .default_width(300.0)
                                .resizable(true)
                                .show(diag_ctx, |ui| {
                                    render_panel_diagnostics(
                                        ui,
                                        fps,
                                        frame_ms,
                                        work_ms,
                                        total_widgets,
                                        drawn_widgets,
                                        culled_widgets,
                                        changed_widgets,
                                    );
                                });
                            return;
                        }

                        if diag_ctx.input(|i| i.viewport().close_requested()) {
                            diag_open = false;
                            return;
                        }

                        egui::CentralPanel::default().show(diag_ctx, |ui| {
                            render_panel_diagnostics(
                                ui,
                                fps,
                                frame_ms,
                                work_ms,
                                total_widgets,
                                drawn_widgets,
                                culled_widgets,
                                changed_widgets,
                            );
                        });
                        diag_ctx.request_repaint_after(std::time::Duration::from_millis(250));
                    },
                );
                if !diag_open {
                    transient_guard.show_diagnostics = false;
                }
                popup_ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }

            if transient_guard.close_prompt {
                let mut save_clicked = false;
                let mut discard_clicked = false;
                let mut cancel_clicked = false;
                egui::Modal::new(egui::Id::new(("panel_close_prompt", panel_id))).show(
                    popup_ctx,
                    |ui| {
                        ui.set_max_width(420.0);
                        ui.heading("Unsaved panel changes");
                        ui.add_space(4.0);
                        ui.label(
                            "This panel has unsaved design changes. Save a panel file before closing?",
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .button("Save Panel...")
                                .on_hover_text("Export the panel to a .panel.json file")
                                .clicked()
                            {
                                save_clicked = true;
                            }
                            if ui
                                .button("Discard")
                                .on_hover_text("Close without saving design changes")
                                .clicked()
                            {
                                discard_clicked = true;
                            }
                            if ui.button("Cancel").clicked() {
                                cancel_clicked = true;
                            }
                        });
                    },
                );

                let mut close_now = false;
                if save_clicked {
                    let default_name = format!("{}.panel.json", panel_guard.title);
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Panel JSON", &["panel.json", "json"])
                        .set_file_name(&default_name)
                        .save_file()
                    {
                        let export = PanelExportFile::from_panel(&*panel_guard, &*env_guard);
                        if let Ok(json) = serde_json::to_string_pretty(&export) {
                            if std::fs::write(path, json).is_ok() {
                                transient_guard.history.mark_saved();
                                close_now = true;
                            } else {
                                transient_guard.set_editor_message("Failed to save panel");
                            }
                        }
                    }
                } else if discard_clicked {
                    close_now = true;
                } else if cancel_clicked {
                    transient_guard.close_prompt = false;
                }

                if close_now {
                    transient_guard.close_prompt = false;
                    win_guard.is_open = false;
                    stats.panel_runtime.release_panel_bindings(panel_id);
                    stats.unregister_panel_repaint_context(panel_id);
                    transient_guard.synced_bindings_fingerprint = None;
                    transient_guard.cached_values = None;
                    transient_guard.cached_runtime_revision = None;
                    transient_guard.cached_env_fingerprint = 0;
                    return;
                }
            }

            win_guard.design_mode = design_mode;
        },
    );
}

/// Orchestrates all open panel popups: renders the global environment-variable
/// editor (when enabled) and one OS viewport per panel whose
/// `panel_windows[id].is_open` is true. Each panel pops out into its own
/// independently movable/resizable window, like the CAN trace windows.
pub fn render_panel_popups(
    app: &mut crate::ui::PcanProFdApp,
    ctx: &egui::Context,
    dark_mode: bool,
) {
    if app.show_env_vars_window {
        super::env_vars::render_env_vars_window(app, ctx);
    }

    let open_ids: Vec<u64> = app
        .panel_windows
        .iter()
        .filter(|(_, w)| w.lock().unwrap().is_open)
        .map(|(id, _)| *id)
        .collect();
    if open_ids.is_empty() {
        return;
    }

    let stats = Arc::clone(&app.stats);
    let trace_ui = Arc::clone(&app.trace_ui);
    let cmd_tx = app.cmd_tx.clone();
    let is_simulation = app.is_simulation_mode();
    let clipboard = Arc::clone(&app.panel_clipboard);

    let mut to_delete: Vec<u64> = Vec::new();
    for id in open_ids {
        let Some(idx) = app.panels.iter().position(|p| p.lock().unwrap().id == id) else {
            continue;
        };
        let panel = app.panels[idx].clone();
        let Some(win_state) = app.panel_windows.get(&id) else {
            continue;
        };
        let win_state = win_state.clone();
        let transient = app
            .panel_editor_transient
            .entry(id)
            .or_insert_with(|| Arc::new(Mutex::new(PanelEditorTransientState::default())))
            .clone();
        show_panel_popup(
            ctx,
            panel,
            win_state,
            stats.clone(),
            trace_ui.clone(),
            cmd_tx.clone(),
            is_simulation,
            dark_mode,
            transient.clone(),
            clipboard.clone(),
        );
        {
            let mut t = transient.lock().unwrap();
            if t.env_vars_requested {
                t.env_vars_requested = false;
                app.show_env_vars_window = true;
            }
            if t.delete_requested {
                to_delete.push(id);
                t.delete_requested = false;
            }
        }
    }
    for id in to_delete {
        stats.panel_runtime.release_panel_bindings(id);
        app.remove_panel(id);
    }
}
