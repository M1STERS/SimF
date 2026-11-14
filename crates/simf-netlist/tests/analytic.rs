//! Circuits of `tests/circuits` with closed-form solutions, against those solutions: RC,
//! RL, RLC and LC transients, a diode's equation, and AC transfer functions.

use std::f64::consts::PI;

/// The ideal step equivalent to the sources' 1 ns edge starting at 1 µs: for circuits
/// much slower than the edge, a ramp response is the step response delayed by half the
/// ramp.
const STEP_AT: f64 = 1e-6 + 0.5e-9;

/// The folder of the test circuit `case`.
fn circuit_dir(case: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/circuits")
        .join(case)
}

/// A waveform: time points and values.
struct Wave {
    time: Vec<f64>,
    values: Vec<f64>,
}

fn simf(case: &str, signal: &str) -> Wave {
    let dir = circuit_dir(case);
    let netlist = simf_netlist::parse_file(dir.join("circuit.cir")).unwrap();
    let dataset = simf_netlist::simulate(&netlist)
        .unwrap()
        .runs
        .remove(0)
        .datasets
        .remove(0);
    Wave {
        time: dataset.axis.unwrap().values,
        values: dataset
            .signals
            .into_iter()
            .find(|s| s.name.eq_ignore_ascii_case(signal))
            .unwrap_or_else(|| panic!("{case}: SimF has no {signal}"))
            .values,
    }
}

/// Largest error against `exact`, as a fraction of the waveform's range, over the points
/// with t ≥ `from`.
fn error(wave: &Wave, exact: &impl Fn(f64) -> f64, from: f64) -> f64 {
    let points = || {
        wave.time
            .iter()
            .zip(&wave.values)
            .filter(move |(t, _)| **t >= from)
    };
    let (lo, hi) = points().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (_, &v)| {
        (lo.min(v), hi.max(v))
    });
    points()
        .map(|(&t, &v)| (v - exact(t)).abs())
        .fold(0.0, f64::max)
        / (hi - lo)
}

/// Checks SimF against `exact` for `signal` of `case`.
fn check(case: &str, signal: &str, exact: impl Fn(f64) -> f64, from: f64, limit: f64) {
    let ours = error(&simf(case, signal), &exact, from);
    println!("{case:<26} {signal:<7} SimF {ours:.2e} of range");
    assert!(ours < limit, "{case}: SimF is {ours:.3e} of the range off");
}

/// Series RLC (L = 1 mH, C = 1 µF) driven by a 1 V step: the capacitor voltage.
fn rlc_step(r: f64) -> impl Fn(f64) -> f64 {
    let (l, c): (f64, f64) = (1e-3, 1e-6);
    let alpha = r / (2.0 * l);
    let w0 = 1.0 / (l * c).sqrt();
    move |t: f64| {
        let t = t - STEP_AT;
        if t <= 0.0 {
            return 0.0;
        }
        let d = alpha * alpha - w0 * w0;
        if d.abs() < 1e-6 * w0 * w0 {
            1.0 - (-alpha * t).exp() * (1.0 + alpha * t)
        } else if d < 0.0 {
            let wd = (-d).sqrt();
            1.0 - (-alpha * t).exp() * ((wd * t).cos() + alpha / wd * (wd * t).sin())
        } else {
            let (s1, s2) = (-alpha + d.sqrt(), -alpha - d.sqrt());
            1.0 + (s2 * (s1 * t).exp() - s1 * (s2 * t).exp()) / (s1 - s2)
        }
    }
}

#[test]
fn rc_step() {
    let exact = |t: f64| {
        if t <= STEP_AT {
            0.0
        } else {
            1.0 - (-(t - STEP_AT) / 1e-3).exp()
        }
    };
    check("tran_rc_step", "V(out)", exact, 0.0, 1e-6);
}

#[test]
fn rl_step() {
    let exact = |t: f64| {
        if t <= STEP_AT {
            0.0
        } else {
            1e-2 * (1.0 - (-(t - STEP_AT) / 100e-6).exp())
        }
    };
    check("tran_rl_step", "I(L1)", exact, 0.0, 5e-6);
}

#[test]
fn capacitor_initial_voltage_with_uic() {
    // C1 starts at its ic= of 2 V and charges towards 5 V through 1 kΩ (τ = 1 ms). The
    // point at t = 0 is skipped: under uic it is not a solution.
    let exact = |t: f64| 5.0 - 3.0 * (-t / 1e-3).exp();
    check("tran_capacitor_ic", "V(out)", exact, 1e-15, 1e-5);
}

#[test]
fn inductor_initial_current_with_uic() {
    // L1 starts at its ic= of 1 mA and rises towards 5 mA (τ = L/R = 1 µs).
    let exact = |t: f64| 5e-3 - 4e-3 * (-t / 1e-6).exp();
    check("tran_inductor_ic", "I(L1)", exact, 1e-15, 1e-5);
}

#[test]
fn rlc_underdamped() {
    check("tran_rlc_underdamped", "V(b)", rlc_step(10.0), 0.0, 3e-5);
    check("tran_rlc_gear", "V(b)", rlc_step(10.0), 0.0, 1e-4);
}

#[test]
fn rlc_critically_damped() {
    check(
        "tran_rlc_critical",
        "V(b)",
        rlc_step(63.24555320336759),
        0.0,
        1e-5,
    );
}

#[test]
fn rlc_overdamped() {
    check("tran_rlc_overdamped", "V(b)", rlc_step(200.0), 0.0, 1e-5);
}

#[test]
fn lc_tank() {
    let w0 = 1.0 / (1e-3 * 1e-6f64).sqrt();
    // Under uic the point at t = 0 is not a solution.
    check("tran_lc_tank", "V(a)", |t: f64| (w0 * t).cos(), 1e-15, 1e-4);
    // Ten full periods: the waveform must still be a cosine of the right frequency.
    let period = 2.0 * PI / w0;
    assert!(simf("tran_lc_tank", "V(a)").time.last().unwrap() / period > 10.0);
}

#[test]
fn diode_follows_its_equation() {
    // Every forward point of the diode sweep against I = IS·(e^(Vd/(N·Vt)) - 1) + gmin·Vd,
    // with Vd = V(a) - I·RS: they agree to the Newton tolerance.
    let (is, n, rs, gmin) = (2.52e-9, 1.752, 0.568, 1e-12);
    let vt = simf_devices::constants::THERMAL_VOLTAGE;
    let worst = |v: &[f64], i: &[f64]| {
        v.iter()
            .zip(i)
            .filter(|(_, i)| **i > 1e-6)
            .map(|(&v, &i)| {
                let vd = v - i * rs;
                let exact = is * ((vd / (n * vt)).exp() - 1.0) + gmin * vd;
                (i - exact).abs() / i
            })
            .fold(0.0, f64::max)
    };
    let ours = worst(
        &simf("diode_dc_sweep", "V(a)").values,
        &simf("diode_dc_sweep", "I(D1)").values,
    );
    println!("diode_dc_sweep: SimF {ours:.2e} relative to the diode equation");
    assert!(ours < 1e-7, "SimF is {ours:.3e} off the diode equation");
}

/// Checks `signal` of an AC case against its transfer function `exact(s)`, with
/// `s = j·2π·f`. Panics unless it stays within `limit`, relative to the exact value at
/// every frequency, and prints the worst error.
fn check_ac(
    case: &str,
    signal: &str,
    // The sweep the circuit asks for: its first frequency, the ratio of a step, the points.
    (start, ratio, points): (f64, f64, usize),
    exact: impl Fn(simf_core::Complex64) -> simf_core::Complex64,
    limit: f64,
) {
    use simf_core::Complex64;

    let dir = circuit_dir(case);
    let netlist = simf_netlist::parse_file(dir.join("circuit.cir")).unwrap();
    let dataset = simf_netlist::simulate(&netlist)
        .unwrap()
        .runs
        .remove(0)
        .datasets
        .remove(0);
    let ours = dataset
        .signal(signal)
        .unwrap_or_else(|| panic!("{case}: SimF has no {signal}"));
    let frequency = &dataset.axis.as_ref().unwrap().values;
    assert_eq!(frequency.len(), points, "{case}");
    for (k, &f) in frequency.iter().enumerate() {
        let asked = start * ratio.powi(i32::try_from(k).unwrap());
        assert!(
            (f - asked).abs() <= 1e-12 * asked,
            "{case}: {f} Hz, not {asked}"
        );
    }

    let mut worst = 0.0f64;
    for (point, &f) in frequency.iter().enumerate() {
        let expected = exact(Complex64::new(0.0, 2.0 * PI * f));
        worst = worst.max((ours.complex(point) - expected).norm() / expected.norm());
    }
    println!("{case:<26} {signal:<7} SimF {worst:.2e} relative");
    assert!(worst < limit, "{case}: SimF is {worst:.3e} off");
}

#[test]
fn ac_rc_low_pass() {
    // V(out)/V(in) = 1/(1 + s·R·C), and the source's current is -s·C·V(out).
    // `.ac dec 10 1 1Meg`: six decades.
    let sweep = (1.0, 10f64.powf(0.1), 61);
    let (r, c) = (1e3, 1e-6);
    let h = move |s: simf_core::Complex64| (s * r * c + 1.0).inv();
    check_ac("ac_rc_lowpass", "V(out)", sweep, h, 1e-12);
    check_ac(
        "ac_rc_lowpass",
        "I(V1)",
        sweep,
        move |s| -s * c * h(s),
        1e-12,
    );
}

#[test]
fn ac_series_rlc() {
    // 2 V across Rser + s·L + 1/(s·C) + R; the output is the voltage of R.
    // `.ac oct 12 500 64k`: seven octaves.
    let sweep = (500.0, 2f64.powf(1.0 / 12.0), 85);
    let (r, l, c, rser) = (10.0, 1e-3, 1e-6, 2.0);
    let current = move |s: simf_core::Complex64| (s * l + (s * c).inv() + (r + rser)).inv() * 2.0;
    check_ac("ac_rlc_bandpass", "I(L1)", sweep, current, 1e-12);
    check_ac(
        "ac_rlc_bandpass",
        "V(b)",
        sweep,
        move |s| current(s) * r,
        1e-12,
    );
}
