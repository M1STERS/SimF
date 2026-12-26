//! The pictures of the README, of the beginner's guide (`docs/src/gui.md`) and of the Code tab's page, drawn offscreen with the
//! window's own renderer (no screen capture), so that they can be made again after any
//! change to the look:
//!
//! ```text
//! cargo run -p simf-gui --example guide_shots [-- <folder> [<name>...]]
//! ```
//!
//! They go to `docs/src/images/` unless a folder is given; names (`playing`) draw only
//! those pictures. The Serial monitor's picture
//! and the boards' build a sketch: they need arduino-cli (and, for the ESP32's, its core), as the window does; the ESP32-C3's builds a
//! Cargo project: it needs cargo and the Rust target `riscv32imc-unknown-none-elf`; the
//! Code tab's needs arduino-cli and clangd.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, Vec2};
use egui_kittest::Harness;
use simf_gui::appearance::Appearance;
use simf_gui::examples::EXAMPLES;
use simf_gui::recent::RecentFiles;
use simf_gui::run::{ManualClock, State};
use simf_gui::{Drawer, Servers, SimfApp};
use simf_schematic::Document;

/// The window's size in the pictures, in pixels.
const SIZE: Vec2 = Vec2::new(1280.0, 800.0);

/// The guide's first circuit, as the guide builds it: a 5 V supply, 220 Ω and a red
/// LED, a DC voltmeter across the LED, and the scope on the supply and the LED.
const FIRST_CIRCUIT: &str = r#"format = 1

[[part]]
name = "V1"
element = "V"
at = [0, 8]
value = "5"

[[part]]
name = "R1"
element = "R"
at = [8, 8]
rotation = 90
value = "220"

[[part]]
name = "LED1"
component = "led"
at = [12, 8]

[[part]]
name = "VM1"
component = "dc_voltmeter"
at = [14, 4]

[[part]]
name = "Scope1"
component = "oscilloscope"
at = [40, 4]
mirror = true

[[wire]]
from = [0, 8]
to = [4, 8]

[[wire]]
from = [8, 8]
to = [12, 8]

[[wire]]
from = [12, 8]
to = [14, 8]

[[wire]]
from = [14, 8]
to = [14, 6]

[[wire]]
from = [22, 6]
to = [22, 10]

[[ground]]
at = [0, 12]

[[ground]]
at = [12, 12]

[[ground]]
at = [22, 10]

[[label]]
name = "supply"
at = [0, 8]

[[label]]
name = "supply"
at = [40, 5]

[[label]]
name = "led"
at = [14, 8]

[[label]]
name = "led"
at = [40, 6]
"#;

fn main() {
    let out = std::env::args().nth(1).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/src/images"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&out).expect("the pictures' folder");
    let work = std::env::temp_dir().join(format!("simf-guide-shots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("a work folder");
    let names: Vec<String> = std::env::args().skip(2).collect();
    let wanted = |name: &str| names.is_empty() || names.iter().any(|n| n == name);
    let first = work.join("first_circuit.simf");
    std::fs::write(&first, FIRST_CIRCUIT).expect("the first circuit");
    if wanted("start-page") {
        start_page(&out);
    }
    if wanted("first-circuit") {
        built(&out, &first);
    }
    if wanted("playing") {
        playing(&out, &first);
    }
    if wanted("appearance") {
        appearance(&out, &first);
    }
    if wanted("waveforms") {
        waveforms(&out, &work);
    }
    if wanted("serial-monitor") {
        serial_monitor(&out, &work.join("uno"));
    }
    if wanted("arduino-live") {
        arduino_live(&out, &work.join("live"));
    }
    if wanted("esp32c3-devkit") {
        devkit(&out, &work.join("c3"));
    }
    for (name, file) in [
        ("arduino-nano", "nano_knob.simf"),
        ("arduino-mega", "mega_uno.simf"),
        ("esp32-devkit", "esp32_knob.simf"),
    ] {
        if wanted(name) {
            board(&out, &work.join(name), name, file);
        }
    }
    if wanted("code-tab") {
        code_tab(&out, &work.join("code"));
    }
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    sized(app, SIZE)
}

fn sized(app: SimfApp, size: Vec2) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(1.0)
        .wgpu()
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run_steps(4);
    h
}

fn save(h: &mut Harness<'_, SimfApp>, path: &Path) {
    h.run_steps(4);
    let image = h.render().expect("rendered");
    image.save(path).expect("saved");
    println!("{}", path.display());
}

/// Draws frames until `ok` holds.
fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "never: {what} ({:?}, {:?})",
            h.state().live_status(),
            h.state().problems()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// Plays the schematic open in `h` on `clock` until `t`, 50 ms at a time (a run behind
/// its clock does not race to catch up).
fn play_to(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, t: f64) {
    if h.state().live_status().is_none() {
        h.state_mut().play();
    }
    until(h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    let mut now = h.state().live_status().map_or(0.0, |s| s.time);
    while now < t {
        now = (now + 0.05).min(t);
        clock.set(now);
        until(h, "the run follows its clock", |app| {
            app.live_status().is_some_and(|s| s.time >= now)
        });
    }
    h.run_steps(4);
}

/// The window as it opens with no file, before any file was opened.
fn start_page(out: &Path) {
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.use_recent_list(RecentFiles::default());
    app.show_start_page();
    let mut h = harness(app);
    save(&mut h, &out.join("start-page.png"));
}

/// The first circuit, built.
fn built(out: &Path, path: &Path) {
    let mut h = harness(SimfApp::from_path(path, Vec::new()).expect("opened"));
    save(&mut h, &out.join("first-circuit.png"));
}

/// The first circuit playing: the LED lit, the meter reading, the scope's panel open.
fn playing(out: &Path, path: &Path) {
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::from_path(path, Vec::new()).expect("opened");
    app.set_live_clock(clock.clone());
    // Taller: the sheet above, the scope's panel below.
    let mut h = sized(app, Vec2::new(SIZE.x, 1000.0));
    play_to(&mut h, &clock, 0.15);
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run_steps(2);
    // As a beginner would: AUTOSET for the scales, F to fit the sheet above the drawer.
    h.state_mut()
        .press_scope("Scope1", "autoset")
        .expect("the scope");
    h.key_press(eframe::egui::Key::F);
    play_to(&mut h, &clock, 0.2);
    save(&mut h, &out.join("playing.png"));
}

/// The first circuit in the light theme, with the Appearance panel open.
fn appearance(out: &Path, path: &Path) {
    let mut look = Appearance::default();
    look.choose("simf-light");
    let mut app = SimfApp::from_path(path, Vec::new()).expect("opened");
    app.use_appearance(look);
    app.show_appearance(true);
    let mut h = harness(app);
    h.key_press(Key::F);
    save(&mut h, &out.join("appearance.png"));
}

/// The Uno example with a sketch that prints each new code, the knob turned twice.
fn serial_monitor(out: &Path, folder: &Path) {
    let uno = EXAMPLES
        .iter()
        .find(|e| e.file() == "uno_pot_led.simf")
        .expect("the Uno example");
    let path = uno.copy_to(folder).expect("copied");
    let printing = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/simf-gui/tests/data/pot_led/pot_led.ino");
    std::fs::copy(printing, folder.join("pot_led/pot_led.ino")).expect("the sketch");
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::from_path(&path, Vec::new()).expect("opened");
    app.set_live_clock(clock.clone());
    let mut h = harness(app);
    play_to(&mut h, &clock, 0.1);
    for (position, t) in [(0.25, 0.2), (0.8, 0.3)] {
        h.state_mut()
            .set_live_value("XPOT", "position", position)
            .expect("the knob");
        play_to(&mut h, &clock, t);
    }
    h.state_mut().show_drawer(Drawer::Serial);
    save(&mut h, &out.join("serial-monitor.png"));
}

/// A series RLC's resonance in the waveform viewer, in decibels and degrees.
fn waveforms(out: &Path, folder: &Path) {
    let circuit = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/circuits/ac_rlc_bandpass/circuit.cir");
    let netlist = simf_netlist::parse_file(circuit).expect("the circuit");
    let simulation = simf_netlist::simulate(&netlist).expect("simulated");
    let plot = simf_netlist::raw_plot(&simulation, 0, "Series RLC").expect("a plot");
    let raw = folder.join("resonance.raw");
    simf_io::write_raw_file(&plot, &raw).expect("written");
    let mut h = harness(SimfApp::from_path(&raw, Vec::new()).expect("opened"));
    let viewer = h.state_mut().waves_mut().expect("the viewer");
    for name in ["V(b)", "V(a)"] {
        viewer.add(name).expect("the signal");
    }
    save(&mut h, &out.join("waveforms.png"));
}

/// The Uno example playing with the scope on the LED's pin and on the knob's.
fn arduino_live(out: &Path, folder: &Path) {
    let uno = EXAMPLES
        .iter()
        .find(|e| e.file() == "uno_pot_led.simf")
        .expect("the Uno example");
    let path = uno.copy_to(folder).expect("copied");
    let mut text = std::fs::read_to_string(&path).expect("the example");
    text.push_str(
        "\n[[part]]\nname = \"Scope1\"\ncomponent = \"oscilloscope\"\nat = [32, 2]\n\
         mirror = true\n\n[[label]]\nname = \"d9\"\nat = [32, 3]\n\n\
         [[label]]\nname = \"a0\"\nat = [32, 4]\n",
    );
    std::fs::write(&path, text).expect("written");
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::from_path(&path, Vec::new()).expect("opened");
    app.set_live_clock(clock.clone());
    let mut h = sized(app, Vec2::new(SIZE.x, 1000.0));
    play_to(&mut h, &clock, 0.1);
    h.state_mut()
        .set_live_value("XPOT", "position", 0.7)
        .expect("the knob");
    play_to(&mut h, &clock, 0.2);
    h.state_mut().show_drawer(Drawer::Instruments);
    h.run_steps(2);
    h.state_mut()
        .press_scope("Scope1", "autoset")
        .expect("the scope");
    h.key_press(Key::F);
    play_to(&mut h, &clock, 0.3);
    save(&mut h, &out.join("arduino-live.png"));
}

/// The Uno example's sketch in the Code tab, with a line begun and what clangd offers.
fn code_tab(out: &Path, folder: &Path) {
    let uno = EXAMPLES
        .iter()
        .find(|e| e.file() == "uno_pot_led.simf")
        .expect("the Uno example");
    let path = uno.copy_to(folder).expect("copied");
    let sketch = folder.join("pot_led/pot_led.ino");
    let text = std::fs::read_to_string(&sketch).expect("the sketch");
    std::fs::write(&sketch, text.trim_end()).expect("written");
    let mut app = SimfApp::from_path(&path, Vec::new()).expect("opened");
    app.set_servers(Servers::system());
    let mut h = harness(app);
    h.state_mut().show_code(true);
    h.run_steps(4);
    let typed = |h: &mut Harness<'_, SimfApp>, text: &str| {
        h.event(Event::Text(text.into()));
        h.step();
    };
    let key = |h: &mut Harness<'_, SimfApp>, modifiers, key| {
        h.key_press_modifiers(modifiers, key);
        h.step();
    };
    key(&mut h, Modifiers::COMMAND | Modifiers::CTRL, Key::End);
    typed(&mut h, "\n\nvoid report(int code) {\n  Serial");
    // Until arduino-cli said how it is compiled there is nothing to ask.
    let start = Instant::now();
    while h.state().completions().0.len() < 2 {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "clangd offers nothing"
        );
        key(&mut h, Modifiers::NONE, Key::Backspace);
        typed(&mut h, "l.p");
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(5));
            h.step();
        }
        if h.state().completions().0.len() < 2 {
            for _ in 0..2 {
                key(&mut h, Modifiers::NONE, Key::Backspace);
            }
        }
    }
    save(&mut h, &out.join("code-tab.png"));
}

/// The ESP32-C3 DevKit example playing: the LED on IO4 lit, BOOT pressed once, the
/// Serial monitor on UART0.
fn devkit(out: &Path, folder: &Path) {
    let c3 = EXAMPLES
        .iter()
        .find(|e| e.file() == "c3_devkit_blink.simf")
        .expect("the ESP32-C3 example");
    let path = c3.copy_to(folder).expect("copied");
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::from_path(&path, Vec::new()).expect("opened");
    app.set_live_clock(clock.clone());
    let mut h = harness(app);
    // cargo builds the program first: minutes the first time in a new folder.
    play_to(&mut h, &clock, 0.7);
    for pressed in [1.0, 0.0] {
        h.state_mut()
            .set_live_value("XDevKit1", "boot", pressed)
            .expect("BOOT");
        // From where the run is: it may be ahead of the clock.
        let now = h.state().live_status().map_or(0.0, |s| s.time);
        play_to(&mut h, &clock, now + 0.05);
    }
    h.state_mut().show_drawer(Drawer::Serial);
    h.key_press(eframe::egui::Key::F);
    save(&mut h, &out.join("esp32c3-devkit.png"));
}

/// The example `file`, a board running its sketch, with its Serial monitor.
fn board(out: &Path, folder: &Path, name: &str, file: &str) {
    let example = EXAMPLES
        .iter()
        .find(|e| e.file() == file)
        .expect("an example");
    let path = example.copy_to(folder).expect("copied");
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::from_path(&path, Vec::new()).expect("opened");
    app.set_live_clock(clock.clone());
    let mut h = harness(app);
    // arduino-cli builds the sketch first: a minute or two for the ESP32's first.
    play_to(&mut h, &clock, 0.75);
    h.state_mut().show_drawer(Drawer::Serial);
    h.key_press(eframe::egui::Key::F);
    save(&mut h, &out.join(format!("{name}.png")));
}
