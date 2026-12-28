//! `.raw` files turned into plots, on the files of the test circuits' results.

mod common;

use simf_core::{AnalysisKind, Dataset, Signal, SignalKind};
use simf_gui::waves::{PlotKind, Waves};
use simf_io::read_raw_file;

use common::raw as case;

#[test]
fn a_transient_keeps_the_files_numbers() {
    let path = case("tran_rc_step");
    let waves = Waves::open(&path).unwrap();
    let raw = &read_raw_file(&path).unwrap()[0];
    assert_eq!(waves.source, "tran_rc_step.raw");
    assert_eq!(waves.plots.len(), 1);
    let plot = &waves.plots[0];
    assert_eq!(plot.kind, PlotKind::Transient);
    assert_eq!(
        (plot.axis.name.as_str(), plot.axis.unit.as_str()),
        ("time", "s")
    );
    assert!(!plot.log_axis && !plot.is_stepped() && plot.problem.is_none());
    assert_eq!(plot.signals.len(), raw.variables.len() - 1);
    let run = &plot.runs[0];
    assert_eq!(run.label, "");
    assert_eq!(run.tables()[0].x(), raw.real("time").unwrap());
    let out = plot.signal("v(out)").unwrap();
    assert_eq!(plot.signals[out].unit, "V");
    assert_eq!(run.tables()[0].y(out), raw.real("V(out)").unwrap());
}

#[test]
fn ac_signals_become_decibels_and_degrees() {
    let waves = Waves::open(&case("ac_linear_elements")).unwrap();
    let plot = &waves.plots[0];
    assert_eq!(plot.kind, PlotKind::Ac);
    assert_eq!(
        (plot.axis.name.as_str(), plot.axis.unit.as_str()),
        ("frequency", "Hz")
    );
    // The file says `linear`.
    assert!(!plot.log_axis);
    let table = &plot.runs[0].tables()[0];
    assert_eq!(table.signals(), 2 * plot.signals.len());

    // V1 is AC 1 at 30°: 0 dB and 30° at every frequency.
    let (db, deg) = plot.columns(plot.signal("V(in)").unwrap());
    let deg = deg.unwrap();
    for p in 0..table.len() {
        assert!(table.y(db)[p].abs() < 1e-9, "{}", table.y(db)[p]);
        assert!((table.y(deg)[p] - 30.0).abs() < 1e-9, "{}", table.y(deg)[p]);
    }

    // I1 = 2 mA at −45° into R3 = 1k parallel with C3 = 100n:
    // V(x) = I·R / (1 + jωRC).
    let (db, deg) = plot.columns(plot.signal("V(x)").unwrap());
    let deg = deg.unwrap();
    for p in [0, table.len() / 3, table.len() - 1] {
        let f = table.x()[p];
        let w_rc = 2.0 * std::f64::consts::PI * f * 1e3 * 100e-9;
        let magnitude = 2e-3 * 1e3 / (1.0 + w_rc * w_rc).sqrt();
        let phase = -45.0 - w_rc.atan().to_degrees();
        assert!(
            (table.y(db)[p] - 20.0 * magnitude.log10()).abs() < 1e-6,
            "at {f} Hz"
        );
        assert!((table.y(deg)[p] - phase).abs() < 1e-6, "at {f} Hz");
    }
}

#[test]
fn a_decade_sweep_starts_logarithmic() {
    let waves = Waves::open(&case("step_ac_nested")).unwrap();
    let plot = &waves.plots[0];
    assert!(plot.log_axis);
    assert!(plot.is_stepped());
}

#[test]
fn a_real_decade_sweep_starts_logarithmic_too() {
    // A `.noise` plot: real values on a decade frequency axis.
    let mut bytes = b"Title: t
Plotname: Noise Spectral Density
Flags: real double forward log
No. Variables: 2
No. Points: 2
Variables:
	0	frequency	frequency
	1	V(onoise)	voltage
Binary:
"
    .to_vec();
    for v in [10.0f64, 1e-9, 100.0, 2e-9] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    let raw = simf_io::read_raw(&bytes).unwrap();
    let plot = simf_gui::waves::load::plot(&raw[0], &[]);
    assert_eq!(plot.kind, PlotKind::Sweep);
    assert!(plot.log_axis);
}

#[test]
fn steps_become_runs_named_by_the_log_beside_the_file() {
    let path = case("step_tran_dec");
    let waves = Waves::open(&path).unwrap();
    let plot = &waves.plots[0];
    assert_eq!(plot.runs.len(), 5);
    let labels: Vec<&str> = plot.runs.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(labels, ["run 1", "run 2", "run 3", "run 4", "run 5"]);
    for run in &plot.runs {
        let (lo, hi) = run.x_range().unwrap();
        assert_eq!(lo, 0.0);
        assert!((hi - 5e-3).abs() < 1e-12, "{hi}");
    }
    // All the points, in order, and nothing twice.
    let raw = &read_raw_file(&path).unwrap()[0];
    let joined: Vec<f64> = plot
        .runs
        .iter()
        .flat_map(|r| r.tables()[0].x().to_vec())
        .collect();
    assert_eq!(joined, raw.real("time").unwrap());
    // r = 100 (RC = 0.1 ms) has settled at 1 V after 5 ms; r = 10k (10 ms) has not.
    let out = plot.signal("V(out)").unwrap();
    let end = |r: usize| *plot.runs[r].tables()[0].y(out).last().unwrap();
    assert!((end(0) - 1.0).abs() < 1e-6, "{}", end(0));
    assert!(
        (end(4) - (1.0 - (-0.5f64).exp())).abs() < 2e-3,
        "{}",
        end(4)
    );

    // With LTspice's log beside it, the runs get its names.
    let dir = std::env::temp_dir().join(format!("simf-waves-log-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let copy = dir.join("circuit.raw");
    std::fs::copy(&path, &copy).unwrap();
    std::fs::write(
        dir.join("circuit.log"),
        "LTspice 26.0.2 for Windows\n.step r=100\nsolver = Normal\n\n.step r=316.227766016838\n\n\
         .step r=1000\n\n.step r=3162.27766016838\n\n.step r=10000\nTotal elapsed time: 0.1 s\n",
    )
    .unwrap();
    let named = Waves::open(&copy).unwrap();
    let labels: Vec<&str> = named.plots[0]
        .runs
        .iter()
        .map(|r| r.label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "r=100",
            "r=316.227766016838",
            "r=1000",
            "r=3162.27766016838",
            "r=10000"
        ]
    );
    // A log whose count does not match is not used.
    std::fs::write(dir.join("circuit.log"), ".step r=1\n.step r=2\n").unwrap();
    let unmatched = Waves::open(&copy).unwrap();
    assert_eq!(unmatched.plots[0].runs[0].label, "run 1");
    // Nor one with more steps than the file has runs.
    let six: String = (1..=6)
        .map(|k| {
            format!(
                ".step r={k}
"
            )
        })
        .collect();
    std::fs::write(dir.join("circuit.log"), six).unwrap();
    let longer = Waves::open(&copy).unwrap();
    assert_eq!(longer.plots[0].runs[0].label, "run 1");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_stepped_operating_point_is_a_list_of_points() {
    let waves = Waves::open(&case("step_op_list")).unwrap();
    let plot = &waves.plots[0];
    assert_eq!(plot.kind, PlotKind::OperatingPoint);
    assert_eq!(plot.axis.name, "rl");
    assert_eq!(plot.runs.len(), 8);
    assert_eq!(plot.runs[0].label, "point 1: rl=100");
    assert_eq!(plot.runs[4].label, "point 5: rl=100");
    assert!(plot.signal("rl").is_none());
    // rl = 100 with V1 = 5: out = 5 · (2k ∥ 100) / (1k + 2k ∥ 100).
    let out = plot.signal("V(out)").unwrap();
    let parallel = 2000.0 * 100.0 / 2100.0;
    let want = 5.0 * parallel / (1000.0 + parallel);
    let got = plot.runs[0].tables()[0].y(out)[0];
    assert!((got - want).abs() < 1e-9 * want, "{got} vs {want}");
}

#[test]
fn every_circuits_raw_file_opens() {
    let mut opened = 0;
    for name in common::circuits() {
        let path = common::raw(&name);
        let waves = Waves::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let raw = read_raw_file(&path).unwrap();
        assert_eq!(waves.plots.len(), raw.len());
        for (plot, raw) in waves.plots.iter().zip(&raw) {
            assert!(
                plot.problem.is_none(),
                "{}: {:?}",
                path.display(),
                plot.problem
            );
            assert!(!plot.runs.is_empty(), "{}", path.display());
            let width = if plot.kind == PlotKind::Ac { 2 } else { 1 };
            let points: usize = plot.runs.iter().map(|r| r.tables()[0].len()).sum();
            assert_eq!(points, raw.points(), "{}", path.display());
            for run in &plot.runs {
                assert_eq!(run.tables()[0].signals(), width * plot.signals.len());
            }
        }
        opened += 1;
    }
    assert!(opened >= 79, "{opened}");
}

#[test]
fn simulation_results_load_as_a_file_would() {
    let mut time = Signal::new("time", SignalKind::Time);
    time.values = vec![0.0, 1e-3, 2e-3];
    let mut out = Signal::new("V(out)", SignalKind::Voltage);
    out.values = vec![0.0, 0.5, 0.75];
    let dataset = Dataset {
        analysis: AnalysisKind::Transient,
        axis: Some(time),
        signals: vec![out],
        events: Vec::new(),
    };
    let waves = Waves::from_dataset(&dataset, "rc.cir");
    assert_eq!(waves.source, "rc.cir");
    assert!(waves.path.is_none());
    let plot = &waves.plots[0];
    assert_eq!(plot.kind, PlotKind::Transient);
    assert_eq!(plot.runs[0].tables()[0].y(0), [0.0, 0.5, 0.75]);
}

#[test]
fn damaged_files_say_why() {
    let dir = std::env::temp_dir().join(format!("simf-waves-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.raw");
    std::fs::write(&bad, "Title: x\nPlotname: Transient Analysis\n").unwrap();
    let e = Waves::open(&bad).unwrap_err();
    assert!(e.contains("invalid raw file"), "{e}");
    let e = Waves::open(&dir.join("missing.raw")).unwrap_err();
    assert!(e.starts_with("cannot read the file"), "{e}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A `.step` may change how many harmonics a `.four` asks for, and its frequency.
/// Two periods of 2 kHz are one of the 1 kHz sine, which has no part at 2 or 4 kHz.
#[test]
fn runs_with_different_harmonics() {
    let source = "t\n.param n=1\nV1 a 0 SIN(0 2 1k)\nR1 a 0 1k\n.tran 0 2m 0 2u\n.four {n*1k} {n} 2 V(a)\n.step param n list 1 2\n";
    let simulation = simf_netlist::simulate(&simf_netlist::parse(source).unwrap()).unwrap();
    let waves = Waves::from_simulation(&simulation, "t");
    let plot = &waves.plots[1];
    let value = |run: usize, signal: &str| {
        let s = plot
            .signal(signal)
            .unwrap_or_else(|| panic!("{signal}: {:?}", plot.signals));
        plot.runs[run].tables()[0].y(s)[0]
    };
    assert_eq!(plot.name, "Fourier of V(a)");
    assert!((value(0, "harmonic 1") - 2.0).abs() < 1e-3);
    assert!(value(1, "harmonic 1").abs() < 1e-3);
    assert!(value(0, "harmonic 2").is_nan());
    assert!(value(1, "harmonic 2").abs() < 1e-3);
}

/// A file whose runs do not hold the same (another program may have written it) says
/// so, and does not stop the window.
#[test]
fn a_results_file_whose_runs_differ() {
    use simf_core::{AnalysisKind, Dataset, Signal, SignalKind};
    let run = |analysis, names: &[&str]| simf_io::ResultsRun {
        step: Vec::new(),
        datasets: vec![Dataset {
            analysis,
            axis: (analysis == AnalysisKind::Transient).then(|| Signal {
                values: vec![0.0, 1.0],
                ..Signal::new("time", SignalKind::Time)
            }),
            signals: names
                .iter()
                .map(|name| Signal {
                    values: vec![
                        1.0;
                        if analysis == AnalysisKind::Transient {
                            2
                        } else {
                            1
                        }
                    ],
                    ..Signal::new(*name, SignalKind::Voltage)
                })
                .collect(),
            events: Vec::new(),
        }],
        fourier: Vec::new(),
    };
    let (tran, op) = (AnalysisKind::Transient, AnalysisKind::OperatingPoint);
    let nothing = simf_io::ResultsRun {
        datasets: Vec::new(),
        ..run(op, &[])
    };
    let dir = std::env::temp_dir().join(format!("simf-differ-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("x.simr");
    for runs in [
        vec![run(tran, &["a", "b"]), run(tran, &["a"])],
        vec![run(tran, &["a"]), nothing.clone()],
        vec![run(op, &["a"]), nothing.clone()],
        vec![run(op, &["a"]), run(tran, &["a"])],
        vec![run(tran, &["a"]), run(op, &["a"])],
    ] {
        let results = simf_io::Results {
            runs,
            ..simf_io::Results::default()
        };
        simf_io::write_results_file(&results, &path).unwrap();
        let waves = Waves::open(&path).unwrap();
        let plot = &waves.plots[0];
        assert_eq!(plot.runs.len(), 1);
        let problem = plot.problem.as_deref().unwrap_or_default();
        assert!(problem.contains("run 2"), "{problem}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A `.simr` file shows as the simulation itself does: every analysis and run, and the
/// harmonics of `.four` as a list.
#[test]
fn a_results_file_shows_what_its_simulation_showed() {
    let source = "all\n.param r=1k\nV1 in 0 SIN(0 2 1k) AC 1\nR1 in out {r}\nR2 out 0 1k\n.op\n.tran 0 2m 0 2u\n.ac dec 3 10 10k\n.noise V(out) V1 dec 2 1 1k\n.tf V(out) V1\n.four 1k 3 V(out)\n.step param r list 1k 3k\n";
    let simulation = simf_netlist::simulate(&simf_netlist::parse(source).unwrap()).unwrap();
    let dir = std::env::temp_dir().join(format!("simf-simr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("all.simr");
    simf_io::write_results_file(&simulation.clone().into_results("all"), &path).unwrap();
    let opened = Waves::open(&path).unwrap();
    let shown = Waves::from_simulation(&simulation, "all.simr");
    assert_eq!(opened.plots, shown.plots);
    assert_eq!(opened.path.as_deref(), Some(path.as_path()));

    let kinds: Vec<_> = opened.plots.iter().map(|p| (p.kind, p.log_axis)).collect();
    assert_eq!(
        kinds,
        [
            (PlotKind::OperatingPoint, false),
            (PlotKind::Transient, false),
            (PlotKind::Ac, true),
            (PlotKind::Sweep, true),
            (PlotKind::OperatingPoint, false),
            (PlotKind::OperatingPoint, false),
        ]
    );
    for plot in &opened.plots {
        let labels: Vec<&str> = plot.runs.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["r=1000", "r=3000"], "{}", plot.name);
        assert_eq!(plot.problem, None);
    }
    let noise = &opened.plots[3];
    assert_eq!(noise.axis.unit, "Hz");
    assert_eq!(
        noise.signals[noise.signal("V(onoise)").unwrap()].unit,
        "V/√Hz"
    );
    let value = |plot: usize, run: usize, signal: &str| {
        let plot = &opened.plots[plot];
        let s = plot
            .signal(signal)
            .unwrap_or_else(|| panic!("{signal}: {:?}", plot.signals));
        plot.runs[run].tables()[0].y(s)[0]
    };
    assert!((value(4, 0, "Transfer_function") - 0.5).abs() < 1e-12);
    assert!((value(4, 1, "Transfer_function") - 0.25).abs() < 1e-12);
    // Half of 2 V, then a quarter.
    assert_eq!(opened.plots[5].name, "Fourier of V(out) at 1 kHz");
    assert!((value(5, 0, "harmonic 1 (1 kHz)") - 1.0).abs() < 1e-4);
    assert!((value(5, 1, "harmonic 1 (1 kHz)") - 0.5).abs() < 1e-4);
    assert!(value(5, 0, "total harmonic distortion").abs() < 1e-2);

    // A damaged one says so.
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.pop();
    std::fs::write(&path, &bytes).unwrap();
    let e = Waves::open(&path).unwrap_err();
    assert!(e.contains("damaged"), "{e}");
    std::fs::remove_dir_all(dir).unwrap();
}
