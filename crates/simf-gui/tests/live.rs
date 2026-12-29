//! Live runs from the window, driven headless with `egui_kittest` and paced by a manual
//! clock: knobs dragged and wheeled, a button pressed and released, a switch flipped, an
//! LED glowing, the schematic locked, and Stop.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, Vec2,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_components::Control;
use simf_gui::run::{ManualClock, State};
use simf_gui::{Drawer, SimfApp};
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
    h.state_mut().play();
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

/// Where the slider of `name` (its part and parameter) has its handle at `part` of its
/// travel: the track goes from 0.8 to 5.3 of the slider's 8.8 grid units.
fn on_slider(h: &Harness<'_, SimfApp>, name: &str, part: f32) -> Pos2 {
    let r = h.get_by_label(name).rect();
    Pos2::new(
        r.left() + (0.8 + 4.5 * part) / 8.8 * r.width(),
        r.center().y,
    )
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
    // A drag on the part itself does nothing: its slider is there for that.
    let from = screen(&h, [10.5, 5.5]);
    drag(&mut h, from, from - Vec2::new(0.0, 50.0));
    assert_eq!(knob_value(&h), 0.25);
    open_slider(&mut h);
    // Its handle, along a quarter of the travel: a quarter of the range.
    let handle = |h: &Harness<'_, SimfApp>, part| on_slider(h, "X1 position", part);
    let (at, to_half) = (handle(&h, 0.25), handle(&h, 0.5));
    // (Taken a little off its middle: it does not jump to the pointer.)
    let off = Vec2::new(3.0, 1.0);
    drag(&mut h, at + off, to_half + off);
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
    let at = handle(&h, after as f32);
    let travel = handle(&h, 1.0) - handle(&h, 0.0);
    drag(&mut h, at, at + travel);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
    let finer = h.state().live_controls()[0].value;
    assert!((finer - (after + 0.1)).abs() < 1e-3, "{finer}");
    // The schematic itself keeps its value.
    let part = &h.state().document().schematic().parts[2];
    assert_eq!(part.parameters["position"], "0.25");
}

/// The viewer shows something else then: the run goes on without it, and ends.
#[test]
fn a_run_ends_though_other_waveforms_were_opened() {
    let (mut h, clock) = divider();
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.state_mut().open_waves(&common::raw("tran_rc_step"));
    h.step();
    to(&mut h, &clock, 5e-3);
    h.state_mut().stop();
    until(&mut h, "the run ends", |app| !app.is_live());
    let shown = h.state().waves().unwrap().waves();
    assert_eq!(shown.source, "tran_rc_step.raw");
}

#[test]
fn a_knob_s_slider_goes_where_it_is_clicked_and_takes_the_arrow_keys() {
    let (mut h, clock) = divider();
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.key_press(Key::F);
    h.step();
    h.step();
    open_slider(&mut h);
    let at = |h: &Harness<'_, SimfApp>, part| on_slider(h, "X1 position", part);
    let pos = at(&h, 0.8);
    click_at(&mut h, pos);
    assert!((knob_value(&h) - 0.8).abs() < 1e-3, "{}", knob_value(&h));
    // A click on the handle leaves it.
    let value = knob_value(&h);
    let pos = at(&h, 0.8) + Vec2::new(3.0, 0.0);
    click_at(&mut h, pos);
    assert_eq!(knob_value(&h), value);
    // The keyboard is the slider's since the click.
    for (key, expected) in [
        (Key::ArrowRight, value + 0.01),
        (Key::ArrowDown, value),
        (Key::Home, 0.0),
        (Key::ArrowLeft, 0.0),
        (Key::ArrowUp, 0.01),
        (Key::End, 1.0),
    ] {
        h.key_press(key);
        h.step();
        h.step();
        let now = knob_value(&h);
        assert!((now - expected).abs() < 1e-9, "{key:?}: {now}");
    }
    // Dragged past its end and half the way back: the handle waits for the pointer.
    let (end, past, back) = (at(&h, 1.0), at(&h, 1.6), at(&h, 1.3));
    h.hover_at(end);
    h.step();
    button(&h, end, true);
    h.step();
    for (pos, expected) in [(past, 1.0), (back, 1.0), (at(&h, 0.5), 0.5)] {
        h.hover_at(pos);
        h.step();
        h.step();
        let now = knob_value(&h);
        assert!((now - expected).abs() < 1e-3, "{pos:?}: {now}");
    }
    let pos = at(&h, 0.5);
    button(&h, pos, false);
    h.step();
    // Let go: the pointer's moves are no longer its own.
    h.hover_at(end);
    h.step();
    h.step();
    assert!((knob_value(&h) - 0.5).abs() < 1e-3);
}

/// Opens the slider of [`divider`]'s potentiometer: a click on the part.
fn open_slider(h: &mut Harness<'_, SimfApp>) {
    let pot = screen(h, [10.5, 5.5]);
    click_at(h, pot);
    h.step(); // It is there the frame after.
}

#[test]
fn a_slider_is_open_from_a_click_on_its_part_to_one_outside() {
    // POT2 stands beside POT1, and both beside a source; nothing is under them.
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 10m\"\n\
         [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [-8, 0]\nvalue = \"5\"\n\
         [[wire]]\nfrom = [-8, 0]\nto = [4, 0]\n[[ground]]\nat = [-8, 4]\n",
    );
    for (name, x) in [("POT1", 0), ("POT2", 4)] {
        text +=
            &format!("[[part]]\nname = \"{name}\"\ncomponent = \"potentiometer\"\nat = [{x}, 0]\n");
    }
    let (mut h, clock) = schematic("two-pots", &text);
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.key_press(Key::F);
    h.step();
    h.step();
    let open = |h: &mut Harness<'_, SimfApp>| {
        h.step(); // A click's effect is there the frame after.
        ["POT1 position", "POT2 position"].map(|name| h.query_by_label(name).is_some())
    };
    let (pot1, pot2) = (screen(&h, [0.0, 2.0]), screen(&h, [4.0, 2.0]));
    assert_eq!(open(&mut h), [false, false]);
    click_at(&mut h, pot1);
    assert_eq!(open(&mut h), [true, false]);
    // Worked, by a click or a drag, it stays; so it does under a click on its part.
    let pos = on_slider(&h, "POT1 position", 0.9);
    click_at(&mut h, pos);
    let (from, back) = (pos, on_slider(&h, "POT1 position", 0.7));
    drag(&mut h, from, back);
    click_at(&mut h, pot1);
    assert_eq!(open(&mut h), [true, false]);
    // The other's opens in its place, and works the other.
    click_at(&mut h, pot2);
    assert_eq!(open(&mut h), [false, true]);
    let pos = on_slider(&h, "POT2 position", 0.2);
    click_at(&mut h, pos);
    let values: Vec<f64> = h.state().live_controls().iter().map(|c| c.value).collect();
    assert!((values[0] - 0.7).abs() < 1e-3, "{values:?}");
    assert!((values[1] - 0.2).abs() < 1e-3, "{values:?}");
    // An Alt+click probes, and leaves it.
    let sheet = screen(&h, [-4.0, 2.0]);
    h.event(Event::ModifiersChanged(Modifiers::ALT));
    click_at(&mut h, sheet);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    assert_eq!(open(&mut h), [false, true]);
    // A part without one, the empty sheet, and the rest of the window close it.
    let source = screen(&h, [-8.0, 2.0]);
    let elsewhere = h.get_by_label("Pause").rect().center();
    for outside in [source, sheet, elsewhere] {
        click_at(&mut h, pot2);
        assert_eq!(open(&mut h), [false, true]);
        click_at(&mut h, outside);
        assert_eq!(open(&mut h), [false, false], "{outside:?}");
    }
}

#[test]
fn pause_and_stop_are_as_large_as_play_and_pause_is_in_its_place() {
    let (mut h, _) = divider();
    // In a narrow window too.
    for width in [1400.0, 900.0] {
        h.set_size(Vec2::new(width, 1000.0));
        h.run();
        let play = h.get_by_label("Play").rect();
        start(&mut h);
        let (pause, stop) = (
            h.get_by_label("Pause").rect(),
            h.get_by_label("Stop").rect(),
        );
        for button in [pause, stop] {
            assert_eq!(button.height(), play.height());
            // Its word beside its icon.
            assert!(button.width() > 1.8 * button.height(), "{button:?}");
        }
        assert_eq!(pause.right(), play.right());
        assert!(stop.right() <= pause.left());
        // No tool lies under them.
        let tool = h.get_by_label("Delete").rect();
        assert!(tool.right() <= stop.left(), "{width}: {tool:?} {stop:?}");
        click_on(&mut h, "Code");
        h.step();
        let tool = h.get_by_label("Open outside").rect();
        let stop_now = h.get_by_label("Stop").rect();
        assert!(tool.right() <= stop_now.left(), "{width}: {tool:?}");
        // What the run says is there too, whole, between the tools and Stop.
        let said: Vec<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                eframe::egui::Shape::Text(t) if t.galley.text().starts_with("live: ") => {
                    assert!(!t.galley.elided, "{width}");
                    Some((t.visual_bounding_rect(), s.clip_rect))
                }
                _ => None,
            })
            .collect();
        let [(ink, clip)] = said[..] else {
            panic!("{width}: {said:?}");
        };
        assert!(clip.contains_rect(ink), "{width}: {ink:?} in {clip:?}");
        assert!(
            tool.right() <= ink.left() && ink.right() <= stop_now.left(),
            "{width}: {ink:?}"
        );
        click_on(&mut h, "Circuit");
        h.step();
        click_on(&mut h, "Pause");
        until(&mut h, "paused", |app| {
            app.live_status().is_some_and(|s| s.state == State::Paused)
        });
        h.step();
        // Nothing moves under the pointer.
        assert_eq!(h.get_by_label("Resume").rect(), pause);
        assert_eq!(h.get_by_label("Stop").rect(), stop);
        click_on(&mut h, "Stop");
        until(&mut h, "stopped", |app| !app.is_live());
        h.run();
    }
}

#[test]
fn the_tools_keep_their_names_during_a_run_in_a_window_of_the_first_size() {
    let (mut h, _) = divider();
    // (As main.rs opens it.)
    h.set_size(Vec2::new(1200.0, 800.0));
    h.run();
    let wire = h.get_by_label("Wire").rect();
    start(&mut h);
    h.step();
    assert_eq!(h.get_by_label("Wire").rect(), wire);
    let said = h.get_by_label_contains("live: ").rect();
    assert!(h.get_by_label("Delete").rect().right() <= said.left());
}

#[test]
fn the_frame_of_a_part_that_is_worked_crosses_none_of_its_texts() {
    use eframe::egui::Shape;
    // A knob, a switch and a push button, each as drawn and turned; and a switch of one's own
    // drawn along its pins, all of it at one side of them.
    const LEVER: &str = r#"
format = 1
[component]
name = "lever"
description = "A switch that lies along its pins"
title = "Lever"
pins = ["a", "b"]
[parameters]
on = { default = 0, min = 0, max = 1, live = true, control = "toggle" }
[[switch]]
name = "contact"
between = ["a", "b"]
closed = "on"
ron = "100m"
roff = "1T"
[symbol]
pins = [{ name = "a", at = [0, 0] }, { name = "b", at = [4, 0] }]
lines = [[[0, 0], [1.3, 0]], [[2.7, 0], [4, 0]], [[1.3, 0], [2.6, -0.8]]]
name = { at = [2, -2.5], align = "center" }
value = { at = [2, -1.5], align = "center" }
"#;
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 10m\"\n\
         [[part]]\nname = \"R1\"\nelement = \"R\"\nat = [-8, 0]\nvalue = \"1k\"\n",
    );
    let parts = [
        ("A", "potentiometer"),
        ("B", "toggle_switch"),
        ("C", "push_button"),
        ("D", "lever"),
    ];
    for (k, (name, component)) in parts.into_iter().enumerate() {
        for turn in [0, 90] {
            let (x, y) = (4 + 12 * k, turn / 6);
            text += &format!(
                "[[part]]\nname = \"{name}{turn}\"\ncomponent = \"{component}\"\n\
                 at = [{x}, {y}]\nrotation = {turn}\n"
            );
        }
    }
    let sheet = file("frames", "sheet.simf", &text);
    let folder = sheet.parent().unwrap().to_path_buf();
    std::fs::write(folder.join("lever.toml"), LEVER).unwrap();
    let mut document = Document::open(sheet).unwrap();
    // Each pin has a label on it, all of one net that R1 takes to the ground.
    let catalog = simf_schematic::Catalog::for_folder(&folder, &[]);
    document.change("labels", |s| {
        s.add_ground(Point::new(-8, 4));
        for part in s.parts.clone() {
            for pin in &catalog.drawing(&part, s).unwrap().pins {
                let on_sheet = |p| simf_schematic::place(p, part.at, part.rotation, part.mirror);
                let at = on_sheet(pin.at);
                if at != Point::new(-8, 4) {
                    s.add_label("net", at);
                }
                // A wire that comes straight to it leaves a wiper's label no room but beside the part.
                if pin.name == "wiper" {
                    let far = on_sheet(Point::new(pin.at.x + 2, pin.at.y));
                    simf_schematic::add_wire(s, at, far);
                }
            }
        }
    });
    let (mut h, clock) = window(document);
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.key_press(Key::F);
    h.step();
    h.step();
    let painted = |h: &Harness<'_, SimfApp>| {
        let canvas = h.state().canvas_rect().unwrap();
        let (mut frames, mut texts) = (Vec::new(), Vec::new());
        for s in &h.output().shapes {
            match &s.shape {
                Shape::Rect(r) if r.stroke.width == 1.5 && canvas.contains_rect(r.rect) => {
                    frames.push(r.rect);
                }
                Shape::Text(t) if canvas.contains_rect(t.visual_bounding_rect()) => {
                    texts.push((t.galley.text().to_string(), t.visual_bounding_rect()));
                }
                _ => {}
            }
        }
        assert_eq!(frames.len(), 8, "{frames:?}");
        (frames, texts)
    };
    let (frames, texts) = painted(&h);
    assert!(
        texts.iter().filter(|t| t.0 == "net").count() >= 18,
        "{texts:?}"
    );
    for frame in &frames {
        for (text, ink) in &texts {
            assert!(
                frame.contains_rect(*ink) || !frame.expand(1.5).intersects(*ink),
                "{text:?} {ink:?} and {frame:?}"
            );
        }
    }
    // The levers are in theirs, between their pins.
    for part in &h.state().document().schematic().parts {
        if part.name.starts_with('D') {
            let inside = [Point::new(1, 0), Point::new(3, 0)].map(|p| {
                let p = simf_schematic::place(p, part.at, part.rotation, part.mirror);
                h.state().screen_point(p).unwrap()
            });
            let whole = |f: &eframe::egui::Rect| inside.iter().all(|&p| f.contains(p));
            assert!(frames.iter().any(whole), "{}: {frames:?}", part.name);
        }
    }
    // Zoomed out, where the texts are as small as they get: each part's name and value are in
    // its frame.
    h.hover_at(h.state().canvas_rect().unwrap().center());
    h.step();
    let grid = |h: &Harness<'_, SimfApp>| {
        let at = |x| h.state().screen_point(Point::new(x, 0)).unwrap().x;
        at(1) - at(0)
    };
    while grid(&h) > 6.0 {
        h.event(Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: Vec2::new(0.0, -1.0),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        h.step();
    }
    let (frames, texts) = painted(&h);
    let own = ["Potentiometer", "Toggle switch", "Push button", "Lever"];
    let own =
        |t: &str| own.contains(&t) || (t.len() > 1 && "ABCD".contains(&t[..1]) && t.ends_with('0'));
    let own: Vec<_> = texts.iter().filter(|t| own(&t.0)).collect();
    assert_eq!(own.len(), 16, "{texts:?}");
    for (text, ink) in own {
        assert!(
            frames.iter().any(|f| f.contains_rect(*ink)),
            "{text:?} {ink:?} and {frames:?}"
        );
    }
}

#[test]
fn a_double_click_on_play_does_not_pause_the_run() {
    let (h, _) = divider();
    let mut app = SimfApp::new(h.state().document().clone(), Vec::new());
    app.set_live_clock(Arc::new(ManualClock::new()));
    // (Frames a millisecond apart: both clicks within a double click's time.)
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .with_step_dt(0.001)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run_steps(5);
    let play = h.get_by_label("Play").rect().center();
    click_at(&mut h, play);
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    click_at(&mut h, play);
    // (A pause would take a moment to show.)
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    assert_eq!(h.state().live_status().unwrap().state, State::Running);
}

#[test]
fn the_status_row_says_what_can_be_worked_during_a_run() {
    let (mut h, _) = divider();
    // The whole text of the row that starts so, when none of it is cut off.
    let whole = |h: &Harness<'_, SimfApp>, start: &str| {
        let shapes = &h.output().shapes;
        shapes.iter().find_map(|s| match &s.shape {
            eframe::egui::Shape::Text(t) if t.galley.text().starts_with(start) => {
                (!t.galley.elided).then(|| t.galley.text().to_owned())
            }
            _ => None,
        })
    };
    // In full where there is room, in short where there is not.
    h.set_size(Vec2::new(1700.0, 1000.0));
    h.run();
    let full = "Click to select (Shift adds), drag to move, drag on empty sheet to select a box";
    assert_eq!(whole(&h, "Click to select").as_deref(), Some(full));
    h.set_size(Vec2::new(900.0, 1000.0));
    h.run();
    let short = "Click selects, drag moves";
    assert_eq!(whole(&h, "Click selects").as_deref(), Some(short));
    start(&mut h);
    h.step();
    let live = "Click knobs; Alt+click plots";
    assert_eq!(whole(&h, "Click knobs").as_deref(), Some(live));
    h.state_mut().stop();
    until(&mut h, "stopped", |app| !app.is_live());
    h.run();
    assert!(h.query_by_label(live).is_none());
}

#[test]
fn a_knob_says_its_value_while_its_slider_is_closed() {
    let (mut h, _) = divider();
    start(&mut h);
    let shown = |h: &Harness<'_, SimfApp>, value: &str| {
        let shapes = &h.output().shapes;
        let texts = shapes.iter().filter(
            |s| matches!(&s.shape, eframe::egui::Shape::Text(t) if t.galley.text() == value),
        );
        texts.count()
    };
    h.step();
    assert_eq!(shown(&h, "0.25"), 1);
    // The slider says it in its place, and it follows the value.
    open_slider(&mut h);
    assert_eq!(shown(&h, "0.25"), 1);
    h.state_mut()
        .set_live_value("X1", "position", 0.75)
        .unwrap();
    let outside = screen(&h, [5.0, 5.0]);
    click_at(&mut h, outside);
    h.step();
    assert!(h.query_by_label("X1 position").is_none());
    assert_eq!((shown(&h, "0.75"), shown(&h, "0.25")), (1, 0));
}

#[test]
fn a_pot_zoomed_out_opens_its_slider_among_its_labels() {
    let text = "format = 1\n[simulation]\ncommand = \".tran 0 10m\"\n\
         [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [-8, 0]\nvalue = \"5\"\n\
         [[part]]\nname = \"X1\"\ncomponent = \"potentiometer\"\nat = [0, 0]\n\
         [[label]]\nname = \"vcc\"\nat = [-8, 0]\n[[label]]\nname = \"vcc\"\nat = [0, 0]\n\
         [[ground]]\nat = [-8, 4]\n[[ground]]\nat = [0, 4]\n";
    let (mut h, clock) = schematic("small-pot", text);
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    let unit = |h: &Harness<'_, SimfApp>| screen(h, [1.0, 0.0]).x - screen(h, [0.0, 0.0]).x;
    while unit(&h) > 4.5 {
        h.get_by_label("View").click();
        h.step();
        h.step();
        h.get_by_label("Zoom out").click();
        h.step();
        h.step();
    }
    for y in [1.0, 2.0, 3.0] {
        let outside = screen(&h, [30.0, 2.0]);
        click_at(&mut h, outside);
        h.step();
        assert!(h.query_by_label("X1 position").is_none());
        let pot = screen(&h, [0.0, y]);
        click_at(&mut h, pot);
        h.step();
        assert!(h.query_by_label("X1 position").is_some(), "at {y}");
    }
}

#[test]
fn a_slider_takes_the_wheel_and_leaves_alt_click_to_the_probe() {
    let (mut h, clock) = divider();
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.key_press(Key::F);
    h.step();
    h.step();
    open_slider(&mut h);
    let over = on_slider(&h, "X1 position", 0.9);
    h.hover_at(over);
    h.step();
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: Vec2::new(0.0, 3.0),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    h.step();
    assert!((knob_value(&h) - 0.28).abs() < 1e-9, "{}", knob_value(&h));
    h.event(Event::ModifiersChanged(Modifiers::ALT));
    let before = h.state().status().map(String::from);
    click_at(&mut h, over);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
    // Nothing is under it here, which the probe says.
    let said = h.state().status().map(String::from);
    assert_ne!(said, before);
    assert!((knob_value(&h) - 0.28).abs() < 1e-9, "{}", knob_value(&h));
}

#[test]
fn a_run_stopped_with_its_slider_held_gives_the_sheet_back() {
    let (mut h, clock) = divider();
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    open_slider(&mut h);
    let (from, over) = (
        on_slider(&h, "X1 position", 0.25),
        on_slider(&h, "X1 position", 0.6),
    );
    h.hover_at(from);
    h.step();
    button(&h, from, true);
    h.step();
    h.state_mut().stop();
    until(&mut h, "stopped", |app| !app.is_live());
    h.hover_at(over);
    h.step();
    button(&h, over, false);
    h.step();
    assert!(h.query_by_label("X1 position").is_none());
    // The keys are the sheet's again, and the next run starts from the file's value.
    h.key_press(Key::W);
    h.step();
    assert_eq!(h.state().tool().name(), "Wire");
    start(&mut h);
    assert_eq!(knob_value(&h), 0.25);
    assert!(h.query_by_label("X1 position").is_none());
}

/// The middle of each light on the sheet (a mesh of many vertices), and how far it goes.
fn lights(h: &Harness<'_, SimfApp>) -> Vec<(Pos2, f32)> {
    let mut out = Vec::new();
    for clipped in &h.output().shapes {
        if let eframe::egui::Shape::Mesh(mesh) = &clipped.shape
            && mesh.vertices.len() > 400
        {
            let first = &mesh.vertices[0];
            let last = mesh.vertices.last().unwrap();
            assert!(first.color.a() > last.color.a());
            assert_eq!(last.color.a(), 0, "it fades out to nothing");
            out.push((first.pos, first.pos.distance(last.pos)));
        }
    }
    out
}

#[test]
fn an_led_s_light_is_centred_on_its_diode_however_it_is_turned() {
    // The diode is between the pins, at (0, 2) of the symbol, whose arrows are beside it.
    for (rotation, mirror, middle) in [
        (0, false, [0.0, 2.0]),
        (0, true, [0.0, 2.0]),
        (90, false, [-2.0, 0.0]),
        (180, false, [0.0, -2.0]),
        (270, true, [2.0, 0.0]),
    ] {
        let text = format!(
            "format = 1\n[simulation]\ncommand = \".tran 0 10m\"\n\
             [[part]]\nname = \"I1\"\nelement = \"I\"\nat = [12, 0]\nvalue = \"10m\"\n\
             [[part]]\nname = \"LED1\"\ncomponent = \"led\"\nat = [0, 0]\n\
             rotation = {rotation}\nmirror = {mirror}\n\
             [[label]]\nname = \"a\"\nat = [0, 0]\n[[label]]\nname = \"a\"\nat = [12, 4]\n\
             [[ground]]\nat = [12, 0]\n[[ground]]\nat = [{}, {}]\n",
            2.0 * middle[0],
            2.0 * middle[1]
        );
        let (mut h, clock) = schematic(&format!("light-{rotation}-{mirror}"), &text);
        start(&mut h);
        to(&mut h, &clock, 5e-3);
        assert!((h.state().live_brightness("LED1").unwrap() - 0.5).abs() < 1e-3);
        let lit = lights(&h);
        assert_eq!(lit.len(), 1, "{rotation} {mirror}");
        // It reaches past the pins, 4 grid units apart, by 1.2.
        let unit = screen(&h, [1.0, 0.0]).x - screen(&h, [0.0, 0.0]).x;
        assert!((lit[0].1 / unit - 3.2).abs() < 1e-2, "{}", lit[0].1 / unit);
        // Under the diode's filled triangle.
        let shapes = &h.output().shapes;
        let at = |is: &dyn Fn(&eframe::egui::Shape) -> bool| {
            shapes.iter().position(|s| is(&s.shape)).unwrap()
        };
        let light = at(&|s| matches!(s, eframe::egui::Shape::Mesh(m) if m.vertices.len() > 400));
        let diode = shapes.iter().position(|s| {
            matches!(&s.shape, eframe::egui::Shape::Path(p)
                if p.closed && p.points.len() == 3 && s.shape.visual_bounding_rect()
                    .contains(screen(&h, middle)))
        });
        assert!(light < diode.expect("the triangle"), "under the symbol");
        let off = lit[0].0.distance(screen(&h, middle));
        assert!(off < 0.5, "{rotation} {mirror}: {off} pixels off");
    }
}

#[test]
fn the_status_line_says_when_the_run_has_started() {
    let (mut h, _clock) = divider();
    h.state_mut().play();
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
    h.state_mut().play();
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
    h.state_mut().play();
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
fn the_side_panels_leave_their_room_to_the_sheet_while_live() {
    let (mut h, _) = divider();
    let at = screen(&h, [0.0, 0.0]);
    let width = |h: &Harness<'_, SimfApp>| h.state().canvas_rect().unwrap().width();
    let before = width(&h);
    let listed = |h: &Harness<'_, SimfApp>| h.query_by_label("Resistor").is_some();
    assert!(listed(&h) && before < 1000.0);
    // A part in hand is put down: nothing is placed during a run.
    h.get_by_label("Resistor").click();
    h.run();
    assert!(h.query_by_label("Placing: Resistor").is_some());
    start(&mut h);
    h.step();
    assert!(!listed(&h));
    assert!(h.query_by_label("Placing: Resistor").is_none());
    // The window's 1400 less the harness's margins of 8.
    assert!((width(&h) - 1384.0).abs() < 1.0, "{}", width(&h));
    // The circuit stays where it was on the screen.
    assert!((screen(&h, [0.0, 0.0]) - at).length() < 0.5);
    h.state_mut().stop();
    until(&mut h, "stopped", |app| !app.is_live());
    h.step();
    h.step();
    assert!(listed(&h));
    assert_eq!(width(&h), before);
    assert!((screen(&h, [0.0, 0.0]) - at).length() < 0.5);
}

/// A click at `pos`, the button let go in a later frame, as a hand does.
fn click_at(h: &mut Harness<'_, SimfApp>, pos: Pos2) {
    h.hover_at(pos);
    h.step();
    button(h, pos, true);
    h.step();
    button(h, pos, false);
    h.step();
}

fn click_on(h: &mut Harness<'_, SimfApp>, name: &str) {
    let pos = h.get_by_label(name).rect().center();
    click_at(h, pos);
}

/// Selects R1 and types `text` in the field that holds `old`, without leaving it.
fn typing(h: &mut Harness<'_, SimfApp>, old: &str, text: &str) {
    let r1 = screen(h, [10.3, 2.0]);
    click_at(h, r1);
    h.run();
    let field = h.query_all_by_value(old).next().unwrap().rect().center();
    click_at(h, field);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text(text.into()));
    h.run();
}

type Way = fn(&mut Harness<'_, SimfApp>);

/// The ways to play, as the user has them.
const WAYS: [(&str, Way); 3] = [
    ("F5", |h| h.key_press(Key::F5)),
    ("the button", |h| click_on(h, "Play")),
    ("the menu", |h| {
        click_on(h, "Simulate");
        h.run();
        let play = h.get_all_by_label_contains("Play").last().unwrap();
        let pos = play.rect().center();
        click_at(h, pos);
    }),
];

/// The property pane goes away as the run starts: what is typed in it is not lost.
#[test]
fn a_value_being_typed_when_the_run_starts_is_the_run_s() {
    for (way, play) in WAYS {
        let (mut h, clock) = divider();
        typing(&mut h, "1k", "3k");
        play(&mut h);
        until(&mut h, way, |app| {
            app.live_status().is_some_and(|s| s.state == State::Running)
        });
        let r1 = h.state().document().schematic().part_named("R1").unwrap();
        assert_eq!(r1.value, "3k", "{way}");
        to(&mut h, &clock, 1e-3);
        h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
        // 10k's lower quarter, over the whole and 3k.
        let expected = 5.0 * 2.5e3 / 13e3;
        assert!((newest(&h, "V(out)") - expected).abs() < 1e-6, "{way}");
    }
    // The Code tab takes the pane's room too.
    let (mut h, _) = divider();
    typing(&mut h, "1k", "3k");
    click_on(&mut h, "Code");
    h.run();
    assert!(h.state().code_shown());
    let r1 = h.state().document().schematic().part_named("R1").unwrap();
    assert_eq!(r1.value, "3k");
}

/// A name that cannot be used is not left behind by a run without a word.
#[test]
fn play_waits_for_a_name_that_can_be_used() {
    let refused = |h: &mut Harness<'_, SimfApp>, way: &str| {
        h.run();
        assert!(!h.state().is_live(), "{way}");
        let said = h.state().status().unwrap_or_default().to_string();
        assert!(said.contains("Not started"), "{way}: {said}");
        assert!(!h.state().code_shown(), "{way}");
        assert!(h.query_all_by_value("V1").next().is_some(), "{way}");
    };
    for (way, play) in WAYS {
        let (mut h, _) = divider();
        typing(&mut h, "R1", "V1");
        play(&mut h);
        refused(&mut h, way);
    }
    // Nor behind the Code tab: the field is shown again.
    let (mut h, _) = divider();
    typing(&mut h, "R1", "V1");
    click_on(&mut h, "Code");
    h.run();
    assert!(h.state().code_shown());
    h.key_press(Key::F5);
    refused(&mut h, "from the Code tab");
    // Corrected, it plays.
    let field = h.query_all_by_value("V1").next().unwrap().rect().center();
    click_at(&mut h, field);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("R9".into()));
    h.run();
    h.key_press(Key::F5);
    until(&mut h, "live", |app| app.is_live());
    assert!(h.state().document().schematic().part_named("R9").is_some());
}

/// Fitted in the whole width during a run, the circuit is not left behind the panels.
#[test]
fn a_circuit_fitted_during_a_run_is_seen_whole_after_it() {
    // So narrow a window that both panels leave the sheet less than half of it.
    let (mut h, _) = divider();
    h.set_size(Vec2::new(900.0, 1000.0));
    h.run();
    h.key_press(Key::F);
    h.run();
    let at = screen(&h, [0.0, 0.0]);
    start(&mut h);
    h.key_press(Key::F);
    h.step();
    h.step();
    assert!((screen(&h, [0.0, 0.0]) - at).length() > 5.0, "fitted anew");
    h.state_mut().stop();
    until(&mut h, "stopped", |app| !app.is_live());
    h.step();
    h.step();
    let sheet = h.state().canvas_rect().unwrap();
    for part in &h.state().document().schematic().parts {
        let at = h.state().screen_point(part.at).unwrap();
        assert!(sheet.contains(at), "{} at {at} of {sheet}", part.name);
    }
}

/// Not touched during the run, the view is the user's own after it, though the circuit was
/// whole in the wide sheet only.
#[test]
fn a_view_left_alone_during_a_run_is_as_it_was_after_it() {
    let (mut h, _) = divider();
    h.set_size(Vec2::new(900.0, 1000.0));
    h.run();
    h.key_press(Key::F);
    h.run();
    // Moved to the right, partly out of the sheet between the panels.
    let sheet = h.state().canvas_rect().unwrap();
    let from = sheet.center_bottom() - Vec2::new(0.0, 30.0);
    let by = Vec2::new(160.0, 0.0);
    for (pos, pressed) in [
        (from, Some(true)),
        (from + by, None),
        (from + by, Some(false)),
    ] {
        h.hover_at(pos);
        if let Some(pressed) = pressed {
            h.event(Event::PointerButton {
                pos,
                button: PointerButton::Middle,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        h.step();
    }
    h.run();
    let at = |h: &Harness<'_, SimfApp>| [screen(h, [0.0, 0.0]), screen(h, [10.0, 10.0])];
    let out = |h: &Harness<'_, SimfApp>| {
        let sheet = h.state().canvas_rect().unwrap();
        let parts = &h.state().document().schematic().parts;
        parts
            .iter()
            .any(|p| !sheet.contains(h.state().screen_point(p.at).unwrap()))
    };
    let before = at(&h);
    assert!(out(&h), "partly out of the sheet");
    start(&mut h);
    h.step();
    assert!(!out(&h), "whole in the wide sheet");
    h.state_mut().stop();
    until(&mut h, "stopped", |app| !app.is_live());
    h.step();
    h.step();
    for (a, b) in at(&h).into_iter().zip(before) {
        assert!((a - b).length() < 1.0, "{a} {b}");
    }
}

#[test]
fn a_play_that_is_refused_leaves_the_part_in_hand() {
    let (mut h, _) = divider();
    h.state_mut().document_mut().change("directives", |s| {
        s.directives.push(".ac dec 10 1 1k".into());
    });
    h.get_by_label("Resistor").click();
    h.run();
    h.state_mut().play();
    h.run();
    assert!(!h.state().is_live());
    assert!(h.query_by_label("Placing: Resistor").is_some());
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
    // Its properties cannot be changed: they are not shown.
    h.step();
    assert!(h.query_by_value("1k").is_none());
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
    // (Of a voltage that never changes, only the ends.)
    let kept = h.state().waves().unwrap().plot().x_range();
    assert!(
        kept.is_some_and(|(from, to)| from == 0.0 && to >= held),
        "{kept:?}, held at {held}"
    );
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
    // Dark at the start: a loaded machine may have let the run take its first step (it
    // may be a step ahead of its clock), whose leakage glows by some 1e-33.
    let dark = h.state().live_brightness("XLED").unwrap();
    assert!(dark < 1e-12, "{dark}");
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
fn play_runs_the_default_transient_in_place_of_another_analysis() {
    let mut document =
        Document::open(repository().join("examples/schematics/divider_pot.simf")).unwrap();
    document.change("command", |s| s.command = ".op".into());
    let revision = document.revision();
    let (mut h, clock) = window(document);
    start(&mut h);
    let netlist = h.state().live_netlist().unwrap().to_string();
    let lines: Vec<&str> = netlist.lines().collect();
    assert_eq!(lines[lines.len() - 2..], [".tran 0 1", ".end"], "{netlist}");
    assert!(!netlist.contains(".op"), "{netlist}");
    to(&mut h, &clock, 0.04);
    // The file keeps its command: Play changed nothing in it.
    assert_eq!(h.state().document().schematic().command, ".op");
    assert_eq!(h.state().document().revision(), revision);
    h.state_mut().stop();
    h.state_mut().wait_for_live();
    assert!(
        h.state().problems().is_empty(),
        "{:?}",
        h.state().problems()
    );
}

#[test]
fn play_on_a_schematic_with_no_command_runs_the_default_transient() {
    let mut document =
        Document::open(repository().join("examples/schematics/divider_pot.simf")).unwrap();
    document.change("command", |s| s.command.clear());
    let (mut h, clock) = window(document);
    start(&mut h);
    let netlist = h.state().live_netlist().unwrap().to_string();
    assert!(netlist.ends_with("\n.tran 0 1\n.end\n"), "{netlist}");
    to(&mut h, &clock, 0.04);
    assert_eq!(h.state().live_status().unwrap().state, State::Running);
    // F5 while paused goes on, as Play does.
    h.state_mut().pause_or_resume();
    until(&mut h, "it pauses", |app| {
        app.live_status().is_some_and(|s| s.state == State::Paused)
    });
    h.key_press(Key::F5);
    h.step();
    until(&mut h, "it goes on", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

#[test]
fn play_refuses_an_analysis_in_the_directives_and_a_step_saying_why() {
    let mut document =
        Document::open(repository().join("examples/schematics/divider_pot.simf")).unwrap();
    document.change("directives", |s| {
        s.directives.push("  .ac dec 10 1 1k ".into());
    });
    let n = document.schematic().directives.len();
    let (mut h, _clock) = window(document);
    h.state_mut().show_drawer(Drawer::Netlist);
    h.state_mut().play();
    h.step();
    assert!(!h.state().is_live());
    let said = h.state().status().unwrap().to_string();
    assert!(
        said.contains(&format!(
            "directive {n} (`.ac dec 10 1 1k`) is an analysis, and Play runs one transient"
        )),
        "{said}"
    );
    // Its reason is in front.
    assert_eq!(h.state().drawer(), Drawer::Messages);
    assert_eq!(h.state().drawer_open(), Some(true));

    // A .step: the netlist's refusal, about the analysis.
    h.state_mut().document_mut().change("directives", |s| {
        s.directives.pop();
        s.directives.push(".param z=1".into());
        s.directives.push(".step param z list 1 2".into());
    });
    h.state_mut().play();
    h.step();
    h.state_mut().wait_for_live();
    let said = h.state().status().unwrap().to_string();
    assert!(said.contains("Play cannot run .step lines"), "{said}");
    assert!(h.state().problems()[0].command);
}

#[test]
fn play_runs_the_schematic_s_own_tran_and_locks_the_other_runs() {
    // A `.tran` in any case is kept, with its steps.
    let mut document =
        Document::open(repository().join("examples/schematics/divider_pot.simf")).unwrap();
    document.change("command", |s| s.command = ".TRAN 0 10m 0 1u".into());
    let (mut h, _clock) = window(document);
    start(&mut h);
    let netlist = h.state().live_netlist().unwrap().to_string();
    assert!(netlist.ends_with("\n.TRAN 0 10m 0 1u\n.end\n"), "{netlist}");
    // Advanced analysis… and Run for… do not open while it plays.
    h.state_mut().edit_command();
    assert!(h.state_mut().command_dialog_mut().is_none());
    h.state_mut().open_run_for();
    assert!(h.state_mut().run_for_dialog_mut().is_none());
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

/// The astable 555 of the user's report: no operating point, no `.ic`.
const ASTABLE_555: &str = include_str!("data/astable_555.simf");

#[test]
fn play_runs_an_astable_555_from_power_on() {
    let (mut h, clock) = schematic("astable", ASTABLE_555);
    assert!(
        h.state().problems().is_empty(),
        "{:?}",
        h.state().problems()
    );
    start(&mut h);
    // Messages says why at once, before the clock moves.
    h.step();
    assert_eq!(h.state().problems().len(), 1, "{:?}", h.state().problems());
    // From 0 V, C1 charges to 2/3 of the supply in ln 3 · 221k · 1 µF = 0.243 s: the
    // output is high until then, and low for the 0.155 s of the discharge after it.
    // The clock moves 20 ms at a time: a run never leads it by more than MAX_LEAD.
    let mut t = 0.0;
    let mut to_time = |h: &mut Harness<'_, SimfApp>, end: f64| {
        while t < end - 1e-9 {
            t = (t + 0.02).min(end);
            to(h, &clock, t);
        }
    };
    to_time(&mut h, 0.1);
    let high = newest(&h, "V(out)");
    assert!(high > 4.0, "{high}");
    to_time(&mut h, 0.3);
    let low = newest(&h, "V(out)");
    assert!(low < 1.0, "{low}");
    // Messages says why it started from power-on.
    let problems = h.state().problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].warning, "{problems:?}");
    assert!(
        problems[0].message.contains("starts from power-on")
            && problems[0].message.contains("X1:trigger"),
        "{}",
        problems[0].message
    );
    // Stopping keeps it listed.
    h.state_mut().stop();
    h.state_mut().wait_for_live();
    h.step();
    assert_eq!(h.state().problems().len(), 1, "{:?}", h.state().problems());
}

/// A warning given while a live run goes on reaches Messages after those it started
/// with: an ATmega328P whose program writes a register SimF does not model (at
/// 1.3 µs), beside an astable 555 that started the run from power-on.
#[test]
fn warnings_given_during_a_live_run_reach_messages() {
    let hex = repository().join("crates/simf-netlist/tests/avr/unmodeled.hex");
    let pins: Vec<String> = [
        "pc6", "pd0", "pd1", "pd2", "pd3", "pd4", "vcc", "0", "pb6", "pb7", "pd5", "pd6", "pd7",
        "pb0", "pb1", "pb2", "pb3", "pb4", "pb5", "vcc", "aref", "0", "pc0", "pc1", "pc2", "pc3",
        "pc4", "pc5",
    ]
    .iter()
    .map(|p| p.to_string())
    .collect();
    let text = format!(
        "astable and a program
V1 vcc 0 5
R1 vcc dis 20k
R2 dis c 10k
C1 c 0 10n
X1 0 c out vcc ctrl c dis vcc timer555
RL out 0 10k
XU1 {} atmega328p firmware={} lfuse=0xC0
.tran 0 1
",
        pins.join(" "),
        hex.display().to_string().replace('\\', "/")
    );
    let path = file("midrun", "main.cir", &text);
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::from_path(&path, Vec::new()).unwrap();
    app.set_live_clock(clock.clone());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    let messages: Vec<String> = h
        .state()
        .problems()
        .iter()
        .map(|p| p.message.clone())
        .collect();
    assert!(messages[0].contains("starts from power-on"), "{messages:?}");
    assert!(
        messages[1..].iter().any(|m| m.contains("OSCCAL")),
        "{messages:?}"
    );
    // Each once, however many frames went by.
    let mut unique = messages.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), messages.len(), "{messages:?}");
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

#[test]
fn an_led_named_led1_glows_and_plots_under_that_name() {
    let text = LED_PWM.replace("name = \"XLED\"", "name = \"LED1\"");
    let (mut h, clock) = schematic("led1", &text);
    start(&mut h);
    to(&mut h, &clock, 25e-3);
    let brightness = h.state().live_brightness("LED1").unwrap();
    assert!((0.3..0.38).contains(&brightness), "{brightness}");
    // Its current is I(XLED1:a) in the run, labelled as the sheet names it.
    h.state_mut().probe_at([10.0, -4.0]);
    let viewer = h.state().waves().unwrap();
    assert!(
        viewer.trace_names(0).contains(&"I(XLED1:a)".to_string()),
        "{:?}",
        viewer.trace_names(0)
    );
    assert!(
        viewer.trace_labels(0).contains(&"I(LED1:a)".to_string()),
        "{:?}",
        viewer.trace_labels(0)
    );
    h.run();
    assert!(
        h.query_all_by_label_contains("I(LED1:a)").next().is_some(),
        "the legend"
    );
    let left: Vec<String> = h
        .query_all_by_label_contains("XLED1")
        .map(|n| format!("{n:?}").chars().take(300).collect())
        .collect();
    assert!(left.is_empty(), "{left:#?}");
}

#[test]
fn a_touchpad_s_small_scrolls_add_up_to_a_notch_of_a_live_knob() {
    let (mut h, clock) = divider();
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.key_press(Key::F);
    h.step();
    h.step();
    let over = screen(&h, [10.5, 5.5]);
    h.hover_at(over);
    h.step();
    let scroll = |h: &mut Harness<'_, SimfApp>, points: f32| {
        h.event(Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: Vec2::new(0.0, points),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        h.step();
    };
    // Ten scrolls of 4 points, a frame each: 40 points, less than the 50 of a notch.
    for _ in 0..10 {
        scroll(&mut h, 4.0);
    }
    assert_eq!(knob_value(&h), 0.25, "no notch yet");
    // Three more: 52 points, one notch (a hundredth), and the rest is kept.
    for _ in 0..3 {
        scroll(&mut h, 4.0);
    }
    assert!((knob_value(&h) - 0.26).abs() < 1e-9, "{}", knob_value(&h));
    // Back down by 52: the 2 points kept and 50 more, one notch down.
    for _ in 0..13 {
        scroll(&mut h, -4.0);
    }
    assert!((knob_value(&h) - 0.25).abs() < 1e-9, "{}", knob_value(&h));
}

/// The live run's one knob's value.
fn knob_value(h: &Harness<'_, SimfApp>) -> f64 {
    h.state().live_controls()[0].value
}

#[test]
fn a_knob_named_pot1_is_turned_by_that_name() {
    let (mut h, clock) = divider();
    // A friendly name: the netlist calls it XPOT1.
    h.state_mut().document_mut().change("rename", |s| {
        let id = s.part_named("X1").unwrap().id;
        s.part_mut(id).unwrap().name = "POT1".into();
    });
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.state_mut()
        .set_live_value("POT1", "position", 0.8)
        .unwrap();
    to(&mut h, &clock, 2e-3);
    h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
    assert!((newest(&h, "V(out)") - out(0.8)).abs() < 1e-6);
}

/// A part with several knobs: each has its area on the symbol, where its value stands and where
/// a click opens its own slider; a click on the rest of the part opens none.
#[test]
fn each_knob_of_a_sensor_has_its_own_slider() {
    let text = "format = 1\n[simulation]\ncommand = \".tran 0 10m\"\n\
         [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [-8, 0]\nvalue = \"5\"\n\
         [[part]]\nname = \"U1\"\ncomponent = \"bme280\"\nat = [0, 0]\n\
         [[wire]]\nfrom = [-8, 0]\nto = [0, 0]\n[[ground]]\nat = [-8, 4]\n[[ground]]\nat = [0, 1]\n";
    let (mut h, clock) = schematic("bme280-knobs", text);
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.key_press(Key::F);
    h.step();
    h.step();
    let names = ["temperature", "pressure", "humidity"];
    // The middles of the areas in the component's file.
    let areas = [[7.8, 0.6], [7.8, 2.0], [7.8, 3.4]];
    let open = |h: &mut Harness<'_, SimfApp>| {
        h.step();
        names.map(|name| h.query_by_label(&format!("U1 {name}")).is_some())
    };
    let value = |h: &Harness<'_, SimfApp>, name: &str| {
        let controls = h.state().live_controls();
        controls.iter().find(|c| c.name == name).unwrap().value
    };
    let before = names.map(|name| value(&h, name));
    for (k, area) in areas.into_iter().enumerate() {
        let at = screen(&h, area);
        click_at(&mut h, at);
        let mut only = [false; 3];
        only[k] = true;
        assert_eq!(open(&mut h), only);
        // It works its own value, and no other.
        let end = on_slider(&h, &format!("U1 {}", names[k]), 1.0);
        click_at(&mut h, end);
        h.step();
        for (n, name) in names.iter().enumerate() {
            assert_eq!(value(&h, name) == before[n], n > k, "{name} after {k}");
        }
    }
    // Between the areas there is no knob.
    let edge = screen(&h, [1.2, -0.8]);
    click_at(&mut h, edge);
    assert_eq!(open(&mut h), [false; 3]);
}

/// A clock is set during a run by typing in the fields of its symbol; nobody turns the
/// temperature of a clock.
#[test]
fn a_clock_is_set_by_typing_a_date_and_a_time() {
    let text = "format = 1\n[simulation]\ncommand = \".tran 0 10m\"\n\
         [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [-8, 0]\nvalue = \"5\"\n\
         [[part]]\nname = \"U1\"\ncomponent = \"ds3231\"\nat = [0, 0]\n\
         [[wire]]\nfrom = [-8, 0]\nto = [0, 0]\n[[ground]]\nat = [-8, 4]\n[[ground]]\nat = [0, 1]\n";
    let (mut h, clock) = schematic("clock-set", text);
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.key_press(Key::F);
    h.step();
    h.step();
    let values = |h: &Harness<'_, SimfApp>| {
        let controls = h.state().live_controls();
        let values = controls.iter().map(|c| (c.name.clone(), c.value));
        values.collect::<Vec<_>>()
    };
    let are = |h: &Harness<'_, SimfApp>, date: f64, clock: f64| {
        assert_eq!(values(h), [("date".into(), date), ("clock".into(), clock)]);
    };
    let shown = |h: &Harness<'_, SimfApp>, text: &str| {
        let shapes = &h.output().shapes;
        shapes
            .iter()
            .any(|s| matches!(&s.shape, eframe::egui::Shape::Text(t) if t.galley.text() == text))
    };
    are(&h, 20_260_101.0, 120_000.0);
    assert!(shown(&h, "2026-01-01") && shown(&h, "12:00:00"));
    // The middles of the areas in the component's file.
    let (date, time) = ([9.0, 1.0], [9.0, 3.0]);
    let open = |h: &mut Harness<'_, SimfApp>, area: [f32; 2], text: &str| {
        let at = screen(h, area);
        click_at(h, at);
        h.step();
        h.step();
        // (All of the old text is selected.)
        h.event(Event::Text(text.into()));
        h.step();
    };
    let is_open = |h: &Harness<'_, SimfApp>, what: &str| {
        h.query_by_label(&format!("Set the {what} of U1:"))
            .is_some()
    };
    open(&mut h, date, "2028-02-29");
    assert!(is_open(&h, "date"));
    h.key_press(Key::Enter);
    h.step();
    h.step();
    are(&h, 20_280_229.0, 120_000.0);
    assert!(!is_open(&h, "date") && shown(&h, "2028-02-29"));

    // What is no time is not taken, and says why.
    open(&mut h, time, "25:00");
    h.key_press(Key::Enter);
    h.step();
    h.step();
    assert!(is_open(&h, "time"));
    assert!(shown(&h, "Write a time such as 18:30:00"));
    are(&h, 20_280_229.0, 120_000.0);
    // Escape leaves the box, whatever is in it, and not the run.
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("18:30".into()));
    h.step();
    assert!(!shown(&h, "Write a time such as 18:30:00"));
    h.key_press(Key::Escape);
    h.step();
    h.step();
    assert!(!is_open(&h, "time") && h.state().is_live());
    are(&h, 20_280_229.0, 120_000.0);

    // A click elsewhere sets what was typed.
    open(&mut h, time, "18:30");
    let away = screen(&h, [2.0, -0.6]);
    click_at(&mut h, away);
    h.step();
    assert!(!is_open(&h, "time"));
    are(&h, 20_280_229.0, 183_000.0);
    // The same again tells the clock again, and reads the same.
    for again in [183_000.5, 183_000.0] {
        open(&mut h, time, "183000");
        h.key_press(Key::Enter);
        h.step();
        h.step();
        are(&h, 20_280_229.0, again);
        assert!(shown(&h, "18:30:00"));
    }
    // A box that was opened and left sets nothing; from it, a click opens the other's.
    let (first, second) = (screen(&h, time), screen(&h, date));
    click_at(&mut h, first);
    h.step();
    click_at(&mut h, second);
    h.step();
    assert!(is_open(&h, "date") && !is_open(&h, "time"));
    are(&h, 20_280_229.0, 183_000.0);

    // What was typed stays when its own field is clicked again.
    open(&mut h, time, "08:05:09");
    for _ in 0..2 {
        click_at(&mut h, first);
        h.step();
        h.step();
        assert!(is_open(&h, "time"));
        are(&h, 20_280_229.0, 80_509.0);
    }
    click_at(&mut h, away);
    h.step();
    are(&h, 20_280_229.0, 80_509.0);

    // The sheet gives its place to the Code tab: what was typed is set, and Escape is the run's.
    open(&mut h, time, "21:00");
    h.state_mut().show_code(true);
    h.step();
    h.step();
    are(&h, 20_280_229.0, 210_000.0);
    h.state_mut().show_code(false);
    h.step();
    h.step();
    assert!(!is_open(&h, "time"));

    // A click may be slow: the button is held for more than a second.
    let hold = |h: &mut Harness<'_, SimfApp>, at: Pos2| {
        h.hover_at(at);
        h.step();
        button(h, at, true);
        for _ in 0..80 {
            h.step();
        }
        button(h, at, false);
        h.step();
        h.step();
    };
    hold(&mut h, first);
    assert!(is_open(&h, "time"));
    // The box keeps the keyboard, though something takes it that is no click and no key.
    h.ctx.memory_mut(|m| m.stop_text_input());
    for _ in 0..3 {
        h.step();
        assert!(is_open(&h, "time"));
    }
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("20:15".into()));
    h.step();
    // What is typed is set by a slow click on the other field too.
    hold(&mut h, second);
    assert!(is_open(&h, "date") && !is_open(&h, "time"));
    are(&h, 20_280_229.0, 201_500.0);
    // Pressed on one field and let go on another, none opens.
    h.key_press(Key::Escape);
    h.step();
    h.step();
    button(&h, second, true);
    h.step();
    h.hover_at(first);
    h.step();
    button(&h, first, false);
    h.step();
    h.step();
    assert!(!is_open(&h, "date") && !is_open(&h, "time"));
    h.state_mut()
        .set_live_value("U1", "clock", 210_000.0)
        .unwrap();

    // The buttons of the box step each number, and Set sets it: nothing has to be typed.
    let work = |h: &mut Harness<'_, SimfApp>, name: &str| {
        let at = h.get_by_label(name).rect().center();
        click_at(h, at);
        h.step();
        h.step();
    };
    click_at(&mut h, first);
    h.step();
    h.step();
    for name in ["One hour more", "One minute less", "One second more"] {
        work(&mut h, name);
        assert!(is_open(&h, "time"), "{name}");
    }
    assert!(shown(&h, "22:59:01"));
    are(&h, 20_280_229.0, 210_000.0);
    // The box still has the keyboard.
    h.key_press(Key::Backspace);
    h.step();
    h.key_press(Key::Backspace);
    h.step();
    // What is half written is no mistake yet: it is one when it is to be set.
    assert!(shown(&h, "22:59:") && !shown(&h, "Write a time such as 18:30:00"));
    work(&mut h, "Set");
    assert!(is_open(&h, "time") && shown(&h, "Write a time such as 18:30:00"));
    are(&h, 20_280_229.0, 210_000.0);
    // From what is no time, the steps start at the one that is set.
    work(&mut h, "One hour less");
    assert!(shown(&h, "20:00:00") && !shown(&h, "Write a time such as 18:30:00"));
    work(&mut h, "Set");
    assert!(!is_open(&h, "time"));
    are(&h, 20_280_229.0, 200_000.0);
    // Held down, a button goes on; Cancel drops it all.
    click_at(&mut h, second);
    h.step();
    h.step();
    let year = h.get_by_label("One year more").rect().center();
    hold(&mut h, year);
    assert!(is_open(&h, "date") && !shown(&h, "2029-02-28"));
    work(&mut h, "Cancel");
    assert!(!is_open(&h, "date"));
    are(&h, 20_280_229.0, 200_000.0);
    // By the keyboard alone: Tab goes to the first button, and Enter works it.
    click_at(&mut h, second);
    h.step();
    h.step();
    for key in [Key::Tab, Key::Enter] {
        h.key_press(key);
        h.step();
        h.step();
        h.step();
        assert!(is_open(&h, "date"));
    }
    assert!(shown(&h, "2029-02-28"));
    // A click in the box, beside its buttons, does not leave it.
    let beside = h.get_by_label("Set the date of U1:").rect().center();
    click_at(&mut h, beside);
    h.step();
    assert!(is_open(&h, "date"));
    h.key_press(Key::Escape);
    h.step();
    h.step();
    assert!(!is_open(&h, "date") && h.state().is_live());
    are(&h, 20_280_229.0, 200_000.0);
    h.state_mut()
        .set_live_value("U1", "clock", 210_000.0)
        .unwrap();

    // A program that works the window is told what is no date.
    let refused = h.state_mut().set_live_value("U1", "date", 20_280_230.0);
    assert!(refused.unwrap_err().contains("must be a day from 20000101"));
    are(&h, 20_280_229.0, 210_000.0);

    open(&mut h, time, "22:00");
    h.state_mut().show_code(true);
    h.step();
    h.key_press(Key::Escape);
    h.step();
    until(&mut h, "stopped", |app| !app.is_live());
}
