//! Small-signal (AC) models of the semiconductor devices, checked against their
//! conductances and capacitances computed by hand at the operating point.
//!
//! Every circuit drives the device's terminals straight from voltage sources, so the
//! small-signal voltages are known (1 V or 0 V) and each terminal current is the sum of
//! a few admittances.

use std::f64::consts::TAU;

use simf_core::elements::{Resistor, VoltageSource};
use simf_core::waveform::SourceValue;
use simf_core::{AcScale, AcSweep, Circuit, Complex64, Dataset, NodeId, Simulator};
use simf_devices::constants::THERMAL_VOLTAGE as VT;
use simf_devices::{
    Bjt, BjtModel, BjtPolarity, Diode, DiodeModel, MosGeometry, MosModel, MosPolarity, Mosfet,
    Switch, SwitchKind, SwitchModel,
};

const GND: NodeId = NodeId::GROUND;
/// The conductance the models put across every junction (the default `gmin`).
const GMIN: f64 = 1e-12;
const FREQUENCY: f64 = 1e6;
const OMEGA: f64 = TAU * FREQUENCY;

/// Runs an AC analysis at [`FREQUENCY`].
fn ac(circuit: Circuit) -> Dataset {
    Simulator::new(circuit)
        .unwrap()
        .ac(&AcSweep {
            scale: AcScale::Linear,
            points: 1,
            start: FREQUENCY,
            stop: FREQUENCY,
        })
        .unwrap()
}

fn phasor(ds: &Dataset, name: &str) -> Complex64 {
    ds.signal(name)
        .unwrap_or_else(|| panic!("no signal {name}"))
        .complex(0)
}

/// A voltage source to ground with a DC value and, if `stimulus`, an AC value of 1 V.
fn source(name: &str, node: NodeId, dc: f64, stimulus: bool) -> VoltageSource {
    let value = SourceValue::dc(dc);
    let value = if stimulus {
        value.with_ac(1.0, 0.0)
    } else {
        value
    };
    VoltageSource::with_value(name, node, GND, value).unwrap()
}

/// Checks an admittance: the conductance and the capacitance, both to 1e-9 (or to
/// 1e-18 S and 1e-27 F when they are smaller than a nanosiemens or an attofarad).
#[track_caller]
fn assert_admittance(actual: Complex64, conductance: f64, capacitance: f64) {
    let scale = conductance.abs().max(1e-9);
    assert!(
        (actual.re - conductance).abs() <= 1e-9 * scale,
        "conductance {} S, expected {conductance} S",
        actual.re
    );
    let c = actual.im / OMEGA;
    assert!(
        (c - capacitance).abs() <= 1e-9 * capacitance.abs().max(1e-18),
        "capacitance {c} F, expected {capacitance} F"
    );
}

/// The depletion capacitance `cj0/(1 - v/vj)^m`, valid below `FC·vj`.
fn depletion(cj0: f64, v: f64, vj: f64, m: f64) -> f64 {
    cj0 / (1.0 - v / vj).powf(m)
}

#[test]
fn diode_admittance_has_diffusion_and_depletion_capacitance() {
    let model = DiodeModel {
        is: 1e-14,
        n: 1.2,
        cjo: 4e-12,
        vj: 0.8,
        m: 0.4,
        tt: 5e-9,
        ..DiodeModel::default()
    };
    let diode = |bias: f64, model: DiodeModel| {
        let mut circuit = Circuit::new();
        let a = circuit.node("a");
        circuit.add_device(source("V1", a, bias, true)).unwrap();
        circuit
            .add_device(Diode::new("D1", a, GND, model, 1.0).unwrap())
            .unwrap();
        ac(circuit)
    };

    // Forward: the conductance IS·e^(v/(N·Vt))/(N·Vt), which the transit time turns
    // into a diffusion capacitance TT·gd, plus the depletion capacitance.
    let bias = 0.3;
    let vte = model.n * VT;
    let gd = model.is * (bias / vte).exp() / vte + GMIN;
    let cj = depletion(model.cjo, bias, model.vj, model.m);
    let ds = diode(bias, model.clone());
    let y = phasor(&ds, "I(D1)");
    assert_admittance(y, gd, model.tt * gd + cj);
    // The source carries the same current, the other way.
    assert!((phasor(&ds, "I(V1)") + y).norm() < 1e-15 * y.norm());

    // Reverse: gmin and SPICE3's cubic tail of the junction current conduct (see
    // `Diode::current`), and the depletion capacitance is smaller. As in SPICE3, the
    // transit time applies to the whole conductance, gmin included.
    let reverse = -2.0;
    let tail = (3.0 * vte / (reverse * std::f64::consts::E)).powi(3);
    let gd = model.is * 3.0 * tail / reverse + GMIN;
    let ds = diode(reverse, model.clone());
    let cj = depletion(model.cjo, reverse, model.vj, model.m);
    assert_admittance(phasor(&ds, "I(D1)"), gd, model.tt * gd + cj);

    // A series resistance is in series with that admittance.
    let rs = 25.0;
    let with_rs = DiodeModel {
        rs,
        ..model.clone()
    };
    let ds = diode(reverse, with_rs);
    let y = Complex64::new(gd, OMEGA * (model.tt * gd + cj));
    let expected = (Complex64::new(rs, 0.0) + y.inv()).inv();
    let actual = phasor(&ds, "I(D1)");
    assert!(
        (actual - expected).norm() < 1e-9 * expected.norm(),
        "{actual} vs {expected}"
    );
}

fn bjt_model(polarity: BjtPolarity) -> BjtModel {
    let mut m = BjtModel::new(polarity);
    m.is = 1e-14;
    m.bf = 200.0;
    m.br = 3.0;
    m.cje = 3e-12;
    m.vje = 1.5;
    m.mje = 0.4;
    m.tf = 0.4e-9;
    m.cjc = 2e-12;
    m.vjc = 0.75;
    m.mjc = 0.33;
    m.tr = 10e-9;
    m.cjs = 1.5e-12;
    m.vjs = 0.7;
    m.mjs = 0.5;
    m
}

/// `VB b 0 <vb>; VC c 0 <vc>; Q1 c b 0`, with the AC stimulus on the base or on the
/// collector. `sign` = -1 negates the sources, for a PNP.
fn bjt(polarity: BjtPolarity, stimulus_on_base: bool) -> Dataset {
    let sign = match polarity {
        BjtPolarity::Npn => 1.0,
        BjtPolarity::Pnp => -1.0,
    };
    let mut circuit = Circuit::new();
    let (b, c) = (circuit.node("b"), circuit.node("c"));
    circuit
        .add_device(source("VB", b, sign * 0.65, stimulus_on_base))
        .unwrap();
    circuit
        .add_device(source("VC", c, sign * 5.0, !stimulus_on_base))
        .unwrap();
    circuit
        .add_device(Bjt::new("Q1", (c, b, GND), None, bjt_model(polarity), 1.0).unwrap())
        .unwrap();
    ac(circuit)
}

#[test]
fn bjt_matches_the_hybrid_pi_model() {
    let m = bjt_model(BjtPolarity::Npn);
    let (vbe, vbc, vsc) = (0.65, 0.65 - 5.0, -5.0);
    // Forward active, without Early effect or high injection: the transconductance is
    // the slope of IS·e^(vbe/Vt), and the base sees it divided by BF, plus gmin.
    let gm = m.is * (vbe / VT).exp() / VT;
    let gpi = gm / m.bf + GMIN;
    // The collector junction is far in reverse, where SPICE3 takes the current as -IS
    // and the chord IS/|vbc| as its slope: 2.3e-15 S here. It is the output
    // conductance of the transport current, and BR divides it in the base current.
    let go = m.is / -vbc;
    let gmu = go / m.br + GMIN;
    let c_pi = m.tf * gm + depletion(m.cje, vbe, m.vje, m.mje);
    let c_mu = m.tr * go + depletion(m.cjc, vbc, m.vjc, m.mjc);
    let c_cs = depletion(m.cjs, vsc, m.vjs, m.mjs);

    for polarity in [BjtPolarity::Npn, BjtPolarity::Pnp] {
        // 1 V on the base, the collector at AC ground: vbe = vbc = 1.
        let ds = bjt(polarity, true);
        let (ic, ib, ie, is) = (
            phasor(&ds, "Ic(Q1)"),
            phasor(&ds, "Ib(Q1)"),
            phasor(&ds, "Ie(Q1)"),
            phasor(&ds, "Is(Q1)"),
        );
        assert_admittance(ib, gpi + gmu, c_pi + c_mu);
        assert_admittance(ic, gm - gmu, -c_mu);
        assert_admittance(ie, -(gm + gpi), -c_pi);
        // The substrate is grounded, as the collector is in AC.
        assert_eq!(is, Complex64::new(0.0, 0.0));
        assert!((ic + ib + ie + is).norm() < 1e-15 * ic.norm());

        // 1 V on the collector, the base at AC ground: vbe = 0, vbc = vsc = -1. Only
        // the collector's two capacitances carry current.
        let ds = bjt(polarity, false);
        assert_admittance(phasor(&ds, "Ib(Q1)"), -gmu, -c_mu);
        assert_admittance(phasor(&ds, "Is(Q1)"), 0.0, -c_cs);
        assert_admittance(phasor(&ds, "Ic(Q1)"), go + gmu, c_mu + c_cs);
        assert_admittance(phasor(&ds, "Ie(Q1)"), -go, 0.0);
    }
}

fn mos_model(polarity: MosPolarity, tox: Option<f64>) -> MosModel {
    let sign = match polarity {
        MosPolarity::Nmos => 1.0,
        MosPolarity::Pmos => -1.0,
    };
    let mut m = MosModel::new(polarity);
    m.vto = Some(sign * 0.8);
    m.kp = Some(100e-6);
    m.gamma = Some(0.5);
    m.phi = Some(0.7);
    m.lambda = 0.05;
    m.cbd = Some(1e-12);
    m.cbs = Some(2e-12);
    m.pb = 0.8;
    m.mj = 0.5;
    m.cgso = 0.3e-9;
    m.cgdo = 0.2e-9;
    m.cgbo = 0.1e-9;
    m.tox = tox;
    m
}

const WIDTH: f64 = 20e-6;
const LENGTH: f64 = 2e-6;

/// `VG g 0 <vg>; VD d 0 <vd>; M1 d g 0 0`, with the AC stimulus on the gate or on the
/// drain.
fn mosfet(polarity: MosPolarity, tox: Option<f64>, stimulus_on_gate: bool) -> Dataset {
    let sign = match polarity {
        MosPolarity::Nmos => 1.0,
        MosPolarity::Pmos => -1.0,
    };
    let mut circuit = Circuit::new();
    let (g, d) = (circuit.node("g"), circuit.node("d"));
    circuit
        .add_device(source("VG", g, sign * 2.0, stimulus_on_gate))
        .unwrap();
    circuit
        .add_device(source("VD", d, sign * 5.0, !stimulus_on_gate))
        .unwrap();
    let geometry = MosGeometry {
        l: LENGTH,
        w: WIDTH,
        ..MosGeometry::default()
    };
    circuit
        .add_device(
            Mosfet::new("M1", (d, g, GND, GND), mos_model(polarity, tox), &geometry).unwrap(),
        )
        .unwrap();
    ac(circuit)
}

#[test]
fn mosfet_matches_the_square_law_small_signal_model() {
    // Saturation, with the source and the bulk grounded: vgs - vto = 1.2 V, vds = 5 V.
    let (beta, vov, vds, lambda) = (100e-6 * WIDTH / LENGTH, 1.2, 5.0, 0.05);
    let gm = beta * vov * (1.0 + lambda * vds);
    let gds = lambda * beta * vov * vov / 2.0;
    // The overlaps: per metre of width for the source and the drain, per metre of
    // length for the bulk.
    let (cgso, cgdo, cgbo) = (0.3e-9 * WIDTH, 0.2e-9 * WIDTH, 0.1e-9 * LENGTH);
    let cbd = depletion(1e-12, -vds, 0.8, 0.5);

    for polarity in [MosPolarity::Nmos, MosPolarity::Pmos] {
        for tox in [None, Some(20e-9)] {
            // Meyer's model in saturation: two thirds of the oxide capacitance between
            // gate and source, none to the drain or the bulk.
            let meyer_gs = tox.map_or(0.0, |tox| {
                2.0 / 3.0 * 3.9 * 8.854214871e-12 / tox * WIDTH * LENGTH
            });
            let cgs = cgso + meyer_gs;

            // 1 V on the gate, the drain at AC ground.
            let ds = mosfet(polarity, tox, true);
            let (id, ig, is, ib) = (
                phasor(&ds, "Id(M1)"),
                phasor(&ds, "Ig(M1)"),
                phasor(&ds, "Is(M1)"),
                phasor(&ds, "Ib(M1)"),
            );
            assert_admittance(id, gm, -cgdo);
            assert_admittance(ig, 0.0, cgs + cgdo + cgbo);
            assert_admittance(is, -gm, -cgs);
            assert_admittance(ib, 0.0, -cgbo);
            assert!((id + ig + is + ib).norm() < 1e-15 * id.norm());

            // 1 V on the drain, the gate at AC ground: the output conductance, and the
            // drain's junction (with its gmin) and overlap capacitances.
            let ds = mosfet(polarity, tox, false);
            assert_admittance(phasor(&ds, "Id(M1)"), gds + GMIN, cbd + cgdo);
            assert_admittance(phasor(&ds, "Ig(M1)"), 0.0, -cgdo);
            assert_admittance(phasor(&ds, "Is(M1)"), -gds, 0.0);
            assert_admittance(phasor(&ds, "Ib(M1)"), -GMIN, -cbd);
        }
    }
}

#[test]
fn switches_keep_the_state_of_the_operating_point() {
    let model = || {
        let mut m = SwitchModel::new(SwitchKind::Voltage);
        m.threshold = 2.5;
        m.hysteresis = 0.5;
        m.ron = 10.0;
        m.roff = Some(1e6);
        m
    };
    for (control, resistance) in [(5.0, 10.0), (0.0, 1e6)] {
        let mut circuit = Circuit::new();
        let (ctl, input, out) = (circuit.node("ctl"), circuit.node("in"), circuit.node("out"));
        // The control voltage also has an AC value: it does not move the switch.
        circuit
            .add_device(source("V1", ctl, control, true))
            .unwrap();
        circuit.add_device(source("V2", input, 1.0, true)).unwrap();
        circuit
            .add_device(Resistor::new("R1", input, out, 990.0).unwrap())
            .unwrap();
        circuit
            .add_device(Switch::voltage_controlled("S1", (out, GND), (ctl, GND), model()).unwrap())
            .unwrap();
        let ds = ac(circuit);
        let expected = resistance / (resistance + 990.0);
        let out = phasor(&ds, "V(out)");
        assert!((out - expected).norm() < 1e-12, "{out} vs {expected}");
        let i = phasor(&ds, "I(S1)");
        assert!((i - expected / resistance).norm() < 1e-15, "{i}");
    }
}
