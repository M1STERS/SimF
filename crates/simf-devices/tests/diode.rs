//! Diode circuits checked against the diode equation and closed-form solutions.

use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::waveform::{
    Function, FunctionSettings, PiecewiseLinear, Pulse, Shape, Sine, SourceValue, Waveform,
};
use simf_core::{Circuit, Dataset, DcStrategy, NodeId, SimError, SimOptions, Simulator, Transient};
use simf_devices::constants::THERMAL_VOLTAGE;
use simf_devices::{Diode, DiodeModel};

const GND: NodeId = NodeId::GROUND;
const GMIN: f64 = 1e-12;

fn value(ds: &Dataset, name: &str) -> f64 {
    ds.signal(name)
        .unwrap_or_else(|| panic!("no signal {name}"))
        .values[0]
}

/// `V1 in 0 <volts>; R1 in a <ohms>; D1 a 0 <model>`.
fn resistor_and_diode(volts: f64, ohms: f64, model: DiodeModel) -> Circuit {
    let mut circuit = Circuit::new();
    let (input, a) = (circuit.node("in"), circuit.node("a"));
    circuit
        .add_device(VoltageSource::new("V1", input, GND, volts).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, a, ohms).unwrap())
        .unwrap();
    circuit
        .add_device(Diode::new("D1", a, GND, model, 1.0).unwrap())
        .unwrap();
    circuit
}

/// The diode equation, with gmin in parallel.
fn diode_current(model: &DiodeModel, vd: f64) -> f64 {
    model.is * ((vd / (model.n * THERMAL_VOLTAGE)).exp() - 1.0) + GMIN * vd
}

#[test]
fn forward_bias_satisfies_the_diode_equation() {
    for (volts, n) in [(5.0, 1.0), (0.3, 1.0), (100.0, 1.0), (5.0, 1.8)] {
        let model = DiodeModel {
            is: 2.5e-9,
            n,
            ..DiodeModel::default()
        };
        let op = Simulator::new(resistor_and_diode(volts, 1e3, model.clone()))
            .unwrap()
            .op()
            .unwrap();
        let (vd, i) = (value(&op, "V(a)"), value(&op, "I(D1)"));
        // The diode equation at the solved voltage, and KCL through the resistor to the
        // accuracy Newton stops at (reltol = 1e-3 on the last change leaves an error far
        // below that, about 1e-8 here).
        assert!((i - (volts - vd) / 1e3).abs() < 1e-6 * i.abs(), "{volts} V");
        let exact = diode_current(&model, vd);
        assert!(
            (i - exact).abs() < 1e-6 * exact.abs(),
            "{volts} V: {i} vs {exact}"
        );
    }
}

#[test]
fn reverse_bias_draws_only_leakage() {
    let model = DiodeModel::default();
    let op = Simulator::new(resistor_and_diode(-5.0, 1e3, model))
        .unwrap()
        .op()
        .unwrap();
    // SPICE3's reverse current: -IS·(1 + (3·Vt/(e·V))³), plus gmin·V.
    let vd = value(&op, "V(a)");
    let arg = (3.0 * THERMAL_VOLTAGE / (vd * std::f64::consts::E)).powi(3);
    let expected = -1e-14 * (1.0 + arg) + GMIN * vd;
    assert!((value(&op, "I(D1)") - expected).abs() < 1e-20);
    assert!((vd + 5.0).abs() < 1e-8);
}

#[test]
fn series_resistance_equals_an_external_resistor() {
    let model = DiodeModel {
        is: 1e-12,
        rs: 10.0,
        ..DiodeModel::default()
    };
    let with_rs = Simulator::new(resistor_and_diode(5.0, 1e3, model.clone()))
        .unwrap()
        .op()
        .unwrap();
    // The same with RS as a separate resistor.
    let explicit = DiodeModel { rs: 0.0, ..model };
    let mut circuit = Circuit::new();
    let (input, a, k) = (circuit.node("in"), circuit.node("a"), circuit.node("k"));
    circuit
        .add_device(VoltageSource::new("V1", input, GND, 5.0).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, a, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("RS", a, k, 10.0).unwrap())
        .unwrap();
    circuit
        .add_device(Diode::new("D1", k, GND, explicit, 1.0).unwrap())
        .unwrap();
    let reference = Simulator::new(circuit).unwrap().op().unwrap();
    for name in ["V(a)", "I(D1)", "I(V1)"] {
        let (a, b) = (value(&with_rs, name), value(&reference, name));
        assert!((a - b).abs() < 1e-12 * b.abs(), "{name}: {a} vs {b}");
    }
    // The internal node is not reported.
    assert!(with_rs.signal("V(D1#0)").is_none());
}

#[test]
fn area_scales_the_currents() {
    let model = DiodeModel {
        is: 1e-12,
        rs: 2.0,
        ..DiodeModel::default()
    };
    let mut circuit = Circuit::new();
    let a = circuit.node("a");
    circuit
        .add_device(VoltageSource::new("V1", a, GND, 0.6).unwrap())
        .unwrap();
    circuit
        .add_device(Diode::new("D1", a, GND, model.clone(), 3.0).unwrap())
        .unwrap();
    let triple = Simulator::new(circuit).unwrap().op().unwrap();
    // Three diodes in parallel carry the same current.
    let mut circuit = Circuit::new();
    let a = circuit.node("a");
    circuit
        .add_device(VoltageSource::new("V1", a, GND, 0.6).unwrap())
        .unwrap();
    for name in ["D1", "D2", "D3"] {
        circuit
            .add_device(Diode::new(name, a, GND, model.clone(), 1.0).unwrap())
            .unwrap();
    }
    let three = Simulator::new(circuit).unwrap().op().unwrap();
    let (one, all) = (value(&triple, "I(V1)"), value(&three, "I(V1)"));
    // gmin is per device, so three devices have three times as much: negligible here.
    assert!((one - all).abs() < 1e-9 * all.abs(), "{one} vs {all}");
}

#[test]
fn breakdown_holds_the_zener_voltage() {
    let model = DiodeModel {
        bv: Some(5.1),
        ibv: 5e-3,
        ..DiodeModel::default()
    };
    // 12 V through 1 kΩ into a reverse-biased 5.1 V zener.
    let op = Simulator::new(resistor_and_diode(-12.0, 1e3, model))
        .unwrap()
        .op()
        .unwrap();
    let vd = value(&op, "V(a)");
    let i = value(&op, "I(D1)");
    assert!((i - (-12.0 - vd) / 1e3).abs() < 1e-6 * i.abs());
    // About 6.9 mA flows, a bit more than IBV, so the voltage is a little beyond -BV.
    assert!(vd < -5.1 && vd > -5.2, "{vd}");
    // At exactly -BV the current is IBV.
    let mut circuit = Circuit::new();
    let a = circuit.node("a");
    circuit
        .add_device(VoltageSource::new("V1", a, GND, -5.1).unwrap())
        .unwrap();
    circuit
        .add_device(
            Diode::new(
                "D1",
                a,
                GND,
                DiodeModel {
                    bv: Some(5.1),
                    ibv: 5e-3,
                    ..DiodeModel::default()
                },
                1.0,
            )
            .unwrap(),
        )
        .unwrap();
    let op = Simulator::new(circuit).unwrap().op().unwrap();
    assert!((value(&op, "I(D1)") + 5e-3).abs() < 1e-11);
}

/// Solves `resistor_and_diode` with at most `iterations` Newton iterations per solve,
/// checks the result against an unrestricted solve, and says which strategy worked.
fn solve_with_few_iterations(volts: f64, ohms: f64, iterations: usize) -> DcStrategy {
    let model = DiodeModel {
        is: 1e-16,
        ..DiodeModel::default()
    };
    let mut sim = Simulator::new(resistor_and_diode(volts, ohms, model.clone())).unwrap();
    let reference = sim.op().unwrap();
    assert_eq!(sim.last_dc_strategy(), Some(DcStrategy::Newton));
    let options = SimOptions {
        dc_max_iterations: iterations,
        ..SimOptions::default()
    };
    let mut sim = Simulator::with_options(resistor_and_diode(volts, ohms, model), options).unwrap();
    let op = sim.op().unwrap();
    for name in ["V(a)", "I(D1)"] {
        let (a, b) = (value(&op, name), value(&reference, name));
        assert!((a - b).abs() < 1e-6 * b.abs(), "{name}: {a} vs {b}");
    }
    sim.last_dc_strategy().unwrap()
}

#[test]
fn hard_circuits_converge_with_gmin_and_source_stepping() {
    // A steep diode (IS = 1e-16) driven by 50 V. Plain Newton needs 6 iterations from
    // its junction start; with fewer allowed, the stepping aids still get there,
    // because each of their stages starts close to its own solution.
    //
    // Through 1 MΩ, the first gmin stage (1e-2 S from every node to ground) is nearly
    // linear and easy, so gmin stepping succeeds.
    assert_eq!(
        solve_with_few_iterations(50.0, 1e6, 6),
        DcStrategy::GminStepping
    );
    // Through 1 Ω, 1e-2 S changes nothing and gmin stepping fails like plain Newton,
    // but source stepping succeeds: from 0 V, every 5 V step is easy.
    assert_eq!(
        solve_with_few_iterations(50.0, 1.0, 4),
        DcStrategy::SourceStepping
    );

    // With a single iteration nothing can converge, and the error says what was tried.
    let model = DiodeModel {
        is: 1e-16,
        ..DiodeModel::default()
    };
    let options = SimOptions {
        dc_max_iterations: 1,
        ..SimOptions::default()
    };
    let err = Simulator::with_options(resistor_and_diode(50.0, 1.0, model), options)
        .unwrap()
        .op()
        .unwrap_err();
    assert!(
        matches!(&err, SimError::NoConvergence { analysis, .. } if analysis.contains("gmin and source stepping")),
        "{err}"
    );
}

#[test]
fn nodesets_guide_the_solution_but_do_not_hold_it() {
    let model = DiodeModel::default();
    let reference = Simulator::new(resistor_and_diode(5.0, 1e3, model.clone()))
        .unwrap()
        .op()
        .unwrap();
    let mut sim = Simulator::new(resistor_and_diode(5.0, 1e3, model)).unwrap();
    sim.set_nodesets(&[("a".into(), 3.0)]).unwrap();
    let op = sim.op().unwrap();
    let (a, b) = (value(&op, "V(a)"), value(&reference, "V(a)"));
    assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    assert!(matches!(
        sim.set_nodesets(&[("nowhere".into(), 1.0)]),
        Err(SimError::UnknownNode(_))
    ));
}

#[test]
fn dc_sweep_crosses_from_reverse_to_forward() {
    let model = DiodeModel {
        is: 1e-12,
        n: 1.5,
        ..DiodeModel::default()
    };
    let mut sim = Simulator::new(resistor_and_diode(0.0, 100.0, model.clone())).unwrap();
    let sweep = sim
        .dc_sweep(&simf_core::DcSweep {
            source: "V1".into(),
            start: -2.0,
            stop: 5.0,
            step: 0.05,
        })
        .unwrap();
    let vd = &sweep.signal("V(a)").unwrap().values;
    let i = &sweep.signal("I(D1)").unwrap().values;
    for (&v, &current) in vd.iter().zip(i) {
        let exact = diode_current(&model, v);
        // Reverse bias uses SPICE3's cubic approximation, where the current is about -IS.
        if v > 0.0 {
            assert!((current - exact).abs() < 1e-6 * exact.abs() + 1e-15, "{v}");
        } else {
            assert!(
                current < 0.0 && current > -2e-12 + GMIN * v,
                "{v}: {current}"
            );
        }
    }
}

#[test]
fn reverse_biased_junction_capacitance_charges_like_a_capacitor() {
    // With M = 0 the depletion capacitance is the constant CJO. Reverse biased, the
    // diode is a 1 nF capacitor: stepping the source from -1 V to -2 V through 1 kΩ
    // moves V(a) with τ = 1 µs.
    let model = DiodeModel {
        is: 1e-20,
        cjo: 1e-9,
        m: 0.0,
        ..DiodeModel::default()
    };
    let step = SourceValue {
        dc: None,
        waveform: Some(Waveform::Pulse(Pulse {
            v1: -1.0,
            v2: -2.0,
            delay: 1e-6,
            rise: 1e-9,
            fall: 1e-9,
            width: 1.0,
            period: f64::INFINITY,
            cycles: None,
        })),
        ac: None,
    };
    let mut circuit = Circuit::new();
    let (input, a) = (circuit.node("in"), circuit.node("a"));
    circuit
        .add_device(VoltageSource::with_value("V1", input, GND, step).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, a, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(Diode::new("D1", a, GND, model, 1.0).unwrap())
        .unwrap();
    let ds = Simulator::new(circuit)
        .unwrap()
        .transient(&Transient {
            tmax: Some(20e-9),
            ..Transient::new(0.0, 6e-6)
        })
        .unwrap();
    let time = &ds.axis.as_ref().unwrap().values;
    let v = &ds.signal("V(a)").unwrap().values;
    let step_at = 1e-6 + 0.5e-9;
    let worst = time
        .iter()
        .zip(v)
        .map(|(&t, &v)| {
            let exact = if t <= step_at {
                -1.0
            } else {
                -2.0 + (-(t - step_at) / 1e-6).exp()
            };
            (v - exact).abs()
        })
        .fold(0.0, f64::max);
    assert!(worst < 2e-3, "max error {worst}");
}

#[test]
fn a_capacitor_and_diode_peak_detector_holds_the_peak() {
    // A sine through a diode into a capacitor with no load: the capacitor charges to
    // the peak minus the diode drop and stays there.
    let model = DiodeModel {
        is: 1e-14,
        cjo: 2e-12,
        tt: 10e-9,
        ..DiodeModel::default()
    };
    let sine = SourceValue {
        dc: None,
        waveform: Some(Waveform::Sine(simf_core::waveform::Sine {
            offset: 0.0,
            amplitude: 5.0,
            frequency: 1e3,
            delay: 0.0,
            damping: 0.0,
            phase: 0.0,
            cycles: None,
        })),
        ac: None,
    };
    let mut circuit = Circuit::new();
    let (input, out) = (circuit.node("in"), circuit.node("out"));
    circuit
        .add_device(VoltageSource::with_value("V1", input, GND, sine).unwrap())
        .unwrap();
    circuit
        .add_device(Diode::new("D1", input, out, model, 1.0).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", out, GND, 1e-6).unwrap())
        .unwrap();
    let ds = Simulator::new(circuit)
        .unwrap()
        .transient(&Transient {
            tmax: Some(2e-6),
            ..Transient::new(0.0, 3e-3)
        })
        .unwrap();
    let out = &ds.signal("V(out)").unwrap().values;
    let last = *out.last().unwrap();
    // A diode drop of 0.5 to 0.8 V below the 5 V peak, and no droop.
    assert!(last > 4.2 && last < 4.5, "{last}");
    let max = out.iter().copied().fold(f64::MIN, f64::max);
    assert!(max - last < 1e-3, "droop {}", max - last);
}

#[test]
fn evaluating_the_diode_is_timed_apart_from_writing_the_matrix() {
    let mut simulator =
        Simulator::new(resistor_and_diode(5.0, 1e3, DiodeModel::default())).unwrap();
    simulator.op().unwrap();
    let stats = *simulator.stats();
    assert!(stats.newton_iterations > 1, "{stats:?}");
    assert!(
        stats.linearize_time > std::time::Duration::ZERO,
        "{stats:?}"
    );
    assert!(stats.load_time > std::time::Duration::ZERO, "{stats:?}");
}

/// An LED (1.9 V when lit) through 330 Ω from a source of `wave`, no capacitance: its
/// voltage follows the source at once, however short the step.
fn led(wave: Waveform) -> Simulator {
    let mut c = Circuit::new();
    let (input, a) = (c.node("in"), c.node("a"));
    c.add_device(VoltageSource::with_value("V1", input, GND, SourceValue::waveform(wave)).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", input, a, 330.0).unwrap())
        .unwrap();
    let model = DiodeModel {
        is: 1e-20,
        n: 2.0,
        ..DiodeModel::default()
    };
    c.add_device(Diode::new("D1", a, GND, model, 1.0).unwrap())
        .unwrap();
    Simulator::new(c).unwrap()
}

fn is_lit(ds: &Dataset, k: usize) -> bool {
    (1.7..2.3).contains(&ds.signal("V(a)").unwrap().values[k])
}

fn steady(value: f64) -> Waveform {
    Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, value)],
    })
}

fn square(offset: f64) -> FunctionSettings {
    FunctionSettings {
        shape: Shape::Square,
        frequency: 1e3,
        amplitude: 0.1,
        offset,
        duty: 0.5,
        symmetry: 0.5,
        rise: 0.0,
    }
}

#[test]
fn an_led_without_capacitance_follows_a_sources_jump() {
    let pulse = Pulse {
        v1: 0.0,
        v2: 3.3,
        delay: 10e-6,
        rise: 0.0,
        fall: 0.0,
        width: f64::INFINITY,
        period: f64::INFINITY,
        cycles: None,
    };
    let pwl = PiecewiseLinear {
        points: vec![(0.0, 0.0), (10e-6, 0.0), (10e-6, 3.3)],
    };
    // (A square from 0 V to 3.3 V, lit in its first half.)
    let generator = FunctionSettings {
        amplitude: 3.3,
        frequency: 50e3,
        ..square(1.65)
    };
    for (wave, until) in [
        (Waveform::Pulse(pulse), 50e-6),
        (Waveform::PiecewiseLinear(pwl), 50e-6),
        (Waveform::Function(Function::new(generator)), 65e-6),
    ] {
        let mut sim = led(wave.clone());
        let ds = sim
            .transient(&Transient::new(0.0, until))
            .unwrap_or_else(|e| panic!("{wave:?}: {e}"));
        let points = ds.axis.as_ref().unwrap().values.len();
        assert!(is_lit(&ds, points - 1), "{wave:?}");
        assert!((0..points).any(|k| !is_lit(&ds, k)), "{wave:?}");
        assert_eq!(sim.stats().rejected_steps, 0, "{wave:?}");
    }
}

#[test]
fn an_led_without_capacitance_is_lit_from_the_start_of_a_uic_run() {
    let mut sim = led(steady(3.3));
    let ds = sim
        .transient(&Transient {
            uic: true,
            ..Transient::new(0.0, 1e-3)
        })
        .unwrap();
    let points = ds.axis.as_ref().unwrap().values.len();
    assert!(is_lit(&ds, points - 1));
    assert_eq!(sim.stats().rejected_steps, 0);
}

#[test]
fn an_led_without_capacitance_is_lit_by_a_live_change_of_its_source() {
    // A generator's offset raised, and points added to a PWL that jump at once.
    for retuned in [true, false] {
        let mut sim = led(if retuned {
            Waveform::Function(Function::new(square(0.0)))
        } else {
            steady(0.0)
        });
        let mut run = sim.begin_transient(&Transient::new(0.0, 5e-3)).unwrap();
        // (Between two corners of the square.)
        sim.advance(&mut run, 0.2e-3).unwrap();
        assert!(!is_lit(&run.take_points(), 1));
        if retuned {
            sim.retune(&mut run, "V1", &square(3.3)).unwrap();
        } else {
            let at = run.time() + 1e-4;
            sim.append_waveform(&mut run, "V1", &[(at, 0.0), (at, 3.3)])
                .unwrap();
        }
        sim.advance(&mut run, 5e-3)
            .unwrap_or_else(|e| panic!("retuned {retuned}: {e}"));
        let ds = run.take_points();
        let points = ds.axis.as_ref().unwrap().values.len();
        assert!(is_lit(&ds, points - 1), "retuned {retuned}");
        assert_eq!(sim.stats().rejected_steps, 0, "retuned {retuned}");
    }
}

#[test]
fn only_a_jump_gets_more_iterations() {
    // Steps too long for a sine: Newton's few iterations do not reach the LED's
    // voltage, and the step is cut, which does make the change smaller here.
    let sine = Sine {
        offset: 0.0,
        amplitude: 3.3,
        frequency: 1e3,
        delay: 0.0,
        damping: 0.0,
        phase: 0.0,
        cycles: None,
    };
    let mut sim = led(Waveform::Sine(sine));
    sim.transient(&Transient {
        tmax: Some(0.2e-3),
        ..Transient::new(0.0, 10e-3)
    })
    .unwrap();
    let rejected = sim.stats().rejected_steps;
    assert!(rejected > 5, "{rejected}");
}
