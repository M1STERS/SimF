//! Every circuit of `tests/circuits` with the dense solver, the sparse one and `Auto`, and
//! solved as a whole and by its independent parts.

use std::path::{Path, PathBuf};

use simf_core::{Dataset, SolverKind};
use simf_netlist::{Netlist, ParseOptions, RunSettings, Simulation};

/// The vendor models some circuits need: the user downloads them (`library/third-party`).
const VENDOR_MODELS: [&str; 2] = ["UA741.301", "lmx58b_lm2904b.lib"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The largest difference between two datasets, relative to the largest value of the
/// same quantity (voltages or currents) in the dataset. Points are compared one by one
/// when the axes are the same, and else at `a`'s, interpolating `b`.
fn difference(a: &Dataset, b: &Dataset, apart: f64) -> f64 {
    assert_eq!(a.signals.len(), b.signals.len());
    let scale = |current: bool| {
        a.signals
            .iter()
            .filter(|s| s.name.starts_with('I') == current)
            .flat_map(|s| (0..s.values.len()).map(|k| s.complex(k).norm()))
            .fold(1e-12, f64::max)
    };
    let scales = [scale(false), scale(true)];
    let same = same_axis(a, b, apart);
    let mut worst = 0.0f64;
    for (s, r) in a.signals.iter().zip(&b.signals) {
        assert_eq!(s.name, r.name);
        let scale = scales[usize::from(s.name.starts_with('I'))];
        for k in 0..s.values.len() {
            let d = if same {
                (s.complex(k) - r.complex(k)).norm()
            } else {
                let (x, y) = (&b.axis.as_ref().unwrap().values, &r.values);
                let t = a.axis.as_ref().unwrap().values[k];
                let i = x.partition_point(|&v| v < t).clamp(1, x.len() - 1);
                let f = ((t - x[i - 1]) / (x[i] - x[i - 1])).clamp(0.0, 1.0);
                (s.values[k] - (y[i - 1] + (y[i] - y[i - 1]) * f)).abs()
            };
            assert!(d.is_finite(), "{} at point {k}", s.name);
            worst = worst.max(d / scale);
        }
    }
    worst
}

/// Between solvers, the points of the same axis are this part of its span apart: rounding.
const ROUNDING: f64 = 1e-12;
/// A transient locates a crossing to within this part of its length, so two that solve a
/// circuit in different ways may see it, and what follows, this much apart.
const CROSSING: f64 = 1e-9;

/// Whether the two have the same axis, to within `apart` of its span: the truncation error's
/// step control can place a transient's points a little apart.
fn same_axis(a: &Dataset, b: &Dataset, apart: f64) -> bool {
    let (Some(a), Some(b)) = (&a.axis, &b.axis) else {
        return true;
    };
    let span = a.values.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    a.values.len() == b.values.len()
        && a.values
            .iter()
            .zip(&b.values)
            .all(|(x, y)| (x - y).abs() <= apart * span)
}

/// Whether every dataset of the two has the same axis.
fn same_points(a: &Simulation, b: &Simulation, apart: f64) -> bool {
    a.runs.iter().zip(&b.runs).all(|(a, b)| {
        a.datasets
            .iter()
            .zip(&b.datasets)
            .all(|(a, b)| same_axis(a, b, apart))
    })
}

/// Every circuit of `tests/circuits` whose models are here, by name, with the lines
/// `extra` added.
fn circuits(extra: &str) -> Vec<(String, Netlist)> {
    let mut cases: Vec<PathBuf> = std::fs::read_dir(root().join("tests/circuits"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    cases.sort();
    let options = ParseOptions {
        libraries: vec![
            root().join("tests/models"),
            root().join("library/third-party"),
        ],
        ..ParseOptions::default()
    };
    let mut circuits = Vec::new();
    for dir in cases {
        let text = std::fs::read_to_string(dir.join("circuit.cir")).unwrap();
        if VENDOR_MODELS.iter().any(|m| {
            text.contains(&format!(".lib {m}"))
                && !root().join("library/third-party").join(m).is_file()
        }) {
            continue;
        }
        let (title, rest) = text.split_once('\n').unwrap();
        let text = format!("{title}\n{extra}\n{rest}");
        let netlist = simf_netlist::parse_with(&text, &dir, &options).unwrap();
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        circuits.push((name, netlist));
    }
    circuits
}

/// The largest difference between two runs of a circuit, and whether it is more than the
/// two may differ by. Between points placed apart, the values carry the interpolation's error.
fn compare(a: &Simulation, b: &Simulation, apart: f64) -> (f64, bool) {
    assert_eq!(a.runs.len(), b.runs.len());
    let worst = a
        .runs
        .iter()
        .zip(&b.runs)
        .flat_map(|(a, b)| a.datasets.iter().zip(&b.datasets))
        .map(|(a, b)| difference(a, b, apart))
        .fold(0.0, f64::max);
    let limit = if same_points(a, b, apart) { 1e-6 } else { 1e-4 };
    (worst, worst > limit)
}

#[test]
fn every_solver_gives_the_same_results() {
    let (mut compared, mut failed) = (0, Vec::new());
    for (name, netlist) in circuits("") {
        let run = |solver| -> Simulation {
            let settings = RunSettings {
                solver,
                ..RunSettings::default()
            };
            simf_netlist::simulate_with(&netlist, &settings).unwrap()
        };
        let dense = run(SolverKind::Dense);
        for solver in [SolverKind::Sparse, SolverKind::Auto] {
            let other = run(solver);
            let (worst, differ) = compare(&dense, &other, ROUNDING);
            println!(
                "{name:<30} {solver:?}: {worst:.2e} (same points: {})",
                same_points(&dense, &other, ROUNDING)
            );
            if differ {
                failed.push(format!("{name} {solver:?}: {worst:.2e}"));
            }
        }
        compared += 1;
    }
    assert!(failed.is_empty(), "{failed:#?}");
    assert!(compared >= 79, "only {compared} circuits compared");
}

/// A part of its own: two resistors on a source.
const OTHER: &str = "Vother oa 0 1u\nRother1 oa ob 1k\nRother2 ob 0 1k";

/// The largest distance of a run's values from what the strict run does between its points on
/// either side, relative as in [`difference`]. (Those points are so close that only at a jump
/// is there much between them, and there a line between them means nothing.)
fn beyond(run: &Dataset, strict: &Dataset) -> f64 {
    let Some(axis) = &run.axis else {
        return difference(run, strict, ROUNDING);
    };
    let size = |current: bool| {
        let signals = strict.signals.iter();
        signals
            .filter(|s| s.name.starts_with('I') == current)
            .flat_map(|s| s.values.iter().map(|v| v.abs()))
            .fold(1e-12, f64::max)
    };
    let sizes = [size(false), size(true)];
    let x = &strict.axis.as_ref().unwrap().values;
    let mut worst = 0.0f64;
    for (s, r) in run.signals.iter().zip(&strict.signals) {
        assert_eq!(s.name, r.name);
        for (&t, &v) in axis.values.iter().zip(&s.values) {
            let i = x.partition_point(|&at| at < t).clamp(1, x.len() - 1);
            let (a, b) = (r.values[i - 1], r.values[i]);
            let off = (a.min(b) - v).max(v - a.max(b)).max(0.0);
            worst = worst.max(off / sizes[usize::from(s.name.starts_with('I'))]);
        }
    }
    worst
}

/// How far a run may be from the strict one, whatever the common steps make of it: twice what
/// `reltol` lets a single step be off.
const ALLOWED: f64 = 2e-3;

#[test]
fn waveforms_are_no_less_accurate() {
    // Against the same circuit with a hundredth of the tolerance and without waveforms: a run
    // played from waveforms may not be further off than one with the common steps, or than
    // `ALLOWED`.
    let strict = circuits(&format!(
        "{OTHER}\n.options waveforms=off reltol=1e-5 trtol=1 chgtol=1e-16"
    ));
    let common = circuits(&format!("{OTHER}\n.options waveforms=off"));
    let (mut played, mut failed) = (0, Vec::new());
    for (((name, strict), (_, common)), (_, waves)) in
        strict.into_iter().zip(common).zip(circuits(OTHER))
    {
        let run = |netlist| simf_netlist::simulate(netlist).unwrap();
        let waves = run(&waves);
        if waves.statistics.waveforms == 0 {
            continue;
        }
        played += 1;
        let (strict, common) = (run(&strict), run(&common));
        let off = |run: &Simulation| -> f64 {
            let pairs = run.runs.iter().zip(&strict.runs);
            pairs
                .flat_map(|(a, b)| a.datasets.iter().zip(&b.datasets))
                .map(|(a, b)| beyond(a, b))
                .fold(0.0, f64::max)
        };
        let (before, now) = (off(&common), off(&waves));
        println!("{name:<30} common {before:.2e} waveforms {now:.2e}");
        if now > before.max(ALLOWED) {
            failed.push(format!("{name}: {now:.2e}, not {before:.2e}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    println!("{played} circuits with waveforms");
    // (16 without the vendor models.)
    assert!(played >= 15, "only {played} circuits played from waveforms");
}

#[test]
fn solving_by_parts_gives_the_same_results() {
    let (mut by_parts, mut rested, mut failed) = (0, 0, Vec::new());
    // Most of the circuits are one part: with these lines every one has two at least. The
    // steps are the common ones in both: `waveforms_are_no_less_accurate` is about the others.
    let whole = circuits(&format!("{OTHER}\n.options parts=off"));
    let parts = circuits(&format!("{OTHER}\n.options waveforms=off"));
    for ((name, whole), (_, parts)) in whole.into_iter().zip(parts) {
        let run = |netlist| simf_netlist::simulate(netlist).unwrap();
        let (whole, parts) = (run(&whole), run(&parts));
        let stats = parts.statistics;
        assert_eq!(whole.statistics.parts, 0);
        by_parts += u32::from(stats.parts > 0);
        rested += u32::from(stats.parts_at_rest > 0);
        let (worst, differ) = compare(&whole, &parts, CROSSING);
        println!(
            "{name:<30} {:>3} parts, at rest {:>6}: {worst:.2e} (same points: {})",
            stats.parts,
            stats.parts_at_rest,
            same_points(&whole, &parts, CROSSING)
        );
        if differ {
            failed.push(format!("{name}: {worst:.2e}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    println!("{by_parts} by parts, {rested} with parts at rest");
    // (77 without the vendor models, which each person downloads.)
    assert!(by_parts >= 77, "only {by_parts} circuits solved by parts");
    assert!(rested >= 25, "only {rested} circuits with a part at rest");
}
