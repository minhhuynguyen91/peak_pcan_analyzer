use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2, Visuals};

/// Dual-palette color scheme (dark + light) tuned for the trace UI.
///
/// All semantic colors are chosen to stay readable on both a dark charcoal
/// background and a light gray background.
pub struct AppColors;

impl AppColors {
    // ---------------------------------------------------------------------------
    // Dark mode surfaces (soft charcoal, avoids pure #000000 glare)
    // ---------------------------------------------------------------------------
    pub const BG_PRIMARY_DARK: Color32 = Color32::from_rgb(24, 26, 31); // #181A1F
    pub const BG_SECONDARY_DARK: Color32 = Color32::from_rgb(32, 35, 42); // #20232A
    pub const BG_ELEVATED_DARK: Color32 = Color32::from_rgb(42, 46, 55); // #2A2E37
    pub const BORDER_SUBTLE_DARK: Color32 = Color32::from_rgb(62, 68, 81); // #3E4451

    // Dark text
    pub const TEXT_PRIMARY_DARK: Color32 = Color32::from_rgb(228, 232, 240); // #E4E8F0 (crisp off-white)
    pub const TEXT_MUTED_DARK: Color32 = Color32::from_rgb(148, 156, 172); // #949CAC

    // Dark semantic CAN Trace & Status Colors
    pub const RX_BADGE_DARK: Color32 = Color32::from_rgb(102, 187, 255); // #66BBFF (soft sky blue)
    pub const TX_BADGE_DARK: Color32 = Color32::from_rgb(255, 183, 77); // #FFB74D (warm amber)
    pub const CAN_ID_DARK: Color32 = Color32::from_rgb(130, 212, 187); // #82D4BB (mint teal)
    pub const DBC_NAME_DARK: Color32 = Color32::from_rgb(163, 190, 250); // #A3BEFA (periwinkle blue)
    pub const TIMESTAMP_DARK: Color32 = Color32::from_rgb(165, 173, 190); // #A5ADBE

    // Dark action & filter accents
    pub const START_GREEN_DARK: Color32 = Color32::from_rgb(46, 139, 87); // #2E8B57 (sea green)
    pub const STOP_RED_DARK: Color32 = Color32::from_rgb(192, 64, 64); // #C04040 (muted crimson)
    pub const PASS_GREEN_DARK: Color32 = Color32::from_rgb(115, 201, 145); // #73C991
    pub const STOP_CORAL_DARK: Color32 = Color32::from_rgb(240, 113, 120); // #F07178

    // ---------------------------------------------------------------------------
    // Light mode surfaces (very light gray-blue, avoids pure #FFFFFF glare)
    // ---------------------------------------------------------------------------
    pub const BG_PRIMARY_LIGHT: Color32 = Color32::from_rgb(244, 245, 247); // #F4F5F7
    pub const BG_SECONDARY_LIGHT: Color32 = Color32::from_rgb(233, 235, 240); // #E9EBF0
    pub const BG_ELEVATED_LIGHT: Color32 = Color32::from_rgb(223, 227, 232); // #DFE3E8
    pub const BORDER_SUBTLE_LIGHT: Color32 = Color32::from_rgb(201, 205, 214); // #C9CDD6

    // Light text (dark enough to read on light backgrounds)
    pub const TEXT_PRIMARY_LIGHT: Color32 = Color32::from_rgb(26, 31, 42); // #1A1F2A (near-black slate)
    pub const TEXT_MUTED_LIGHT: Color32 = Color32::from_rgb(91, 99, 114); // #5B6372 (muted slate)

    // Light semantic CAN Trace & Status Colors (saturated/darkened for light bg)
    pub const RX_BADGE_LIGHT: Color32 = Color32::from_rgb(11, 110, 158); // #0B6E9E (deep sky blue)
    pub const TX_BADGE_LIGHT: Color32 = Color32::from_rgb(180, 83, 9); // #B45309 (deep amber)
    pub const CAN_ID_LIGHT: Color32 = Color32::from_rgb(31, 122, 92); // #1F7A5C (deep mint)
    pub const DBC_NAME_LIGHT: Color32 = Color32::from_rgb(59, 91, 154); // #3B5B9A (deep periwinkle)
    pub const TIMESTAMP_LIGHT: Color32 = Color32::from_rgb(74, 85, 104); // #4A5568

    // Light action & filter accents
    pub const START_GREEN_LIGHT: Color32 = Color32::from_rgb(30, 122, 70); // #1E7A46
    pub const STOP_RED_LIGHT: Color32 = Color32::from_rgb(179, 58, 58); // #B33A3A
    pub const PASS_GREEN_LIGHT: Color32 = Color32::from_rgb(47, 126, 86); // #2F7E56
    pub const STOP_CORAL_LIGHT: Color32 = Color32::from_rgb(192, 57, 43); // #C0392B

    // ---------------------------------------------------------------------------
    // Mode-aware accessors
    // ---------------------------------------------------------------------------
    pub fn bg_primary(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::BG_PRIMARY_DARK
        } else {
            Self::BG_PRIMARY_LIGHT
        }
    }
    pub fn bg_secondary(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::BG_SECONDARY_DARK
        } else {
            Self::BG_SECONDARY_LIGHT
        }
    }
    pub fn bg_elevated(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::BG_ELEVATED_DARK
        } else {
            Self::BG_ELEVATED_LIGHT
        }
    }
    pub fn border_subtle(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::BORDER_SUBTLE_DARK
        } else {
            Self::BORDER_SUBTLE_LIGHT
        }
    }
    pub fn text_primary(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::TEXT_PRIMARY_DARK
        } else {
            Self::TEXT_PRIMARY_LIGHT
        }
    }
    pub fn text_muted(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::TEXT_MUTED_DARK
        } else {
            Self::TEXT_MUTED_LIGHT
        }
    }
    pub fn rx_badge(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::RX_BADGE_DARK
        } else {
            Self::RX_BADGE_LIGHT
        }
    }
    pub fn tx_badge(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::TX_BADGE_DARK
        } else {
            Self::TX_BADGE_LIGHT
        }
    }
    pub fn can_id(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::CAN_ID_DARK
        } else {
            Self::CAN_ID_LIGHT
        }
    }
    pub fn dbc_name(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::DBC_NAME_DARK
        } else {
            Self::DBC_NAME_LIGHT
        }
    }
    pub fn timestamp(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::TIMESTAMP_DARK
        } else {
            Self::TIMESTAMP_LIGHT
        }
    }
    pub fn start_green(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::START_GREEN_DARK
        } else {
            Self::START_GREEN_LIGHT
        }
    }
    pub fn stop_red(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::STOP_RED_DARK
        } else {
            Self::STOP_RED_LIGHT
        }
    }
    pub fn pass_green(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::PASS_GREEN_DARK
        } else {
            Self::PASS_GREEN_LIGHT
        }
    }
    pub fn stop_coral(dark_mode: bool) -> Color32 {
        if dark_mode {
            Self::STOP_CORAL_DARK
        } else {
            Self::STOP_CORAL_LIGHT
        }
    }
}

/// Backwards-compatible aliases for call sites not yet migrated to the
/// mode-aware accessors (defaults to dark mode).
impl AppColors {
    pub const BG_PRIMARY: Color32 = Self::BG_PRIMARY_DARK;
    pub const BG_SECONDARY: Color32 = Self::BG_SECONDARY_DARK;
    pub const BG_ELEVATED: Color32 = Self::BG_ELEVATED_DARK;
    pub const BORDER_SUBTLE: Color32 = Self::BORDER_SUBTLE_DARK;
    pub const TEXT_PRIMARY: Color32 = Self::TEXT_PRIMARY_DARK;
    pub const TEXT_MUTED: Color32 = Self::TEXT_MUTED_DARK;
    pub const RX_BADGE: Color32 = Self::RX_BADGE_DARK;
    pub const TX_BADGE: Color32 = Self::TX_BADGE_DARK;
    pub const CAN_ID: Color32 = Self::CAN_ID_DARK;
    pub const DBC_NAME: Color32 = Self::DBC_NAME_DARK;
    pub const TIMESTAMP: Color32 = Self::TIMESTAMP_DARK;
    pub const START_GREEN: Color32 = Self::START_GREEN_DARK;
    pub const STOP_RED: Color32 = Self::STOP_RED_DARK;
    pub const PASS_GREEN: Color32 = Self::PASS_GREEN_DARK;
    pub const STOP_CORAL: Color32 = Self::STOP_CORAL_DARK;
}

/// Draw a titled card container with a subtle border and background tint.
pub fn card(
    ui: &mut egui::Ui,
    title: &str,
    dark_mode: bool,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    card_with_border(ui, title, dark_mode, None, add_contents);
}

/// Like [`card`], but lets the caller override the border color (for example
/// to highlight an enabled channel).
pub fn card_with_border(
    ui: &mut egui::Ui,
    title: &str,
    dark_mode: bool,
    border_override: Option<Color32>,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    card_impl(ui, title, dark_mode, border_override, None, add_contents);
}

/// A card with an exact outer size. Useful when several cards must form a
/// uniform grid.
pub fn fixed_card(
    ui: &mut egui::Ui,
    title: &str,
    dark_mode: bool,
    size: Vec2,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    card_impl(ui, title, dark_mode, None, Some(size), add_contents);
}

fn card_impl(
    ui: &mut egui::Ui,
    title: &str,
    dark_mode: bool,
    border_override: Option<Color32>,
    fixed_size: Option<Vec2>,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    const MARGIN_X: i8 = 10;
    const MARGIN_Y: i8 = 7;

    let (fill, border) = if dark_mode {
        (Color32::from_white_alpha(8), Color32::from_white_alpha(24))
    } else {
        (Color32::from_black_alpha(5), Color32::from_black_alpha(24))
    };

    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border_override.unwrap_or(border)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(MARGIN_X, MARGIN_Y))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                if let Some(size) = fixed_size {
                    ui.set_min_size(Vec2::new(
                        (size.x - 2.0 * f32::from(MARGIN_X)).max(0.0),
                        (size.y - 2.0 * f32::from(MARGIN_Y)).max(0.0),
                    ));
                }
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                if !title.is_empty() {
                    ui.label(
                        RichText::new(title)
                            .size(10.0)
                            .strong()
                            .color(AppColors::text_muted(dark_mode)),
                    );
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(26.0);
                    ui.spacing_mut().item_spacing.x = 6.0;
                    add_contents(ui);
                });
            });
        });
}

pub fn apply_theme(ctx: &egui::Context, dark_mode: bool) {
    let theme_id = egui::Id::new("applied_theme_dark_mode");
    let already_applied = ctx.data(|d| d.get_temp::<bool>(theme_id)) == Some(dark_mode);
    if already_applied {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(theme_id, dark_mode));

    if dark_mode {
        let mut visuals = Visuals::dark();

        // Window & Panel Surfaces
        visuals.window_fill = AppColors::BG_SECONDARY_DARK;
        visuals.panel_fill = AppColors::BG_PRIMARY_DARK;
        visuals.faint_bg_color = Color32::from_rgb(29, 32, 38);
        visuals.extreme_bg_color = Color32::from_rgb(18, 20, 24);

        // Crisp borders with explicit f32 widths
        visuals.window_stroke = Stroke::new(1.0_f32, AppColors::BORDER_SUBTLE_DARK);
        visuals.widgets.noninteractive.bg_stroke =
            Stroke::new(1.0_f32, AppColors::BORDER_SUBTLE_DARK);
        visuals.widgets.noninteractive.fg_stroke =
            Stroke::new(1.0_f32, AppColors::TEXT_PRIMARY_DARK);

        // Interactive buttons & inputs
        visuals.widgets.inactive.bg_fill = AppColors::BG_ELEVATED_DARK;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, AppColors::TEXT_PRIMARY_DARK);

        visuals.widgets.hovered.bg_fill = Color32::from_rgb(54, 60, 72);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, AppColors::RX_BADGE_DARK);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);

        visuals.widgets.active.bg_fill = Color32::from_rgb(66, 74, 90);
        visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);

        visuals.selection.bg_fill = Color32::from_rgb(48, 86, 135);
        visuals.selection.stroke = Stroke::new(1.0_f32, AppColors::RX_BADGE_DARK);

        ctx.set_visuals(visuals);
        return;
    }

    // Light mode: light surfaces with dark text, crisp subtle borders.
    let mut visuals = Visuals::light();

    visuals.window_fill = AppColors::BG_SECONDARY_LIGHT;
    visuals.panel_fill = AppColors::BG_PRIMARY_LIGHT;
    visuals.faint_bg_color = Color32::from_rgb(226, 229, 234);
    visuals.extreme_bg_color = Color32::from_rgb(214, 218, 224);

    visuals.window_stroke = Stroke::new(1.0_f32, AppColors::BORDER_SUBTLE_LIGHT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, AppColors::BORDER_SUBTLE_LIGHT);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, AppColors::TEXT_PRIMARY_LIGHT);

    visuals.widgets.inactive.bg_fill = AppColors::BG_ELEVATED_LIGHT;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, AppColors::TEXT_PRIMARY_LIGHT);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(204, 210, 218);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, AppColors::RX_BADGE_LIGHT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, AppColors::TEXT_PRIMARY_LIGHT);

    visuals.widgets.active.bg_fill = Color32::from_rgb(184, 192, 200);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, AppColors::TEXT_PRIMARY_LIGHT);

    visuals.selection.bg_fill = Color32::from_rgb(150, 186, 226);
    visuals.selection.stroke = Stroke::new(1.0_f32, AppColors::RX_BADGE_LIGHT);

    ctx.set_visuals(visuals);
}
