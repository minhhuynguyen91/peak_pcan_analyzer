use super::*;

/// Renders the canvas of a single panel: the grid backdrop, every widget (in
/// run/design mode), selection handles, keyboard shortcuts, and dispatches any
/// pending value/text writes to the runtime. All per-panel editor state lives
/// in `transient`; the panel definition is mutated in place.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_panel_canvas(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    panel: &mut PanelDefinition,
    runtime: &PanelRuntimeState,
    stats: &crate::state::SharedStats,
    snapshot: &PanelValueSnapshot,
    env_vars: &mut EnvVarStore,
    dbc_a: &DbcDatabase,
    dbc_b: &DbcDatabase,
    cmd_tx: &mpsc::UnboundedSender<WorkerCommand>,
    is_simulation: bool,
    dark_mode: bool,
    design_mode: bool,
    transient: &mut PanelEditorTransientState,
    clipboard: &mut PanelClipboard,
) {
    let viewport_hint = ui.available_rect_before_wrap();

    // Cmd/Ctrl + mouse wheel zooms around the pointer in Design Mode.
    if design_mode {
        let pointer = ctx.pointer_hover_pos();
        let scroll_wheel = ctx.input(|i| i.smooth_scroll_delta.y);
        let zoom_gesture = ctx.input(|i| i.zoom_delta());
        let mods = ctx.input(|i| i.modifiers);
        if pointer.is_some_and(|p| viewport_hint.contains(p)) {
            let factor = if (scroll_wheel.abs() > 0.01) && (mods.command || mods.ctrl) {
                ctx.input_mut(|i| {
                    i.smooth_scroll_delta = egui::Vec2::ZERO;
                    i.raw_scroll_delta = egui::Vec2::ZERO;
                });
                (scroll_wheel * 0.0025).exp()
            } else if (zoom_gesture - 1.0).abs() > 0.001 {
                zoom_gesture
            } else {
                1.0
            };
            if (factor - 1.0).abs() > 0.0001 {
                let pointer = pointer.unwrap();
                let focus = pointer - viewport_hint.min;
                transient.set_zoom_around(transient.zoom * factor, focus);
                ctx.request_repaint();
            }
        }
    }

    let zoom = if design_mode {
        transient.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    };
    let grid_size = panel.grid_size;
    let available_world = viewport_hint.size() / zoom;
    let virtual_world = canvas_virtual_size(panel, available_world);
    let virtual_size = virtual_world * zoom;
    let space_held = ctx.input(|i| i.key_down(egui::Key::Space));
    let dbc_pairs: [(ChannelId, &DbcDatabase); 2] = [(ChannelId(1), dbc_a), (ChannelId(2), dbc_b)];

    let mut scroll_area = egui::ScrollArea::both()
        .auto_shrink([false, false])
        .id_salt(("panel_canvas_scroll", panel.id));
    if let Some(offset) = transient.pending_scroll.take() {
        scroll_area = scroll_area.scroll_offset(offset);
    }

    let scroll_out = scroll_area.show(ui, |ui| {
        let (canvas_rect, canvas_response) =
            ui.allocate_exact_size(virtual_size, egui::Sense::click_and_drag());
        let canvas_origin = canvas_rect.min;
        let painter = ui.painter_at(canvas_rect);
        // Visible viewport in screen coordinates, used to skip painting and
        // interacting with widgets outside the visible canvas area.
        let visible_rect = canvas_rect.intersect(ui.clip_rect());
        let to_screen =
            |x: f32, y: f32| egui::pos2(canvas_origin.x + x * zoom, canvas_origin.y + y * zoom);
        let to_world = |p: egui::Pos2| {
            [
                (p.x - canvas_origin.x) / zoom,
                (p.y - canvas_origin.y) / zoom,
            ]
        };

        let panning = canvas_response.dragged_by(egui::PointerButton::Middle)
            || (space_held && canvas_response.dragged_by(egui::PointerButton::Primary));
        if panning {
            ui.scroll_with_delta(canvas_response.drag_delta());
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if space_held && canvas_response.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }

        let panel_rect = egui::Rect::from_min_size(
            canvas_origin,
            egui::vec2(panel.canvas_size[0] * zoom, panel.canvas_size[1] * zoom),
        );

        // background grid and nominal panel bounds in design mode
        if design_mode {
            painter.rect_filled(canvas_rect, 0.0, egui::Color32::from_gray(30));
            painter.rect_filled(panel_rect, 0.0, egui::Color32::from_gray(40));
            let step = grid_size * zoom;
            if step >= 3.0 && visible_rect.is_positive() {
                let mut x = canvas_origin.x
                    + ((visible_rect.left() - canvas_origin.x) / step).floor() * step;
                let y_start = canvas_origin.y
                    + ((visible_rect.top() - canvas_origin.y) / step).floor() * step;
                while x <= visible_rect.right() {
                    let mut y = y_start;
                    while y <= visible_rect.bottom() {
                        painter.circle_filled(
                            egui::Pos2::new(x, y),
                            1.0,
                            egui::Color32::from_gray(85),
                        );
                        y += step;
                    }
                    x += step;
                }
            }
            painter.rect_stroke(
                panel_rect,
                0.0,
                egui::Stroke::new(1.5_f32, egui::Color32::from_gray(120)),
                egui::StrokeKind::Inside,
            );
        }

        let mut pending_writes: Vec<(DataBinding, f64)> = Vec::new();
        let mut pending_text_writes: Vec<(DataBinding, String)> = Vec::new();
        let mut widget_interaction_this_frame = false;
        let mut widget_clicked_this_frame = false;

        // GroupBox first (background layer), everything else on top. Within
        // each layer the Vec order is the z-order (undoable). The order is
        // cached and only recomputed when widget IDs/layers change.
        let layer_fp = layer_order_fingerprint(panel);
        if transient.layer_cache_fingerprint != Some(layer_fp)
            || transient.layer_order.len() != panel.widgets.len()
        {
            let mut order: Vec<usize> = (0..panel.widgets.len()).collect();
            order.sort_by_key(|&i| {
                if matches!(panel.widgets[i].kind, WidgetKind::GroupBox { .. }) {
                    0
                } else {
                    1
                }
            });
            transient.layer_cache_fingerprint = Some(layer_fp);
            transient.layer_order = order;
        }
        let order_len = transient.layer_order.len();
        let mut drawn_widgets = 0usize;
        let mut culled_widgets = 0usize;

        for order_pos in 0..order_len {
            let idx = transient.layer_order[order_pos];
            if idx >= panel.widgets.len() {
                continue;
            }
            let (widget_id, pos, size, hidden) = {
                let w = &panel.widgets[idx];
                (w.id, w.pos, w.size, w.hidden)
            };
            let widget_rect = egui::Rect::from_min_size(
                to_screen(pos[0], pos[1]),
                egui::vec2(size[0] * zoom, size[1] * zoom),
            );
            if !widget_rect.intersects(visible_rect) {
                culled_widgets += 1;
                continue;
            }
            drawn_widgets += 1;

            // Render the widget (or hide it). Hidden widgets are omitted
            // from Preview Mode and shown as a ghost outline in Design Mode.
            if !(hidden && !design_mode) {
                if hidden {
                    painter.rect_filled(
                        widget_rect,
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(120, 120, 120, 28),
                    );
                    painter.rect_stroke(
                        widget_rect,
                        0.0,
                        egui::Stroke::new(1.0_f32, egui::Color32::from_gray(140)),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        widget_rect.min + egui::vec2(4.0, 2.0),
                        egui::Align2::LEFT_TOP,
                        "Hidden",
                        egui::FontId::proportional(10.0),
                        egui::Color32::from_gray(160),
                    );
                } else {
                    let w = &panel.widgets[idx];
                    let is_text_widget = matches!(
                        w.kind,
                        WidgetKind::TextInput { .. } | WidgetKind::TextOutput { .. }
                    );
                    if is_text_widget {
                        let current_text = snapshot.text(w.id);
                        let new_text = ui
                            .allocate_new_ui(
                                egui::UiBuilder::new()
                                    .max_rect(widget_rect)
                                    .id_salt(("panel_widget_ui", w.id)),
                                |ui| {
                                    crate::ui::panel_panel::widgets::render_text_widget(
                                        ui,
                                        widget_rect,
                                        w,
                                        current_text,
                                        dark_mode,
                                        design_mode,
                                    )
                                },
                            )
                            .inner;
                        if w.can_write_binding(design_mode) {
                            if let Some(txt) = new_text {
                                pending_text_writes.push((w.binding.clone(), txt));
                            }
                        }
                    } else {
                        let current_val = snapshot.numeric(w.id);
                        let env_range = if let DataBinding::EnvVar { name } = &w.binding {
                            env_vars.get(name).map(|var| {
                                let min = match &var.min_value {
                                    Some(crate::panel::EnvVarBound::Float(value)) => Some(*value),
                                    Some(crate::panel::EnvVarBound::Int(value)) => {
                                        Some(*value as f64)
                                    }
                                    None => None,
                                };
                                let max = match &var.max_value {
                                    Some(crate::panel::EnvVarBound::Float(value)) => Some(*value),
                                    Some(crate::panel::EnvVarBound::Int(value)) => {
                                        Some(*value as f64)
                                    }
                                    None => None,
                                };
                                (min, max)
                            })
                        } else {
                            None
                        };
                        let new_val = ui
                            .allocate_new_ui(
                                egui::UiBuilder::new()
                                    .max_rect(widget_rect)
                                    .id_salt(("panel_widget_ui", w.id)),
                                |ui| {
                                    crate::ui::panel_panel::widgets::render_widget(
                                        ui,
                                        widget_rect,
                                        w,
                                        current_val,
                                        env_range,
                                        dark_mode,
                                        design_mode,
                                    )
                                },
                            )
                            .inner;
                        if w.can_write_binding(design_mode) {
                            if let Some(val) = new_val {
                                pending_writes.push((w.binding.clone(), val));
                            }
                        }
                    }
                }
            }

            if design_mode {
                let is_selected = transient.is_selected(widget_id);
                let single_selection = transient.selected_widgets.len() == 1;
                let mut resizing = false;
                if is_selected {
                    painter.rect_stroke(
                        widget_rect,
                        0.0,
                        egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                        egui::StrokeKind::Outside,
                    );
                    if single_selection {
                        let handle = egui::Rect::from_min_size(
                            widget_rect.max - egui::vec2(8.0, 8.0),
                            egui::vec2(8.0, 8.0),
                        );
                        painter.rect_filled(handle, 0.0, egui::Color32::from_rgb(0, 180, 255));
                        let hr = ui.interact(
                            handle,
                            ui.id().with(("resize", widget_id)),
                            egui::Sense::drag(),
                        );
                        if hr.hovered() || hr.dragged() || hr.drag_started() {
                            resizing = true;
                            ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
                        }
                        if hr.drag_started() {
                            transient
                                .history
                                .begin_transaction(panel, &transient.selected_widgets);
                            transient.resize_origin_size = Some(panel.widgets[idx].size);
                            transient.resize_accumulated_delta = egui::Vec2::ZERO;
                            transient.active_snap_x = None;
                            transient.active_snap_y = None;
                        }
                        if hr.dragged() {
                            transient.resize_accumulated_delta += hr.drag_delta() / zoom;
                            if let Some(origin) = transient.resize_origin_size {
                                let snap = smart_snap_resize(
                                    panel,
                                    widget_id,
                                    pos,
                                    origin,
                                    [
                                        transient.resize_accumulated_delta.x,
                                        transient.resize_accumulated_delta.y,
                                    ],
                                    grid_size,
                                    transient.snap_to_grid,
                                    transient.smart_guides,
                                    6.0 / zoom,
                                );
                                panel.widgets[idx].size = snap.size;
                                transient.active_snap_x = snap.guide_x;
                                transient.active_snap_y = snap.guide_y;
                            }
                        }
                        if hr.drag_stopped() {
                            transient.resize_origin_size = None;
                            transient.active_snap_x = None;
                            transient.active_snap_y = None;
                            transient
                                .history
                                .commit_transaction(panel, &transient.selected_widgets);
                        }
                    }
                }

                let resp = ui.interact(
                    widget_rect,
                    ui.id().with(("select_w", widget_id)),
                    if resizing || space_held {
                        egui::Sense::hover()
                    } else {
                        egui::Sense::click_and_drag()
                    },
                );
                if !resizing && !space_held {
                    if resp.hovered() && !resp.dragged() {
                        ctx.set_cursor_icon(egui::CursorIcon::Grab);
                    }
                    if resp.drag_started() {
                        widget_interaction_this_frame = true;
                        let mods = ctx.input(|i| i.modifiers);
                        if !transient.is_selected(widget_id) {
                            if mods.command || mods.shift {
                                transient.add_selected(widget_id);
                            } else {
                                transient.select_only(widget_id);
                            }
                        }
                        transient.signal_search_query.clear();
                        transient.drag_origin_positions = panel
                            .widgets
                            .iter()
                            .filter(|w| transient.selected_widgets.contains(&w.id))
                            .map(|w| (w.id, w.pos))
                            .collect();
                        transient.drag_accumulated_delta = egui::Vec2::ZERO;
                        transient.active_snap_x = None;
                        transient.active_snap_y = None;
                        transient
                            .history
                            .begin_transaction(panel, &transient.selected_widgets);
                    }
                    if resp.dragged() {
                        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                        transient.drag_accumulated_delta += resp.drag_delta() / zoom;
                        let raw = [
                            transient.drag_accumulated_delta.x,
                            transient.drag_accumulated_delta.y,
                        ];
                        let origins = transient.drag_origin_positions.clone();
                        let moving_ids: Vec<u64> = origins.iter().map(|(id, _)| *id).collect();
                        let snap = smart_snap_drag(
                            panel,
                            &moving_ids,
                            &origins,
                            raw,
                            grid_size,
                            transient.snap_to_grid,
                            transient.smart_guides,
                            6.0 / zoom,
                        );
                        for (wide, origin) in &origins {
                            if let Some(w) = panel.widgets.iter_mut().find(|w| w.id == *wide) {
                                w.pos[0] = (origin[0] + snap.delta[0]).max(0.0);
                                w.pos[1] = (origin[1] + snap.delta[1]).max(0.0);
                            }
                        }
                        transient.active_snap_x = snap.guide_x;
                        transient.active_snap_y = snap.guide_y;
                    }
                    if resp.drag_stopped() {
                        transient.drag_origin_positions.clear();
                        transient.drag_accumulated_delta = egui::Vec2::ZERO;
                        transient.active_snap_x = None;
                        transient.active_snap_y = None;
                        transient
                            .history
                            .commit_transaction(panel, &transient.selected_widgets);
                    }
                    if resp.clicked() {
                        widget_interaction_this_frame = true;
                        widget_clicked_this_frame = true;
                        let mods = ctx.input(|i| i.modifiers);
                        transient.apply_click_selection(widget_id, mods.shift, mods.command, true);
                        transient.signal_search_query.clear();
                        transient.marquee_start = None;
                        transient.marquee_current = None;
                        transient.marquee_base.clear();
                    }
                }
            }
        }

        // Canvas edge/corner resize handles (like window borders). The
        // nominal panel bounds are anchored at the canvas origin, so dragging
        // the right edge changes width, the bottom edge changes height, and
        // the bottom-right corner changes both.
        if design_mode {
            const EDGE_HANDLE: f32 = 10.0;
            const CORNER_HANDLE: f32 = 16.0;
            let right_edge = egui::Rect::from_min_max(
                egui::pos2(
                    panel_rect.right() - EDGE_HANDLE * 0.5,
                    panel_rect.top() + CORNER_HANDLE.min(panel_rect.height() * 0.3),
                ),
                egui::pos2(
                    panel_rect.right() + EDGE_HANDLE * 0.5,
                    panel_rect.bottom() - CORNER_HANDLE.min(panel_rect.height() * 0.3),
                ),
            );
            let bottom_edge = egui::Rect::from_min_max(
                egui::pos2(
                    panel_rect.left() + CORNER_HANDLE.min(panel_rect.width() * 0.3),
                    panel_rect.bottom() - EDGE_HANDLE * 0.5,
                ),
                egui::pos2(
                    panel_rect.right() - CORNER_HANDLE.min(panel_rect.width() * 0.3),
                    panel_rect.bottom() + EDGE_HANDLE * 0.5,
                ),
            );
            let corner_edge = egui::Rect::from_min_max(
                egui::pos2(
                    panel_rect.right() - CORNER_HANDLE,
                    panel_rect.bottom() - CORNER_HANDLE,
                ),
                egui::pos2(panel_rect.right(), panel_rect.bottom()),
            );
            let handles = [
                (
                    CanvasResizeHandle::Right,
                    right_edge,
                    egui::CursorIcon::ResizeHorizontal,
                    "Drag to resize canvas width",
                ),
                (
                    CanvasResizeHandle::Bottom,
                    bottom_edge,
                    egui::CursorIcon::ResizeVertical,
                    "Drag to resize canvas height",
                ),
                (
                    CanvasResizeHandle::Corner,
                    corner_edge,
                    egui::CursorIcon::ResizeNwSe,
                    "Drag to resize canvas width and height",
                ),
            ];
            let accent = egui::Color32::from_rgb(0, 190, 255);
            let idle_handle = egui::Color32::from_rgba_unmultiplied(0, 180, 255, 150);
            let mut canvas_resize_active = false;

            for (kind, hit_rect, cursor, hint) in handles {
                let id_salt = match kind {
                    CanvasResizeHandle::Right => 0u8,
                    CanvasResizeHandle::Bottom => 1,
                    CanvasResizeHandle::Corner => 2,
                };
                let resp = ui
                    .interact(
                        hit_rect,
                        ui.id().with(("canvas_resize", panel.id, id_salt)),
                        egui::Sense::drag(),
                    )
                    .on_hover_text(hint);
                let hot =
                    resp.hovered() || resp.dragged() || resp.drag_started() || resp.drag_stopped();
                if hot {
                    canvas_resize_active = true;
                    ctx.set_cursor_icon(cursor);
                }
                if resp.drag_started() {
                    transient
                        .history
                        .begin_transaction(panel, &transient.selected_widgets);
                    transient.canvas_resize_handle = Some(kind);
                    transient.canvas_resize_origin = Some(panel.canvas_size);
                    transient.canvas_resize_accumulated = egui::Vec2::ZERO;
                }
                if resp.dragged() {
                    transient.canvas_resize_accumulated += resp.drag_delta() / zoom;
                    if let (Some(origin), Some(active_handle)) = (
                        transient.canvas_resize_origin,
                        transient.canvas_resize_handle,
                    ) {
                        let delta = transient.canvas_resize_accumulated;
                        let mut new_size = origin;
                        if matches!(
                            active_handle,
                            CanvasResizeHandle::Right | CanvasResizeHandle::Corner
                        ) {
                            new_size[0] = (origin[0] + delta.x).clamp(240.0, 4096.0).round();
                        }
                        if matches!(
                            active_handle,
                            CanvasResizeHandle::Bottom | CanvasResizeHandle::Corner
                        ) {
                            new_size[1] = (origin[1] + delta.y).clamp(240.0, 4096.0).round();
                        }
                        panel.canvas_size = new_size;
                    }
                }
                if resp.drag_stopped() {
                    transient.canvas_resize_handle = None;
                    transient.canvas_resize_origin = None;
                    transient.canvas_resize_accumulated = egui::Vec2::ZERO;
                    transient
                        .history
                        .commit_transaction(panel, &transient.selected_widgets);
                }

                let handle_color = if hot { accent } else { idle_handle };
                match kind {
                    CanvasResizeHandle::Right => {
                        if hot {
                            painter.line_segment(
                                [panel_rect.right_top(), panel_rect.right_bottom()],
                                egui::Stroke::new(2.0_f32, accent),
                            );
                        }
                        let grip = egui::Rect::from_center_size(
                            egui::pos2(panel_rect.right() - 2.0, panel_rect.center().y),
                            egui::vec2(3.0, 34.0),
                        );
                        painter.rect_filled(grip, 1.5, handle_color);
                    }
                    CanvasResizeHandle::Bottom => {
                        if hot {
                            painter.line_segment(
                                [panel_rect.left_bottom(), panel_rect.right_bottom()],
                                egui::Stroke::new(2.0_f32, accent),
                            );
                        }
                        let grip = egui::Rect::from_center_size(
                            egui::pos2(panel_rect.center().x, panel_rect.bottom() - 2.0),
                            egui::vec2(34.0, 3.0),
                        );
                        painter.rect_filled(grip, 1.5, handle_color);
                    }
                    CanvasResizeHandle::Corner => {
                        if hot {
                            painter.rect_filled(
                                corner_edge,
                                0.0,
                                egui::Color32::from_rgba_unmultiplied(0, 180, 255, 35),
                            );
                            painter.rect_stroke(
                                corner_edge,
                                0.0,
                                egui::Stroke::new(1.5_f32, accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let corner = panel_rect.right_bottom();
                        for i in 0..3 {
                            let offset = 5.0 + i as f32 * 4.0;
                            painter.line_segment(
                                [
                                    egui::pos2(corner.x - offset, corner.y - 3.0),
                                    egui::pos2(corner.x - 3.0, corner.y - offset),
                                ],
                                egui::Stroke::new(1.5_f32, handle_color),
                            );
                        }
                    }
                }
            }
            if canvas_resize_active {
                widget_interaction_this_frame = true;
            }
        }

        transient.diag_total_widgets = panel.widgets.len();
        transient.diag_drawn_widgets = drawn_widgets;
        transient.diag_culled_widgets = culled_widgets;

        // Rubber-band marquee selection on empty canvas.
        if design_mode && !space_held && !widget_interaction_this_frame {
            let widget_dragging = !transient.drag_origin_positions.is_empty()
                || transient.resize_origin_size.is_some();
            if !widget_dragging && canvas_response.drag_started_by(egui::PointerButton::Primary) {
                if let Some(pos) = canvas_response.interact_pointer_pos() {
                    let mods = ctx.input(|i| i.modifiers);
                    transient.marquee_start = Some(pos);
                    transient.marquee_current = Some(pos);
                    if mods.shift || mods.command {
                        transient.marquee_base = transient.selected_widgets.clone();
                    } else {
                        transient.marquee_base.clear();
                        transient.selected_widgets.clear();
                    }
                }
            }
            if transient.marquee_start.is_some() {
                if let Some(pos) = ctx.pointer_interact_pos() {
                    transient.marquee_current = Some(pos);
                }
                if canvas_response.dragged_by(egui::PointerButton::Primary) {
                    if let (Some(start), Some(cur)) =
                        (transient.marquee_start, transient.marquee_current)
                    {
                        let a = to_world(start);
                        let b = to_world(cur);
                        let min = [a[0].min(b[0]).max(0.0), a[1].min(b[1]).max(0.0)];
                        let max = [a[0].max(b[0]).max(0.0), a[1].max(b[1]).max(0.0)];
                        let hits = widgets_intersecting_rect(panel, min, max);
                        let mods = ctx.input(|i| i.modifiers);
                        if mods.command {
                            let mut sel = transient.marquee_base.clone();
                            for id in hits {
                                if let Some(p) = sel.iter().position(|x| *x == id) {
                                    sel.remove(p);
                                } else {
                                    sel.push(id);
                                }
                            }
                            transient.selected_widgets = sel;
                        } else {
                            let mut sel = transient.marquee_base.clone();
                            for id in hits {
                                if !sel.contains(&id) {
                                    sel.push(id);
                                }
                            }
                            transient.selected_widgets = sel;
                        }
                        transient.signal_search_query.clear();
                    }
                }
                let released = canvas_response.drag_stopped_by(egui::PointerButton::Primary)
                    || !ctx.input(|i| i.pointer.primary_down());
                if released {
                    transient.marquee_start = None;
                    transient.marquee_current = None;
                    transient.marquee_base.clear();
                }
            }
            if canvas_response.clicked()
                && !widget_clicked_this_frame
                && transient.marquee_start.is_none()
            {
                let mods = ctx.input(|i| i.modifiers);
                if !(mods.shift || mods.command) {
                    transient.selected_widgets.clear();
                    transient.signal_search_query.clear();
                }
            }
        } else if panning {
            transient.marquee_start = None;
            transient.marquee_current = None;
            transient.marquee_base.clear();
        }

        if let (Some(a), Some(b)) = (transient.marquee_start, transient.marquee_current) {
            let rect = egui::Rect::from_two_pos(a, b);
            painter.rect_filled(
                rect,
                0.0,
                egui::Color32::from_rgba_unmultiplied(0, 120, 255, 35),
            );
            painter.rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                egui::StrokeKind::Inside,
            );
        }

        if design_mode && !ctx.wants_keyboard_input() && transient.focused {
            let ids = transient.selected_widgets.clone();
            let mut undo_requested = false;
            let mut redo_requested = false;
            let mut duplicate_requested = false;
            let mut delete_requested = false;
            let mut deselect_requested = false;
            let mut copy_requested = false;
            let mut cut_requested = false;
            let mut paste_requested = false;
            let mut select_all_requested = false;
            let mut move_delta = egui::Vec2::ZERO;
            let mut resize_single: Option<(f32, f32)> = None;
            let step = if ctx.input(|i| i.modifiers.shift) {
                1.0
            } else if grid_size > 0.0 {
                grid_size
            } else {
                8.0
            };
            let redo_mods = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
            ctx.input_mut(|i| {
                if i.consume_key(redo_mods, egui::Key::Z)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::Y)
                {
                    redo_requested = true;
                } else if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z) {
                    undo_requested = true;
                }

                let arrow_mods = i.modifiers;
                let left = i.consume_key(arrow_mods, egui::Key::ArrowLeft);
                let right = i.consume_key(arrow_mods, egui::Key::ArrowRight);
                let up = i.consume_key(arrow_mods, egui::Key::ArrowUp);
                let down = i.consume_key(arrow_mods, egui::Key::ArrowDown);
                if !ids.is_empty() {
                    if arrow_mods.command {
                        let mut dw = 0.0;
                        let mut dh = 0.0;
                        if left {
                            dw -= step;
                        }
                        if right {
                            dw += step;
                        }
                        if up {
                            dh -= step;
                        }
                        if down {
                            dh += step;
                        }
                        resize_single = Some((dw, dh));
                    } else {
                        if left {
                            move_delta.x -= step;
                        }
                        if right {
                            move_delta.x += step;
                        }
                        if up {
                            move_delta.y -= step;
                        }
                        if down {
                            move_delta.y += step;
                        }
                    }
                }

                if !ids.is_empty() {
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                        || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
                    {
                        delete_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                        deselect_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::D)
                        || i.consume_key(egui::Modifiers::CTRL, egui::Key::D)
                    {
                        duplicate_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::C)
                        || i.consume_key(egui::Modifiers::CTRL, egui::Key::C)
                    {
                        copy_requested = true;
                    }
                    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::X)
                        || i.consume_key(egui::Modifiers::CTRL, egui::Key::X)
                    {
                        cut_requested = true;
                    }
                }
                if i.consume_key(egui::Modifiers::COMMAND, egui::Key::V)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::V)
                {
                    paste_requested = true;
                }
                if i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)
                    || i.consume_key(egui::Modifiers::CTRL, egui::Key::A)
                {
                    select_all_requested = true;
                }
            });

            if select_all_requested {
                transient.selected_widgets = panel.widgets.iter().map(|w| w.id).collect();
                transient.signal_search_query.clear();
            }
            if undo_requested {
                transient
                    .history
                    .undo(panel, &mut transient.selected_widgets);
                transient.clear_editor_message();
            }
            if redo_requested {
                transient
                    .history
                    .redo(panel, &mut transient.selected_widgets);
                transient.clear_editor_message();
            }

            if !ids.is_empty() && (move_delta != egui::Vec2::ZERO || resize_single.is_some()) {
                let key = format!("edit:{:?}", ids);
                if let Some((dw, dh)) = resize_single {
                    if ids.len() == 1 {
                        transient.history.record_mutation(
                            panel,
                            &mut transient.selected_widgets,
                            Some(&key),
                            |p, _| {
                                if let Some(w) = p.widgets.iter_mut().find(|w| w.id == ids[0]) {
                                    w.size[0] = (w.size[0] + dw).max(24.0);
                                    w.size[1] = (w.size[1] + dh).max(24.0);
                                }
                            },
                        );
                    }
                } else {
                    transient.history.record_mutation(
                        panel,
                        &mut transient.selected_widgets,
                        Some(&key),
                        |p, _| {
                            for w in &mut p.widgets {
                                if ids.contains(&w.id) {
                                    w.pos[0] = (w.pos[0] + move_delta.x).max(0.0);
                                    w.pos[1] = (w.pos[1] + move_delta.y).max(0.0);
                                }
                            }
                        },
                    );
                }
            }

            if delete_requested {
                transient.history.record_mutation(
                    panel,
                    &mut transient.selected_widgets,
                    None,
                    |p, sel| {
                        p.widgets.retain(|w| !ids.contains(&w.id));
                        sel.clear();
                    },
                );
            } else if deselect_requested {
                transient.selected_widgets.clear();
            } else if duplicate_requested && !ids.is_empty() {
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
            } else if copy_requested && !ids.is_empty() {
                if clipboard.copy_widgets(panel, &ids) {
                    transient.set_editor_message("Copied");
                }
            } else if cut_requested && !ids.is_empty() {
                if clipboard.copy_widgets(panel, &ids) {
                    transient.history.record_mutation(
                        panel,
                        &mut transient.selected_widgets,
                        None,
                        |p, sel| {
                            p.widgets.retain(|w| !ids.contains(&w.id));
                            sel.clear();
                        },
                    );
                    transient.set_editor_message("Cut");
                }
            } else if paste_requested && clipboard.has_widgets() {
                let grid = panel.grid_size;
                transient.history.record_mutation(
                    panel,
                    &mut transient.selected_widgets,
                    None,
                    |p, sel| {
                        let new_ids = clipboard.paste_widgets(p, grid);
                        if !new_ids.is_empty() {
                            *sel = new_ids;
                        }
                    },
                );
                transient.set_editor_message("Pasted");
            }
        }

        if !pending_writes.is_empty() {
            for (binding, val) in pending_writes.drain(..) {
                if is_simulation && matches!(binding, DataBinding::DbcSignal { .. }) {
                    transient.set_editor_message("Panel CAN TX is not available in simulation yet");
                    continue;
                }
                let changed =
                    runtime.write_binding_value(&binding, val, &mut *env_vars, &dbc_pairs, cmd_tx);
                if changed {
                    if let DataBinding::EnvVar { name } = binding {
                        if let Err(error) = stats.notify_env_var_changed(&name) {
                            stats.set_error(Some(error));
                        }
                    }
                }
            }
        }

        for (binding, text) in pending_text_writes.drain(..) {
            if runtime.write_binding_text(&binding, text, &mut *env_vars) {
                if let DataBinding::EnvVar { name } = binding {
                    if let Err(error) = stats.notify_env_var_changed(&name) {
                        stats.set_error(Some(error));
                    }
                }
            }
        }

        canvas_origin
    });

    let canvas_origin = scroll_out.inner;
    let viewport = scroll_out.inner_rect;
    transient.canvas_viewport_size = viewport.size();
    transient.scroll_offset = scroll_out.state.offset;

    if !design_mode || viewport.width() <= 1.0 || viewport.height() <= 1.0 {
        return;
    }

    // Rulers, guide lines, minimap, and smart-snap indicators are rendered as
    // an overlay in screen space so they stay crisp and fixed while zooming.
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(viewport), |ui| {
        ui.set_clip_rect(viewport);
        let painter = ui.painter().with_clip_rect(viewport);
        let world_to_screen =
            |x: f32, y: f32| egui::pos2(canvas_origin.x + x * zoom, canvas_origin.y + y * zoom);
        let pointer_world = |ui: &egui::Ui| -> Option<[f32; 2]> {
            ui.ctx().pointer_interact_pos().map(|p| {
                [
                    (p.x - canvas_origin.x) / zoom,
                    (p.y - canvas_origin.y) / zoom,
                ]
            })
        };
        let guide_pos = |world: f32, max: f32| {
            let snapped = if transient.snap_to_grid {
                snap_value(world, grid_size, true)
            } else {
                world
            };
            snapped.clamp(0.0, max)
        };

        // Active smart alignment guides.
        if let Some(x) = transient.active_snap_x {
            let sx = world_to_screen(x, 0.0).x;
            painter.line_segment(
                [
                    egui::pos2(sx, viewport.top()),
                    egui::pos2(sx, viewport.bottom()),
                ],
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(255, 0, 200)),
            );
        }
        if let Some(y) = transient.active_snap_y {
            let sy = world_to_screen(0.0, y).y;
            painter.line_segment(
                [
                    egui::pos2(viewport.left(), sy),
                    egui::pos2(viewport.right(), sy),
                ],
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(255, 0, 200)),
            );
        }

        // Existing draggable guides.
        let guides = panel.guides.clone();
        let mut remove_guide: Option<usize> = None;
        let overlay_inset = if transient.show_rulers {
            RULER_SIZE
        } else {
            0.0
        };
        if transient.show_guides {
            for (idx, guide) in guides.iter().enumerate() {
                let (line_start, line_end, hit_rect) = match guide.axis {
                    GuideAxis::Vertical => {
                        let sx = world_to_screen(guide.position, 0.0).x;
                        (
                            egui::pos2(sx, viewport.top() + overlay_inset),
                            egui::pos2(sx, viewport.bottom()),
                            egui::Rect::from_min_max(
                                egui::pos2(sx - 4.0, viewport.top() + overlay_inset),
                                egui::pos2(sx + 4.0, viewport.bottom()),
                            ),
                        )
                    }
                    GuideAxis::Horizontal => {
                        let sy = world_to_screen(0.0, guide.position).y;
                        (
                            egui::pos2(viewport.left() + overlay_inset, sy),
                            egui::pos2(viewport.right(), sy),
                            egui::Rect::from_min_max(
                                egui::pos2(viewport.left() + overlay_inset, sy - 4.0),
                                egui::pos2(viewport.right(), sy + 4.0),
                            ),
                        )
                    }
                };
                let resp = ui.interact(
                    hit_rect,
                    ui.id().with(("guide", panel.id, idx)),
                    egui::Sense::click_and_drag(),
                );
                let hovered = resp.hovered() || resp.dragged();
                painter.line_segment(
                    [line_start, line_end],
                    egui::Stroke::new(
                        if hovered { 2.0_f32 } else { 1.0_f32 },
                        if hovered {
                            egui::Color32::from_rgb(0, 220, 255)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(0, 180, 255, 150)
                        },
                    ),
                );
                if resp.drag_started() {
                    transient
                        .history
                        .begin_transaction(panel, &transient.selected_widgets);
                }
                if resp.dragged() {
                    if let Some(world) = pointer_world(ui) {
                        let pos = match guide.axis {
                            GuideAxis::Vertical => guide_pos(world[0], panel.canvas_size[0]),
                            GuideAxis::Horizontal => guide_pos(world[1], panel.canvas_size[1]),
                        };
                        if let Some(target) = panel.guides.get_mut(idx) {
                            target.position = pos;
                        }
                    }
                }
                if resp.drag_stopped() {
                    transient
                        .history
                        .commit_transaction(panel, &transient.selected_widgets);
                }
                if resp.secondary_clicked() {
                    remove_guide = Some(idx);
                }
            }
        }
        if let Some(idx) = remove_guide {
            transient.history.record_mutation(
                panel,
                &mut transient.selected_widgets,
                None,
                |p, _| {
                    if idx < p.guides.len() {
                        p.guides.remove(idx);
                    }
                },
            );
        }

        // Rulers and drag-to-create guides.
        if transient.show_rulers {
            let top_rect = egui::Rect::from_min_max(
                egui::pos2(viewport.left() + RULER_SIZE, viewport.top()),
                egui::pos2(viewport.right(), viewport.top() + RULER_SIZE),
            );
            let left_rect = egui::Rect::from_min_max(
                egui::pos2(viewport.left(), viewport.top() + RULER_SIZE),
                egui::pos2(viewport.left() + RULER_SIZE, viewport.bottom()),
            );
            let ruler_bg = egui::Color32::from_rgba_unmultiplied(24, 26, 30, 235);
            let ruler_fg = egui::Color32::from_gray(190);
            let ticks = [10.0_f32, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0];
            let tick_step = ticks
                .iter()
                .copied()
                .find(|step| step * zoom >= 46.0)
                .unwrap_or(1000.0);
            let visible_world_left = (viewport.left() - canvas_origin.x) / zoom;
            let visible_world_right = (viewport.right() - canvas_origin.x) / zoom;
            let visible_world_top = (viewport.top() - canvas_origin.y) / zoom;
            let visible_world_bottom = (viewport.bottom() - canvas_origin.y) / zoom;

            painter.rect_filled(top_rect, 0.0, ruler_bg);
            painter.rect_filled(left_rect, 0.0, ruler_bg);
            painter.rect_filled(
                egui::Rect::from_min_size(viewport.min, egui::vec2(RULER_SIZE, RULER_SIZE)),
                0.0,
                ruler_bg,
            );
            painter.line_segment(
                [top_rect.left_bottom(), top_rect.right_bottom()],
                egui::Stroke::new(1.0_f32, egui::Color32::from_gray(80)),
            );
            painter.line_segment(
                [left_rect.right_top(), left_rect.right_bottom()],
                egui::Stroke::new(1.0_f32, egui::Color32::from_gray(80)),
            );

            let mut wx = (visible_world_left / tick_step).floor() * tick_step;
            while wx <= visible_world_right + tick_step {
                let sx = world_to_screen(wx, 0.0).x;
                if sx >= top_rect.left() && sx <= top_rect.right() {
                    painter.line_segment(
                        [
                            egui::pos2(sx, viewport.top() + RULER_SIZE - 6.0),
                            egui::pos2(sx, viewport.top() + RULER_SIZE),
                        ],
                        egui::Stroke::new(1.0_f32, ruler_fg),
                    );
                    painter.text(
                        egui::pos2(sx + 2.0, viewport.top() + 1.0),
                        egui::Align2::LEFT_TOP,
                        format!("{wx:.0}"),
                        egui::FontId::monospace(9.0),
                        ruler_fg,
                    );
                }
                wx += tick_step;
            }
            let mut wy = (visible_world_top / tick_step).floor() * tick_step;
            while wy <= visible_world_bottom + tick_step {
                let sy = world_to_screen(0.0, wy).y;
                if sy >= left_rect.top() && sy <= left_rect.bottom() {
                    painter.line_segment(
                        [
                            egui::pos2(viewport.left() + RULER_SIZE - 6.0, sy),
                            egui::pos2(viewport.left() + RULER_SIZE, sy),
                        ],
                        egui::Stroke::new(1.0_f32, ruler_fg),
                    );
                    painter.text(
                        egui::pos2(viewport.left() + 1.0, sy + 1.0),
                        egui::Align2::LEFT_TOP,
                        format!("{wy:.0}"),
                        egui::FontId::monospace(9.0),
                        ruler_fg,
                    );
                }
                wy += tick_step;
            }

            let top_resp = ui.interact(
                top_rect,
                ui.id().with(("ruler_top", panel.id)),
                egui::Sense::click_and_drag(),
            );
            let left_resp = ui.interact(
                left_rect,
                ui.id().with(("ruler_left", panel.id)),
                egui::Sense::click_and_drag(),
            );
            let top_started = top_resp.drag_started();
            let left_started = left_resp.drag_started();
            if top_started && transient.show_guides {
                if let Some(world) = pointer_world(ui) {
                    transient
                        .history
                        .begin_transaction(panel, &transient.selected_widgets);
                    panel.guides.push(Guide {
                        axis: GuideAxis::Vertical,
                        position: guide_pos(world[0], panel.canvas_size[0]),
                    });
                    transient.active_guide_drag = Some(panel.guides.len() - 1);
                }
            }
            if left_started && transient.show_guides {
                if let Some(world) = pointer_world(ui) {
                    transient
                        .history
                        .begin_transaction(panel, &transient.selected_widgets);
                    panel.guides.push(Guide {
                        axis: GuideAxis::Horizontal,
                        position: guide_pos(world[1], panel.canvas_size[1]),
                    });
                    transient.active_guide_drag = Some(panel.guides.len() - 1);
                }
            }
            if top_resp.dragged() || left_resp.dragged() {
                if let Some(idx) = transient.active_guide_drag {
                    if let Some(world) = pointer_world(ui) {
                        if let Some(guide) = panel.guides.get_mut(idx) {
                            guide.position = match guide.axis {
                                GuideAxis::Vertical => guide_pos(world[0], panel.canvas_size[0]),
                                GuideAxis::Horizontal => guide_pos(world[1], panel.canvas_size[1]),
                            };
                        }
                    }
                }
            }
            if top_resp.drag_stopped() || left_resp.drag_stopped() {
                if transient.active_guide_drag.take().is_some() {
                    transient
                        .history
                        .commit_transaction(panel, &transient.selected_widgets);
                }
            }
        }

        // Minimap overlay.
        if transient.show_minimap && viewport.width() > 260.0 && viewport.height() > 200.0 {
            let max_widget_x = panel
                .widgets
                .iter()
                .map(|w| w.pos[0] + w.size[0] + 16.0)
                .fold(panel.canvas_size[0], f32::max);
            let max_widget_y = panel
                .widgets
                .iter()
                .map(|w| w.pos[1] + w.size[1] + 16.0)
                .fold(panel.canvas_size[1], f32::max);
            let world_extent = [max_widget_x.max(1.0), max_widget_y.max(1.0)];
            let map_w = 172.0_f32.min(viewport.width() * 0.28).max(100.0);
            let map_h = 116.0_f32.min(viewport.height() * 0.28).max(72.0);
            let map_rect = egui::Rect::from_min_size(
                egui::pos2(
                    viewport.right() - map_w - 10.0,
                    viewport.bottom() - map_h - 10.0,
                ),
                egui::vec2(map_w, map_h),
            );
            let inner = map_rect.shrink(4.0);
            let scale = (inner.width() / world_extent[0])
                .min(inner.height() / world_extent[1])
                .max(0.0001);
            let map_content = egui::vec2(world_extent[0] * scale, world_extent[1] * scale);
            let map_origin = inner.min + (inner.size() - map_content) / 2.0;
            let map_point = |wx: f32, wy: f32| -> egui::Pos2 {
                egui::pos2(map_origin.x + wx * scale, map_origin.y + wy * scale)
            };

            painter.rect_filled(
                map_rect,
                3.0,
                egui::Color32::from_rgba_unmultiplied(18, 20, 24, 230),
            );
            painter.rect_stroke(
                map_rect,
                3.0,
                egui::Stroke::new(1.0_f32, egui::Color32::from_gray(105)),
                egui::StrokeKind::Inside,
            );
            let panel_map = egui::Rect::from_min_size(
                map_origin,
                egui::vec2(panel.canvas_size[0] * scale, panel.canvas_size[1] * scale),
            );
            painter.rect_filled(
                panel_map,
                0.0,
                egui::Color32::from_rgba_unmultiplied(70, 74, 82, 180),
            );
            for w in &panel.widgets {
                let r = egui::Rect::from_min_size(
                    map_point(w.pos[0], w.pos[1]),
                    egui::vec2((w.size[0] * scale).max(2.0), (w.size[1] * scale).max(2.0)),
                );
                let color = if transient.is_selected(w.id) {
                    egui::Color32::from_rgb(0, 180, 255)
                } else if w.hidden {
                    egui::Color32::from_gray(120)
                } else {
                    egui::Color32::from_gray(175)
                };
                painter.rect_filled(r, 0.0, color);
            }
            if transient.show_guides {
                for guide in &panel.guides {
                    match guide.axis {
                        GuideAxis::Vertical => {
                            let x = map_point(guide.position, 0.0).x;
                            painter.line_segment(
                                [
                                    egui::pos2(x, panel_map.top()),
                                    egui::pos2(x, panel_map.bottom()),
                                ],
                                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                            );
                        }
                        GuideAxis::Horizontal => {
                            let y = map_point(0.0, guide.position).y;
                            painter.line_segment(
                                [
                                    egui::pos2(panel_map.left(), y),
                                    egui::pos2(panel_map.right(), y),
                                ],
                                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0, 180, 255)),
                            );
                        }
                    }
                }
            }
            let vis_min_x = (viewport.left() - canvas_origin.x) / zoom;
            let vis_min_y = (viewport.top() - canvas_origin.y) / zoom;
            let vis_max_x = (viewport.right() - canvas_origin.x) / zoom;
            let vis_max_y = (viewport.bottom() - canvas_origin.y) / zoom;
            let vis_rect = egui::Rect::from_min_max(
                map_point(vis_min_x.max(0.0), vis_min_y.max(0.0)),
                map_point(
                    vis_max_x.min(world_extent[0]),
                    vis_max_y.min(world_extent[1]),
                ),
            );
            painter.rect_stroke(
                vis_rect,
                0.0,
                egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(255, 200, 0)),
                egui::StrokeKind::Inside,
            );

            let map_resp = ui.interact(
                map_rect,
                ui.id().with(("minimap", panel.id)),
                egui::Sense::click_and_drag(),
            );
            if map_resp.clicked() || map_resp.dragged() {
                if let Some(p) = map_resp.interact_pointer_pos() {
                    let wx = ((p.x - map_origin.x) / scale).clamp(0.0, world_extent[0]);
                    let wy = ((p.y - map_origin.y) / scale).clamp(0.0, world_extent[1]);
                    let target = egui::vec2(
                        (wx * zoom - viewport.width() / 2.0).max(0.0),
                        (wy * zoom - viewport.height() / 2.0).max(0.0),
                    );
                    transient.pending_scroll = Some(target);
                    ui.ctx().request_repaint();
                }
            }
        }
    });
}
