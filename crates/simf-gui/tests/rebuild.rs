//! Rebuild on save: a firmware file that changes restarts a live run from 0 s, built
//! anew; while nothing runs, source code is built in the background and reported.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_gui::run::{ManualClock, State};
use simf_netlist::arduino::{Lookup, Ran, Runner, Settings};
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
    h.state_mut().play();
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

/// A DevKit on `sheet.simf` whose firmware is the member `fw` of a workspace of its own
/// beside it, for this machine (no crates to download), its lock out of date: the build
/// writes it again.
fn member(test: &str) -> PathBuf {
    let dir = folder(test, "unused.hex");
    let text = std::fs::read_to_string(dir.join("sheet.simf"))
        .unwrap()
        .replace("\"arduino_uno\"", "\"esp32c3_devkit\"")
        .replace("\"unused.hex\", lfuse = \"0xDF\"", "\"ws/fw\"");
    std::fs::write(dir.join("sheet.simf"), text).unwrap();
    std::fs::create_dir_all(dir.join("ws/fw/src")).unwrap();
    for (file, text) in [
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"fw\"]\nresolver = \"2\"\n",
        ),
        (
            "Cargo.lock",
            "version = 4\n\n[[package]]\nname = \"simf-member\"\nversion = \"0.1.0\"\n",
        ),
        (
            "fw/Cargo.toml",
            "[package]\nname = \"simf-member\"\nversion = \"0.2.0\"\nedition = \"2021\"\n",
        ),
        ("fw/src/main.rs", "fn main() {}\n"),
    ] {
        std::fs::write(dir.join("ws").join(file), text).unwrap();
    }
    dir
}

#[test]
fn a_build_that_writes_the_workspaces_lock_does_not_start_another() {
    let dir = member("lock");
    let (mut h, _) = window(&dir);
    save(&dir.join("ws/fw/src/main.rs"), b"fn main() { }\n");
    h.state_mut().check_firmware();
    assert!(h.state().is_building(), "{:?}", h.state().status());
    until(&mut h, "the build ends", |app| {
        let status = app.status().unwrap_or_default().to_string();
        assert!(!status.contains("Cargo.lock"), "{status}");
        !app.is_building()
    });
    let lock = std::fs::read_to_string(dir.join("ws/Cargo.lock")).unwrap();
    assert!(
        lock.contains("0.2.0"),
        "{lock} {:?} {:?}",
        h.state().status(),
        h.state().problems()
    );
    for _ in 0..3 {
        h.state_mut().check_firmware();
        assert!(!h.state().is_building(), "one save, one build");
    }
    // A lock saved by the user (`cargo update`) is a change.
    save(&dir.join("ws/Cargo.lock"), lock.as_bytes());
    h.state_mut().check_firmware();
    assert!(h.state().is_building());
    assert!(
        h.state()
            .status()
            .unwrap()
            .starts_with("Cargo.lock changed"),
        "{:?}",
        h.state().status()
    );
    until(&mut h, "the build ends", |app| !app.is_building());
}

#[test]
fn a_lock_written_while_a_run_builds_starts_nothing() {
    for live in [true, false] {
        let dir = member(if live { "lock-play" } else { "lock-run" });
        let (mut h, _) = window(&dir);
        let touch = |later: u64| {
            let lock = std::fs::File::options()
                .write(true)
                .open(dir.join("ws/Cargo.lock"))
                .unwrap();
            lock.set_modified(SystemTime::now() + Duration::from_secs(10 * later))
                .unwrap();
        };
        let app = h.state_mut();
        let start = |app: &mut SimfApp| if live { app.play() } else { app.run() };
        // Twice: the first look knows that a build started, the next that it goes on.
        start(app);
        let said = app.status().unwrap_or_default().to_string();
        for later in 1..3 {
            touch(later);
            app.check_firmware();
            assert!(app.is_live() == live && app.is_running() != live, "{live}");
            assert_eq!(app.status().unwrap_or_default(), said, "{live}");
        }
        app.wait_for_live();
        app.wait_for_run();
        app.check_firmware();
        assert!(!app.is_building(), "{live}: {:?}", app.status());
        // A run that was over before any look.
        start(app);
        touch(4);
        app.wait_for_live();
        app.wait_for_run();
        app.check_firmware();
        assert!(!app.is_building(), "{live}: {:?}", app.status());
    }
}

#[test]
fn a_first_build_is_told_from_the_projects_own_target_folder() {
    let dir = member("first");
    let (mut h, _) = window(&dir);
    let said = |h: &mut Harness<'_, SimfApp>| {
        h.state_mut().play();
        let said = h.state().status().unwrap().to_string();
        assert!(said.starts_with("Building XUNO's firmware"), "{said}");
        until(h, "the run ends", |app| !app.is_live());
        said.contains("first build")
    };
    assert!(said(&mut h), "never built");
    // Built: the folder is at the workspace's root.
    assert!(dir.join("ws/target").is_dir() && !dir.join("ws/fw/target").exists());
    assert!(!said(&mut h), "built");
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

/// An arduino-cli that waits to be let go on: at 1, with the sketch's libraries found and
/// one of the two compiled; at 2 it fails.
#[derive(Debug, Default)]
struct Slow(AtomicU8);

impl Runner for Slow {
    fn run(&self, _: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        let wait = |at| {
            while self.0.load(Ordering::Relaxed) < at {
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let at = args.iter().position(|a| a == "--build-path").unwrap();
        let build = Path::new(&args[at + 1]);
        wait(1);
        for file in [
            "sketch/blink.ino.cpp.o",
            "libraries/A/a.cpp.d",
            "libraries/A/b.cpp.d",
            "libraries/A/a.cpp.o",
        ] {
            let file = build.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        wait(2);
        Err(std::io::Error::other("let go"))
    }
}

#[test]
fn a_build_shows_how_far_it_is() {
    let dir = folder("progress", "blink/blink.ino");
    std::fs::create_dir_all(dir.join("blink")).unwrap();
    let sketch = dir.join("blink/blink.ino");
    std::fs::write(&sketch, "void setup() {}\nvoid loop() {}\n").unwrap();
    std::fs::write(dir.join("arduino-cli.exe"), "").unwrap();
    let (mut h, _clock) = window(&dir);
    let runner = Arc::new(Slow::default());
    h.state_mut().set_arduino(Settings {
        cli: Some(dir.join("arduino-cli.exe")),
        cache: Some(dir.join("cache")),
        runner: Some(runner.clone()),
        ..Settings::default()
    });
    let shown = |h: &mut Harness<'_, SimfApp>, text: &str| {
        let start = Instant::now();
        while h.query_by_label(text).is_none() {
            assert!(start.elapsed() < Duration::from_secs(30), "never: {text}");
            std::thread::sleep(Duration::from_millis(5));
            h.step();
        }
    };
    // A live run: its toolbar's bar. The sketch's 55 s of 106 are over, and half of the
    // libraries' 23.
    h.state_mut().play();
    h.step();
    assert!(h.query_by_label_contains("%").is_none());
    runner.0.store(1, Ordering::Relaxed);
    shown(&mut h, "Building blink… 62 %");
    runner.0.store(2, Ordering::Relaxed);
    until(&mut h, "the run ends", |app| !app.is_live());
    assert!(h.query_by_label_contains("62 %").is_none());

    // A build in the background: the status line.
    std::fs::remove_dir_all(dir.join("cache")).unwrap();
    runner.0.store(1, Ordering::Relaxed);
    save(&sketch, b"void setup() {}\nvoid loop() { }\n");
    h.state_mut().check_firmware();
    assert_eq!(h.state().status(), Some("blink.ino changed: building…"));
    until(&mut h, "it says how far it is", |app| {
        app.status() == Some("blink.ino changed: building… 62 %")
    });
    runner.0.store(2, Ordering::Relaxed);
    until(&mut h, "the build ends", |app| !app.is_building());
    assert!(h.state().status().unwrap().starts_with("Error: "));

    // A run of another analysis than the live one: its own bar.
    std::fs::remove_dir_all(dir.join("cache")).unwrap();
    runner.0.store(1, Ordering::Relaxed);
    h.state_mut().run();
    let start = Instant::now();
    while h
        .query_by_label_contains("Building blink… 62 %, ")
        .is_none()
    {
        assert!(start.elapsed() < Duration::from_secs(30), "never");
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    runner.0.store(2, Ordering::Relaxed);
    h.state_mut().wait_for_run();
    std::fs::remove_dir_all(&dir).unwrap();
}
