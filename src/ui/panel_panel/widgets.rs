use crate::panel::{DataBinding, EnvVarStore, PanelWidget, WidgetKind};
use eframe::egui;
use egui::{Painter, Rect, Response, Sense, Vec2};

/// Theme-aware surface color for the widget body.
fn body_color(dark_mode: bool, edit_mode: bool) -> egui::Color32 {
    if edit_mode {
        egui::Color32::from_rgb(70, 80, 95)
    } else if dark_mode {
        crate::ui::theme::AppColors::BG_ELEVATED_DARK
    } else {
        crate::ui::theme::AppColors::BG_ELEVATED_LIGHT
    }
}

fn border_color(dark_mode: bool) -> egui::Color32 {
    if dark_mode {
        crate::ui::theme::AppColors::BORDER_SUBTLE_DARK
    } else {
        crate::ui::theme::AppColors::BORDER_SUBTLE_LIGHT
    }
}

fn text_color(dark_mode: bool) -> egui::Color32 {
    if dark_mode {
        crate::ui::theme::AppColors::TEXT_PRIMARY_DARK
    } else {
        crate::ui::theme::AppColors::TEXT_PRIMARY_LIGHT
    }
}

fn muted_color(dark_mode: bool) -> egui::Color32 {
    if dark_mode {
        crate::ui::theme::AppColors::TEXT_MUTED_DARK
    } else {
        crate::ui::theme::AppColors::TEXT_MUTED_LIGHT
    }
}

pub fn render_widget(
    ui: &mut egui::Ui,
    rect: Rect,
    widget: &PanelWidget,
    current_val: f64,
    env_range: Option<(Option<f64>, Option<f64>)>,
    dark_mode: bool,
    edit_mode: bool,
) -> Option<f64> {
    let rect = rect.shrink(2.0);
    let base_id = ui.id().with(("panel_widget_id", widget.id));
    // Design Mode and read-only bindings still display live values but never
    // accept widget interaction or produce writes back to the binding.
    let edit_mode = edit_mode || widget.is_binding_read_only();
    let outcome = match &widget.kind {
        WidgetKind::Led {
            on_value,
            off_value,
            on_color,
            off_color,
            label,
        } => {
            let painter = ui.painter();
            render_led(
                painter,
                rect,
                current_val,
                *on_value,
                *off_value,
                *on_color,
                *off_color,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::Switch {
            on_value,
            off_value,
            label,
        } => {
            let response = render_switch(
                ui,
                rect,
                current_val,
                *on_value,
                *off_value,
                label,
                base_id,
                dark_mode,
                edit_mode,
            );
            switch_outcome(&response, current_val, *on_value, *off_value)
        }
        WidgetKind::Odometer {
            digits,
            decimals,
            unit,
            label,
        } => {
            let painter = ui.painter();
            render_odometer(
                painter,
                rect,
                current_val,
                *digits,
                *decimals,
                unit,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::NumericDisplay {
            decimals,
            unit,
            label,
        } => {
            let painter = ui.painter();
            render_numeric_display(
                painter,
                rect,
                current_val,
                *decimals,
                unit,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::NumericInput {
            min,
            max,
            step,
            unit,
            label,
            send_on_change,
        } => render_numeric_input(
            ui,
            rect,
            current_val,
            *min,
            *max,
            *step,
            unit,
            label,
            base_id,
            dark_mode,
            edit_mode,
            *send_on_change,
        ),
        WidgetKind::Slider {
            min,
            max,
            orientation,
            label,
        } => {
            let min = (*min)
                .or_else(|| env_range.and_then(|(min, _)| min))
                .unwrap_or(0.0);
            let max = (*max)
                .or_else(|| env_range.and_then(|(_, max)| max))
                .unwrap_or(100.0);
            render_slider(
                ui,
                rect,
                current_val,
                min,
                max,
                *orientation,
                label,
                base_id,
                dark_mode,
                edit_mode,
            )
        }
        WidgetKind::Button {
            press_value,
            release_value,
            label,
            ..
        } => {
            let response = render_button(ui, rect, label, base_id, dark_mode, edit_mode);
            match button_outcome(&response, *press_value, *release_value) {
                ButtonOutcome::Pressed(v) => Some(v),
                ButtonOutcome::Released(v) => v,
                ButtonOutcome::None => None,
            }
        }
        WidgetKind::TextLabel { text, font_size } => {
            let painter = ui.painter();
            render_text_label(painter, rect, text, *font_size, dark_mode);
            None
        }
        WidgetKind::Gauge {
            min,
            max,
            warn_threshold,
            danger_threshold,
            major_ticks,
            unit,
            label,
        } => {
            let painter = ui.painter();
            let min = (*min)
                .or_else(|| env_range.and_then(|(min, _)| min))
                .unwrap_or(0.0);
            let max = (*max)
                .or_else(|| env_range.and_then(|(_, max)| max))
                .unwrap_or(100.0);
            render_gauge(
                painter,
                rect,
                current_val,
                min,
                max,
                *warn_threshold,
                *danger_threshold,
                *major_ticks,
                unit,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::ProgressBar {
            min,
            max,
            orientation,
            fill_color,
            warn_color,
            warn_threshold,
            show_percentage,
            unit,
            label,
        } => {
            let painter = ui.painter();
            render_progress_bar(
                painter,
                rect,
                current_val,
                *min,
                *max,
                *orientation,
                *fill_color,
                *warn_color,
                *warn_threshold,
                *show_percentage,
                unit,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::EnumComboBox { options, label } => {
            let mut selected_value: Option<i64> = None;
            let response = render_enum_combobox(
                ui,
                rect,
                current_val,
                options,
                label,
                base_id,
                dark_mode,
                edit_mode,
                &mut selected_value,
            );
            let _ = response;
            selected_value.map(|v| v as f64)
        }
        WidgetKind::HexDisplay {
            byte_width,
            uppercase,
            show_prefix,
            label,
        } => {
            let painter = ui.painter();
            render_hex_display(
                painter,
                rect,
                current_val,
                *byte_width,
                *uppercase,
                *show_prefix,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::MultiStateLed {
            states,
            default_color,
            label,
        } => {
            let painter = ui.painter();
            render_multi_state_led(
                painter,
                rect,
                current_val,
                states,
                *default_color,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::GroupBox {
            title,
            border_color,
        } => {
            let painter = ui.painter();
            render_group_box(painter, rect, title, *border_color, dark_mode);
            None
        }
        WidgetKind::Checkbox {
            on_value,
            off_value,
            label,
            ..
        } => {
            let response = render_checkbox(
                ui,
                rect,
                current_val,
                *on_value,
                *off_value,
                label,
                base_id,
                dark_mode,
                edit_mode,
            );
            switch_outcome(&response, current_val, *on_value, *off_value)
        }
        WidgetKind::RadioGroup { options, label } => {
            let mut selected_value: Option<i64> = None;
            render_radio_group(
                ui,
                rect,
                current_val,
                options,
                label,
                base_id,
                dark_mode,
                edit_mode,
                &mut selected_value,
            );
            selected_value.map(|v| v as f64)
        }
        WidgetKind::Dial {
            min,
            max,
            unit,
            label,
        } => {
            let min = (*min)
                .or_else(|| env_range.and_then(|(min, _)| min))
                .unwrap_or(0.0);
            let max = (*max)
                .or_else(|| env_range.and_then(|(_, max)| max))
                .unwrap_or(100.0);
            render_dial(
                ui,
                rect,
                current_val,
                min,
                max,
                unit,
                label,
                base_id,
                dark_mode,
                edit_mode,
            )
        }
        WidgetKind::Thermometer {
            min,
            max,
            warn_threshold,
            danger_threshold,
            unit,
            label,
        } => {
            let painter = ui.painter();
            let min = (*min)
                .or_else(|| env_range.and_then(|(min, _)| min))
                .unwrap_or(0.0);
            let max = (*max)
                .or_else(|| env_range.and_then(|(_, max)| max))
                .unwrap_or(100.0);
            render_thermometer(
                painter,
                rect,
                current_val,
                min,
                max,
                *warn_threshold,
                *danger_threshold,
                unit,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::TankLevel {
            min,
            max,
            fill_color,
            show_percentage,
            unit,
            label,
        } => {
            let painter = ui.painter();
            let min = (*min)
                .or_else(|| env_range.and_then(|(min, _)| min))
                .unwrap_or(0.0);
            let max = (*max)
                .or_else(|| env_range.and_then(|(_, max)| max))
                .unwrap_or(100.0);
            render_tank_level(
                painter,
                rect,
                current_val,
                min,
                max,
                *fill_color,
                *show_percentage,
                unit,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::SignalTower {
            warn_threshold,
            danger_threshold,
            label,
        } => {
            let painter = ui.painter();
            render_signal_tower(
                painter,
                rect,
                current_val,
                *warn_threshold,
                *danger_threshold,
                label,
                dark_mode,
            );
            None
        }
        WidgetKind::TextInput { .. } | WidgetKind::TextOutput { .. } => None,
    };
    if edit_mode {
        None
    } else {
        outcome
    }
}

pub fn render_text_widget(
    ui: &mut egui::Ui,
    rect: Rect,
    widget: &PanelWidget,
    current_text: &str,
    dark_mode: bool,
    edit_mode: bool,
) -> Option<String> {
    let rect = rect.shrink(2.0);
    let edit_mode = edit_mode || widget.is_binding_read_only();
    match &widget.kind {
        WidgetKind::TextInput {
            placeholder,
            label,
            send_on_enter,
            max_len,
        } => {
            let mut committed: Option<String> = None;
            let buf_id = ui.id().with(("panel_text_input_buf", widget.id));
            let mut buf = ui
                .data(|d| d.get_temp::<String>(buf_id))
                .unwrap_or_else(|| current_text.to_owned());

            ui.allocate_new_ui(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .id_salt(("panel_text_ui", widget.id)),
                |ui| {
                    ui.vertical(|ui| {
                        if !label.is_empty() {
                            ui.label(
                                egui::RichText::new(label)
                                    .size(11.0)
                                    .color(text_color(dark_mode)),
                            );
                        }
                        let mut te = egui::TextEdit::singleline(&mut buf)
                            .hint_text(placeholder.as_str())
                            .desired_width(ui.available_width());
                        if *max_len > 0 {
                            te = te.char_limit(*max_len);
                        }
                        let resp = ui.add_enabled(!edit_mode, te);
                        if !edit_mode {
                            if resp.has_focus() {
                                ui.data_mut(|d| d.insert_temp(buf_id, buf.clone()));
                            } else if !resp.lost_focus() {
                                buf = current_text.to_owned();
                                ui.data_mut(|d| d.insert_temp(buf_id, buf.clone()));
                            }

                            if *send_on_enter {
                                let enter_pressed = resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if enter_pressed || resp.lost_focus() {
                                    committed = Some(buf.clone());
                                }
                            } else if resp.changed() {
                                committed = Some(buf.clone());
                            }
                        }
                    });
                },
            );
            committed
        }
        WidgetKind::TextOutput {
            prefix,
            suffix,
            label,
            monospace,
        } => {
            let display = format!("{}{}{}", prefix, current_text, suffix);
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.vertical(|ui| {
                    if !label.is_empty() {
                        ui.label(
                            egui::RichText::new(label)
                                .size(11.0)
                                .color(text_color(dark_mode)),
                        );
                    }
                    egui::Frame::new()
                        .fill(body_color(dark_mode, edit_mode))
                        .stroke(egui::Stroke::new(1.0_f32, border_color(dark_mode)))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(6, 4))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            let mut rt = egui::RichText::new(display).color(text_color(dark_mode));
                            if *monospace {
                                rt = rt.monospace();
                            }
                            ui.label(rt);
                        });
                });
            });
            None
        }
        _ => None,
    }
}

pub fn value_for_widget(
    binding: &DataBinding,
    current_val: f64,
    _env_vars: &EnvVarStore,
) -> Option<(DataBinding, f64)> {
    match binding {
        DataBinding::None => None,
        DataBinding::DbcSignal {
            channel,
            message_id,
            signal_name,
        } => Some((
            DataBinding::DbcSignal {
                channel: *channel,
                message_id: *message_id,
                signal_name: signal_name.clone(),
            },
            current_val,
        )),
        DataBinding::EnvVar { name } => {
            Some((DataBinding::EnvVar { name: name.clone() }, current_val))
        }
    }
}

// LED
fn render_led(
    painter: &Painter,
    rect: Rect,
    current_val: f64,
    on_value: f64,
    off_value: f64,
    on_color: [u8; 4],
    off_color: [u8; 4],
    label: &str,
    dark_mode: bool,
) {
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.34;
    let on = (current_val - on_value).abs() < f64::EPSILON
        || (current_val - off_value).abs() >= f64::EPSILON
            && (current_val - on_value).abs() < (current_val - off_value).abs();

    let fill = if on {
        egui::Color32::from_rgba_unmultiplied(on_color[0], on_color[1], on_color[2], on_color[3])
    } else {
        egui::Color32::from_rgba_unmultiplied(
            off_color[0],
            off_color[1],
            off_color[2],
            off_color[3],
        )
    };

    painter.circle_filled(center, radius, egui::Color32::from_black_alpha(40));
    painter.circle_stroke(
        center,
        radius,
        egui::Stroke::new(1.5_f32, border_color(dark_mode)),
    );
    let glow_radius = radius * 0.72;
    painter.circle_filled(center, glow_radius, fill);
    painter.circle_filled(center, glow_radius * 0.55, fill.linear_multiply(1.35));
    let highlight = center + Vec2::new(-radius * 0.28, -radius * 0.28);
    painter.circle_filled(
        highlight,
        radius * 0.14,
        egui::Color32::from_white_alpha(90),
    );

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            text_color(dark_mode),
        );
        let text_pos = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.bottom() - galley.size().y - 1.0,
        );
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
}

// Switch
pub enum SwitchOutcome {
    None,
    Toggled(f64),
}

#[allow(clippy::too_many_arguments)]
fn render_switch(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    on_value: f64,
    off_value: f64,
    label: &str,
    base_id: egui::Id,
    dark_mode: bool,
    edit_mode: bool,
) -> Response {
    let painter = ui.painter();
    let track_h = rect.height() * 0.45;
    let track_w = rect.width() * 0.72;
    let track_rect = Rect::from_center_size(rect.center(), Vec2::new(track_w, track_h));
    let thumb_w = track_h * 1.05;
    let on = (current_val - on_value).abs() < f64::EPSILON
        || (current_val - off_value).abs() >= f64::EPSILON
            && (current_val - on_value).abs() < (current_val - off_value).abs();

    let thumb_x = if on {
        track_rect.right() - thumb_w / 2.0 - track_h * 0.12
    } else {
        track_rect.left() + thumb_w / 2.0 + track_h * 0.12
    };
    let thumb_rect = Rect::from_center_size(
        egui::Pos2::new(thumb_x, track_rect.center().y),
        Vec2::new(thumb_w, track_h * 0.92),
    );

    let track_fill = if on {
        egui::Color32::from_rgb(46, 139, 87)
    } else {
        egui::Color32::from_rgb(110, 115, 125)
    };
    painter.rect_filled(track_rect, track_h / 2.0, track_fill);
    painter.rect_stroke(
        track_rect,
        track_h / 2.0,
        egui::Stroke::new(1.2_f32, border_color(dark_mode)),
        egui::StrokeKind::Middle,
    );

    let thumb_fill = if dark_mode {
        egui::Color32::from_rgb(235, 240, 245)
    } else {
        egui::Color32::from_rgb(30, 35, 45)
    };
    painter.rect_filled(thumb_rect, track_h * 0.52, thumb_fill);
    painter.rect_stroke(
        thumb_rect,
        track_h * 0.52,
        egui::Stroke::new(1.0_f32, border_color(dark_mode)),
        egui::StrokeKind::Middle,
    );

    let sense = if edit_mode {
        Sense::hover()
    } else {
        Sense::click()
    };
    let response = ui.interact(rect, base_id, sense);

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            text_color(dark_mode),
        );
        let text_pos = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.top() - galley.size().y - 4.0,
        );
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }

    response
}

pub fn switch_outcome(
    response: &Response,
    current_val: f64,
    on_value: f64,
    off_value: f64,
) -> Option<f64> {
    if !response.clicked() {
        return None;
    }
    let on = (current_val - on_value).abs() < f64::EPSILON
        || (current_val - off_value).abs() >= f64::EPSILON
            && (current_val - on_value).abs() < (current_val - off_value).abs();
    Some(if on { off_value } else { on_value })
}

// Odometer
fn render_odometer(
    painter: &Painter,
    rect: Rect,
    value: f64,
    digits: u8,
    decimals: u8,
    unit: &str,
    label: &str,
    dark_mode: bool,
) {
    let digits = digits.max(1).min(10);
    let decimals = decimals.min(digits).min(6);
    let cell_w = rect.width() / digits as f32;
    let cell_h = rect.height() * 0.62;
    let base = rect.left_top() + Vec2::new(0.0, rect.height() * 0.18);

    let formatted = format!("{value:.*}", decimals as usize);
    let digits_vec: Vec<u8> = formatted
        .chars()
        .filter(|c| c.is_ascii_digit())
        .map(|c| c.to_digit(10).unwrap() as u8)
        .collect();

    for (i, d) in digits_vec.iter().enumerate().take(digits as usize) {
        let cell_x = base.x + i as f32 * cell_w;
        let cell_rect = Rect::from_min_size(
            egui::Pos2::new(cell_x, base.y),
            Vec2::new(cell_w * 0.92, cell_h),
        );
        let is_decimal = i >= (digits as usize - decimals as usize);
        let cell_bg = if is_decimal {
            if dark_mode {
                egui::Color32::from_rgb(60, 70, 85)
            } else {
                egui::Color32::from_rgb(210, 218, 228)
            }
        } else {
            body_color(dark_mode, false)
        };
        painter.rect_filled(cell_rect, 3.0, cell_bg);
        painter.rect_stroke(
            cell_rect,
            3.0,
            egui::Stroke::new(1.0_f32, border_color(dark_mode)),
            egui::StrokeKind::Middle,
        );
        let digit_text = d.to_string();
        let galley = painter.layout_no_wrap(
            digit_text,
            egui::FontId::proportional(cell_h * 0.72),
            if is_decimal {
                egui::Color32::from_rgb(255, 183, 77)
            } else {
                text_color(dark_mode)
            },
        );
        let text_pos = egui::Pos2::new(
            cell_rect.center().x - galley.size().x / 2.0,
            cell_rect.center().y - galley.size().y / 2.0,
        );
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }

    let meta = if unit.is_empty() {
        label.to_owned()
    } else if label.is_empty() {
        unit.to_owned()
    } else {
        format!("{label}  [{unit}]")
    };
    if !meta.is_empty() {
        let galley = painter.layout_no_wrap(
            meta,
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let text_pos = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            base.y + cell_h + 6.0,
        );
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
}

// Numeric Display
fn render_numeric_display(
    painter: &Painter,
    rect: Rect,
    value: f64,
    decimals: u8,
    unit: &str,
    label: &str,
    dark_mode: bool,
) {
    let cell_rect = rect.shrink(4.0);
    painter.rect_filled(cell_rect, 4.0, body_color(dark_mode, false));
    painter.rect_stroke(
        cell_rect,
        4.0,
        egui::Stroke::new(1.0_f32, border_color(dark_mode)),
        egui::StrokeKind::Middle,
    );
    let formatted = format!("{value:.*}", decimals as usize);
    let text = if unit.is_empty() {
        formatted
    } else {
        format!("{formatted} {unit}")
    };
    let galley = painter.layout_no_wrap(
        text,
        egui::FontId::proportional(rect.height() * 0.55),
        text_color(dark_mode),
    );
    let text_pos = egui::Pos2::new(
        cell_rect.center().x - galley.size().x / 2.0,
        cell_rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let text_pos = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.bottom() - galley.size().y - 1.0,
        );
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
}

// Numeric Input
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn render_numeric_input(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    min: f64,
    max: f64,
    step: f64,
    unit: &str,
    label: &str,
    base_id: egui::Id,
    dark_mode: bool,
    edit_mode: bool,
    send_on_change: bool,
) -> Option<f64> {
    let id = base_id;
    let buf_id = id.with("numeric_input_buf");
    // When Send on change is off, edits are held in a per-widget temporary
    // buffer and committed on Enter, focus loss, or pointer release.
    let mut value = if edit_mode || send_on_change {
        current_val
    } else {
        ui.data(|d| d.get_temp::<f64>(buf_id))
            .unwrap_or(current_val)
    };
    let sense = if edit_mode {
        Sense::hover()
    } else {
        Sense::click()
    };
    let _response = ui.interact(rect, id, sense);
    let dv_rect = rect.shrink(6.0);
    let mut drag = egui::DragValue::new(&mut value)
        .range(min..=max)
        .speed(step);
    if !unit.is_empty() {
        drag = drag.suffix(format!(" {unit}"));
    }
    let drag_response = ui
        .add_enabled_ui(!edit_mode, |ui| ui.put(dv_rect, drag))
        .inner;
    let painter = ui.painter();
    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let text_pos = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.top() - galley.size().y - 4.0,
        );
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
    if edit_mode {
        return None;
    }
    let clamped = value.clamp(min, max);
    if send_on_change {
        ui.data_mut(|d| d.remove::<f64>(buf_id));
        if drag_response.changed() && clamped != current_val {
            return Some(clamped);
        }
        return None;
    }

    if drag_response.changed() || drag_response.dragged() {
        ui.data_mut(|d| d.insert_temp(buf_id, clamped));
    }
    let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
    let commit = (drag_response.has_focus() && enter_pressed)
        || drag_response.lost_focus()
        || drag_response.drag_stopped();
    if commit {
        ui.data_mut(|d| d.remove::<f64>(buf_id));
        if clamped != current_val {
            return Some(clamped);
        }
        return None;
    }
    // Not actively editing anymore (e.g. pointer released outside the widget
    // or focus moved without a lost_focus event): commit the buffered value.
    let active = drag_response.has_focus()
        || drag_response.dragged()
        || drag_response.is_pointer_button_down_on();
    if !active {
        if let Some(buffered) = ui.data(|d| d.get_temp::<f64>(buf_id)) {
            ui.data_mut(|d| d.remove::<f64>(buf_id));
            let buffered = buffered.clamp(min, max);
            if buffered != current_val {
                return Some(buffered);
            }
        }
    }
    None
}

// Slider
#[allow(clippy::too_many_arguments)]
fn render_slider(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    min: f64,
    max: f64,
    orientation: crate::panel::Orientation,
    label: &str,
    base_id: egui::Id,
    dark_mode: bool,
    edit_mode: bool,
) -> Option<f64> {
    let id = base_id;
    let mut value = current_val;
    let sense = if edit_mode {
        Sense::hover()
    } else {
        Sense::click_and_drag()
    };
    let response = ui.interact(rect, id, sense);
    let slider_rect = rect.shrink(8.0);
    match orientation {
        crate::panel::Orientation::Horizontal => {
            let mut slider = egui::Slider::new(&mut value, min..=max);
            slider = slider.text("");
            let sr = ui
                .add_enabled_ui(!edit_mode, |ui| ui.put(slider_rect, slider))
                .inner;
            if !edit_mode && sr.changed() {
                value = value.clamp(min, max);
                return Some(value);
            }
            None
        }
        crate::panel::Orientation::Vertical => {
            let painter = ui.painter();
            let track_w = 10.0_f32;
            let track_h = slider_rect.height();
            let track_rect = Rect::from_min_size(
                egui::Pos2::new(slider_rect.center().x - track_w / 2.0, slider_rect.top()),
                Vec2::new(track_w, track_h),
            );
            let t = if max == min {
                0.0
            } else {
                (value - min) / (max - min)
            };
            let thumb_y = track_rect.bottom() - (t * track_h as f64) as f32;
            let thumb_h = track_h * 0.12;
            let thumb_rect = Rect::from_min_size(
                egui::Pos2::new(track_rect.left(), thumb_y - thumb_h / 2.0),
                Vec2::new(track_w, thumb_h),
            );
            let mut changed = false;
            if !edit_mode && response.dragged() {
                let delta = response.drag_delta().y;
                let range = track_h - thumb_h;
                let new_t = ((thumb_y - track_rect.top()) - delta) / range.max(1.0);
                let new_t = new_t.clamp(0.0, 1.0);
                value = min + (new_t as f64) * (max - min);
                changed = true;
            }
            painter.rect_filled(
                track_rect,
                track_w / 2.0,
                egui::Color32::from_rgb(90, 100, 115),
            );
            painter.rect_filled(thumb_rect, track_w / 2.0, text_color(dark_mode));
            painter.rect_stroke(
                track_rect,
                track_w / 2.0,
                egui::Stroke::new(1.0_f32, border_color(dark_mode)),
                egui::StrokeKind::Middle,
            );
            if !label.is_empty() {
                let galley = painter.layout_no_wrap(
                    label.to_owned(),
                    egui::FontId::proportional(11.0),
                    muted_color(dark_mode),
                );
                let text_pos = egui::Pos2::new(
                    slider_rect.left(),
                    slider_rect.top() - galley.size().y - 4.0,
                );
                painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
            }
            changed.then_some(value)
        }
    }
}

// Button
pub enum ButtonOutcome {
    None,
    Pressed(f64),
    Released(Option<f64>),
}

fn render_button(
    ui: &mut egui::Ui,
    rect: Rect,
    label: &str,
    base_id: egui::Id,
    dark_mode: bool,
    edit_mode: bool,
) -> Response {
    let sense = if edit_mode {
        Sense::hover()
    } else {
        Sense::click_and_drag()
    };
    let response = ui.interact(rect, base_id, sense);
    let is_pressed = response.is_pointer_button_down_on() && !edit_mode;
    let bg = if is_pressed {
        egui::Color32::from_rgb(70, 130, 180)
    } else if response.hovered() {
        egui::Color32::from_rgb(90, 100, 115)
    } else {
        body_color(dark_mode, false)
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, bg);
    painter.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.2_f32, border_color(dark_mode)),
        egui::StrokeKind::Middle,
    );
    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(rect.height() * 0.45),
            text_color(dark_mode),
        );
        let text_pos = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        );
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
    response
}

pub fn button_outcome(
    response: &Response,
    press_value: f64,
    release_value: Option<f64>,
) -> ButtonOutcome {
    if response.is_pointer_button_down_on() {
        ButtonOutcome::Pressed(press_value)
    } else if response.clicked() {
        ButtonOutcome::Released(release_value)
    } else {
        ButtonOutcome::None
    }
}

// Text Label
fn draw_arc(
    painter: &Painter,
    center: egui::Pos2,
    radius: f32,
    start: f32,
    sweep: f32,
    stroke: egui::Stroke,
) {
    let steps = (sweep.abs() * 60.0).max(4.0) as usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = start + sweep * (i as f32 / steps as f32);
        pts.push(center + Vec2::new(a.cos() * radius, a.sin() * radius));
    }
    painter.add(egui::Shape::line(pts, stroke));
}

fn render_text_label(painter: &Painter, rect: Rect, text: &str, font_size: f32, dark_mode: bool) {
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(font_size),
        text_color(dark_mode),
    );
    let text_pos = egui::Pos2::new(
        rect.center().x - galley.size().x / 2.0,
        rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
}

// ---------------------------------------------------------------------------
// Gauge
// ---------------------------------------------------------------------------

fn render_gauge(
    painter: &Painter,
    rect: Rect,
    current_val: f64,
    min: f64,
    max: f64,
    warn_threshold: Option<f64>,
    danger_threshold: Option<f64>,
    major_ticks: u8,
    unit: &str,
    label: &str,
    dark_mode: bool,
) {
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.38;
    let start_angle = -210.0_f32.to_radians();
    let end_angle = 30.0_f32.to_radians();
    let span = end_angle - start_angle;

    draw_arc(
        painter,
        center,
        radius,
        start_angle,
        span,
        egui::Stroke::new(6.0_f32, egui::Color32::from_gray(60)),
    );

    if let Some(wt) = warn_threshold {
        let t0 = ((wt - min) / (max - min)).clamp(0.0, 1.0) as f32;
        let t1 = danger_threshold
            .map(|dt| ((dt - min) / (max - min)).clamp(0.0, 1.0) as f32)
            .unwrap_or(1.0);
        if t1 > t0 {
            draw_arc(
                painter,
                center,
                radius,
                start_angle + t0 * span,
                (t1 - t0) * span,
                egui::Stroke::new(6.0_f32, egui::Color32::from_rgb(255, 183, 77)),
            );
        }
    }
    if let Some(dt) = danger_threshold {
        let t0 = ((dt - min) / (max - min)).clamp(0.0, 1.0) as f32;
        if t0 < 1.0 {
            draw_arc(
                painter,
                center,
                radius,
                start_angle + t0 * span,
                (1.0 - t0) * span,
                egui::Stroke::new(6.0_f32, egui::Color32::from_rgb(220, 60, 60)),
            );
        }
    }

    let ticks = major_ticks.max(1) as usize;
    for i in 0..=ticks {
        let t = i as f32 / ticks as f32;
        let angle = start_angle + t * span;
        let outer = center + Vec2::new(angle.cos() * radius, angle.sin() * radius);
        let inner = center + Vec2::new(angle.cos() * (radius - 8.0), angle.sin() * (radius - 8.0));
        painter.line_segment(
            [inner, outer],
            egui::Stroke::new(1.5_f32, text_color(dark_mode)),
        );
        let val = min + t as f64 * (max - min);
        let galley = painter.layout_no_wrap(
            format!("{:.0}", val),
            egui::FontId::proportional(9.0),
            text_color(dark_mode),
        );
        let tp = egui::Pos2::new(
            inner.x - galley.size().x / 2.0,
            inner.y - galley.size().y / 2.0,
        );
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }

    let clamped = current_val.clamp(min, max);
    let t = ((clamped - min) / (max - min)) as f32;
    let needle_angle = start_angle + t * span;
    let needle_tip = center
        + Vec2::new(
            needle_angle.cos() * (radius - 4.0),
            needle_angle.sin() * (radius - 4.0),
        );
    painter.line_segment(
        [center, needle_tip],
        egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(220, 60, 60)),
    );
    painter.circle_filled(center, 4.0, egui::Color32::from_gray(200));

    let readout = format!("{:.1} {}", clamped, unit);
    let galley = painter.layout_no_wrap(
        readout,
        egui::FontId::proportional(12.0),
        text_color(dark_mode),
    );
    let tp = egui::Pos2::new(
        center.x - galley.size().x / 2.0,
        rect.bottom() - galley.size().y - 16.0,
    );
    painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let tp = egui::Pos2::new(
            center.x - galley.size().x / 2.0,
            rect.bottom() - galley.size().y - 2.0,
        );
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }
}

// ---------------------------------------------------------------------------
// ProgressBar
// ---------------------------------------------------------------------------

fn render_progress_bar(
    painter: &Painter,
    rect: Rect,
    current_val: f64,
    min: f64,
    max: f64,
    orientation: crate::panel::Orientation,
    fill_color: [u8; 4],
    warn_color: Option<[u8; 4]>,
    warn_threshold: Option<f64>,
    show_percentage: bool,
    unit: &str,
    label: &str,
    dark_mode: bool,
) {
    let t = ((current_val - min) / (max - min)).clamp(0.0, 1.0) as f32;
    let fill = if warn_threshold.map(|wt| current_val >= wt).unwrap_or(false) {
        warn_color.unwrap_or(fill_color)
    } else {
        fill_color
    };
    let fill = egui::Color32::from_rgba_unmultiplied(fill[0], fill[1], fill[2], fill[3]);

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let tp = egui::Pos2::new(rect.left(), rect.top() - galley.size().y - 2.0);
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }

    match orientation {
        crate::panel::Orientation::Horizontal => {
            let bar_rect = rect.shrink2(Vec2::new(0.0, 2.0));
            painter.rect_filled(bar_rect, 4.0, egui::Color32::from_gray(40));
            let fill_rect = Rect::from_min_size(
                bar_rect.left_top(),
                Vec2::new(bar_rect.width() * t, bar_rect.height()),
            );
            painter.rect_filled(fill_rect, 4.0, fill);
            painter.rect_stroke(
                bar_rect,
                4.0,
                egui::Stroke::new(1.0_f32, border_color(dark_mode)),
                egui::StrokeKind::Middle,
            );
            let overlay = if show_percentage {
                format!("{:.0}%", t * 100.0)
            } else {
                format!("{:.1} {}", current_val, unit)
            };
            let galley = painter.layout_no_wrap(
                overlay,
                egui::FontId::proportional(11.0),
                text_color(dark_mode),
            );
            let tp = egui::Pos2::new(
                bar_rect.center().x - galley.size().x / 2.0,
                bar_rect.center().y - galley.size().y / 2.0,
            );
            painter.galley(tp, galley, egui::Color32::TRANSPARENT);
        }
        crate::panel::Orientation::Vertical => {
            let bar_rect = rect.shrink2(Vec2::new(2.0, 0.0));
            painter.rect_filled(bar_rect, 4.0, egui::Color32::from_gray(40));
            let fill_h = bar_rect.height() * t;
            let fill_rect = Rect::from_min_size(
                egui::Pos2::new(bar_rect.left(), bar_rect.bottom() - fill_h),
                Vec2::new(bar_rect.width(), fill_h),
            );
            painter.rect_filled(fill_rect, 4.0, fill);
            painter.rect_stroke(
                bar_rect,
                4.0,
                egui::Stroke::new(1.0_f32, border_color(dark_mode)),
                egui::StrokeKind::Middle,
            );
            let overlay = if show_percentage {
                format!("{:.0}%", t * 100.0)
            } else {
                format!("{:.1} {}", current_val, unit)
            };
            let galley = painter.layout_no_wrap(
                overlay,
                egui::FontId::proportional(11.0),
                text_color(dark_mode),
            );
            let tp = egui::Pos2::new(
                bar_rect.center().x - galley.size().x / 2.0,
                bar_rect.center().y - galley.size().y / 2.0,
            );
            painter.galley(tp, galley, egui::Color32::TRANSPARENT);
        }
    }
}

// ---------------------------------------------------------------------------
// EnumComboBox
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_enum_combobox(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    options: &[crate::panel::EnumOption],
    label: &str,
    base_id: egui::Id,
    dark_mode: bool,
    edit_mode: bool,
    selected_value: &mut Option<i64>,
) -> Response {
    let painter = ui.painter();
    let rounded = current_val.round() as i64;
    let display = options
        .iter()
        .find(|o| o.value == rounded)
        .map(|o| o.label.clone())
        .unwrap_or_else(|| format!("Unknown ({})", rounded));

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let tp = egui::Pos2::new(rect.left(), rect.top() - galley.size().y - 2.0);
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }

    let id = base_id;
    if edit_mode {
        painter.rect_filled(rect, 4.0, body_color(dark_mode, true));
        painter.rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(1.0_f32, border_color(dark_mode)),
            egui::StrokeKind::Middle,
        );
        let galley = painter.layout_no_wrap(
            display,
            egui::FontId::proportional(12.0),
            text_color(dark_mode),
        );
        let tp = egui::Pos2::new(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0);
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
        ui.interact(rect, id, Sense::hover())
    } else {
        // Run mode: use egui ComboBox for real interaction.
        painter.rect_filled(rect, 4.0, body_color(dark_mode, false));
        painter.rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(1.0_f32, border_color(dark_mode)),
            egui::StrokeKind::Middle,
        );
        let galley = painter.layout_no_wrap(
            display,
            egui::FontId::proportional(12.0),
            text_color(dark_mode),
        );
        let tp = egui::Pos2::new(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0);
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);

        let mut response = ui.interact(rect, id, Sense::click());
        // Render an invisible ComboBox on top to capture selection.
        let combo_resp = egui::ComboBox::from_id_salt(id)
            .selected_text("")
            .show_ui(ui, |ui| {
                for opt in options {
                    let selected = opt.value == rounded;
                    if ui.selectable_label(selected, &opt.label).clicked() {
                        *selected_value = Some(opt.value);
                    }
                }
            });
        response = response.union(combo_resp.response);
        response
    }
}

// ---------------------------------------------------------------------------
// HexDisplay
// ---------------------------------------------------------------------------

fn render_hex_display(
    painter: &Painter,
    rect: Rect,
    current_val: f64,
    byte_width: u8,
    uppercase: bool,
    show_prefix: bool,
    label: &str,
    dark_mode: bool,
) {
    let raw = current_val.round() as u64;
    let nibbles = byte_width.max(1) as usize * 2;
    let formatted = if uppercase {
        format!("{:0X}", raw)
    } else {
        format!("{:0x}", raw)
    };
    let padded = format!("{:0>width$}", formatted, width = nibbles);
    let text = if show_prefix {
        format!("0x{}", padded)
    } else {
        padded
    };

    painter.rect_filled(rect.shrink(2.0), 4.0, body_color(dark_mode, false));
    painter.rect_stroke(
        rect.shrink(2.0),
        4.0,
        egui::Stroke::new(1.0_f32, border_color(dark_mode)),
        egui::StrokeKind::Middle,
    );
    let galley = painter.layout_no_wrap(
        text,
        egui::FontId::monospace(rect.height() * 0.5),
        text_color(dark_mode),
    );
    let tp = egui::Pos2::new(
        rect.center().x - galley.size().x / 2.0,
        rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(tp, galley, egui::Color32::TRANSPARENT);

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let tp = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.bottom() - galley.size().y - 2.0,
        );
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }
}

// ---------------------------------------------------------------------------
// MultiStateLed
// ---------------------------------------------------------------------------

fn render_multi_state_led(
    painter: &Painter,
    rect: Rect,
    current_val: f64,
    states: &[crate::panel::LedStateRule],
    default_color: [u8; 4],
    label: &str,
    dark_mode: bool,
) {
    let rounded = current_val.round() as i64;
    let state = states.iter().find(|s| s.value == rounded);
    let color = state.map(|s| s.color).unwrap_or(default_color);
    let state_label = state.map(|s| s.label.clone()).unwrap_or_default();

    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.34;
    painter.circle_filled(center, radius, egui::Color32::from_black_alpha(40));
    painter.circle_stroke(
        center,
        radius,
        egui::Stroke::new(1.5_f32, border_color(dark_mode)),
    );
    let fill = egui::Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
    painter.circle_filled(center, radius * 0.72, fill);
    painter.circle_filled(center, radius * 0.55 * 0.72, fill.linear_multiply(1.35));
    let highlight = center + Vec2::new(-radius * 0.28, -radius * 0.28);
    painter.circle_filled(
        highlight,
        radius * 0.14,
        egui::Color32::from_white_alpha(90),
    );

    let meta = if state_label.is_empty() {
        label.to_owned()
    } else if label.is_empty() {
        state_label
    } else {
        format!("{} — {}", label, state_label)
    };
    if !meta.is_empty() {
        let galley = painter.layout_no_wrap(
            meta,
            egui::FontId::proportional(11.0),
            text_color(dark_mode),
        );
        let tp = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.bottom() - galley.size().y - 2.0,
        );
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }
}

// ---------------------------------------------------------------------------
// GroupBox
// ---------------------------------------------------------------------------

fn render_group_box(
    painter: &Painter,
    rect: Rect,
    title: &str,
    border_color_arr: [u8; 4],
    dark_mode: bool,
) {
    let bc = egui::Color32::from_rgba_unmultiplied(
        border_color_arr[0],
        border_color_arr[1],
        border_color_arr[2],
        border_color_arr[3],
    );
    let fill = body_color(dark_mode, false);
    painter.rect_filled(rect, 6.0, fill.linear_multiply(0.3));
    painter.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.5_f32, bc),
        egui::StrokeKind::Middle,
    );

    if !title.is_empty() {
        let galley = painter.layout_no_wrap(
            title.to_owned(),
            egui::FontId::proportional(12.0),
            text_color(dark_mode),
        );
        let pill = Rect::from_min_size(
            egui::Pos2::new(rect.left() + 8.0, rect.top() - galley.size().y / 2.0),
            Vec2::new(galley.size().x + 8.0, galley.size().y + 2.0),
        );
        painter.rect_filled(pill, 3.0, body_color(dark_mode, false));
        let tp = egui::Pos2::new(pill.left() + 4.0, pill.top() + 1.0);
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }
}

// ---------------------------------------------------------------------------
// Checkbox
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_checkbox(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    on_value: f64,
    off_value: f64,
    label: &str,
    base_id: egui::Id,
    dark_mode: bool,
    edit_mode: bool,
) -> Response {
    let painter = ui.painter();
    let box_side = rect.height().clamp(12.0, 24.0);
    let box_rect = Rect::from_min_size(
        egui::Pos2::new(rect.left(), rect.center().y - box_side / 2.0),
        Vec2::new(box_side, box_side),
    );
    let on = (current_val - on_value).abs() < f64::EPSILON
        || (current_val - off_value).abs() >= f64::EPSILON
            && (current_val - on_value).abs() < (current_val - off_value).abs();

    painter.rect_filled(box_rect, 4.0, body_color(dark_mode, edit_mode));
    painter.rect_stroke(
        box_rect,
        4.0,
        egui::Stroke::new(1.5_f32, border_color(dark_mode)),
        egui::StrokeKind::Middle,
    );
    if on {
        painter.rect_filled(box_rect, 4.0, egui::Color32::from_rgb(0, 122, 255));
        let c = box_rect.center();
        let a = c + Vec2::new(-box_side * 0.24, box_side * 0.02);
        let b = c + Vec2::new(-box_side * 0.06, box_side * 0.20);
        let d = c + Vec2::new(box_side * 0.26, -box_side * 0.20);
        painter.line_segment([a, b], egui::Stroke::new(2.5_f32, egui::Color32::WHITE));
        painter.line_segment([b, d], egui::Stroke::new(2.5_f32, egui::Color32::WHITE));
    }

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(12.0),
            text_color(dark_mode),
        );
        let tp = egui::Pos2::new(
            box_rect.right() + 8.0,
            rect.center().y - galley.size().y / 2.0,
        );
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }

    let sense = if edit_mode {
        Sense::hover()
    } else {
        Sense::click()
    };
    ui.interact(rect, base_id, sense)
}

// ---------------------------------------------------------------------------
// RadioGroup
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_radio_group(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    options: &[crate::panel::EnumOption],
    label: &str,
    base_id: egui::Id,
    dark_mode: bool,
    edit_mode: bool,
    selected_value: &mut Option<i64>,
) {
    let painter = ui.painter();
    let rounded = current_val.round() as i64;

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let tp = egui::Pos2::new(rect.left(), rect.top() - galley.size().y - 2.0);
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }

    let count = options.len().max(1);
    let row_h = (rect.height() / count as f32).clamp(14.0, 24.0);
    for (i, opt) in options.iter().enumerate() {
        let row_rect = Rect::from_min_size(
            egui::Pos2::new(rect.left(), rect.top() + i as f32 * row_h),
            Vec2::new(rect.width(), row_h),
        );
        let selected = opt.value == rounded;
        let center = egui::Pos2::new(row_rect.left() + row_h * 0.35, row_rect.center().y);
        let radius = row_h * 0.32;
        painter.circle_filled(center, radius, body_color(dark_mode, edit_mode));
        painter.circle_stroke(
            center,
            radius,
            egui::Stroke::new(1.5_f32, border_color(dark_mode)),
        );
        if selected {
            painter.circle_filled(center, radius * 0.5, egui::Color32::from_rgb(0, 122, 255));
        }
        let galley = painter.layout_no_wrap(
            opt.label.clone(),
            egui::FontId::proportional(12.0),
            text_color(dark_mode),
        );
        let tp = egui::Pos2::new(
            center.x + radius + 6.0,
            row_rect.center().y - galley.size().y / 2.0,
        );
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);

        if edit_mode {
            continue;
        }
        let resp = ui.interact(row_rect, base_id.with(i), Sense::click());
        if resp.clicked() {
            *selected_value = Some(opt.value);
        }
    }
}

// ---------------------------------------------------------------------------
// Dial (rotary knob)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_dial(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    min: f64,
    max: f64,
    unit: &str,
    label: &str,
    base_id: egui::Id,
    dark_mode: bool,
    edit_mode: bool,
) -> Option<f64> {
    let mut value = current_val;
    let sense = if edit_mode {
        Sense::hover()
    } else {
        Sense::click_and_drag()
    };
    let response = ui.interact(rect, base_id, sense);
    let clamped = current_val.clamp(min, max);
    let t = if max == min {
        0.0
    } else {
        (clamped - min) / (max - min)
    };

    let mut changed = false;
    if !edit_mode && response.dragged() {
        // Vertical drag: the knob's full height sweeps the whole range.
        let delta = response.drag_delta().y;
        let new_t = ((t as f32) - delta / rect.height().max(40.0)).clamp(0.0, 1.0);
        value = min + new_t as f64 * (max - min);
        changed = true;
    }

    let painter = ui.painter();
    let center = rect.center() - Vec2::new(0.0, rect.height() * 0.08);
    let radius = rect.width().min(rect.height()) * 0.36;

    // Knob body.
    painter.circle_filled(center, radius, body_color(dark_mode, edit_mode));
    painter.circle_stroke(
        center,
        radius,
        egui::Stroke::new(1.5_f32, border_color(dark_mode)),
    );

    // Tick arc: 135° (lower-left) over the top to -135° (lower-right).
    for i in 0..=10 {
        let angle = (135.0 - i as f32 * 27.0).to_radians();
        let outer = center + Vec2::new(angle.cos() * (radius + 5.0), angle.sin() * (radius + 5.0));
        let inner = center + Vec2::new(angle.cos() * (radius + 1.0), angle.sin() * (radius + 1.0));
        painter.line_segment(
            [inner, outer],
            egui::Stroke::new(1.2_f32, muted_color(dark_mode)),
        );
    }

    // Pointer needle.
    let needle_angle = (135.0 - (t as f32) * 270.0).to_radians();
    let tip = center
        + Vec2::new(
            needle_angle.cos() * radius * 0.85,
            needle_angle.sin() * radius * 0.85,
        );
    painter.line_segment(
        [center, tip],
        egui::Stroke::new(3.0_f32, egui::Color32::from_rgb(220, 60, 60)),
    );
    painter.circle_filled(center, radius * 0.15, egui::Color32::from_gray(200));

    let readout = if unit.is_empty() {
        format!("{clamped:.1}")
    } else {
        format!("{clamped:.1} {unit}")
    };
    let galley = painter.layout_no_wrap(
        readout,
        egui::FontId::proportional(12.0),
        text_color(dark_mode),
    );
    let tp = egui::Pos2::new(
        rect.center().x - galley.size().x / 2.0,
        rect.bottom() - galley.size().y - 14.0,
    );
    painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let tp = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.bottom() - galley.size().y - 1.0,
        );
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }

    changed.then(|| value.clamp(min, max))
}

// ---------------------------------------------------------------------------
// Thermometer
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_thermometer(
    painter: &Painter,
    rect: Rect,
    current_val: f64,
    min: f64,
    max: f64,
    warn_threshold: Option<f64>,
    danger_threshold: Option<f64>,
    unit: &str,
    label: &str,
    dark_mode: bool,
) {
    let clamped = current_val.clamp(min, max);
    let t = if max == min {
        0.0
    } else {
        (clamped - min) / (max - min)
    };

    // Reserve space for the readout and label at the bottom.
    let readout = if unit.is_empty() {
        format!("{clamped:.1}")
    } else {
        format!("{clamped:.1} {unit}")
    };
    let readout_galley = painter.layout_no_wrap(
        readout,
        egui::FontId::proportional(12.0),
        text_color(dark_mode),
    );
    let label_galley = if label.is_empty() {
        None
    } else {
        Some(painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        ))
    };
    let bottom_h =
        readout_galley.size().y + label_galley.as_ref().map_or(0.0, |g| g.size().y + 2.0);
    let usable = Rect::from_min_max(
        rect.left_top(),
        egui::Pos2::new(rect.right(), rect.bottom() - bottom_h - 2.0),
    );

    let bulb_r = usable.width().min(usable.height()) * 0.22;
    let tube_w = bulb_r * 1.1;
    let tube_top = usable.top() + 4.0;
    let bulb_center = egui::Pos2::new(usable.center().x, usable.bottom() - bulb_r - 2.0);
    let tube_rect = Rect::from_min_size(
        egui::Pos2::new(usable.center().x - tube_w / 2.0, tube_top),
        Vec2::new(tube_w, bulb_center.y - tube_top),
    );

    let fluid_color = if danger_threshold.map(|dt| clamped >= dt).unwrap_or(false) {
        egui::Color32::from_rgb(220, 60, 60)
    } else if warn_threshold.map(|wt| clamped >= wt).unwrap_or(false) {
        egui::Color32::from_rgb(255, 183, 77)
    } else {
        egui::Color32::from_rgb(46, 139, 87)
    };

    // Glass envelope.
    painter.rect_filled(tube_rect, tube_w / 2.0, egui::Color32::from_gray(40));
    painter.circle_filled(bulb_center, bulb_r, egui::Color32::from_gray(40));
    // Fluid column + bulb.
    let fill_top_y = tube_rect.bottom() - (t as f32) * tube_rect.height();
    let fill_rect = Rect::from_min_size(
        egui::Pos2::new(tube_rect.left(), fill_top_y),
        Vec2::new(tube_w, (tube_rect.bottom() - fill_top_y).max(0.0)),
    );
    painter.rect_filled(fill_rect, tube_w / 2.0, fluid_color);
    painter.circle_filled(bulb_center, bulb_r * 0.85, fluid_color);
    painter.circle_stroke(
        bulb_center,
        bulb_r,
        egui::Stroke::new(1.5_f32, border_color(dark_mode)),
    );
    painter.rect_stroke(
        tube_rect,
        tube_w / 2.0,
        egui::Stroke::new(1.5_f32, border_color(dark_mode)),
        egui::StrokeKind::Middle,
    );
    // Glass highlight.
    painter.rect_filled(
        Rect::from_min_size(
            egui::Pos2::new(tube_rect.left() + tube_w * 0.15, tube_top + 3.0),
            Vec2::new(tube_w * 0.2, (tube_rect.height() - 6.0).max(0.0)),
        ),
        2.0,
        egui::Color32::from_white_alpha(30),
    );

    let tp = egui::Pos2::new(
        rect.center().x - readout_galley.size().x / 2.0,
        rect.bottom() - bottom_h,
    );
    painter.galley(tp, readout_galley, egui::Color32::TRANSPARENT);
    if let Some(galley) = label_galley {
        let tp = egui::Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.bottom() - galley.size().y - 1.0,
        );
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }
}

// ---------------------------------------------------------------------------
// TankLevel
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_tank_level(
    painter: &Painter,
    rect: Rect,
    current_val: f64,
    min: f64,
    max: f64,
    fill_color: [u8; 4],
    show_percentage: bool,
    unit: &str,
    label: &str,
    dark_mode: bool,
) {
    let t = if max == min {
        0.0
    } else {
        ((current_val - min) / (max - min)).clamp(0.0, 1.0)
    };
    let fill = egui::Color32::from_rgba_unmultiplied(
        fill_color[0],
        fill_color[1],
        fill_color[2],
        fill_color[3],
    );

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let tp = egui::Pos2::new(rect.left(), rect.top() - galley.size().y - 2.0);
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }

    let body_rect = rect.shrink(4.0);
    painter.rect_filled(body_rect, 8.0, egui::Color32::from_gray(40));
    painter.rect_stroke(
        body_rect,
        8.0,
        egui::Stroke::new(1.5_f32, border_color(dark_mode)),
        egui::StrokeKind::Middle,
    );

    let fill_h = body_rect.height() * t as f32;
    let fluid = Rect::from_min_size(
        egui::Pos2::new(body_rect.left(), body_rect.bottom() - fill_h),
        Vec2::new(body_rect.width(), fill_h),
    );
    if fill_h > 0.0 {
        painter.rect_filled(fluid, 7.0, fill);
        if fill_h > 2.0 {
            painter.line_segment(
                [fluid.left_top(), fluid.right_top()],
                egui::Stroke::new(1.5_f32, fill.linear_multiply(1.4)),
            );
        }
    }

    // Quarter-level markers on the right wall.
    for i in 1..4 {
        let y = body_rect.top() + body_rect.height() * i as f32 / 4.0;
        painter.line_segment(
            [
                egui::Pos2::new(body_rect.right() - 10.0, y),
                egui::Pos2::new(body_rect.right() - 2.0, y),
            ],
            egui::Stroke::new(1.2_f32, text_color(dark_mode)),
        );
    }

    let overlay = if show_percentage {
        format!("{:.0}%", t * 100.0)
    } else if unit.is_empty() {
        format!("{current_val:.1}")
    } else {
        format!("{current_val:.1} {unit}")
    };
    let galley = painter.layout_no_wrap(
        overlay,
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
    let tp = egui::Pos2::new(
        body_rect.center().x - galley.size().x / 2.0,
        body_rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(tp, galley, egui::Color32::TRANSPARENT);
}

// ---------------------------------------------------------------------------
// SignalTower (Andon stack light)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_signal_tower(
    painter: &Painter,
    rect: Rect,
    current_val: f64,
    warn_threshold: Option<f64>,
    danger_threshold: Option<f64>,
    label: &str,
    dark_mode: bool,
) {
    let red_on = danger_threshold
        .map(|dt| current_val >= dt)
        .unwrap_or(false);
    let amber_on = !red_on && warn_threshold.map(|wt| current_val >= wt).unwrap_or(false);
    let green_on = !red_on && !amber_on;

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(11.0),
            muted_color(dark_mode),
        );
        let tp = egui::Pos2::new(rect.left(), rect.top() - galley.size().y - 2.0);
        painter.galley(tp, galley, egui::Color32::TRANSPARENT);
    }

    let body = rect.shrink(4.0);
    let gap = 2.0;
    let row_h = (body.height() - 2.0 * gap) / 3.0;
    let lamps = [
        (egui::Color32::from_rgb(220, 60, 60), red_on),
        (egui::Color32::from_rgb(255, 183, 77), amber_on),
        (egui::Color32::from_rgb(46, 139, 87), green_on),
    ];
    for (i, (color, lit)) in lamps.iter().enumerate() {
        let y = body.top() + i as f32 * (row_h + gap);
        let lamp_rect = Rect::from_min_size(
            egui::Pos2::new(body.left(), y),
            Vec2::new(body.width(), row_h),
        );
        let fill = if *lit {
            *color
        } else {
            color.linear_multiply(0.18)
        };
        painter.rect_filled(lamp_rect, row_h * 0.45, fill);
        painter.rect_stroke(
            lamp_rect,
            row_h * 0.45,
            egui::Stroke::new(1.2_f32, border_color(dark_mode)),
            egui::StrokeKind::Middle,
        );
        if *lit {
            let hl = lamp_rect.center() + Vec2::new(0.0, -row_h * 0.18);
            painter.circle_filled(hl, row_h * 0.16, egui::Color32::from_white_alpha(90));
        }
    }
}
