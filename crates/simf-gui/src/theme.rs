//! The window's look, in one place: the colours of a theme and the Atkinson
//! Hyperlegible fonts.
//!
//! One rule runs through every theme, taken from SimF's icon (an orange chip whose screen
//! shows a cyan signal): one colour is **what you touch** (buttons you press, the
//! selection, a knob) and another **what the circuit tells you** (measured values,
//! traces). One exception, chosen for the look (10f): a board's own buttons on its symbol
//! (the ESP32-C3 DevKit's RST and BOOT) are outlined in the second during a live run, as
//! part of the board rather than of the window. No other module writes a colour of its
//! own (a glowing part's light is its component file's): it asks for the theme's with
//! [`of`].

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, TextStyle, Theme, ThemePreference, Vec2,
    epaint::text::{FontTweak, VariationCoords},
};

mod color;
mod custom;
mod file;
mod palette;

pub use color::{Hsv, hex, mark_on, parse_hex};
pub use custom::{BUILT_IN, BuiltIn, Custom, Fault, MAIN, built_in, is_light, role};
pub use file::{LARGEST as LARGEST_FILE, read as read_file, tidy_name, write as write_file};
pub use palette::{Palette, ROLES, SIMF, SIMF_LIGHT};

/// The colours a window wears, kept in its egui context.
#[derive(Debug, Clone, Copy)]
struct Worn {
    window: Palette,
    /// The screens of the instruments.
    screen: Palette,
}

fn worn(ctx: &egui::Context) -> Worn {
    ctx.data(|d| d.get_temp(egui::Id::NULL)).unwrap_or(Worn {
        window: SIMF,
        screen: SIMF,
    })
}

/// The colours of the theme `ctx` wears: SimF's own until [`wear`] gives it another.
pub fn of(ctx: &egui::Context) -> Palette {
    worn(ctx).window
}

/// The colours of the instruments' screens (the oscilloscope's, the signal generator's,
/// the meters' displays) in the theme `ctx` wears.
pub fn screen(ctx: &egui::Context) -> Palette {
    worn(ctx).screen
}

/// Runs `draw` with [`of`] and [`screen`] giving `colors`, whatever theme `ctx` wears.
pub fn in_colors<R>(ctx: &egui::Context, colors: Palette, draw: impl FnOnce() -> R) -> R {
    let before = worn(ctx);
    let put = |worn: Worn| ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, worn));
    put(Worn {
        window: colors,
        screen: colors,
    });
    let drawn = draw();
    put(before);
    drawn
}

/// The light of a part that glows in the colour `light`, `out` of the way from its middle
/// (0) to where it ends (1): it fades out smoothly to nothing. On a light sheet, where a
/// pale light would not be seen, it darkens outwards.
pub fn glow(colors: &Palette, light: Color32, brightness: f32, out: f32) -> Color32 {
    /// How much of the sheet the middle of a full light hides.
    const FULL: f32 = 0.9;
    let out = out.clamp(0.0, 1.0);
    let shade = match light_edge(colors, light) {
        Some(edge) => color::mix(light, edge, out),
        None => light,
    };
    shade.gamma_multiply(FULL * brightness.clamp(0.0, 1.0) * (1.0 - out * out).powi(2))
}

/// The colour of a shape that shines `brightness` (0 to 1) of the light `light`: from an
/// unlit one's to `light`. A screen's levels are not proportional to its light: half the
/// light is about 0.73 of the level (its 1/2.2 power), as an eye sees a display's digit
/// lit a quarter of the time well.
pub fn lit_shape(colors: &Palette, light: Color32, brightness: f32) -> Color32 {
    color::mix(
        colors.line,
        light,
        brightness.clamp(0.0, 1.0).powf(1.0 / 2.2),
    )
}

/// The edge of a light of the colour `light` on the sheet: on a light sheet a pale light
/// would not be seen without one. On a dark sheet, none.
pub fn light_edge(colors: &Palette, light: Color32) -> Option<Color32> {
    is_light(colors.sheet).then(|| color::readable(light, &[(colors.sheet, 3.0)]))
}

/// The dots of a character display: the component file's colour, as strong as the contrast.
pub fn screen_dot([r, g, b]: [u8; 3], contrast: f32) -> Color32 {
    Color32::from_rgb(r, g, b).gamma_multiply(contrast)
}

/// The glass of a display that makes its own light, and what is around the dots of a light of
/// any colour: dark on every sheet, or its light would not be seen.
pub const GLASS: Color32 = Color32::from_rgb(12, 14, 18);

/// The light of a dot of a display that makes its own, `brightness` from 0 to 1 of its
/// strongest. (Even its weakest is plainly seen in a room: this is how it looks, not a
/// measure.)
pub fn screen_light([r, g, b]: [u8; 3], brightness: f32) -> Color32 {
    let seen = 0.35 + 0.65 * brightness.clamp(0.0, 1.0).sqrt();
    color::mix(GLASS, Color32::from_rgb(r, g, b), seen)
}

/// A light of one colour, driven with `level` of 255, as an eye sees it. (Its colour is already
/// that of a picture.)
pub fn one_color_light([r, g, b]: [u8; 3], level: u8) -> Color32 {
    let seen = (f32::from(level) / 255.0).powf(1.0 / 2.2);
    color::mix(GLASS, Color32::from_rgb(r, g, b), seen)
}

/// A light driven with this much red, green and blue, as an eye sees it: the driver's numbers
/// are in proportion to the light, and a picture's are not.
pub fn pixel_light(color: [u8; 3]) -> Color32 {
    let [r, g, b] = color.map(|c| (f32::from(c) / 255.0).powf(1.0 / 2.2));
    let on = |glass: u8, light: f32| glass.max((255.0 * light).round() as u8);
    Color32::from_rgb(on(GLASS.r(), r), on(GLASS.g(), g), on(GLASS.b(), b))
}

/// `color` as a text on a key lit in it: `color` itself, or as much darker or lighter as
/// it takes to read there.
pub fn on_lit(colors: &Palette, color: Color32, fill: f32) -> Color32 {
    let behind = color::mix(colors.chrome, color, fill);
    color::readable(color, &[(behind, 4.5)])
}

/// `color` as a text on the sheet, or on an instrument's screen: a trace's colour is
/// chosen for its line, which needs less contrast.
pub fn on_sheet(colors: &Palette, color: Color32) -> Color32 {
    color::readable(color, &[(colors.sheet, 4.5)])
}

/// The text of a mark filled with `fill`: the sheet's colour, or black or white where that
/// does not read.
pub fn on_mark(colors: &Palette, fill: Color32) -> Color32 {
    if color::contrast(colors.sheet, fill) >= 4.5 {
        colors.sheet
    } else {
        mark_on(fill)
    }
}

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

/// The window's style: egui's dark or light style in the colours of `colors`, with room
/// enough to aim at (rows and buttons at least 28 points high).
pub fn style(colors: &Palette) -> egui::Style {
    let light = is_light(colors.chrome);
    let mut style = egui::Style {
        visuals: if light {
            egui::Visuals::light()
        } else {
            egui::Visuals::dark()
        },
        ..egui::Style::default()
    };
    // On light surfaces a shadow as dark as on navy would be a smudge.
    let shade = |alpha: u8| Color32::from_black_alpha(if light { alpha / 3 } else { alpha });
    let v = &mut style.visuals;
    v.panel_fill = colors.chrome;
    v.window_fill = colors.raised;
    v.window_stroke = Stroke::new(1.0, colors.field_line);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: shade(110),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 16,
        spread: 0,
        color: shade(90),
    };
    v.extreme_bg_color = colors.sheet;
    v.text_edit_bg_color = Some(colors.sheet);
    v.faint_bg_color = colors.raised;
    v.code_bg_color = colors.sheet;
    v.hyperlink_color = colors.told;
    v.warn_fg_color = colors.warn;
    v.error_fg_color = colors.error;
    v.weak_text_color = Some(colors.weak);
    v.selection.bg_fill = colors.touch_tint;
    v.selection.stroke = Stroke::new(1.5, colors.touch);
    v.widgets.noninteractive = widget(colors.chrome, colors.line, colors.text);
    v.widgets.inactive = widget(colors.raised, colors.field_line, colors.text);
    v.widgets.hovered = widget(colors.raised_hover, colors.weak, colors.text);
    v.widgets.active = widget(colors.raised_active, colors.touch, colors.strong);
    v.widgets.open = widget(colors.raised_hover, colors.field_line, colors.text);
    v.text_cursor.stroke = Stroke::new(2.0, colors.touch);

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

/// Puts SimF's own look on `ctx`: its fonts and its colours.
pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    wear(ctx, SIMF, SIMF, false);
}

/// Dresses `ctx` in the colours of `window`, with those of `screen` on the instruments'
/// screens, from this frame on. The window's own frame is dark or light as `window` is,
/// or as the system's with `as_system`.
pub fn wear(ctx: &egui::Context, window: Palette, screen: Palette, as_system: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, Worn { window, screen }));
    // The same style for both: the window wears `window` whatever the system says.
    let style = Arc::new(style(&window));
    ctx.set_style_of(Theme::Dark, style.clone());
    ctx.set_style_of(Theme::Light, style);
    ctx.set_theme(if as_system {
        ThemePreference::System
    } else if is_light(window.chrome) {
        ThemePreference::Light
    } else {
        ThemePreference::Dark
    });
}

/// The colour of an oscilloscope's channel `k`: in SimF's own theme A cyan, B yellow, C
/// pink, D green.
pub fn channel_color(colors: &Palette, k: usize) -> Color32 {
    colors.traces[k % colors.traces.len()]
}

/// The button a dialog or a pane is for: in the main button's colour, its name in bold.
pub fn main_button(colors: &Palette, name: &str) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(name)
            .font(bold_font(14.5))
            .color(colors.on_button),
    )
    .fill(colors.button)
}

/// `under` seen through a colour on it, both multiplied by their opacity already, as a graphics
/// card mixes them.
pub(crate) fn over(under: Color32, [r, g, b, a]: [f32; 4]) -> Color32 {
    let rest = 1.0 - a / 255.0;
    let [ur, ug, ub, ua] = under.to_array().map(|c| f32::from(c) * rest);
    let c = |top: f32, below: f32| (top + below).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_premultiplied(c(r, ur), c(g, ug), c(b, ub), c(a, ua))
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::color::{Oklab, contrast, light};

    /// The colours of the window before there were themes, copied by hand from its last
    /// version without them (commit 6da9961, `theme.rs`). SimF's own theme never moves
    /// from them.
    const AS_IT_WAS: [(&str, u32); 45] = [
        ("sheet", 0x0C1017),
        ("chrome", 0x131922),
        ("raised", 0x1B2330),
        ("raised_hover", 0x242F40),
        ("raised_active", 0x2E3B50),
        ("line", 0x273142),
        ("field_line", 0x2C3748),
        ("grid", 0x263142),
        ("text", 0xE8EDF4),
        ("weak", 0x93A0B4),
        ("strong", 0xFFFFFF),
        ("ink", 0xDDE5EF),
        ("wire", 0xA9B6C8),
        ("net_label", 0xA6C4EE),
        ("touch", 0xFD9222),
        ("button", 0xFD9222),
        ("button_deep", 0xFC6A07),
        ("on_button", 0x0C1017),
        ("touch_tint", 0x3A2814),
        ("told", 0x00EDFC),
        ("current", 0x7CB8FF),
        ("warn", 0xFFD45C),
        ("error", 0xFF6B81),
        ("running", 0x4CD964),
        ("code_keyword", 0xB39DFF),
        ("code_type", 0x5EA8FF),
        ("code_function", 0xA6E3F2),
        ("code_string", 0x8CF07A),
        ("code_number", 0xFF9B6A),
        ("code_directive", 0xFF7ED1),
        ("code_line", 0x131A24),
        ("code_match", 0x7A4A12),
        ("code_matches", 0x3A2F1C),
        ("code_error_line", 0x24151C),
        ("code_error_tag", 0x3E1C27),
        ("code_warn_line", 0x211D14),
        ("code_warn_tag", 0x382E17),
        ("trace_1", 0x00EDFC),
        ("trace_2", 0xFFD45C),
        ("trace_3", 0xFF7ED1),
        ("trace_4", 0x8CF07A),
        ("trace_5", 0xB39DFF),
        ("trace_6", 0xFF9B6A),
        ("trace_7", 0x5EA8FF),
        ("trace_8", 0xF2F5F8),
    ];

    #[test]
    fn simf_s_own_theme_is_the_window_as_it_was() {
        assert_eq!(BUILT_IN[0].id, "simf");
        for (role, (key, was)) in ROLES.iter().zip(AS_IT_WAS) {
            assert_eq!(role.key, key);
            let is = (role.get)(&BUILT_IN[0].palette);
            assert_eq!(hex(is), format!("#{was:06X}"), "{key}");
        }
        assert_eq!(ROLES.len(), AS_IT_WAS.len());
        // And it is what a window wears unasked.
        assert_eq!(of(&egui::Context::default()), SIMF);
        assert_eq!(screen(&egui::Context::default()), SIMF);
    }

    #[test]
    fn every_theme_of_simf_s_is_easy_to_read() {
        for theme in &BUILT_IN {
            let hard = custom::faults(&theme.palette, theme.text_contrast);
            let hard: Vec<String> = hard.iter().map(Fault::text).collect();
            assert!(hard.is_empty(), "{}: {hard:#?}", theme.name);
            // In these themes what is on the sheet would read on the panels too.
            for key in ["wire", "net_label", "current"] {
                let color = (role(key).unwrap().get)(&theme.palette);
                let p = &theme.palette;
                for surface in [p.sheet, p.chrome, p.raised, p.raised_hover] {
                    let ratio = contrast(color, surface);
                    assert!(
                        ratio >= theme.text_contrast,
                        "{}: {key}: {ratio:.2}",
                        theme.name
                    );
                }
            }
            for color in &theme.palette.traces {
                let p = &theme.palette;
                let (text, mark) = (on_sheet(p, *color), on_mark(p, *color));
                assert!(contrast(text, p.sheet) >= 4.5 && contrast(mark, *color) >= 4.5);
                if theme.id == "simf" {
                    assert_eq!((text, mark), (*color, p.sheet));
                }
            }
            // The keys lit in a channel's colour, or in that of what you touch.
            let p = &theme.palette;
            for color in p.traces[..4]
                .iter()
                .chain([&p.touch, &p.told, &p.running, &p.error])
            {
                for fill in [0.15, 0.22] {
                    let text = on_lit(p, *color, fill);
                    let ratio = contrast(text, color::mix(p.chrome, *color, fill));
                    assert!(ratio >= 4.5, "{}: {color:?}: {ratio:.2}", theme.name);
                    if theme.id == "simf" {
                        assert_eq!(text, *color, "SimF's own does not change");
                    }
                }
            }
            // The one match Find is on is brighter, to stand out, at the cost of contrast.
            let p = &theme.palette;
            let least = if theme.text_contrast >= 7.0 { 4.5 } else { 2.8 };
            for (key, text) in ROLES
                .iter()
                .filter(|r| {
                    ["text", "weak"].contains(&r.key)
                        || (r.key.starts_with("code_")
                            && !["_line", "_tag", "_match", "_matches"]
                                .iter()
                                .any(|e| r.key.ends_with(e)))
                })
                .map(|r| (r.key, (r.get)(p)))
            {
                let ratio = contrast(text, p.code_match);
                assert!(
                    ratio >= least,
                    "{}: {key} on the match: {ratio:.2}",
                    theme.name
                );
            }
        }
        assert_eq!(built_in("high-contrast").unwrap().text_contrast, 7.0);
    }

    #[test]
    fn warnings_and_what_you_touch_differ_in_lightness() {
        // Told apart without relying on hue: at least 1.3:1 between them.
        for theme in &BUILT_IN {
            let p = &theme.palette;
            for (a, b, what) in [
                (p.warn, p.touch, "warnings and what you touch"),
                (p.told, p.current, "voltages and currents"),
            ] {
                let ratio = contrast(a, b);
                assert!(ratio >= 1.3, "{}: {what}: {ratio:.2}:1", theme.name);
            }
        }
    }

    /// `c` as someone sees it who lacks one kind of cone (severity 1): G. M. Machado,
    /// M. M. Oliveira and L. A. F. Fernandes, "A Physiologically-based Model for
    /// Simulation of Color Vision Deficiency" (IEEE TVCG 15(6), 2009), the matrices of
    /// Table 1 as published on the authors' page. Neither says whether they are for
    /// light or for encoded channels, so both are tried.
    fn without_a_cone(c: Color32, m: &[f32; 9], of_light: bool) -> [f32; 3] {
        let v = if of_light {
            light(c)
        } else {
            [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0)
        };
        let seen: [f32; 3] =
            std::array::from_fn(|i| (0..3).map(|j| m[3 * i + j] * v[j]).sum::<f32>());
        let seen = seen.map(|v| v.clamp(0.0, 1.0));
        if of_light {
            seen
        } else {
            let [r, g, b] = seen.map(|v| (v * 255.0).round() as u8);
            light(Color32::from_rgb(r, g, b))
        }
    }

    const PROTANOPIA: [f32; 9] = [
        0.152_286, 1.052_583, -0.204_868, 0.114_503, 0.786_281, 0.099_216, -0.003_882, -0.048_116,
        1.051_998,
    ];
    const DEUTERANOPIA: [f32; 9] = [
        0.367_322, 0.860_646, -0.227_968, 0.280_085, 0.672_501, 0.047_413, -0.011_820, 0.042_940,
        0.968_881,
    ];
    const TRITANOPIA: [f32; 9] = [
        1.255_528, -0.076_749, -0.178_779, -0.078_411, 0.930_809, 0.147_602, 0.004_733, 0.691_367,
        0.303_900,
    ];

    /// How far apart each two of `traces` look to whom they look most alike, as (first,
    /// second, distance), counted from 1: a distance in Oklab.
    fn apart(traces: &[Color32]) -> Vec<(usize, usize, f32)> {
        let mut views = vec![traces.iter().map(|c| light(*c)).collect::<Vec<_>>()];
        for matrix in [PROTANOPIA, DEUTERANOPIA, TRITANOPIA] {
            for of_light in [true, false] {
                let seen = traces.iter().map(|c| without_a_cone(*c, &matrix, of_light));
                views.push(seen.collect());
            }
        }
        let mut pairs = Vec::new();
        for i in 0..traces.len() {
            for j in i + 1..traces.len() {
                let least = views.iter().map(|seen| {
                    let (a, b) = (Oklab::of_light(seen[i]), Oklab::of_light(seen[j]));
                    ((a.l - b.l).powi(2) + (a.a - b.a).powi(2) + (a.b - b.b).powi(2)).sqrt()
                });
                pairs.push((i + 1, j + 1, least.fold(f32::INFINITY, f32::min)));
            }
        }
        pairs
    }

    #[test]
    fn the_traces_are_told_apart_without_a_cone_too() {
        for theme in &BUILT_IN {
            for (i, j, apart) in apart(&theme.palette.traces) {
                // An oscilloscope's four channels are the furthest apart.
                let need = if j <= 4 { 0.035 } else { 0.03 };
                // SimF's own colours stay as they always were, and in them these look
                // alike to some.
                let alike = theme.id == "simf" && ALIKE_IN_SIMF.contains(&(i, j));
                assert_eq!(
                    apart < need,
                    alike,
                    "{}: {i} and {j}: {apart:.3}",
                    theme.name
                );
            }
        }
    }
    const ALIKE_IN_SIMF: [(usize, usize); 2] = [(1, 5), (5, 7)];

    #[test]
    fn a_glow_fades_smoothly_to_nothing_and_is_as_bright_as_its_part() {
        let light = Color32::from_rgb(232, 35, 30);
        for theme in &BUILT_IN {
            let alpha = |brightness: f32, out: f32| {
                i32::from(glow(&theme.palette, light, brightness, out).a())
            };
            assert_eq!(alpha(1.0, 0.0), 230, "nine tenths of 255");
            assert_eq!(alpha(0.5, 0.0), 115);
            assert_eq!(alpha(1.0, 1.0), 0);
            // No step an eye takes for a ring: always down, never by much.
            for k in 0..100 {
                let fall = alpha(1.0, k as f32 / 100.0) - alpha(1.0, (k + 1) as f32 / 100.0);
                assert!((0..=5).contains(&fall), "{}: {k}: {fall}", theme.id);
            }
        }
    }

    #[test]
    fn the_window_s_style_is_light_for_a_light_theme() {
        let ctx = egui::Context::default();
        for theme in &BUILT_IN {
            wear(&ctx, theme.palette, SIMF, false);
            let light = theme.id == "simf-light";
            let expected = if light {
                ThemePreference::Light
            } else {
                ThemePreference::Dark
            };
            assert_eq!(
                ctx.options(|o| o.theme_preference),
                expected,
                "{}",
                theme.id
            );
            for slot in [Theme::Dark, Theme::Light] {
                let visuals = ctx.style_of(slot).visuals.clone();
                assert_eq!(visuals.dark_mode, !light, "{}", theme.id);
                assert_eq!(visuals.panel_fill, theme.palette.chrome);
                assert_eq!(visuals.extreme_bg_color, theme.palette.sheet);
            }
            assert_eq!((of(&ctx), screen(&ctx)), (theme.palette, SIMF));
        }
        wear(&ctx, SIMF, SIMF, true);
        assert_eq!(ctx.options(|o| o.theme_preference), ThemePreference::System);
    }

    /// A colour is written in the theme's files only: elsewhere it would stay as it is
    /// in every theme.
    #[test]
    fn no_other_module_writes_a_colour() {
        fn files(dir: &std::path::Path, into: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files(&path, into);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    into.push(path);
                }
            }
        }
        /// What makes a colour. (Transparent and "the text's own" are not colours.)
        const MAKES: [&str; 5] = ["Color32::", "Rgba::", "Hsva::", "from_gray(", "hex_color!"];
        const NONE: [&str; 2] = ["Color32::TRANSPARENT", "Color32::PLACEHOLDER"];
        /// A part's own light, by its component file: its glow, a lit shape, a lit lamp.
        const LIGHT: [&str; 2] = [
            "let color = Color32::from_rgb(r, g, b);",
            "Some(&[r, g, b]) => Color32::from_rgb(r, g, b)",
        ];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut all = Vec::new();
        files(&src, &mut all);
        assert!(all.len() > 30, "the source is read");
        let mut lights = 0;
        for path in all {
            let name = path
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if name.starts_with("theme") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            // A file's tests are at its end, and may use any colour.
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
            for (k, line) in code.lines().enumerate() {
                let mut rest = line.to_string();
                for none in NONE {
                    rest = rest.replace(none, "");
                }
                if LIGHT.iter().any(|l| rest.contains(l)) {
                    lights += 1;
                    continue;
                }
                assert!(
                    !MAKES.iter().any(|m| rest.contains(m)),
                    "{name}:{}: a colour of its own: {line}",
                    k + 1
                );
            }
        }
        assert_eq!(lights, 3);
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
}
