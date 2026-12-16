//! How fast the waveform viewer is with big traces: building the pyramids of ten
//! signals of ten million points each, then drawing frames of a 1920×1080 window that
//! shows them in two panes while zooming and panning: the viewer's own work, egui's
//! layout and the tessellation of everything into triangles (the GPU's share, drawing
//! those triangles, is not counted).
//!
//! Run it in a release build, on mains power:
//! `cargo run --release -p simf-gui --example waves_bench`
//! (`-- 1000000` for fewer points).

use std::time::{Duration, Instant};

use eframe::egui::{self, Pos2, RawInput, Rect, Vec2};
use simf_gui::waves::{Plot, PlotKind, Run, SignalInfo, Table, Viewer, Waves};

const SIGNALS: usize = 10;

fn main() {
    let points: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(10_000_000);
    println!("{SIGNALS} signals of {points} points each");

    // Uneven time steps and signals with fast detail, so every column has work.
    let started = Instant::now();
    let mut seed = 1u64;
    let mut step = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as f64 / (1u64 << 31) as f64
    };
    let mut x = Vec::with_capacity(points);
    let mut t = 0.0;
    for _ in 0..points {
        x.push(t);
        t += 1e-9 * (0.5 + step());
    }
    let signals: Vec<Vec<f64>> = (0..SIGNALS)
        .map(|s| {
            let f = 1e5 * (s + 1) as f64;
            x.iter()
                .map(|t| (std::f64::consts::TAU * f * t).sin() + 0.05 * step())
                .collect()
        })
        .collect();
    println!("made the data in {:.2?}", started.elapsed());

    let started = Instant::now();
    let table = Table::new(x, signals).expect("sorted");
    let build = started.elapsed();
    println!(
        "pyramids of {SIGNALS} signals built in {build:.2?} ({:.2?} per signal)",
        build / SIGNALS as u32
    );

    let waves = Waves {
        source: "bench".into(),
        path: None,
        plots: vec![Plot {
            name: "Transient Analysis".into(),
            kind: PlotKind::Transient,
            axis: SignalInfo {
                name: "time".into(),
                unit: "s".into(),
            },
            log_axis: false,
            signals: (0..SIGNALS)
                .map(|s| SignalInfo {
                    name: format!("V(n{s})"),
                    unit: "V".into(),
                })
                .collect(),
            runs: vec![Run {
                label: String::new(),
                table,
            }],
            problem: None,
        }],
    };
    let mut viewer = Viewer::new(waves);
    for s in 0..SIGNALS {
        if s == SIGNALS / 2 {
            viewer.add_pane();
        }
        viewer.add(&format!("V(n{s})")).expect("signal");
    }
    let full = viewer.x_scale();

    let ctx = egui::Context::default();
    let input = || RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0))),
        ..RawInput::default()
    };
    // One frame: (all of it, the viewer and egui's layout, vertices drawn).
    let frame = |viewer: &mut Viewer| -> Sample {
        let started = Instant::now();
        let output = ctx.run_ui(input(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| viewer.show(ui));
        });
        let layout = started.elapsed();
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        let vertices = primitives
            .iter()
            .map(|p| match &p.primitive {
                egui::epaint::Primitive::Mesh(m) => m.vertices.len(),
                egui::epaint::Primitive::Callback(_) => 0,
            })
            .sum();
        std::hint::black_box(primitives);
        Sample {
            total: started.elapsed(),
            layout,
            vertices,
        }
    };
    // Settle the layout.
    for _ in 0..3 {
        frame(&mut viewer);
    }

    // Everything in view: every column from the pyramid.
    let samples = (0..60).map(|_| frame(&mut viewer)).collect();
    report("all points in view", samples);

    // Zooming in step by step, from all to a ten-thousandth of the range.
    let span = full.hi - full.lo;
    let samples = (0..120)
        .map(|i| {
            let width = span * (1e-4f64).powf(f64::from(i) / 119.0);
            let centre = full.lo + 0.37 * span;
            viewer.set_x(centre - width / 2.0, centre + width / 2.0);
            frame(&mut viewer)
        })
        .collect();
    report("zooming in to 1/10000 of the range", samples);

    // Panning across the whole range, a tenth of it in view.
    let width = span / 10.0;
    let samples = (0..120)
        .map(|i| {
            let lo = full.lo + (span - width) * f64::from(i) / 119.0;
            viewer.set_x(lo, lo + width);
            frame(&mut viewer)
        })
        .collect();
    report("panning, a tenth of the range in view", samples);
}

struct Sample {
    total: Duration,
    layout: Duration,
    vertices: usize,
}

fn report(name: &str, mut samples: Vec<Sample>) {
    samples.sort_by_key(|s| s.total);
    let median = &samples[samples.len() / 2];
    let p95 = samples[samples.len() * 95 / 100].total;
    let worst = samples.last().expect("frames").total;
    println!(
        "{name:<40} median {:>9.2?} (viewer+layout {:>9.2?}, {:>7} vertices)   95 % {p95:>9.2?}   worst {worst:>9.2?}",
        median.total, median.layout, median.vertices
    );
}
