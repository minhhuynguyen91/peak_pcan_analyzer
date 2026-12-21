use eframe::egui::{self, Color32, Stroke, Visuals};

/// Balanced, non-fatiguing dark mode color palette (soft charcoal + accessible semantic accents)
pub struct AppColors;

impl AppColors {
    // Surfaces (soft charcoal, avoids pure #000000 glare)
    pub const BG_PRIMARY: Color32 = Color32::from_rgb(24, 26, 31);      // #181A1F
    pub const BG_SECONDARY: Color32 = Color32::from_rgb(32, 35, 42);    // #20232A
    pub const BG_ELEVATED: Color32 = Color32::from_rgb(42, 46, 55);     // #2A2E37
    pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(62, 68, 81);   // #3E4451

    // Text
    pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(228, 232, 240); // #E4E8F0 (crisp off-white)
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(148, 156, 172);   // #949CAC

    // Semantic CAN Trace & Status Colors
    pub const RX_BADGE: Color32 = Color32::from_rgb(102, 187, 255);     // #66BBFF (soft sky blue)
    pub const TX_BADGE: Color32 = Color32::from_rgb(255, 183, 77);      // #FFB74D (warm amber)
    pub const CAN_ID: Color32 = Color32::from_rgb(130, 212, 187);       // #82D4BB (mint teal)
    pub const DBC_NAME: Color32 = Color32::from_rgb(163, 190, 250);     // #A3BEFA (periwinkle blue)
    pub const TIMESTAMP: Color32 = Color32::from_rgb(165, 173, 190);    // #A5ADBE

    // Action & Filter Accents
    pub const START_GREEN: Color32 = Color32::from_rgb(46, 139, 87);    // #2E8B57 (sea green)
    pub const STOP_RED: Color32 = Color32::from_rgb(192, 64, 64);       // #C04040 (muted crimson)
    pub const PASS_GREEN: Color32 = Color32::from_rgb(115, 201, 145);   // #73C991
    pub const STOP_CORAL: Color32 = Color32::from_rgb(240, 113, 120);   // #F07178
}

pub fn apply_theme(ctx: &egui::Context, dark_mode: bool) {
    if !dark_mode {
        ctx.set_visuals(Visuals::light());
        return;
    }

    let mut visuals = Visuals::dark();

    // Window & Panel Surfaces
    visuals.window_fill = AppColors::BG_SECONDARY;
    visuals.panel_fill = AppColors::BG_PRIMARY;
    visuals.faint_bg_color = Color32::from_rgb(29, 32, 38);
    visuals.extreme_bg_color = Color32::from_rgb(18, 20, 24);

    // Crisp borders with explicit f32 widths
    visuals.window_stroke = Stroke::new(1.0_f32, AppColors::BORDER_SUBTLE);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, AppColors::BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, AppColors::TEXT_PRIMARY);

    // Interactive buttons & inputs
    visuals.widgets.inactive.bg_fill = AppColors::BG_ELEVATED;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, AppColors::TEXT_PRIMARY);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(54, 60, 72);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, AppColors::RX_BADGE);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);

    visuals.widgets.active.bg_fill = Color32::from_rgb(66, 74, 90);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);

    visuals.selection.bg_fill = Color32::from_rgb(48, 86, 135);
    visuals.selection.stroke = Stroke::new(1.0_f32, AppColors::RX_BADGE);

    ctx.set_visuals(visuals);
}
