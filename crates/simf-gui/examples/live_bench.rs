//! How a live run goes in the window: a schematic run live on the wall clock for some
//! seconds, the window drawn about 60 times a second at 1920×1080 with the viewer
//! following three traces. It reports how fast the run went against real time, and the
//! frame times: the window's own work, egui's layout and the tessellation into
//! triangles (the GPU's share, drawing them, is not counted).
//!
//! Run it in a release build, on mains power:
//! `cargo run --release -p simf-gui --example live_bench -- examples/schematics/uno_pot_led.simf 20`
//! (the schematic, and the seconds to run; its command must be one `.tran`).

use std::time::{Duration, Instant};

use eframe::egui::{self, Pos2, RawInput, Rect, Vec2};
use simf_gui::SimfApp;
use simf_gui::run::State;
use simf_schematic::Document;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .unwrap_or_else(|| "examples/schematics/uno_pot_led.simf".into());
    let seconds: f64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(20.0);
    let document = Document::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut app = SimfApp::new(document, Vec::new());

    let ctx = egui::Context::default();
    let input = || RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0))),
        ..RawInput::default()
    };
    let frame = |app: &mut SimfApp| -> Duration {
        let started = Instant::now();
        let output = ctx.run_ui(input(), |ui| app.show(ui));
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        std::hint::black_box(primitives);
        started.elapsed()
    };
    for _ in 0..3 {
        frame(&mut app);
    }

    app.play();
    let started = Instant::now();
    while app
        .live_status()
        .is_some_and(|s| s.state == State::Starting)
    {
        frame(&mut app);
        assert!(
            started.elapsed() < Duration::from_secs(300),
            "never started"
        );
        std::thread::sleep(Duration::from_millis(16));
    }
    let Some(status) = app.live_status() else {
        panic!("the live run ended at once: {:?}", app.status());
    };
    println!(
        "{path}: started in {:.2?} (reading, building firmware); {status:?}",
        started.elapsed()
    );

    let mut traces = Vec::new();
    let mut traces_at = 0;
    let mut lengths = Vec::new();
    let mut frames = Vec::new();
    let mut slowest_run = f64::INFINITY;
    let begun = Instant::now();
    let mut last_speed = None;
    while begun.elapsed().as_secs_f64() < seconds {
        let t = Instant::now();
        frames.push(frame(&mut app));
        lengths.push(app.waves().map_or(0, |v| {
            v.plot().runs[0]
                .tables()
                .iter()
                .map(simf_gui::waves::Table::len)
                .sum::<usize>()
        }));
        // Three traces once there are points: the first three voltages.
        if traces.is_empty()
            && let Some(viewer) = app.waves_mut()
        {
            let names: Vec<String> = viewer
                .plot()
                .signals
                .iter()
                .map(|s| s.name.clone())
                .filter(|n| n.starts_with("V("))
                .take(3)
                .collect();
            for n in &names {
                viewer.add(n).expect("a signal");
            }
            traces = names;
            traces_at = frames.len() - 1;
        }
        if let Some(s) = app.live_status() {
            if let Some(speed) = s.speed {
                slowest_run = slowest_run.min(speed);
                last_speed = Some(speed);
            }
        } else {
            panic!("the live run ended: {:?}", app.status());
        }
        let spent = t.elapsed();
        if spent < Duration::from_millis(16) {
            std::thread::sleep(Duration::from_millis(16) - spent);
        }
    }
    let status = app.live_status().expect("running");
    let wall = begun.elapsed().as_secs_f64();
    app.stop();
    app.wait_for_live();

    let (slowest, _) = frames
        .iter()
        .enumerate()
        .max_by_key(|(_, d)| **d)
        .map_or((0, Duration::ZERO), |(k, d)| (k, *d));
    println!(
        "points held before, at and after the slowest frame: {:?}; budget {}",
        &lengths[slowest.saturating_sub(1)..(slowest + 2).min(lengths.len())],
        simf_gui::waves::load::LIVE_POINTS
    );
    frames.sort();
    let median = frames[frames.len() / 2];
    let p95 = frames[frames.len() * 95 / 100];
    let worst = frames.last().copied().unwrap_or_default();
    println!("traces followed: {traces:?}");
    println!(
        "run time {:.3} s in {wall:.2} s of real time (since the first point): {:.2}× overall; \
         last speed shown {:.2}×, slowest {:.2}×",
        status.time,
        status.time / wall,
        last_speed.unwrap_or(f64::NAN),
        slowest_run
    );
    println!(
        "{} frames: median {median:.2?}, 95 % {p95:.2?}, worst {worst:.2?} (frame {slowest}; traces added at frame {traces_at})",
        frames.len()
    );
}
