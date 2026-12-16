//! Live runs from the window, driven headless with `egui_kittest` and paced by a manual
//! clock: knobs dragged and wheeled, a button pressed and released, a switch flipped, an
//! LED glowing, the schematic locked, and Stop.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, Vec2,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_components::Control;
use simf_gui::SimfApp;
use simf_gui::run::{ManualClock, State};
use simf_schematic::{Document, Point};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A folder of its own for a test, with `name` holding `text`.
fn file(test: &str, name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-live-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// The window on `document`, its live runs paced by the clock it gives.
fn window(document: Document) -> (Harness<'static, SimfApp>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(document, Vec::new());
    app.set_live_clock(clock.clone());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    (h, clock)
}

fn schematic(test: &str, text: &str) -> (Harness<'static, SimfApp>, Arc<ManualClock>) {
    window(Document::open(file(test, "sheet.simf", text)).unwrap())
}

/// Draws frames (as the window does) until `ok` holds.
fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "never: {what} ({:?}, {:?})",
            h.state().live_status(),
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// Lets the clock reach `t` and the run follow it.
fn to(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, t: f64) {
    clock.set(t);
    until(h, "the run reaches the clock", |app| {
        app.live_status().is_some_and(|s| s.time >= t)
    });
    // The points of the last piece reach the viewer.
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
}

fn start(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().run_live();
    h.step();
    until(h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
}

fn screen(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1])
}

fn button(h: &Harness<'_, SimfApp>, pos: Pos2, pressed: bool) {
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
}

/// A drag with the primary button from `from` to `to`, a frame each step.
fn drag(h: &mut Harness<'_, SimfApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.step();
    button(h, from, true);
    h.step();
    for k in 1..=5 {
        h.hover_at(from + (to - from) * (k as f32 / 5.0));
        h.step();
    }
    button(h, to, false);
    h.step();
    h.step();
}

fn newest(h: &Harness<'_, SimfApp>, signal: &str) -> f64 {
    h.state()
        .waves()
        .and_then(|v| v.newest(signal))
        .unwrap_or_else(|| panic!("no {signal}"))
}

/// divider_pot as a transient: V(out) = 5 V · 10k · position / 11k.
fn divider() -> (Harness<'static, SimfApp>, Arc<ManualClock>) {
    let mut document =
        Document::open(repository().join("examples/schematics/divider_pot.simf")).unwrap();
    document.change("command", |s| s.command = ".tran 0 10m".into());
    window(document)
}

fn out(position: f64) -> f64 {
    5.0 * 10e3 * position / 11e3
}

#[test]
fn a_knob_turned_by_dragging_and_by_the_wheel_changes_the_running_circuit() {
    let (mut h, clock) = divider();
    start(&mut h);
    let controls = h.state().live_controls();
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0].control, Control::Knob);
    assert_eq!(controls[0].value, 0.25);
    to(&mut h, &clock, 1e-3);
    h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
    assert!((newest(&h, "V(out)") - out(0.25)).abs() < 1e-6);
    // The viewer took the lower half of the window: fit the sheet in what is left.
    h.key_press(Key::F);
    h.step();
    h.step();
    // Up by a quarter of the travel: a quarter of the range.
    let from = screen(&h, [10.5, 5.5]);
    let pixels = 0.25 * simf_gui::KNOB_TRAVEL;
    drag(&mut h, from, from - Vec2::new(0.0, pixels));
    let value = h.state().live_controls()[0].value;
    assert!((value - 0.5).abs() < 1e-3, "{value}");
    to(&mut h, &clock, 2e-3);
    assert!((newest(&h, "V(out)") - out(value)).abs() < 1e-6);
    // The change is an event of the run, at the run's time.
    let event = h.state().live_events().last().unwrap().clone();
    assert!(event.what.starts_with("X1:position = "), "{event:?}");
    assert!(event.time >= 1e-3 && event.time < 2e-3, "{event:?}");
    // Two notches of the wheel over it: two hundredths more, and no zoom.
    let scale_before = h.state().screen_point(Point::new(1, 0)).unwrap().x
        - h.state().screen_point(Point::new(0, 0)).unwrap().x;
    h.hover_at(from);
    h.step();
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: Vec2::new(0.0, 2.0),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    h.step();
    let after = h.state().live_controls()[0].value;
    assert!((after - (value + 0.02)).abs() < 1e-9, "{after}");
    let scale_after = h.state().screen_point(Point::new(1, 0)).unwrap().x
        - h.state().screen_point(Point::new(0, 0)).unwrap().x;
    assert_eq!(scale_before, scale_after);
    to(&mut h, &clock, 3e-3);
    assert!((newest(&h, "V(out)") - out(after)).abs() < 1e-6);
    // With Shift held, ten times finer: the whole travel turns it a tenth.
    h.event(Event::ModifiersChanged(Modifiers::SHIFT));
    drag(&mut h, from, from - Vec2::new(0.0, simf_gui::KNOB_TRAVEL));
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
    let finer = h.state().live_controls()[0].value;
    assert!((finer - (after + 0.1)).abs() < 1e-3, "{finer}");
    // The schematic itself keeps its value.
    let part = &h.state().document().schematic().parts[2];
    assert_eq!(part.parameters["position"], "0.25");
}

#[test]
fn the_status_line_says_when_the_run_has_started() {
    let (mut h, _clock) = divider();
    h.state_mut().run_live();
    assert_eq!(h.state().status(), Some("Starting the live run…"));
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    h.step();
    let said = h.state().status().unwrap_or_default().to_string();
    assert!(said.starts_with("Live run started"), "{said}");

    // Something said while it starts stays said.
    h.key_press(Key::Escape);
    h.step();
    h.state_mut().wait_for_live();
    h.state_mut().run_live();
    h.state_mut().run();
    let refused = "Stop the live run first (Esc)";
    assert_eq!(h.state().status(), Some(refused));
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    h.step();
    assert_eq!(h.state().status(), Some(refused));
}

#[test]
fn a_knob_worked_while_the_run_starts_keeps_its_value() {
    let (mut h, clock) = divider();
    h.state_mut().run_live();
    // Before the run has read its values (no frame yet): the knob is turned.
    h.state_mut().set_live_value("X1", "position", 0.8).unwrap();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    h.step();
    assert_eq!(h.state().live_controls()[0].value, 0.8);
    to(&mut h, &clock, 1e-3);
    h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
    assert!((newest(&h, "V(out)") - out(0.8)).abs() < 1e-6);
}

#[test]
fn a_viewer_closed_while_live_comes_back_with_the_next_points() {
    let (mut h, clock) = divider();
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    assert!(h.state().waves().is_some());
    h.get_by_label("File").click();
    for _ in 0..3 {
        h.step();
    }
    h.get_by_label("Close waveforms").click();
    for _ in 0..3 {
        h.step();
    }
    assert!(h.state().waves().is_none());
    to(&mut h, &clock, 2e-3);
    let viewer = h.state().waves().expect("the viewer is back");
    assert!(viewer.is_following());
    h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
    assert!((newest(&h, "V(out)") - out(0.25)).abs() < 1e-6);
}

#[test]
fn the_schematic_is_locked_while_live_and_stop_keeps_the_points() {
    let (mut h, clock) = divider();
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    let parts = h.state().document().schematic().parts.len();
    let revision = h.state().document().revision();
    // A click on R1 selects it; Delete, R and Ctrl+Z change nothing.
    let r1 = screen(&h, [10.3, 2.0]);
    h.hover_at(r1);
    h.step();
    button(&h, r1, true);
    h.step();
    button(&h, r1, false);
    h.step();
    assert_eq!(h.state().document().selection().len(), 1);
    // Its properties are shown (from the next frame: the panel is drawn before the
    // sheet), but cannot be changed.
    h.step();
    h.get_by_label_contains("A live run is going on");
    // The field, then its text: the field comes first.
    let field = h.query_all_by_value("1k").next().unwrap();
    field.click();
    h.step();
    h.event(Event::Text("0".into()));
    h.key_press(Key::Enter);
    h.step();
    assert_eq!(h.state().document().revision(), revision);
    for (modifiers, key) in [
        (Modifiers::NONE, Key::Delete),
        (Modifiers::NONE, Key::R),
        (Modifiers::COMMAND, Key::Z),
    ] {
        h.key_press_modifiers(modifiers, key);
        h.step();
    }
    assert_eq!(h.state().document().schematic().parts.len(), parts);
    assert_eq!(h.state().document().revision(), revision);
    // F5 is refused while live.
    h.key_press(Key::F5);
    h.step();
    assert!(!h.state().is_running());
    // Pause: the run holds while the clock goes on.
    h.key_press(Key::F6);
    until(&mut h, "paused", |app| {
        app.live_status().is_some_and(|s| s.state == State::Paused)
    });
    let held = h.state().live_status().unwrap().time;
    clock.set(5e-3);
    std::thread::sleep(Duration::from_millis(50));
    h.step();
    assert_eq!(h.state().live_status().unwrap().time, held);
    h.key_press(Key::F6);
    until(&mut h, "running again", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    // Esc stops it; the viewer keeps its points.
    h.key_press(Key::Escape);
    h.step();
    h.state_mut().wait_for_live();
    assert!(!h.state().is_live());
    let said = h.state().status().unwrap().to_string();
    assert!(said.starts_with("Live run stopped at"), "{said}");
    let points = h.state().waves().unwrap().plot().runs[0].table.len();
    assert!(points > 2, "{points}");
    // Editing works again.
    h.key_press(Key::Delete);
    h.step();
    assert_eq!(h.state().document().schematic().parts.len(), parts - 1);
}

/// A 5 V supply through a toggle switch into 1 kΩ.
const SWITCHED: &str = r#"format = 1

[simulation]
command = ".tran 0 10m"

[[part]]
name = "V1"
element = "V"
at = [0, 0]
value = "5"

[[part]]
name = "X1"
component = "toggle_switch"
at = [4, -4]
rotation = 270

[[part]]
name = "R1"
element = "R"
at = [10, 0]
value = "1k"

[[wire]]
from = [0, 0]
to = [0, -4]

[[wire]]
from = [0, -4]
to = [4, -4]

[[wire]]
from = [8, -4]
to = [10, -4]

[[wire]]
from = [10, -4]
to = [10, 0]

[[label]]
name = "out"
at = [10, -2]

[[ground]]
at = [0, 4]

[[ground]]
at = [10, 4]
"#;

#[test]
fn a_click_flips_a_switch() {
    let (mut h, clock) = schematic("switch", SWITCHED);
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
    assert!(newest(&h, "V(out)").abs() < 1e-6);
    // The switch's body, between its pins at (4, -4) and (8, -4).
    let body = screen(&h, [6.0, -4.5]);
    h.hover_at(body);
    h.step();
    button(&h, body, true);
    h.step();
    button(&h, body, false);
    h.step();
    assert_eq!(h.state().live_controls()[0].value, 1.0);
    to(&mut h, &clock, 2e-3);
    let on = newest(&h, "V(out)");
    assert!((on - 5.0 * 1e3 / (1e3 + 0.1)).abs() < 1e-6, "{on}");
    // Again: off.
    button(&h, body, true);
    h.step();
    button(&h, body, false);
    h.step();
    to(&mut h, &clock, 3e-3);
    assert!(newest(&h, "V(out)").abs() < 1e-6);
}

/// An Uno running `button.hex` (each falling edge on D2 toggles D13), a push button
/// from D2 to ground; D13 labelled `led`.
fn button_board() -> String {
    let hex = repository().join("tests/sketches/button/button.hex");
    let hex = hex
        .canonicalize()
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "/");
    let hex = hex.strip_prefix("//?/").unwrap_or(&hex).to_string();
    format!(
        r#"format = 1

[simulation]
command = ".tran 0 20m"

[[part]]
name = "XUNO"
component = "arduino_uno"
at = [0, 0]
parameters = {{ firmware = "{hex}", lfuse = "0xDF" }}

[[part]]
name = "XB"
component = "push_button"
at = [-4, -2]

[[wire]]
from = [-4, 2]
to = [0, 2]

[[ground]]
at = [-4, -2]

[[ground]]
at = [10, 13]

[[label]]
name = "led"
at = [0, 13]
"#
    )
}

#[test]
fn a_button_is_pressed_while_held() {
    let (mut h, clock) = schematic("button", &button_board());
    start(&mut h);
    // The program starts about 1 ms after power-up (lfuse 0xDF).
    to(&mut h, &clock, 3e-3);
    h.state_mut().waves_mut().unwrap().add("V(led)").unwrap();
    assert!(newest(&h, "V(led)") < 0.5);
    let body = screen(&h, [-3.6, 0.0]);
    let press = |h: &mut Harness<'_, SimfApp>, down: bool| {
        h.hover_at(body);
        h.step();
        button(h, body, down);
        h.step();
    };
    press(&mut h, true);
    assert_eq!(h.state().live_controls()[0].value, 1.0);
    to(&mut h, &clock, 4e-3);
    // Held: still pressed; D13 went high at the falling edge.
    assert_eq!(h.state().live_controls()[0].value, 1.0);
    assert!(newest(&h, "V(led)") > 4.5, "{}", newest(&h, "V(led)"));
    press(&mut h, false);
    assert_eq!(h.state().live_controls()[0].value, 0.0);
    to(&mut h, &clock, 5e-3);
    // Released (a rising edge): no change.
    assert!(newest(&h, "V(led)") > 4.5);
    press(&mut h, true);
    to(&mut h, &clock, 6e-3);
    press(&mut h, false);
    to(&mut h, &clock, 7e-3);
    assert!(newest(&h, "V(led)") < 0.5);
    let presses = h
        .state()
        .live_events()
        .iter()
        .filter(|e| e.what.eq_ignore_ascii_case("XB:pressed = 1"))
        .count();
    assert_eq!(presses, 2);
    // Held, then the pointer leaves the button: released, as a finger sliding off.
    press(&mut h, true);
    assert_eq!(h.state().live_controls()[0].value, 1.0);
    let away = screen(&h, [-10.0, -6.0]);
    h.hover_at(away);
    h.step();
    h.step();
    assert_eq!(h.state().live_controls()[0].value, 0.0);
    button(&h, away, false);
    h.step();
    assert_eq!(h.state().live_controls()[0].value, 0.0);
    // A tap: pressed and released within one frame. It presses, then releases.
    to(&mut h, &clock, 7.5e-3);
    h.hover_at(body);
    h.step();
    let before = h.state().live_events().len();
    button(&h, body, true);
    button(&h, body, false);
    h.step();
    h.step();
    assert_eq!(h.state().live_controls()[0].value, 0.0);
    to(&mut h, &clock, 8e-3);
    let tapped: Vec<&str> = h.state().live_events()[before..]
        .iter()
        .map(|e| e.what.as_str())
        .filter(|w| w.starts_with("XB:"))
        .collect();
    assert_eq!(tapped, ["XB:pressed = 1", "XB:pressed = 0"]);
}

/// A PWM source driving a red LED through 220 Ω.
const LED_PWM: &str = r#"format = 1

[simulation]
command = ".tran 0 4m"

[[part]]
name = "V1"
element = "V"
at = [0, 0]
value = "PULSE(0 5 0 1u 1u 0.499m 1m)"

[[part]]
name = "R1"
element = "R"
at = [4, -4]
rotation = 270
value = "220"

[[part]]
name = "XLED"
component = "led"
at = [10, -4]

[[wire]]
from = [0, 0]
to = [4, -4]

[[wire]]
from = [8, -4]
to = [10, -4]

[[ground]]
at = [0, 4]

[[ground]]
at = [10, 0]
"#;

#[test]
fn an_led_glows_with_its_average_current() {
    let (mut h, clock) = schematic("led", LED_PWM);
    start(&mut h);
    assert_eq!(h.state().live_brightness("XLED"), Some(0.0));
    to(&mut h, &clock, 25e-3);
    // Half of about 14 mA, over 20 mA when fully lit: about a third.
    let brightness = h.state().live_brightness("XLED").unwrap();
    assert!((0.3..0.38).contains(&brightness), "{brightness}");
    // The pointer over it says its average current and how brightly it is lit.
    h.key_press(Key::F);
    h.step();
    h.step();
    h.hover_at(screen(&h, [10.0, -2.0]));
    for _ in 0..5 {
        h.step();
    }
    let lit = format!("{:.0} % lit", 100.0 * brightness);
    assert!(
        h.query_all_by_label_contains(&format!("average over the last 20 ms, {lit}"))
            .next()
            .is_some(),
        "no glow readout ({lit})"
    );
    // Its current is plottable without a run again.
    h.state_mut().probe_at([10.0, -4.0]);
    let names = h.state().waves().unwrap().trace_names(0);
    assert!(names.contains(&"I(XLED:a)".to_string()), "{names:?}");
}

#[test]
fn a_command_that_cannot_run_live_says_why() {
    let mut document =
        Document::open(repository().join("examples/schematics/divider_pot.simf")).unwrap();
    document.change("command", |s| s.command = ".op".into());
    let (mut h, _clock) = window(document);
    h.state_mut().run_live();
    h.step();
    h.state_mut().wait_for_live();
    let said = h.state().status().unwrap().to_string();
    assert!(said.contains("Run live needs one .tran command"), "{said}");
    assert!(h.state().problems()[0].command);
}
