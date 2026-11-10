//! Reads raw files in the format LTspice writes and checks their values against circuit theory.

use std::path::Path;

use simf_io::{RawPlot, read_raw_file};

fn fixture(name: &str) -> RawPlot {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let mut plots = read_raw_file(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(plots.len(), 1, "LTspice writes one plot per file");
    plots.remove(0)
}

fn assert_rel(actual: f64, expected: f64, rel: f64) {
    assert!(
        (actual - expected).abs() <= rel * expected.abs(),
        "expected {expected}, got {actual} (rel tol {rel})"
    );
}

#[test]
fn operating_point_in_single_precision() {
    let plot = fixture("op_single.raw");
    assert_eq!(plot.plotname, "Operating Point");
    assert!(!plot.has_flag("double"));
    assert_eq!(plot.points(), 1);
    // f32 storage keeps about 7 significant digits.
    assert_rel(plot.real("V(out)").unwrap()[0], 20.0 / 3.0, 1e-6);
    assert_rel(plot.real("I(V1)").unwrap()[0], -10.0 / 3e3, 1e-6);
    assert_eq!(plot.title, "op_single.cir");
}

fn check_rc_step(plot: &RawPlot, rel: f64) {
    assert_eq!(plot.plotname, "Transient Analysis");
    let time = plot.real("time").unwrap();
    let v_out = plot.real("V(out)").unwrap();
    assert_eq!(time[0], 0.0);
    assert!(time.windows(2).all(|w| w[1] > w[0]), "time must increase");
    assert_rel(*time.last().unwrap(), 5e-3, 1e-12);
    // RC = 1 ms; after the 1 ns edge the output follows 1 - exp(-t/RC).
    for (&t, &v) in time.iter().zip(v_out).filter(|(t, _)| **t > 1e-4) {
        let expected = 1.0 - (-(t - 1e-9) / 1e-3).exp();
        assert_rel(v, expected, rel);
    }
}

#[test]
fn transient_in_single_precision() {
    let plot = fixture("tran_single.raw");
    assert!(!plot.has_flag("double"));
    check_rc_step(&plot, 1e-3);
}

#[test]
fn transient_in_double_precision() {
    let plot = fixture("tran_double.raw");
    assert!(plot.has_flag("double"));
    check_rc_step(&plot, 1e-3);
}

#[test]
fn ac_sweep_is_complex() {
    let plot = fixture("ac_complex.raw");
    assert_eq!(plot.plotname, "AC Analysis");
    let frequency = plot.complex("frequency").unwrap();
    let v_out = plot.complex("V(out)").unwrap();
    assert_eq!(
        frequency.len(),
        51,
        "10 points per decade from 1 Hz to 100 kHz"
    );
    assert_rel(frequency[0].re, 1.0, 1e-12);
    assert_rel(frequency[50].re, 1e5, 1e-9);
    for (f, v) in frequency.iter().zip(v_out) {
        assert_eq!(f.im, 0.0);
        // First-order low-pass: H = 1 / (1 + jωRC).
        let w_rc = 2.0 * std::f64::consts::PI * f.re * 1e-3;
        let expected = num_complex::Complex64::new(1.0, w_rc).inv();
        assert!(
            (v - expected).norm() <= 1e-9 * expected.norm(),
            "f = {}: {v} vs {expected}",
            f.re
        );
    }
}
