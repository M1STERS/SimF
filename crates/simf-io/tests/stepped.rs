//! Stepped plots: the runs of a `.step`, one after the other in one plot, as LTspice
//! writes them.

// `runs()` is a list of point ranges, and a plot with one run is a list of one range.
#![allow(clippy::single_range_in_vec_init)]

use std::path::Path;

use simf_io::{RawData, RawPlot, RawVariable, read_raw, read_raw_file, write_raw};

fn fixture(name: &str) -> RawPlot {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    read_raw_file(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .remove(0)
}

fn variable(name: &str, kind: &str) -> RawVariable {
    RawVariable {
        name: name.into(),
        kind: kind.into(),
    }
}

/// A transient plot whose time runs from 0 to `points - 1` and whose `V(out)` is
/// `offset` plus the time.
fn transient(points: usize, offset: f64) -> RawPlot {
    let time: Vec<f64> = (0..points).map(|p| p as f64).collect();
    let out = time.iter().map(|t| t + offset).collect();
    RawPlot {
        title: "t".into(),
        date: String::new(),
        plotname: "Transient Analysis".into(),
        flags: vec!["real".into(), "forward".into()],
        command: "SimF".into(),
        variables: vec![variable("time", "time"), variable("V(out)", "voltage")],
        data: RawData::Real(vec![time, out]),
    }
}

#[test]
fn a_plot_without_steps_is_one_run() {
    let plot = fixture("tran_double.raw");
    assert!(!plot.has_flag("stepped"));
    assert_eq!(plot.runs(), [0..plot.points()]);
}

#[test]
fn an_ltspice_stepped_transient_splits_into_its_runs() {
    let plot = fixture("stepped_tran.raw");
    assert!(plot.has_flag("stepped"));
    let runs = plot.runs();
    assert_eq!(runs.len(), 5);
    assert_eq!(runs[0].start, 0);
    assert_eq!(runs[4].end, plot.points());
    let time = plot.real("time").unwrap();
    for (k, run) in runs.iter().enumerate() {
        assert_eq!(time[run.start], 0.0, "run {k}");
        assert!((time[run.end - 1] - 2e-3).abs() < 1e-12, "run {k}");
        if k > 0 {
            assert_eq!(runs[k - 1].end, run.start);
        }
    }
    // R1 grows from run to run, so the output charges ever more slowly.
    let out = plot.real("V(out)").unwrap();
    let ends: Vec<f64> = runs.iter().map(|r| out[r.end - 1]).collect();
    assert!(ends.windows(2).all(|w| w[0] > w[1]), "{ends:?}");
}

#[test]
fn an_ltspice_stepped_operating_point_has_the_first_step_as_its_first_column() {
    let plot = fixture("stepped_op.raw");
    assert_eq!(plot.plotname, "Operating Point");
    assert_eq!(plot.variables[0], variable("ra", "param"));
    assert_eq!(plot.real("ra").unwrap(), [1e3, 2e3, 1e3, 2e3, 1e3, 2e3]);
    // The runs are those of the other step, rb = 10, 20 and 30.
    assert_eq!(plot.runs(), [0..2, 2..4, 4..6]);
}

#[test]
fn runs_join_into_a_stepped_plot_that_reads_back() {
    let joined = RawPlot::stepped(vec![transient(3, 0.0), transient(5, 10.0)]).unwrap();
    assert!(joined.has_flag("stepped"));
    assert_eq!(joined.points(), 8);
    let mut bytes = Vec::new();
    write_raw(&joined, &mut bytes).unwrap();
    let back = read_raw(&bytes).unwrap().remove(0);
    assert!(back.has_flag("stepped"));
    assert_eq!(back.runs(), [0..3, 3..8]);
    assert_eq!(
        back.real("V(out)").unwrap(),
        [0.0, 1.0, 2.0, 10.0, 11.0, 12.0, 13.0, 14.0]
    );
}

#[test]
fn a_single_run_still_becomes_a_stepped_plot() {
    // As LTspice does for a `.step` with one value.
    let joined = RawPlot::stepped(vec![transient(3, 0.0)]).unwrap();
    assert!(joined.has_flag("stepped"));
    assert_eq!(joined.runs(), [0..3]);
}

#[test]
fn only_plots_of_the_same_variables_join() {
    let mut other = transient(3, 0.0);
    other.variables[1].name = "V(in)".into();
    let error = RawPlot::stepped(vec![transient(3, 0.0), other]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid raw file: the runs of a stepped plot must have the same variables"
    );
    assert!(RawPlot::stepped(Vec::new()).is_err());
}

#[test]
fn a_first_column_is_put_before_the_others() {
    let op = |v: f64| RawPlot {
        title: "t".into(),
        date: String::new(),
        plotname: "Operating Point".into(),
        flags: vec!["real".into()],
        command: "SimF".into(),
        variables: vec![variable("V(out)", "voltage")],
        data: RawData::Real(vec![vec![v]]),
    };
    let joined = RawPlot::stepped(vec![op(0.5), op(0.75)])
        .unwrap()
        .with_first_column(variable("r", "param"), vec![1e3, 3e3]);
    assert_eq!(joined.variables[0], variable("r", "param"));
    assert_eq!(joined.real("r").unwrap(), [1e3, 3e3]);
    assert_eq!(joined.real("V(out)").unwrap(), [0.5, 0.75]);
    // Like LTspice's, it is one run: its first column does not come back to 1k.
    assert_eq!(joined.runs(), [0..2]);
}
