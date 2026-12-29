//! How fast the Code tab is: Phase 14's exit check. It needs a release build,
//! arduino-cli with arduino:avr, and clangd, and nothing else running:
//!
//! `cargo test --release -p simf-gui --test code_speed -- --ignored --nocapture`

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::examples::EXAMPLES;
use simf_gui::run::State;
use simf_gui::{Servers, SimfApp};
use simf_netlist::arduino::Settings;
use simf_schematic::Document;

type Window = Harness<'static, SimfApp>;

const NONE: Modifiers = Modifiers::NONE;

/// A window on the Uno example, copied to a folder of its own.
fn example(name: &str) -> (Window, PathBuf) {
    let dir = std::env::temp_dir().join(format!("simf-code-speed-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let uno = |n: &str| n == "Arduino Uno: knob and LED";
    let k = EXAMPLES.iter().position(|e| uno(e.name)).unwrap();
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.set_arduino(Settings {
        cache: Some(dir.join("cache")),
        ..Settings::default()
    });
    app.set_servers(Servers::system());
    app.open_example_in(k, &dir).unwrap();
    let mut h = Harness::builder()
        .with_size(Vec2::new(1920.0, 1080.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    for _ in 0..5 {
        h.step();
    }
    (h, dir)
}

/// One frame, to the triangles the graphics card is given; how long it took.
fn frame(h: &mut Window) -> f64 {
    let start = Instant::now();
    h.step();
    let shapes = h.output().shapes.clone();
    std::hint::black_box(h.ctx.tessellate(shapes, 1.0));
    start.elapsed().as_secs_f64() * 1e3
}

fn median(mut all: Vec<f64>) -> f64 {
    all.sort_by(f64::total_cmp);
    all[all.len() / 2]
}

fn until(h: &mut Window, seconds: u64, ok: impl Fn(&SimfApp) -> bool) -> f64 {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed().as_secs() < seconds,
            "never: {:?}",
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(1));
        h.step();
    }
    start.elapsed().as_secs_f64() * 1e3
}

fn sketch(dir: &Path) -> PathBuf {
    let find = |dir: &Path| {
        let files = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path());
        files.collect::<Vec<_>>()
    };
    let mut files = find(dir);
    let folders: Vec<PathBuf> = files.iter().filter(|p| p.is_dir()).cloned().collect();
    files.extend(folders.iter().flat_map(|f| find(f)));
    let ino = |p: &&PathBuf| p.extension().is_some_and(|e| e == "ino");
    files.iter().find(ino).unwrap().clone()
}

fn show_code(h: &mut Window) {
    h.state_mut().show_code(true);
    for _ in 0..3 {
        h.step();
    }
}

/// Types until clangd offers something after `Serial.`, then erases it.
fn clangd_answers(h: &mut Window) {
    let start = Instant::now();
    // In a function: outside of one no expression has a place.
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::CTRL, Key::End);
    h.step();
    h.event(Event::Text("\nvoid typed() {\n  ".into()));
    h.step();
    loop {
        for c in ["S", "e", "r", "i", "a", "l", "."] {
            h.event(Event::Text(c.into()));
            h.step();
        }
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(2) && h.state().completions().0.is_empty() {
            std::thread::sleep(Duration::from_millis(2));
            h.step();
        }
        let done = h
            .state()
            .completions()
            .0
            .iter()
            .any(|n| n.starts_with("println"));
        for _ in 0..7 {
            h.key_press_modifiers(NONE, Key::Backspace);
            h.step();
        }
        if done {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "no completion: {:?}",
            h.state().status()
        );
    }
}

#[test]
#[ignore = "a measurement, of a release build"]
fn the_code_tab_keeps_up() {
    let (mut long, mut opening, mut asked, mut live, mut found) =
        (vec![], vec![], vec![], vec![], vec![]);
    let mut worst: f64 = 0.0;
    for round in 0..3 {
        // Opening the example's sketch.
        let (mut h, dir) = example(&format!("a{round}"));
        let start = Instant::now();
        h.state_mut().show_code(true);
        while h.state().code_text().is_none() {
            h.step();
        }
        frame(&mut h);
        opening.push(start.elapsed().as_secs_f64() * 1e3);
        show_code(&mut h);

        // Completion after the first: from the key to the names in the window.
        clangd_answers(&mut h);
        let mut times = Vec::new();
        for _ in 0..10 {
            h.event(Event::Text("Serial".into()));
            h.step();
            h.event(Event::Text(".".into()));
            let shown = |a: &SimfApp| a.completions().0.iter().any(|n| n.starts_with("println"));
            times.push(until(&mut h, 10, shown));
            for _ in 0..7 {
                h.key_press_modifiers(NONE, Key::Backspace);
                h.step();
            }
        }
        asked.push(median(times));
        drop(h);

        // Typing in a sketch of 2,000 lines, clangd reading along.
        let (mut h, dir2) = example(&format!("b{round}"));
        let path = sketch(&dir2);
        let mut text = std::fs::read_to_string(&path).unwrap();
        let mut n = 0;
        while text.lines().count() < 2_000 {
            n += 1;
            text.push_str(&format!(
                "\n// Number {n}.\nint more{n}(int a) {{\n  int b = a * {n}; // twice\n  return b;\n}}\n"
            ));
        }
        std::fs::write(&path, text).unwrap();
        show_code(&mut h);
        clangd_answers(&mut h);
        let mut times = Vec::new();
        for k in 0..200 {
            let typed = ["a", "b", "1", " ", "=", ";"][k % 6];
            h.event(Event::Text(typed.into()));
            times.push(frame(&mut h));
            std::thread::sleep(Duration::from_millis(2));
        }
        worst = times.iter().copied().fold(worst, f64::max);
        long.push(median(times));
        drop(h);

        // Typing during a live run of the example.
        let (mut h, dir3) = example(&format!("c{round}"));
        show_code(&mut h);
        clangd_answers(&mut h);
        // The function typed in is closed, so that it builds.
        h.event(Event::Text("}".into()));
        h.step();
        h.state_mut().play();
        until(&mut h, 60, |a| {
            let status = a.live_status();
            status.is_some_and(|s| s.state == State::Running && s.time > 0.5)
        });
        let (start, from) = (Instant::now(), h.state().live_status().unwrap().time);
        let mut k = 0;
        while start.elapsed() < Duration::from_secs(5) {
            let next = Instant::now() + Duration::from_millis(16);
            if k % 6 == 0 {
                h.event(Event::Text(["S", "e", ".", ";"][(k / 6) % 4].into()));
            }
            k += 1;
            frame(&mut h);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
        let ran = h.state().live_status().unwrap().time - from;
        live.push(ran / start.elapsed().as_secs_f64());
        drop(h);

        // A search of the libraries after the first.
        if round == 0 {
            let (mut h, dir4) = example("d");
            show_code(&mut h);
            h.get_by_label("Libraries").click();
            h.step();
            h.step();
            until(&mut h, 120, |a| !a.libraries_busy());
            for name in ["servo", "oled", "dht", "stepper"] {
                h.get_by_label("Search libraries").focus();
                h.step();
                h.key_press_modifiers(Modifiers::COMMAND, Key::A);
                h.step();
                h.event(Event::Text(name.into()));
                h.step();
                let start = Instant::now();
                h.key_press_modifiers(NONE, Key::Enter);
                h.step();
                h.step();
                assert!(h.state().libraries_busy());
                until(&mut h, 60, |a| !a.libraries_busy());
                found.push(start.elapsed().as_secs_f64() * 1e3);
            }
            let _ = std::fs::remove_dir_all(dir4);
        }
        for dir in [dir, dir2, dir3] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    println!("a frame while typing in 2,000 lines, ms: {long:.2?}, the longest {worst:.1}");
    println!("opening the example's sketch, ms: {opening:.1?}");
    println!("completion after the first, ms: {asked:.0?}");
    println!("a live run while typing, of real time: {live:.4?}");
    println!("a search, the first and three more, ms: {found:.0?}");
    assert!(median(long) <= 16.0);
    assert!(median(opening) <= 100.0);
    assert!(median(asked) <= 150.0);
    assert!(median(live) >= 0.98);
    assert!(median(found[1..].to_vec()) <= 1_000.0);
}
