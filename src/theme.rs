//! Colors, fonts and widget styling.

use std::sync::Arc;

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use eframe::egui::{self, Color32, CornerRadius, FontData, FontFamily, FontId, Stroke, TextStyle};

pub const BG: Color32 = Color32::from_rgb(0x12, 0x10, 0x11);
pub const PANEL: Color32 = Color32::from_rgb(0x1a, 0x17, 0x18);
pub const DIALOG: Color32 = Color32::from_rgb(0x1f, 0x1b, 0x1d);
pub const CONTROL: Color32 = Color32::from_rgb(0x2a, 0x25, 0x27);
pub const SELECTED: Color32 = Color32::from_rgb(0x33, 0x2c, 0x2f);
pub const BORDER: Color32 = Color32::from_rgb(0x4a, 0x42, 0x45);
pub const TEXT: Color32 = Color32::from_rgb(0xec, 0xe6, 0xe8);
pub const MUTED: Color32 = Color32::from_rgb(0xa9, 0x9f, 0xa3);
pub const PINK: Color32 = Color32::from_rgb(0xff, 0x9d, 0xb0);
pub const YELLOW: Color32 = Color32::from_rgb(0xf0, 0xcf, 0x8a);
/// Behind the matches of a search. The selected one is yellow.
pub const MATCH: Color32 = Color32::from_rgb(0x5a, 0x49, 0x20);
pub const TEXT_SELECTION: Color32 = Color32::from_rgb(0x5c, 0x3a, 0x44);

const ANSI: [Color32; 16] = [
    Color32::from_rgb(0x2a, 0x25, 0x27),
    Color32::from_rgb(0xff, 0x7a, 0x6b),
    Color32::from_rgb(0x9c, 0xcf, 0x9a),
    Color32::from_rgb(0xf0, 0xcf, 0x8a),
    Color32::from_rgb(0x8f, 0xb4, 0xf0),
    Color32::from_rgb(0xd9, 0xa0, 0xe0),
    Color32::from_rgb(0x86, 0xd0, 0xd0),
    Color32::from_rgb(0xd3, 0xc9, 0xcd),
    Color32::from_rgb(0x8f, 0x85, 0x89),
    Color32::from_rgb(0xff, 0x9c, 0x90),
    Color32::from_rgb(0xb8, 0xe5, 0xb5),
    Color32::from_rgb(0xff, 0xe0, 0xa8),
    Color32::from_rgb(0xb0, 0xcc, 0xff),
    Color32::from_rgb(0xec, 0xbd, 0xf2),
    Color32::from_rgb(0xa8, 0xe8, 0xe8),
    Color32::from_rgb(0xff, 0xff, 0xff),
];

/// Resolves a terminal color, honoring overrides set by the remote side.
pub fn terminal_color(color: Color, overrides: &Colors) -> Color32 {
    let rgb = |c: Rgb| Color32::from_rgb(c.r, c.g, c.b);
    match color {
        Color::Spec(c) => rgb(c),
        Color::Indexed(i) => overrides[i as usize].map_or_else(|| indexed_color(i), rgb),
        Color::Named(name) => overrides[name].map_or_else(|| named_color(name), rgb),
    }
}

fn named_color(name: NamedColor) -> Color32 {
    match name {
        NamedColor::Background => BG,
        NamedColor::Cursor => PINK,
        NamedColor::Foreground | NamedColor::BrightForeground => TEXT,
        NamedColor::DimForeground => MUTED,
        _ => match name as usize {
            i @ 0..16 => ANSI[i],
            // The dim variants follow the cursor entry, in the same order as the ANSI colors.
            i => ANSI[(i - NamedColor::DimBlack as usize).min(7)].gamma_multiply(0.7),
        },
    }
}

fn indexed_color(i: u8) -> Color32 {
    match i {
        0..16 => ANSI[i as usize],
        16..232 => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            let i = i - 16;
            Color32::from_rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        232..=255 => Color32::from_gray(8 + (i - 232) * 10),
    }
}

/// The size of the text in terminals, which the user can change.
pub const TEXT_SIZE: f32 = 14.0;

fn terminal_style() -> TextStyle {
    TextStyle::Name("terminal".into())
}

pub fn terminal_font(ui: &egui::Ui) -> FontId {
    terminal_style().resolve(ui.style())
}

pub fn set_text_size(ctx: &egui::Context, size: f32) {
    ctx.all_styles_mut(|style| {
        style.text_styles.insert(terminal_style(), FontId::monospace(size));
    });
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Heading, FontId::proportional(20.0)),
            (TextStyle::Monospace, FontId::monospace(14.0)),
            (terminal_style(), FontId::monospace(TEXT_SIZE)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        style.spacing.interact_size.y = 34.0;

        let v = &mut style.visuals;
        v.panel_fill = PANEL;
        v.window_fill = DIALOG;
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.popup_shadow = egui::Shadow::NONE;
        v.extreme_bg_color = BG;
        v.selection.bg_fill = TEXT_SELECTION;
        v.selection.stroke = Stroke::new(1.0, PINK);
        let w = &mut v.widgets;
        for (state, fill, text) in [
            (&mut w.noninteractive, PANEL, TEXT),
            (&mut w.inactive, CONTROL, TEXT),
            (&mut w.hovered, SELECTED, Color32::WHITE),
            (&mut w.active, BORDER, Color32::WHITE),
            (&mut w.open, SELECTED, Color32::WHITE),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, text);
            state.corner_radius = CornerRadius::same(8);
            state.expansion = 0.0;
        }
    });
}

/// Uses the fonts of the system, falling back to the egui ones.
fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    for (file, family) in crate::platform::fonts().iter().zip([FontFamily::Proportional, FontFamily::Monospace]) {
        if let Ok(bytes) = std::fs::read(file) {
            let name = file.to_string_lossy().into_owned();
            fonts.font_data.insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
            fonts.families.entry(family).or_default().insert(0, name);
        }
    }
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_palette_matches_xterm() {
        assert_eq!(indexed_color(16), Color32::from_rgb(0, 0, 0));
        assert_eq!(indexed_color(196), Color32::from_rgb(255, 0, 0));
        assert_eq!(indexed_color(231), Color32::from_rgb(255, 255, 255));
        assert_eq!(indexed_color(255), Color32::from_gray(238));
    }

    #[test]
    fn every_named_color_resolves() {
        for name in [NamedColor::Black, NamedColor::BrightWhite, NamedColor::DimBlack, NamedColor::DimWhite] {
            named_color(name);
        }
        assert_eq!(named_color(NamedColor::DimWhite), ANSI[7].gamma_multiply(0.7));
    }
}
