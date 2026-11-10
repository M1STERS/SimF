//! MOSFET circuits checked against the level-1 equations and equivalent circuits.

use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::waveform::{Pulse, SourceValue, Waveform};
use simf_core::{Circuit, Dataset, DcSweep, NodeId, Simulator, Transient};
use simf_devices::{MosGeometry, MosModel, MosPolarity, Mosfet};

const GND: NodeId = NodeId::GROUND;

fn value(ds: &Dataset, name: &str) -> f64 {
    ds.signal(name)
        .unwrap_or_else(|| panic!("no signal {name}"))
        .values[0]
}

fn model(polarity: MosPolarity, vto: f64) -> MosModel {
    let mut m = MosModel::new(polarity);
    m.vto = Some(vto);
    m.kp = Some(100e-6);
    m.gamma = Some(0.5);
    m.phi = Some(0.7);
    m.lambda = 0.05;
    m
}

fn geometry() -> MosGeometry {
    MosGeometry {
        l: 2e-6,
        w: 20e-6,
        ..MosGeometry::default()
    }
}

/// `VDD dd 0 <vdd>; VG g 0 <vg>; VB b 0 <vb>; RD dd d <rd>; RS s 0 <rs>; M1 d g s b`;
/// `sign` = -1 negates the sources (for a PMOS).
fn stage(
    model: MosModel,
    sign: f64,
    (vdd, vg, vb): (f64, f64, f64),
    (rd, rs): (f64, f64),
) -> Circuit {
    let mut c = Circuit::new();
    let (dd, g, b, d, s) = (
        c.node("dd"),
        c.node("g"),
        c.node("b"),
        c.node("d"),
        c.node("s"),
    );
    c.add_device(VoltageSource::new("VDD", dd, GND, sign * vdd).unwrap())
        .unwrap();
    c.add_device(VoltageSource::new("VG", g, GND, sign * vg).unwrap())
        .unwrap();
    c.add_device(VoltageSource::new("VB", b, GND, sign * vb).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RD", dd, d, rd).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RS", s, GND, rs).unwrap())
        .unwrap();
    c.add_device(Mosfet::new("M1", (d, g, s, b), model, &geometry()).unwrap())
        .unwrap();
    c
}

#[test]
fn saturated_nmos_follows_the_square_law() {
    let op = Simulator::new(stage(
        model(MosPolarity::Nmos, 0.8),
        1.0,
        (5.0, 2.0, -1.0),
        (2e3, 100.0),
    ))
    .unwrap()
    .op()
    .unwrap();
    let (vd, vs) = (value(&op, "V(d)"), value(&op, "V(s)"));
    let id = value(&op, "Id(M1)");
    // KCL to the accuracy Newton stops at.
    assert!(
        (id - (5.0 - vd) / 2e3).abs() < 1e-6 * id,
        "KCL at the drain"
    );
    // Id = KP/2·W/L·(Vgs - Vt)²·(1 + λ·Vds) with the body effect at Vbs = -1 - vs.
    let (vgs, vds, vbs) = (2.0 - vs, vd - vs, -1.0 - vs);
    let vt = 0.8 + 0.5 * ((0.7 - vbs).sqrt() - 0.7f64.sqrt());
    assert!(vds > vgs - vt, "saturated");
    let expected = 100e-6 / 2.0 * 10.0 * (vgs - vt).powi(2) * (1.0 + 0.05 * vds);
    // The bulk junctions leak -IS plus gmin·V: under 1e-10 A here.
    assert!(
        (id - expected).abs() < 1e-10 + 1e-6 * id,
        "{id} vs {expected}"
    );
    assert_eq!(value(&op, "Ig(M1)"), 0.0);
    let sum = id + value(&op, "Is(M1)") + value(&op, "Ib(M1)");
    assert!(sum.abs() < 1e-15, "{sum}");
}

#[test]
fn drain_and_source_resistances_equal_external_resistors() {
    let mut inside = model(MosPolarity::Nmos, 0.8);
    inside.rd = Some(50.0);
    inside.rs = Some(20.0);
    let a = Simulator::new(stage(inside, 1.0, (5.0, 2.0, 0.0), (10e3, 100.0)))
        .unwrap()
        .op()
        .unwrap();
    let b = Simulator::new(stage(
        model(MosPolarity::Nmos, 0.8),
        1.0,
        (5.0, 2.0, 0.0),
        (10.05e3, 120.0),
    ))
    .unwrap()
    .op()
    .unwrap();
    for name in ["Id(M1)", "Is(M1)", "Ib(M1)"] {
        let (x, y) = (value(&a, name), value(&b, name));
        assert!(
            (x - y).abs() < 1e-9 * y.abs().max(1e-6),
            "{name}: {x} vs {y}"
        );
    }
    // Sheet resistance with the number of squares instead.
    let geometry = MosGeometry {
        nrd: 2.0,
        nrs: 0.8,
        ..geometry()
    };
    let mut circuit = Circuit::new();
    let (dd, g, d, s) = (
        circuit.node("dd"),
        circuit.node("g"),
        circuit.node("d"),
        circuit.node("s"),
    );
    circuit
        .add_device(VoltageSource::new("VDD", dd, GND, 5.0).unwrap())
        .unwrap();
    circuit
        .add_device(VoltageSource::new("VG", g, GND, 2.0).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("RD", dd, d, 10e3).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("RS", s, GND, 100.0).unwrap())
        .unwrap();
    let mut m = model(MosPolarity::Nmos, 0.8);
    m.rsh = 25.0;
    circuit
        .add_device(Mosfet::new("M1", (d, g, s, GND), m, &geometry).unwrap())
        .unwrap();
    let sheet = Simulator::new(circuit).unwrap().op().unwrap();
    let mut circuit = Circuit::new();
    let (dd, g, d, s) = (
        circuit.node("dd"),
        circuit.node("g"),
        circuit.node("d"),
        circuit.node("s"),
    );
    circuit
        .add_device(VoltageSource::new("VDD", dd, GND, 5.0).unwrap())
        .unwrap();
    circuit
        .add_device(VoltageSource::new("VG", g, GND, 2.0).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("RD", dd, d, 10.05e3).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("RS", s, GND, 120.0).unwrap())
        .unwrap();
    circuit
        .add_device(
            Mosfet::new(
                "M1",
                (d, g, s, GND),
                model(MosPolarity::Nmos, 0.8),
                &geometry,
            )
            .unwrap(),
        )
        .unwrap();
    let external = Simulator::new(circuit).unwrap().op().unwrap();
    let (x, y) = (value(&sheet, "Id(M1)"), value(&external, "Id(M1)"));
    assert!((x - y).abs() < 1e-9 * y, "{x} vs {y}");
}

#[test]
fn a_pmos_mirrors_an_nmos() {
    let n = Simulator::new(stage(
        model(MosPolarity::Nmos, 0.8),
        1.0,
        (5.0, 2.0, -1.0),
        (10e3, 100.0),
    ))
    .unwrap()
    .op()
    .unwrap();
    let p = Simulator::new(stage(
        model(MosPolarity::Pmos, -0.8),
        -1.0,
        (5.0, 2.0, -1.0),
        (10e3, 100.0),
    ))
    .unwrap()
    .op()
    .unwrap();
    for name in ["V(d)", "V(s)", "Id(M1)", "Is(M1)", "Ib(M1)"] {
        let (a, b) = (value(&n, name), value(&p, name));
        assert!(
            (a + b).abs() < 1e-9 * a.abs().max(1e-9),
            "{name}: {a} vs {b}"
        );
    }
}

/// `VDD dd 0 <vdd>; VIN in 0 <input>; MP out in dd dd; MN out in 0 0`, plus a load
/// capacitor if `load` > 0.
fn inverter(vdd: f64, input: SourceValue, load: f64, with_tox: bool) -> Circuit {
    let mut c = Circuit::new();
    let (dd, input_node, out) = (c.node("dd"), c.node("in"), c.node("out"));
    c.add_device(VoltageSource::new("VDD", dd, GND, vdd).unwrap())
        .unwrap();
    c.add_device(VoltageSource::with_value("VIN", input_node, GND, input).unwrap())
        .unwrap();
    let (mut n, mut p) = (
        model(MosPolarity::Nmos, 0.8),
        model(MosPolarity::Pmos, -0.8),
    );
    if with_tox {
        for m in [&mut n, &mut p] {
            m.tox = Some(20e-9);
            m.cgso = 2e-10;
            m.cgdo = 2e-10;
            m.cj = 2e-4;
            m.cjsw = 1e-9;
        }
    }
    let g = MosGeometry {
        ad: 40e-12,
        r#as: 40e-12,
        pd: 24e-6,
        ps: 24e-6,
        ..geometry()
    };
    c.add_device(Mosfet::new("MP", (out, input_node, dd, dd), p, &g).unwrap())
        .unwrap();
    c.add_device(Mosfet::new("MN", (out, input_node, GND, GND), n, &g).unwrap())
        .unwrap();
    if load > 0.0 {
        c.add_device(Capacitor::new("CL", out, GND, load).unwrap())
            .unwrap();
    }
    c
}

#[test]
fn a_symmetric_cmos_inverter_switches_at_half_the_supply() {
    let mut sim = Simulator::new(inverter(5.0, SourceValue::dc(0.0), 0.0, false)).unwrap();
    let sweep = sim
        .dc_sweep(&DcSweep {
            source: "VIN".into(),
            start: 0.0,
            stop: 5.0,
            step: 0.01,
        })
        .unwrap();
    let vin = &sweep.axis.as_ref().unwrap().values;
    let vout = &sweep.signal("V(out)").unwrap().values;
    // Within the leakage of the off transistor's drain junction (about 7 pA) times the
    // on transistor's resistance.
    assert!((vout[0] - 5.0).abs() < 1e-8 && vout.last().unwrap().abs() < 1e-8);
    assert!(vout.windows(2).all(|w| w[1] <= w[0] + 1e-12), "monotonic");
    // Matched devices: the output crosses VDD/2 at VIN = VDD/2.
    let k = vin.iter().position(|&v| (v - 2.5).abs() < 1e-9).unwrap();
    assert!((vout[k] - 2.5).abs() < 1e-6, "{}", vout[k]);
}

#[test]
fn an_inverter_charges_its_load_and_conserves_current() {
    let pulse = Waveform::Pulse(Pulse {
        v1: 0.0,
        v2: 5.0,
        delay: 1e-9,
        rise: 0.2e-9,
        fall: 0.2e-9,
        width: 5e-9,
        period: f64::INFINITY,
        cycles: None,
    });
    let mut sim =
        Simulator::new(inverter(5.0, SourceValue::waveform(pulse), 50e-15, true)).unwrap();
    let tran = sim.transient(&Transient::new(0.05e-9, 15e-9)).unwrap();
    let sig = |n: &str| &tran.signal(n).unwrap().values;
    for m in ["MN", "MP"] {
        let currents: Vec<&Vec<f64>> = ["Id", "Ig", "Is", "Ib"]
            .iter()
            .map(|i| sig(&format!("{i}({m})")))
            .collect();
        for k in 0..currents[0].len() {
            let sum: f64 = currents.iter().map(|c| c[k]).sum();
            assert!(sum.abs() < 1e-12, "{m} point {k}: {sum}");
        }
    }
    let times = &tran.axis.as_ref().unwrap().values;
    let out = sig("V(out)");
    let at = |t: f64| out[times.partition_point(|&x| x < t)];
    assert!((at(0.5e-9) - 5.0).abs() < 1e-6);
    assert!(at(5e-9).abs() < 1e-3, "{}", at(5e-9));
    assert!((at(14e-9) - 5.0).abs() < 1e-3, "{}", at(14e-9));
    // The gate draws current while the input and output move. Once the gate charge
    // stops changing, the trapezoidal rule leaves its derivative alternating around
    // zero (by about 0.2 % of the peak here), so consecutive points average to zero.
    let ig = sig("Ig(MN)");
    let peak = ig.iter().fold(0.0f64, |m, &i| m.max(i.abs()));
    assert!(peak > 1e-3, "{peak}");
    let k = times.partition_point(|&x| x < 4e-9);
    assert!(ig[k].abs() < 1e-2 * peak, "{}", ig[k]);
    assert!((ig[k] + ig[k + 1]).abs() < 1e-9, "{} {}", ig[k], ig[k + 1]);
}
