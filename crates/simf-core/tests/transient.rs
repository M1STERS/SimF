//! Transient analysis checked against closed-form solutions.

use std::f64::consts::PI;

use simf_core::elements::{
    Capacitor, CurrentSource, Inductor, MutualInductance, Resistor, VoltageSource,
};
use simf_core::waveform::{Pulse, Sine, SourceValue, Waveform};
use simf_core::{
    Circuit, Dataset, DcSweep, IntegrationMethod, NodeId, SimError, SimOptions, Simulator,
    Transient,
};

const GND: NodeId = NodeId::GROUND;

fn signal<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| panic!("no signal {name}"))
        .values
}

fn time(ds: &Dataset) -> &[f64] {
    &ds.axis
        .as_ref()
        .expect("a transient has a time axis")
        .values
}

fn with_method(method: IntegrationMethod) -> SimOptions {
    SimOptions {
        method,
        ..SimOptions::default()
    }
}

/// `V1 in 0 <dc>; R1 in out <r>; C1 out 0 <c>`.
fn rc(r: f64, c: f64, source: SourceValue) -> Circuit {
    let mut circuit = Circuit::new();
    let (input, out) = (circuit.node("in"), circuit.node("out"));
    circuit
        .add_device(VoltageSource::with_value("V1", input, GND, source).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, out, r).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", out, GND, c).unwrap())
        .unwrap();
    circuit
}

fn uic(tstop: f64, tmax: f64) -> Transient {
    Transient {
        tmax: Some(tmax),
        uic: true,
        ..Transient::new(0.0, tstop)
    }
}

/// Largest |simulated - expected| over the dataset.
fn max_error(ds: &Dataset, name: &str, expected: impl Fn(f64) -> f64) -> f64 {
    time(ds)
        .iter()
        .zip(signal(ds, name))
        .map(|(&t, &v)| (v - expected(t)).abs())
        .fold(0.0, f64::max)
}

#[test]
fn rc_charging_matches_the_exponential_with_every_method() {
    let tau = 1e-3;
    for method in [
        IntegrationMethod::Trapezoidal,
        IntegrationMethod::Gear2,
        IntegrationMethod::BackwardEuler,
    ] {
        let mut sim =
            Simulator::with_options(rc(1e3, 1e-6, SourceValue::dc(1.0)), with_method(method))
                .unwrap();
        let ds = sim.transient(&uic(5e-3, 50e-6)).unwrap();
        assert_eq!(*time(&ds).last().unwrap(), 5e-3);
        let error = max_error(&ds, "V(out)", |t| 1.0 - (-t / tau).exp());
        let limit = if method == IntegrationMethod::BackwardEuler {
            2e-2
        } else {
            2e-3
        };
        assert!(error < limit, "{method:?}: max error {error}");
        // The capacitor current is the resistor current.
        let (ic, ir) = (signal(&ds, "I(C1)"), signal(&ds, "I(R1)"));
        for (a, b) in ic.iter().zip(ir).skip(1) {
            assert!((a - b).abs() < 1e-9, "{method:?}: I(C1) {a} vs I(R1) {b}");
        }
    }
}

#[test]
fn integration_methods_converge_at_their_order() {
    let tau = 1e-3;
    let exact = 1.0 - (-1.0f64).exp();
    for (method, expected_ratio) in [
        (IntegrationMethod::BackwardEuler, 2.0),
        (IntegrationMethod::Trapezoidal, 4.0),
        (IntegrationMethod::Gear2, 4.0),
    ] {
        let errors: Vec<f64> = [100.0, 200.0, 400.0]
            .iter()
            .map(|&n| {
                let mut sim = Simulator::with_options(
                    rc(1e3, 1e-6, SourceValue::dc(1.0)),
                    with_method(method),
                )
                .unwrap();
                let spec = Transient {
                    fixed_step: true,
                    ..uic(tau, tau / n)
                };
                let ds = sim.transient(&spec).unwrap();
                assert_eq!(time(&ds).len(), n as usize + 1);
                (signal(&ds, "V(out)").last().unwrap() - exact).abs()
            })
            .collect();
        for pair in errors.windows(2) {
            let ratio = pair[0] / pair[1];
            assert!(
                (ratio - expected_ratio).abs() < 0.25 * expected_ratio,
                "{method:?}: errors {errors:?}, ratio {ratio}"
            );
        }
    }
}

#[test]
fn adaptive_steps_are_accurate_with_few_points() {
    let mut sim = Simulator::new(rc(1e3, 1e-6, SourceValue::dc(1.0))).unwrap();
    let ds = sim
        .transient(&Transient {
            uic: true,
            ..Transient::new(0.0, 10e-3)
        })
        .unwrap();
    let error = max_error(&ds, "V(out)", |t| 1.0 - (-t / 1e-3).exp());
    assert!(error < 5e-3, "max error {error}");
    assert!(time(&ds).len() < 200, "{} points", time(&ds).len());
}

/// SPICE3's first step (`dctran.c`): `min(tstop/100, tstep)/10`, at most `tmax`, at
/// most a tenth of `tstop/50` and of the gap to the first breakpoint, and then divided
/// by 10 because it is the first time point. A `tstep` of 0 leaves its term out.
#[test]
fn the_first_step_is_spice3s() {
    let step = |tran: Transient, source: SourceValue| {
        let mut sim = Simulator::new(rc(1e3, 1e-9, source)).unwrap();
        let ds = sim.transient(&tran).unwrap();
        time(&ds)[1]
    };
    let dc = || SourceValue::dc(1.0);
    let cases = [
        // tstep/10 = 1e-7 is the smallest term.
        (step(Transient::new(1e-6, 1e-3), dc()), 1e-8),
        // No tstep: tstop/1000 = 1e-6.
        (step(Transient::new(0.0, 1e-3), dc()), 1e-7),
        // A pulse starting at 1 us: a tenth of the gap, 1e-7.
        (
            step(
                Transient::new(0.0, 1e-3),
                SourceValue::waveform(Waveform::Pulse(Pulse {
                    v1: 0.0,
                    v2: 1.0,
                    delay: 1e-6,
                    rise: 1e-7,
                    fall: 1e-7,
                    width: 1e-4,
                    period: 1e-3,
                    cycles: None,
                })),
            ),
            1e-8,
        ),
        // tmax = 1e-8 is below every other term.
        (
            step(
                Transient {
                    tmax: Some(1e-8),
                    ..Transient::new(0.0, 1e-3)
                },
                dc(),
            ),
            1e-9,
        ),
    ];
    for (k, (got, expected)) in cases.into_iter().enumerate() {
        assert!(
            (got - expected).abs() <= 1e-12 * expected,
            "case {k}: first step {got:e}, expected {expected:e}"
        );
    }
}

#[test]
fn pulse_corners_are_time_points() {
    let pulse = Waveform::Pulse(Pulse {
        v1: 0.0,
        v2: 1.0,
        delay: 1e-3,
        rise: 1e-6,
        fall: 1e-6,
        width: 2e-3,
        period: 5e-3,
        cycles: None,
    });
    let mut sim = Simulator::new(rc(1e3, 1e-6, SourceValue::waveform(pulse))).unwrap();
    let ds = sim.transient(&Transient::new(0.0, 8e-3)).unwrap();
    let times = time(&ds);
    for corner in [1e-3, 1.001e-3, 3.001e-3, 3.002e-3, 6e-3, 6.001e-3] {
        assert!(
            times.iter().any(|&t| (t - corner).abs() < 1e-15),
            "no time point at {corner}"
        );
    }
    assert!(times.windows(2).all(|w| w[1] > w[0]));
    // Before the pulse the circuit is at rest; at the end of the first pulse the
    // capacitor has charged for 2 ms (plus half the edge) through 1 ms.
    let v = signal(&ds, "V(out)");
    let at = |t: f64| v[times.iter().position(|&x| (x - t).abs() < 1e-15).unwrap()];
    assert_eq!(at(1e-3), 0.0);
    let expected = 1.0 - (-(2e-3 + 0.5e-6) / 1e-3f64).exp();
    assert!((at(3.001e-3) - expected).abs() < 2e-3);
}

#[test]
fn trapezoidal_does_not_ring_after_a_corner() {
    // A ramp applied straight across a capacitor: the current is C·slope during the
    // ramps and exactly zero in between. Without a Backward Euler step after each
    // corner, the trapezoidal rule would make it alternate between ±C·slope forever.
    let c = 1e-6;
    let pulse = Waveform::Pulse(Pulse {
        v1: 0.0,
        v2: 1.0,
        delay: 1e-4,
        rise: 1e-5,
        fall: 1e-5,
        width: 2e-4,
        period: f64::INFINITY,
        cycles: None,
    });
    let mut circuit = Circuit::new();
    let a = circuit.node("a");
    circuit
        .add_device(VoltageSource::with_value("V1", a, GND, SourceValue::waveform(pulse)).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", a, GND, c).unwrap())
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();
    let ds = sim
        .transient(&Transient {
            tmax: Some(5e-5),
            ..Transient::new(0.0, 1e-3)
        })
        .unwrap();
    let slope_current = c * 1.0 / 1e-5;
    for (&t, &i) in time(&ds).iter().zip(signal(&ds, "I(C1)")) {
        let on_rise = t > 1e-4 && t <= 1.1e-4;
        let on_fall = t > 3.1e-4 && t <= 3.2e-4;
        let expected = if on_rise {
            slope_current
        } else if on_fall {
            -slope_current
        } else {
            0.0
        };
        assert!(
            (i - expected).abs() < 1e-6 * slope_current,
            "t = {t}: I(C1) = {i}, expected {expected}"
        );
    }
}

#[test]
fn lc_tank_keeps_its_energy_with_trapezoidal() {
    // C charged to 1 V, ideal L: v = cos(ω0·t).
    let (l, c): (f64, f64) = (1e-3, 1e-6);
    let w0 = 1.0 / (l * c).sqrt();
    let mut circuit = Circuit::new();
    let a = circuit.node("a");
    circuit
        .add_device(Capacitor::new("C1", a, GND, c).unwrap())
        .unwrap();
    circuit
        .add_device(Inductor::new("L1", a, GND, l).unwrap())
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();
    let period = 2.0 * PI / w0;
    let ds = sim
        .transient(&Transient {
            initial_voltages: vec![("a".into(), 1.0)],
            ..uic(10.0 * period, period / 200.0)
        })
        .unwrap();
    // The trapezoidal rule only shifts the phase, by about ω0·t·(ω0·h)²/12: 5.2e-3 rad
    // after 10 periods at 200 steps per period.
    let error = max_error(&ds, "V(a)", |t| (w0 * t).cos());
    assert!(error < 6e-3, "max deviation from cos(ω0·t): {error}");
    // Energy ½CV² + ½LI² stays at its initial value.
    let initial = 0.5 * c;
    for (v, i) in signal(&ds, "V(a)").iter().zip(signal(&ds, "I(L1)")) {
        let energy = 0.5 * c * v * v + 0.5 * l * i * i;
        assert!((energy - initial).abs() < 1e-3 * initial, "energy {energy}");
    }
}

#[test]
fn transformer_secondary_follows_the_turns_ratio() {
    let (l1, l2, k) = (1e-3, 4e-3, 0.9);
    let sine = Waveform::Sine(Sine {
        offset: 0.0,
        amplitude: 1.0,
        frequency: 1e3,
        delay: 0.0,
        damping: 0.0,
        phase: 0.0,
        cycles: None,
    });
    let mut circuit = Circuit::new();
    let (input, a, b) = (circuit.node("in"), circuit.node("a"), circuit.node("b"));
    circuit
        .add_device(
            VoltageSource::with_value("V1", input, GND, SourceValue::waveform(sine)).unwrap(),
        )
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, a, 10.0).unwrap())
        .unwrap();
    circuit
        .add_device(Inductor::new("L1", a, GND, l1).unwrap())
        .unwrap();
    circuit
        .add_device(Inductor::new("L2", b, GND, l2).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R2", b, GND, 1e9).unwrap())
        .unwrap();
    circuit
        .add_device(
            MutualInductance::new("K1", vec![("L1".into(), l1), ("L2".into(), l2)], k).unwrap(),
        )
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();
    let ds = sim
        .transient(&Transient {
            tmax: Some(1e-6),
            ..Transient::new(0.0, 3e-3)
        })
        .unwrap();
    let ratio = k * (l2 / l1).sqrt();
    let (va, vb) = (signal(&ds, "V(a)"), signal(&ds, "V(b)"));
    let peak = va.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    for (a, b) in va.iter().zip(vb) {
        assert!(
            (b - ratio * a).abs() < 1e-6 * peak,
            "V(b) {b} vs {}",
            ratio * a
        );
    }
}

#[test]
fn coupling_needs_existing_inductors() {
    let mut circuit = rc(1e3, 1e-6, SourceValue::dc(1.0));
    circuit
        .add_device(
            MutualInductance::new("K1", vec![("L1".into(), 1e-3), ("L9".into(), 1e-3)], 0.5)
                .unwrap(),
        )
        .unwrap();
    let err = Simulator::new(circuit).unwrap_err();
    assert!(err.to_string().contains("`L1` is not an inductor"), "{err}");
    assert!(MutualInductance::new("K1", vec![("L1".into(), 1e-3)], 0.5).is_err());
    assert!(
        MutualInductance::new("K1", vec![("L1".into(), 1e-3), ("l1".into(), 1e-3)], 0.5).is_err()
    );
    assert!(
        MutualInductance::new("K1", vec![("L1".into(), 1e-3), ("L2".into(), 1e-3)], 1.5).is_err()
    );
}

#[test]
fn dc_treats_capacitors_as_open_and_inductors_as_shorts() {
    let mut circuit = rc(1e3, 1e-6, SourceValue::dc(10.0));
    let b = circuit.node("b");
    let out = circuit.find_node("out").unwrap();
    circuit
        .add_device(
            Inductor::new("L1", out, b, 1e-3)
                .unwrap()
                .with_series_resistance(1e3)
                .unwrap(),
        )
        .unwrap();
    circuit
        .add_device(Inductor::new("L2", b, GND, 1e-3).unwrap())
        .unwrap();
    let op = Simulator::new(circuit).unwrap().op().unwrap();
    let v = |name: &str| signal(&op, name)[0];
    // 10 V across R1 + Rser(L1) = 2 kΩ; L2 is a short.
    assert!((v("V(out)") - 5.0).abs() < 1e-9);
    assert!(v("V(b)").abs() < 1e-12);
    assert!((v("I(L2)") - 5e-3).abs() < 1e-12);
    // A capacitor is open at DC: no current at all.
    assert_eq!(v("I(C1)"), 0.0);
}

#[test]
fn ideal_inductors_in_parallel_are_a_voltage_loop() {
    let mut circuit = rc(1e3, 1e-6, SourceValue::dc(1.0));
    let out = circuit.find_node("out").unwrap();
    for name in ["L1", "L2"] {
        circuit
            .add_device(Inductor::new(name, out, GND, 1e-3).unwrap())
            .unwrap();
    }
    assert!(matches!(
        Simulator::new(circuit),
        Err(SimError::VoltageLoop { device, .. }) if device == "L2"
    ));
}

/// 10 V across 1 F and 3 F in series: the node `mid` between them only capacitors
/// connect.
fn series_capacitors() -> Circuit {
    let mut circuit = Circuit::new();
    let (input, mid) = (circuit.node("in"), circuit.node("mid"));
    circuit
        .add_device(VoltageSource::new("V1", input, GND, 10.0).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", input, mid, 1.0).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C2", mid, GND, 3.0).unwrap())
        .unwrap();
    circuit
}

#[test]
fn nodes_only_capacitors_reach_have_no_dc_solution() {
    let mut sim = Simulator::new(series_capacitors()).unwrap();
    let no_dc_path = |result: Result<Dataset, SimError>| matches!(result, Err(SimError::NoDcPath { nodes }) if nodes == ["mid"]);
    assert!(no_dc_path(sim.op()));
    assert!(no_dc_path(sim.dc_sweep(&DcSweep {
        source: "V1".into(),
        start: 0.0,
        stop: 1.0,
        step: 1.0,
    })));
    // The operating point that starts a transient is a DC solution too.
    assert!(no_dc_path(sim.transient(&Transient::new(0.0, 1e-3))));
    let message = SimError::NoDcPath {
        nodes: vec!["mid".into()],
    }
    .to_string();
    assert!(
        message.contains("`mid`") && message.contains("uic"),
        "{message}"
    );
}

#[test]
fn nodes_only_capacitors_reach_work_with_uic() {
    // Both capacitors start empty, so they take the same charge: V(mid) = 10·C1/(C1+C2).
    let mut sim = Simulator::new(series_capacitors()).unwrap();
    let ds = sim.transient(&uic(1e-3, 10e-6)).unwrap();
    for &v in &signal(&ds, "V(mid)")[1..] {
        assert!((v - 2.5).abs() < 1e-9, "V(mid) = {v}");
    }
}

#[test]
fn rshunt_ties_every_node_to_ground() {
    let options = SimOptions {
        rshunt: Some(1e9),
        ..SimOptions::default()
    };
    let op = Simulator::with_options(series_capacitors(), options)
        .unwrap()
        .op()
        .unwrap();
    assert_eq!(signal(&op, "V(mid)")[0], 0.0);
    // The source drives 10 V into the 1 GΩ shunt at `in`.
    assert!((signal(&op, "I(V1)")[0] + 1e-8).abs() < 1e-20);

    for ohms in [0.0, -1.0, f64::NAN] {
        let options = SimOptions {
            rshunt: Some(ohms),
            ..SimOptions::default()
        };
        assert!(matches!(
            Simulator::with_options(series_capacitors(), options),
            Err(SimError::InvalidOption { .. })
        ));
    }
}

#[test]
fn node_reached_only_through_current_sources_is_still_an_error() {
    let mut circuit = Circuit::new();
    let a = circuit.node("a");
    circuit
        .add_device(CurrentSource::new("I1", GND, a, 1e-3).unwrap())
        .unwrap();
    assert!(matches!(
        Simulator::new(circuit),
        Err(SimError::FloatingNodes { .. })
    ));
}

#[test]
fn dot_ic_holds_the_node_during_the_operating_point() {
    let mut sim = Simulator::new(rc(1e3, 1e-6, SourceValue::dc(5.0))).unwrap();
    let ds = sim
        .transient(&Transient {
            tmax: Some(5e-6),
            initial_voltages: vec![("out".into(), 2.0)],
            ..Transient::new(0.0, 5e-3)
        })
        .unwrap();
    assert_eq!(signal(&ds, "V(out)")[0], 2.0);
    assert!((signal(&ds, "I(R1)")[0] - 3e-3).abs() < 1e-15);
    let error = max_error(&ds, "V(out)", |t| 5.0 - 3.0 * (-t / 1e-3).exp());
    assert!(error < 1e-4, "max error {error}");
}

#[test]
fn capacitor_ic_applies_only_with_uic() {
    let mut circuit = Circuit::new();
    let (input, out) = (circuit.node("in"), circuit.node("out"));
    circuit
        .add_device(VoltageSource::new("V1", input, GND, 5.0).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, out, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(
            Capacitor::new("C1", out, GND, 1e-6)
                .unwrap()
                .with_initial_voltage(2.0)
                .unwrap(),
        )
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();

    // Without uic, ic= is ignored: the transient starts from the operating point.
    let ds = sim
        .transient(&Transient {
            tmax: Some(5e-6),
            ..Transient::new(0.0, 5e-3)
        })
        .unwrap();
    for &v in signal(&ds, "V(out)") {
        assert!((v - 5.0).abs() < 1e-12, "V(out) = {v}");
    }

    // With uic it starts from 2 V. The t = 0 point is the start vector, where only `.ic`
    // sets node voltages, so it is skipped.
    let ds = sim.transient(&uic(5e-3, 5e-6)).unwrap();
    let error = time(&ds)
        .iter()
        .zip(signal(&ds, "V(out)"))
        .skip(1)
        .map(|(&t, &v)| (v - (5.0 - 3.0 * (-t / 1e-3).exp())).abs())
        .fold(0.0, f64::max);
    assert!(error < 1e-4, "max error after t = 0: {error}");
}

#[test]
fn inductor_initial_current() {
    // L with ic = 1 mA, fed from 5 V through 1 kΩ: i(t) = 5 mA - 4 mA·e^(-t/τ), with
    // τ = L/R = 1 µs.
    let build = || {
        let mut circuit = Circuit::new();
        let (input, a) = (circuit.node("in"), circuit.node("a"));
        circuit
            .add_device(VoltageSource::new("V1", input, GND, 5.0).unwrap())
            .unwrap();
        circuit
            .add_device(Resistor::new("R1", input, a, 1e3).unwrap())
            .unwrap();
        circuit
            .add_device(
                Inductor::new("L1", a, GND, 1e-3)
                    .unwrap()
                    .with_initial_current(1e-3)
                    .unwrap(),
            )
            .unwrap();
        circuit
    };
    let mut sim = Simulator::new(build()).unwrap();
    let ds = sim.transient(&uic(5e-6, 10e-9)).unwrap();
    assert_eq!(signal(&ds, "I(L1)")[0], 1e-3);
    let expected = |t: f64| 5e-3 - 4e-3 * (-t / 1e-6).exp();
    let error = max_error(&ds, "I(L1)", expected);
    assert!(error < 5e-6, "max error {error}");

    // Without uic, ic= is ignored: the operating point gives 5 mA, which stays.
    let ds = sim
        .transient(&Transient {
            tmax: Some(10e-9),
            ..Transient::new(0.0, 5e-6)
        })
        .unwrap();
    for &i in signal(&ds, "I(L1)") {
        assert!((i - 5e-3).abs() < 1e-15, "I(L1) = {i}");
    }
}

#[test]
fn tstart_drops_earlier_points() {
    let mut sim = Simulator::new(rc(1e3, 1e-6, SourceValue::dc(1.0))).unwrap();
    let ds = sim
        .transient(&Transient {
            tstart: 2e-3,
            ..uic(5e-3, 10e-6)
        })
        .unwrap();
    assert_eq!(time(&ds)[0], 2e-3);
    assert!((signal(&ds, "V(out)")[0] - (1.0 - (-2.0f64).exp())).abs() < 1e-4);
}

#[test]
fn invalid_transients_are_rejected() {
    let mut sim = Simulator::new(rc(1e3, 1e-6, SourceValue::dc(1.0))).unwrap();
    for spec in [
        Transient::new(0.0, 0.0),
        Transient::new(-1.0, 1.0),
        Transient {
            tstart: 2.0,
            ..Transient::new(0.0, 1.0)
        },
        Transient {
            tmax: Some(0.0),
            ..Transient::new(0.0, 1.0)
        },
    ] {
        assert!(
            matches!(sim.transient(&spec), Err(SimError::InvalidTransient(_))),
            "{spec:?}"
        );
    }
    let spec = Transient {
        initial_voltages: vec![("nowhere".into(), 1.0)],
        ..Transient::new(0.0, 1.0)
    };
    assert_eq!(
        sim.transient(&spec).unwrap_err(),
        SimError::UnknownNode("nowhere".into())
    );
}
