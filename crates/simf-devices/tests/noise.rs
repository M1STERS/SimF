//! The noise of the semiconductors against formulas worked out by hand from the operating
//! point: shot noise `2·q·I` (Schottky), thermal noise `4·k·T·G`, and the channel noise of
//! a long MOSFET (van der Ziel). The flicker noise is checked against the form that the
//! models document, which is common practice and not cited from a source.

use simf_core::elements::{CurrentSource, Resistor, Vcvs, VoltageSource};
use simf_core::{
    Circuit, Dataset, FrequencySweep, NodeId, Noise, Output, Simulator, TransferFunction,
};
use simf_devices::{
    Bjt, BjtModel, BjtPolarity, Diode, DiodeModel, MosGeometry, MosModel, MosPolarity, Mosfet,
    SmoothSwitch, SmoothSwitchModel, Switch, SwitchKind, SwitchModel,
};

const GND: NodeId = NodeId::GROUND;
const K: f64 = 1.380649e-23;
const Q: f64 = 1.602176634e-19;
const T: f64 = 300.15;
const VT: f64 = K * T / Q;

fn close(actual: f64, expected: f64, relative: f64) {
    assert!(
        (actual - expected).abs() <= relative * expected.abs(),
        "{actual:e} instead of {expected:e}"
    );
}

fn v(node: &str) -> Output {
    Output::Voltage {
        p: node.into(),
        n: None,
    }
}

fn noise(sim: &mut Simulator, out: &str, source: &str, frequencies: &[f64]) -> Dataset {
    sim.noise(&Noise {
        output: v(out),
        source: source.into(),
        frequencies: FrequencySweep::List(frequencies.to_vec()),
    })
    .unwrap()
}

/// The power density of a signal: its square.
fn power(data: &Dataset, signal: &str, point: usize) -> f64 {
    data.signal(signal).unwrap().values[point].powi(2)
}

/// A current of `amperes` pushed into a diode to ground.
fn diode(amperes: f64, model: DiodeModel) -> Simulator {
    let mut c = Circuit::new();
    let a = c.node("a");
    c.add_device(CurrentSource::new("I1", GND, a, amperes).unwrap())
        .unwrap();
    c.add_device(Diode::new("D1", a, GND, model, 1.0).unwrap())
        .unwrap();
    Simulator::new(c).unwrap()
}

#[test]
fn a_diode_has_shot_noise_and_that_of_its_resistance() {
    let mut model = DiodeModel {
        n: 1.5,
        rs: 10.0,
        ..DiodeModel::default()
    };
    let i = 1e-3;
    let data = noise(&mut diode(i, model.clone()), "a", "I1", &[1.0, 1e6]);
    // The junction's resistance N·Vt/I carries the shot noise; RS is in series.
    let rd = 1.5 * VT / i;
    let white = 2.0 * Q * i * rd * rd + 4.0 * K * T * 10.0;
    for point in 0..2 {
        close(power(&data, "V(onoise)", point), white, 1e-6);
    }

    // Flicker noise KF·I^AF/f.
    model.set("KF", 1e-14).unwrap();
    model.set("AF", 1.2).unwrap();
    let data = noise(&mut diode(i, model), "a", "I1", &[10.0, 1e3]);
    for (point, f) in [10.0, 1e3].into_iter().enumerate() {
        let flicker = 1e-14 * i.powf(1.2) / f * rd * rd;
        close(power(&data, "V(onoise)", point), white + flicker, 1e-6);
        assert!(flicker > 1e-3 * white, "the flicker noise shows");
    }
}

#[test]
fn a_diode_in_reverse_has_the_shot_noise_of_its_leakage() {
    let model = DiodeModel {
        is: 1e-9,
        ..DiodeModel::default()
    };
    let mut c = Circuit::new();
    let (a, b) = (c.node("a"), c.node("b"));
    c.add_device(VoltageSource::new("V1", a, GND, -5.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", a, b, 1e3).unwrap())
        .unwrap();
    c.add_device(Diode::new("D1", b, GND, model, 1.0).unwrap())
        .unwrap();
    let data = noise(&mut Simulator::new(c).unwrap(), "b", "V1", &[1.0]);
    // 1 nA through (nearly) 1 kΩ. SPICE3's cubic term adds 6e-6 of it at -5 V.
    close(power(&data, "V(D1)", 0), 2.0 * Q * 1e-9 * 1e6, 1e-4);
}

/// A common emitter stage: VB (through RS) biases the base, VC feeds RC.
fn stage(polarity: BjtPolarity, model: BjtModel, vb: f64, rs: Option<f64>) -> Simulator {
    let sign = if polarity == BjtPolarity::Npn {
        1.0
    } else {
        -1.0
    };
    let mut c = Circuit::new();
    let (vcc, col, b) = (c.node("vcc"), c.node("c"), c.node("b"));
    c.add_device(VoltageSource::new("VC", vcc, GND, sign * 10.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RC", vcc, col, 5e3).unwrap())
        .unwrap();
    match rs {
        None => c
            .add_device(VoltageSource::new("VB", b, GND, sign * vb).unwrap())
            .unwrap(),
        Some(ohms) => {
            let input = c.node("in");
            c.add_device(VoltageSource::new("VB", input, GND, sign * vb).unwrap())
                .unwrap();
            c.add_device(Resistor::new("RS", input, b, ohms).unwrap())
                .unwrap();
        }
    }
    c.add_device(Bjt::new("Q1", (col, b, GND), None, model, 1.0).unwrap())
        .unwrap();
    Simulator::new(c).unwrap()
}

fn current(sim: &mut Simulator, name: &str) -> f64 {
    sim.op().unwrap().signal(name).unwrap().values[0]
}

#[test]
fn a_transistor_has_the_shot_noise_of_its_collector_and_base_currents() {
    for polarity in [BjtPolarity::Npn, BjtPolarity::Pnp] {
        let model = BjtModel::new(polarity);
        // The base held by a source: only the collector's noise, in RC.
        let mut sim = stage(polarity, model.clone(), 0.75, None);
        let ic = current(&mut sim, "Ic(Q1)").abs();
        assert!(
            (1e-4..1.9e-3).contains(&ic),
            "{ic}: not in its active region"
        );
        let data = noise(&mut sim, "c", "VB", &[1e3]);
        close(power(&data, "V(Q1)", 0), 2.0 * Q * ic * 25e6, 1e-6);
        close(power(&data, "V(RC)", 0), 4.0 * K * T * 5e3, 1e-6);

        // The base behind 10 kΩ: the base current's noise, amplified, too.
        let mut model = model;
        model.set("kf", 1e-15).unwrap();
        model.set("af", 1.1).unwrap();
        let rs = 1e4;
        let mut sim = stage(polarity, model, 0.8, Some(rs));
        let (ic, ib) = (
            current(&mut sim, "Ic(Q1)").abs(),
            current(&mut sim, "Ib(Q1)").abs(),
        );
        assert!(
            (1e-4..1.9e-3).contains(&ic),
            "{ic}: not in its active region"
        );
        let (gm, rpi) = (ic / VT, VT / ib);
        let gain = gm * 5e3 * rs * rpi / (rs + rpi);
        for f in [1.0, 1e5] {
            let data = noise(&mut sim, "c", "VB", &[f]);
            let base = 2.0 * Q * ib + 1e-15 * ib.powf(1.1) / f;
            let expected = 2.0 * Q * ic * 25e6 + base * gain * gain;
            close(power(&data, "V(Q1)", 0), expected, 1e-5);
            close(
                power(&data, "V(RS)", 0),
                4.0 * K * T / rs * gain * gain,
                1e-5,
            );
        }
    }
}

/// In saturation the base-collector junction conducts too, and the noise is that of the
/// current in the collector's lead. The junction's slope loads the output: with
/// `Ic = IS·(e^(Vbe/Vt) - e^(Vbc/Vt)·(1 + 1/BR))`, it is `(IS·e^(Vbe/Vt) - Ic)/Vt`.
#[test]
fn a_saturated_transistors_collector_noise() {
    let mut sim = stage(
        BjtPolarity::Npn,
        BjtModel::new(BjtPolarity::Npn),
        0.85,
        None,
    );
    let ic = current(&mut sim, "Ic(Q1)");
    assert!(ic > 1.9e-3, "{ic}: not saturated");
    let slope = (1e-16 * (0.85 / VT).exp() - ic) / VT;
    let load = 1.0 / (1.0 / 5e3 + slope);
    let data = noise(&mut sim, "c", "VB", &[1e3]);
    close(power(&data, "V(Q1)", 0), 2.0 * Q * ic * load * load, 1e-6);
}

#[test]
fn a_transistors_resistances_have_thermal_noise() {
    // The difference that each makes in the noise at the collector, with the base and
    // the emitter held: RB in series with the base, RE with the emitter.
    let polarity = BjtPolarity::Npn;
    let total = |rb: f64, re: f64, rc: f64| {
        let mut model = BjtModel::new(polarity);
        (model.rb, model.re, model.rc) = (rb, re, rc);
        let mut sim = stage(polarity, model, 0.75, None);
        let ic = current(&mut sim, "Ic(Q1)");
        let ib = current(&mut sim, "Ib(Q1)");
        let data = noise(&mut sim, "c", "VB", &[1e3]);
        (power(&data, "V(Q1)", 0), ic, ib)
    };
    // RB = 200 Ω (does not fall: RBM is RB, too). Its voltage and that of the base
    // current in it reach the junction through the divider with rπ.
    let (with, ic, ib) = total(200.0, 0.0, 0.0);
    let (gm, rpi) = (ic / VT, VT / ib);
    let to_junction = rpi / (rpi + 200.0);
    let input = 4.0 * K * T * 200.0 * to_junction * to_junction
        + 2.0 * Q * ib * (200.0 * to_junction).powi(2);
    close(with, 25e6 * (2.0 * Q * ic + gm * gm * input), 1e-5);
    // RE = 100 Ω: the stage's current is divided by 1 + gm·RE/α.
    let (with, ic, ib) = total(0.0, 100.0, 0.0);
    let (gm, gpi) = (ic / VT, ib / VT);
    let loop_gain = 1.0 + (gm + gpi) * 100.0;
    let out = 4.0 * K * T * 100.0 * gm * gm
        // The collector's shot noise sees 1 + gπ·RE of the loop, the base's -gm·RE.
        + 2.0 * Q * ic * (1.0 + gpi * 100.0).powi(2)
        + 2.0 * Q * ib * (gm * 100.0).powi(2);
    close(with, 25e6 * out / (loop_gain * loop_gain), 1e-5);
    // RC inside the transistor, in series with a current source: no noise at c.
    let (with, ic, _) = total(0.0, 0.0, 100.0);
    close(with, 25e6 * 2.0 * Q * ic, 1e-6);
}

fn mos(model: MosModel, vgs: f64, vd: f64, rd: f64) -> Simulator {
    let sign = if model.polarity == MosPolarity::Nmos {
        1.0
    } else {
        -1.0
    };
    let mut c = Circuit::new();
    let (g, d, s) = (c.node("g"), c.node("d"), c.node("vd"));
    c.add_device(VoltageSource::new("VG", g, GND, sign * vgs).unwrap())
        .unwrap();
    c.add_device(VoltageSource::new("VD", s, GND, sign * vd).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RD", s, d, rd).unwrap())
        .unwrap();
    let geometry = MosGeometry {
        l: 2e-6,
        w: 20e-6,
        ..MosGeometry::default()
    };
    // The bulk well below everything, so that its diodes never conduct.
    let bulk = c.node("bulk");
    c.add_device(VoltageSource::new("VBULK", bulk, GND, sign * -5.0).unwrap())
        .unwrap();
    c.add_device(Mosfet::new("M1", (d, g, GND, bulk), model, &geometry).unwrap())
        .unwrap();
    Simulator::new(c).unwrap()
}

#[test]
fn a_mosfets_channel_noise() {
    for polarity in [MosPolarity::Nmos, MosPolarity::Pmos] {
        let mut model = MosModel::new(polarity);
        let vto = if polarity == MosPolarity::Nmos {
            1.0
        } else {
            -1.0
        };
        model.vto = Some(vto);
        model.kp = Some(5e-5);
        // KP·W/L
        let beta = 5e-4;
        // Saturation: 8/3·k·T·gm, with gm = β·(Vgs - Vto).
        let data = noise(&mut mos(model.clone(), 2.0, 5.0, 1e3), "d", "VG", &[1e3]);
        close(
            power(&data, "V(M1)", 0),
            8.0 / 3.0 * K * T * beta * 1e6,
            1e-6,
        );
        // No voltage across it: a resistor of 1/(β·(Vgs - Vto)) = 1 kΩ, in parallel with
        // RD: two equal resistors, whose noise together is that of 500 Ω.
        let data = noise(&mut mos(model.clone(), 3.0, 0.0, 1e3), "d", "VG", &[1e3]);
        close(power(&data, "V(onoise)", 0), 4.0 * K * T * 500.0, 1e-6);
        close(power(&data, "V(M1)", 0), 2.0 * K * T * 500.0, 1e-6);
        // Below the threshold there is no channel.
        let data = noise(&mut mos(model, 0.5, 5.0, 1e3), "d", "VG", &[1e3]);
        assert_eq!(power(&data, "V(M1)", 0), 0.0);
    }
}

/// Half way into the linear region: α = 1/2, so (1 + 1/2 + 1/4)/(1 + 1/2) = 7/6. With
/// drain and source exchanged, the noise is the same.
#[test]
fn a_mosfets_channel_noise_in_the_linear_region() {
    let mut model = MosModel::new(MosPolarity::Nmos);
    model.vto = Some(1.0);
    model.kp = Some(5e-5);
    let beta = 5e-4;
    let channel = 4.0 * K * T * 2.0 / 3.0 * beta * 2.0 * 7.0 / 6.0;
    // Vgs - Vto = 2 V and Vds = 1 V; the current is β·(2 - 0.5)·1 = 0.75 mA.
    let mut sim = mos(model.clone(), 3.0, 1.75, 1e3);
    close(current(&mut sim, "Id(M1)"), 0.75e-3, 1e-6);
    // gds = β·(2 - 1), in parallel with RD.
    let r = 1.0 / (beta + 1e-3);
    let data = noise(&mut sim, "d", "VG", &[1e3]);
    close(power(&data, "V(M1)", 0), channel * r * r, 1e-6);

    // Reversed: the drain 1 V below the source, the gate 3 V above the drain. The
    // drain's own voltage now drives the channel: gm + gds = β·2.
    let mut sim = mos(model, 2.0, -1.75, 1e3);
    close(current(&mut sim, "Id(M1)"), -0.75e-3, 1e-6);
    let r = 1.0 / (2.0 * beta + 1e-3);
    let data = noise(&mut sim, "d", "VG", &[1e3]);
    close(power(&data, "V(M1)", 0), channel * r * r, 1e-5);
}

#[test]
fn a_mosfets_flicker_noise() {
    let mut model = MosModel::new(MosPolarity::Nmos);
    model.vto = Some(1.0);
    model.kp = Some(5e-5);
    model.ld = 0.25e-6;
    model.set("kf", 1e-26).unwrap();
    model.set("af", 1.2).unwrap();
    // Leff = 1.5 µm: β = KP·W/Leff.
    let beta: f64 = 5e-5 * 20e-6 / 1.5e-6;
    let id = beta / 2.0;
    for tox in [Some(20e-9), None] {
        model.tox = tox;
        let cox = 3.9 * 8.854214871e-12 / tox.unwrap_or(100e-9);
        let data = noise(&mut mos(model.clone(), 2.0, 5.0, 1e3), "d", "VG", &[1.0]);
        let flicker = 1e-26 * id.powf(1.2) / (cox * 1.5e-6 * 1.5e-6);
        let thermal = 8.0 / 3.0 * K * T * beta;
        assert!(flicker > thermal);
        close(power(&data, "V(M1)", 0), (flicker + thermal) * 1e6, 1e-6);
    }
}

#[test]
fn a_mosfets_resistances_have_thermal_noise() {
    let mut model = MosModel::new(MosPolarity::Nmos);
    model.vto = Some(1.0);
    model.kp = Some(5e-5);
    model.rd = Some(300.0);
    model.rs = Some(200.0);
    let mut sim = mos(model, 3.0, 0.0, 1e3);
    let data = noise(&mut sim, "d", "VG", &[1.0]);
    // At Vds = 0 everything is a resistor: RD, RS and the 1 kΩ channel in series, and
    // the 1 kΩ outside in parallel with them.
    let inside = 1e3 + 300.0 + 200.0;
    let r = 1e3 * inside / (1e3 + inside);
    close(power(&data, "V(onoise)", 0), 4.0 * K * T * r, 1e-6);
}

#[test]
fn switches_have_the_noise_of_their_resistance() {
    let build = |device: &dyn Fn(NodeId, NodeId) -> Box<dyn simf_core::Device>, vc: f64| {
        let mut c = Circuit::new();
        let (a, ctl) = (c.node("a"), c.node("ctl"));
        c.add_device(CurrentSource::new("I1", GND, a, 0.0).unwrap())
            .unwrap();
        c.add_device(VoltageSource::new("VC", ctl, GND, vc).unwrap())
            .unwrap();
        c.add_boxed(device(a, ctl)).unwrap();
        power(
            &noise(&mut Simulator::new(c).unwrap(), "a", "I1", &[1.0]),
            "V(S1)",
            0,
        )
    };
    let sharp = |a: NodeId, ctl: NodeId| -> Box<dyn simf_core::Device> {
        let mut m = SwitchModel::new(SwitchKind::Voltage);
        m.ron = 50.0;
        m.roff = Some(1e6);
        Box::new(Switch::voltage_controlled("S1", (a, GND), (ctl, GND), m).unwrap())
    };
    close(build(&sharp, 1.0), 4.0 * K * T * 50.0, 1e-9);
    close(build(&sharp, -1.0), 4.0 * K * T * 1e6, 1e-9);
    let smooth = |a: NodeId, ctl: NodeId| -> Box<dyn simf_core::Device> {
        let mut m = SmoothSwitchModel::new(SwitchKind::Voltage);
        for (name, value) in [("ron", 10.0), ("roff", 1e5), ("von", 1.0), ("voff", 0.0)] {
            m.set(name, value).unwrap();
        }
        Box::new(SmoothSwitch::voltage_controlled("S1", (a, GND), (ctl, GND), m).unwrap())
    };
    close(build(&smooth, 2.0), 4.0 * K * T * 10.0, 1e-9);
    // Half way, PSpice's law gives the geometric mean: 1 kΩ.
    close(build(&smooth, 0.5), 4.0 * K * T * 1e3, 1e-9);
}

#[test]
fn flicker_parameters_out_of_range_are_errors() {
    let mut diode = DiodeModel::default();
    diode.set("kf", -1.0).unwrap();
    assert!(
        diode
            .validate()
            .unwrap_err()
            .contains("KF must not be negative")
    );
    let mut bjt = BjtModel::new(BjtPolarity::Npn);
    bjt.set("af", 0.0).unwrap();
    assert!(bjt.validate().unwrap_err().contains("AF must be positive"));
    let mut mos = MosModel::new(MosPolarity::Nmos);
    mos.set("kf", f64::NAN).unwrap();
    assert!(
        mos.validate()
            .unwrap_err()
            .contains("KF must not be negative")
    );
}

/// The small-signal gain and resistances of a common emitter stage: gain -gm·RC, input
/// rπ, output RC; and of an op-amp follower with a finite gain.
#[test]
fn transfer_functions() {
    let polarity = BjtPolarity::Npn;
    let mut sim = stage(polarity, BjtModel::new(polarity), 0.75, None);
    // Not from Ib(Q1): GMIN's 8 pA from the collector to the base is in it.
    let ic = current(&mut sim, "Ic(Q1)");
    let ib = ic / BjtModel::new(polarity).bf;
    let data = sim
        .transfer_function(&TransferFunction {
            output: v("c"),
            source: "VB".into(),
        })
        .unwrap();
    close(data.signals[0].values[0], -ic / VT * 5e3, 1e-6);
    close(data.signals[1].values[0], VT / ib, 1e-6);
    close(data.signals[2].values[0], 5e3, 1e-6);

    let mut c = Circuit::new();
    let (input, amp, out) = (c.node("in"), c.node("amp"), c.node("out"));
    c.add_device(VoltageSource::new("V1", input, GND, 1.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RIN", input, out, 1e6).unwrap())
        .unwrap();
    c.add_device(Vcvs::new("E1", (amp, GND), (input, out), 1e5).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RO", amp, out, 75.0).unwrap())
        .unwrap();
    let data = Simulator::new(c)
        .unwrap()
        .transfer_function(&TransferFunction {
            output: v("out"),
            source: "V1".into(),
        })
        .unwrap();
    // With no load the amplifier gives only the current of RIN. The loop of V1, RIN, RO
    // and the amplifier: 1/Rin = 1/(RIN·(1 + A) + RO).
    let input_resistance = 1e6 * (1.0 + 1e5) + 75.0;
    close(data.signals[1].values[0], input_resistance, 1e-9);
    close(
        data.signals[0].values[0],
        1.0 - 1e6 / input_resistance,
        1e-12,
    );
    // RIN || RO/(1 + A)
    close(
        data.signals[2].values[0],
        1.0 / (1e-6 + (1.0 + 1e5) / 75.0),
        1e-9,
    );
}
