//! The window's look, in one place: the colours of SimF's icon and the Atkinson
//! Hyperlegible fonts.
//!
//! One rule runs through it, taken from the icon (an orange chip whose screen shows a
//! cyan signal): **orange is what you touch** (buttons you press, the selection, a knob)
//! and **cyan is what the circuit tells you** (measured values, traces). One exception,
//! chosen for the look (10f): a board's own buttons on its symbol (the ESP32-C3
//! DevKit's RST and BOOT) are outlined in cyan during a live run, as part of the board
//! rather than of the window. The sheet is
//! the icon's navy screen. No other module writes a colour of its own (a glowing
//! part's light is its component file's).

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, TextStyle, Theme, Vec2,
    epaint::text::{FontTweak, VariationCoords},
};

/// The sheet, the scope's screen, input fields: the icon's screen.
pub const SHEET: Color32 = Color32::from_rgb(0x0C, 0x10, 0x17);
/// Panels and menus.
pub const CHROME: Color32 = Color32::from_rgb(0x13, 0x19, 0x22);
/// Raised surfaces: buttons, cards, windows.
pub const RAISED: Color32 = Color32::from_rgb(0x1B, 0x23, 0x30);
/// A raised surface under the pointer.
pub const RAISED_HOVER: Color32 = Color32::from_rgb(0x24, 0x2F, 0x40);
/// A raised surface being pressed.
pub const RAISED_ACTIVE: Color32 = Color32::from_rgb(0x2E, 0x3B, 0x50);
/// Dividers between panels.
pub const LINE: Color32 = Color32::from_rgb(0x27, 0x31, 0x42);
/// The edges of fields and buttons.
pub const FIELD_LINE: Color32 = Color32::from_rgb(0x2C, 0x37, 0x48);
/// Text.
pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xED, 0xF4);
/// Secondary text: 6.6:1 on [`CHROME`].
pub const WEAK: Color32 = Color32::from_rgb(0x93, 0xA0, 0xB4);
/// The dots of the sheet's grid.
pub const GRID: Color32 = Color32::from_rgb(0x26, 0x31, 0x42);

/// Parts' symbols and their names.
pub const INK: Color32 = Color32::from_rgb(0xDD, 0xE5, 0xEF);
/// Wires and junctions: a little darker than the parts they join.
pub const WIRE: Color32 = Color32::from_rgb(0xA9, 0xB6, 0xC8);
/// Net labels.
pub const NET_LABEL: Color32 = Color32::from_rgb(0xA6, 0xC4, 0xEE);

/// What you touch: the main button, the selection, knobs, the tool in use.
pub const ORANGE: Color32 = Color32::from_rgb(0xFD, 0x92, 0x22);
/// Orange pressed (the icon's darker end).
pub const ORANGE_DEEP: Color32 = Color32::from_rgb(0xFC, 0x6A, 0x07);
/// Behind something chosen: the tool in use, a selected row.
pub const ORANGE_TINT: Color32 = Color32::from_rgb(0x3A, 0x28, 0x14);
/// Text on orange.
pub const ON_ORANGE: Color32 = SHEET;

/// What the circuit tells you: voltages, readings, traces.
pub const CYAN: Color32 = Color32::from_rgb(0x00, 0xED, 0xFC);
/// Currents written on the sheet, told apart from voltages by lightness and hue.
pub const CURRENT: Color32 = Color32::from_rgb(0x7C, 0xB8, 0xFF);

/// Source code in the Code tab: each kind of word in a trace's colour, so that the
/// window keeps one palette; comments are [`WEAK`], the rest [`TEXT`].
pub const CODE_KEYWORD: Color32 = Color32::from_rgb(0xB3, 0x9D, 0xFF);
/// Types, lifetimes, a manifest's keys.
pub const CODE_TYPE: Color32 = Color32::from_rgb(0x5E, 0xA8, 0xFF);
/// Functions and macros.
pub const CODE_FUNCTION: Color32 = Color32::from_rgb(0xA6, 0xE3, 0xF2);
/// Strings and characters.
pub const CODE_STRING: Color32 = Color32::from_rgb(0x8C, 0xF0, 0x7A);
/// Numbers and constants.
pub const CODE_NUMBER: Color32 = Color32::from_rgb(0xFF, 0x9B, 0x6A);
/// `#include`, attributes, a manifest's tables.
pub const CODE_DIRECTIVE: Color32 = Color32::from_rgb(0xFF, 0x7E, 0xD1);
/// Behind the line the cursor is on.
pub const CODE_LINE: Color32 = Color32::from_rgb(0x13, 0x1A, 0x24);
/// Behind the match Find is on, and behind the others.
pub const CODE_MATCH: Color32 = Color32::from_rgb(0x7A, 0x4A, 0x12);
pub const CODE_MATCHES: Color32 = Color32::from_rgb(0x3A, 0x2F, 0x1C);
/// A line of code with an error, and what is said beside it.
pub const CODE_ERROR_LINE: Color32 = Color32::from_rgb(0x24, 0x15, 0x1C);
pub const CODE_ERROR_TAG: Color32 = Color32::from_rgb(0x3E, 0x1C, 0x27);
/// The same for a warning.
pub const CODE_WARN_LINE: Color32 = Color32::from_rgb(0x21, 0x1D, 0x14);
pub const CODE_WARN_TAG: Color32 = Color32::from_rgb(0x38, 0x2E, 0x17);

/// Warnings: yellow, lighter than the orange so the two never mix.
pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xD4, 0x5C);
/// Errors.
pub const ERROR: Color32 = Color32::from_rgb(0xFF, 0x6B, 0x81);
/// Something running: an oscilloscope's RUN/STOP key while it runs (red, [`ERROR`],
/// when stopped), as a bench scope lights it.
pub const RUNNING: Color32 = Color32::from_rgb(0x4C, 0xD9, 0x64);

/// The traces of a pane on a light background, for the light theme to come: the eight
/// hues of a palette checked for colour-blind separation. Four are below 3:1 against
/// white, so a trace is never told by its colour alone: the legend and the readout name
/// it.
pub const TRACES_LIGHT: [Color32; 8] = [
    Color32::from_rgb(0x25, 0x7d, 0xe0),
    Color32::from_rgb(0xf4, 0x72, 0x30),
    Color32::from_rgb(0x00, 0xb8, 0x94),
    Color32::from_rgb(0xf2, 0xa6, 0x00),
    Color32::from_rgb(0xee, 0x7f, 0xac),
    Color32::from_rgb(0x00, 0x8a, 0x17),
    Color32::from_rgb(0x6a, 0x4c, 0xe2),
    Color32::from_rgb(0xec, 0x46, 0x47),
];

/// The traces of a pane, the first in the icon's cyan; each differs from the next in
/// hue and lightness.
pub const TRACES: [Color32; 8] = [
    CYAN,
    Color32::from_rgb(0xFF, 0xD4, 0x5C),
    Color32::from_rgb(0xFF, 0x7E, 0xD1),
    Color32::from_rgb(0x8C, 0xF0, 0x7A),
    Color32::from_rgb(0xB3, 0x9D, 0xFF),
    Color32::from_rgb(0xFF, 0x9B, 0x6A),
    Color32::from_rgb(0x5E, 0xA8, 0xFF),
    Color32::from_rgb(0xF2, 0xF5, 0xF8),
];

/// The interface's font (Atkinson Hyperlegible Next, a variable font).
const NEXT: &[u8] = include_bytes!("../assets/fonts/AtkinsonHyperlegibleNext-Variable.ttf");
/// The numbers' font (Atkinson Hyperlegible Mono, a variable font).
const MONO: &[u8] = include_bytes!("../assets/fonts/AtkinsonHyperlegibleMono-Variable.ttf");

/// The family for bold text (headings, the main button): Next at weight 700.
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// A bold font of `size` points.
pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, bold())
}

/// A font of the variable font `data` at weight `weight`.
fn weighted(data: &'static [u8], weight: f32) -> Arc<FontData> {
    Arc::new(FontData::from_static(data).tweak(FontTweak {
        coords: VariationCoords::new([(b"wght", weight)]),
        ..FontTweak::default()
    }))
}

/// The fonts: Atkinson Hyperlegible first in each family, egui's own after it for
/// what it lacks (symbols, emoji).
pub fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("atkinson-next".into(), weighted(NEXT, 400.0));
    fonts
        .font_data
        .insert("atkinson-next-bold".into(), weighted(NEXT, 700.0));
    fonts
        .font_data
        .insert("atkinson-mono".into(), weighted(MONO, 400.0));
    let fallbacks = |family: &FontFamily, fonts: &FontDefinitions| {
        fonts.families.get(family).cloned().unwrap_or_default()
    };
    let proportional = fallbacks(&FontFamily::Proportional, &fonts);
    let monospace = fallbacks(&FontFamily::Monospace, &fonts);
    let with = |first: &str, rest: &[String]| {
        let mut list = vec![first.to_string()];
        list.extend(rest.iter().cloned());
        list
    };
    fonts.families.insert(
        FontFamily::Proportional,
        with("atkinson-next", &proportional),
    );
    fonts
        .families
        .insert(FontFamily::Monospace, with("atkinson-mono", &monospace));
    fonts
        .families
        .insert(bold(), with("atkinson-next-bold", &proportional));
    fonts
}

/// The look of one kind of widget: its fill, its edge and its text.
fn widget(fill: Color32, edge: Color32, text: Color32) -> egui::style::WidgetVisuals {
    egui::style::WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: Stroke::new(1.0, edge),
        corner_radius: CornerRadius::same(6),
        fg_stroke: Stroke::new(1.0, text),
        expansion: 0.0,
    }
}

/// The window's style: egui's dark style in SimF's colours, with room enough to aim at
/// (rows and buttons at least 28 points high).
pub fn style() -> egui::Style {
    let mut style = egui::Style {
        visuals: egui::Visuals::dark(),
        ..egui::Style::default()
    };
    let v = &mut style.visuals;
    v.panel_fill = CHROME;
    v.window_fill = RAISED;
    v.window_stroke = Stroke::new(1.0, FIELD_LINE);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(90),
    };
    v.extreme_bg_color = SHEET;
    v.text_edit_bg_color = Some(SHEET);
    v.faint_bg_color = RAISED;
    v.code_bg_color = SHEET;
    v.hyperlink_color = CYAN;
    v.warn_fg_color = WARN;
    v.error_fg_color = ERROR;
    v.weak_text_color = Some(WEAK);
    v.selection.bg_fill = ORANGE_TINT;
    v.selection.stroke = Stroke::new(1.5, ORANGE);
    v.widgets.noninteractive = widget(CHROME, LINE, TEXT);
    v.widgets.inactive = widget(RAISED, FIELD_LINE, TEXT);
    v.widgets.hovered = widget(RAISED_HOVER, WEAK, TEXT);
    v.widgets.active = widget(RAISED_ACTIVE, ORANGE, Color32::WHITE);
    v.widgets.open = widget(RAISED_HOVER, FIELD_LINE, TEXT);
    v.text_cursor.stroke = Stroke::new(2.0, ORANGE);

    let s = &mut style.spacing;
    s.item_spacing = Vec2::new(8.0, 6.0);
    s.button_padding = Vec2::new(10.0, 5.0);
    s.interact_size = Vec2::new(40.0, 28.0);
    s.menu_margin = Margin::same(8);
    s.window_margin = Margin::same(12);
    s.combo_height = 280.0;

    style.text_styles = [
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Body, FontId::proportional(14.5)),
        (TextStyle::Button, FontId::proportional(14.5)),
        (TextStyle::Monospace, FontId::monospace(13.5)),
        (TextStyle::Heading, FontId::new(19.0, bold())),
    ]
    .into();
    style
}

/// Puts the look on `ctx`: dark (a light theme comes later), the fonts and the style.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.set_fonts(fonts());
    ctx.set_style_of(Theme::Dark, style());
}

/// The button a dialog or a pane is for: orange, its name in bold.
pub fn main_button(name: &str) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(name)
            .font(bold_font(14.5))
            .color(ON_ORANGE),
    )
    .fill(ORANGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG's contrast ratio of two colours.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |c: Color32| {
            let lin = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
        };
        let (x, y) = (luminance(a) + 0.05, luminance(b) + 0.05);
        x.max(y) / x.min(y)
    }

    #[test]
    fn every_text_colour_reads_on_every_surface() {
        for text in [
            TEXT, WEAK, ORANGE, CYAN, CURRENT, WARN, ERROR, NET_LABEL, WIRE, INK,
        ] {
            for surface in [SHEET, CHROME, RAISED, RAISED_HOVER] {
                let ratio = contrast(text, surface);
                assert!(
                    ratio >= 4.5,
                    "{text:?} on {surface:?}: {ratio:.2}:1, below WCAG's 4.5:1"
                );
            }
        }
        assert!(contrast(ON_ORANGE, ORANGE) >= 4.5);
        // What is chosen (a tool, a part in the list, a tab) sits on the orange tint.
        for text in [ORANGE, TEXT, WEAK, INK] {
            let ratio = contrast(text, ORANGE_TINT);
            assert!(ratio >= 4.5, "{text:?} on the tint: {ratio:.2}:1");
        }
    }

    #[test]
    fn code_reads_on_its_line_and_on_what_is_found_in_it() {
        for text in [
            TEXT,
            WEAK,
            CODE_KEYWORD,
            CODE_TYPE,
            CODE_FUNCTION,
            CODE_STRING,
            CODE_NUMBER,
            CODE_DIRECTIVE,
        ] {
            for behind in [
                SHEET,
                CODE_LINE,
                CODE_MATCHES,
                ORANGE_TINT,
                CODE_ERROR_LINE,
                CODE_WARN_LINE,
            ] {
                let ratio = contrast(text, behind);
                assert!(ratio >= 4.5, "{text:?} on {behind:?}: {ratio:.2}:1");
            }
            // The one match selected is brighter, to stand out, at the cost of contrast.
            let ratio = contrast(text, CODE_MATCH);
            assert!(ratio >= 2.8, "{text:?} on the match: {ratio:.2}:1");
        }
        // What a build said beside a line, and that line's number.
        for (text, behind) in [
            (ERROR, [CODE_ERROR_TAG, CODE_ERROR_LINE]),
            (WARN, [CODE_WARN_TAG, CODE_WARN_LINE]),
        ] {
            for behind in behind {
                let ratio = contrast(text, behind);
                assert!(ratio >= 4.5, "{text:?} on {behind:?}: {ratio:.2}:1");
            }
        }
    }

    #[test]
    fn warnings_and_the_orange_differ_in_lightness() {
        // Told apart without relying on hue: at least 1.3:1 between them.
        assert!(contrast(WARN, ORANGE) >= 1.3, "{}", contrast(WARN, ORANGE));
        assert!(
            contrast(CYAN, CURRENT) >= 1.3,
            "{}",
            contrast(CYAN, CURRENT)
        );
    }

    #[test]
    fn the_fonts_come_first_in_their_families() {
        let fonts = fonts();
        let first = |f: FontFamily| fonts.families[&f][0].clone();
        assert_eq!(first(FontFamily::Proportional), "atkinson-next");
        assert_eq!(first(FontFamily::Monospace), "atkinson-mono");
        assert_eq!(first(bold()), "atkinson-next-bold");
        // egui's own fonts stay behind them, for the characters Atkinson lacks.
        assert!(fonts.families[&FontFamily::Proportional].len() > 1);
    }

    #[test]
    fn the_trace_colours_are_all_different_and_readable() {
        for (k, a) in TRACES.iter().enumerate() {
            assert!(contrast(*a, SHEET) >= 4.5, "trace {k}");
            for b in &TRACES[k + 1..] {
                assert_ne!(a, b);
            }
        }
    }
}
