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
    dark_mode: bool,
    edit_mode: bool,
) -> Response {
    let rect = rect.shrink(2.0);
    match &widget.kind {
        WidgetKind::Led {
            on_value,
            off_value,
            on_color,
            off_color,
            label,
        } => {
            let painter = ui.painter();
            render_led(painter, rect, current_val, *on_value, *off_value, *on_color, *off_color, label, dark_mode);
            ui.interact(rect, ui.id().with("panel_led"), Sense::hover())
        }
        WidgetKind::Switch {
            on_value,
            off_value,
            label,
            ..
        } => render_switch(ui, rect, current_val, *on_value, *off_value, label, dark_mode, edit_mode),
        WidgetKind::Odometer {
            digits,
            decimals,
            unit,
            label,
        } => {
            let painter = ui.painter();
            render_odometer(painter, rect, current_val, *digits, *decimals, unit, label, dark_mode);
            ui.interact(rect, ui.id().with("panel_odometer"), Sense::hover())
        }
        WidgetKind::NumericDisplay {
            decimals,
            unit,
            label,
        } => {
            let painter = ui.painter();
            render_numeric_display(painter, rect, current_val, *decimals, unit, label, dark_mode);
            ui.interact(rect, ui.id().with("panel_numeric_display"), Sense::hover())
        }
        WidgetKind::NumericInput {
            min,
            max,
            step,
            unit,
            label,
            ..
        } => render_numeric_input(ui, rect, current_val, *min, *max, *step, unit, label, dark_mode, edit_mode),
        WidgetKind::Slider {
            min,
            max,
            orientation,
            label,
        } => render_slider(ui, rect, current_val, *min, *max, *orientation, label, dark_mode, edit_mode),
        WidgetKind::Button { label, .. } => render_button(ui, rect, label, dark_mode, edit_mode),
        WidgetKind::TextLabel { text, font_size } => {
            let painter = ui.painter();
            render_text_label(painter, rect, text, *font_size, dark_mode);
            ui.interact(rect, ui.id().with("panel_text_label"), Sense::hover())
        }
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
        DataBinding::EnvVar { name } => Some((
            DataBinding::EnvVar { name: name.clone() },
            current_val,
        )),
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
        egui::Color32::from_rgba_unmultiplied(off_color[0], off_color[1], off_color[2], off_color[3])
    };

    painter.circle_filled(center, radius, egui::Color32::from_black_alpha(40));
    painter.circle_stroke(center, radius, egui::Stroke::new(1.5_f32, border_color(dark_mode)));
    let glow_radius = radius * 0.72;
    painter.circle_filled(center, glow_radius, fill);
    painter.circle_filled(center, glow_radius * 0.55, fill.linear_multiply(1.35));
    let highlight = center + Vec2::new(-radius * 0.28, -radius * 0.28);
    painter.circle_filled(highlight, radius * 0.14, egui::Color32::from_white_alpha(90));

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(11.0), text_color(dark_mode));
        let text_pos = egui::Pos2::new(rect.center().x - galley.size().x / 2.0, rect.bottom() - galley.size().y - 1.0);
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
}

// Switch
pub enum SwitchOutcome { None, Toggled(f64) }

fn render_switch(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    on_value: f64,
    off_value: f64,
    label: &str,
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
    painter.rect_stroke(track_rect, track_h / 2.0, egui::Stroke::new(1.2_f32, border_color(dark_mode)), egui::StrokeKind::Middle);

    let thumb_fill = if dark_mode {
        egui::Color32::from_rgb(235, 240, 245)
    } else {
        egui::Color32::from_rgb(30, 35, 45)
    };
    painter.rect_filled(thumb_rect, track_h * 0.52, thumb_fill);
    painter.rect_stroke(thumb_rect, track_h * 0.52, egui::Stroke::new(1.0_f32, border_color(dark_mode)), egui::StrokeKind::Middle);

    let sense = if edit_mode { Sense::hover() } else { Sense::click() };
    let response = ui.interact(rect, ui.id().with("panel_switch"), sense);

    if !label.is_empty() {
        let galley = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(11.0), text_color(dark_mode));
        let text_pos = egui::Pos2::new(rect.center().x - galley.size().x / 2.0, rect.top() - galley.size().y - 4.0);
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }

    response
}

pub fn switch_outcome(response: &Response, current_val: f64, on_value: f64, off_value: f64) -> Option<f64> {
    if !response.clicked() { return None; }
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
    let digits_vec: Vec<u8> = formatted.chars().filter(|c| c.is_ascii_digit()).map(|c| c.to_digit(10).unwrap() as u8).collect();

    for (i, d) in digits_vec.iter().enumerate().take(digits as usize) {
        let cell_x = base.x + i as f32 * cell_w;
        let cell_rect = Rect::from_min_size(egui::Pos2::new(cell_x, base.y), Vec2::new(cell_w * 0.92, cell_h));
        let is_decimal = i >= (digits as usize - decimals as usize);
        let cell_bg = if is_decimal {
            if dark_mode { egui::Color32::from_rgb(60, 70, 85) } else { egui::Color32::from_rgb(210, 218, 228) }
        } else {
            body_color(dark_mode, false)
        };
        painter.rect_filled(cell_rect, 3.0, cell_bg);
        painter.rect_stroke(cell_rect, 3.0, egui::Stroke::new(1.0_f32, border_color(dark_mode)), egui::StrokeKind::Middle);
        let digit_text = d.to_string();
        let galley = painter.layout_no_wrap(digit_text, egui::FontId::proportional(cell_h * 0.72), if is_decimal { egui::Color32::from_rgb(255, 183, 77) } else { text_color(dark_mode) });
        let text_pos = egui::Pos2::new(cell_rect.center().x - galley.size().x / 2.0, cell_rect.center().y - galley.size().y / 2.0);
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
        let galley = painter.layout_no_wrap(meta, egui::FontId::proportional(11.0), muted_color(dark_mode));
        let text_pos = egui::Pos2::new(rect.center().x - galley.size().x / 2.0, base.y + cell_h + 6.0);
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
}

// Numeric Display
fn render_numeric_display(painter: &Painter, rect: Rect, value: f64, decimals: u8, unit: &str, label: &str, dark_mode: bool) {
    let cell_rect = rect.shrink(4.0);
    painter.rect_filled(cell_rect, 4.0, body_color(dark_mode, false));
    painter.rect_stroke(cell_rect, 4.0, egui::Stroke::new(1.0_f32, border_color(dark_mode)), egui::StrokeKind::Middle);
    let formatted = format!("{value:.*}", decimals as usize);
    let text = if unit.is_empty() { formatted } else { format!("{formatted} {unit}") };
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(rect.height() * 0.55), text_color(dark_mode));
    let text_pos = egui::Pos2::new(cell_rect.center().x - galley.size().x / 2.0, cell_rect.center().y - galley.size().y / 2.0);
    painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    if !label.is_empty() {
        let galley = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(11.0), muted_color(dark_mode));
        let text_pos = egui::Pos2::new(rect.center().x - galley.size().x / 2.0, rect.bottom() - galley.size().y - 1.0);
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
}

// Numeric Input
fn render_numeric_input(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    min: f64,
    max: f64,
    step: f64,
    unit: &str,
    label: &str,
    dark_mode: bool,
    edit_mode: bool,
) -> Response {
    let id = ui.id().with("panel_numeric_input");
    let mut value = current_val;
    let sense = if edit_mode { Sense::hover() } else { Sense::click() };
    let _response = ui.interact(rect, id, sense);
    let dv_rect = rect.shrink(6.0);
    let mut drag = egui::DragValue::new(&mut value).range(min..=max).speed(step);
    if !unit.is_empty() {
        drag = drag.suffix(format!(" {unit}"));
    }
    let drag_response = ui.put(dv_rect, drag);
    if drag_response.changed() { value = value.clamp(min, max); }
    if drag_response.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        value = value.clamp(min, max);
    }
    let painter = ui.painter();
    if !label.is_empty() {
        let galley = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(11.0), muted_color(dark_mode));
        let text_pos = egui::Pos2::new(rect.center().x - galley.size().x / 2.0, rect.top() - galley.size().y - 4.0);
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
    drag_response.union(_response)
}

pub fn numeric_input_outcome(response: &Response, current_val: f64, min: f64, max: f64) -> Option<f64> {
    if response.changed() {
        let v = current_val.clamp(min, max);
        if v != current_val { return Some(v); }
    }
    None
}

// Slider
fn render_slider(
    ui: &mut egui::Ui,
    rect: Rect,
    current_val: f64,
    min: f64,
    max: f64,
    orientation: crate::panel::Orientation,
    label: &str,
    dark_mode: bool,
    edit_mode: bool,
) -> Response {
    let id = ui.id().with("panel_slider");
    let mut value = current_val;
    let sense = if edit_mode { Sense::hover() } else { Sense::click_and_drag() };
    let response = ui.interact(rect, id, sense);
    let slider_rect = rect.shrink(8.0);
    match orientation {
        crate::panel::Orientation::Horizontal => {
            let mut slider = egui::Slider::new(&mut value, min..=max);
            slider = slider.text("");
            let sr = ui.put(slider_rect, slider);
            if sr.changed() { value = value.clamp(min, max); }
            response.union(sr)
        }
        crate::panel::Orientation::Vertical => {
            let painter = ui.painter();
            let track_w = 10.0_f32;
            let track_h = slider_rect.height();
            let track_rect = Rect::from_min_size(
                egui::Pos2::new(slider_rect.center().x - track_w / 2.0, slider_rect.top()),
                Vec2::new(track_w, track_h),
            );
            let t = if max == min { 0.0 } else { (value - min) / (max - min) };
            let thumb_y = track_rect.bottom() - (t * track_h as f64) as f32;
            let thumb_h = track_h * 0.12;
            let thumb_rect = Rect::from_min_size(
                egui::Pos2::new(track_rect.left(), thumb_y - thumb_h / 2.0),
                Vec2::new(track_w, thumb_h),
            );
            if response.dragged() {
                let delta = response.drag_delta().y;
                let range = track_h - thumb_h;
                let new_t = ((thumb_y - track_rect.top()) - delta) / range.max(1.0);
                let new_t = new_t.clamp(0.0, 1.0);
                value = min + (new_t as f64) * (max - min);
            }
            painter.rect_filled(track_rect, track_w / 2.0, egui::Color32::from_rgb(90, 100, 115));
            painter.rect_filled(thumb_rect, track_w / 2.0, text_color(dark_mode));
            painter.rect_stroke(track_rect, track_w / 2.0, egui::Stroke::new(1.0_f32, border_color(dark_mode)), egui::StrokeKind::Middle);
            if !label.is_empty() {
                let galley = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(11.0), muted_color(dark_mode));
                let text_pos = egui::Pos2::new(slider_rect.left(), slider_rect.top() - galley.size().y - 4.0);
                painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
            }
            response
        }
    }
}

// Button
pub enum ButtonOutcome { None, Pressed(f64), Released(Option<f64>) }

fn render_button(ui: &mut egui::Ui, rect: Rect, label: &str, dark_mode: bool, edit_mode: bool) -> Response {
    let sense = if edit_mode { Sense::click() } else { Sense::click_and_drag() };
    let response = ui.interact(rect, ui.id().with("panel_button"), sense);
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
    painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.2_f32, border_color(dark_mode)), egui::StrokeKind::Middle);
    if !label.is_empty() {
        let galley = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(rect.height() * 0.45), text_color(dark_mode));
        let text_pos = egui::Pos2::new(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0);
        painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
    }
    response
}

pub fn button_outcome(response: &Response, press_value: f64, release_value: Option<f64>) -> ButtonOutcome {
    if response.is_pointer_button_down_on() {
        ButtonOutcome::Pressed(press_value)
    } else if response.clicked() {
        ButtonOutcome::Released(release_value)
    } else {
        ButtonOutcome::None
    }
}

// Text Label
fn render_text_label(painter: &Painter, rect: Rect, text: &str, font_size: f32, dark_mode: bool) {
    let galley = painter.layout_no_wrap(text.to_owned(), egui::FontId::proportional(font_size), text_color(dark_mode));
    let text_pos = egui::Pos2::new(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0);
    painter.galley(text_pos, galley, egui::Color32::TRANSPARENT);
}
