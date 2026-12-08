//! Palette application. Nova Kit's `Theme.standard` is the Cinema look shared
//! with Nova; the accent presets, accent-tinted surfaces and true black are
//! the kit's derivations (`nova_ui_base::cinema`), so both apps stay in step.
use crate::{AppWindow, Appearance, Theme};

pub fn apply_theme(app: &AppWindow) {
    use slint::ComponentHandle;
    let theme = app.global::<Theme>();
    let settings = app.global::<Appearance>();
    let true_black = settings.get_background_style() == 2;
    let accent = settings.get_accent_color();
    let mut palette = theme.get_standard();
    nova_ui_base::cinema_apply_accent!(palette, accent);
    if !true_black && settings.get_background_style() == 1 {
        let tint = nova_ui_base::cinema_rgb!(nova_ui_base::cinema::accent_preset(accent).tint);
        nova_ui_base::cinema_apply_background_tint!(palette, tint);
    }
    if true_black {
        nova_ui_base::cinema_apply_true_black!(palette, theme.get_black_season_scrim());
    }
    // Shape presets shared with Nova; Pill is a radius every control caps at
    // half its height.
    use nova_ui_base::cinema::{ButtonStyle, CardStyle, card_gap};
    theme.set_button_corner_radius(
        ButtonStyle::from_index(settings.get_button_style()).radius() as f32,
    );
    theme.set_card_corner_radius(CardStyle::from_index(settings.get_card_style()).radius() as f32);
    theme.set_card_spacing(card_gap(settings.get_compact_cards()) as f32);
    theme.set_transparent_navbar(settings.get_transparent_navbar());
    theme.set_true_black(true_black);
    theme.set_accent_tinted(!true_black && settings.get_background_style() == 1);
    theme.set_accent_color_index(accent);
    theme.set_current(palette);
}

/// Card style index for a radius saved by the old free "Card corner radius"
/// choice, read once so older settings keep their look.
pub fn legacy_card_style(radius: u32) -> i32 {
    nova_ui_base::cinema::CardStyle::from_legacy_radius(radius).index()
}

/// Button style index for a radius saved by the old "Button corner radius".
pub fn legacy_button_style(radius: u32) -> i32 {
    nova_ui_base::cinema::ButtonStyle::from_legacy_radius(radius).index()
}
