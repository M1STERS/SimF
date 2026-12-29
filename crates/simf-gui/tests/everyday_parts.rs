//! The everyday parts of a kit in the window, headless: a display's segments lit by their
//! own LEDs, a keypad's keys and labels, a slide switch, and a parameter chosen from a list.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_gui::examples::EXAMPLES;
use simf_gui::run::{Clock, ManualClock, State};
use simf_netlist::arduino::Lookup;
use simf_schematic::{Document, Point};

fn window(test: &str, text: &str) -> (Harness<'static, SimfApp>, Arc<ManualClock>) {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("simf-gui-everyday-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sheet.simf");
    std::fs::write(&path, text).unwrap();
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(Document::open(path).unwrap(), Vec::new());
    app.set_live_clock(clock.clone());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    (h, clock)
}

fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    until_in(h, 60, what, ok);
}

fn until_in(h: &mut Harness<'_, SimfApp>, seconds: u64, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(seconds),
            "never: {what} ({:?}, {:?}, {:?})",
            h.state().live_status(),
            h.state().status(),
            h.state().problems()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// One run starts at a time: many sketches compiled at once take longer than each is waited for.
static STARTING: Mutex<()> = Mutex::new(());

fn start(h: &mut Harness<'_, SimfApp>) {
    let _one = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    h.state_mut().play();
    h.step();
    // (arduino-cli's first build for an ESP32 compiles its whole core: more than a minute.)
    until_in(h, 300, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
}

fn to(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, t: f64) {
    // In steps of 20 ms, as a real clock moves: a run more than 50 ms behind its clock
    // goes on from where it is.
    loop {
        let next = (clock.seconds() + 20e-3).min(t);
        clock.set(next);
        until(h, "the run reaches the clock", |app| {
            app.live_status().is_some_and(|s| s.time >= next)
        });
        if next >= t {
            break;
        }
    }
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
}

fn screen(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1])
}

fn button(h: &mut Harness<'_, SimfApp>, pos: Pos2, pressed: bool) {
    h.hover_at(pos);
    h.step();
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    h.step();
}

fn control(h: &Harness<'_, SimfApp>, name: &str) -> f64 {
    let controls = h.state().live_controls();
    controls.iter().find(|c| c.name == name).expect(name).value
}

/// Two-pin elements between nets, side by side at y = 20, each end named by a label.
fn elements(list: &[(&str, &str, &str, &str, &str)]) -> String {
    let mut text = String::new();
    for (k, (name, element, value, above, below)) in list.iter().enumerate() {
        let x = 4 * k as i32;
        text += &format!(
            "[[part]]\nname = \"{name}\"\nelement = \"{element}\"\nat = [{x}, 20]\nvalue = \"{value}\"\n"
        );
        for (net, y) in [(above, 20), (below, 24)] {
            text += &match *net {
                "0" => format!("[[ground]]\nat = [{x}, {y}]\n"),
                net => format!("[[label]]\nname = \"{net}\"\nat = [{x}, {y}]\n"),
            };
        }
    }
    text
}

fn label(net: &str, x: i32, y: i32) -> String {
    match net {
        "0" => format!("[[ground]]\nat = [{x}, {y}]\n"),
        net => format!("[[label]]\nname = \"{net}\"\nat = [{x}, {y}]\n"),
    }
}

/// Four digits, multiplexed: segment `a` is high, and digits 1 and 2 are taken low for a
/// quarter and a half of each 1 ms. Each digit's segment `a` shines by its own share, and
/// nothing else is lit.
#[test]
fn a_multiplexed_display_lights_each_digit_by_its_own_share() {
    for (common, color, wanted) in [
        ("cathode", "red", [0xff, 0x3b, 0x1f]),
        ("anode", "blue", [0x2f, 0x6b, 0xff]),
    ] {
        // For a common anode every level is the other way round.
        let (high, low) = if common == "cathode" { (5, 0) } else { (0, 5) };
        let mut text = format!(
            "format = 1\n[simulation]\ncommand = \".tran 0 100m\"\n\
             [[part]]\nname = \"DS1\"\ncomponent = \"seven_segment_4\"\nat = [0, 0]\n\
             parameters = {{ common = \"{common}\", color = \"{color}\" }}\n"
        );
        text += &label("seg", 0, 0);
        text += &label("c1", 4, 9);
        text += &label("c2", 9, 9);
        text += &elements(&[
            ("V1", "V", &format!("{high}"), "vs", "0"),
            ("R1", "R", "330", "vs", "seg"),
            (
                "V2",
                "V",
                &format!("PULSE({high} {low} 0 1u 1u 249u 1m)"),
                "c1",
                "0",
            ),
            (
                "V3",
                "V",
                &format!("PULSE({high} {low} 400u 1u 1u 499u 1m)"),
                "c2",
                "0",
            ),
        ]);
        let (mut h, clock) = window(&format!("display-{common}"), &text);
        assert_eq!(h.state().live_light("DS1", "a1"), None, "before Play");
        start(&mut h);
        to(&mut h, &clock, 50e-3);
        let light = |name: &str| h.state().live_light("DS1", name).expect(name);
        let ((one, color), (two, _)) = (light("a1"), light("a2"));
        assert_eq!(color, wanted);
        assert!(one > 0.05, "{one}");
        assert!((two / one - 2.0).abs() < 0.02, "{two} beside {one}");
        if common == "cathode" {
            // 5 V less the segment's drop, through 330 Ω, a quarter of the time, of 10 mA:
            // the datasheet's curve at 9 mA is 1.88 V.
            let expected = (5.0 - 1.88) / 330.0 / 4.0 / 10e-3;
            assert!(
                (one / expected - 1.0).abs() < 0.03,
                "{one}, expected {expected}"
            );
        }
        for dark in ["a3", "a4", "b1", "g2", "dp1"] {
            assert!(light(dark).0 < 1e-3, "{dark}: {:?}", light(dark));
        }
    }
}

/// A key is pressed on its own square, and says what `labels` gives it.
#[test]
fn a_keypad_s_keys_are_pressed_where_they_are_drawn() {
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 100m\"\n\
         [[part]]\nname = \"KEY1\"\ncomponent = \"keypad_4x4\"\nat = [0, 0]\n\
         parameters = { labels = \"Q W E R\" }\n",
    );
    text += &label("row", 2, 11);
    text += &label("col", 7, 11);
    text += &elements(&[("V1", "V", "5", "row", "0"), ("R1", "R", "10k", "col", "0")]);
    let (mut h, clock) = window("keypad", &text);
    let texts = |h: &Harness<'_, SimfApp>| -> Vec<String> {
        h.output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                eframe::egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect()
    };
    // Its own four labels; the other keys, which have none, do not say the default's.
    let drawn = texts(&h);
    assert!(drawn.contains(&"W".to_string()), "{drawn:?}");
    assert!(!drawn.contains(&"#".to_string()), "{drawn:?}");
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    // Row 2, column 3: its square's middle.
    let key = screen(&h, [5.5, 3.4]);
    button(&mut h, key, true);
    let pressed: Vec<String> = h
        .state()
        .live_controls()
        .into_iter()
        .filter(|c| c.value > 0.5)
        .map(|c| c.name)
        .collect();
    assert_eq!(pressed, ["k23"]);
    to(&mut h, &clock, 2e-3);
    h.state_mut().waves_mut().unwrap().add("V(col)").unwrap();
    let newest = |h: &Harness<'_, SimfApp>| h.state().waves().unwrap().newest("V(col)").unwrap();
    assert!((newest(&h) - 5.0).abs() < 1e-3, "{}", newest(&h));
    let key = screen(&h, [5.5, 3.4]);
    button(&mut h, key, false);
    assert_eq!(control(&h, "k23"), 0.0);
    to(&mut h, &clock, 3e-3);
    assert!(newest(&h).abs() < 1e-3, "{}", newest(&h));
}

#[test]
fn a_slide_switch_is_moved_by_a_click() {
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 100m\"\n\
         [[part]]\nname = \"SW1\"\ncomponent = \"slide_switch\"\nat = [0, 0]\n",
    );
    for (net, y) in [("up", 0), ("com", 2), ("down", 4)] {
        text += &label(net, 0, y);
    }
    text += &elements(&[
        ("V1", "V", "5", "com", "0"),
        ("R1", "R", "10k", "up", "0"),
        ("R2", "R", "10k", "down", "0"),
    ]);
    let (mut h, clock) = window("slide", &text);
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    for on in [1.0, 0.0] {
        let at = screen(&h, [1.5, 2.0]);
        button(&mut h, at, true);
        button(&mut h, at, false);
        assert_eq!(control(&h, "on"), on);
    }
}

/// The colour is picked from a list; picking the default leaves nothing in the file.
#[test]
fn a_parameter_with_choices_is_picked_from_a_list() {
    let text = "format = 1\n[[part]]\nname = \"LED1\"\ncomponent = \"led\"\nat = [0, 0]\n";
    let (mut h, _) = window("choices", text);
    let part = screen(&h, [0.0, 2.0]);
    button(&mut h, part, true);
    button(&mut h, part, false);
    h.run();
    let color = |h: &Harness<'_, SimfApp>| {
        let sheet = h.state().document().schematic();
        sheet.parts[0].parameters.get("color").cloned()
    };
    for (pick, stored) in [("green", Some("green")), ("red", None)] {
        h.get_by_label("color").click();
        h.run();
        h.get_by_label(pick).click();
        h.run();
        assert_eq!(color(&h).as_deref(), stored);
    }
}

/// The keypad example: its sketch shows each key pressed on the display, in figures whose
/// segments are the usual ones (a display's own datasheet names them a to g).
#[test]
fn the_keypad_example_shows_the_keys_on_its_display() {
    if Lookup::system(None).find().is_err() {
        eprintln!("skipped the_keypad_example_shows_the_keys_on_its_display: no arduino-cli");
        return;
    }
    let example = EXAMPLES
        .iter()
        .find(|e| e.file() == "keypad_display.simf")
        .unwrap();
    let (mut h, clock) = window("example", example.files[0].1);
    let dir = h
        .state()
        .document()
        .path()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    std::fs::create_dir_all(dir.join("keypad_display")).unwrap();
    std::fs::write(dir.join(example.files[1].0), example.files[1].1).unwrap();
    start(&mut h);
    let shown = |h: &Harness<'_, SimfApp>, digit: usize| -> String {
        "abcdefg"
            .chars()
            .filter(|s| {
                let (lit, _) = h.state().live_light("DS1", &format!("{s}{digit}")).unwrap();
                // Lit by its share of the time, or not at all.
                assert!(!(0.01..0.05).contains(&lit), "{s}{digit}: {lit}");
                lit > 0.05
            })
            .collect()
    };
    // The board's chip starts 65 ms after its supply.
    to(&mut h, &clock, 100e-3);
    assert_eq!([1, 2, 3, 4].map(|d| shown(&h, d)), ["", "", "", ""]);
    // The whole sheet in view, above the panes the run opened.
    h.key_press(Key::F);
    for _ in 0..5 {
        h.step();
    }
    // The keypad stands at (-18, 0); the middles of its keys are 2 apart, from (2, 1.4).
    let mut press = |row: usize, column: usize| {
        let key = screen(&h, [-16.0 + 2.0 * column as f32, 1.4 + 2.0 * row as f32]);
        for pressed in [true, false] {
            button(&mut h, key, pressed);
            assert_eq!(
                control(&h, &format!("k{}{}", row + 1, column + 1)) > 0.5,
                pressed
            );
            let now = clock.seconds();
            to(&mut h, &clock, now + 30e-3);
        }
        [1, 2, 3, 4].map(|d| shown(&h, d))
    };
    assert_eq!(press(0, 0), ["", "", "", "bc"]); // 1
    assert_eq!(press(1, 0), ["", "", "bc", "bcfg"]); // 4
    assert_eq!(press(2, 2), ["", "bc", "bcfg", "abcdfg"]); // 9
    assert_eq!(press(3, 1), ["bc", "bcfg", "abcdfg", "abcdef"]); // 0
    assert_eq!(press(3, 0), ["", "", "", ""]); // *
}

/// The motor example: its knob at 0.9 of the way turns the motor forward and the servo to
/// 162 degrees, and at 0.1 back and to 17.9. The converter reads 921 and 102 of 1023, for
/// pulses of 2210 and 689 us, and 500 to 2400 us are the servo's 0 to 180 degrees.
#[test]
fn the_motor_example_follows_its_knob() {
    if Lookup::system(None).find().is_err() {
        eprintln!("skipped the_motor_example_follows_its_knob: no arduino-cli");
        return;
    }
    let example = EXAMPLES.iter().find(|e| e.file() == "motor_servo.simf");
    let example = example.unwrap();
    let (mut h, clock) = window("motor-example", example.files[0].1);
    let path = h.state().document().path().unwrap().to_path_buf();
    let sketch = path.with_file_name(example.files[1].0);
    std::fs::create_dir_all(sketch.parent().unwrap()).unwrap();
    std::fs::write(sketch, example.files[1].1).unwrap();
    start(&mut h);
    let face = |h: &Harness<'_, SimfApp>, part: &str| h.state().live_shaft(part).unwrap().text;
    let at = |h: &Harness<'_, SimfApp>, degrees: f64| {
        let arm: f64 = face(h, "SV1").trim_end_matches('\u{b0}').parse().unwrap();
        assert!((arm - degrees).abs() < 0.3, "{arm} {degrees}");
    };
    to(&mut h, &clock, 0.5);
    at(&h, 162.0);
    let speed = face(&h, "M1");
    assert!(
        speed.ends_with(" rpm") && !speed.starts_with(['-', '0']),
        "{speed}"
    );
    h.state_mut()
        .set_live_value("POT1", "position", 0.1)
        .unwrap();
    to(&mut h, &clock, 1.0);
    at(&h, 17.9);
    assert!(face(&h, "M1").starts_with('-'), "{}", face(&h, "M1"));
}

/// The night light: its photoresistor is 14 kΩ at 10 lx, falling as the 0.6th power of the light
/// (GL5528), so over 10 kΩ it is at half the supply, the knob's level, at 17.5 lx. The 1 MΩ
/// around the comparator parts the two ways a little.
#[test]
fn the_night_light_goes_on_in_the_dark() {
    let example = EXAMPLES.iter().find(|e| e.file() == "night_light.simf");
    let (mut h, clock) = window("night-light", example.unwrap().files[0].1);
    start(&mut h);
    let mut now = 0.0;
    for (lux, lit) in [
        (100.0, false),
        (19.0, false),
        (16.0, true),
        (17.5, true),
        (19.0, false),
        (17.5, false),
    ] {
        h.state_mut().set_live_value("LDR1", "lux", lux).unwrap();
        now += 0.2;
        to(&mut h, &clock, now);
        let light = h.state().live_brightness("LED1").expect("LED1");
        assert_eq!(light > 0.1, lit, "{lux} lx: {light}");
    }
}

/// The joystick example: pushed fully to a side it turns the motor at 2400 eighths of a step per
/// second (90 rpm) that way, let go it stops, and the button takes it back.
#[test]
fn the_joystick_example_turns_its_motor() {
    if Lookup::system(None).find().is_err() {
        eprintln!("skipped the_joystick_example_turns_its_motor: no arduino-cli");
        return;
    }
    let example = EXAMPLES
        .iter()
        .find(|e| e.file() == "joystick_stepper.simf");
    let example = example.unwrap();
    let (mut h, clock) = window("joystick-example", example.files[0].1);
    let path = h.state().document().path().unwrap().to_path_buf();
    let sketch = path.with_file_name(example.files[1].0);
    std::fs::create_dir_all(sketch.parent().unwrap()).unwrap();
    std::fs::write(sketch, example.files[1].1).unwrap();
    start(&mut h);
    let mut now = 0.0;
    let mut go = |h: &mut Harness<'_, SimfApp>, set: &[(&str, f64)], time: f64| {
        for (parameter, value) in set {
            h.state_mut()
                .set_live_value("JOY1", parameter, *value)
                .unwrap();
        }
        now += time;
        to(h, &clock, now);
        h.state().live_shaft("M1").expect("M1").degrees
    };
    let rest = go(&mut h, &[], 0.2);
    // Up to its speed (96 changes of 5 ms), then 0.1 s: 54 degrees.
    let from = go(&mut h, &[("x", 1.0)], 0.7);
    let turned = (go(&mut h, &[], 0.1) - from).rem_euclid(360.0);
    assert!((turned - 54.0).abs() < 4.0, "{turned}");
    let from = go(&mut h, &[("x", -1.0)], 1.2);
    let turned = (from - go(&mut h, &[], 0.1)).rem_euclid(360.0);
    assert!((turned - 54.0).abs() < 4.0, "back: {turned}");
    let still = go(&mut h, &[("x", 0.0)], 0.7);
    assert!((go(&mut h, &[], 0.1) - still).abs() < 1.0);
    go(&mut h, &[("pressed", 1.0)], 0.1);
    let home = go(&mut h, &[("pressed", 0.0)], 2.5);
    let off = (home - rest + 180.0).rem_euclid(360.0) - 180.0;
    assert!(off.abs() < 1.0, "{rest} {home}");
}

/// A motor and a servo in the window: the shaft turns the way of the current and says its
/// speed, the servo's arm stands at the angle its pulse says, and a knob brakes the motor.
#[test]
fn a_motor_turns_and_a_servo_points() {
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
         [[part]]\nname = \"M1\"\ncomponent = \"dc_motor\"\nat = [0, 0]\n\
         [[part]]\nname = \"M2\"\ncomponent = \"dc_motor\"\nat = [10, 0]\n\
         [[part]]\nname = \"SV1\"\ncomponent = \"sg90\"\nat = [20, 0]\n",
    );
    for (net, x, y) in [
        ("v", 0, 0),
        ("0", 0, 6),
        ("0", 10, 0),
        ("v", 10, 6),
        ("pulse", 20, 1),
        ("vcc", 20, 2),
        ("0", 20, 3),
    ] {
        text += &label(net, x, y);
    }
    text += &elements(&[
        ("V1", "V", "4.5", "v", "0"),
        ("V2", "V", "5", "vcc", "0"),
        ("V3", "V", "PULSE(0 5 1m 1u 1u 2.4m 20m)", "pulse", "0"),
    ]);
    let (mut h, clock) = window("motor", &text);
    assert_eq!(h.state().live_shaft("M1"), None, "before Play");
    start(&mut h);
    to(&mut h, &clock, 0.4);
    let face = |h: &Harness<'_, SimfApp>, part: &str| h.state().live_shaft(part).expect(part);
    assert_eq!(face(&h, "M1").text, "185 rpm");
    assert_eq!(face(&h, "M2").text, "-185 rpm");
    let (one, two) = (face(&h, "M1").degrees, face(&h, "M2").degrees);
    assert!(one != 0.0 && (one + two).abs() < 1.0, "{one} {two}");
    let arm = face(&h, "SV1");
    assert_eq!(arm.text, "180.0°");
    assert!((arm.degrees - 180.0).abs() < 0.05);
    // The motor's knob brakes it.
    h.state_mut().set_live_value("M1", "load", 1.0).unwrap();
    to(&mut h, &clock, 0.8);
    let slow: f64 = face(&h, "M1")
        .text
        .trim_end_matches(" rpm")
        .parse()
        .unwrap();
    assert!(slow < 60.0, "{slow}");
    assert_eq!(face(&h, "M2").text, "-185 rpm");
}

/// A stepper's shaft stands at its angle, held by one coil and then by the other; the
/// distance sensor's knob is its object, and its echo follows it.
#[test]
fn a_stepper_stands_where_its_coils_hold_it() {
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
         [[part]]\nname = \"M1\"\ncomponent = \"stepper_bipolar\"\nat = [0, 0]\n\
         [[part]]\nname = \"US1\"\ncomponent = \"hc_sr04\"\nat = [20, 0]\n",
    );
    for (net, x, y) in [
        ("a", 0, 1),
        ("0", 0, 5),
        ("b", 4, 8),
        ("0", 8, 8),
        ("vcc", 20, 0),
        ("trig", 20, 1),
        ("echo", 20, 2),
        ("0", 20, 3),
    ] {
        text += &label(net, x, y);
    }
    text += &elements(&[
        ("V1", "V", "PULSE(2.8 0 0.1 1m 1m 10 20)", "a", "0"),
        ("V2", "V", "PULSE(0 2.8 0.1 1m 1m 10 20)", "b", "0"),
        ("V3", "V", "5", "vcc", "0"),
        ("V4", "V", "PULSE(0 5 1m 1u 1u 10u 60m)", "trig", "0"),
        ("R1", "R", "100k", "echo", "0"),
    ]);
    let (mut h, clock) = window("stepper", &text);
    start(&mut h);
    to(&mut h, &clock, 0.08);
    assert_eq!(h.state().live_shaft("M1").unwrap().text, "0.0°");
    h.state_mut()
        .set_live_value("US1", "distance", 120.0)
        .unwrap();
    to(&mut h, &clock, 0.4);
    // One full step.
    let angle = h.state().live_shaft("M1").unwrap().degrees;
    assert!((angle - 1.8).abs() < 0.05, "{angle}");
    assert_eq!(control(&h, "distance"), 120.0);
}

/// A character display shows the dots its controller holds; its contrast follows VO, and
/// its backlight is a light of its own.
#[test]
fn a_character_display_shows_its_dots() {
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
         [[part]]\nname = \"LCD1\"\ncomponent = \"lcd_16x2\"\nat = [0, 0]\n",
    );
    let nets = [
        "0", "vcc", "vo", "rs", "0", "e", "0", "0", "vcc", "vcc", "0", "0", "rs", "0", "vcc", "0",
    ];
    for (k, net) in nets.iter().enumerate() {
        text += &label(net, k as i32, 0);
    }
    // 0CH with RS low, the display on, at 20 ms; then RS and D6 high: 4CH, an L, at 30 ms.
    text += &elements(&[
        ("V1", "V", "5", "vcc", "0"),
        ("V2", "V", "PULSE(0 3 0.3 1m 1m 10 20)", "vo", "0"),
        (
            "V3",
            "V",
            "PWL(0 0 20m 0 20.001m 5 20.011m 5 20.012m 0 30m 0 30.001m 5 30.011m 5 30.012m 0)",
            "e",
            "0",
        ),
        ("V4", "V", "PWL(0 0 25m 0 25.001m 5)", "rs", "0"),
    ]);
    let (mut h, clock) = window("display", &text);
    assert!(h.state().live_display("LCD1").is_none(), "before Play");
    start(&mut h);
    to(&mut h, &clock, 0.2);
    let screen = h.state().live_display("LCD1").unwrap();
    let screen = screen.characters().unwrap().clone();
    assert_eq!(
        (screen.columns, screen.rows, screen.cells.len()),
        (16, 2, 32)
    );
    assert_eq!(screen.contrast, 1.0);
    // An L of the sheet's Table 4: a column at the left, and the seventh row.
    assert_eq!(screen.cells[0], [16, 16, 16, 16, 16, 16, 31, 0]);
    assert!(screen.cells[1..].iter().all(|cell| *cell == [0; 8]));
    let (glass, _) = h.state().live_light("LCD1", "glass").unwrap();
    assert!(glass > 0.8, "{glass}");
    // 2 V between VDD and VO: nothing is seen.
    to(&mut h, &clock, 0.5);
    let screen = h.state().live_display("LCD1").unwrap();
    assert_eq!(screen.characters().unwrap().contrast, 0.0);
}

/// Lights of any colour show what their chip told, in a live run.
#[test]
fn lights_show_their_colours_in_a_live_run() {
    // 24 bits of 1.25 µs that are all 1 make white.
    let mut points = String::from("0 0");
    for bit in 0..24 {
        let at = 10_000.0 + 1.25 * f64::from(bit);
        let edges = [(0.0, 0), (0.01, 5), (0.8, 5), (0.81, 0)];
        for (after, volts) in edges {
            points += &format!(" {:.2}u {volts}", at + after);
        }
    }
    let data = format!("PWL({points})");
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
         [[part]]\nname = \"LED1\"\ncomponent = \"ws2812\"\nat = [0, 0]\n",
    );
    for (net, x, y) in [("vdd", 0, 0), ("din", 0, 1), ("0", 0, 2)] {
        text += &label(net, x, y);
    }
    text += &elements(&[("V1", "V", "5", "vdd", "0"), ("V2", "V", &data, "din", "0")]);
    let (mut h, clock) = window("lights", &text);
    assert!(h.state().live_display("LED1").is_none(), "before Play");
    start(&mut h);
    to(&mut h, &clock, 0.1);
    let lights = h.state().live_display("LED1").unwrap().lights().unwrap();
    assert_eq!(lights, [[255; 3]]);
}

/// An OLED shows the dots that came on its bus, in a live run.
#[test]
fn an_oled_shows_its_dots_in_a_live_run() {
    // I2C at 100 kHz from 10 ms on: the pump, on, and a byte of data, each in its transfer.
    let (mut scl, mut sda) = (String::from("0 3.3"), String::from("0 3.3"));
    let mut now = 10_000.0;
    let set = |line: &mut String, time: f64, high: bool| {
        let from = line.rsplit(' ').next().unwrap().to_string();
        let volts = if high { "3.3" } else { "0" };
        *line += &format!(" {time:.2}u {from} {:.2}u {volts}", time + 0.1);
    };
    for bytes in [&[0x78u16, 0x00, 0x8D, 0x14, 0xAF][..], &[0x78, 0x40, 0x05]] {
        set(&mut sda, now, false);
        set(&mut scl, now + 2.0, false);
        now += 4.0;
        for byte in bytes {
            // The ninth bit, high, is the display's to acknowledge.
            for bit in (0..9).rev() {
                set(&mut sda, now, (byte << 1 | 1) >> bit & 1 == 1);
                set(&mut scl, now + 3.0, true);
                set(&mut scl, now + 7.0, false);
                now += 10.0;
            }
        }
        set(&mut sda, now, false);
        set(&mut scl, now + 3.0, true);
        set(&mut sda, now + 6.0, true);
        now += 20.0;
    }
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
         [[part]]\nname = \"OLED1\"\ncomponent = \"oled_128x64\"\nat = [0, 0]\n",
    );
    for (k, net) in ["0", "vcc", "scl", "sda"].iter().enumerate() {
        text += &label(net, 0, k as i32);
    }
    let (scl, sda) = (format!("PWL({scl})"), format!("PWL({sda})"));
    text += &elements(&[
        ("V1", "V", "5", "vcc", "0"),
        ("V2", "V", &scl, "c", "0"),
        ("V3", "V", &sda, "d", "0"),
        ("R1", "R", "1k", "c", "scl"),
        ("R2", "R", "1k", "d", "sda"),
    ]);
    let (mut h, clock) = window("oled", &text);
    start(&mut h);
    to(&mut h, &clock, 0.1);
    let shown = h.state().live_display("OLED1").unwrap().dots().unwrap();
    let all = (0..64).flat_map(|y| (0..128).map(move |x| (x, y)));
    let lit: Vec<_> = all.filter(|&(x, y)| shown.is_lit(x, y)).collect();
    // As after the reset, column 0 is at the right and row 0 at the bottom.
    assert_eq!(lit, [(127, 61), (127, 63)]);
}

/// What is drawn now, meshes and texts, however deep in the shapes.
fn drawn(h: &Harness<'_, SimfApp>) -> (Vec<[u8; 3]>, Vec<String>) {
    use eframe::egui::Shape;
    fn walk(shape: &Shape, colors: &mut Vec<[u8; 3]>, texts: &mut Vec<String>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, colors, texts)),
            Shape::Mesh(mesh) => colors.extend(mesh.vertices.iter().map(|v| {
                let [r, g, b, _] = v.color.to_array();
                [r, g, b]
            })),
            Shape::Text(text) => texts.push(text.galley.text().to_string()),
            _ => {}
        }
    }
    let (mut colors, mut texts) = (Vec::new(), Vec::new());
    for shape in &h.output().shapes {
        walk(&shape.shape, &mut colors, &mut texts);
    }
    (colors, texts)
}

/// The lights of a chip that has only one colour are drawn in the one the part is given.
#[test]
fn a_matrix_shows_its_lights_in_its_colour() {
    // The display test (0F01), which lights all 64 at their strongest whatever the rest is.
    let (mut din, mut clk) = (String::from("PWL(0 0"), String::from("PWL(0 0"));
    for bit in 0..16 {
        let at = 10_000.0 + 10.0 * f64::from(bit);
        let high = 5 * (0x0F01u16 >> (15 - bit) & 1);
        din += &format!(" {:.1}u {high} {:.1}u {high}", at + 0.1, at + 9.9);
        clk += &format!(
            " {:.1}u 0 {:.1}u 5 {:.1}u 5 {:.1}u 0",
            at + 3.0,
            at + 3.1,
            at + 7.0,
            at + 7.1
        );
    }
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
         [[part]]\nname = \"LED1\"\ncomponent = \"max7219_matrix\"\nat = [0, 0]\n\
         parameters = { color = \"blue\" }\n",
    );
    for (k, net) in ["vcc", "0", "din", "cs", "clk"].iter().enumerate() {
        text += &label(net, 0, k as i32);
    }
    text += &elements(&[
        ("V1", "V", "5", "vcc", "0"),
        ("V2", "V", &(din + ")"), "din", "0"),
        ("V3", "V", &(clk + ")"), "clk", "0"),
        ("V4", "V", "PULSE(0 5 10.2m 1u 1u 1)", "cs", "0"),
    ]);
    let (mut h, clock) = window("matrix", &text);
    // Its file's blue.
    let blue = [0x3f, 0x7b, 0xff];
    let lit = |h: &Harness<'_, SimfApp>| drawn(h).0.iter().filter(|c| **c == blue).count();
    start(&mut h);
    to(&mut h, &clock, 5e-3);
    assert_eq!(lit(&h), 0);
    to(&mut h, &clock, 0.1);
    let lights = h.state().live_display("LED1").unwrap().lights().unwrap();
    assert_eq!(lights, [[255; 3]; 64]);
    assert_eq!(lit(&h), 64 * 4, "four corners for each light");
}

/// An RGB LED is one light, in the mix of what its three diodes shine.
#[test]
fn an_rgb_led_mixes_its_colours() {
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
         [[part]]\nname = \"LED1\"\ncomponent = \"rgb_led\"\nat = [0, 0]\n",
    );
    for (net, x, y) in [("r", 0, 0), ("g", 0, 1), ("b", 0, 2), ("0", 7, 1)] {
        text += &label(net, x, y);
    }
    // Of the 20 mA of a full light: red a half, green a fifth, blue none.
    text += &elements(&[
        ("I1", "I", "10m", "0", "r"),
        ("I2", "I", "4m", "0", "g"),
        ("R1", "R", "1k", "b", "0"),
    ]);
    let (mut h, clock) = window("rgb", &text);
    start(&mut h);
    to(&mut h, &clock, 50e-3);
    let (brightness, color) = h.state().live_light("LED1", "light").unwrap();
    assert!((brightness - 0.7).abs() < 0.01, "{brightness}");
    // Two fifths as much green as red, as a picture says it: 0.4^(1/2.2).
    assert_eq!(color, [255, 168, 0]);
}

/// A buzzer's frequency is written while it sounds, and not when it is silent.
#[test]
fn a_buzzer_says_what_it_sounds() {
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
         [[part]]\nname = \"BZ1\"\ncomponent = \"buzzer_passive\"\nat = [0, 0]\n\
         [[part]]\nname = \"BZ2\"\ncomponent = \"buzzer_active\"\nat = [8, 0]\n",
    );
    for (net, x, y) in [("tone", 0, 0), ("0", 0, 4), ("dc", 8, 0), ("0", 8, 4)] {
        text += &label(net, x, y);
    }
    // 440 Hz for 0.1 s, then nothing; and 5 V from 60 ms on.
    text += &elements(&[
        ("V1", "V", "PULSE(0 3 0 1u 1u 1m 2.2727m 44)", "tone", "0"),
        ("V2", "V", "PULSE(0 5 60m 1u 1u 1)", "dc", "0"),
    ]);
    let (mut h, clock) = window("buzzers", &text);
    let says = |h: &Harness<'_, SimfApp>| -> Vec<String> {
        let texts = drawn(h).1.into_iter();
        texts
            .filter(|t| t.ends_with(" Hz") || t.ends_with(" kHz"))
            .collect()
    };
    assert_eq!(h.state().live_sound("BZ1"), None, "before Play");
    start(&mut h);
    to(&mut h, &clock, 50e-3);
    let tone = h.state().live_sound("BZ1").unwrap();
    assert!((tone - 440.0).abs() < 0.5, "{tone}");
    assert_eq!(h.state().live_sound("BZ2"), Some(0.0));
    assert_eq!(says(&h), ["440 Hz"]);
    to(&mut h, &clock, 0.2);
    assert_eq!(h.state().live_sound("BZ1"), Some(0.0));
    assert_eq!(says(&h), ["2.40 kHz"]);
}

/// A joystick's stick follows the pointer on its pad, no farther than the edge, and springs back
/// when it is let go; with Shift it stays. On a turned or mirrored part, its own right and up go with it.
#[test]
fn a_joystick_is_pushed_like_a_stick() {
    // The pad of its file, and how far the cap goes: all but the cap of the radius of 2.5.
    let (middle, travel) = ([6.6, 2.2], 2.5 * 0.6);
    for (rotation, mirror) in [(0, false), (90, false), (0, true)] {
        let turned = rotation == 90;
        // Where a point of the symbol is on the sheet.
        let place = |[x, y]: [f32; 2]| match (turned, mirror) {
            (true, _) => [-y, x],
            (_, true) => [-x, y],
            _ => [x, y],
        };
        let mut text = format!(
            "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
             [[part]]\nname = \"JOY1\"\ncomponent = \"joystick\"\nat = [0, 0]\nrotation = {rotation}\nmirror = {mirror}\n"
        );
        for (k, net) in ["0", "vcc", "x", "y"].iter().enumerate() {
            let k = k as i32;
            let (x, y) = if turned { (-k, 0) } else { (0, k) };
            text += &label(net, x, y);
        }
        text += &elements(&[("V1", "V", "5", "vcc", "0")]);
        let (mut h, clock) = window(&format!("joystick-{rotation}-{mirror}"), &text);
        start(&mut h);
        to(&mut h, &clock, 1e-3);
        // `right` and `up` on the symbol, in parts of the way.
        let at = |h: &Harness<'_, SimfApp>, right: f32, up: f32| {
            let [x, y] = [middle[0] + right * travel, middle[1] - up * travel];
            screen(h, place([x, y]))
        };
        let pushed = |h: &Harness<'_, SimfApp>| [control(h, "x"), control(h, "y")];
        let near = |found: [f64; 2], wanted: [f64; 2]| {
            let close = found.iter().zip(wanted).all(|(f, w)| (f - w).abs() < 0.02);
            assert!(close, "{rotation} {mirror}: {found:?}, not {wanted:?}");
        };
        let pos = at(&h, 0.5, 0.0);
        button(&mut h, pos, true);
        near(pushed(&h), [0.5, 0.0]);
        let pos = at(&h, 0.0, -0.4);
        h.hover_at(pos);
        h.step();
        near(pushed(&h), [0.0, -0.4]);
        // Past the edge, off the part: it stays at the edge, in the pointer's direction.
        let pos = at(&h, 6.0, 8.0);
        h.hover_at(pos);
        h.step();
        near(pushed(&h), [0.6, 0.8]);
        button(&mut h, pos, false);
        assert_eq!(pushed(&h), [0.0, 0.0], "let go");
        let pos = at(&h, -1.0, 0.0);
        button(&mut h, pos, true);
        let release = Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::SHIFT,
        };
        h.event_modifiers(release, Modifiers::SHIFT);
        h.step();
        h.step();
        near(pushed(&h), [-1.0, 0.0]);
        // The button still works, with the stick pushed.
        let pos = screen(&h, place([11.1, 2.2]));
        button(&mut h, pos, true);
        assert_eq!(control(&h, "pressed"), 1.0);
        button(&mut h, pos, false);
        assert_eq!(control(&h, "pressed"), 0.0);
        near(pushed(&h), [-1.0, 0.0]);
    }
}

/// A switch's lever swings when it is worked; a part whose setting is on is
/// drawn closed before Play too.
#[test]
fn a_switch_moves_when_it_is_worked() {
    let mut text = String::from(
        "format = 1\n[simulation]\ncommand = \".tran 0 1\"\n\
         [[part]]\nname = \"SW1\"\ncomponent = \"toggle_switch\"\nat = [0, 0]\n\
         [[part]]\nname = \"SW2\"\ncomponent = \"toggle_switch\"\nat = [8, 0]\n\
         parameters = { on = 1 }\n",
    );
    for x in [0, 8] {
        text += &label("v", x, 0);
        text += &label("0", x, 4);
    }
    text += &elements(&[("V1", "V", "5", "in", "0"), ("R1", "R", "1k", "in", "v")]);
    let (mut h, clock) = window("levers", &text);
    // How far the blade's tip is to the right of the contacts of the switch at `x`.
    let tip = |h: &Harness<'_, SimfApp>, x: f32| {
        let hinge = screen(h, [x, 2.7]);
        let unit = screen(h, [x + 1.0, 2.7]).x - hinge.x;
        let blade = h
            .output()
            .shapes
            .iter()
            .find_map(|s| lever(&s.shape, hinge));
        (blade.expect("a blade").x - hinge.x) / unit
    };
    h.step();
    assert!((tip(&h, 0.0) - 0.75).abs() < 0.01, "{}", tip(&h, 0.0));
    assert!(tip(&h, 8.0).abs() < 0.02, "{}", tip(&h, 8.0));
    start(&mut h);
    to(&mut h, &clock, 1e-3);
    h.state_mut().set_live_value("SW1", "on", 1.0).unwrap();
    for _ in 0..3 {
        h.step();
    }
    assert!(tip(&h, 0.0).abs() < 0.02, "{}", tip(&h, 0.0));
}

/// The other end of the line of two points from `hinge` upwards, in `shape`.
fn lever(shape: &eframe::egui::Shape, hinge: Pos2) -> Option<Pos2> {
    use eframe::egui::Shape;
    match shape {
        Shape::Vec(shapes) => shapes.iter().find_map(|s| lever(s, hinge)),
        Shape::Path(p) if p.points.len() == 2 && p.points[0].distance(hinge) < 0.5 => {
            Some(p.points[1]).filter(|end| end.y < hinge.y)
        }
        _ => None,
    }
}

/// A window on a copy of the start page's example `file`; none without arduino-cli, or
/// without the ESP32's core for an `esp32`, if it has a sketch.
fn example(file: &str, esp32: bool) -> Option<(Harness<'static, SimfApp>, Arc<ManualClock>)> {
    let example = EXAMPLES.iter().find(|e| e.file() == file).unwrap();
    let sketch = example.files.get(1);
    let data = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Arduino15"));
    let data = data.or_else(|| std::env::home_dir().map(|h| h.join(".arduino15")));
    let core = || data.is_some_and(|d| d.join("packages/esp32/hardware/esp32").is_dir());
    if sketch.is_some() && (Lookup::system(None).find().is_err() || esp32 && !core()) {
        assert!(
            !esp32 || std::env::var_os("SIMF_REQUIRE_ESP32").is_none(),
            "{file}: arduino-cli's esp32:esp32 core is not installed"
        );
        eprintln!("skipped {file}: arduino-cli or the board's core is not installed");
        return None;
    }
    let (h, clock) = window(&format!("shown-{file}"), example.files[0].1);
    let path = h.state().document().path().unwrap().to_path_buf();
    if let Some((name, text)) = sketch {
        let sketch = path.with_file_name(name);
        std::fs::create_dir_all(sketch.parent().unwrap()).unwrap();
        std::fs::write(sketch, text).unwrap();
    }
    Some((h, clock))
}

/// The lamps of `names` that are lit.
fn lit<'a>(h: &Harness<'_, SimfApp>, names: &[&'a str]) -> Vec<&'a str> {
    let on = |name: &&&str| h.state().live_brightness(name).unwrap() > 0.1;
    names.iter().filter(on).copied().collect()
}

/// The level meter: five equal resistors part the 5.1 V, so its lamps go on at 1, 2, 3 and 4
/// fifths of the knob's way.
#[test]
fn the_level_meter_example_lights_its_lamps_in_turn() {
    let (mut h, clock) = example("level_meter.simf", false).unwrap();
    start(&mut h);
    let mut now = 0.0;
    for (position, lamps) in [
        (0.5, 2),
        (0.0, 0),
        (0.19, 0),
        (0.21, 1),
        (0.79, 3),
        (1.0, 4),
    ] {
        h.state_mut()
            .set_live_value("POT1", "position", position)
            .unwrap();
        now += 0.1;
        to(&mut h, &clock, now);
        let all = ["LED1", "LED2", "LED3", "LED4"];
        assert_eq!(lit(&h, &all), all[..lamps], "{position}");
    }
}

/// The traffic lights: a press stops the cars after 1 s of green and 1.5 s of yellow; 1 s
/// later the walkers get green, with a beep of 1 kHz for the first 0.1 s of each half second.
#[test]
fn the_traffic_lights_example_lets_a_walker_cross() {
    let Some((mut h, clock)) = example("traffic_lights.simf", false) else {
        return;
    };
    start(&mut h);
    let lamps = |h: &Harness<'_, SimfApp>| lit(h, &["LED1", "LED2", "LED3", "LED4", "LED5"]);
    to(&mut h, &clock, 0.3);
    assert_eq!(lamps(&h), ["LED3", "LED4"], "the cars go");
    for (pressed, time) in [(1.0, 0.35), (0.0, 0.4)] {
        h.state_mut()
            .set_live_value("SW1", "pressed", pressed)
            .unwrap();
        to(&mut h, &clock, time);
    }
    to(&mut h, &clock, 1.8);
    assert_eq!(lamps(&h), ["LED2", "LED4"], "yellow");
    to(&mut h, &clock, 3.2);
    assert_eq!(lamps(&h), ["LED1", "LED4"], "red");
    assert_eq!(h.state().live_sound("BZ1"), Some(0.0));
    to(&mut h, &clock, 3.88);
    assert_eq!(lamps(&h), ["LED1", "LED5"], "walk");
    let beep = h.state().live_sound("BZ1").unwrap();
    assert!((beep - 1000.0).abs() < 20.0, "{beep}");
}

/// The weather display: what the sensor feels is on the display and in the Serial monitor. The
/// digits' dots are SimF's own, so each is known by where else it must be: `25.0` over `50.0`,
/// then `-7.5` over `77.5`.
#[test]
fn the_weather_example_shows_what_its_sensor_feels() {
    let Some((mut h, clock)) = example("weather_display.simf", false) else {
        return;
    };
    start(&mut h);
    let cell = |h: &Harness<'_, SimfApp>, k: usize| {
        let screen = h.state().live_display("LCD1").unwrap();
        screen.characters().unwrap().cells[k]
    };
    to(&mut h, &clock, 2.0);
    // The numbers are in the columns 8 to 11 of the two rows of 16.
    let digit = |h: &Harness<'_, SimfApp>, row: usize, k: usize| cell(h, 16 * row + 8 + k);
    let (two, five, zero) = (digit(&h, 0, 0), digit(&h, 0, 1), digit(&h, 0, 3));
    assert_eq!([0, 1, 3].map(|k| digit(&h, 1, k)), [five, zero, zero]);
    assert!(two != five && five != zero && two != zero);
    for (parameter, value) in [("temperature", -7.5), ("humidity", 77.5)] {
        h.state_mut()
            .set_live_value("RH1", parameter, value)
            .unwrap();
    }
    to(&mut h, &clock, 6.2);
    let seven = digit(&h, 0, 1);
    assert_eq!([0, 1, 3].map(|k| digit(&h, 1, k)), [seven, seven, five]);
    assert_eq!(digit(&h, 0, 3), five);
    assert!(seven != five && seven != zero && seven != two);
    let said = h.state().serial_output("Uno1");
    assert!(said.starts_with("25.0 C, 50.0 %"), "{said}");
    assert!(said.trim_end().ends_with("-7.5 C, 77.5 %"), "{said}");
}

/// The ring: a rainbow on all its lights, then after a press a comet of six.
#[test]
fn the_ring_example_changes_its_show() {
    let Some((mut h, clock)) = example("light_ring.simf", false) else {
        return;
    };
    start(&mut h);
    let on = |h: &Harness<'_, SimfApp>| {
        let lights = h.state().live_display("LED1").unwrap().lights().unwrap();
        lights.iter().filter(|l| **l != [0, 0, 0]).count()
    };
    // The rainbow: each light's colour is close to the next one's, all the way round.
    let mut largest = 0;
    for k in 10..=80 {
        to(&mut h, &clock, f64::from(k) / 100.0);
        let lights = h.state().live_display("LED1").unwrap().lights().unwrap();
        for (k, light) in lights.iter().enumerate() {
            let next = lights[(k + 1) % lights.len()];
            let apart = light.iter().zip(next).map(|(a, b)| a.abs_diff(b)).max();
            largest = largest.max(apart.unwrap());
        }
    }
    assert!(largest < 60, "{largest}");
    assert_eq!(on(&h), 16);
    for (pressed, time) in [(1.0, 0.9), (0.0, 1.0)] {
        h.state_mut()
            .set_live_value("ENC1", "pressed", pressed)
            .unwrap();
        to(&mut h, &clock, time);
    }
    assert_eq!(on(&h), 6);
    assert!(h.state().serial_output("Uno1").contains("Show 2"));
}

/// The lamp: the remote's keys 3 and OK make it blue and switch it off.
#[test]
fn the_remote_lamp_example_obeys_its_remote() {
    let Some((mut h, clock)) = example("remote_lamp.simf", false) else {
        return;
    };
    start(&mut h);
    let mut now = 0.2;
    to(&mut h, &clock, now);
    let mut press = |h: &mut Harness<'_, SimfApp>, key: &str| {
        for pressed in [1.0, 0.0] {
            h.state_mut().set_live_value("IR1", key, pressed).unwrap();
            now += 0.15;
            to(h, &clock, now);
        }
        h.state().live_light("LED1", "light").unwrap()
    };
    let (bright, [red, green, blue]) = press(&mut h, "k3");
    assert!(bright > 0.1, "{bright}");
    assert!(blue > 200 && red < 50 && green < 50, "{red} {green} {blue}");
    let (bright, _) = press(&mut h, "ok");
    assert!(bright < 0.01, "{bright}");
    let said = h.state().serial_output("Uno1");
    assert!(
        said.contains("On, blue, 80 %") && said.trim_end().ends_with("Off, blue, 80 %"),
        "{said}"
    );
}

/// The parking sensor: at 15 cm its red lamp and `15` on the display; under 10 cm a tone of
/// 1.5 kHz that does not stop.
#[test]
fn the_parking_example_shows_the_distance_and_beeps() {
    let Some((mut h, clock)) = example("parking_sensor.simf", false) else {
        return;
    };
    start(&mut h);
    let go = |h: &mut Harness<'_, SimfApp>, distance: f64, time: f64| {
        h.state_mut()
            .set_live_value("U1", "distance", distance)
            .unwrap();
        to(h, &clock, time);
        lit(h, &["LED1", "LED2", "LED3"])
    };
    assert_eq!(go(&mut h, 150.0, 0.6), ["LED1"]);
    assert_eq!(go(&mut h, 40.0, 1.2), ["LED2"]);
    assert_eq!(go(&mut h, 15.0, 1.8), ["LED3"]);
    // The segments a to g of each digit: 1 is b and c, and 5 all but b and e.
    let lights = h.state().live_display("DS1").unwrap().lights().unwrap();
    let segments = |digit: usize| [0, 1, 2, 3, 4, 5, 6].map(|k| lights[8 * digit + k][0] > 0);
    let (on, off) = (true, false);
    assert_eq!(segments(1), [off; 7]);
    assert_eq!(segments(2), [off, on, on, off, off, off, off]);
    assert_eq!(segments(3), [on, off, on, on, off, on, on]);
    go(&mut h, 5.0, 2.3);
    for time in [2.35, 2.42, 2.5] {
        go(&mut h, 5.0, time);
        let tone = h.state().live_sound("BZ1").unwrap();
        assert!((tone - 1500.0).abs() < 30.0, "{time}: {tone}");
    }
}

/// The spirit level: at rest its bubble, 2 by 2 dots, is in the middle, and 0.15 g move it by
/// one.
#[test]
fn the_spirit_level_example_moves_its_bubble() {
    let Some((mut h, clock)) = example("bubble_level.simf", true) else {
        return;
    };
    start(&mut h);
    let bubble = |h: &Harness<'_, SimfApp>| -> Vec<(usize, usize)> {
        let lights = h.state().live_display("LED1").unwrap().lights().unwrap();
        (0..64)
            .filter(|&k| lights[k][0] > 0)
            .map(|k| (k % 8, k / 8))
            .filter(|&(x, y)| !([0, 7].contains(&x) && [0, 7].contains(&y)))
            .collect()
    };
    to(&mut h, &clock, 0.8);
    assert_eq!(bubble(&h), [(3, 3), (4, 3), (3, 4), (4, 4)]);
    for (axis, g) in [("accel_x", 0.3), ("accel_y", -0.15)] {
        h.state_mut().set_live_value("U1", axis, g).unwrap();
    }
    to(&mut h, &clock, 1.0);
    assert_eq!(bubble(&h), [(5, 4), (6, 4), (5, 5), (6, 5)]);
}
