//! The everyday parts of a kit in the window, headless: a display's segments lit by their
//! own LEDs, a keypad's keys and labels, a slide switch, and a parameter chosen from a list.

use std::path::PathBuf;
use std::sync::Arc;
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
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "never: {what} ({:?}, {:?}, {:?})",
            h.state().live_status(),
            h.state().status(),
            h.state().problems()
        );
        std::thread::sleep(Duration::from_millis(2));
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
    let screen = h.state().live_display("LCD1").unwrap().clone();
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
    assert_eq!(h.state().live_display("LCD1").unwrap().contrast, 0.0);
}
