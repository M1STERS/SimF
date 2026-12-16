//! A run watched by a `RunControl` that is never stopped gives every circuit of
//! `tests/circuits` the same results bit for bit, and a stopped one ends with `RunError::Stopped`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use simf_core::{Dataset, RunControl};
use simf_netlist::{RunError, RunSettings, Simulation};

fn bits(dataset: &Dataset) -> Vec<(String, Vec<u64>)> {
    dataset
        .axis
        .iter()
        .chain(&dataset.signals)
        .map(|s| {
            let values = s.values.iter().chain(s.imaginary.iter().flatten());
            (s.name.clone(), values.map(|v| v.to_bits()).collect())
        })
        .collect()
}

fn all_bits(simulation: &Simulation) -> Vec<Vec<(String, Vec<u64>)>> {
    simulation
        .runs
        .iter()
        .flat_map(|run| run.datasets.iter().map(bits))
        .collect()
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The folder of the test circuits: one folder each, with its `circuit.cir`.
fn circuits_dir() -> PathBuf {
    root().join("tests/circuits")
}

fn libraries() -> Vec<PathBuf> {
    vec![
        root().join("tests/models"),
        root().join("library/third-party"),
    ]
}

/// The vendor models some circuits need: the user downloads them (`library/third-party`).
const VENDOR_MODELS: [&str; 2] = ["UA741.301", "lmx58b_lm2904b.lib"];

#[test]
fn a_control_never_stopped_changes_no_result() {
    let mut cases: Vec<PathBuf> = std::fs::read_dir(circuits_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    cases.sort();
    assert!(cases.len() >= 87, "{} cases", cases.len());
    let mut compared = 0;
    for dir in cases {
        let path = dir.join("circuit.cir");
        let text = std::fs::read_to_string(&path).unwrap();
        let missing = |m: &str| {
            text.contains(&format!(".lib {m}"))
                && !root().join("library/third-party").join(m).is_file()
        };
        if VENDOR_MODELS.iter().any(|m| missing(m)) {
            continue;
        }
        let netlist = simf_netlist::parse_file_with_libraries(path, &libraries()).unwrap();
        let plain = simf_netlist::simulate(&netlist).unwrap();
        let control = Arc::new(RunControl::new());
        let settings = RunSettings {
            control: Some(control.clone()),
            ..RunSettings::default()
        };
        let watched = simf_netlist::simulate_with(&netlist, &settings).unwrap();
        assert!(
            all_bits(&plain) == all_bits(&watched),
            "{}: results differ with a control",
            dir.display()
        );
        // The last analysis ran to its end; every run of a `.step` was counted.
        assert_eq!(
            control.stage(),
            netlist.analyses.len() - 1,
            "{}",
            dir.display()
        );
        let runs = if netlist.steps.is_empty() {
            0
        } else {
            plain.runs.len()
        };
        assert_eq!(control.runs_done(), runs, "{}", dir.display());
        compared += 1;
    }
    assert!(compared >= 79, "only {compared} circuits compared");
}

#[test]
fn a_stopped_control_ends_plain_and_stepped_runs() {
    let root = circuits_dir();
    for case in ["tran_rc_step", "step_tran_dec"] {
        let netlist = simf_netlist::parse_file_with_libraries(
            root.join(case).join("circuit.cir"),
            &libraries(),
        )
        .unwrap();
        let control = Arc::new(RunControl::new());
        control.stop();
        let settings = RunSettings {
            control: Some(control.clone()),
            ..RunSettings::default()
        };
        let error = simf_netlist::simulate_with(&netlist, &settings).unwrap_err();
        assert!(matches!(error, RunError::Stopped), "{case}: {error:?}");
        assert_eq!(error.to_string(), "the run was stopped");
        assert_eq!(control.runs_done(), 0, "{case}");
    }
}

#[test]
fn a_stepped_run_stopped_midway_says_it_was_stopped() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let path = circuits_dir().join("step_tran_dec/circuit.cir");
    let netlist = simf_netlist::parse_file_with_libraries(path, &libraries()).unwrap();
    let control = Arc::new(RunControl::new());
    let done = Arc::new(AtomicBool::new(false));
    // Stops as soon as a run's transient has made progress (it is inside that run).
    let watcher = {
        let (control, done) = (control.clone(), done.clone());
        std::thread::spawn(move || {
            while control.fraction() == 0.0 && !done.load(Ordering::Relaxed) {
                std::hint::spin_loop();
            }
            control.stop();
        })
    };
    let settings = RunSettings {
        control: Some(control.clone()),
        jobs: Some(1),
        ..RunSettings::default()
    };
    let result = simf_netlist::simulate_with(&netlist, &settings);
    done.store(true, Ordering::Relaxed);
    watcher.join().unwrap();
    let error = result.expect_err("the run ended before the stop");
    // Not "step ...: the run was stopped": a stop is not a mistake of one run.
    assert!(matches!(error, RunError::Stopped), "{error:?}");
}
