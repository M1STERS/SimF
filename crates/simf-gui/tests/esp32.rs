//! The ESP32 DevKit in the window, driven headless with `egui_kittest` and paced by a manual
//! clock: its lamps, its EN and BOOT buttons and its Serial monitor, with a sketch that
//! arduino-cli compiles. It skips, saying so, where arduino-cli or its `esp32:esp32` core
//! is not installed (unless SIMF_REQUIRE_ESP32 is set).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use simf_gui::SimfApp;
use simf_gui::run::{Clock, ManualClock, State};
use simf_netlist::arduino::Lookup;
use simf_schematic::Point;

/// Blinks nothing: the blue LED follows BOOT, and what comes in goes back in upper case.
const SKETCH: &str = r#"
void setup() { Serial.begin(115200); pinMode(2, OUTPUT); pinMode(0, INPUT_PULLUP); Serial.println("ready"); }
void loop() {
  digitalWrite(2, digitalRead(0) == LOW);
  while (Serial.available()) Serial.write(toupper(Serial.read()));
  delay(1);
}
"#;

const SHEET: &str = r#"format = 1

[simulation]
command = ".tran 0 1"

[[part]]
name = "XESP"
component = "esp32_devkit_v1"
at = [0, 0]
parameters = { firmware = "sketch/sketch.ino" }

[[ground]]
at = [0, 13]
"#;

/// Whether the core is here, by its folder in arduino-cli's data.
fn installed(test: &str) -> bool {
    let core = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Arduino15"));
    let core = core.or_else(|| std::env::home_dir().map(|h| h.join(".arduino15")));
    let ok = Lookup::system(None).find().is_ok()
        && core.is_some_and(|d| d.join("packages/esp32/hardware/esp32").is_dir());
    if !ok {
        assert!(
            std::env::var_os("SIMF_REQUIRE_ESP32").is_none(),
            "{test}: arduino-cli's esp32:esp32 core is not installed"
        );
        eprintln!("skipped {test}: arduino-cli's esp32:esp32 core is not installed");
    }
    ok
}

/// The window on `path`, its live runs paced by the clock it gives.
fn window(path: &Path) -> (Harness<'static, SimfApp>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::from_path(path, Vec::new()).unwrap();
    app.set_live_clock(clock.clone());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    (h, clock)
}

/// Draws frames (as the window does) until `ok` holds.
fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "never: {what} ({:?}, {:?})",
            h.state().live_status(),
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// Lets the clock reach `t` and the run follow it: in steps of 20 ms, as a real clock
/// moves, since a run behind its clock by more than `MAX_LEAD` (50 ms) goes on from
/// where it is and never catches up.
fn to(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, t: f64) {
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

fn start(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().play();
    h.step();
    until(h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
}

/// Where the sheet's point `p` (grid units) is on the screen.
fn screen(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1])
}

/// The primary button pressed or released at `pos`, the pointer there first.
fn press(h: &mut Harness<'_, SimfApp>, pos: Pos2, pressed: bool) {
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

#[test]
fn the_esp32_devkit_s_lamps_buttons_and_serial_monitor_work() {
    if !installed("the_esp32_devkit_s_lamps_buttons_and_serial_monitor_work") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("simf-gui-esp32-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sketch")).unwrap();
    std::fs::write(dir.join("sketch/sketch.ino"), SKETCH).unwrap();
    let path = dir.join("sheet.simf");
    std::fs::write(&path, SHEET).unwrap();
    let (mut h, clock) = window(&path);
    assert_eq!(h.state().live_lamp("XESP", "power"), None, "before Play");
    start(&mut h);
    to(&mut h, &clock, 40e-3);
    let (red, blue) = (Some([0xe8, 0x23, 0x1e]), Some([0x2f, 0x7b, 0xff]));
    assert_eq!(h.state().live_lamp("XESP", "power"), red);
    assert_eq!(h.state().live_lamp("XESP", "led"), None);
    assert_eq!(h.state().serial_lines("XESP"), ["UART0", "UART1", "UART2"]);
    assert_eq!(h.state().serial_output("XESP"), "ready\n");
    // The whole board in view, above the panes the run opened.
    h.key_press(Key::F);
    for _ in 0..5 {
        h.step();
    }
    // BOOT, pressed on the symbol: the sketch lights D2.
    let boot = screen(&h, [7.8, 15.7]);
    press(&mut h, boot, true);
    let now = clock.seconds();
    to(&mut h, &clock, now + 20e-3);
    assert_eq!(h.state().live_lamp("XESP", "led"), blue);
    press(&mut h, boot, false);
    let now = clock.seconds();
    to(&mut h, &clock, now + 20e-3);
    assert_eq!(h.state().live_lamp("XESP", "led"), None);
    // Typing goes in through RX0 and comes back (its line ending with it).
    h.state_mut().send_serial("XESP", "hi").unwrap();
    let now = clock.seconds();
    to(&mut h, &clock, now + 20e-3);
    let said = h.state().serial_output("XESP");
    assert!(said.starts_with("ready\nHI"), "{said:?}");
    // EN: the program starts again.
    let en = screen(&h, [4.2, 15.7]);
    press(&mut h, en, true);
    let now = clock.seconds();
    to(&mut h, &clock, now + 10e-3);
    press(&mut h, en, false);
    let now = clock.seconds();
    to(&mut h, &clock, now + 60e-3);
    let said = h.state().serial_output("XESP");
    assert_eq!(said.matches("ready").count(), 2, "{said:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
