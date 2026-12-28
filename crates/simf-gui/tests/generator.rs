//! The signal generator: what its panel's keys set, as undo steps of its part's
//! parameters with no run going on, and as changes at the run's time during Play, which
//! stay on the part when the run stops; then its front panel, worked as a student works it,
//! read against arithmetic on the wave and against the scope, meters and Graphs.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, Vec2,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_core::waveform::Shape;
use simf_gui::run::ManualClock;
use simf_gui::run::State;
use simf_gui::run::generator::Field;
use simf_gui::run::scope::MeasureKind;
use simf_gui::waves::PlotKind;
use simf_gui::{Drawer, GeneratorKey, SimfApp};
use simf_schematic::{Document, Point};

fn folder(test: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("simf-gui-generator-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A signal generator X1 at (0, 0) with `parameters` (TOML lines), its `+` (at
/// (11, 1)) named `out`, its `−` (at (11, 4)) grounded.
fn circuit(command: &str, parameters: &str) -> String {
    format!(
        "format = 1\n[simulation]\ncommand = \"{command}\"\n\
         [[part]]\nname = \"X1\"\ncomponent = \"signal_generator\"\nat = [0, 0]\n\
         {parameters}\n\
         [[ground]]\nat = [11, 4]\n\
         [[label]]\nname = \"out\"\nat = [11, 1]\n"
    )
}

fn open(test: &str, text: &str) -> SimfApp {
    let path = folder(test).join("circuit.simf");
    std::fs::write(&path, text).unwrap();
    SimfApp::new(Document::open(&path).unwrap(), Vec::new())
}

fn press(app: &mut SimfApp, key: GeneratorKey) {
    app.press_generator("X1", key).unwrap();
}

fn typed(app: &mut SimfApp, keys: &str) {
    for c in keys.chars() {
        press(app, GeneratorKey::Press(c));
    }
}

/// The part's parameter `name`, as the file keeps it.
fn parameter(app: &SimfApp, name: &str) -> Option<String> {
    app.document()
        .schematic()
        .part_named("X1")
        .unwrap()
        .parameters
        .get(name)
        .cloned()
}

fn unit(field: Field, name: &str) -> GeneratorKey {
    GeneratorKey::Unit(
        *field
            .units()
            .iter()
            .find(|u| u.name == name)
            .expect("a unit of the field"),
    )
}

#[test]
fn a_knob_turned_through_many_detents_is_one_undo_step() {
    let mut app = open("knob", &circuit(".tran 0 10m", ""));
    let view = app.generator_view("X1").unwrap();
    assert_eq!(view.settings.get(Field::Frequency).get(), 1e3);
    assert!(view.on, "ideal and on when placed (Q2)");
    // The lit digit starts on the leading one (the kHz) and moves down to the Hz.
    assert_eq!(
        app.generator_cursor("X1").unwrap(),
        (Field::Frequency, 3, String::new())
    );
    for _ in 0..3 {
        press(&mut app, GeneratorKey::Right);
    }
    assert_eq!(app.generator_cursor("X1").unwrap().1, 0);
    assert_eq!(
        app.document().undo_label(),
        None,
        "moving the digit edits nothing"
    );
    for _ in 0..40 {
        press(&mut app, GeneratorKey::Turn(1));
    }
    assert_eq!(parameter(&app, "frequency").as_deref(), Some("1040"));
    assert_eq!(app.document().undo_label(), Some("X1: frequency"));
    // Another value is a step of its own; the same value again after it is another.
    press(&mut app, GeneratorKey::Field(Field::Amplitude));
    press(&mut app, GeneratorKey::Turn(1));
    assert_eq!(parameter(&app, "amplitude").as_deref(), Some("2"));
    assert_eq!(app.document().undo_label(), Some("X1: amplitude"));
    app.document_mut().undo();
    assert_eq!(parameter(&app, "amplitude"), None);
    app.document_mut().undo();
    assert_eq!(
        parameter(&app, "frequency"),
        None,
        "the 40 detents in one step"
    );
    assert!(!app.document().is_dirty());
    // Down past the limit: the limit, and the display says so.
    press(&mut app, GeneratorKey::Field(Field::Amplitude));
    press(&mut app, GeneratorKey::Turn(-5));
    assert_eq!(parameter(&app, "amplitude").as_deref(), Some("0"));
    assert_eq!(app.generator_note("X1"), Some("min 0 Vpp"));
}

#[test]
fn the_keypad_sets_a_value_in_the_unit_pressed() {
    let mut app = open("keypad", &circuit(".tran 0 10m", ""));
    typed(&mut app, "2.5");
    assert_eq!(app.generator_cursor("X1").unwrap().2, "2.5");
    press(&mut app, unit(Field::Frequency, "kHz"));
    assert_eq!(parameter(&app, "frequency").as_deref(), Some("2500"));
    assert_eq!(
        app.generator_cursor("X1").unwrap().2,
        "",
        "the entry is done"
    );
    // Enter: the base unit. A sign, and ⌫.
    press(&mut app, GeneratorKey::Field(Field::Offset));
    typed(&mut app, "1.55");
    press(&mut app, GeneratorKey::Back);
    press(&mut app, GeneratorKey::Press('-'));
    press(&mut app, GeneratorKey::Enter);
    assert_eq!(parameter(&app, "offset").as_deref(), Some("-1.5"));
    // Esc, or another value chosen, drops an entry.
    typed(&mut app, "3");
    press(&mut app, GeneratorKey::Escape);
    press(&mut app, GeneratorKey::Enter);
    assert_eq!(parameter(&app, "offset").as_deref(), Some("-1.5"));
    typed(&mut app, "3");
    press(&mut app, GeneratorKey::Field(Field::Frequency));
    assert_eq!(
        app.generator_cursor("X1").unwrap(),
        (Field::Frequency, 3, String::new())
    );
    // Too much: the limit, and the note.
    typed(&mut app, "20");
    press(&mut app, unit(Field::Frequency, "MHz"));
    assert_eq!(parameter(&app, "frequency").as_deref(), Some("10000000"));
    assert_eq!(app.generator_note("X1"), Some("max 10 MHz"));
}

#[test]
fn the_shape_keys_choose_the_wave_and_the_fourth_value() {
    let mut app = open("shape", &circuit(".tran 0 10m", ""));
    // A sine has no duty cycle: the key does nothing.
    press(&mut app, GeneratorKey::Field(Field::Duty));
    assert_eq!(app.generator_cursor("X1").unwrap().0, Field::Frequency);
    press(&mut app, GeneratorKey::Shape(Shape::Square));
    assert_eq!(parameter(&app, "shape").as_deref(), Some("square"));
    assert_eq!(app.document().undo_label(), Some("X1: shape"));
    press(&mut app, GeneratorKey::Field(Field::Duty));
    assert_eq!(app.generator_cursor("X1").unwrap().0, Field::Duty);
    typed(&mut app, "25");
    press(&mut app, GeneratorKey::Enter);
    assert_eq!(parameter(&app, "duty").as_deref(), Some("25"));
    // To a triangle, the knob goes back to the frequency.
    press(&mut app, GeneratorKey::Shape(Shape::Triangle));
    assert_eq!(app.generator_cursor("X1").unwrap().0, Field::Frequency);
    assert_eq!(
        app.generator_view("X1").unwrap().settings.function().duty,
        0.25,
        "each value is kept, whatever the shape"
    );
    // OUTPUT off and on again: one step, written as set.
    press(&mut app, GeneratorKey::Output);
    assert_eq!(parameter(&app, "output").as_deref(), Some("0"));
    assert!(!app.generator_view("X1").unwrap().on);
    press(&mut app, GeneratorKey::Output);
    assert_eq!(parameter(&app, "output").as_deref(), Some("1"));
    assert_eq!(app.document().undo_label(), Some("X1: output"));
    app.document_mut().undo();
    assert_eq!(parameter(&app, "output"), None);
    assert_eq!(
        app.document().undo_label(),
        Some("X1: shape"),
        "the triangle"
    );
}

#[test]
fn a_value_written_as_a_formula_is_said_and_shown_as_its_default() {
    let mut app = open(
        "formula",
        &circuit(".tran 0 10m", "parameters = { frequency = \"{f}\" }"),
    );
    let view = app.generator_view("X1").unwrap();
    assert_eq!(view.settings.get(Field::Frequency).get(), 1e3);
    assert_eq!(view.problems.len(), 1, "{:?}", view.problems);
    assert!(view.problems[0].contains("`{f}`"), "{:?}", view.problems);
    // A value set on the panel takes its place.
    typed(&mut app, "5");
    press(&mut app, GeneratorKey::Enter);
    assert_eq!(parameter(&app, "frequency").as_deref(), Some("5"));
    assert!(app.generator_view("X1").unwrap().problems.is_empty());
}

#[test]
fn run_for_says_when_a_sine_needs_millions_of_steps() {
    let mut app = open(
        "long",
        &circuit(".tran 0 1", "parameters = { frequency = \"1Meg\" }"),
    );
    app.open_run_for();
    let dialog = app.run_for_dialog_mut().unwrap();
    assert_eq!(dialog.sine, Some(1e6));
    // A square needs no limit (its corners are its time points).
    let mut app = open(
        "square",
        &circuit(
            ".tran 0 1",
            "parameters = { frequency = \"1Meg\", shape = \"square\" }",
        ),
    );
    app.open_run_for();
    assert_eq!(app.run_for_dialog_mut().unwrap().sine, None);
}

fn until(app: &mut SimfApp, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(app) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "never: {what} ({:?}, {:?})",
            app.live_status(),
            app.status()
        );
        std::thread::sleep(Duration::from_millis(2));
        app.take_live();
    }
}

fn to(app: &mut SimfApp, clock: &ManualClock, t: f64) {
    clock.set(t);
    until(app, "the run reaches the clock", |a| {
        a.live_status().is_some_and(|s| s.time >= t)
    });
}

#[test]
fn during_play_the_panel_retunes_the_run_and_its_values_stay_at_stop() {
    let mut app = open("live", &circuit(".tran 0 10m", ""));
    let clock = Arc::new(ManualClock::new());
    app.set_live_clock(clock.clone());
    app.play();
    until(&mut app, "running", |a| {
        a.live_status().is_some_and(|s| s.state == State::Running)
    });
    to(&mut app, &clock, 1e-3);
    // The kHz digit up: 2 kHz from the run's time on, logged as an event.
    press(&mut app, GeneratorKey::Turn(1));
    assert_eq!(
        app.generator_view("X1")
            .unwrap()
            .settings
            .get(Field::Frequency)
            .get(),
        2e3
    );
    assert_eq!(
        parameter(&app, "frequency"),
        None,
        "the schematic is locked"
    );
    to(&mut app, &clock, 2e-3);
    assert!(
        app.live_events()
            .iter()
            .any(|e| e.what == "X1:out = sine 2 kHz 1 Vpp offset 0 V"),
        "{:?}",
        app.live_events()
    );
    press(&mut app, GeneratorKey::Output);
    assert!(!app.generator_view("X1").unwrap().on);
    to(&mut app, &clock, 3e-3);
    assert!(
        app.live_events().iter().any(|e| e.what.contains("output")),
        "{:?}",
        app.live_events()
    );
    app.stop();
    app.wait_for_live();
    // What it was left at is the part's, in one step.
    assert_eq!(parameter(&app, "frequency").as_deref(), Some("2000"));
    assert_eq!(parameter(&app, "output").as_deref(), Some("0"));
    assert_eq!(
        parameter(&app, "amplitude"),
        None,
        "only what the run changed"
    );
    assert_eq!(
        app.document().undo_label(),
        Some("Signal generator X1: values from the run")
    );
    app.document_mut().undo();
    assert_eq!(parameter(&app, "frequency"), None);
    assert_eq!(parameter(&app, "output"), None);
    // A run that changes nothing leaves no step.
    app.play();
    until(&mut app, "running", |a| {
        a.live_status().is_some_and(|s| s.state == State::Running)
    });
    app.stop();
    app.wait_for_live();
    assert_eq!(app.document().undo_label(), None);
}

fn running(app: &mut SimfApp) -> Arc<ManualClock> {
    let clock = Arc::new(ManualClock::new());
    app.set_live_clock(clock.clone());
    app.play();
    until(app, "running", |a| {
        a.live_status().is_some_and(|s| s.state == State::Running)
    });
    to(app, &clock, 1e-3);
    clock
}

#[test]
fn during_play_a_change_sends_the_part_s_own_values_with_it() {
    // 33.33 % is finer than the panel shows (33.3 %): the run keeps it.
    let mut app = open(
        "live-exact",
        &circuit(
            ".tran 0 10m",
            "parameters = { shape = \"square\", duty = \"33.33\" }",
        ),
    );
    let clock = running(&mut app);
    press(&mut app, GeneratorKey::Field(Field::Amplitude));
    press(&mut app, GeneratorKey::Turn(1));
    to(&mut app, &clock, 2e-3);
    assert!(
        app.live_events()
            .iter()
            .any(|e| e.what == "X1:out = square 1 kHz 2 Vpp offset 0 V duty 33.33 %"),
        "{:?}",
        app.live_events()
    );
    app.stop();
    app.wait_for_live();
    assert_eq!(parameter(&app, "amplitude").as_deref(), Some("2"));
    assert_eq!(parameter(&app, "duty").as_deref(), Some("33.33"));
}

#[test]
fn during_play_a_generator_with_a_formula_value_keeps_it() {
    let text = circuit(".tran 0 10m", "parameters = { frequency = \"{f}\" }").replace(
        "command = \".tran 0 10m\"",
        "command = \".tran 0 10m\"\ndirectives = [\".param f=5k\"]",
    );
    let mut app = open("live-formula", &text);
    let clock = running(&mut app);
    // The panel cannot know what `{f}` is: its values stay as the run has them.
    press(&mut app, GeneratorKey::Field(Field::Amplitude));
    press(&mut app, GeneratorKey::Turn(1));
    let note = app.generator_note("X1").map(str::to_string);
    assert!(
        note.as_deref().is_some_and(|n| n.contains("formula")),
        "{note:?}"
    );
    // OUTPUT still works.
    press(&mut app, GeneratorKey::Output);
    assert!(!app.generator_view("X1").unwrap().on);
    to(&mut app, &clock, 2e-3);
    let events = app.live_events();
    assert!(
        events.iter().any(|e| e.what.contains("output")),
        "{events:?}"
    );
    assert!(
        !events.iter().any(|e| e.what.starts_with("X1:out =")),
        "{events:?}"
    );
    app.stop();
    app.wait_for_live();
    assert_eq!(parameter(&app, "frequency").as_deref(), Some("{f}"));
    assert_eq!(parameter(&app, "amplitude"), None);
    assert_eq!(parameter(&app, "output").as_deref(), Some("0"));
}

// ---------------------------------------------------------------------------------
// The front panel, worked as a student works it: by the pointer on its keys and knob,
// and by the computer's keys.
// ---------------------------------------------------------------------------------

/// The capacitor of the RC low-pass: with 1 kΩ, its corner is 1 kHz.
const C_CORNER: &str = "159.15494309189535n";

/// A 1 kΩ load from `in` (wired at (14, 1)) to ground.
const LOAD: &str = "[[part]]\nname = \"R1\"\nelement = \"R\"\nat = [14, 1]\nvalue = \"1k\"\n\
                    [[wire]]\nfrom = [11, 1]\nto = [14, 1]\n[[ground]]\nat = [14, 5]\n";

/// The RC low-pass: R1 1 kΩ from `in` to `out` (14, 5), C1 from `out` to ground; an AC
/// voltmeter X3 (`+` at (16, 5), `−` grounded) reading `out` over 10 ms.
fn rc() -> String {
    format!(
        "[[part]]\nname = \"R1\"\nelement = \"R\"\nat = [14, 1]\nvalue = \"1k\"\n\
         [[wire]]\nfrom = [11, 1]\nto = [14, 1]\n\
         [[part]]\nname = \"C1\"\nelement = \"C\"\nat = [14, 5]\nvalue = \"{C_CORNER}\"\n\
         [[ground]]\nat = [14, 9]\n\
         [[label]]\nname = \"out\"\nat = [14, 5]\n\
         [[part]]\nname = \"X3\"\ncomponent = \"ac_voltmeter\"\nat = [16, 3]\n\
         parameters = {{ window = \"10m\" }}\n\
         [[wire]]\nfrom = [14, 5]\nto = [16, 5]\n[[ground]]\nat = [24, 5]\n"
    )
}

/// An oscilloscope X2 whose channel A (at (20, -5)) reads `in`.
const SCOPE: &str = "[[part]]\nname = \"X2\"\ncomponent = \"oscilloscope\"\nat = [20, -6]\n\
                     [[wire]]\nfrom = [11, 1]\nto = [11, -5]\n\
                     [[wire]]\nfrom = [11, -5]\nto = [20, -5]\n";

/// The generator X1 at (0, 0) with `parameters`, `in` at its `+`, its `−` grounded, and
/// `extra`.
fn bench(command: &str, parameters: &str, extra: &str) -> String {
    let parameters = if parameters.is_empty() {
        String::new()
    } else {
        format!("parameters = {{ {parameters} }}")
    };
    circuit(command, &parameters).replace(
        "name = \"out\"\nat = [11, 1]",
        "name = \"in\"\nat = [11, 1]",
    ) + extra
}

fn window(test: &str, text: &str) -> Harness<'static, SimfApp> {
    let app = open(test, text);
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .with_step_dt(0.05)
        .with_max_steps(12)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run();
    h
}

fn button(h: &Harness<'_, SimfApp>, pos: Pos2, pressed: bool) {
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
}

/// A click at `pos`, the pointer then moved off to a corner (a pointer resting on a
/// window keeps it repainting).
fn tap_at(h: &mut Harness<'_, SimfApp>, pos: Pos2) {
    h.hover_at(pos);
    h.step();
    button(h, pos, true);
    h.step();
    button(h, pos, false);
    h.step();
    h.hover_at(Pos2::new(5.0, 990.0));
    h.run();
}

/// A click on the key called `label`.
fn tap(h: &mut Harness<'_, SimfApp>, label: &str) {
    let at = h.get_by_label(label).rect().center();
    tap_at(h, at);
}

/// Keys of the panel, one after the other.
fn taps(h: &mut Harness<'_, SimfApp>, labels: &[&str]) {
    for label in labels {
        tap(h, label);
    }
}

/// `notches` of the mouse wheel (up: clockwise) over the knob.
fn wheel(h: &mut Harness<'_, SimfApp>, notches: f32) {
    let r = h.get_by_label("Generator knob").rect();
    let at = r.center() + Vec2::new(0.3 * r.width(), 0.0);
    h.hover_at(at);
    h.run();
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: Vec2::new(0.0, notches),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    h.run();
}

fn param(h: &Harness<'_, SimfApp>, name: &str) -> Option<String> {
    parameter(h.state(), name)
}

fn run_now(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().run();
    finished(h);
}

fn run_for(h: &mut Harness<'_, SimfApp>, seconds: f64) {
    h.state_mut().run_for(seconds);
    finished(h);
}

/// Takes the run's results, which must have no problem; then shows the panel again
/// (with no scope, the run brings Graphs to the front).
fn finished(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().wait_for_run();
    h.run();
    assert!(
        h.state().problems().is_empty(),
        "{:?}",
        h.state().problems()
    );
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run();
}

/// The last run's times and the values of `signal`.
fn data(h: &Harness<'_, SimfApp>, signal: &str) -> (Vec<f64>, Vec<f64>) {
    let d = &h.state().simulation().expect("results").runs[0].datasets[0];
    (
        d.axis
            .as_ref()
            .map(|a| a.values.clone())
            .unwrap_or_default(),
        d.signal(signal).expect("the signal").values.clone(),
    )
}

fn close(value: f64, expected: f64, tolerance: f64) {
    assert!(
        (value - expected).abs() <= tolerance * expected.abs().max(1.0),
        "{value} is not {expected}"
    );
}

#[test]
fn a_student_sets_a_square_by_keypad_and_reads_it_on_the_scope() {
    let mut h = window("student", &bench(".tran 0 10m", "", SCOPE));
    // 1 kHz over the default 1 kHz: no change, so nothing written.
    taps(&mut h, &["Square", "Keypad 1", "Unit kHz"]);
    taps(&mut h, &["Ampl", "Keypad 2", "Unit Vpp"]);
    taps(&mut h, &["Offset", "Keypad 1", "Enter"]);
    assert_eq!(param(&h, "shape").as_deref(), Some("square"));
    assert_eq!(param(&h, "frequency"), None);
    assert_eq!(
        h.state()
            .generator_view("X1")
            .unwrap()
            .settings
            .get(Field::Frequency)
            .get(),
        1e3
    );
    assert_eq!(param(&h, "amplitude").as_deref(), Some("2"));
    assert_eq!(param(&h, "offset").as_deref(), Some("1"));
    assert_eq!(h.state().document().undo_label(), Some("X1: offset"));
    run_for(&mut h, 10e-3);
    let mut s = h.state().scope_settings("X2").unwrap();
    s.measures = vec![
        (MeasureKind::Frequency, 0),
        (MeasureKind::PeakToPeak, 0),
        (MeasureKind::Mean, 0),
        (MeasureKind::Duty, 0),
    ];
    h.state_mut().set_scope_settings("X2", &s).unwrap();
    h.run();
    let m = h.state().scope_screen("X2").unwrap().measures.clone();
    // The data: 0 V to 2 V, edges of 10 ns, high from the start of each 1 ms.
    let (t, v) = data(&h, "V(in)");
    let (lo, hi) = v
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| {
            (a.min(x), b.max(x))
        });
    close(lo, 0.0, 1e-9);
    close(hi, 2.0, 1e-9);
    for (&t, &v) in t.iter().zip(&v) {
        let u = (1e3 * t).fract();
        if u > 1e-5 && u < 0.5 - 1e-5 {
            close(v, 2.0, 1e-9);
        } else if u > 0.5 + 1e-5 && u < 1.0 - 1e-5 {
            close(v, 0.0, 1e-9);
        }
    }
    close(m[0].unwrap(), 1000.0, 1e-9);
    close(m[1].unwrap(), hi - lo, 1e-12);
    // Over whole periods, the edges' halves cancel: 1 V.
    close(m[2].unwrap(), 1.0, 1e-4);
    let duty = m[3].unwrap();
    close(if duty > 1.0 { duty / 100.0 } else { duty }, 0.5, 1e-6);
}

#[test]
fn the_knob_lights_a_digit_carries_into_the_next_and_stops_at_the_limits() {
    let mut h = window("knob-panel", &bench(".tran 0 10m", "", ""));
    taps(&mut h, &["Keypad 9", "Keypad 9", "Keypad 9", "Enter"]);
    assert_eq!(param(&h, "frequency").as_deref(), Some("999"));
    // The leading digit lit, then down to the hertz.
    assert_eq!(h.state().generator_cursor("X1").unwrap().1, 2);
    taps(&mut h, &["Digit right", "Digit right"]);
    assert_eq!(h.state().generator_cursor("X1").unwrap().1, 0);
    wheel(&mut h, 1.0);
    assert_eq!(param(&h, "frequency").as_deref(), Some("1000"));
    assert_eq!(
        h.state().generator_cursor("X1").unwrap().1,
        0,
        "the digit stays"
    );
    let id = h
        .state()
        .document()
        .schematic()
        .part_named("X1")
        .unwrap()
        .id;
    assert_eq!(h.state().generator_faces()[&id].frequency, "1.000 kHz");
    // The entry and the knob on one value are one step.
    assert_eq!(h.state().document().undo_label(), Some("X1: frequency"));
    h.state_mut().document_mut().undo();
    assert_eq!(param(&h, "frequency"), None);
    assert_eq!(h.state().document().undo_label(), None);
    // ◀ stops at the largest digit (10 MHz).
    for _ in 0..8 {
        tap(&mut h, "Digit left");
    }
    assert_eq!(h.state().generator_cursor("X1").unwrap().1, 7);
    wheel(&mut h, 1.0);
    assert_eq!(param(&h, "frequency").as_deref(), Some("10000000"));
    assert_eq!(h.state().generator_note("X1"), Some("max 10 MHz"));
    // The amplitude stops at 0.
    tap(&mut h, "Ampl");
    wheel(&mut h, -3.0);
    assert_eq!(param(&h, "amplitude").as_deref(), Some("0"));
    assert_eq!(h.state().generator_note("X1"), Some("min 0 Vpp"));
    // The note goes after a while.
    for _ in 0..60 {
        h.step();
    }
    assert_eq!(h.state().generator_note("X1"), None);
}

#[test]
fn the_computer_s_keys_type_on_the_panel_that_was_clicked() {
    let mut h = window("keyboard", &bench(".tran 0 10m", "", ""));
    tap(&mut h, "Generator display");
    h.event(Event::Text("2.5".into()));
    h.run();
    assert_eq!(h.state().generator_cursor("X1").unwrap().2, "2.5");
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(param(&h, "frequency").as_deref(), Some("2.5"));
    // Backspace takes back a digit, not the selected part; Esc drops the entry.
    let id = h
        .state()
        .document()
        .schematic()
        .part_named("X1")
        .unwrap()
        .id;
    h.state_mut().document_mut().select([id]);
    h.event(Event::Text("37".into()));
    h.run();
    h.key_press(Key::Backspace);
    h.run();
    assert_eq!(h.state().generator_cursor("X1").unwrap().2, "3");
    assert!(h.state().document().schematic().part_named("X1").is_some());
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(h.state().generator_cursor("X1").unwrap().2, "");
    assert_eq!(param(&h, "frequency").as_deref(), Some("2.5"));
    // A click elsewhere takes the keys back: Backspace deletes the selection again.
    let off = h.state().canvas_rect().unwrap().left_top() + Vec2::new(20.0, 20.0);
    tap_at(&mut h, off);
    h.state_mut().document_mut().select([id]);
    h.event(Event::Text("4".into()));
    h.run();
    assert_eq!(h.state().generator_cursor("X1").unwrap().2, "");
}

fn part_id(h: &Harness<'_, SimfApp>, name: &str) -> simf_schematic::ItemId {
    h.state()
        .document()
        .schematic()
        .part_named(name)
        .unwrap()
        .id
}

#[test]
fn the_keys_go_back_to_the_sheet_when_the_panel_is_not_shown() {
    let mut h = window("keys-gone", &bench(".tran 0 10m", "", LOAD));
    // The panel had the keys, then another tab came to the front: typing changes
    // nothing on the hidden panel.
    tap(&mut h, "Generator display");
    h.state_mut().show_drawer(Drawer::Messages);
    h.run();
    h.event(Event::Text("3".into()));
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(h.state().generator_cursor("X1").unwrap().2, "");
    assert_eq!(param(&h, "frequency"), None);
    // Backspace deletes the selection again.
    let r1 = part_id(&h, "R1");
    h.state_mut().document_mut().select([r1]);
    h.key_press(Key::Backspace);
    h.run();
    assert!(h.state().document().schematic().part_named("R1").is_none());
    // The generator deleted while its panel had the keys: the sheet has them.
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run();
    tap(&mut h, "Generator display");
    let x1 = part_id(&h, "X1");
    h.state_mut().document_mut().select([x1]);
    h.key_press(Key::Delete);
    h.run();
    assert!(h.state().document().schematic().part_named("X1").is_none());
    h.state_mut().document_mut().undo();
    h.run();
    h.state_mut().document_mut().select([x1]);
    h.key_press(Key::Backspace);
    h.run();
    assert!(
        h.state().document().schematic().part_named("X1").is_none(),
        "the panel shown again has not been clicked: Backspace is the sheet's"
    );
}

#[test]
fn a_click_on_the_sheet_over_a_panel_scrolled_under_it_leaves_the_keys_to_the_sheet() {
    let two = bench(".tran 0 10m", "", "")
        + "[[part]]\nname = \"X2\"\ncomponent = \"signal_generator\"\nat = [0, 12]\n\
           [[ground]]\nat = [11, 16]\n";
    let mut h = window("keys-clip", &two);
    // Two panels are taller than the drawer: scrolled down, the first goes under the
    // sheet.
    let display = |h: &Harness<'_, SimfApp>| {
        h.get_all_by_label("Generator display")
            .next()
            .unwrap()
            .rect()
    };
    h.hover_at(display(&h).center());
    h.run();
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -400.0),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    h.run();
    let sheet = h.state().canvas_rect().unwrap();
    let first = display(&h);
    let at = Pos2::new(first.center().x, sheet.bottom() - 10.0);
    assert!(
        first.top() < at.y && at.y < first.bottom(),
        "the first panel's display is under the sheet: {first:?}, sheet {sheet:?}"
    );
    tap_at(&mut h, at);
    let x1 = part_id(&h, "X1");
    h.state_mut().document_mut().select([x1]);
    h.key_press(Key::Backspace);
    h.run();
    assert!(h.state().document().schematic().part_named("X1").is_none());
}

#[test]
fn another_document_s_generator_does_not_inherit_the_keys() {
    let text = bench(".tran 0 10m", "", "");
    let mut h = window("keys-doc", &text);
    tap(&mut h, "Generator display");
    let other = folder("keys-doc-other").join("other.simf");
    std::fs::write(&other, &text).unwrap();
    h.state_mut().open(&other);
    h.run();
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run();
    let x1 = part_id(&h, "X1");
    h.state_mut().document_mut().select([x1]);
    h.key_press(Key::Backspace);
    h.run();
    assert!(h.state().document().schematic().part_named("X1").is_none());
}

#[test]
fn a_triangle_of_symmetry_100_is_a_ramp_and_a_sine_through_an_rc_loses_its_gain() {
    let mut h = window("ramp", &bench(".tran 0 10m", "", &rc()));
    taps(
        &mut h,
        &[
            "Triangle", "Symm", "Keypad 1", "Keypad 0", "Keypad 0", "Unit %",
        ],
    );
    assert_eq!(param(&h, "symmetry").as_deref(), Some("100"));
    run_for(&mut h, 3e-3);
    // 1 Vpp from −0.5 V, rising over each whole period (through the 1 µΩ relay).
    let (t, v) = data(&h, "V(in)");
    for (&t, &v) in t.iter().zip(&v) {
        let u = (1e3 * t).fract();
        if u > 1e-6 && u < 1.0 - 1e-6 {
            close(v, u - 0.5, 1e-8);
        }
    }
    // A 2 Vpp sine at the corner: 1 V peak through 1/√2, read in RMS: 0.5 V.
    taps(&mut h, &["Sine", "Ampl", "Keypad 2", "Unit Vpp"]);
    run_for(&mut h, 30e-3);
    let (value, _) = h.state().meter_reading("X3").unwrap().unwrap();
    // 64 steps a period keep the RMS within 0.1 %.
    close(value, 0.5, 1e-3);
}

#[test]
fn a_knob_turn_makes_results_stale_and_undo_brings_them_back() {
    let mut h = window("stale", &bench(".tran 0 2m", "", LOAD));
    run_for(&mut h, 2e-3);
    assert!(!h.state().values_stale());
    wheel(&mut h, 1.0);
    wheel(&mut h, 1.0);
    assert_eq!(param(&h, "frequency").as_deref(), Some("3000"));
    assert!(h.state().values_stale());
    assert_eq!(h.state().document().undo_label(), Some("X1: frequency"));
    h.state_mut().document_mut().undo();
    h.run();
    assert!(!h.state().values_stale(), "the circuit run again");
}

#[test]
fn output_off_opens_the_lead_and_on_gives_the_wave() {
    let mut h = window("output", &bench(".tran 0 2m", "", LOAD));
    let id = h
        .state()
        .document()
        .schematic()
        .part_named("X1")
        .unwrap()
        .id;
    assert!(h.state().generator_faces()[&id].on, "on when placed");
    tap(&mut h, "OUTPUT");
    assert_eq!(param(&h, "output").as_deref(), Some("0"));
    assert!(!h.state().generator_faces()[&id].on);
    run_for(&mut h, 2e-3);
    // The open relay is 1 TΩ against the 1 kΩ load.
    let (_, v) = data(&h, "V(in)");
    assert!(v.iter().all(|v| v.abs() < 1e-8), "{v:?}");
    tap(&mut h, "OUTPUT");
    run_for(&mut h, 2e-3);
    // On: the 1 Vpp sine at every point (through the 1 µΩ relay).
    let (t, v) = data(&h, "V(in)");
    for (&t, &v) in t.iter().zip(&v) {
        close(v, 0.5 * (std::f64::consts::TAU * 1e3 * t).sin(), 1e-8);
    }
}

#[test]
fn op_gives_the_offset_and_ac_the_rc_s_gain_on_graphs() {
    let mut h = window(
        "op-ac",
        &bench(".op", "amplitude = \"2\", offset = \"1\"", &rc()),
    );
    run_now(&mut h);
    let d = &h.state().simulation().unwrap().runs[0].datasets[0];
    close(d.signal("V(in)").unwrap().values[0], 1.0, 1e-12);
    close(d.signal("V(out)").unwrap().values[0], 1.0, 1e-9);
    h.state_mut()
        .document_mut()
        .change("command", |s| s.command = ".ac dec 10 100 10k".into());
    run_now(&mut h);
    let d = &h.state().simulation().unwrap().runs[0].datasets[0];
    let f = &d.axis.as_ref().unwrap().values;
    let out = d.signal("V(out)").unwrap();
    let (re, im) = (&out.values, out.imaginary.as_ref().unwrap());
    let rc = 1e3 * simf_netlist::parse_value(C_CORNER).unwrap();
    assert_eq!(f.len(), 21);
    for k in 0..f.len() {
        // 2 Vpp is 1 V peak: H = 1 / (1 + jωRC).
        let w = std::f64::consts::TAU * f[k] * rc;
        let d = 1.0 + w * w;
        close(re[k], 1.0 / d, 1e-9);
        close(im[k], -w / d, 1e-9);
    }
    assert_eq!(h.state().waves().unwrap().plot().kind, PlotKind::Ac);
}

#[test]
fn saved_and_reopened_and_exported_it_runs_as_the_window_ran_it() {
    let mut h = window("save", &bench(".tran 0 3m", "", LOAD));
    taps(
        &mut h,
        &[
            "Square", "Keypad 2", "Unit kHz", "Duty", "Keypad 2", "Keypad 5", "Unit %",
        ],
    );
    run_now(&mut h);
    let path = folder("save-again").join("saved.simf");
    h.state_mut().document_mut().save_as(&path).unwrap();
    let again = SimfApp::new(Document::open(&path).unwrap(), Vec::new());
    assert_eq!(again.generator_view("X1"), h.state().generator_view("X1"));
    let cir = folder("save-cir").join("circuit.cir");
    h.state_mut().export_netlist_to(&cir).unwrap();
    let text = std::fs::read_to_string(&cir).unwrap();
    assert!(text.contains("signal_generator"), "{text}");
    assert!(text.contains("shape=\"square\""), "{text}");
    assert!(text.contains("frequency=2000"), "{text}");
    assert!(text.contains("duty=25"), "{text}");
    let cli = simf_netlist::simulate(&simf_netlist::parse_file(&cir).unwrap()).unwrap();
    let values = |s: &simf_netlist::Simulation| {
        let d = &s.runs[0].datasets[0];
        (
            d.axis.as_ref().unwrap().values.clone(),
            d.signal("V(in)").unwrap().values.clone(),
        )
    };
    assert_eq!(values(&cli), values(h.state().simulation().unwrap()));
}

/// The schematic's point `p` on the screen.
fn sheet(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1])
}

#[test]
fn pop_out_dock_a_double_click_and_show_its_panel_open_the_panel() {
    let mut h = window("pop", &bench(".tran 0 2m", "", ""));
    tap(&mut h, "Pop out");
    assert!(
        h.query_by_label("The panel of signal generator X1 is in its own window.")
            .is_some()
    );
    // Its keys work in its window.
    tap(&mut h, "Square");
    assert_eq!(param(&h, "shape").as_deref(), Some("square"));
    let dock = h.get_all_by_label("Dock").next().unwrap().rect().center();
    tap_at(&mut h, dock);
    assert!(h.query_by_label("Pop out").is_some());
    // The drawer on another tab: a double-click on the generator opens it again.
    h.state_mut().show_drawer(Drawer::Messages);
    h.run();
    assert!(h.query_by_label("Pop out").is_none());
    let at = sheet(&h, [5.0, 2.5]);
    h.hover_at(at);
    h.run();
    for pressed in [true, false, true, false] {
        button(&h, at, pressed);
    }
    h.run();
    assert_eq!(h.state().drawer(), Drawer::Instruments);
    assert!(h.query_by_label("Pop out").is_some());
    // And from the property pane.
    h.state_mut().show_drawer(Drawer::Messages);
    let id = h
        .state()
        .document()
        .schematic()
        .part_named("X1")
        .unwrap()
        .id;
    h.state_mut().document_mut().select([id]);
    h.run();
    tap(&mut h, "Show its panel");
    assert_eq!(h.state().drawer(), Drawer::Instruments);
}

#[test]
fn the_face_shows_the_wave_its_values_and_the_output_lamp() {
    let mut h = window("face", &bench(".tran 0 2m", "amplitude = \"250m\"", ""));
    let id = h
        .state()
        .document()
        .schematic()
        .part_named("X1")
        .unwrap()
        .id;
    let face = h.state().generator_faces()[&id].clone();
    assert_eq!(face.frequency, "1.000 kHz");
    assert_eq!(face.amplitude, "250 mVpp");
    assert!(face.on);
    // A sine's period from 0 up to its top at a quarter.
    assert_eq!(face.picture[0], [0.0, 0.0]);
    let top = face
        .picture
        .iter()
        .max_by(|a, b| a[1].total_cmp(&b[1]))
        .unwrap();
    close(top[0], 0.25, 1e-12);
    tap(&mut h, "Triangle");
    tap(&mut h, "OUTPUT");
    let face = h.state().generator_faces()[&id].clone();
    assert!(!face.on);
    assert_eq!(
        face.picture[0],
        [0.0, -1.0],
        "a triangle starts at its bottom"
    );
}

fn advance(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, from: f64, to: f64) {
    let start = Instant::now();
    let mut t = from;
    while t < to - 1e-12 {
        t = (t + 0.002).min(to);
        clock.set(t);
        while !h
            .state()
            .live_status()
            .is_some_and(|s| s.state == State::Running && s.time >= t)
        {
            assert!(start.elapsed() < Duration::from_secs(120), "stuck at {t}");
            std::thread::sleep(Duration::from_millis(1));
            h.step();
        }
    }
    h.step();
    h.step();
}

#[test]
fn live_the_panel_retunes_the_run_the_scope_follows_and_stop_keeps_it() {
    let clock = Arc::new(ManualClock::new());
    let mut text = bench(".tran 0 1", "", SCOPE);
    text += LOAD;
    let mut h = window("live-panel", &text);
    h.state_mut().set_live_clock(clock.clone());
    h.state_mut().play();
    let start = Instant::now();
    while !h
        .state()
        .live_status()
        .is_some_and(|s| s.state == State::Running)
    {
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(1));
        h.step();
    }
    // At 12.3 ms, three tenths into a cycle: a phase that started again would jump.
    advance(&mut h, &clock, 0.0, 12.3e-3);
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run();
    close(
        h.state().scope_screen("X2").unwrap().frequency.unwrap(),
        1e3,
        1e-6,
    );
    let at = h.state().live_status().unwrap().time;
    taps(&mut h, &["Keypad 2", "Unit kHz"]);
    advance(&mut h, &clock, 12.3e-3, 30e-3);
    close(
        h.state().scope_screen("X2").unwrap().frequency.unwrap(),
        2e3,
        1e-6,
    );
    assert!(
        h.state()
            .live_events()
            .iter()
            .any(|e| e.what == "X1:out = sine 2 kHz 1 Vpp offset 0 V" && e.time >= at),
        "{:?}",
        h.state().live_events()
    );
    // No point jumps by more than the 2 kHz sine's slope allows: the phase went on.
    let viewer = h.state().waves().unwrap();
    let plot = viewer.plot();
    let s = plot
        .signals
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case("V(in)"))
        .unwrap();
    let (table, column) = plot.runs.last().unwrap().table_of(s);
    let (t, v) = (table.x(), table.y(column));
    let slope = std::f64::consts::PI * 2e3 * 1.0;
    let mut across = 0;
    for k in 1..t.len() {
        assert!(
            (v[k] - v[k - 1]).abs() <= slope * (t[k] - t[k - 1]) + 1e-9,
            "a jump at {}",
            t[k]
        );
        if t[k - 1] <= at && t[k] > at {
            across += 1;
        }
    }
    assert_eq!(across, 1, "the change is among the points");
    // Esc drops what is typed on the panel; the run goes on.
    tap(&mut h, "Keypad 5");
    assert_eq!(h.state().generator_cursor("X1").unwrap().2, "5");
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(h.state().generator_cursor("X1").unwrap().2, "");
    assert!(h.state().is_live());
    // OUTPUT off during the run: the load sees nothing.
    tap(&mut h, "OUTPUT");
    advance(&mut h, &clock, 30e-3, 34e-3);
    let newest = h.state().waves().unwrap().newest("V(in)").unwrap();
    assert!(newest.abs() < 1e-8, "{newest}");
    assert_eq!(param(&h, "frequency"), None, "the schematic is locked");
    h.state_mut().stop();
    h.state_mut().wait_for_live();
    h.run();
    assert_eq!(param(&h, "frequency").as_deref(), Some("2000"));
    assert_eq!(param(&h, "output").as_deref(), Some("0"));
    assert_eq!(
        h.state().document().undo_label(),
        Some("Signal generator X1: values from the run")
    );
}
