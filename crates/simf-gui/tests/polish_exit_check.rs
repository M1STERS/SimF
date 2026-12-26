//! Phase 18's exit check: in the smallest window SimF allows (800 × 500) and in each theme
//! that comes with it, from the start page to a circuit built with the pointer and the keys
//! and played, its meter reading what arithmetic by hand gives. At eight moments on the way,
//! every text the window paints is looked at: none is cut off, none has a text or a filled
//! shape over it, and each stands out from the fills under it as much as its theme promises
//! (WCAG 2.2: 4.5 to 1, and 7 to 1 in High contrast, less 0.05 for the rounding of the colours;
//! less only for what is greyed out, as WCAG allows). Lines and pictures are not looked at.
//!
//! The circuit is a divider: 9 V over 2 kΩ and 1 kΩ, the meter (ideal) across the 1 kΩ:
//! 9 V · 1 / (2 + 1) = 3 V.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use eframe::egui::{Color32, Key, Modifiers, Pos2, Rect, Shape, TextureId, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use simf_gui::appearance::Appearance;
use simf_gui::run::{ManualClock, State};
use simf_gui::{Drawer, SimfApp, Tool};
use simf_schematic::{Document, Point};

/// 800 × 500, and the border of 8 points the test's harness keeps round the window.
const SMALLEST: Vec2 = Vec2::new(816.0, 516.0);

/// The themes that come with SimF, and the least contrast each promises.
const THEMES: [(&str, f32); 5] = [
    ("simf", 4.5),
    ("simf-light", 4.5),
    ("blueprint", 4.5),
    ("graphite", 4.5),
    ("high-contrast", 7.0),
];

/// The contrast of two colours: WCAG 2.2, "contrast ratio" and "relative luminance".
fn contrast(a: Color32, b: Color32) -> f32 {
    let light = |c: Color32| {
        let part = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// A text as painted: what it says, where its ink is, what clips it, its colours.
struct Painted {
    text: String,
    ink: Rect,
    clip: Rect,
    colors: Vec<Color32>,
    /// What is under it, at its middle and near its ends.
    under: Vec<Color32>,
    elided: bool,
    /// Something nearly opaque is painted over a part of it later.
    covered: bool,
}

/// A filled shape, and what clips it.
struct Fill {
    shape: Shape,
    clip: Rect,
}

impl Fill {
    /// Its colour at `p`, if it is painted there.
    fn at(&self, p: Pos2) -> Option<Color32> {
        if !self.clip.contains(p) {
            return None;
        }
        match &self.shape {
            Shape::Rect(r) => r.rect.contains(p).then_some(r.fill),
            Shape::Circle(c) => (c.center.distance(p) < c.radius).then_some(c.fill),
            // The even-odd rule.
            Shape::Path(path) => {
                let mut inside = false;
                let n = path.points.len();
                for k in 0..n {
                    let (a, b) = (path.points[k], path.points[(k + 1) % n]);
                    if (a.y > p.y) != (b.y > p.y)
                        && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x)
                    {
                        inside = !inside;
                    }
                }
                inside.then_some(path.fill)
            }
            // The first triangle that holds the point, its corners' colours mixed.
            Shape::Mesh(m) => m.indices.as_chunks::<3>().0.iter().find_map(|t| {
                let [a, b, c] = [0, 1, 2].map(|k| m.vertices[t[k] as usize]);
                let cross = |u: Pos2, v: Pos2, w: Pos2| {
                    (v.x - u.x) * (w.y - u.y) - (v.y - u.y) * (w.x - u.x)
                };
                let whole = cross(a.pos, b.pos, c.pos);
                let parts = [
                    cross(b.pos, c.pos, p) / whole,
                    cross(c.pos, a.pos, p) / whole,
                    cross(a.pos, b.pos, p) / whole,
                ];
                (whole != 0.0 && parts.iter().all(|&v| v >= 0.0)).then(|| {
                    let mix = |k: usize| {
                        let of = |c: Color32| f32::from(c.to_array()[k]);
                        (of(a.color) * parts[0] + of(b.color) * parts[1] + of(c.color) * parts[2])
                            .round() as u8
                    };
                    Color32::from_rgba_premultiplied(mix(0), mix(1), mix(2), mix(3))
                })
            }),
            _ => None,
        }
    }
}

/// Points over a text's visible ink.
fn points(seen: Rect) -> Vec<Pos2> {
    let mut all = Vec::new();
    for x in [0.5, 0.03, 0.25, 0.75, 0.97] {
        for y in [0.5, 0.15, 0.85] {
            all.push(seen.lerp_inside(Vec2::new(x, y)));
        }
    }
    all
}

/// `top` over `under`, as the painter blends them (premultiplied).
fn over(top: Color32, under: Color32) -> Color32 {
    let rest = 1.0 - f32::from(top.a()) / 255.0;
    let mix = |t: u8, u: u8| (f32::from(t) + f32::from(u) * rest).round().min(255.0) as u8;
    Color32::from_rgb(
        mix(top.r(), under.r()),
        mix(top.g(), under.g()),
        mix(top.b(), under.b()),
    )
}

/// The texts of the last frame, and the colours under each. Lines are not looked at, nor
/// pictures.
fn painted(h: &Harness<'_, SimfApp>) -> Vec<Painted> {
    fn walk(shape: &Shape, clip: Rect, fills: &mut Vec<Fill>, texts: &mut Vec<Painted>) {
        let filled = match shape {
            Shape::Vec(all) => return all.iter().for_each(|s| walk(s, clip, fills, texts)),
            Shape::Rect(r) => r.fill.a() > 0,
            Shape::Circle(c) => c.fill.a() > 0,
            Shape::Path(p) => p.closed && p.fill.a() > 0,
            Shape::Mesh(m) => m.texture_id == TextureId::default(),
            Shape::Text(t) if !t.galley.text().trim().is_empty() => {
                let ink = t.visual_bounding_rect();
                let seen = clip.intersect(ink);
                let under = points(seen).into_iter().map(|p| {
                    fills.iter().fold(Color32::BLACK, |under, fill| {
                        fill.at(p).map_or(under, |c| over(c, under))
                    })
                });
                let colors = t.galley.job.sections.iter().map(|s| {
                    let own = match s.format.color {
                        Color32::PLACEHOLDER => t.fallback_color,
                        own => own,
                    };
                    let color = t.override_text_color.unwrap_or(own);
                    color.gamma_multiply(t.opacity_factor)
                });
                texts.push(Painted {
                    text: t.galley.text().into(),
                    ink,
                    clip,
                    colors: colors.collect(),
                    under: under.collect(),
                    elided: t.galley.elided,
                    covered: false,
                });
                false
            }
            _ => false,
        };
        if filled {
            let fill = Fill {
                shape: shape.clone(),
                clip,
            };
            for t in texts.iter_mut() {
                let seen = t.clip.intersect(t.ink);
                t.covered |= seen.is_positive()
                    && points(seen)
                        .into_iter()
                        .any(|p| fill.at(p).is_some_and(|c| c.a() > 128));
            }
            fills.push(fill);
        }
    }
    let (mut fills, mut texts) = (Vec::new(), Vec::new());
    for shape in &h.output().shapes {
        walk(&shape.shape, shape.clip_rect, &mut fills, &mut texts);
    }
    texts
}

/// What is wrong with the texts of the window now.
fn faults(h: &Harness<'_, SimfApp>, least: f32) -> Vec<String> {
    let texts = painted(h);
    let mut wrong = Vec::new();
    let nodes = |what: fn(&egui_kittest::Node<'_>) -> bool| -> Vec<Rect> {
        h.query_all(egui_kittest::kittest::By::new())
            .filter(what)
            .map(|n| n.rect())
            .collect()
    };
    let bars = nodes(|n| n.accesskit_node().role() == Role::ScrollBar);
    let greyed = nodes(|n| n.accesskit_node().is_disabled());
    for (k, one) in texts.iter().enumerate() {
        let Painted {
            text, ink, clip, ..
        } = one;
        // A list that scrolls (its bar is as tall as what clips it, and inside) shows a part of
        // its first and last lines, and has more past them.
        let scrolls = bars.iter().any(|bar| {
            (bar.height() - clip.height()).abs() < 12.0 && clip.expand(12.0).contains_rect(*bar)
        });
        let across = clip.x_range().expand(0.5);
        let whole = across.contains(ink.left())
            && across.contains(ink.right())
            && (scrolls || clip.expand(0.5).contains_rect(*ink));
        if !whole || one.elided {
            wrong.push(format!("{text:?} is cut off: {ink:?} in {clip:?}"));
        }
        if !clip.intersect(*ink).is_positive() {
            continue; // None of it is seen.
        }
        if one.covered {
            wrong.push(format!("{text:?} {ink:?} has something over it"));
        }
        let ratio = one
            .colors
            .iter()
            .flat_map(|&c| one.under.iter().map(move |&u| contrast(over(c, u), u)))
            .fold(f32::INFINITY, f32::min);
        // (The numbers are rounded to 8 bits when they are blended.)
        let off = greyed.iter().any(|r| r.expand(1.0).contains_rect(*ink));
        if ratio < least - 0.05 && !off {
            wrong.push(format!(
                "{text:?} is hard to read: {ratio:.2} ({:?} on {:?})",
                one.colors, one.under
            ));
        }
        for two in &texts[k + 1..] {
            let both = ink.intersect(*clip).intersect(two.ink.intersect(two.clip));
            if both.width() > 0.5 && both.height() > 0.5 {
                wrong.push(format!("{text:?} {ink:?} and {:?} {:?}", two.text, two.ink));
            }
        }
    }
    wrong
}

fn screen(h: &Harness<'_, SimfApp>, x: i32, y: i32) -> Pos2 {
    let pos = h.state().screen_point(Point::new(x, y)).unwrap();
    let canvas = h.state().canvas_rect().expect("the canvas was drawn");
    assert!(
        canvas.shrink(4.0).contains(pos),
        "({x}, {y}) is off the canvas {canvas:?}"
    );
    pos
}

fn click_at(h: &mut Harness<'_, SimfApp>, pos: Pos2) {
    h.hover_at(pos);
    h.run();
    h.drag_at(pos);
    h.run();
    h.drop_at(pos);
    h.run();
}

fn click(h: &mut Harness<'_, SimfApp>, x: i32, y: i32) {
    let pos = screen(h, x, y);
    click_at(h, pos);
}

fn key(h: &mut Harness<'_, SimfApp>, key: Key) {
    h.key_press(key);
    h.run();
}

fn press(h: &mut Harness<'_, SimfApp>, label: &str) {
    h.get_by_label(label).click();
    h.run();
}

/// Places the part listed as `listed`, turned `turns` times.
fn place(h: &mut Harness<'_, SimfApp>, listed: &str, turns: usize, x: i32, y: i32) {
    // In the list, at the left: the property pane may name the part placed before.
    let find = |h: &Harness<'_, SimfApp>, act: fn(&egui_kittest::Node<'_>)| {
        let mut named = h.get_all_by_label(listed);
        act(&named.find(|n| n.rect().left() < 250.0).expect("listed"));
    };
    find(h, |n| n.scroll_to_me());
    h.run();
    find(h, |n| n.click());
    h.run();
    assert!(matches!(h.state().tool(), Tool::Place { .. }));
    for _ in 0..turns {
        key(h, Key::R);
    }
    click(h, x, y);
    key(h, Key::Escape);
}

fn wire(h: &mut Harness<'_, SimfApp>, from: (i32, i32), to: (i32, i32)) {
    key(h, Key::W);
    click(h, from.0, from.1);
    click(h, to.0, to.1);
    key(h, Key::Escape);
}

/// Clicks the part whose body is at `(x, y)` and types `value` in its field.
fn set_value(h: &mut Harness<'_, SimfApp>, x: i32, y: i32, value: &str) {
    click(h, x, y);
    h.get_by(|n| n.role() == Role::TextInput && n.label().is_some_and(|l| l.starts_with("Value")))
        .focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    h.get_all_by_role(Role::TextInput)
        .find(|n| n.is_focused())
        .expect("a focused field")
        .type_text(value);
    h.run();
    key(h, Key::Enter);
    key(h, Key::Escape);
}

fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "never: {what} ({:?}, {:?})",
            h.state().status(),
            h.state().problems()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// From the start page to the meter's reading in the theme `k`.
fn in_theme(k: usize) {
    let (id, least) = THEMES[k];
    let mut look = Appearance::default();
    look.choose(id);
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.use_appearance(look);
    app.set_live_clock(clock.clone());
    app.show_start_page();
    let mut h = Harness::builder()
        .with_size(SMALLEST)
        .with_max_steps(40)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    let mut wrong = Vec::new();
    let mut look_at = |h: &Harness<'_, SimfApp>, what: &str| {
        let found = faults(h, least);
        wrong.extend(found.into_iter().map(|f| format!("{what}: {f}")));
    };
    look_at(&h, "start page");
    press(&mut h, "New circuit");
    look_at(&h, "empty sheet");
    press(&mut h, "View");
    press(&mut h, "Zoom out");
    place(&mut h, "Voltage source", 0, 1, 4);
    place(&mut h, "Resistor", 1, 7, 4);
    place(&mut h, "Resistor", 0, 9, 4);
    place(&mut h, "DC voltmeter", 0, 11, 4);
    // The meter's far side is out of the window until the circuit is fitted.
    key(&mut h, Key::F);
    wire(&mut h, (1, 4), (3, 4));
    wire(&mut h, (7, 4), (9, 4));
    wire(&mut h, (9, 4), (11, 6));
    for (x, y) in [(1, 8), (9, 8), (19, 6)] {
        key(&mut h, Key::G);
        click(&mut h, x, y);
        key(&mut h, Key::Escape);
    }
    set_value(&mut h, 1, 6, "9");
    set_value(&mut h, 5, 4, "2k");
    look_at(&h, "built");
    set_value(&mut h, 9, 6, "1k");
    click(&mut h, 5, 4);
    look_at(&h, "R1 selected");
    key(&mut h, Key::Escape);
    h.state_mut().show_drawer(Drawer::Netlist);
    h.run();
    // The drawer took the part of the sheet where the circuit was: it is fitted in the rest.
    look_at(&h, "netlist");
    h.state_mut().show_drawer(Drawer::Messages);
    h.run();
    look_at(&h, "messages");
    press(&mut h, "Messages");

    press(&mut h, "Play");
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    // 50 ms at a time: a run far behind its clock does not race to catch up.
    for k in 1..=4 {
        let t = 0.05 * f64::from(k);
        clock.set(t);
        until(&mut h, "the run follows its clock", |app| {
            app.live_status().is_some_and(|s| s.time >= t)
        });
    }
    // (The waveforms took a part of the sheet, too.)
    h.run_steps(6);
    let reading: Vec<String> = h
        .state()
        .meter_faces()
        .values()
        .map(|f| f.text.clone())
        .collect();
    assert_eq!(reading, ["3 V"], "{id}");
    look_at(&h, "playing");
    // How the run goes has room.
    let says = |h: &Harness<'_, SimfApp>, what: &str| {
        let texts: Vec<String> = painted(h).into_iter().map(|t| t.text).collect();
        assert!(texts.iter().any(|t| t.contains(what)), "{id}: {texts:?}");
    };
    says(&h, "live: ");
    h.get_by_label("Pause").click();
    until(&mut h, "the run pauses", |app| {
        app.live_status().is_some_and(|s| s.state == State::Paused)
    });
    h.run_steps(3);
    look_at(&h, "paused");
    says(&h, "paused");
    assert!(wrong.is_empty(), "{id}: {wrong:#?}");
}

#[test]
fn simf() {
    in_theme(0);
}

#[test]
fn simf_light() {
    in_theme(1);
}

#[test]
fn blueprint() {
    in_theme(2);
}

#[test]
fn graphite() {
    in_theme(3);
}

#[test]
fn high_contrast() {
    in_theme(4);
}

#[test]
fn every_theme_is_checked() {
    let ids: Vec<String> = Appearance::default()
        .themes()
        .into_iter()
        .map(|t| t.0)
        .collect();
    assert_eq!(ids, THEMES.map(|t| t.0));
}
