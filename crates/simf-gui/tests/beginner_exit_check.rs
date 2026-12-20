//! Phase 9's exit check: from the window as it opens with no file, a beginner's first
//! circuit, built with the pointer and the keys: a 5 V supply, 220 Ω, a red LED, a DC
//! voltmeter across the LED and the oscilloscope on the supply and the LED; then Play.
//!
//! The meter must read the LED's voltage that its model in `led.toml` gives, solved here
//! by Newton's method on the diode equation, within what its display shows; the scope's
//! channel A must average 5 V and its channel B the meter's reading.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use eframe::egui::{Key, Modifiers, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::run::{ManualClock, State};
use simf_gui::{SimfApp, Tool};
use simf_schematic::{Document, Point, Rotation};

// The circuit's values, and the LED's model (`led.toml`).
const SUPPLY: f64 = 5.0;
const R1: f64 = 220.0;
const IS: f64 = 6.66e-19;
const N: f64 = 1.747;
const RS: f64 = 9.06;
/// The thermal voltage at 27 °C, the temperature SimF's devices run at.
const VT: f64 = 1.380649e-23 * 300.15 / 1.602176634e-19;

/// The LED's voltage: 5 V = I·220 Ω + V(I), V(I) = N·Vt·ln(I/IS + 1) + I·RS, solved for
/// I by Newton's method from 10 mA.
fn led_voltage() -> f64 {
    let v = |i: f64| N * VT * (i / IS).ln_1p() + i * RS;
    let mut i: f64 = 10e-3;
    for _ in 0..50 {
        let f = SUPPLY - i * R1 - v(i);
        let df = -R1 - N * VT / (i + IS) - RS;
        let step = f / df;
        i -= step;
        if step.abs() < 1e-15 {
            break;
        }
    }
    v(i)
}

fn screen(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    let pos = a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1]);
    let canvas = h.state().canvas_rect().expect("the canvas was drawn");
    assert!(
        canvas.shrink(4.0).contains(pos),
        "{p:?} is off the canvas {canvas:?}"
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
    let pos = screen(h, [x as f32, y as f32]);
    click_at(h, pos);
}

fn key(h: &mut Harness<'_, SimfApp>, key: Key) {
    h.key_press(key);
    h.run();
}

/// Places the part listed as `listed` at `(x, y)`, turned by `turns` presses of R and
/// mirrored by M if `mirror`.
fn place(h: &mut Harness<'_, SimfApp>, listed: &str, turns: usize, mirror: bool, x: i32, y: i32) {
    h.get_by_label(listed).scroll_to_me();
    h.run();
    h.get_by_label(listed).click();
    h.run();
    assert!(matches!(h.state().tool(), Tool::Place { .. }));
    for _ in 0..turns {
        key(h, Key::R);
    }
    if mirror {
        key(h, Key::M);
    }
    click(h, x, y);
    key(h, Key::Escape);
}

/// A wire from `from` to `to`, horizontal first.
fn wire(h: &mut Harness<'_, SimfApp>, from: (i32, i32), to: (i32, i32)) {
    key(h, Key::W);
    click(h, from.0, from.1);
    click(h, to.0, to.1);
    key(h, Key::Escape);
}

fn label(h: &mut Harness<'_, SimfApp>, name: &str, x: i32, y: i32) {
    key(h, Key::L);
    click(h, x, y);
    h.get_all_by_role(Role::TextInput)
        .find(|n| n.is_focused())
        .expect("the label's name field")
        .type_text(name);
    h.run();
    key(h, Key::Enter);
    key(h, Key::Escape);
}

fn ground(h: &mut Harness<'_, SimfApp>, x: i32, y: i32) {
    key(h, Key::G);
    click(h, x, y);
    key(h, Key::Escape);
}

/// Selects the part whose body is at `at`, checks its name, and types `value` as its
/// value in the property pane.
fn set_value(h: &mut Harness<'_, SimfApp>, at: [f32; 2], name: &str, value: &str) {
    let pos = screen(h, at);
    click_at(h, pos);
    let selected: Vec<String> = h
        .state()
        .document()
        .selection()
        .iter()
        .filter_map(|id| h.state().document().schematic().part(*id))
        .map(|p| p.name.clone())
        .collect();
    assert_eq!(selected, [name], "clicked at {at:?}");
    h.get_by(|n| {
        n.role() == Role::TextInput
            && n.label().as_deref() == Some("Value (the rest of its netlist line)")
    })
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

/// Draws frames (as the window does) until `ok` holds.
fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "never: {what} ({:?}, {:?}, {:?})",
            h.state().live_status(),
            h.state().status(),
            h.state().problems()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// The mean of a scope trace's values.
fn mean(trace: &[(f64, f64)]) -> f64 {
    assert!(!trace.is_empty(), "an empty trace");
    trace.iter().map(|&(_, v)| v).sum::<f64>() / trace.len() as f64
}

/// The number a display shows (`1.8812 V` → 1.8812), and the size of its last digit.
fn shown(text: &str) -> (f64, f64) {
    let number = text.split_whitespace().next().expect("a number");
    let digits = number.split('.').nth(1).map_or(0, str::len);
    (
        number.parse().expect("a number"),
        10f64.powi(-(digits as i32)),
    )
}

#[test]
fn a_supply_a_resistor_an_led_a_meter_and_a_scope_built_from_the_start_page() {
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.set_live_clock(clock.clone());
    app.show_start_page();
    let mut h = Harness::builder()
        .with_size(Vec2::new(1600.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();

    // The start page, then an empty sheet.
    h.get_by_label("New circuit").click();
    h.run();
    assert!(!h.state().start_page_shown());

    // The parts from the list, named as they are placed.
    place(&mut h, "Voltage source", 0, false, 0, 8);
    place(&mut h, "Resistor", 1, false, 8, 8);
    place(&mut h, "Red LED", 0, false, 12, 8);
    place(&mut h, "DC voltmeter", 0, false, 14, 4);
    // The scope mirrored: its channels' pins on its right, their labels clear of it.
    place(&mut h, "Oscilloscope", 0, true, 40, 4);
    let parts = &h.state().document().schematic().parts;
    let names: Vec<&str> = parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["V1", "R1", "LED1", "VM1", "Scope1"]);
    assert_eq!(parts[1].rotation, Rotation::R90);
    assert!(parts[4].mirror);
    // The supply's + to R1, R1 to the LED's anode, the anode to the meter's +; the
    // meter's − down to ground; the grounds; the scope's A and B by labels.
    wire(&mut h, (0, 8), (4, 8));
    wire(&mut h, (8, 8), (12, 8));
    wire(&mut h, (12, 8), (14, 6));
    wire(&mut h, (22, 6), (22, 10));
    for (x, y) in [(0, 12), (12, 12), (22, 10)] {
        ground(&mut h, x, y);
    }
    label(&mut h, "supply", 0, 8);
    label(&mut h, "supply", 40, 5);
    label(&mut h, "led", 14, 8);
    label(&mut h, "led", 40, 6);
    // The values: 5 V and 220 Ω.
    set_value(&mut h, [0.0, 10.0], "V1", "5");
    set_value(&mut h, [6.0, 8.3], "R1", "220");
    assert!(
        h.state().messages().is_empty(),
        "{:?}",
        h.state().messages()
    );

    // Play.
    h.get_by_label("Play").click();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    // 50 ms (no more than MAX_LEAD at once: a run behind its clock does not race to
    // catch up): the meter averages the whole run, shorter than its 100 ms window, and
    // the LED settles in nanoseconds (its 50 pF through 220 Ω).
    clock.set(0.05);
    until(&mut h, "the run reaches 50 ms", |app| {
        app.live_status().is_some_and(|s| s.time >= 0.05)
    });
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }

    // The meter: the LED's voltage, to its display's last digit.
    let expected = led_voltage();
    let (read, over) = h
        .state()
        .meter_reading("VM1")
        .expect("a meter")
        .expect("a reading");
    let meter = h
        .state()
        .document()
        .schematic()
        .part_named("VM1")
        .unwrap()
        .id;
    let text = h.state().meter_faces()[&meter].text.clone();
    eprintln!("the meter: {over}");
    let (displayed, digit) = shown(&text);
    eprintln!("LED {expected:.6} V; the meter reads {read:.6} V, shows {text}");
    assert!(
        (displayed - expected).abs() <= digit,
        "shows {text}, the model gives {expected:.6} V"
    );
    assert!((read - expected).abs() < 1e-3 * expected, "{read} V");
    // The scope: A on the supply, B on the LED.
    let screen = h.state().scope_screen("Scope1").expect("a scope").clone();
    assert!(screen.dark.is_none(), "{:?}", screen.dark);
    let (a, b) = (mean(&screen.traces[0]), mean(&screen.traces[1]));
    eprintln!("scope: A {a:.6} V, B {b:.6} V");
    assert!((a - SUPPLY).abs() < 1e-6, "A averages {a} V");
    assert!(
        (b - read).abs() < 1e-6,
        "B averages {b} V, the meter reads {read} V"
    );
}
