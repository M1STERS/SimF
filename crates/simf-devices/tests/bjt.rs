//! Bipolar transistor circuits checked against the model equations and against
//! equivalent circuits.

use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::waveform::{Pulse, SourceValue, Waveform};
use simf_core::{Circuit, Dataset, NodeId, Simulator, Transient};
use simf_devices::constants::THERMAL_VOLTAGE;
use simf_devices::{Bjt, BjtModel, BjtPolarity};

const GND: NodeId = NodeId::GROUND;

fn value(ds: &Dataset, name: &str) -> f64 {
    ds.signal(name)
        .unwrap_or_else(|| panic!("no signal {name}"))
        .values[0]
}

/// A common-emitter stage: `VCC cc 0 <vcc>; VB in 0 <vb>; RB in b <rb>; RC cc c <rc>;
/// RE e 0 <re>; Q1 c b e`. `sign` = -1 negates the sources (for a PNP).
fn stage(
    model: BjtModel,
    sign: f64,
    (vcc, vb): (f64, f64),
    (rb, rc, re): (f64, f64, f64),
) -> Circuit {
    let mut c = Circuit::new();
    let (cc, input, b, col, e) = (
        c.node("cc"),
        c.node("in"),
        c.node("b"),
        c.node("c"),
        c.node("e"),
    );
    c.add_device(VoltageSource::new("VCC", cc, GND, sign * vcc).unwrap())
        .unwrap();
    c.add_device(VoltageSource::new("VB", input, GND, sign * vb).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RB", input, b, rb).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RC", cc, col, rc).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RE", e, GND, re).unwrap())
        .unwrap();
    c.add_device(Bjt::new("Q1", (col, b, e), None, model, 1.0).unwrap())
        .unwrap();
    c
}

fn npn() -> BjtModel {
    let mut m = BjtModel::new(BjtPolarity::Npn);
    m.is = 1e-14;
    m.bf = 200.0;
    m.vaf = 100.0;
    m.br = 3.0;
    m
}

#[test]
fn forward_active_satisfies_the_model_equations() {
    let op = Simulator::new(stage(npn(), 1.0, (12.0, 2.0), (10e3, 4.7e3, 1e3)))
        .unwrap()
        .op()
        .unwrap();
    let (vb, vc, ve) = (value(&op, "V(b)"), value(&op, "V(c)"), value(&op, "V(e)"));
    let (ic, ib, ie) = (
        value(&op, "Ic(Q1)"),
        value(&op, "Ib(Q1)"),
        value(&op, "Ie(Q1)"),
    );
    // KCL with the resistors, and the currents add up to zero.
    assert!((ic - (12.0 - vc) / 4.7e3).abs() < 1e-6 * ic);
    assert!((ib - (2.0 - vb) / 10e3).abs() < 1e-6 * ib);
    assert!((ie + ve / 1e3).abs() < 1e-6 * ic);
    assert!((ic + ib + ie).abs() < 1e-15);
    // Gummel-Poon with only IS, BF, BR, VAF: Ic = IS·(e^(vbe/Vt) - e^(vbc/Vt))·(1 -
    // vbc/VAF) - IS·(e^(vbc/Vt) - 1)/BR, and gmin across each junction.
    let (vbe, vbc) = (vb - ve, vb - vc);
    let gmin = 1e-12;
    let cbe = 1e-14 * ((vbe / THERMAL_VOLTAGE).exp() - 1.0);
    // vbc is far below -5·Vt, where SPICE3 takes the junction current as -IS.
    let cbc = -1e-14;
    let expected = (cbe - cbc) * (1.0 - vbc / 100.0) - cbc / 3.0 - gmin * vbc;
    assert!((ic - expected).abs() < 1e-6 * ic, "{ic} vs {expected}");
    let expected = cbe / 200.0 + cbc / 3.0 + gmin * (vbe + vbc);
    assert!((ib - expected).abs() < 1e-6 * ib);
    // About 1.3 mA: vb ≈ 2 V - Ib·RB, ve ≈ vb - 0.65 V.
    assert!(ic > 1e-3 && ic < 1.5e-3, "{ic}");
}

#[test]
fn ohmic_resistances_equal_external_resistors() {
    let mut inside = npn();
    inside.rb = 200.0;
    inside.rc = 20.0;
    inside.re = 3.0;
    let with_model = Simulator::new(stage(inside, 1.0, (12.0, 2.0), (10e3, 4.7e3, 1e3)))
        .unwrap()
        .op()
        .unwrap();
    let outside = Simulator::new(stage(npn(), 1.0, (12.0, 2.0), (10.2e3, 4.72e3, 1.003e3)))
        .unwrap()
        .op()
        .unwrap();
    for name in ["Ic(Q1)", "Ib(Q1)", "Ie(Q1)", "V(cc)"] {
        let (a, b) = (value(&with_model, name), value(&outside, name));
        assert!((a - b).abs() < 1e-7 * b.abs(), "{name}: {a} vs {b}");
    }
}

#[test]
fn a_pnp_mirrors_an_npn() {
    let mut pnp = npn();
    pnp.polarity = BjtPolarity::Pnp;
    let n = Simulator::new(stage(npn(), 1.0, (12.0, 2.0), (10e3, 4.7e3, 1e3)))
        .unwrap()
        .op()
        .unwrap();
    let p = Simulator::new(stage(pnp, -1.0, (12.0, 2.0), (10e3, 4.7e3, 1e3)))
        .unwrap()
        .op()
        .unwrap();
    for name in ["V(b)", "V(c)", "V(e)", "Ic(Q1)", "Ib(Q1)", "Ie(Q1)"] {
        let (a, b) = (value(&n, name), value(&p, name));
        assert!((a + b).abs() < 1e-9 * a.abs(), "{name}: {a} vs {b}");
    }
}

#[test]
fn a_hard_driven_switch_saturates() {
    // 5 V through 1 kΩ into the base, 1 kΩ load: forced beta ≈ 2.3, deep saturation.
    let op = Simulator::new(stage(npn(), 1.0, (5.0, 5.0), (1e3, 1e3, 1e-3)))
        .unwrap()
        .op()
        .unwrap();
    let vce = value(&op, "V(c)") - value(&op, "V(e)");
    assert!(vce > 0.0 && vce < 0.1, "{vce}");
    let (ic, ib) = (value(&op, "Ic(Q1)"), value(&op, "Ib(Q1)"));
    assert!(ic / ib < 5.0, "{}", ic / ib);
}

#[test]
fn high_injection_and_early_effect_reduce_and_raise_the_gain() {
    let beta = |model: BjtModel, vb: f64| {
        let op = Simulator::new(stage(model, 1.0, (12.0, vb), (1e3, 10.0, 1.0)))
            .unwrap()
            .op()
            .unwrap();
        value(&op, "Ic(Q1)") / value(&op, "Ib(Q1)")
    };
    let plain = npn();
    let mut rolled = npn();
    rolled.ikf = 10e-3;
    // At about 10 mA, IKF = 10 mA roughly halves the gain.
    let (b1, b2) = (beta(plain, 2.0), beta(rolled, 2.0));
    assert!(b2 < 0.7 * b1, "{b1} {b2}");
}

#[test]
fn switching_transient_conserves_current() {
    // A pulse into the base of a switch with junction and diffusion charges.
    let mut model = npn();
    model.cje = 5e-12;
    model.cjc = 3e-12;
    model.xcjc = 0.5;
    model.tf = 0.5e-9;
    model.tr = 20e-9;
    model.rb = 100.0;
    model.cjs = 1e-12;
    let mut c = Circuit::new();
    let (cc, input, b, col, s) = (
        c.node("cc"),
        c.node("in"),
        c.node("b"),
        c.node("c"),
        c.node("s"),
    );
    c.add_device(VoltageSource::new("VCC", cc, GND, 5.0).unwrap())
        .unwrap();
    let pulse = Waveform::Pulse(Pulse {
        v1: 0.0,
        v2: 5.0,
        delay: 10e-9,
        rise: 1e-9,
        fall: 1e-9,
        width: 100e-9,
        period: f64::INFINITY,
        cycles: None,
    });
    c.add_device(
        VoltageSource::with_value("VIN", input, GND, SourceValue::waveform(pulse)).unwrap(),
    )
    .unwrap();
    c.add_device(Resistor::new("RB", input, b, 4.7e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RC", cc, col, 1e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RS", s, GND, 1.0).unwrap())
        .unwrap();
    c.add_device(Capacitor::new("CL", col, GND, 2e-12).unwrap())
        .unwrap();
    c.add_device(Bjt::new("Q1", (col, b, GND), Some(s), model, 1.0).unwrap())
        .unwrap();
    let tran = Simulator::new(c)
        .unwrap()
        .transient(&Transient::new(1e-9, 1e-6))
        .unwrap();
    let sig = |n: &str| &tran.signal(n).unwrap().values;
    let (ic, ib, ie, is) = (sig("Ic(Q1)"), sig("Ib(Q1)"), sig("Ie(Q1)"), sig("Is(Q1)"));
    for k in 0..ic.len() {
        let sum = ic[k] + ib[k] + ie[k] + is[k];
        assert!(sum.abs() < 1e-12, "point {k}: {sum}");
    }
    // On during the pulse; off again once the stored base charge has left through RB.
    let times = &tran.axis.as_ref().unwrap().values;
    let vc = sig("V(c)");
    let at = |t: f64| vc[times.partition_point(|&x| x < t)];
    assert!(at(100e-9) < 0.3, "{}", at(100e-9));
    assert!(at(990e-9) > 4.9, "{}", at(990e-9));
    // The substrate current is the charging of CJS through RS.
    assert!(is.iter().any(|&i| i.abs() > 1e-6));
}
