//! The window's main views, for the tests that look at all of them: each opened headless
//! on a circuit of its own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::run::{ManualClock, State};
use simf_gui::{Drawer, SimfApp};
use simf_schematic::Document;

/// The names of the views [`open`] knows.
pub const VIEWS: [&str; 17] = [
    "start",
    "sheet",
    "selected",
    "placing",
    "messages",
    "symbols",
    "board",
    "live-generator",
    "live-scope",
    "live-netlist",
    "network",
    "graphs",
    "graphs-ac",
    "steps",
    "code",
    "question",
    "analysis",
];

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// An empty folder of its own for the view `name` of this test.
fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "views-{}-{name}-{:?}",
        env!("CARGO_CRATE_NAME"),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A supply, a resistor, a lit LED, a meter, a probe, a scope, a generator, a button and
/// a knob.
const BENCH: &str = r#"format = 1
title = "A bench"

[[part]]
name = "V1"
element = "V"
at = [0, 0]
value = "5"

[[part]]
name = "R1"
element = "R"
at = [4, 0]
rotation = 270
value = "220"

[[part]]
name = "XLED1"
component = "led"
at = [10, 0]

[[part]]
name = "XVM1"
component = "dc_voltmeter"
at = [14, 0]

[[part]]
name = "XGEN1"
component = "signal_generator"
at = [0, 8]

[[part]]
name = "XSW1"
component = "push_button"
at = [18, 8]

[[part]]
name = "XPOT1"
component = "potentiometer"
at = [24, 8]
parameters = { position = "0.5", r = "10k" }

[[part]]
name = "XSC1"
component = "oscilloscope"
at = [26, -4]

[[wire]]
from = [0, 0]
to = [4, 0]

[[wire]]
from = [8, 0]
to = [14, 0]

[[wire]]
from = [14, 0]
to = [14, 2]

[[ground]]
at = [22, 2]

[[label]]
name = "led"
at = [10, 0]

[[label]]
name = "led"
at = [26, -3]

[[label]]
name = "sine"
at = [26, -2]

[[label]]
name = "sine"
at = [11, 9]

[[label]]
name = "led"
at = [18, 8]

[[label]]
name = "led"
at = [24, 8]

[[ground]]
at = [0, 4]

[[ground]]
at = [10, 4]

[[ground]]
at = [11, 12]

[[ground]]
at = [18, 12]

[[ground]]
at = [24, 12]
"#;

fn window(app: SimfApp) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1280.0, 860.0))
        .with_max_steps(40)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

/// Each view fits its circuit in the sheet.
fn sheet(name: &str, text: &str) -> SimfApp {
    let path = folder(name).join("sheet.simf");
    std::fs::write(&path, text).unwrap();
    SimfApp::new(Document::open(&path).unwrap(), Vec::new())
}

fn example(name: &str) -> SimfApp {
    let path = repository().join("examples/schematics").join(name);
    SimfApp::new(Document::open(path).unwrap(), Vec::new())
}

/// Draws frames until `ok` holds.
fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(start.elapsed() < Duration::from_secs(60), "never: {what}");
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// The bench played to 20 ms and paused there.
fn played(name: &str, circuit: &str) -> Harness<'static, SimfApp> {
    let clock = Arc::new(ManualClock::new());
    let mut app = sheet(name, circuit);
    app.set_live_clock(clock.clone());
    let mut h = window(app);
    h.state_mut().play();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    clock.set(0.02);
    until(&mut h, "20 ms", |app| {
        app.live_status().is_some_and(|s| s.time >= 0.02)
    });
    h.state_mut().pause_or_resume();
    until(&mut h, "the pause", |app| {
        app.live_status().is_some_and(|s| s.state == State::Paused)
    });
    h
}

fn settle(h: &mut Harness<'_, SimfApp>) {
    for _ in 0..12 {
        h.step();
    }
}

/// The view `name` of [`VIEWS`].
pub fn open(name: &str) -> Harness<'static, SimfApp> {
    let mut h = match name {
        "start" => {
            let mut app = SimfApp::new(Document::default(), Vec::new());
            app.show_start_page();
            window(app)
        }
        "sheet" => window(sheet(name, BENCH)),
        "selected" => {
            let mut app = sheet(name, BENCH);
            let id = app.document().schematic().part_named("R1").unwrap().id;
            app.document_mut().select([id]);
            window(app)
        }
        "placing" => {
            let mut h = window(sheet(name, BENCH));
            h.get_by_label("Capacitor").click();
            h.run();
            let over = h.state().canvas_rect().unwrap().center();
            h.hover_at(over);
            h
        }
        "messages" => {
            // A part SimF does not have, and a wire that stops short.
            let text = BENCH.replace("\"push_button\"", "\"no_such_part\"");
            let text = text.replace("to = [14, 2]", "to = [14, 1]");
            let mut h = window(sheet(name, &text));
            h.state_mut().show_drawer(Drawer::Messages);
            h
        }
        "symbols" => window(example("symbols.simf")),
        "board" => {
            let mut h = window(example("c3_devkit_blink.simf"));
            h.state_mut().show_drawer(Drawer::Serial);
            h
        }
        "network" => {
            let mut h = window(example("c3_web.simf"));
            h.state_mut().show_drawer(Drawer::Network);
            h
        }
        "live-generator" => {
            let mut h = played(name, BENCH);
            h.state_mut().show_drawer(Drawer::Instruments);
            h
        }
        "live-scope" => {
            // A source in the generator's place: the scope's panel is then the first.
            let source = "element = \"V\"\nvalue = \"SIN(0 1 1k)\"\nat = [11, 9]";
            let generator = "component = \"signal_generator\"\nat = [0, 8]";
            let circuit = BENCH.replace(generator, source).replace("XGEN1", "V2");
            let circuit = circuit.replace("at = [11, 12]", "at = [11, 13]");
            let mut h = played(name, &circuit);
            h.state_mut().show_drawer(Drawer::Instruments);
            h
        }
        "live-netlist" => {
            let mut h = played(name, BENCH);
            h.state_mut().show_drawer(Drawer::Netlist);
            h
        }
        "graphs" | "graphs-ac" | "steps" => {
            let command = match name {
                "graphs-ac" => ".ac dec 20 10 1Meg",
                _ => ".tran 0 5m",
            };
            let (r, directives) = if name == "steps" {
                ("{r}", "\".step param r list 1k 2k 5k\"")
            } else {
                ("1k", "")
            };
            let text = format!(
                "format = 1\n[simulation]\ncommand = \"{command}\"\ndirectives = [{directives}]\n\
                 [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [0, 0]\n\
                 value = \"SIN(0 1 1k) AC 1\"\n\
                 [[part]]\nname = \"R1\"\nelement = \"R\"\nat = [4, 0]\nrotation = 270\n\
                 value = \"{r}\"\n\
                 [[part]]\nname = \"C1\"\nelement = \"C\"\nat = [8, 0]\nvalue = \"100n\"\n\
                 [[wire]]\nfrom = [0, 0]\nto = [4, 0]\n\
                 [[label]]\nname = \"in\"\nat = [0, 0]\n\
                 [[label]]\nname = \"out\"\nat = [8, 0]\n\
                 [[ground]]\nat = [0, 4]\n[[ground]]\nat = [8, 4]\n"
            );
            let mut h = window(sheet(name, &text));
            h.state_mut().run();
            h.state_mut().wait_for_run();
            h.run();
            assert!(
                h.state().problems().is_empty(),
                "{name}: {:?}",
                h.state().problems()
            );
            for net in ["V(in)", "V(out)"] {
                h.state_mut().waves_mut().unwrap().add(net).unwrap();
            }
            h.state_mut().show_drawer(Drawer::Graphs);
            h
        }
        "code" => {
            let dir = folder(name);
            std::fs::write(
                dir.join("blink.ino"),
                "#include <Arduino.h>\n// Blinks.\nconst uint8_t LED = 9;\n\nvoid setup() {\n  \
                 pinMode(LED, OUTPUT);\n  Serial.println(\"on\");\n}\n\nvoid loop() {\n  \
                 digitalWrite(LED, HIGH);\n}\n",
            )
            .unwrap();
            std::fs::write(
                dir.join("sheet.simf"),
                "format = 1\n[[part]]\nname = \"Uno1\"\ncomponent = \"arduino_uno\"\n\
                 at = [0, 0]\nparameters = { firmware = \"blink.ino\" }\n",
            )
            .unwrap();
            let document = Document::open(dir.join("sheet.simf")).unwrap();
            let mut h = window(SimfApp::new(document, Vec::new()));
            h.get_by_label("Code").click();
            h.run();
            h.get_by_label("Code of blink.ino").focus();
            h.run();
            h.event(Event::Text(" ".into()));
            h.run();
            h.key_press_modifiers(Modifiers::COMMAND, Key::F);
            h.run();
            h.event(Event::Text("LED".into()));
            h
        }
        "question" => {
            let mut app = sheet(name, BENCH);
            let id = app.document().schematic().part_named("R1").unwrap().id;
            app.document_mut().select([id]);
            let mut h = window(app);
            let over = h.state().canvas_rect().unwrap().center();
            h.hover_at(over);
            h.run();
            h.key_press(Key::Delete);
            h.run();
            h.get_by_label("File").click();
            h.run();
            h.get_by_label("New").click();
            h
        }
        "analysis" => {
            let mut h = window(sheet(name, BENCH));
            h.state_mut().edit_command();
            h
        }
        other => panic!("no view `{other}`"),
    };
    settle(&mut h);
    h
}
