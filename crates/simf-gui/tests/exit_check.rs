//! Phase 8's exit check: an Arduino Uno, a potentiometer on A0 and an LED with 220 Ω on
//! D9, built in the window with the pointer and the keys, its sketch set, run live, and
//! the knob turned to three positions. At each, the ADC code the sketch prints and the
//! LED's average current are checked against the datasheet's arithmetic and against the
//! exported netlist run as `simf run` runs it. The tolerances were fixed before the
//! first run (Phase 8h plan, items 1–6):
//!
//! 1. the code printed is exactly ⌊1024·p + 0.5⌋, p the knob's value;
//! 2. over 10 whole PWM periods: the period is 510·64/16 MHz within 1e-5 of itself,
//!    the duty (code / 4)/255 within 1e-4;
//! 3. the LED's average current over those periods is duty·I_on within 0.5 %;
//! 4. the glow (its last 20 ms) is within 2 % of I_on of duty·I_on: 20 ms holds 9.80
//!    periods, and the 0.80 left over moves the average by at most 1.5 % of I_on;
//! 5. the exported netlist, with the knob's value as its position, prints the same
//!    code, and its LED current is within 0.2 % of the live run's;
//! 6. the schematic built gives the same netlist as `examples/schematics/uno_pot_led.simf`.
//!
//! It needs arduino-cli (the sketch is built as the window builds it); without it the
//! test says it was skipped, or fails with SIMF_REQUIRE_ARDUINO_CLI set (as in CI).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use eframe::egui::{
    Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, Vec2,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::run::{ManualClock, State};
use simf_gui::waves::Table;
use simf_gui::{SimfApp, Tool};
use simf_schematic::{Document, Point, Rotation};

// The datasheet's arithmetic: the values the circuit is made of.

/// The Uno's 5 V (from USB).
const SUPPLY: f64 = 5.0;
/// A pin driving high: its resistance to VCC at 5 V (microcontrollers.md, "The pins in
/// the circuit").
const PIN_HIGH: f64 = 25.9;
/// R1.
const R1: f64 = 220.0;
/// The LED's model (`led.toml`).
const IS: f64 = 6.66e-19;
const N: f64 = 1.747;
const RS: f64 = 9.06;
/// The thermal voltage at 27 °C, the temperature SimF's devices run at.
const VT: f64 = 1.380649e-23 * 300.15 / 1.602176634e-19;
/// `analogWrite` on D9: Timer1 in 8-bit phase-correct PWM (510 counts a period),
/// clocked at 16 MHz / 64.
const PERIOD: f64 = 510.0 * 64.0 / 16e6;
/// The LED is fully lit at its `irated`.
const IRATED: f64 = 20e-3;
/// Simulated time each knob position runs: 2 ms to settle, 10 periods measured, and
/// the rest so the glow's 20 ms lie after the change.
const SETTLE: f64 = 2e-3;
const HOLD: f64 = 26e-3;

/// The text part `part`'s USART sent, from the run's events.
fn usart_text(events: &[simf_core::Event], part: &str) -> String {
    let prefix = format!("{part}:");
    events
        .iter()
        .filter(|e| e.what.starts_with(&prefix))
        .filter_map(|e| simf_avr::usart_sent(&e.what))
        .map(|(_, data)| char::from(data as u8))
        .collect()
}

/// The whole numbers in `text`.
fn numbers(text: &str) -> Vec<i64> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter_map(|digits| digits.parse().ok())
        .collect()
}

/// The LED's current while D9 is high: 5 V = I·(25.9 Ω + 220 Ω) + V_LED(I), with
/// V_LED(I) = N·Vt·ln(I/IS + 1) + I·RS.
fn i_on() -> f64 {
    let (mut lo, mut hi) = (0.0, SUPPLY / (PIN_HIGH + R1));
    for _ in 0..200 {
        let i = 0.5 * (lo + hi);
        let v = i * (PIN_HIGH + R1 + RS) + N * VT * (i / IS + 1.0).ln();
        if v < SUPPLY { lo = i } else { hi = i }
    }
    0.5 * (lo + hi)
}

/// The ADC's code for the wiper at `p` (5 V·p) against AVCC (5 V): the nearest code
/// (§24.6.3).
fn code(p: f64) -> u32 {
    ((1024.0 * p + 0.5).floor() as u32).min(1023)
}

/// How far `p` lies from a code transition, in LSB.
fn from_transition(p: f64) -> f64 {
    let x = 1024.0 * p + 0.5;
    (x - x.round()).abs()
}

/// What 10 whole PWM periods of D9 show.
#[derive(Debug)]
struct Measured {
    period: f64,
    duty: f64,
    /// The LED's average current over them.
    average: f64,
}

/// Where `v` crosses `level` going up (`rising`) or down, after `after`, by linear
/// interpolation between points.
fn crossings(t: &[f64], v: &[f64], level: f64, rising: bool, after: f64) -> Vec<f64> {
    let mut out = Vec::new();
    for k in 1..t.len() {
        let (a, b) = (v[k - 1], v[k]);
        let crossed = if rising {
            a < level && b >= level
        } else {
            a >= level && b < level
        };
        if crossed && t[k] > after {
            out.push(t[k - 1] + (level - a) / (b - a) * (t[k] - t[k - 1]));
        }
    }
    out
}

/// The value of `y` at `x`, interpolated between points.
fn at(t: &[f64], y: &[f64], x: f64) -> f64 {
    let k = t.partition_point(|&s| s < x).clamp(1, t.len() - 1);
    y[k - 1] + (x - t[k - 1]) / (t[k] - t[k - 1]) * (y[k] - y[k - 1])
}

/// The 10 whole periods of V(`d9`) from its first rising edge after `after`, and the
/// average of `current` over them (trapezoids).
fn measure(t: &[f64], d9: &[f64], current: &[f64], after: f64) -> Measured {
    let rises = crossings(t, d9, 2.5, true, after);
    let falls = crossings(t, d9, 2.5, false, after);
    assert!(
        rises.len() > 10,
        "only {} rising edges after {after}",
        rises.len()
    );
    let (start, end) = (rises[0], rises[10]);
    let high: f64 = rises[..10]
        .iter()
        .map(|&r| falls.iter().find(|&&f| f > r).expect("a falling edge") - r)
        .sum();
    let mut points = vec![(start, at(t, current, start))];
    points.extend(
        t.iter()
            .zip(current)
            .filter(|&(&s, _)| s > start && s < end)
            .map(|(&s, &i)| (s, i)),
    );
    points.push((end, at(t, current, end)));
    let charge: f64 = points
        .windows(2)
        .map(|w| 0.5 * (w[0].1 + w[1].1) * (w[1].0 - w[0].0))
        .sum();
    Measured {
        period: (end - start) / 10.0,
        duty: high / (end - start),
        average: charge / (end - start),
    }
}

/// Checks `m` for an ADC code `code` (tolerances 2 and 3); `what` names the run.
fn check(m: &Measured, code: u32, what: &str) {
    let duty = f64::from(code / 4) / 255.0;
    assert!(
        (m.period / PERIOD - 1.0).abs() < 1e-5,
        "{what}: period {} s, not {PERIOD}",
        m.period
    );
    assert!(
        (m.duty - duty).abs() < 1e-4,
        "{what}: duty {}, not {duty}",
        m.duty
    );
    let expected = duty * i_on();
    assert!(
        (m.average / expected - 1.0).abs() < 5e-3,
        "{what}: the LED's average {} A, not {expected} A",
        m.average
    );
}

// The window.

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Whether arduino-cli is installed; if not, the test says it was skipped (or, with
/// SIMF_REQUIRE_ARDUINO_CLI set, fails).
fn arduino_cli() -> bool {
    match simf_netlist::arduino::Lookup::system(None).find() {
        Ok(_) => true,
        Err(e) if std::env::var_os("SIMF_REQUIRE_ARDUINO_CLI").is_some() => {
            panic!("SIMF_REQUIRE_ARDUINO_CLI is set, but {e}")
        }
        Err(_) => {
            eprintln!("skipped the exit check: arduino-cli is not installed");
            false
        }
    }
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

/// Types `text` over what the property field labelled `label` holds, and leaves it with
/// Enter.
fn set(h: &mut Harness<'_, SimfApp>, label: &str, text: &str) {
    fill(h, label, text);
    key(h, Key::Enter);
}

/// Clicks `name` in the open menu: the right pane, at the other side of the window, has a
/// button of the same name.
fn menu_item(h: &Harness<'_, SimfApp>, name: &str) {
    let mut named = h.get_all_by_label(name);
    let item = named.find(|n| n.rect().right() < 640.0);
    item.expect("in the menu").click();
}

/// Types `text` over what the field `label` has, without Enter.
fn fill(h: &mut Harness<'_, SimfApp>, label: &str, text: &str) {
    let label = label.to_string();
    let find = |h: &Harness<'_, SimfApp>| {
        let label = label.clone();
        h.get_by(move |n| n.role() == Role::TextInput && n.label().as_deref() == Some(&label))
            .focus();
    };
    find(h);
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    h.get_all_by_role(Role::TextInput)
        .find(|n| n.is_focused())
        .expect("a focused field")
        .type_text(text);
    h.run();
}

/// Selects the part whose body is at `(x, y)` and checks its name.
fn select(h: &mut Harness<'_, SimfApp>, at: [f32; 2], name: &str) {
    let pos = screen(h, at);
    click_at(h, pos);
    let selected: Vec<String> = h
        .state()
        .document()
        .selection()
        .iter()
        .filter_map(|id| {
            h.state()
                .document()
                .schematic()
                .parts
                .iter()
                .find(|p| p.id == *id)
        })
        .map(|p| p.name.clone())
        .collect();
    assert_eq!(
        selected,
        [name],
        "clicked at {at:?}; {}",
        h.state().document().schematic().to_file_text()
    );
    h.run();
}

/// Places the part listed as `listed` at `(x, y)`, turned by `turns` presses of R and
/// mirrored by M if `mirror`.
fn place(h: &mut Harness<'_, SimfApp>, listed: &str, turns: usize, mirror: bool, x: i32, y: i32) {
    // The list is long: scrolled to the part first, as a person would.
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

/// Drags the sheet `units` grid units to the right with the middle button.
fn pan(h: &mut Harness<'_, SimfApp>, units: f32) {
    let from = screen(h, [4.0, 4.0]);
    let to = screen(h, [4.0 + units, 4.0]);
    let middle = |h: &Harness<'_, SimfApp>, pos, pressed| {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Middle,
            pressed,
            modifiers: Modifiers::NONE,
        })
    };
    h.hover_at(from);
    h.run();
    middle(h, from, true);
    h.run();
    for k in 1..=4 {
        h.hover_at(from + (to - from) * (k as f32 / 4.0));
        h.run();
    }
    middle(h, to, false);
    h.run();
}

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

/// Draws frames (as the window does) until `ok` holds.
fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "never: {what} ({:?}, {:?}, {:?})",
            h.state().live_status(),
            h.state().status(),
            h.state().problems()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// Lets the clock reach `t` and the run follow it, its points reaching the viewer.
fn to(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, t: f64) {
    clock.set(t);
    until(h, "the run reaches the clock", |app| {
        app.live_status().is_some_and(|s| s.time >= t)
    });
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
}

/// The live run's points so far of `signals`, with their times.
fn series(h: &Harness<'_, SimfApp>, signals: [&str; 2]) -> (Vec<f64>, [Vec<f64>; 2]) {
    let plot = h.state().waves().expect("the viewer").plot();
    // (Each has only the points where it changes: both, at the times of either.)
    let tables = signals.map(|name| {
        let s = plot
            .signals
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("no {name}"));
        plot.runs[0].table_of(s)
    });
    let mut times: Vec<f64> = tables.iter().flat_map(|(t, _)| t.x().to_vec()).collect();
    times.sort_by(f64::total_cmp);
    times.dedup();
    let at_all = |(table, column): (&Table, usize)| -> Vec<f64> {
        let at = |&t: &f64| table.value_entering(column, t).expect("during the run");
        times.iter().map(at).collect()
    };
    let values = tables.map(at_all);
    (times, values)
}

/// The knob's value as the window shows it.
fn knob(h: &Harness<'_, SimfApp>) -> f64 {
    h.state().live_controls()[0].value
}

/// The run's latest change of the knob, as its events say: the value and the time.
fn knob_event(app: &SimfApp) -> Option<(f64, f64)> {
    app.live_events().iter().rev().find_map(|e| {
        let value = e.what.strip_prefix("XPOT:position = ")?;
        Some((value.trim().parse().ok()?, e.time))
    })
}

/// The time the run took the knob's value `p`: 0 if it started with it, else once its
/// event has come (the run says so as it goes on: the clock lets it go a little).
fn taken(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, p: f64, initial: bool) -> f64 {
    if initial {
        assert!(knob_event(h.state()).is_none());
        return 0.0;
    }
    let now = h.state().live_status().expect("live").time;
    clock.set(now + 1e-4);
    until(h, "the run takes the knob's value", |app| {
        knob_event(app).is_some_and(|(v, _)| (v - p).abs() < 1e-12)
    });
    knob_event(h.state()).expect("checked").1
}

/// The codes the terminal shows (one a line).
fn printed(h: &Harness<'_, SimfApp>) -> Vec<u32> {
    h.state()
        .serial_output("XUNO")
        .lines()
        .map(|l| l.trim().parse().unwrap_or_else(|_| panic!("printed {l:?}")))
        .collect()
}

#[test]
fn an_uno_a_potentiometer_and_an_led_built_and_run_in_the_window() {
    if !arduino_cli() {
        return;
    }
    // A fresh folder with the sketch, and an empty schematic saved there.
    let dir = std::env::temp_dir().join(format!("simf-gui-exit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("pot_led")).unwrap();
    std::fs::copy(
        repository().join("crates/simf-gui/tests/data/pot_led/pot_led.ino"),
        dir.join("pot_led/pot_led.ino"),
    )
    .unwrap();
    let mut document = Document::default();
    document.save_as(dir.join("exit.simf")).unwrap();
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(document, Vec::new());
    app.set_live_clock(clock.clone());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1600.0, 1100.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();

    // Built as a person builds it: the parts from the list, R to turn, M to mirror.
    place(&mut h, "Arduino Uno", 0, false, 0, 0);
    place(&mut h, "Potentiometer", 0, true, 14, -2);
    // Room on the left for the LED.
    pan(&mut h, 6.0);
    place(&mut h, "Resistor", 1, false, -2, 9);
    place(&mut h, "LED", 1, false, -6, 9);
    // Everything in view.
    key(&mut h, Key::F);
    let parts = &h.state().document().schematic().parts;
    assert_eq!(parts.len(), 4);
    assert!(parts[1].mirror);
    assert_eq!(parts[2].rotation, Rotation::R90);
    assert_eq!(parts[3].rotation, Rotation::R90);
    // A0 to the wiper; D9 to R1.
    wire(&mut h, (10, 0), (12, 0));
    wire(&mut h, (0, 9), (-2, 9));
    for (name, x, y) in [
        ("a0", 12, 0),
        ("d9", -1, 9),
        ("anode", -6, 9),
        ("vusb", 14, -2),
        ("vusb", 10, 11),
    ] {
        label(&mut h, name, x, y);
    }
    for (x, y) in [(14, 2), (10, 13), (-10, 9)] {
        ground(&mut h, x, y);
    }
    // Names and values in the property panel.
    select(&mut h, [5.0, 3.0], "Uno1");
    set(&mut h, "Name", "XUNO");
    set(&mut h, "firmware", "pot_led/pot_led.ino");
    set(&mut h, "lfuse", "0xDF");
    select(&mut h, [14.0, -0.5], "POT1");
    set(&mut h, "Name", "XPOT");
    set(&mut h, "position", "0.5");
    set(&mut h, "r", "10k");
    select(&mut h, [-4.0, 9.3], "R1");
    set(&mut h, "Value (the rest of its netlist line)", "220");
    select(&mut h, [-8.0, 9.0], "LED1");
    set(&mut h, "Name", "XLED");
    key(&mut h, Key::Escape);
    assert!(h.state().document().selection().is_empty());
    // The circuit's own values: File › Circuit properties….
    h.get_by_label("File").click();
    h.run();
    menu_item(&h, "Circuit properties…");
    h.run();
    set(
        &mut h,
        "Title",
        "Arduino Uno: a potentiometer on A0 sets an LED's brightness on D9",
    );
    // Enter took the title, and closed the dialog.
    assert!(!h.state().circuit_properties_open());
    // Its analysis, finer than Play's default: Simulate › Advanced analysis…, whose
    // Run saves it and runs it once as a batch (the sketch is built there).
    h.get_by_label("Simulate").click();
    h.run();
    menu_item(&h, "Advanced analysis…");
    h.run();
    fill(&mut h, "Time step", "0");
    fill(&mut h, "Stop time", "100m");
    h.get_by_label("Run").click();
    h.step();
    assert_eq!(h.state().document().schematic().command, ".tran 0 100m");
    h.state_mut().wait_for_run();
    assert!(
        h.state().simulation().is_some(),
        "{:?}",
        h.state().problems()
    );

    // (6) The same circuit as the example.
    let mut example = SimfApp::new(
        Document::open(repository().join("examples/schematics/uno_pot_led.simf")).unwrap(),
        Vec::new(),
    );
    let built = h
        .state_mut()
        .netlist_text()
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(built, example.netlist_text().unwrap());

    // Play, from the toolbar.
    h.get_by_label("Play").click();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    let i_on = i_on();
    let mut seen = Vec::new();
    let mut check_position = |h: &mut Harness<'_, SimfApp>, what: &str, initial: bool| {
        let p = knob(h);
        let changed = taken(h, &clock, p, initial);
        assert!(
            from_transition(p) >= 0.05,
            "{what}: the knob at {p} is within 0.05 LSB of a transition"
        );
        let code = code(p);
        to(h, &clock, changed + HOLD);
        // (1) The code printed.
        assert_eq!(
            printed(h).last(),
            Some(&code),
            "{what}: printed {:?}",
            printed(h)
        );
        // (2), (3) D9 and the LED's current.
        let (t, [d9, current]) = series(h, ["V(d9)", "I(XLED:a)"]);
        let m = measure(&t, &d9, &current, changed + SETTLE);
        check(&m, code, what);
        // (4) The glow.
        let duty = f64::from(code / 4) / 255.0;
        let glow = h.state().live_brightness("XLED").unwrap() * IRATED;
        assert!(
            (glow - duty * i_on).abs() < 0.02 * i_on,
            "{what}: glows with {glow} A, not {} A",
            duty * i_on
        );
        // What was measured, for the record (`--nocapture` shows it).
        eprintln!(
            "{what}: knob {p} (changed at {changed:.6} s), code {code}, period {:.9} s, \
             duty {:.6} ({duty:.6}), LED {:.6} mA ({:.6} mA), glow {:.4} mA",
            m.period,
            m.duty,
            1e3 * m.average,
            1e3 * duty * i_on,
            1e3 * glow
        );
        seen.push((p, code, m.average));
    };
    check_position(&mut h, "placed at 0.5", true);
    // The viewer took the lower part of the window: fit the sheet in what is left.
    h.key_press(Key::F);
    h.step();
    h.step();
    // Down 26 notches of the wheel over the knob: 0.24, 245.76 LSB, which only rounding
    // (not truncation) makes 246.
    let knob_at = screen(&h, [14.0, -0.5]);
    h.hover_at(knob_at);
    h.step();
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: Vec2::new(0.0, -26.0),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    h.step();
    h.step();
    assert!((knob(&h) - 0.24).abs() < 1e-9, "{}", knob(&h));
    check_position(&mut h, "wheeled to 0.24", false);
    // Its slider's handle dragged along half its travel (4.5 of the slider's 8.8 grid
    // units): about 0.74 (757.76 LSB).
    let button = |h: &Harness<'_, SimfApp>, pos, pressed| {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        })
    };
    // (A click on the part opens it.)
    button(&h, knob_at, true);
    h.step();
    button(&h, knob_at, false);
    h.step();
    h.step();
    let slider = h.get_by_label("XPOT position").rect();
    let knob_at = Pos2::new(
        slider.left() + (0.8 + 0.24 * 4.5) / 8.8 * slider.width(),
        slider.center().y,
    );
    let target = knob_at + Vec2::new(0.5 * 4.5 / 8.8 * slider.width(), 0.0);
    h.hover_at(knob_at);
    h.step();
    button(&h, knob_at, true);
    h.step();
    for k in 1..=5 {
        h.hover_at(knob_at + (target - knob_at) * (k as f32 / 5.0));
        h.step();
    }
    button(&h, target, false);
    h.step();
    h.step();
    assert!((knob(&h) - 0.74).abs() < 2e-3, "{}", knob(&h));
    check_position(&mut h, "dragged to about 0.74", false);
    // The terminal printed each code once, in order.
    let codes: Vec<u32> = seen.iter().map(|s| s.1).collect();
    assert_eq!(printed(&h), codes);
    // The pointer over the LED says its name, its average current and how brightly it
    // is lit (the run is held by the clock, so the glow does not change meanwhile).
    h.hover_at(screen(&h, [-8.0, 9.0]));
    for _ in 0..5 {
        h.step();
    }
    let brightness = h.state().live_brightness("XLED").unwrap();
    let lit = format!(
        "average over the last 20 ms, {:.0} % lit",
        100.0 * brightness
    );
    assert!(
        (0.45..0.5).contains(&brightness),
        "{brightness}: not about 9.6 mA of 20"
    );
    let said = lit.clone();
    assert!(
        h.query_all_by(move |n| {
            n.label()
                .is_some_and(|l| l.starts_with("XLED: ") && l.contains(&said))
        })
        .next()
        .is_some(),
        "no glow readout saying `XLED: … {lit}`"
    );

    // Stop; the schematic keeps the value it was placed with.
    h.key_press(Key::Escape);
    h.step();
    h.state_mut().wait_for_live();
    assert!(!h.state().is_live());

    // (5) Each position as a netlist, exported and run as `simf run` runs it.
    for (k, &(p, code, live)) in seen.iter().enumerate() {
        let position = format!("{p}");
        h.state_mut().document_mut().change("position", |s| {
            let pot = s.parts.iter_mut().find(|q| q.name == "XPOT").unwrap();
            pot.parameters.insert("position".into(), position.clone());
            s.command = ".tran 0 30m".into();
        });
        let path = dir.join(format!("exit_{k}.cir"));
        h.state_mut().export_netlist_to(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&format!("position={position}")), "{text}");
        let netlist = simf_netlist::parse_file(&path).unwrap_or_else(|e| panic!("{e}"));
        let run = simf_netlist::simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
        let data = &run.runs[0].datasets[0];
        let column = |name: &str| {
            data.signals
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(name))
                .unwrap_or_else(|| panic!("no {name}"))
                .values
                .clone()
        };
        let t = data.axis.as_ref().unwrap().values.clone();
        let text = usart_text(&data.events, "XUNO");
        let what = format!("the netlist at {position}");
        assert_eq!(
            numbers(&text).last(),
            Some(&i64::from(code)),
            "{what}: printed {text:?}"
        );
        // R1 carries the LED's current (the netlist has no ammeter at its pin).
        let m = measure(&t, &column("V(d9)"), &column("I(R1)"), 5e-3);
        check(&m, code, &what);
        assert!(
            (m.average / live - 1.0).abs() < 2e-3,
            "{what}: {} A, live {live} A",
            m.average
        );
        eprintln!(
            "{what}: code {code}, period {:.9} s, duty {:.6}, LED {:.6} mA ({:+.4} % from live)",
            m.period,
            m.duty,
            1e3 * m.average,
            100.0 * (m.average / live - 1.0)
        );
    }
}
