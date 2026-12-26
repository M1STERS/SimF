//! The themes SimF ships, and those a user makes: a theme of SimF's with some colours
//! changed. The user sets a few main colours; the others follow from them, each keeping
//! the place it has beside them in the theme it started from.

use std::collections::BTreeMap;

use eframe::egui::Color32;

use super::color::{Oklab, contrast, readable};
use super::palette::{BLUEPRINT, GRAPHITE, HIGH_CONTRAST, Palette, ROLES, Role, SIMF, SIMF_LIGHT};

/// A theme that comes with SimF.
#[derive(Debug)]
pub struct BuiltIn {
    /// Its name in the settings and in a theme file.
    pub id: &'static str,
    pub name: &'static str,
    /// What it looks like, in a few words.
    pub about: &'static str,
    pub palette: Palette,
    /// The least contrast of its texts: WCAG 2.2's 4.5 (AA) or 7 (AAA).
    pub text_contrast: f32,
}

/// The themes that come with SimF, its own look first.
pub static BUILT_IN: [BuiltIn; 5] = [
    BuiltIn {
        id: "simf",
        name: "SimF",
        about: "Navy, with orange and cyan",
        palette: SIMF,
        text_contrast: 4.5,
    },
    BuiltIn {
        id: "simf-light",
        name: "SimF Light",
        about: "A white sheet",
        palette: SIMF_LIGHT,
        text_contrast: 4.5,
    },
    BuiltIn {
        id: "blueprint",
        name: "Blueprint",
        about: "Pale lines on deep blue",
        palette: BLUEPRINT,
        text_contrast: 4.5,
    },
    BuiltIn {
        id: "graphite",
        name: "Graphite",
        about: "Neutral greys",
        palette: GRAPHITE,
        text_contrast: 4.5,
    },
    BuiltIn {
        id: "high-contrast",
        name: "High contrast",
        about: "Black, white and few strong colours",
        palette: HIGH_CONTRAST,
        text_contrast: 7.0,
    },
];

/// The theme of SimF's named `id`.
pub fn built_in(id: &str) -> Option<&'static BuiltIn> {
    BUILT_IN.iter().find(|b| b.id == id)
}

/// The colour called `key` in theme files.
pub fn role(key: &str) -> Option<&'static Role> {
    ROLES.iter().find(|r| r.key == key)
}

fn get(palette: &Palette, key: &str) -> Color32 {
    (role(key).expect("a colour of a palette").get)(palette)
}

/// The colours a user sets first; the others follow from them.
pub const MAIN: [&str; 12] = [
    "sheet", "chrome", "grid", "text", "ink", "wire", "touch", "told", "current", "warn", "error",
    "running",
];

/// How a colour that is not set follows from others.
enum From {
    /// It stays (and is made readable).
    Same,
    /// As much lighter or darker than this one as in the theme it started from; the other
    /// way round once this one goes from dark to light or back.
    Beside(&'static str),
    /// It changes as this one does.
    With(&'static str),
    /// Between a surface and a colour laid thinly over it.
    Tint(&'static str, &'static str),
}

/// The colours that are not [`MAIN`], each after those it follows from.
const DERIVED: &[(&str, From)] = &[
    ("raised", From::Beside("chrome")),
    ("raised_hover", From::Beside("chrome")),
    ("raised_active", From::Beside("chrome")),
    ("line", From::Beside("chrome")),
    ("field_line", From::Beside("chrome")),
    ("weak", From::Beside("text")),
    ("strong", From::Beside("text")),
    ("net_label", From::With("wire")),
    ("button", From::With("touch")),
    ("button_deep", From::With("button")),
    ("on_button", From::Same),
    ("touch_tint", From::Tint("chrome", "touch")),
    ("code_line", From::Beside("sheet")),
    ("code_match", From::Tint("sheet", "touch")),
    ("code_matches", From::Tint("sheet", "touch")),
    ("code_error_line", From::Tint("sheet", "error")),
    ("code_error_tag", From::Tint("sheet", "error")),
    ("code_warn_line", From::Tint("sheet", "warn")),
    ("code_warn_tag", From::Tint("sheet", "warn")),
    ("code_keyword", From::Same),
    ("code_type", From::Same),
    ("code_function", From::Same),
    ("code_string", From::Same),
    ("code_number", From::Same),
    ("code_directive", From::Same),
    ("trace_1", From::With("told")),
    ("trace_2", From::Same),
    ("trace_3", From::Same),
    ("trace_4", From::Same),
    ("trace_5", From::Same),
    ("trace_6", From::Same),
    ("trace_7", From::Same),
    ("trace_8", From::Same),
];

/// The surfaces every text may lie on.
const SURFACES: &[&str] = &["sheet", "chrome", "raised", "raised_hover"];
const TRACES: &[&str] = &[
    "trace_1", "trace_2", "trace_3", "trace_4", "trace_5", "trace_6", "trace_7", "trace_8",
];

/// WCAG 2.2's least contrast of a line that says something (1.4.11).
const LINE_CONTRAST: f32 = 3.0;

/// The contrast something needs on what it lies on.
#[derive(Clone, Copy)]
enum Need {
    /// The theme's for texts.
    Text,
    /// [`LINE_CONTRAST`].
    Line,
    /// The one match Find is on: brighter than the others, to stand out, at the cost of
    /// the text's contrast there.
    Match,
}

impl Need {
    fn contrast(self, text_contrast: f32) -> f32 {
        match self {
            Need::Text => text_contrast,
            Need::Line => LINE_CONTRAST,
            Need::Match if text_contrast >= 7.0 => 4.5,
            Need::Match => 2.8,
        }
    }
}

/// The texts of the Code tab.
const CODE: &[&str] = &[
    "text",
    "weak",
    "code_keyword",
    "code_type",
    "code_function",
    "code_string",
    "code_number",
    "code_directive",
];

/// Which colours lie on which, and what they need there.
const READS: [(&[&str], &[&str], Need); 11] = [
    (
        &[
            "text", "weak", "strong", "ink", "touch", "told", "warn", "error", "running",
        ],
        SURFACES,
        Need::Text,
    ),
    // Drawn on the sheet only.
    (&["net_label", "current"], &["sheet"], Need::Text),
    (&["wire"], &["sheet"], Need::Line),
    // What is chosen: a tool, a part in the list, a tab.
    (
        &["text", "weak", "ink", "touch"],
        &["touch_tint"],
        Need::Text,
    ),
    (&["on_button"], &["button", "button_deep"], Need::Text),
    (
        CODE,
        &[
            "sheet",
            "touch_tint",
            "code_line",
            "code_matches",
            "code_error_line",
            "code_warn_line",
        ],
        Need::Text,
    ),
    (
        &["error"],
        &["code_error_line", "code_error_tag"],
        Need::Text,
    ),
    (&["warn"], &["code_warn_line", "code_warn_tag"], Need::Text),
    (CODE, &["code_match"], Need::Match),
    // A button being pressed.
    (&["strong"], &["raised_active"], Need::Text),
    (TRACES, &["sheet"], Need::Line),
];

/// What `key` lies on in `palette`, and the contrast it needs on each.
fn lies_on(palette: &Palette, key: &str, text_contrast: f32) -> Vec<(&'static str, Color32, f32)> {
    let mut on: Vec<(&'static str, Color32, f32)> = Vec::new();
    for (_, surfaces, need) in READS.iter().filter(|(keys, ..)| keys.contains(&key)) {
        for &surface in *surfaces {
            if on.iter().all(|(known, ..)| *known != surface) {
                on.push((surface, get(palette, surface), need.contrast(text_contrast)));
            }
        }
    }
    on
}

/// [`lies_on`] for [`readable`].
fn surfaces(palette: &Palette, key: &str, text_contrast: f32) -> Vec<(Color32, f32)> {
    let on = lies_on(palette, key, text_contrast);
    on.into_iter().map(|(_, c, need)| (c, need)).collect()
}

/// A colour that is hard to read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fault {
    /// The colour.
    pub key: &'static str,
    /// Where it is hardest to read.
    pub on: &'static str,
    /// Its contrast there.
    pub ratio: f32,
    /// The contrast it needs.
    pub need: f32,
}

impl Fault {
    /// What is wrong, for people: `Wires on Sheet: 2.1 to 1, hard to read`.
    pub fn text(&self) -> String {
        let title = |key| role(key).map_or(key, |r| r.title);
        // Rounded down: 4.49 is not shown as the 4.5 it misses.
        let ratio = (self.ratio * 10.0).floor() / 10.0;
        format!(
            "\u{201c}{}\u{201d} on \u{201c}{}\u{201d}: {ratio:.1} to 1, hard to read (from {} up is easy)",
            title(self.key),
            title(self.on),
            self.need
        )
    }
}

/// The colours of `palette` that are hard to read, each where it is worst: texts under
/// `text_contrast`, traces under 3 to 1.
pub fn faults(palette: &Palette, text_contrast: f32) -> Vec<Fault> {
    let mut found = Vec::new();
    for role in ROLES {
        let color = (role.get)(palette);
        let worst = lies_on(palette, role.key, text_contrast)
            .into_iter()
            .map(|(on, surface, need)| (on, contrast(color, surface), need))
            .min_by(|a, b| (a.1 / a.2).total_cmp(&(b.1 / b.2)));
        if let Some((on, ratio, need)) = worst
            && ratio < need
        {
            found.push(Fault {
                key: role.key,
                on,
                ratio,
                need,
            });
        }
    }
    found
}

/// A theme a user made: one of SimF's, with some colours of their own.
#[derive(Debug, Clone)]
pub struct Custom {
    pub name: String,
    base: &'static BuiltIn,
    /// The colours set, by their names in theme files.
    set: BTreeMap<&'static str, Color32>,
    /// What a newer SimF wrote in its file and this one does not know: written back.
    pub(super) unknown: toml::Table,
}

impl PartialEq for Custom {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.base.id == other.base.id
            && self.set == other.set
            && self.unknown == other.unknown
    }
}

impl Custom {
    pub fn new(name: &str, base: &'static BuiltIn) -> Self {
        Self {
            name: name.into(),
            base,
            set: BTreeMap::new(),
            unknown: toml::Table::new(),
        }
    }

    /// The same colours under the name `name`.
    pub fn named(&self, name: &str) -> Self {
        Self {
            name: name.into(),
            ..self.clone()
        }
    }

    /// The theme of SimF's it started from.
    pub fn base(&self) -> &'static BuiltIn {
        self.base
    }

    /// Whether the user set the colour `key` (else it follows from the others).
    pub fn is_set(&self, key: &str) -> bool {
        self.set.contains_key(key)
    }

    /// The colours set, in the order the window lists them.
    pub fn colors(&self) -> impl Iterator<Item = (&'static str, Color32)> + '_ {
        ROLES
            .iter()
            .filter_map(|r| self.set.get(r.key).map(|c| (r.key, *c)))
    }

    /// Sets the colour `key`; one there is not is left out.
    pub fn set(&mut self, key: &str, color: Color32) {
        if let Some(role) = role(key) {
            self.set.insert(role.key, color);
        }
    }

    /// Lets the colour `key` follow from the others again.
    pub fn unset(&mut self, key: &str) {
        self.set.remove(key);
    }

    /// Lets every colour be the base's again.
    pub fn reset(&mut self) {
        self.set.clear();
    }

    /// Its colours: those set, and the others from them.
    pub fn palette(&self) -> Palette {
        let base = &self.base.palette;
        let mut palette = *base;
        for (key, color) in &self.set {
            (role(key).expect("only a palette's colours are set").set)(&mut palette, *color);
        }
        let free = || {
            DERIVED
                .iter()
                .filter(|(key, _)| !self.set.contains_key(key))
        };
        for (key, from) in free() {
            let color = follow(base, &palette, key, from);
            (role(key).expect("a palette's colour").set)(&mut palette, color);
        }
        // Then what is read, once what it lies on is known.
        for (key, _) in free() {
            let on = surfaces(&palette, key, self.base.text_contrast);
            if !on.is_empty() {
                let color = readable(get(&palette, key), &on);
                (role(key).expect("a palette's colour").set)(&mut palette, color);
            }
        }
        palette
    }

    /// The colours hard to read in it.
    pub fn faults(&self) -> Vec<Fault> {
        faults(&self.palette(), self.base.text_contrast)
    }

    /// Changes only the lightness of the colour `key` until it reads on all it lies on.
    /// False if no lightness does (what it lies on is too different): it is left as it was.
    pub fn fix(&mut self, key: &str) -> bool {
        let palette = self.palette();
        let on = surfaces(&palette, key, self.base.text_contrast);
        let color = readable(get(&palette, key), &on);
        let reads = super::color::reads(color, &on) >= 1.0;
        if reads {
            self.set(key, color);
        }
        reads
    }
}

impl Custom {
    /// [`Custom::fix`] for every colour that is hard to read. A colour put right can move
    /// those that follow from it (a tint), so they are looked at again. Those no lightness
    /// puts right are left, and returned.
    pub fn fix_all(&mut self) -> Vec<&'static str> {
        const ROUNDS: usize = 8;
        let mut stuck = Vec::new();
        for _ in 0..ROUNDS {
            let faults = self.faults();
            stuck = faults.iter().map(|f| f.key).collect();
            let mut moved = false;
            for key in faults.iter().map(|f| f.key) {
                moved |= self.fix(key);
            }
            if !moved {
                break;
            }
        }
        stuck
    }
}

/// Whether a surface or a text is a light one: nearer to white than to black.
pub fn is_light(c: Color32) -> bool {
    contrast(c, Color32::BLACK) > contrast(c, Color32::WHITE)
}

/// The colour `key` where the main colours are those of `now` and not of `base`.
fn follow(base: &Palette, now: &Palette, key: &str, from: &From) -> Color32 {
    let was = get(base, key);
    let lab = |c| Oklab::of(c);
    match *from {
        From::Same => was,
        From::Beside(parent) | From::With(parent) => {
            let (p0, p) = (get(base, parent), get(now, parent));
            if p0 == p {
                return was;
            }
            let turned = matches!(from, From::Beside(_)) && is_light(p0) != is_light(p);
            let (was, p0, p) = (lab(was), lab(p0), lab(p));
            let step = if turned { p0.l - was.l } else { was.l - p0.l };
            Oklab {
                l: p.l + step,
                a: p.a + was.a - p0.a,
                b: p.b + was.b - p0.b,
            }
            .color()
        }
        From::Tint(surface, over) => {
            let (s0, s) = (get(base, surface), get(now, surface));
            let (o0, o) = (get(base, over), get(now, over));
            if s0 == s && o0 == o {
                return was;
            }
            // How much of it is laid over the surface, in the theme it started from.
            let (was, s0, o0) = (lab(was), lab(s0), lab(o0));
            let (dl, da, db) = (o0.l - s0.l, o0.a - s0.a, o0.b - s0.b);
            let along = (was.l - s0.l) * dl + (was.a - s0.a) * da + (was.b - s0.b) * db;
            let part = (along / (dl * dl + da * da + db * db).max(1e-6)).clamp(0.0, 1.0);
            let (s, o) = (lab(s), lab(o));
            Oklab {
                l: s.l + part * (o.l - s.l),
                a: s.a + part * (o.a - s.a),
                b: s.b + part * (o.b - s.b),
            }
            .color()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(hex: u32) -> Color32 {
        super::super::palette::rgb(hex)
    }

    #[test]
    fn every_colour_is_a_main_one_or_follows_from_others() {
        let mut known: Vec<&str> = MAIN.to_vec();
        for (key, from) in DERIVED {
            let parents = match from {
                From::Same => vec![],
                From::Beside(p) | From::With(p) => vec![*p],
                From::Tint(a, b) => vec![*a, *b],
            };
            for parent in parents {
                assert!(
                    known.contains(&parent),
                    "{key} before {parent}, which it follows"
                );
            }
            assert!(!known.contains(key), "{key} twice");
            known.push(key);
        }
        assert_eq!(known.len(), ROLES.len());
        for role in ROLES {
            assert!(known.contains(&role.key), "{} is nowhere", role.key);
        }
        for (keys, on, _) in READS {
            for key in keys.iter().chain(on) {
                assert!(role(key).is_some(), "there is no colour {key}");
            }
        }
    }

    #[test]
    fn a_theme_with_nothing_set_is_the_one_it_started_from() {
        for base in &BUILT_IN {
            let mut theme = Custom::new("A copy", base);
            assert_eq!(theme.palette(), base.palette, "{}", base.id);
            // Setting a main colour to what it is changes nothing either.
            for key in MAIN {
                theme.set(key, get(&base.palette, key));
            }
            assert_eq!(theme.palette(), base.palette, "{}", base.id);
        }
    }

    #[test]
    fn the_other_colours_follow_a_main_one() {
        let mut theme = Custom::new("Green", &BUILT_IN[0]);
        let green = rgb(0x5BE37D);
        theme.set("touch", green);
        let now = theme.palette();
        // In SimF's theme the main button is the colour of what you touch: here too.
        assert_eq!((now.touch, now.button), (green, green));
        // The tint behind what is chosen was orange: it turns green, and stays dark.
        assert!(
            now.touch_tint.g() > now.touch_tint.r(),
            "{:?}",
            now.touch_tint
        );
        assert!(!is_light(now.touch_tint));
        // What does not follow from it stays.
        assert_eq!(
            (now.sheet, now.raised, now.told),
            (SIMF.sheet, SIMF.raised, SIMF.told)
        );
        // One set keeps its colour, and goes back.
        theme.set("button", rgb(0xABCDEF));
        assert_eq!(theme.palette().button, rgb(0xABCDEF));
        theme.unset("button");
        assert_eq!(theme.palette(), now);
        theme.reset();
        assert_eq!(theme.palette(), SIMF);
    }

    #[test]
    fn a_dark_theme_turned_light_keeps_its_order() {
        let mut theme = Custom::new("White", &BUILT_IN[0]);
        for (key, color) in [
            ("sheet", 0xFFFFFF),
            ("chrome", 0xF2F4F7),
            ("text", 0x18202C),
            ("ink", 0x1F2A3A),
            ("wire", 0x46546A),
        ] {
            theme.set(key, rgb(color));
        }
        let now = theme.palette();
        // Buttons stand out from the panels by being darker, now that these are light.
        for raised in [now.raised, now.raised_hover, now.line] {
            assert!(is_light(raised), "{raised:?}");
            assert!(contrast(raised, Color32::BLACK) < contrast(now.chrome, Color32::BLACK));
        }
        // Secondary text is between the text and the panels, and every colour that
        // follows was made to read.
        assert!(contrast(now.weak, now.chrome) < contrast(now.text, now.chrome));
        let left: Vec<_> = theme.faults().iter().map(|f| f.key).collect();
        for key in &left {
            assert!(MAIN.contains(key), "{key} follows, and is hard to read");
        }
        // The bright cyan on white is one the user is told of.
        assert!(left.contains(&"told"), "{left:?}");
        for key in left {
            assert!(theme.fix(key), "{key}");
        }
        assert_eq!(theme.faults(), []);
    }

    #[test]
    fn what_is_hard_to_read_is_told_with_its_numbers() {
        let mut theme = Custom::new("Dim", &BUILT_IN[0]);
        assert_eq!(theme.faults(), []);
        theme.set("wire", rgb(0x444444));
        let faults = theme.faults();
        // (The net labels follow the wires, and were made readable.)
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!(
            (faults[0].key, faults[0].on, faults[0].need),
            ("wire", "sheet", 3.0)
        );
        assert_eq!(faults[0].ratio, contrast(rgb(0x444444), SIMF.sheet));
        // 0x44 = 68: light ((68/255 + 0.055)/1.055)^2.4 = 0.0578. The sheet 0C1017: 0.0050.
        // (0.0578 + 0.05)/(0.0050 + 0.05) = 1.96.
        let text = faults[0].text();
        assert!(
            text.contains("Wires") && text.contains("1.9 to 1"),
            "{text}"
        );
        // A white sheet beside dark buttons: no text reads on both, which Fix says, and
        // it changes nothing.
        theme.set("sheet", rgb(0xFFFFFF));
        let before = theme.clone();
        assert!(!theme.fix("text"));
        assert_eq!(theme, before);
    }

    #[test]
    fn a_colour_is_hard_to_read_just_under_its_limit() {
        let grey = |v: u8| Color32::from_rgb(v, v, v);
        // The first grey that reads on SimF's sheet, and the one before it.
        for (key, need) in [("wire", 3.0), ("net_label", 4.5)] {
            let first = (0..=255)
                .find(|v| contrast(grey(*v), SIMF.sheet) >= need && *v > 0x20)
                .unwrap();
            for (v, hard) in [(first, false), (first - 1, true)] {
                let mut palette = SIMF;
                (role(key).unwrap().set)(&mut palette, grey(v));
                let found = faults(&palette, 4.5).iter().any(|f| f.key == key);
                assert_eq!(found, hard, "{key} {v}");
            }
        }
    }

    #[test]
    fn the_high_contrast_theme_keeps_its_own_measure() {
        let base = built_in("high-contrast").unwrap();
        let mut theme = Custom::new("Mine", base);
        // 5 to 1 on black: enough elsewhere, not here.
        theme.set("error", rgb(0xE0405A));
        assert!(
            theme
                .faults()
                .iter()
                .any(|f| f.key == "error" && f.need == 7.0)
        );
        assert!(theme.fix("error"));
        assert_eq!(theme.faults(), []);
    }
}
