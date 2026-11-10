//! DC analyses checked against hand-calculated results.

use simf_core::elements::{Cccs, Ccvs, CurrentSource, Resistor, Vccs, Vcvs, VoltageSource};
use simf_core::{Circuit, Dataset, DcSweep, SimError, Simulator};

fn value(ds: &Dataset, name: &str) -> f64 {
    let signal = ds
        .signal(name)
        .unwrap_or_else(|| panic!("no signal {name}"));
    assert_eq!(signal.values.len(), 1, "{name} should have one point");
    signal.values[0]
}

fn assert_close(actual: f64, expected: f64) {
    let tolerance = 1e-12 + 1e-9 * expected.abs();
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected}, got {actual}"
    );
}

fn divider() -> Circuit {
    let mut c = Circuit::new();
    let (input, out) = (c.node("in"), c.node("out"));
    c.add_device(VoltageSource::new("V1", input, simf_core::NodeId::GROUND, 10.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", input, out, 1e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", out, simf_core::NodeId::GROUND, 2e3).unwrap())
        .unwrap();
    c
}

#[test]
fn voltage_divider_matches_spice_conventions() {
    let op = Simulator::new(divider()).unwrap().op().unwrap();
    assert_close(value(&op, "V(in)"), 10.0);
    assert_close(value(&op, "V(out)"), 20.0 / 3.0);
    assert_close(value(&op, "I(R1)"), 10.0 / 3e3);
    assert_close(value(&op, "I(R2)"), 10.0 / 3e3);
    // The source delivers power, so its current (p -> source -> n) is negative.
    assert_close(value(&op, "I(V1)"), -10.0 / 3e3);
}

#[test]
fn current_source_pushes_current_into_its_second_node() {
    let mut c = Circuit::new();
    let a = c.node("a");
    let gnd = simf_core::NodeId::GROUND;
    c.add_device(CurrentSource::new("I1", gnd, a, 1e-3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", a, gnd, 1e3).unwrap())
        .unwrap();
    let op = Simulator::new(c).unwrap().op().unwrap();
    assert_close(value(&op, "V(a)"), 1.0);
    assert_close(value(&op, "I(I1)"), 1e-3);
}

#[test]
fn controlled_sources() {
    let mut c = Circuit::new();
    let gnd = simf_core::NodeId::GROUND;
    let (input, sense, e_out, g_out, f_out, h_out) = (
        c.node("in"),
        c.node("sense"),
        c.node("e_out"),
        c.node("g_out"),
        c.node("f_out"),
        c.node("h_out"),
    );
    // 2 V source driving 1 kΩ through a 0 V ammeter: I(Vsense) = 2 mA.
    c.add_device(VoltageSource::new("V1", input, gnd, 2.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", input, sense, 1e3).unwrap())
        .unwrap();
    c.add_device(VoltageSource::new("Vsense", sense, gnd, 0.0).unwrap())
        .unwrap();
    // E: 3 × V(in) = 6 V.
    c.add_device(Vcvs::new("E1", (e_out, gnd), (input, gnd), 3.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("Re", e_out, gnd, 1e3).unwrap())
        .unwrap();
    // G: 1 mS × V(in) = 2 mA flowing from ground into g_out, across 1 kΩ: 2 V.
    c.add_device(Vccs::new("G1", (gnd, g_out), (input, gnd), 1e-3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("Rg", g_out, gnd, 1e3).unwrap())
        .unwrap();
    // F: 5 × 2 mA = 10 mA into f_out, across 100 Ω: 1 V.
    c.add_device(Cccs::new("F1", (gnd, f_out), "Vsense", 5.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("Rf", f_out, gnd, 100.0).unwrap())
        .unwrap();
    // H: 500 Ω × 2 mA = 1 V.
    c.add_device(Ccvs::new("H1", (h_out, gnd), "vsense", 500.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("Rh", h_out, gnd, 1e3).unwrap())
        .unwrap();

    let op = Simulator::new(c).unwrap().op().unwrap();
    assert_close(value(&op, "I(Vsense)"), 2e-3);
    assert_close(value(&op, "V(e_out)"), 6.0);
    assert_close(value(&op, "V(g_out)"), 2.0);
    assert_close(value(&op, "I(G1)"), 2e-3);
    assert_close(value(&op, "V(f_out)"), 1.0);
    assert_close(value(&op, "I(F1)"), 10e-3);
    assert_close(value(&op, "V(h_out)"), 1.0);
    // E1 delivers 6 mA into Re, so its own current is -6 mA.
    assert_close(value(&op, "I(E1)"), -6e-3);
}

#[test]
fn dc_sweep_restores_the_source() {
    let mut sim = Simulator::new(divider()).unwrap();
    let ds = sim
        .dc_sweep(&DcSweep {
            source: "v1".into(),
            start: 0.0,
            stop: 3.0,
            step: 1.5,
        })
        .unwrap();
    assert_eq!(ds.axis.as_ref().unwrap().name, "V1");
    assert_eq!(ds.signal("V1").unwrap().values, vec![0.0, 1.5, 3.0]);
    let out = &ds.signal("V(out)").unwrap().values;
    for (v_out, v_in) in out.iter().zip([0.0, 1.5, 3.0]) {
        assert_close(*v_out, v_in * 2.0 / 3.0);
    }
    // The operating point afterwards uses the original 10 V again.
    assert_close(value(&sim.op().unwrap(), "V(in)"), 10.0);
}

#[test]
fn sweeping_a_resistor_is_rejected() {
    let mut sim = Simulator::new(divider()).unwrap();
    let err = sim
        .dc_sweep(&DcSweep {
            source: "R1".into(),
            start: 0.0,
            stop: 1.0,
            step: 1.0,
        })
        .unwrap_err();
    assert_eq!(err, SimError::NotSweepable("R1".into()));
}

#[test]
fn floating_nodes_are_reported_by_name() {
    let mut c = divider();
    let (a, b) = (c.node("a"), c.node("b"));
    c.add_device(Resistor::new("R3", a, b, 1e3).unwrap())
        .unwrap();
    let err = Simulator::new(c).unwrap_err();
    assert_eq!(
        err,
        SimError::FloatingNodes {
            nodes: vec!["a".into(), "b".into()]
        }
    );
}

#[test]
fn node_driven_only_by_a_current_source_is_floating() {
    let mut c = Circuit::new();
    let a = c.node("a");
    c.add_device(CurrentSource::new("I1", simf_core::NodeId::GROUND, a, 1e-3).unwrap())
        .unwrap();
    assert!(matches!(
        Simulator::new(c),
        Err(SimError::FloatingNodes { .. })
    ));
}

#[test]
fn parallel_voltage_sources_form_a_loop() {
    let mut c = divider();
    let input = c.node("in");
    c.add_device(VoltageSource::new("V2", input, simf_core::NodeId::GROUND, 5.0).unwrap())
        .unwrap();
    let err = Simulator::new(c).unwrap_err();
    assert!(
        matches!(&err, SimError::VoltageLoop { device, .. } if device == "V2"),
        "{err:?}"
    );
}

#[test]
fn current_controlled_source_needs_a_voltage_source() {
    let mut c = divider();
    let out = c.node("out");
    c.add_device(Cccs::new("F1", (simf_core::NodeId::GROUND, out), "R1", 2.0).unwrap())
        .unwrap();
    let err = Simulator::new(c).unwrap_err();
    assert_eq!(
        err,
        SimError::InvalidControl {
            device: "F1".into(),
            control: "R1".into()
        }
    );
}

#[test]
fn duplicate_names_are_rejected_case_insensitively() {
    let mut c = divider();
    let out = c.node("out");
    let err = c
        .add_device(Resistor::new("r1", out, simf_core::NodeId::GROUND, 1.0).unwrap())
        .unwrap_err();
    assert_eq!(err, SimError::DuplicateDevice("r1".into()));
}

#[test]
fn zero_ohm_resistors_are_rejected() {
    let mut c = Circuit::new();
    let a = c.node("a");
    assert!(Resistor::new("R1", a, simf_core::NodeId::GROUND, 0.0).is_err());
}

#[test]
fn parallel_controlled_voltage_sources_form_a_loop() {
    // Two VCVS outputs in parallel: the topology check sees the loop before any matrix
    // is built.
    let mut c = divider();
    let (input, x) = (c.node("in"), c.node("x"));
    let gnd = simf_core::NodeId::GROUND;
    c.add_device(Vcvs::new("E1", (x, gnd), (input, gnd), 1.0).unwrap())
        .unwrap();
    c.add_device(Vcvs::new("E2", (x, gnd), (input, gnd), 2.0).unwrap())
        .unwrap();
    assert!(matches!(
        Simulator::new(c),
        Err(SimError::VoltageLoop { .. })
    ));
}

#[test]
fn self_referencing_unity_gain_vcvs_is_singular() {
    // V(x) = 1 · V(x) holds for any V(x): the topology is fine but the equations are
    // not independent, so the solver must report it.
    let mut c = Circuit::new();
    let x = c.node("x");
    let gnd = simf_core::NodeId::GROUND;
    c.add_device(Vcvs::new("E1", (x, gnd), (x, gnd), 1.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", x, gnd, 1e3).unwrap())
        .unwrap();
    let err = Simulator::new(c).unwrap().op().unwrap_err();
    assert!(matches!(err, SimError::Singular { .. }), "{err:?}");
}
