//! The oscilloscope on the sheet: what its screen shows after a run and during a live
//! one, read against arithmetic on the test wave, and its settings kept on the part.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase,
    Vec2,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::run::scope::{
    Coupling, CursorMode, MeasureKind, Screen, ScreenState, Settings, TriggerMode,
};
use simf_gui::run::{ManualClock, State};
use simf_gui::{Drawer, SimfApp};
use simf_schematic::{Document, Point};

fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-scope-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .with_step_dt(0.05)
        // A tooltip after a hover takes a few frames to settle.
        .with_max_steps(12)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

/// The test wave: 0 → 5 V, period 1 ms, rise = fall = 10 µs, 240 µs flat on top.
const WAVE: &str = "PULSE(0 5 0 10u 10u 240u 1m)";

/// A source V1 of `source` at (0, 0) (grounded at (0, 4)), its top wired to (10, 0) and
/// named `out`; a scope X1 at (10, -1), whose channel A (its pin at (10, 0)) is on
/// `out`, and `extra` after it.
fn circuit(command: &str, source: &str, extra: &str) -> String {
    format!(
        "format = 1\n[simulation]\ncommand = \"{command}\"\n\
         [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [0, 0]\nvalue = \"{source}\"\n\
         [[ground]]\nat = [0, 4]\n\
         [[wire]]\nfrom = [0, 0]\nto = [10, 0]\n\
         [[label]]\nname = \"out\"\nat = [10, 0]\n\
         [[part]]\nname = \"X1\"\ncomponent = \"oscilloscope\"\nat = [10, -1]\n{extra}"
    )
}

fn open(test: &str, text: &str) -> Harness<'static, SimfApp> {
    let path = folder(test).join("circuit.simf");
    std::fs::write(&path, text).unwrap();
    harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()))
}

fn run_for(h: &mut Harness<'_, SimfApp>, seconds: f64) {
    h.state_mut().run_for(seconds);
    h.state_mut().wait_for_run();
    h.run();
    assert!(
        h.state().problems().is_empty(),
        "{:?}",
        h.state().problems()
    );
}

/// The name of the sheet's oscilloscope: `X1` in the files here, `Scope1` placed new.
fn scope(h: &Harness<'_, SimfApp>) -> String {
    h.state()
        .document()
        .schematic()
        .parts
        .iter()
        .find(|p| p.kind == simf_schematic::PartKind::Component("oscilloscope".into()))
        .map(|p| p.name.clone())
        .expect("a scope on the sheet")
}

fn screen(h: &Harness<'_, SimfApp>) -> Screen {
    h.state().scope_screen(&scope(h)).expect("a scope").clone()
}

fn settings(h: &Harness<'_, SimfApp>) -> Settings {
    h.state().scope_settings(&scope(h)).expect("a scope")
}

fn press(h: &mut Harness<'_, SimfApp>, button: &str) {
    let name = scope(h);
    h.state_mut().press_scope(&name, button).unwrap();
    h.run();
}

fn set(h: &mut Harness<'_, SimfApp>, change: impl FnOnce(&mut Settings)) {
    let mut s = settings(h);
    change(&mut s);
    h.state_mut().set_scope_settings("X1", &s).unwrap();
    h.run();
}

fn close(value: f64, expected: f64, tolerance: f64) {
    assert!(
        (value - expected).abs() <= tolerance * expected.abs().max(1.0),
        "{value} is not {expected}"
    );
}

/// The test wave's rising crossing of 2.5 V in period `p`.
fn rise(p: usize) -> f64 {
    p as f64 * 1e-3 + 5e-6
}

#[test]
fn a_scope_on_the_test_wave_runs_untriggered_at_0_v_and_triggers_at_its_middle() {
    let mut h = open("first", &circuit(".tran 0 10m", WAVE, ""));
    // Before a run it is dark, saying what to do.
    let s = screen(&h);
    assert_eq!(s.state, None);
    assert!(s.dark.as_deref().unwrap().contains("Play"), "{s:?}");
    assert_eq!(
        h.state().scope_channels("X1").unwrap(),
        ["V(out)", "not connected", "not connected", "not connected"]
    );
    run_for(&mut h, 10e-3);
    // The 0–5 V wave never rises through 0 V: the newest screen, untriggered.
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Auto), "{s:?}");
    let sweep = s.sweep.unwrap();
    assert_eq!(sweep.trigger, None);
    close(sweep.end, 10e-3, 1e-12);
    close(sweep.start, 0.0, 1e-12);
    assert!(!s.traces[0].is_empty());
    assert!(s.traces[1].is_empty(), "B has no wire, so it is off");
    close(s.frequency.unwrap(), 1000.0, 1e-9);
    // LEVEL's push: the middle, 2.5 V, and the trigger at the last crossing whose
    // screen ends by the end of the run, at the screen's centre.
    press(&mut h, "level");
    assert_eq!(settings(&h).level, 2.5);
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Triggered));
    let sweep = s.sweep.unwrap();
    close(sweep.trigger.unwrap(), rise(4), 1e-9);
    close(0.5 * (sweep.start + sweep.end), rise(4), 1e-9);
    // Its knobs are the part's settings: saved, but no step of undo, and the results
    // stay current.
    assert!(h.state().document().is_dirty());
    assert_eq!(h.state().document().undo_label(), None);
    assert!(!h.state().scope_screen("X1").unwrap().dark.is_some());
}

#[test]
fn measurements_and_autoset_read_the_test_wave_by_arithmetic() {
    let mut h = open("measure", &circuit(".tran 0 10m", WAVE, ""));
    run_for(&mut h, 10e-3);
    set(&mut h, |s| {
        s.measures = vec![
            (MeasureKind::Frequency, 0),
            (MeasureKind::Duty, 0),
            (MeasureKind::PeakToPeak, 0),
            (MeasureKind::Max, 0),
            (MeasureKind::Mean, 0),
        ];
    });
    let m = screen(&h).measures;
    close(m[0].unwrap(), 1000.0, 1e-9);
    close(m[1].unwrap(), 0.25, 1e-9);
    close(m[2].unwrap(), 5.0, 1e-12);
    close(m[3].unwrap(), 5.0, 1e-12);
    // Ten periods, each 5 V for 240 µs and half of that for the 20 µs of its edges.
    close(m[4].unwrap(), 5.0 * (240e-6 + 10e-6) / 1e-3, 1e-9);
    press(&mut h, "autoset");
    let s = settings(&h);
    assert_eq!(s.channels[0].scale, 1.0);
    assert_eq!(s.channels[0].position, -2.5);
    assert_eq!(s.time, 500e-6);
    assert_eq!(s.level, 2.5);
    assert_eq!(s.mode, TriggerMode::Auto);
    let screen = screen(&h);
    assert_eq!(screen.state, Some(ScreenState::Triggered));
    // The screen ends 2.5 ms after the trigger: the last rise by 7.5 ms.
    close(screen.sweep.unwrap().trigger.unwrap(), rise(7), 1e-9);
}

#[test]
fn normal_waits_force_sweeps_and_single_holds() {
    let mut h = open("modes", &circuit(".tran 0 10m", WAVE, ""));
    run_for(&mut h, 10e-3);
    set(&mut h, |s| {
        s.mode = TriggerMode::Normal;
        s.level = 6.0;
    });
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Wait));
    assert_eq!(s.sweep, None);
    assert!(s.traces[0].is_empty());
    // FORCE: one sweep, untriggered, ending at the end; it waits on.
    press(&mut h, "force");
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Wait));
    assert_eq!(s.sweep.unwrap().trigger, None);
    close(s.sweep.unwrap().end, 10e-3, 1e-12);
    assert!(!s.traces[0].is_empty());
    // SINGLE after a run: the run's first trigger, and STOP.
    set(&mut h, |s| s.level = 2.5);
    press(&mut h, "single");
    assert_eq!(settings(&h).mode, TriggerMode::Single);
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Stop));
    close(s.sweep.unwrap().trigger.unwrap(), rise(0), 1e-9);
    // RUN/STOP freezes the screen as it is; turning the time per division then widens
    // it round the same trigger.
    set(&mut h, |s| s.mode = TriggerMode::Auto);
    let before = screen(&h);
    assert_eq!(
        before.state,
        Some(ScreenState::Triggered),
        "{:?} {before:?}",
        settings(&h)
    );
    press(&mut h, "run/stop");
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Stop));
    assert_eq!(s.sweep, before.sweep);
    set(&mut h, |s| s.time = 2e-3);
    let s = screen(&h);
    assert_eq!(s.sweep.unwrap().trigger, before.sweep.unwrap().trigger);
    close(s.sweep.unwrap().end - s.sweep.unwrap().start, 20e-3, 1e-12);
    press(&mut h, "run/stop");
    // Running again at 2 ms/div: no trigger of the 10 ms run has a 20 ms screen round it.
    assert_eq!(screen(&h).state, Some(ScreenState::Auto));
}

#[test]
fn ac_coupling_centres_an_offset_gnd_is_flat_and_invert_turns_it_over() {
    // A 1 kHz sine of 1 V on 2 V, for 0.5 s: AC coupling's 10 Hz corner has long settled.
    let mut h = open("coupling", &circuit(".tran 0 0.5 0 5u", "SIN(2 1 1k)", ""));
    h.state_mut().run();
    h.state_mut().wait_for_run();
    h.run();
    set(&mut h, |s| {
        s.measures = vec![(MeasureKind::Mean, 0), (MeasureKind::Max, 0)];
        s.level = 2.0;
    });
    let m = screen(&h).measures;
    close(m[0].unwrap(), 2.0, 1e-3);
    set(&mut h, |s| {
        s.channels[0].coupling = Coupling::Ac;
        s.level = 0.0;
    });
    let m = screen(&h).measures;
    assert!(m[0].unwrap().abs() < 2e-3, "{m:?}");
    close(m[1].unwrap(), 1.0, 2e-2);
    assert_eq!(screen(&h).state, Some(ScreenState::Triggered));
    set(&mut h, |s| s.channels[0].invert = true);
    let m = screen(&h).measures;
    assert!(m[0].unwrap().abs() < 2e-3);
    close(m[1].unwrap(), 1.0, 2e-2);
    set(&mut h, |s| {
        s.channels[0].coupling = Coupling::Gnd;
        s.channels[0].invert = false;
    });
    let s = screen(&h);
    assert!(s.traces[0].iter().all(|&(_, v)| v == 0.0));
    assert_eq!(s.measures[1], Some(0.0));
}

#[test]
fn other_runs_leave_it_dark_with_the_reason() {
    let mut h = open("dark", &circuit(".op", WAVE, ""));
    h.state_mut().run();
    h.state_mut().wait_for_run();
    h.run();
    assert!(
        screen(&h)
            .dark
            .as_deref()
            .unwrap()
            .contains("a run in time")
    );
    // A change of the circuit makes the screen stale.
    let mut h = open("stale", &circuit(".tran 0 10m", WAVE, ""));
    run_for(&mut h, 10e-3);
    assert_eq!(screen(&h).dark, None);
    h.state_mut().document_mut().change("value", |s| {
        let v1 = s.parts.iter_mut().find(|p| p.name == "V1").unwrap();
        v1.value = "PULSE(0 3 0 10u 10u 240u 1m)".into();
    });
    h.run();
    assert!(screen(&h).dark.as_deref().unwrap().contains("changed"));
}

#[test]
fn a_scope_wired_only_at_b_turns_b_on_and_triggers_on_it() {
    // X1 a row up: its pin b, not a, is on `out`.
    let text = circuit(".tran 0 10m", WAVE, "").replace("at = [10, -1]", "at = [10, -2]");
    let h = open("only-b", &text);
    assert_eq!(
        h.state().scope_channels("X1").unwrap(),
        ["not connected", "V(out)", "not connected", "not connected"]
    );
    let s = settings(&h);
    let on: Vec<bool> = s.channels.iter().map(|c| c.on).collect();
    assert_eq!(on, [false, true, false, false]);
    assert_eq!((s.selected, s.source), (1, 1));
}

#[test]
fn a_bad_saved_setting_falls_back_to_its_default_and_is_named() {
    let h = open(
        "bad",
        &circuit(
            ".tran 0 10m",
            WAVE,
            "settings = { \"a.scale\" = \"lots\", time = \"0.002\" }\n",
        ),
    );
    let s = settings(&h);
    assert_eq!(s.channels[0].scale, 1.0);
    assert_eq!(s.time, 2e-3);
    let warnings = h.state().scope_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("X1: setting `a.scale` = `lots`"));
}

#[test]
fn live_the_screen_triggers_and_stop_freezes_only_the_scope() {
    let clock = Arc::new(ManualClock::new());
    let mut h = open(
        "live",
        &circuit(
            ".tran 0 1",
            WAVE,
            "settings = { \"trigger.level\" = \"2.5\" }\n",
        ),
    );
    h.state_mut().set_live_clock(clock.clone());
    h.state_mut().play();
    running(&mut h);
    let start = Instant::now();
    let mut t = 0.0;
    let mut to = |h: &mut Harness<'_, SimfApp>, until: f64| {
        while t < until {
            t += 0.002;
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
    };
    to(&mut h, 0.02);
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Triggered), "{s:?}");
    let trigger = s.sweep.unwrap().trigger.unwrap();
    // A rise of the wave, with a full half screen after it by now.
    let p = ((trigger - 5e-6) / 1e-3).round();
    close(trigger, p * 1e-3 + 5e-6, 1e-9);
    assert!(trigger + 5e-3 <= h.state().live_status().unwrap().time + 1e-12);
    close(s.frequency.unwrap(), 1000.0, 1e-6);
    // RUN/STOP freezes the screen; the run goes on.
    press(&mut h, "run/stop");
    let held = screen(&h);
    assert_eq!(held.state, Some(ScreenState::Stop));
    to(&mut h, 0.04);
    assert_eq!(h.state().live_status().unwrap().state, State::Running);
    assert_eq!(screen(&h).sweep, held.sweep);
    press(&mut h, "run/stop");
    to(&mut h, 0.05);
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Triggered));
    assert!(s.sweep.unwrap().trigger.unwrap() > trigger + 0.02);
    // After Stop, it goes dark.
    h.state_mut().stop();
    let start = Instant::now();
    while h.state().is_live() {
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(1));
        h.step();
    }
    h.run();
    assert!(screen(&h).dark.is_some());
}

// The front panel, worked as a student works it: by the pointer on its keys, knobs and
// screen.

fn button(h: &Harness<'_, SimfApp>, pos: Pos2, pressed: bool) {
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
}

/// A click of the primary button at `pos`.
fn tap_at(h: &mut Harness<'_, SimfApp>, pos: Pos2) {
    h.hover_at(pos);
    h.run();
    button(h, pos, true);
    h.run();
    button(h, pos, false);
    h.run();
}

/// A click at `pos`, then the pointer off to a corner.
fn tap_off(h: &mut Harness<'_, SimfApp>, pos: Pos2) {
    h.hover_at(pos);
    h.step();
    button(h, pos, true);
    h.step();
    button(h, pos, false);
    h.step();
    h.hover_at(Pos2::new(5.0, 990.0));
    h.run();
}

/// Where the key, knob or screen called `label` is.
fn rect(h: &Harness<'_, SimfApp>, label: &str) -> Rect {
    h.get_by_label(label).rect()
}

/// A click on the middle of the key called `label`.
fn tap(h: &mut Harness<'_, SimfApp>, label: &str) {
    let at = rect(h, label).center();
    tap_at(h, at);
}

/// A drag with the primary button from `from` to `to`.
fn drag(h: &mut Harness<'_, SimfApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run();
    button(h, from, true);
    h.run();
    for k in 1..=6 {
        h.hover_at(from + (to - from) * (k as f32 / 6.0));
        h.run();
    }
    button(h, to, false);
    h.run();
}

/// A point on knob `label` off its centre (no push), inside its ring.
fn edge(h: &Harness<'_, SimfApp>, label: &str) -> Pos2 {
    let r = rect(h, label);
    r.center() + Vec2::new(0.3 * r.width(), 0.0)
}

/// `notches` of the mouse wheel (up: clockwise) over knob `label`.
fn wheel(h: &mut Harness<'_, SimfApp>, label: &str, notches: f32) {
    let at = edge(h, label);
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

/// Clicks knob `label`'s edge (it takes the keyboard) and presses `key` `times` times.
fn keys(h: &mut Harness<'_, SimfApp>, label: &str, key: Key, times: usize) {
    let at = edge(h, label);
    tap_at(h, at);
    for _ in 0..times {
        h.key_press(key);
        h.run();
    }
}

/// The schematic's point `p` on the screen.
fn sheet(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    let pos = a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1]);
    let canvas = h.state().canvas_rect().expect("the canvas was drawn");
    assert!(canvas.shrink(4.0).contains(pos), "{p:?} is off {canvas:?}");
    pos
}

/// The test wave's circuit with its scope, run for 10 ms: the drawer is on its panel.
fn ran(test: &str) -> Harness<'static, SimfApp> {
    let mut h = open(test, &circuit(".tran 0 10m", WAVE, ""));
    run_for(&mut h, 10e-3);
    assert_eq!(h.state().drawer(), Drawer::Instruments);
    h
}

#[test]
fn a_student_places_a_scope_wires_it_and_reads_the_test_wave_on_its_panel() {
    let text = circuit(".tran 0 10m", WAVE, "");
    let without = &text[..text.find("[[part]]\nname = \"X1\"").unwrap()];
    let mut h = open("place", without);
    assert!(h.state().scope_channels("Scope1").is_none(), "no scope yet");
    // Zoomed out with the wheel, for room beside the source.
    let middle = h.state().canvas_rect().unwrap().center();
    h.hover_at(middle);
    h.run();
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -300.0),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    h.run();
    // From the parts list, onto the sheet.
    h.get_by_label("Oscilloscope").scroll_to_me();
    h.run();
    h.get_by_label("Oscilloscope").click();
    h.run();
    let at = sheet(&h, [14.0, -1.0]);
    tap_at(&mut h, at);
    h.key_press(Key::Escape);
    h.run();
    let x1 = h
        .state()
        .document()
        .schematic()
        .part_named("Scope1")
        .unwrap()
        .clone();
    assert_eq!(x1.at, Point::new(14, -1));
    // Its channels have no wire: they say so, and give no warning.
    assert_eq!(
        h.state().scope_channels("Scope1").unwrap(),
        vec![super_nc(); 4]
    );
    let netlist = h.state_mut().netlist_text().unwrap();
    assert!(!netlist.contains("not connected"), "{netlist}");
    // A wire from the source to channel A: A is lit and selected.
    h.key_press(Key::W);
    h.run();
    for p in [[10.0, 0.0], [14.0, 0.0]] {
        let at = sheet(&h, p);
        tap_at(&mut h, at);
    }
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(h.state().scope_channels("Scope1").unwrap()[0], "V(out)");
    let s = settings(&h);
    assert!(s.channels[0].on && !s.channels[1].on);
    assert_eq!(s.selected, 0);
    // Run for 10 ms: the drawer shows the panel, running untriggered at 0 V.
    run_for(&mut h, 10e-3);
    assert_eq!(h.state().drawer(), Drawer::Instruments);
    assert_eq!(screen(&h).state, Some(ScreenState::Auto));
    // A click on LEVEL's centre: 2.5 V, and triggered at the crossing.
    let level = rect(&h, "Trigger LEVEL").center();
    tap_at(&mut h, level);
    assert_eq!(settings(&h).level, 2.5);
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Triggered));
    close(s.sweep.unwrap().trigger.unwrap(), rise(4), 1e-9);
    // MEASURE › Add (Freq), Type to Duty, Add.
    tap(&mut h, "MEASURE");
    tap(&mut h, "Add");
    tap(&mut h, "Type: Freq");
    tap(&mut h, "Type: Period");
    assert!(h.query_by_label("Type: Duty").is_some());
    tap(&mut h, "Add");
    assert_eq!(
        settings(&h).measures,
        [(MeasureKind::Frequency, 0), (MeasureKind::Duty, 0)]
    );
    let m = screen(&h).measures;
    close(m[0].unwrap(), 1000.0, 1e-9);
    close(m[1].unwrap(), 0.25, 1e-9);
    // Clear empties the list.
    tap(&mut h, "Clear");
    assert!(settings(&h).measures.is_empty());
    // AUTOSET: the values of the test wave's arithmetic.
    tap(&mut h, "AUTOSET");
    let s = settings(&h);
    assert_eq!(
        (s.channels[0].scale, s.channels[0].position, s.time, s.level),
        (1.0, -2.5, 500e-6, 2.5)
    );
}

fn super_nc() -> String {
    "not connected".to_string()
}

#[test]
fn the_knobs_turn_by_drag_wheel_and_keys_and_their_push_sets_them_back() {
    let mut h = ran("knobs");
    // Vertical SCALE: a notch clockwise is the next smaller step.
    wheel(&mut h, "Vertical SCALE", 1.0);
    assert_eq!(settings(&h).channels[0].scale, 0.5);
    // Dragged up two and a half detents: two steps.
    let from = edge(&h, "Vertical SCALE");
    drag(
        &mut h,
        from,
        from - Vec2::new(0.0, 2.5 * simf_gui::knob::DRAG_PER_DETENT),
    );
    assert_eq!(settings(&h).channels[0].scale, 0.1);
    // Three presses of the down arrow, once it has the keyboard: three steps back.
    keys(&mut h, "Vertical SCALE", Key::ArrowDown, 3);
    assert_eq!(settings(&h).channels[0].scale, 1.0);
    // Vertical POSITION: 1/50 of a division a detent; its push sets it back to 0.
    keys(&mut h, "Vertical POSITION", Key::ArrowUp, 5);
    assert_eq!(settings(&h).channels[0].position, 0.1);
    wheel(&mut h, "Vertical POSITION", -2.0);
    assert_eq!(settings(&h).channels[0].position, 0.06);
    let centre = rect(&h, "Vertical POSITION").center();
    tap_at(&mut h, centre);
    assert_eq!(settings(&h).channels[0].position, 0.0);
    // LEVEL: 125 detents of 1/50 of A's volt per division, to 2.5 V: triggered.
    wheel(&mut h, "Trigger LEVEL", 125.0);
    assert_eq!(settings(&h).level, 2.5);
    let centred = screen(&h).sweep.unwrap();
    close(centred.trigger.unwrap(), rise(4), 1e-9);
    // Horizontal SCALE: counterclockwise, the next longer step.
    wheel(&mut h, "Horizontal SCALE", -1.0);
    assert_eq!(settings(&h).time, 2e-3);
    wheel(&mut h, "Horizontal SCALE", 1.0);
    assert_eq!(settings(&h).time, 1e-3);
    // Horizontal POSITION: clockwise moves the trigger point right, half a division in
    // 25 detents; the screen's centre is then half a division before the trigger, and
    // a later trigger fits.
    keys(&mut h, "Horizontal POSITION", Key::ArrowRight, 25);
    assert_eq!(settings(&h).delay, -0.5e-3);
    let moved = screen(&h).sweep.unwrap();
    let trigger = moved.trigger.unwrap();
    close(trigger, rise(5), 1e-9);
    close(0.5 * (moved.start + moved.end), trigger - 0.5e-3, 1e-9);
    let centre = rect(&h, "Horizontal POSITION").center();
    tap_at(&mut h, centre);
    assert_eq!(settings(&h).delay, 0.0);
    // No knob made a step of undo, and the results stay current.
    assert_eq!(h.state().document().undo_label(), None);
    assert_eq!(screen(&h).dark, None);
}

#[test]
fn a_channel_key_turns_it_on_shows_its_menu_and_turns_it_off() {
    let mut h = ran("channels");
    // B is off: on, selected, its menu shown.
    tap(&mut h, "Channel B");
    let s = settings(&h);
    assert!(s.channels[1].on);
    assert_eq!(s.selected, 1);
    assert!(h.query_by_label("Coupling: DC").is_some());
    // A, on: selected, its menu shown; again: off, and B is selected.
    tap(&mut h, "Channel A");
    assert_eq!(settings(&h).selected, 0);
    tap(&mut h, "Channel A");
    let s = settings(&h);
    assert!(!s.channels[0].on);
    assert_eq!(s.selected, 1);
    assert!(
        h.query_by_label("Coupling: DC").is_none(),
        "its menu closed"
    );
    assert!(screen(&h).traces[0].is_empty());
}

#[test]
fn the_channel_menu_couples_ac_gnd_and_inverts() {
    let mut h = open("menu", &circuit(".tran 0 0.5 0 5u", "SIN(2 1 1k)", ""));
    h.state_mut().run();
    h.state_mut().wait_for_run();
    h.run();
    set(&mut h, |s| {
        s.measures = vec![(MeasureKind::Mean, 0), (MeasureKind::Min, 0)];
        s.level = 2.0;
    });
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run();
    // A's key shows its menu.
    tap(&mut h, "Channel A");
    tap(&mut h, "Coupling: DC");
    assert_eq!(settings(&h).channels[0].coupling, Coupling::Ac);
    // Its only 2 V crossings were while the AC coupling settled, long before the end of
    // the run: Auto has timed out on them, and runs untriggered.
    assert_eq!(screen(&h).state, Some(ScreenState::Auto));
    // At 2 V the centred wave no longer triggers: the level to its middle.
    set(&mut h, |s| s.level = 0.0);
    assert_eq!(screen(&h).state, Some(ScreenState::Triggered));
    let m = screen(&h).measures;
    assert!(m[0].unwrap().abs() < 2e-3, "{m:?}");
    tap(&mut h, "Invert: Off");
    assert!(settings(&h).channels[0].invert);
    close(screen(&h).measures[1].unwrap(), -1.0, 2e-2);
    tap(&mut h, "Coupling: AC");
    assert_eq!(settings(&h).channels[0].coupling, Coupling::Gnd);
    assert!(screen(&h).traces[0].iter().all(|&(_, v)| v == 0.0));
    tap(&mut h, "Coupling: GND");
    assert_eq!(settings(&h).channels[0].coupling, Coupling::Dc);
}

#[test]
fn mode_force_single_and_run_stop_work_from_their_keys() {
    let mut h = ran("keys");
    tap(&mut h, "MODE");
    assert_eq!(settings(&h).mode, TriggerMode::Normal);
    set(&mut h, |s| s.level = 6.0);
    assert_eq!(screen(&h).state, Some(ScreenState::Wait));
    assert_eq!(screen(&h).sweep, None);
    tap(&mut h, "FORCE");
    assert_eq!(screen(&h).sweep.unwrap().trigger, None);
    // The trigger menu: falling slope, at 2.5 V, then SINGLE.
    tap(&mut h, "Trigger MENU");
    tap(&mut h, "Slope: Rising");
    assert_eq!(settings(&h).slope, simf_gui::run::scope::Slope::Falling);
    set(&mut h, |s| s.level = 2.5);
    tap(&mut h, "SINGLE");
    let s = screen(&h);
    assert_eq!(settings(&h).mode, TriggerMode::Single);
    assert_eq!(s.state, Some(ScreenState::Stop));
    // The first fall through 2.5 V: 250 µs + 5 µs.
    close(s.sweep.unwrap().trigger.unwrap(), 255e-6, 1e-9);
    // MODE again: Auto, running; RUN/STOP freezes it and runs it again.
    tap(&mut h, "MODE");
    assert_eq!(settings(&h).mode, TriggerMode::Auto);
    assert_eq!(screen(&h).state, Some(ScreenState::Triggered));
    tap(&mut h, "RUN/STOP");
    assert_eq!(screen(&h).state, Some(ScreenState::Stop));
    tap(&mut h, "RUN/STOP");
    assert_eq!(screen(&h).state, Some(ScreenState::Triggered));
}

#[test]
fn cursors_dragged_to_two_rises_read_one_period() {
    let mut h = ran("cursors");
    h.set_size(Vec2::new(1900.0, 800.0));
    h.run();
    set(&mut h, |s| {
        s.level = 2.5;
        s.time = 200e-6;
    });
    tap(&mut h, "CURSOR");
    tap(&mut h, "Mode: Off");
    let s = settings(&h);
    assert_eq!(s.cursor, CursorMode::Time);
    assert_eq!(s.cursors, [-400e-6, 400e-6]);
    // The screen shows rise(8) at its centre; the cursors go to rise(8) and rise(9).
    let sweep = screen(&h).sweep.unwrap();
    close(sweep.trigger.unwrap(), rise(8), 1e-9);
    let screen_rect = rect(&h, "Screen");
    let x_of = |t: f64| {
        screen_rect.left()
            + ((t - sweep.start) / (sweep.end - sweep.start)) as f32 * screen_rect.width()
    };
    let y = screen_rect.center().y;
    drag(
        &mut h,
        Pos2::new(x_of(rise(8) - 400e-6), y),
        Pos2::new(x_of(rise(8)), y),
    );
    drag(
        &mut h,
        Pos2::new(x_of(rise(8) + 400e-6), y),
        Pos2::new(x_of(rise(9)), y),
    );
    // To within the time of a pixel.
    let pixel = 2e-3 / f64::from(screen_rect.width());
    let s = settings(&h);
    let dt = s.cursors[1] - s.cursors[0];
    assert!((dt - 1e-3).abs() <= 2.0 * pixel, "ΔT {dt}");
    // The readout: ΔT, and 1/ΔT the frequency, about 1 kHz.
    let readout = simf_gui::run::scope::cursor_readout(&s);
    assert_eq!(readout[0], ("ΔT", dt));
    assert_eq!(readout[1].0, "1/ΔT");
    close(readout[1].1, 1000.0, 2.0 * pixel / 1e-3);
    // Voltage cursors start 2 divisions either side of A's middle.
    tap(&mut h, "Mode: Time");
    assert_eq!(settings(&h).cursors, [-2.0, 2.0]);
    // Each follows the pointer by the screen's height, whatever its width: from 2
    // divisions of 1 V over the middle to 3.
    assert_eq!(settings(&h).channels[0].scale, 1.0);
    let division = screen_rect.height() / 8.0;
    assert!(screen_rect.width() / 10.0 > 1.1 * division, "a wide screen");
    let at = |up: f32| screen_rect.center() - Vec2::new(-40.0, up * division);
    drag(&mut h, at(2.0), at(3.0));
    let volts = settings(&h).cursors[1];
    assert!((volts - 3.0).abs() <= 2.0 / f64::from(division), "{volts}");
}

/// The lines and the fine ticks of a wide screen: 8 divisions down, 5 ticks in each.
#[test]
fn a_wide_screen_s_grid_divides_its_height_by_eight() {
    use eframe::egui::Shape;
    let mut h = ran("grid");
    h.set_size(Vec2::new(1900.0, 800.0));
    h.run();
    let screen = rect(&h, "Screen");
    assert!(screen.width() / 10.0 > 1.1 * screen.height() / 8.0);
    let mut ticks: Vec<f32> = Vec::new();
    for s in &h.output().shapes {
        if let Shape::LineSegment { points: [a, b], .. } = &s.shape
            && a.y == b.y
            && ((a.x + b.x) / 2.0 - screen.center().x).abs() < 0.1
            && (b.x - a.x) < 10.0
            && screen.expand(1.0).contains(*a)
        {
            ticks.push(a.y);
        }
    }
    assert_eq!(ticks.len(), 41);
    for (k, y) in ticks.iter().enumerate() {
        let expected = screen.top() + k as f32 * screen.height() / 40.0;
        assert!((y - expected).abs() < 0.1, "{k}: {y} {expected}");
    }
}

#[test]
fn cursor_1_in_graphs_moves_the_screen_to_the_sweep_before_it() {
    let mut h = ran("cursor1");
    set(&mut h, |s| s.level = 2.5);
    close(screen(&h).sweep.unwrap().trigger.unwrap(), rise(4), 1e-9);
    h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
    assert!(h.state_mut().waves_mut().unwrap().set_cursor(0, 8e-3));
    h.run();
    // The screen ends at 8 ms: the last rise with 5 ms after it.
    let s = screen(&h);
    close(s.sweep.unwrap().trigger.unwrap(), rise(2), 1e-9);
}

#[test]
fn its_settings_survive_save_and_reopen_without_a_step_of_undo() {
    let mut h = ran("save");
    wheel(&mut h, "Vertical SCALE", 1.0);
    tap(&mut h, "MEASURE");
    tap(&mut h, "Add");
    assert!(h.state().document().is_dirty());
    assert_eq!(h.state().document().undo_label(), None);
    // The results stay current.
    assert_eq!(screen(&h).dark, None);
    let path = folder("save-again").join("saved.simf");
    h.state_mut().document_mut().save_as(&path).unwrap();
    assert!(!h.state().document().is_dirty());
    let again = Document::open(&path).unwrap();
    let x1 = again.schematic().part_named("X1").unwrap();
    assert_eq!(x1.settings.get("a.scale").map(String::as_str), Some("0.5"));
    assert_eq!(
        x1.settings.get("measure").map(String::as_str),
        Some("freq:a")
    );
    let h = harness(SimfApp::new(again, Vec::new()));
    let s = settings(&h);
    assert_eq!(s.channels[0].scale, 0.5);
    assert_eq!(s.measures, [(MeasureKind::Frequency, 0)]);
}

#[test]
fn the_exported_netlist_runs_as_the_window_ran_it() {
    let mut h = ran("export");
    let cir = folder("export-cir").join("circuit.cir");
    h.state_mut().export_netlist_to(&cir).unwrap();
    let text = std::fs::read_to_string(&cir).unwrap();
    assert!(
        text.contains("X1 out nc_x1_b nc_x1_c nc_x1_d oscilloscope"),
        "{text}"
    );
    let cli = simf_netlist::simulate(&simf_netlist::parse_file(&cir).unwrap()).unwrap();
    let gui = h.state().simulation().unwrap();
    let values = |s: &simf_netlist::Simulation| {
        let d = &s.runs[0].datasets[0];
        (
            d.axis.as_ref().unwrap().values.clone(),
            d.signal("V(out)").unwrap().values.clone(),
        )
    };
    assert_eq!(values(&cli), values(gui));
}

#[test]
fn a_step_shows_its_first_run() {
    let text = circuit(".tran 0 10m", "PULSE(0 {amp} 0 10u 10u 240u 1m)", "").replace(
        "[simulation]\n",
        "[simulation]\ndirectives = [\".param amp=5\", \".step param amp list 3 5\"]\n",
    );
    let mut h = open("step", &text);
    h.state_mut().run();
    h.state_mut().wait_for_run();
    h.run();
    set(&mut h, |s| s.measures = vec![(MeasureKind::Max, 0)]);
    close(screen(&h).measures[0].unwrap(), 3.0, 1e-12);
}

#[test]
fn pop_out_and_dock_and_a_double_click_shows_the_panel() {
    let mut h = ran("pop");
    // (The harness draws the window inside the main one; a pointer resting on it there
    // keeps it repainting, so the pointer moves off it after the click.)
    let at = rect(&h, "Pop out").center();
    tap_off(&mut h, at);
    assert!(
        h.query_by_label("The panel of oscilloscope X1 is in its own window.")
            .is_some()
    );
    // Its keys work in its window.
    let at = rect(&h, "RUN/STOP").center();
    tap_off(&mut h, at);
    assert_eq!(screen(&h).state, Some(ScreenState::Stop));
    // Dock: back in the drawer.
    let dock = h.get_all_by_label("Dock").next().unwrap().rect().center();
    tap_off(&mut h, dock);
    assert!(h.query_by_label("Pop out").is_some());
    // The drawer on another tab; a double-click on the scope brings it back.
    h.state_mut().show_drawer(Drawer::Messages);
    h.run();
    assert!(h.query_by_label("Pop out").is_none());
    let at = sheet(&h, [16.0, 1.5]);
    h.hover_at(at);
    h.run();
    for pressed in [true, false, true, false] {
        button(&h, at, pressed);
    }
    h.run();
    assert_eq!(h.state().drawer(), Drawer::Instruments);
    assert!(h.query_by_label("Pop out").is_some());
}

#[test]
fn live_play_opens_its_panel_and_a_knob_turned_takes_effect_at_once() {
    let clock = Arc::new(ManualClock::new());
    let mut h = open(
        "live-knob",
        &circuit(
            ".tran 0 1",
            WAVE,
            "settings = { \"trigger.level\" = \"2.5\" }\n",
        ),
    );
    h.state_mut().set_live_clock(clock.clone());
    h.state_mut().play();
    running(&mut h);
    let start = Instant::now();
    let mut t = 0.0;
    while t < 0.03 {
        t += 0.002;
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
    h.run();
    assert_eq!(h.state().drawer(), Drawer::Instruments);
    assert_eq!(screen(&h).state, Some(ScreenState::Triggered));
    wheel(&mut h, "Horizontal SCALE", 1.0);
    assert_eq!(settings(&h).time, 500e-6);
    let sweep = screen(&h).sweep.unwrap();
    close(sweep.end - sweep.start, 5e-3, 1e-9);
    h.state_mut().stop();
    let start = Instant::now();
    while h.state().is_live() {
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(1));
        h.step();
    }
}

#[test]
fn a_wired_channel_turns_off_from_its_key_and_an_unwired_one_on() {
    // A and B both on `out`: both on, A selected.
    let both = circuit(
        ".tran 0 10m",
        WAVE,
        "[[label]]\nname = \"out\"\nat = [10, 1]\n",
    );
    let mut h = open("keys-off", &both);
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run();
    assert!(settings(&h).channels[1].on);
    // B: selected (its menu shown), then off; it stays off, and A is selected again.
    tap(&mut h, "Channel B");
    tap(&mut h, "Channel B");
    h.run();
    let s = settings(&h);
    assert!(!s.channels[1].on, "{s:?}");
    assert_eq!(s.selected, 0);
    // Only B wired: B is on, selected and the trigger source; A is off.
    let only_b = circuit(".tran 0 10m", WAVE, "").replace("at = [10, -1]", "at = [10, -2]");
    let mut h = open("keys-on", &only_b);
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run();
    // The trigger menu's source steps on to A, off as it is, and stays there.
    tap(&mut h, "Trigger MENU");
    tap(&mut h, "Source: B");
    tap(&mut h, "Source: C");
    tap(&mut h, "Source: D");
    h.run();
    let s = settings(&h);
    assert!(!s.channels[0].on);
    assert_eq!(s.source, 0);
    // A selected while off (by a script: the panel's key turns it on) stays selected.
    set(&mut h, |s| s.selected = 0);
    assert_eq!(settings(&h).selected, 0);
    // A turned on by its key stays on, selected.
    set(&mut h, |s| s.selected = 1);
    tap(&mut h, "Channel A");
    h.run();
    let s = settings(&h);
    assert!(s.channels[0].on && s.channels[1].on, "{s:?}");
    assert_eq!(s.selected, 0);
}

#[test]
fn an_off_channel_still_triggers_and_is_measured_and_the_counter_reads_the_source() {
    let mut h = ran("off-channel");
    set(&mut h, |s| {
        s.channels[0].on = false;
        s.level = 2.5;
        s.measures = vec![(MeasureKind::Max, 0)];
    });
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Triggered));
    assert!(s.traces[0].is_empty(), "off: not drawn");
    close(s.measures[0].unwrap(), 5.0, 1e-12);
    close(s.frequency.unwrap(), 1000.0, 1e-9);
    // The trigger on B, which has no wire: no counter, though A has a frequency.
    set(&mut h, |s| {
        s.channels[0].on = true;
        s.source = 1;
    });
    assert_eq!(screen(&h).frequency, None);
}

/// Moves the live run's clock to `to`, in steps the run keeps up with, and waits for it.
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

fn live(test: &str, source: &str, settings: &str) -> (Harness<'static, SimfApp>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new());
    let mut h = open(test, &circuit(".tran 0 1", source, settings));
    h.state_mut().set_live_clock(clock.clone());
    h.state_mut().play();
    running(&mut h);
    (h, clock)
}

fn stop_live(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().stop();
    let start = Instant::now();
    while h.state().is_live() {
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(1));
        h.step();
    }
}

#[test]
fn live_run_stop_while_normal_waits_keeps_the_sweep_it_held() {
    // One pulse at 1 ms; then nothing to trigger on for the rest of the run.
    let (mut h, clock) = live(
        "live-wait",
        "PULSE(0 5 1m 10u 10u 2m 1)",
        "settings = { \"trigger.level\" = \"2.5\", \"trigger.mode\" = \"normal\" }\n",
    );
    advance(&mut h, &clock, 0.0, 0.4);
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Wait));
    close(s.sweep.unwrap().trigger.unwrap(), 1.005e-3, 1e-9);
    assert!(!s.traces[0].is_empty());
    // Long after, its points are gone from the run's buffer; RUN/STOP keeps the held one.
    press(&mut h, "run/stop");
    h.step();
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Stop));
    close(s.sweep.unwrap().trigger.unwrap(), 1.005e-3, 1e-9);
    assert!(!s.traces[0].is_empty(), "the held trace is kept");
    stop_live(&mut h);
}

#[test]
fn live_single_waits_for_a_new_trigger_once_chosen_and_after_run_stop() {
    let (mut h, clock) = live(
        "live-single",
        WAVE,
        "settings = { \"trigger.level\" = \"2.5\" }\n",
    );
    advance(&mut h, &clock, 0.0, 0.05);
    assert_eq!(screen(&h).state, Some(ScreenState::Triggered));
    // MODE to Single, from Auto through Normal: it waits for a trigger from now on.
    tap(&mut h, "MODE");
    tap(&mut h, "MODE");
    assert_eq!(settings(&h).mode, TriggerMode::Single);
    assert_eq!(screen(&h).state, Some(ScreenState::Wait));
    advance(&mut h, &clock, 0.05, 0.06);
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Stop));
    assert!(s.sweep.unwrap().trigger.unwrap() >= 0.05, "{s:?}");
    // Later, RUN/STOP twice: Single waits again, for a trigger after that.
    advance(&mut h, &clock, 0.06, 0.1);
    press(&mut h, "run/stop");
    press(&mut h, "run/stop");
    h.step();
    assert_eq!(screen(&h).state, Some(ScreenState::Wait));
    advance(&mut h, &clock, 0.1, 0.11);
    let s = screen(&h);
    assert_eq!(s.state, Some(ScreenState::Stop));
    assert!(s.sweep.unwrap().trigger.unwrap() >= 0.1, "{s:?}");
    stop_live(&mut h);
}

/// Waits until the live run just started is running. It reads its clock as it starts,
/// so a test moves its manual clock only after that: moved before, the run would take
/// the moved time as its start and wait for the clock to move again.
fn running(h: &mut Harness<'_, SimfApp>) {
    let start = Instant::now();
    while !h
        .state()
        .live_status()
        .is_some_and(|s| s.state == State::Running)
    {
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "never started: {:?}",
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(1));
        h.step();
    }
}

/// What the panel has in the drawer, `size` points of window at `scale`: each key and
/// readout apart from the others, all in the panel, and the panel as wide as the drawer.
#[test]
fn the_panel_uses_the_drawer_s_width_and_shows_no_empty_key() {
    for (size, scale) in [
        (Vec2::new(1400.0, 900.0), 1.0),
        (Vec2::new(1920.0, 1000.0), 0.8),
        (Vec2::new(1200.0, 800.0), 2.0),
    ] {
        let path = folder("width").join("scope.simf");
        std::fs::write(&path, circuit(".tran 0 5m", WAVE, "")).unwrap();
        let mut h = Harness::builder()
            .with_size(size)
            .with_pixels_per_point(scale)
            .build_ui_state(
                |ui, app: &mut SimfApp| app.show(ui),
                SimfApp::from_path(&path, Vec::new()).unwrap(),
            );
        h.run();
        h.state_mut().show_drawer(Drawer::Instruments);
        h.run();
        let screen = rect(&h, "Screen");
        let force = rect(&h, "FORCE");
        // (A panel at its smallest scale and with its screen at its widest is what it is.)
        let left = rect(&h, "Circuit properties…").left() - force.right();
        let widest = screen.width() >= 2.0 * 1.25 * screen.height() - 1.0;
        assert!(left < 40.0 || widest, "{left} of {size} left at {force}");
        assert!(force.right() <= size.x, "{force}");
        assert!(screen.right() < rect(&h, "Pop out").left());
        // No menu: no soft key, and nothing drawn where they come.
        let gap = Rect::from_min_max(
            Pos2::new(screen.right() + 2.0, screen.top()),
            Pos2::new(rect(&h, "SINGLE").left() - 2.0, screen.bottom()),
        );
        let boxes = |h: &Harness<'_, SimfApp>| {
            let shapes = h.output().shapes.iter();
            let boxed = |s: &eframe::egui::Shape| matches!(s, eframe::egui::Shape::Rect(r) if gap.contains_rect(r.rect));
            shapes.filter(|s| boxed(&s.shape)).count()
        };
        assert_eq!(boxes(&h), 0);
        tap(&mut h, "MEASURE");
        assert_eq!(boxes(&h), 4);
        for key in ["Source: A", "Add", "Clear"] {
            assert!(gap.contains_rect(rect(&h, key)), "{key}");
        }
    }
}
