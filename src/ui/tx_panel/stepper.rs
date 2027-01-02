use eframe::egui;

/// Renders vertically stacked Up (top) and Down (bottom) vector triangle buttons
/// without relying on Unicode font glyphs.
pub(super) fn render_vertical_stepper(
    ui: &mut egui::Ui,
    can_inc: bool,
    can_dec: bool,
) -> (bool, bool) {
    let mut inc_clicked = false;
    let mut dec_clicked = false;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let btn_size = egui::vec2(14.0, 9.5);

        // Top button: Up triangle
        let (up_rect, up_resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
        if ui.is_rect_visible(up_rect) {
            let visuals = if can_inc {
                ui.style().interact(&up_resp)
            } else {
                &ui.visuals().widgets.noninteractive
            };
            ui.painter().rect_filled(up_rect, 2.0, visuals.bg_fill);
            ui.painter()
                .rect_stroke(up_rect, 2.0, visuals.bg_stroke, egui::StrokeKind::Inside);

            let c = up_rect.center();
            let dx = 3.2;
            let dy = 2.0;
            let points = vec![
                egui::pos2(c.x, c.y - dy),
                egui::pos2(c.x + dx, c.y + dy),
                egui::pos2(c.x - dx, c.y + dy),
            ];
            ui.painter().add(egui::Shape::convex_polygon(
                points,
                visuals.fg_stroke.color,
                egui::Stroke::NONE,
            ));
        }
        if can_inc && up_resp.clicked() {
            inc_clicked = true;
        }

        // Bottom button: Down triangle
        let (dn_rect, dn_resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
        if ui.is_rect_visible(dn_rect) {
            let visuals = if can_dec {
                ui.style().interact(&dn_resp)
            } else {
                &ui.visuals().widgets.noninteractive
            };
            ui.painter().rect_filled(dn_rect, 2.0, visuals.bg_fill);
            ui.painter()
                .rect_stroke(dn_rect, 2.0, visuals.bg_stroke, egui::StrokeKind::Inside);

            let c = dn_rect.center();
            let dx = 3.2;
            let dy = 2.0;
            let points = vec![
                egui::pos2(c.x - dx, c.y - dy),
                egui::pos2(c.x + dx, c.y - dy),
                egui::pos2(c.x, c.y + dy),
            ];
            ui.painter().add(egui::Shape::convex_polygon(
                points,
                visuals.fg_stroke.color,
                egui::Stroke::NONE,
            ));
        }
        if can_dec && dn_resp.clicked() {
            dec_clicked = true;
        }
    });

    (inc_clicked, dec_clicked)
}
