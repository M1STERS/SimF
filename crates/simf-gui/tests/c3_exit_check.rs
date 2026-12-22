//! Phase 10's check in the window: the start page's ESP32-C3 example, run as a user
//! would run it (10g plan, Q6). A copy of "ESP32-C3 DevKit: blink, button and Serial"
//! is written into a folder of its own (the folder dialog left out) and opened; Play
//! builds its Cargo project there with cargo (its own target folder, as a user's copy
//! has) and starts the live run, paced by a manual clock. Then, with tolerances fixed
//! before the first run:
//!
//! | What | Expected | Tolerance |
//! | --- | --- | --- |
//! | the LED's glow (its last 20 ms) at 0.25 s and 1.2 s | dark | under 2 % of I_on |
//! | the glow at 0.75 s | I_on: the exported netlist's mean I(R1) over 0.73–0.75 s | 2 % of I_on |
//! | IO4 from an Alt+click on its wire, over 2.6 s | rises 1 s apart, high 0.5 s each time | +0 … +100 µs |
//! | UART0's tab | `Hello from the ESP32-C3`, then `blink n` at each change | exact |
//! | BOOT clicked on the board | `button` | exact |
//! | RST clicked | the program starts again: the greeting and `blink 1` once more | exact |
//! | Messages | the grouped line of registers SimF does not model, and the instruction bus's byte read | nothing else |
//! | the exported netlist run as `simf run` runs it (`.tran 0 2`) | UART0's text so far; IO4's changes | exact; within 1 µs |
//!
//! The test skips, saying so, when the Rust target is not installed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use simf_gui::SimfApp;
use simf_gui::examples::EXAMPLES;
use simf_gui::run::{Clock, ManualClock, State};
use simf_schematic::{Document, Point};

/// The LED's current at which it counts as fully lit (`led.toml`'s `irated`).
const IRATED: f64 = 20e-3;
/// The example's name on the start page.
const EXAMPLE: &str = "ESP32-C3 DevKit: blink, button and Serial";

/// Draws frames until `ok` holds (a first build may take minutes).
fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(600),
            "never: {what} ({:?}, {:?})",
            h.state().live_status(),
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// Lets the clock reach `t` in steps of 20 ms, the run following it.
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

/// A board button at `pos` clicked and held for 20 ms of the run.
fn click(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, pos: Pos2) {
    press(h, pos, true);
    let pressed = h.state().live_status().unwrap().time;
    to(h, clock, pressed + 20e-3);
    press(h, pos, false);
}

/// Where `v` crosses `level` going up (`rising`) or down, by linear interpolation.
fn crossings(t: &[f64], v: &[f64], level: f64, rising: bool) -> Vec<f64> {
    (1..t.len())
        .filter(|&k| {
            if rising {
                v[k - 1] < level && v[k] >= level
            } else {
                v[k - 1] >= level && v[k] < level
            }
        })
        .map(|k| t[k - 1] + (level - v[k - 1]) / (v[k] - v[k - 1]) * (t[k] - t[k - 1]))
        .collect()
}

/// The folder the copy goes in: kept between runs under cargo's folder for test files,
/// its cargo `target` folders with it, so that only the first run builds the copy from
/// nothing. The last run's copied files are removed, so that the copy is always the
/// shipped example as it is now.
fn folder() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("c3_exit_check");
    std::fs::create_dir_all(&dir).unwrap();
    remove_files_but_targets(&dir);
    dir
}

/// Removes every file under `dir` but those in a folder named `target`.
fn remove_files_but_targets(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if path.file_name() != Some(std::ffi::OsStr::new("target")) {
                remove_files_but_targets(&path);
            }
        } else {
            std::fs::remove_file(&path).unwrap();
        }
    }
}

/// The exported netlist's results, run as `simf run` runs it: UART0's text, IO4's
/// rises and falls, and the mean of I(R1) from 0.73 s to 0.75 s.
fn exported(path: &Path) -> (String, Vec<f64>, Vec<f64>, f64) {
    let netlist = simf_netlist::parse_file(path).unwrap_or_else(|e| panic!("{e}"));
    let sim = simf_netlist::simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    let ds = &sim.runs[0].datasets[0];
    let t = &ds.axis.as_ref().unwrap().values;
    let column = |name: &str| {
        &ds.signal(name)
            .unwrap_or_else(|| panic!("no {name}"))
            .values
    };
    let io4 = column("V(io4)");
    let current = column("I(R1)");
    let (mut charge, mut span) = (0.0, 0.0);
    for k in 1..t.len() {
        let (a, b) = (t[k - 1].max(0.73), t[k].min(0.75));
        if b > a {
            charge += (b - a) * (current[k - 1] + current[k]) / 2.0;
            span += b - a;
        }
    }
    let text: String = ds
        .events
        .iter()
        .filter_map(|e| simf_esp32c3::serial_event(&e.what))
        .filter(|s| s.sent && s.line == "UART0" && s.byte != b'\r')
        .map(|s| char::from(s.byte))
        .collect();
    (
        text,
        crossings(t, io4, 1.65, true),
        crossings(t, io4, 1.65, false),
        (charge / span).abs(),
    )
}

#[test]
fn the_start_pages_c3_example_runs_from_a_copy_as_a_user_runs_it() {
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.set_live_clock(clock.clone());
    app.show_start_page();
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    assert!(h.state().start_page_shown());

    // The example, copied and opened.
    let k = EXAMPLES
        .iter()
        .position(|e| e.name == EXAMPLE)
        .expect("the example is on the start page");
    let dir = folder();
    let path = h.state_mut().open_example_in(k, &dir).unwrap();
    h.run();
    assert!(!h.state().start_page_shown());
    assert_eq!(path, dir.join("c3_devkit_blink.simf"));

    // Play builds the copy's Cargo project with cargo, then runs it.
    h.state_mut().check_firmware();
    h.state_mut().play();
    let building = h.state().status().unwrap_or_default().to_string();
    if building.contains("is not installed") {
        eprintln!("skipped: {building}");
        return;
    }
    assert!(
        building.starts_with("Building XDevKit1's firmware with cargo…"),
        "{building}"
    );
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
            || app.status().is_some_and(|s| s.contains("not installed"))
    });
    if h.state()
        .live_status()
        .is_none_or(|s| s.state != State::Running)
    {
        eprintln!("skipped: {:?}", h.state().status());
        return;
    }

    // The exported netlist, beside the copy, for the comparisons.
    let exported_path = dir.join("exported.cir");
    std::fs::write(&exported_path, h.state_mut().netlist_text().unwrap()).unwrap();
    let (batch_text, batch_rises, batch_falls, i_on) = exported(&exported_path);
    eprintln!("exported netlist: I_on {i_on:.6e} A, rises {batch_rises:?}, falls {batch_falls:?}");

    // The LED: dark, lit at I_on, dark.
    to(&mut h, &clock, 0.25);
    let glow = |h: &Harness<'_, SimfApp>| h.state().live_brightness("XLED").unwrap() * IRATED;
    let dark = glow(&h);
    eprintln!("glow at 0.25 s: {dark:.6e} A");
    assert!(dark < 0.02 * i_on, "dark at 0.25 s: {dark} A");
    to(&mut h, &clock, 0.75);
    let lit = glow(&h);
    eprintln!("glow at 0.75 s: {lit:.6e} A");
    assert!(
        (lit - i_on).abs() <= 0.02 * i_on,
        "lit at 0.75 s: {lit} A, I_on {i_on} A"
    );
    to(&mut h, &clock, 1.2);
    let dark = glow(&h);
    eprintln!("glow at 1.2 s: {dark:.6e} A");
    assert!(dark < 0.02 * i_on, "dark at 1.2 s: {dark} A");

    // IO4 from an Alt+click on its wire (probes cannot be placed during a live run):
    // two periods, the rises at about 0.5, 1.5 and 2.5 s.
    to(&mut h, &clock, 2.6);
    h.state_mut().probe_at([14.0, 7.0]);
    let plot = h.state().waves().unwrap().plot();
    let s = plot.signal("V(io4)").expect("the Alt+click's V(io4)");
    let table = &plot.runs[0].table;
    let (t, v) = (table.x(), table.y(plot.columns(s).0));
    let rises = crossings(t, v, 1.65, true);
    let falls = crossings(t, v, 1.65, false);
    eprintln!("live: rises {rises:?}, falls {falls:?}");
    assert_eq!((rises.len(), falls.len()), (3, 2), "{rises:?} {falls:?}");
    for period in rises.windows(2).map(|w| w[1] - w[0]) {
        assert!((1.0..=1.0 + 100e-6).contains(&period), "period {period}");
    }
    for (r, f) in rises.iter().zip(&falls) {
        let high = f - r;
        assert!((0.5..=0.5 + 100e-6).contains(&high), "high {high}");
    }
    // The exported netlist's changes before 2 s are the live run's.
    for (batch, live) in [(&batch_rises, &rises), (&batch_falls, &falls)] {
        assert!(!batch.is_empty());
        for (b, l) in batch.iter().zip(live.iter()) {
            assert!((b - l).abs() <= 1e-6, "exported {b} s, live {l} s");
        }
    }

    // UART0's tab, then BOOT and RST on the board.
    assert_eq!(h.state().serial_line("XDevKit1"), Some("UART0"));
    let so_far = "Hello from the ESP32-C3\nblink 1\nblink 2\nblink 3\nblink 4\nblink 5\n";
    assert_eq!(h.state().serial_output("XDevKit1"), so_far);
    assert!(
        so_far.starts_with(&batch_text) && batch_text.contains("blink 3"),
        "exported netlist's UART0 {batch_text:?}"
    );
    let boot = screen(&h, [7.8, 10.7]);
    click(&mut h, &clock, boot);
    to(&mut h, &clock, 2.75);
    let with_button = format!("{so_far}button\n");
    assert_eq!(h.state().serial_output("XDevKit1"), with_button);
    let rst = screen(&h, [4.2, 10.7]);
    click(&mut h, &clock, rst);
    let released = h.state().live_status().unwrap().time;
    to(&mut h, &clock, released + 0.6);
    assert_eq!(
        h.state().serial_output("XDevKit1"),
        format!("{with_button}Hello from the ESP32-C3\nblink 1\n")
    );

    // Messages: the grouped line of registers SimF does not model, and the one warning
    // of a byte read from SRAM1 through the instruction bus (esp-hal's interrupt
    // priority table, read at the first interrupt, at 0.5 s: SimF reads it, as the chip
    // does, and says so once), nothing else. The plan said the first line alone, from
    // Phase 10f's test, which ran past it but looked only for the unmodeled registers'
    // line; changed after the first run.
    let problems: Vec<&str> = h
        .state()
        .problems()
        .iter()
        .map(|p| p.message.as_str())
        .collect();
    assert_eq!(problems.len(), 2, "{problems:#?}");
    assert!(
        problems[0].starts_with("XDevKit1:c3:chip: the program used "),
        "{problems:#?}"
    );
    assert!(
        problems[1].starts_with("XDevKit1:c3:chip: at t = ")
            && problems[1]
                .contains("loaded less than a word from SRAM1 through the instruction bus"),
        "{problems:#?}"
    );
    eprintln!("UART0: {:?}", h.state().serial_output("XDevKit1"));
}
