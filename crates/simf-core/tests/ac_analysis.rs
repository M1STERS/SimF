//! AC analyses checked against closed-form phasor solutions.

use std::f64::consts::TAU;

use simf_core::elements::{
    Capacitor, Cccs, Ccvs, CurrentSource, Inductor, MutualInductance, PolyInputs, PolyOutput,
    PolySource, Resistor, Vccs, Vcvs, VoltageSource,
};
use simf_core::waveform::SourceValue;
use simf_core::{
    AcScale, AcSweep, AnalysisKind, Circuit, Complex64, Dataset, NodeId, SignalKind, SimError,
    SimOptions, Simulator, SolverKind,
};

const GND: NodeId = NodeId::GROUND;
const J: Complex64 = Complex64::new(0.0, 1.0);

fn decades(points: usize, start: f64, stop: f64) -> AcSweep {
    AcSweep {
        scale: AcScale::Decade,
        points,
        start,
        stop,
    }
}

/// A sweep with the single frequency `f`.
fn at(f: f64) -> AcSweep {
    AcSweep {
        scale: AcScale::Linear,
        points: 1,
        start: f,
        stop: f,
    }
}

fn phasor(ds: &Dataset, name: &str, point: usize) -> Complex64 {
    let signal = ds
        .signal(name)
        .unwrap_or_else(|| panic!("no signal {name}"));
    assert!(signal.is_complex(), "{name} should be complex");
    signal.complex(point)
}

fn assert_close(actual: Complex64, expected: Complex64) {
    let tolerance = 1e-15 + 1e-12 * expected.norm();
    assert!(
        (actual - expected).norm() <= tolerance,
        "expected {expected}, got {actual}"
    );
}

fn ac_source(name: &str, p: NodeId, dc: f64, magnitude: f64, phase: f64) -> VoltageSource {
    VoltageSource::with_value(name, p, GND, SourceValue::dc(dc).with_ac(magnitude, phase)).unwrap()
}

fn real(v: f64) -> Complex64 {
    Complex64::new(v, 0.0)
}

#[test]
fn rc_low_pass_follows_its_transfer_function() {
    let (r, c) = (1e3, 1e-6);
    let mut circuit = Circuit::new();
    let (input, out) = (circuit.node("in"), circuit.node("out"));
    // The DC value sets the operating point only; the AC value is the stimulus.
    circuit
        .add_device(ac_source("V1", input, 5.0, 1.0, 0.0))
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, out, r).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", out, GND, c).unwrap())
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();
    let ds = sim.ac(&decades(5, 1.0, 1e6)).unwrap();

    assert_eq!(ds.analysis, AnalysisKind::Ac);
    let axis = ds.axis.as_ref().unwrap();
    assert_eq!(
        (axis.name.as_str(), axis.kind),
        ("frequency", SignalKind::Frequency)
    );
    assert!(!axis.is_complex());
    assert_eq!(ds.len(), 31);
    for (point, &f) in axis.values.iter().enumerate() {
        let s = J * TAU * f;
        let h = (real(1.0) + s * r * c).inv();
        assert_close(phasor(&ds, "V(in)", point), real(1.0));
        assert_close(phasor(&ds, "V(out)", point), h);
        // The same current flows through R1 and C1, and back through the source.
        let i = s * c * h;
        assert_close(phasor(&ds, "I(R1)", point), i);
        assert_close(phasor(&ds, "I(C1)", point), i);
        assert_close(phasor(&ds, "I(V1)", point), -i);
    }
    // At the corner frequency the output is 1/√2 at -45 degrees.
    let corner = sim.ac(&at(1.0 / (TAU * r * c))).unwrap();
    let out = phasor(&corner, "V(out)", 0);
    assert!((out.norm() - 0.5f64.sqrt()).abs() < 1e-12, "{out}");
    assert!((out.arg().to_degrees() + 45.0).abs() < 1e-10, "{out}");

    // Other analyses still give real signals.
    let op = sim.op().unwrap();
    assert!(!op.signal("V(out)").unwrap().is_complex());
    assert_eq!(op.signal("V(out)").unwrap().values, vec![5.0]);
}

#[test]
fn series_rlc_resonates() {
    let (r, l, c, rser) = (10.0, 1e-3, 1e-6, 2.0);
    let mut circuit = Circuit::new();
    let (input, a, b) = (circuit.node("in"), circuit.node("a"), circuit.node("b"));
    circuit
        .add_device(ac_source("V1", input, 0.0, 2.0, 0.0))
        .unwrap();
    circuit
        .add_device(
            Inductor::new("L1", input, a, l)
                .unwrap()
                .with_series_resistance(rser)
                .unwrap(),
        )
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", a, b, c).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", b, GND, r).unwrap())
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();

    let f0 = 1.0 / (TAU * (l * c).sqrt());
    for f in [f0 / 10.0, f0, 3.0 * f0] {
        let ds = sim.ac(&at(f)).unwrap();
        let s = J * TAU * f;
        let i = real(2.0) / (real(r + rser) + s * l + (s * c).inv());
        assert_close(phasor(&ds, "I(L1)", 0), i);
        assert_close(phasor(&ds, "I(C1)", 0), i);
        assert_close(phasor(&ds, "V(b)", 0), i * r);
        assert_close(phasor(&ds, "V(a)", 0), real(2.0) - i * (real(rser) + s * l));
    }
    // At resonance the reactances cancel: the current is V/(R + Rser), in phase.
    let ds = sim.ac(&at(f0)).unwrap();
    let i = phasor(&ds, "I(R1)", 0);
    assert!((i - real(2.0 / (r + rser))).norm() < 1e-12, "{i}");
}

#[test]
fn coupled_inductors_transfer_the_signal() {
    let (r1, r2, l1, l2, k) = (50.0, 200.0, 1e-3, 4e-3, 0.95);
    let mut circuit = Circuit::new();
    let (input, p, s) = (circuit.node("in"), circuit.node("p"), circuit.node("s"));
    circuit
        .add_device(ac_source("V1", input, 0.0, 1.0, 0.0))
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, p, r1).unwrap())
        .unwrap();
    circuit
        .add_device(Inductor::new("L1", p, GND, l1).unwrap())
        .unwrap();
    circuit
        .add_device(Inductor::new("L2", s, GND, l2).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R2", s, GND, r2).unwrap())
        .unwrap();
    circuit
        .add_device(
            MutualInductance::new("K1", vec![("L1".into(), l1), ("L2".into(), l2)], k).unwrap(),
        )
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();

    let m = k * (l1 * l2).sqrt();
    for f in [1e3, 20e3, 1e6] {
        let ds = sim.ac(&at(f)).unwrap();
        let s = J * TAU * f;
        // (R1 + sL1)·I1 + sM·I2 = V and sM·I1 + (R2 + sL2)·I2 = 0.
        let (z1, z2, zm) = (real(r1) + s * l1, real(r2) + s * l2, s * m);
        let det = z1 * z2 - zm * zm;
        let (i1, i2) = (z2 / det, -zm / det);
        assert_close(phasor(&ds, "I(L1)", 0), i1);
        assert_close(phasor(&ds, "I(L2)", 0), i2);
        assert_close(phasor(&ds, "V(s)", 0), -i2 * r2);
    }
}

#[test]
fn current_sources_have_a_magnitude_and_a_phase() {
    let (r, c) = (2e3, 100e-9);
    let mut circuit = Circuit::new();
    let a = circuit.node("a");
    // A positive current flows through the source into its second node.
    let value = SourceValue::dc(1e-3).with_ac(2e-3, 30.0);
    circuit
        .add_device(CurrentSource::with_value("I1", GND, a, value).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", a, GND, r).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", a, GND, c).unwrap())
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();
    let f = 1e3;
    let ds = sim.ac(&at(f)).unwrap();
    let i = Complex64::from_polar(2e-3, 30f64.to_radians());
    let v = i / (real(1.0 / r) + J * TAU * f * c);
    assert_close(phasor(&ds, "I(I1)", 0), i);
    assert_close(phasor(&ds, "V(a)", 0), v);
    assert_close(phasor(&ds, "I(R1)", 0), v / r);
    assert_close(phasor(&ds, "I(C1)", 0), v * J * TAU * f * c);
}

#[test]
fn a_source_without_an_ac_value_is_zero() {
    // V2 has only a DC value: in AC it is a short, so the divider sees ground there.
    // I1 has only a DC value: in AC it is open.
    let mut circuit = Circuit::new();
    let (input, mid, top) = (circuit.node("in"), circuit.node("mid"), circuit.node("top"));
    circuit
        .add_device(ac_source("V1", input, 1.0, 3.0, 0.0))
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, mid, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R2", mid, top, 2e3).unwrap())
        .unwrap();
    circuit
        .add_device(VoltageSource::new("V2", top, GND, 9.0).unwrap())
        .unwrap();
    circuit
        .add_device(CurrentSource::new("I1", GND, mid, 1e-3).unwrap())
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();
    let ds = sim.ac(&at(50.0)).unwrap();
    assert_close(phasor(&ds, "V(top)", 0), real(0.0));
    assert_close(phasor(&ds, "V(mid)", 0), real(2.0));
    assert_close(phasor(&ds, "I(I1)", 0), real(0.0));
    assert_close(phasor(&ds, "I(V2)", 0), real(1e-3));
}

#[test]
fn controlled_sources_carry_phasors() {
    let (r, c) = (1e3, 1e-6);
    let mut circuit = Circuit::new();
    let nodes = ["in", "x", "e", "g", "f", "h"].map(|n| circuit.node(n));
    let [input, x, e, g, f, h] = nodes;
    circuit
        .add_device(ac_source("V1", input, 0.0, 1.0, 0.0))
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, x, r).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", x, GND, c).unwrap())
        .unwrap();
    circuit
        .add_device(Vcvs::new("E1", (e, GND), (x, GND), 4.0).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("RE", e, GND, 1e3).unwrap())
        .unwrap();
    // G1 pushes gm·V(x) out of `g`, through the source, to ground.
    circuit
        .add_device(Vccs::new("G1", (g, GND), (x, GND), 2e-3).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("RG", g, GND, 500.0).unwrap())
        .unwrap();
    circuit
        .add_device(Cccs::new("F1", (f, GND), "V1", 3.0).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("RF", f, GND, 100.0).unwrap())
        .unwrap();
    circuit
        .add_device(Ccvs::new("H1", (h, GND), "V1", 250.0).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("RH", h, GND, 1e3).unwrap())
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();
    let freq = 300.0;
    let ds = sim.ac(&at(freq)).unwrap();

    let s = J * TAU * freq;
    let vx = (real(1.0) + s * r * c).inv();
    let iv1 = -(real(1.0) - vx) / r;
    assert_close(phasor(&ds, "V(x)", 0), vx);
    assert_close(phasor(&ds, "V(e)", 0), vx * 4.0);
    assert_close(phasor(&ds, "I(E1)", 0), -vx * 4.0 / 1e3);
    assert_close(phasor(&ds, "I(G1)", 0), vx * 2e-3);
    assert_close(phasor(&ds, "V(g)", 0), -vx * 2e-3 * 500.0);
    assert_close(phasor(&ds, "I(F1)", 0), iv1 * 3.0);
    assert_close(phasor(&ds, "V(f)", 0), -iv1 * 3.0 * 100.0);
    assert_close(phasor(&ds, "V(h)", 0), iv1 * 250.0);
    assert_close(phasor(&ds, "I(H1)", 0), -iv1 * 250.0 / 1e3);
}

#[test]
fn polynomial_sources_use_their_slopes_at_the_operating_point() {
    // G1 = V(a)·V(b), with the operating point V(a) = 2 V and V(b) = 3 V: a small
    // signal on `a` is multiplied by 3 and one on `b` by 2.
    let mut circuit = Circuit::new();
    let (a, b, out, sum) = (
        circuit.node("a"),
        circuit.node("b"),
        circuit.node("out"),
        circuit.node("sum"),
    );
    circuit
        .add_device(ac_source("VA", a, 2.0, 1.0, 0.0))
        .unwrap();
    circuit
        .add_device(ac_source("VB", b, 3.0, 0.5, 90.0))
        .unwrap();
    let product = [0.0, 0.0, 0.0, 0.0, 1.0];
    circuit
        .add_device(
            PolySource::new(
                "G1",
                (GND, out),
                PolyOutput::Current,
                PolyInputs::Voltages(vec![(a, GND), (b, GND)]),
                &product,
            )
            .unwrap(),
        )
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", out, GND, 10.0).unwrap())
        .unwrap();
    // E1 = 1 + 2·V(a) - V(b): linear, so the constant does not reach the AC result.
    circuit
        .add_device(
            PolySource::new(
                "E1",
                (sum, GND),
                PolyOutput::Voltage,
                PolyInputs::Voltages(vec![(a, GND), (b, GND)]),
                &[1.0, 2.0, -1.0],
            )
            .unwrap(),
        )
        .unwrap();
    circuit
        .add_device(Resistor::new("R2", sum, GND, 1e3).unwrap())
        .unwrap();
    let mut sim = Simulator::new(circuit).unwrap();
    let op = sim.op().unwrap();
    assert!((op.signal("V(out)").unwrap().values[0] - 60.0).abs() < 1e-9);

    let ds = sim.ac(&at(1e3)).unwrap();
    let (va, vb) = (real(1.0), J * 0.5);
    let i = va * 3.0 + vb * 2.0;
    assert_close(phasor(&ds, "I(G1)", 0), i);
    assert_close(phasor(&ds, "V(out)", 0), i * 10.0);
    let e = va * 2.0 - vb;
    assert_close(phasor(&ds, "V(sum)", 0), e);
    assert_close(phasor(&ds, "I(E1)", 0), -e / 1e3);
}

#[test]
fn ac_needs_an_operating_point_and_a_valid_sweep() {
    // The node between two capacitors has no DC solution.
    let series_capacitors = |options: SimOptions| {
        let mut circuit = Circuit::new();
        let (input, mid) = (circuit.node("in"), circuit.node("mid"));
        circuit
            .add_device(ac_source("V1", input, 0.0, 1.0, 0.0))
            .unwrap();
        circuit
            .add_device(Capacitor::new("C1", input, mid, 1e-6).unwrap())
            .unwrap();
        circuit
            .add_device(Capacitor::new("C2", mid, GND, 3e-6).unwrap())
            .unwrap();
        Simulator::with_options(circuit, options).unwrap()
    };
    let error = series_capacitors(SimOptions::default())
        .ac(&at(1e3))
        .unwrap_err();
    assert!(
        matches!(&error, SimError::NoDcPath { nodes } if nodes == &["mid".to_string()]),
        "{error}"
    );
    // With `rshunt` there is one, and the shunt is part of the small-signal circuit.
    let rshunt = 1e9;
    let mut sim = series_capacitors(SimOptions {
        rshunt: Some(rshunt),
        ..SimOptions::default()
    });
    let f = 1e3;
    let ds = sim.ac(&at(f)).unwrap();
    let s = J * TAU * f;
    let expected = s * 1e-6 / (s * 4e-6 + 1.0 / rshunt);
    assert_close(phasor(&ds, "V(mid)", 0), expected);

    let error = sim.ac(&decades(10, 0.0, 1e3)).unwrap_err();
    assert!(matches!(error, SimError::InvalidSweep(_)), "{error}");
}

/// A lossless resonator driven at its resonance: no finite voltage carries the current.
/// The default solver hands such a matrix to the sparse one, and reports its error.
#[test]
fn a_resonator_without_losses_is_singular_with_every_solver() {
    // Solved twice, for the count to add up.
    let solve = |solver: SolverKind, f: f64| {
        let mut circuit = Circuit::new();
        let a = circuit.node("a");
        let l = 1.0 / TAU;
        circuit
            .add_device(
                CurrentSource::with_value("I1", GND, a, SourceValue::dc(0.0).with_ac(1.0, 0.0))
                    .unwrap(),
            )
            .unwrap();
        circuit
            .add_device(Inductor::new("L1", a, GND, l).unwrap())
            .unwrap();
        circuit
            .add_device(Capacitor::new("C1", a, GND, l).unwrap())
            .unwrap();
        let options = SimOptions {
            solver,
            ..SimOptions::default()
        };
        let mut sim = Simulator::with_options(circuit, options).unwrap();
        sim.ac(&at(f)).ok();
        let result = sim.ac(&at(f)).map(|ds| phasor(&ds, "V(a)", 0));
        (result, sim.stats().ac_fallbacks)
    };
    let kinds = [SolverKind::Auto, SolverKind::Dense, SolverKind::Sparse];
    let errors = kinds.map(|kind| {
        let (result, fallbacks) = solve(kind, 1.0);
        let expected = if kind == SolverKind::Auto { 2 } else { 0 };
        assert_eq!(fallbacks, expected, "{kind:?}");
        result.unwrap_err().to_string()
    });
    assert!(errors[0].contains("singular"), "{}", errors[0]);
    assert_eq!(errors[0], errors[2]);
    // At twice the frequency: 1/(j·2 + 1/(j·2)) = 1/(j·1.5).
    for kind in kinds {
        let (result, fallbacks) = solve(kind, 2.0);
        assert_close(result.unwrap(), 1.0 / (1.5 * J));
        assert_eq!(fallbacks, 0);
    }
}
