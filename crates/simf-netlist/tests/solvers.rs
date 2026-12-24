//! Every circuit of `tests/circuits` with the dense solver, the sparse one and `Auto`.

use std::path::{Path, PathBuf};

use simf_core::{Dataset, SolverKind};
use simf_netlist::{RunSettings, Simulation};

/// The vendor models some circuits need: the user downloads them (`library/third-party`).
const VENDOR_MODELS: [&str; 2] = ["UA741.301", "lmx58b_lm2904b.lib"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The largest difference between two datasets, relative to the largest value of the
/// same quantity (voltages or currents) in the dataset. Points are compared one by one
/// when the axes are the same, and else at `a`'s, interpolating `b`.
fn difference(a: &Dataset, b: &Dataset) -> f64 {
    assert_eq!(a.signals.len(), b.signals.len());
    let scale = |current: bool| {
        a.signals
            .iter()
            .filter(|s| s.name.starts_with('I') == current)
            .flat_map(|s| (0..s.values.len()).map(|k| s.complex(k).norm()))
            .fold(1e-12, f64::max)
    };
    let scales = [scale(false), scale(true)];
    let same = same_axis(a, b);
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

/// Whether the two have the same axis, to rounding: the truncation error's step control
/// can place a transient's points a little apart.
fn same_axis(a: &Dataset, b: &Dataset) -> bool {
    let (Some(a), Some(b)) = (&a.axis, &b.axis) else {
        return true;
    };
    let span = a.values.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    a.values.len() == b.values.len()
        && a.values
            .iter()
            .zip(&b.values)
            .all(|(x, y)| (x - y).abs() <= 1e-12 * span)
}

/// Whether every dataset of the two has the same axis.
fn same_points(a: &Simulation, b: &Simulation) -> bool {
    a.runs.iter().zip(&b.runs).all(|(a, b)| {
        a.datasets
            .iter()
            .zip(&b.datasets)
            .all(|(a, b)| same_axis(a, b))
    })
}

#[test]
fn every_solver_gives_the_same_results() {
    let mut cases: Vec<PathBuf> = std::fs::read_dir(root().join("tests/circuits"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    cases.sort();
    let libraries = [
        root().join("tests/models"),
        root().join("library/third-party"),
    ];
    let (mut compared, mut failed) = (0, Vec::new());
    for dir in cases {
        let path = dir.join("circuit.cir");
        let text = std::fs::read_to_string(&path).unwrap();
        if VENDOR_MODELS.iter().any(|m| {
            text.contains(&format!(".lib {m}"))
                && !root().join("library/third-party").join(m).is_file()
        }) {
            continue;
        }
        let netlist = simf_netlist::parse_file_with_libraries(path, &libraries).unwrap();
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
            assert_eq!(dense.runs.len(), other.runs.len());
            let worst = dense
                .runs
                .iter()
                .zip(&other.runs)
                .flat_map(|(a, b)| a.datasets.iter().zip(&b.datasets))
                .map(|(a, b)| difference(a, b))
                .fold(0.0, f64::max);
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            println!(
                "{name:<30} {solver:?}: {worst:.2e} (same points: {})",
                same_points(&dense, &other)
            );
            // Between points placed apart, the values carry the interpolation's error.
            let limit = if same_points(&dense, &other) {
                1e-6
            } else {
                1e-4
            };
            if worst > limit {
                failed.push(format!("{name} {solver:?}: {worst:.2e}"));
            }
        }
        compared += 1;
    }
    assert!(failed.is_empty(), "{failed:#?}");
    assert!(compared >= 79, "only {compared} circuits compared");
}
