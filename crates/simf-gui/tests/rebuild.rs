//! Rebuild on save: a firmware file that changes restarts a live run from 0 s, built
//! anew; while nothing runs, source code is built in the background and reported.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::Vec2;
use egui_kittest::Harness;
use simf_gui::SimfApp;
use simf_gui::run::{ManualClock, State};
use simf_netlist::arduino::Lookup;
use simf_schematic::Document;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A folder of its own for a test, with an Uno running `firmware` on `sheet.simf`.
fn folder(test: &str, firmware: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-rebuild-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sheet = format!(
        r#"format = 1

[simulation]
command = ".tran 0 10m"

[[part]]
name = "XUNO"
component = "arduino_uno"
at = [0, 0]
parameters = {{ firmware = "{firmware}", lfuse = "0xDF" }}

[[ground]]
at = [10, 13]
"#
    );
    std::fs::write(dir.join("sheet.simf"), sheet).unwrap();
    dir
}

fn window(dir: &Path) -> (Harness<'static, SimfApp>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
    app.set_live_clock(clock.clone());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    // The first look at the files: nothing has changed yet.
    h.state_mut().check_firmware();
    (h, clock)
}

/// Writes `bytes` to `path` as a save would, its modification time 10 s on (so that
/// the change shows whatever the file system's clock resolution).
fn save(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(10))
        .unwrap();
}

fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "never: {what} ({:?}, {:?})",
            h.state().live_status(),
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
}

fn hex(name: &str) -> Vec<u8> {
    std::fs::read(repository().join(format!("tests/sketches/{name}/{name}.hex"))).unwrap()
}

#[test]
fn a_saved_firmware_restarts_a_live_run_from_the_start() {
    let dir = folder("live", "fw.hex");
    std::fs::write(dir.join("fw.hex"), hex("echo")).unwrap();
    let (mut h, clock) = window(&dir);
    h.state_mut().run_live();
    h.step();
    until(&mut h, "running", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    clock.set(3e-3);
    until(&mut h, "3 ms", |app| {
        app.live_status().is_some_and(|s| s.time >= 3e-3)
    });

    // Nothing changed: nothing happens.
    h.state_mut().check_firmware();
    assert!(h.state().live_status().unwrap().time >= 3e-3);

    save(&dir.join("fw.hex"), &hex("button"));
    h.state_mut().check_firmware();
    let said = h.state().status().unwrap().to_string();
    assert_eq!(said, "fw.hex changed: rebuilt, run restarted");
    // A new run: from 0 s, paced from the clock's time once it runs (3 ms).
    assert!(h.state().is_live());
    assert!(h.state().live_status().unwrap().time < 3e-3);
    until(&mut h, "the new run runs", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    clock.set(6e-3);
    until(&mut h, "the new run at 3 ms", |app| {
        app.live_status().is_some_and(|s| s.time >= 3e-3)
    });

    // A file that no longer loads: the run that restarts fails, with its problem.
    save(&dir.join("fw.hex"), b"not a hex file\n");
    h.state_mut().check_firmware();
    h.state_mut().wait_for_live();
    assert!(!h.state().is_live());
    let problems = h.state().problems();
    assert!(!problems.is_empty());
    assert!(problems[0].message.contains("fw.hex"), "{problems:?}");
}

#[test]
fn a_saved_hex_while_idle_is_for_the_next_run() {
    let dir = folder("idle-hex", "fw.hex");
    std::fs::write(dir.join("fw.hex"), hex("echo")).unwrap();
    let (mut h, _clock) = window(&dir);
    save(&dir.join("fw.hex"), &hex("button"));
    h.state_mut().check_firmware();
    assert_eq!(
        h.state().status().unwrap().to_string(),
        "fw.hex changed: the next run loads it"
    );
    assert!(!h.state().is_building());
}

#[test]
fn a_saved_sketch_while_idle_is_built_in_the_background() {
    if Lookup::system(None).find().is_err() {
        if std::env::var_os("SIMF_REQUIRE_ARDUINO_CLI").is_some() {
            panic!("SIMF_REQUIRE_ARDUINO_CLI is set, but arduino-cli is not installed");
        }
        eprintln!("skipped: arduino-cli is not installed");
        return;
    }
    let dir = folder("idle-sketch", "blink/blink.ino");
    let sketch = dir.join("blink");
    std::fs::create_dir_all(&sketch).unwrap();
    let good = "void setup() { pinMode(13, OUTPUT); }\nvoid loop() { digitalWrite(13, !digitalRead(13)); delay(1); }\n";
    std::fs::write(sketch.join("blink.ino"), good).unwrap();
    let (mut h, _clock) = window(&dir);

    // A header beside it counts too.
    save(&sketch.join("pins.h"), b"#define LED 13\n");
    h.state_mut().check_firmware();
    // The header is new: seen for the first time, it is not a change.
    assert!(!h.state().is_building());
    save(&sketch.join("pins.h"), b"#define LED 12\n");
    h.state_mut().check_firmware();
    assert!(h.state().is_building());
    assert_eq!(
        h.state().status().unwrap().to_string(),
        "pins.h changed: building…"
    );
    until(&mut h, "the build ends", |app| !app.is_building());
    let said = h.state().status().unwrap().to_string();
    assert!(said.starts_with("XUNO: built, "), "{said}");
    assert!(h.state().problems().is_empty());

    save(
        &sketch.join("blink.ino"),
        b"void setup() {\n  pinMode(13, OUTPUT)\n}\nvoid loop() {}\n",
    );
    h.state_mut().check_firmware();
    until(&mut h, "the build ends", |app| !app.is_building());
    let problems = h.state().problems();
    assert!(
        problems
            .iter()
            .any(|p| p.message.contains("blink.ino:3:1: error: expected ';'")),
        "{problems:?}"
    );
    let id = h.state().document().schematic().parts[0].id;
    assert!(problems.iter().all(|p| p.items.contains(&id)));

    // Fixed and saved again: built, and the errors are gone.
    save(&sketch.join("blink.ino"), good.as_bytes());
    h.state_mut().check_firmware();
    until(&mut h, "the build ends", |app| !app.is_building());
    let said = h.state().status().unwrap().to_string();
    assert!(said.starts_with("XUNO: built, "), "{said}");
    assert!(
        h.state().problems().is_empty(),
        "{:?}",
        h.state().problems()
    );
}
