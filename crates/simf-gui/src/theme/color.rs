//! Arithmetic on colours: WCAG's contrast, and lightness changed without the hue.

use eframe::egui::Color32;
use eframe::egui::ecolor::HsvaGamma;

/// An sRGB channel (0 to 1) as light, by WCAG 2.2's definition of relative luminance.
fn linear(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The inverse of [`linear`].
fn encoded(v: f32) -> f32 {
    if v <= 0.040_45 / 12.92 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// The colour's channels as light.
pub(super) fn light(c: Color32) -> [f32; 3] {
    [c.r(), c.g(), c.b()].map(|v| linear(f32::from(v) / 255.0))
}

/// WCAG 2.2's relative luminance: 0 for black, 1 for white.
pub fn luminance(c: Color32) -> f32 {
    let [r, g, b] = light(c);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG 2.2's contrast ratio of two colours: 1 to 21.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (x, y) = (luminance(a) + 0.05, luminance(b) + 0.05);
    x.max(y) / x.min(y)
}

/// A colour in Oklab: its lightness, then green to red and blue to yellow. The numbers
/// are those of the code in Björn Ottosson, "A perceptual color space for image
/// processing" (2020, matrices of 2021-01-25), section "Converting from linear sRGB to
/// Oklab", which its author put in the public domain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Oklab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

impl Oklab {
    pub fn of_light([r, g, b]: [f32; 3]) -> Self {
        let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        Self {
            l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        }
    }

    pub fn of(c: Color32) -> Self {
        Self::of_light(light(c))
    }

    /// The colour's channels as light: outside 0 to 1 where no screen shows it.
    fn light(self) -> [f32; 3] {
        let l = (self.l + 0.396_337_78 * self.a + 0.215_803_76 * self.b).powi(3);
        let m = (self.l - 0.105_561_346 * self.a - 0.063_854_17 * self.b).powi(3);
        let s = (self.l - 0.089_484_18 * self.a - 1.291_485_5 * self.b).powi(3);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    }

    /// The nearest colour a screen shows with this lightness and hue: paler if need be.
    pub fn color(self) -> Color32 {
        let l = self.l.clamp(0.0, 1.0);
        let at = |chroma: f32| Self {
            l,
            a: self.a * chroma,
            b: self.b * chroma,
        };
        let shown = |c: Self| c.light().iter().all(|v| (-0.0005..=1.0005).contains(v));
        let mut chroma = 1.0;
        if !shown(at(1.0)) {
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..16 {
                let mid = 0.5 * (lo + hi);
                if shown(at(mid)) { lo = mid } else { hi = mid }
            }
            chroma = lo;
        }
        let [r, g, b] = at(chroma)
            .light()
            .map(|v| (encoded(v.clamp(0.0, 1.0)) * 255.0).round() as u8);
        Color32::from_rgb(r, g, b)
    }
}

/// A colour as a picker shows it: hue, how strong and how bright, each from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

impl Hsv {
    pub fn of(c: Color32) -> Self {
        let HsvaGamma { h, s, v, .. } = HsvaGamma::from(c);
        Self { h, s, v }
    }

    pub fn color(self) -> Color32 {
        let Self { h, s, v } = self;
        HsvaGamma { h, s, v, a: 1.0 }.into()
    }
}

/// Black or white, whichever is seen better on `c`.
pub fn mark_on(c: Color32) -> Color32 {
    if contrast(c, Color32::BLACK) > contrast(c, Color32::WHITE) {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// How well `c` reads on `on`, each a surface and the contrast it needs there: 1 or more
/// where it reads on all.
pub fn reads(c: Color32, on: &[(Color32, f32)]) -> f32 {
    on.iter()
        .map(|&(surface, need)| contrast(c, surface) / need)
        .fold(f32::INFINITY, f32::min)
}

/// `c` made lighter or darker, whichever is nearer, until it has the contrast it needs on
/// each of `on`; `c` itself if it has. Where neither way reaches it (the surfaces are too
/// different), the one that comes nearest.
pub fn readable(c: Color32, on: &[(Color32, f32)]) -> Color32 {
    let mut best = (reads(c, on), c);
    if best.0 >= 1.0 {
        return c;
    }
    let from = Oklab::of(c);
    for step in 1..=200 {
        let by = step as f32 / 200.0;
        for l in [from.l + by, from.l - by] {
            if !(0.0..=1.0).contains(&l) {
                continue;
            }
            let there = Oklab { l, ..from }.color();
            let well = reads(there, on);
            if well >= 1.0 {
                return there;
            }
            if well > best.0 {
                best = (well, there);
            }
        }
    }
    best.1
}

/// `part` of `over` laid on `under`.
pub(super) fn mix(under: Color32, over: Color32, part: f32) -> Color32 {
    let at = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part).round() as u8;
    Color32::from_rgb(
        at(under.r(), over.r()),
        at(under.g(), over.g()),
        at(under.b(), over.b()),
    )
}

/// The colour as a theme file writes it: `#0C1017`.
pub fn hex(c: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
}

/// Reads `#0C1017` (or without the `#`, or the short `#ABC`).
pub fn parse_hex(text: &str) -> Option<Color32> {
    let digits = text.trim();
    let digits = digits.strip_prefix('#').unwrap_or(digits);
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let long = match digits.len() {
        6 => digits.to_string(),
        3 => digits.chars().flat_map(|c| [c, c]).collect(),
        _ => return None,
    };
    let v = u32::from_str_radix(&long, 16).ok()?;
    Some(super::palette::rgb(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_is_wcag_s() {
        assert!((contrast(Color32::WHITE, Color32::BLACK) - 21.0).abs() < 1e-4);
        assert_eq!(contrast(Color32::WHITE, Color32::WHITE), 1.0);
        // Worked by hand: #777777 is 0x77 = 119 → ((119/255 + 0.055)/1.055)^2.4 = 0.18447;
        // 1.05 / 0.23447 = 4.478, the grey known for just failing 4.5:1 on white.
        let grey = Color32::from_rgb(0x77, 0x77, 0x77);
        assert!((contrast(grey, Color32::WHITE) - 4.478).abs() < 0.001);
    }

    #[test]
    fn oklab_goes_there_and_back() {
        // White is lightness 1 with no colour, by the space's definition.
        let white = Oklab::of(Color32::WHITE);
        assert!((white.l - 1.0).abs() < 1e-3 && white.a.abs() < 1e-3 && white.b.abs() < 1e-3);
        for r in (0..=255).step_by(51) {
            for g in (0..=255).step_by(51) {
                for b in (0..=255).step_by(51) {
                    let c = Color32::from_rgb(r, g, b);
                    let back = Oklab::of(c).color();
                    for (x, y) in [(c.r(), back.r()), (c.g(), back.g()), (c.b(), back.b())] {
                        assert!(x.abs_diff(y) <= 1, "{c:?} came back as {back:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn making_a_colour_readable_moves_only_its_lightness() {
        let orange = Color32::from_rgb(0xFD, 0x92, 0x22);
        let fixed = readable(orange, &[(Color32::WHITE, 4.5)]);
        let ratio = contrast(fixed, Color32::WHITE);
        // It stops where it reads, not far beyond.
        assert!((4.5..4.75).contains(&ratio), "{ratio}");
        let (was, is) = (Oklab::of(orange), Oklab::of(fixed));
        assert!(is.l < was.l);
        let turn = was.b.atan2(was.a) - is.b.atan2(is.a);
        assert!(turn.abs() < 0.03, "the hue turned by {turn} rad");
        // Already readable: untouched, to the last bit.
        assert_eq!(readable(orange, &[(Color32::BLACK, 4.5)]), orange);
        // Impossible (21:1 against grey): the best there is, not a panic.
        let grey = Color32::from_rgb(0x77, 0x77, 0x77);
        assert_eq!(readable(orange, &[(grey, 21.0)]), Color32::BLACK);
    }

    #[test]
    fn hex_is_read_as_written() {
        let c = Color32::from_rgb(0x0C, 0x10, 0x17);
        assert_eq!(hex(c), "#0C1017");
        for text in ["#0C1017", "0c1017", " #0C1017 "] {
            assert_eq!(parse_hex(text), Some(c), "{text}");
        }
        assert_eq!(parse_hex("#fa0"), Some(Color32::from_rgb(0xFF, 0xAA, 0x00)));
        for text in [
            "", "#", "#12", "#12345", "#1234567", "#GGGGGG", "blue", "#+12345", "é12",
        ] {
            assert_eq!(parse_hex(text), None, "{text}");
        }
    }
}
