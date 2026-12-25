//! `.tf`, `.noise` and `.ac list` on linear circuits, against their closed forms: the
//! resistance of dividers, Johnson and Nyquist's `4·k·T·R`, and the `k·T/C` of a
//! capacitor.

use std::f64::consts::{PI, TAU};

use simf_core::elements::{Capacitor, CurrentSource, Inductor, Resistor, Vcvs, VoltageSource};
use simf_core::{
    AcScale, AcSweep, AnalysisKind, Circuit, Dataset, DcSweep, FrequencySweep, NodeId, Noise,
    Output, SignalKind, SimError, Simulator, TransferFunction, Transient, total_noise,
};

const GND: NodeId = NodeId::GROUND;
/// 4·k·T at 27 °C, with the SI value of k.
const FOUR_KT: f64 = 4.0 * 1.380649e-23 * 300.15;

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

fn at(data: &Dataset, signal: &str, point: usize) -> f64 {
    let names: Vec<&String> = data.signals.iter().map(|s| &s.name).collect();
    data.signal(signal)
        .unwrap_or_else(|| panic!("no {signal} in {names:?}"))
        .values[point]
}

fn tf(sim: &mut Simulator, output: Output, source: &str) -> Dataset {
    sim.transfer_function(&TransferFunction {
        output,
        source: source.into(),
    })
    .unwrap()
}

fn noise(sim: &mut Simulator, output: Output, source: &str, frequencies: &[f64]) -> Dataset {
    sim.noise(&Noise {
        output,
        source: source.into(),
        frequencies: FrequencySweep::List(frequencies.to_vec()),
    })
    .unwrap()
}

/// `V1 in 0 10`, `R1 in out 1k`, `R2 out 0 2k`.
fn divider() -> Simulator {
    let mut c = Circuit::new();
    let (input, out) = (c.node("in"), c.node("out"));
    c.add_device(VoltageSource::new("V1", input, GND, 10.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", input, out, 1e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", out, GND, 2e3).unwrap())
        .unwrap();
    Simulator::new(c).unwrap()
}

#[test]
fn the_transfer_function_of_a_divider() {
    let mut sim = divider();
    let data = tf(&mut sim, v("out"), "v1");
    assert_eq!(data.analysis, AnalysisKind::TransferFunction);
    assert_eq!((data.axis.is_none(), data.len()), (true, 1));
    let named: Vec<(&str, SignalKind)> = data
        .signals
        .iter()
        .map(|s| (s.name.as_str(), s.kind))
        .collect();
    assert_eq!(
        named,
        [
            ("Transfer_function", SignalKind::Ratio),
            ("V1#Input_impedance", SignalKind::Resistance),
            ("output_impedance_at_V(out)", SignalKind::Resistance),
        ]
    );
    close(at(&data, "Transfer_function", 0), 2.0 / 3.0, 1e-12);
    close(at(&data, "V1#Input_impedance", 0), 3e3, 1e-12);
    close(at(&data, "output_impedance_at_V(out)", 0), 2e3 / 3.0, 1e-12);

    // Across R1, whose ends are the output: the source is a short, so R1 || R2 again.
    let across = Output::Voltage {
        p: "in".into(),
        n: Some("out".into()),
    };
    let data = tf(&mut sim, across, "V1");
    close(at(&data, "Transfer_function", 0), 1.0 / 3.0, 1e-12);
    close(
        at(&data, "output_impedance_at_V(in,out)", 0),
        2e3 / 3.0,
        1e-12,
    );
}

#[test]
fn the_transfer_function_to_a_current() {
    // The current into V1's plus is minus that of the loop, whose resistance is 3 kΩ.
    let data = tf(&mut divider(), Output::Current("V1".into()), "V1");
    assert_eq!(data.signals[0].kind, SignalKind::Conductance);
    close(at(&data, "Transfer_function", 0), -1.0 / 3e3, 1e-12);
    close(at(&data, "output_impedance_at_I(V1)", 0), 3e3, 1e-12);
}

#[test]
fn the_transfer_function_of_a_current_source() {
    // I1 pushes into `a`; R1 to ground, and R2 to `b`, R3 to ground.
    let mut c = Circuit::new();
    let (a, b) = (c.node("a"), c.node("b"));
    c.add_device(CurrentSource::new("I1", GND, a, 1e-3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", a, GND, 1e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", a, b, 2e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R3", b, GND, 3e3).unwrap())
        .unwrap();
    let data = tf(&mut Simulator::new(c).unwrap(), v("b"), "I1");
    assert_eq!(data.signals[0].kind, SignalKind::Resistance);
    // 1k || 5k = 833.33 Ω, and 3/5 of its voltage at b.
    close(at(&data, "Transfer_function", 0), 500.0, 1e-12);
    close(at(&data, "I1#Input_impedance", 0), 5e3 / 6.0, 1e-12);
    // 3k || (2k + 1k): the source is open.
    close(at(&data, "output_impedance_at_V(b)", 0), 1.5e3, 1e-12);
}

#[test]
fn a_source_that_gives_no_current_sees_an_infinite_resistance() {
    // The input of a controlled source draws nothing.
    let mut c = Circuit::new();
    let (input, out) = (c.node("in"), c.node("out"));
    c.add_device(VoltageSource::new("V1", input, GND, 1.0).unwrap())
        .unwrap();
    c.add_device(Vcvs::new("E1", (out, GND), (input, GND), 5.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("RL", out, GND, 1e3).unwrap())
        .unwrap();
    let data = tf(&mut Simulator::new(c).unwrap(), v("out"), "V1");
    assert_eq!(at(&data, "Transfer_function", 0), 5.0);
    assert_eq!(at(&data, "V1#Input_impedance", 0), f64::INFINITY);
    assert_eq!(at(&data, "output_impedance_at_V(out)", 0), 0.0);
}

#[test]
fn outputs_and_sources_that_do_not_exist_are_errors() {
    let run = |output: Output, source: &str| {
        let frequencies = FrequencySweep::List(vec![1.0]);
        let source = source.to_string();
        let a = divider()
            .transfer_function(&TransferFunction {
                output: output.clone(),
                source: source.clone(),
            })
            .unwrap_err();
        let b = divider()
            .noise(&Noise {
                output,
                source,
                frequencies,
            })
            .unwrap_err();
        assert_eq!(a, b);
        a
    };
    assert_eq!(run(v("x"), "V1"), SimError::UnknownNode("x".into()));
    assert_eq!(run(v("out"), "V2"), SimError::UnknownDevice("V2".into()));
    assert_eq!(run(v("out"), "R1"), SimError::NotASource("R1".into()));
    assert_eq!(
        run(Output::Current("Vx".into()), "V1"),
        SimError::UnknownDevice("Vx".into())
    );
    let error = run(Output::Current("R1".into()), "V1");
    assert_eq!(error, SimError::NoBranchCurrent("R1".into()));
    assert!(
        error.to_string().contains("0 V source in series"),
        "{error}"
    );
}

#[test]
fn resistors_give_johnson_noise() {
    let data = noise(&mut divider(), v("out"), "V1", &[1.0, 1e6]);
    assert_eq!(data.analysis, AnalysisKind::Noise);
    assert_eq!(data.axis.as_ref().unwrap().values, vec![1.0, 1e6]);
    let kinds: Vec<(&str, SignalKind)> = data
        .signals
        .iter()
        .map(|s| (s.name.as_str(), s.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("V(onoise)", SignalKind::VoltageNoise),
            ("V(inoise)", SignalKind::VoltageNoise),
            ("gain", SignalKind::Ratio),
            ("V(R1)", SignalKind::VoltageNoise),
            ("V(R2)", SignalKind::VoltageNoise),
        ]
    );
    // The output is R1 || R2 = 2/3 kΩ, whose noise is that of one such resistor.
    let parallel = 2e3 / 3.0;
    for point in 0..2 {
        close(
            at(&data, "V(onoise)", point),
            (FOUR_KT * parallel).sqrt(),
            1e-12,
        );
        close(at(&data, "gain", point), 2.0 / 3.0, 1e-12);
        close(
            at(&data, "V(inoise)", point),
            (FOUR_KT * parallel).sqrt() * 1.5,
            1e-12,
        );
        // Each resistor's own: a current 4kT/R through the parallel resistance.
        close(
            at(&data, "V(R1)", point),
            (FOUR_KT / 1e3).sqrt() * parallel,
            1e-12,
        );
        close(
            at(&data, "V(R2)", point),
            (FOUR_KT / 2e3).sqrt() * parallel,
            1e-12,
        );
    }
}

/// An amplifier's stages are not alike in both directions, so this fails if the adjoint
/// equations are not the transposed ones.
#[test]
fn noise_is_amplified_from_input_to_output_only() {
    let mut c = Circuit::new();
    let (input, a, b, out) = (c.node("in"), c.node("a"), c.node("b"), c.node("out"));
    c.add_device(VoltageSource::new("V1", input, GND, 0.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", input, a, 1e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", a, GND, 4e3).unwrap())
        .unwrap();
    c.add_device(Vcvs::new("E1", (b, GND), (a, GND), -20.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R3", b, out, 5e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R4", out, GND, 5e3).unwrap())
        .unwrap();
    let mut sim = Simulator::new(c).unwrap();
    let data = noise(&mut sim, v("out"), "V1", &[1e3]);
    // 800 Ω at a, times 20 and halved; and 2.5 kΩ at the output.
    let amplified = FOUR_KT * 800.0 * 100.0;
    let own = FOUR_KT * 2.5e3;
    close(at(&data, "V(onoise)", 0), (amplified + own).sqrt(), 1e-12);
    // 0.8·20/2
    close(at(&data, "gain", 0), 8.0, 1e-12);
    close(
        at(&data, "V(inoise)", 0),
        (amplified + own).sqrt() / 8.0,
        1e-12,
    );
    // Noise at the output does not reach the input.
    let data = noise(&mut sim, v("a"), "V1", &[1e3]);
    close(at(&data, "V(onoise)", 0), (FOUR_KT * 800.0).sqrt(), 1e-12);
    assert_eq!(at(&data, "V(R3)", 0), 0.0);
}

/// The noise of a resistor in a capacitor's band adds up to k·T/C, whatever the
/// resistance.
#[test]
fn the_noise_on_a_capacitor_adds_up_to_kt_over_c() {
    let capacitance = 1e-12;
    for resistance in [1e3, 1e5] {
        let mut c = Circuit::new();
        let (input, out) = (c.node("in"), c.node("out"));
        c.add_device(VoltageSource::new("V1", input, GND, 0.0).unwrap())
            .unwrap();
        c.add_device(Resistor::new("R1", input, out, resistance).unwrap())
            .unwrap();
        c.add_device(Capacitor::new("C1", out, GND, capacitance).unwrap())
            .unwrap();
        let corner = 1.0 / (TAU * resistance * capacitance);
        let sweep = AcSweep {
            scale: AcScale::Decade,
            points: 200,
            start: corner / 1e4,
            stop: corner * 1e4,
        };
        let data = Simulator::new(c)
            .unwrap()
            .noise(&Noise {
                output: v("out"),
                source: "V1".into(),
                frequencies: sweep.into(),
            })
            .unwrap();
        let f = &data.axis.as_ref().unwrap().values;
        for (point, &f) in f.iter().enumerate() {
            let expected = (FOUR_KT * resistance / (1.0 + (f / corner).powi(2))).sqrt();
            close(at(&data, "V(onoise)", point), expected, 1e-11);
        }
        // The part of the band: 2/π·(atan(f1/fc) - atan(f0/fc)).
        let part = 2.0 / PI * (1e4f64.atan() - 1e-4f64.atan());
        let expected = (1.380649e-23 * 300.15 / capacitance * part).sqrt();
        let total = total_noise(f, &data.signal("V(onoise)").unwrap().values).unwrap();
        close(total, expected, 1e-5);
        // 64.4 µV for 1 pF, the figure every textbook gives.
        close(total, 64.4e-6, 1e-3);
    }
}

/// Between two nodes: R1 = 1 kΩ from the source to b, R2 = 3 kΩ from b to ground. The
/// voltage across R1 is a quarter of the source's, and its noise is that of R1 ∥ R2.
#[test]
fn the_noise_between_two_nodes() {
    let mut c = Circuit::new();
    let (a, b) = (c.node("a"), c.node("b"));
    c.add_device(VoltageSource::new("V1", a, GND, 1.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", a, b, 1e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", b, GND, 3e3).unwrap())
        .unwrap();
    let output = Output::Voltage {
        p: "a".into(),
        n: Some("b".into()),
    };
    let data = noise(&mut Simulator::new(c).unwrap(), output, "V1", &[1e3]);
    close(at(&data, "gain", 0), 0.25, 1e-12);
    close(at(&data, "V(onoise)", 0), (FOUR_KT * 750.0).sqrt(), 1e-9);
}

/// With no gain, no noise at the source would give the output's: it is infinite, also
/// where the output has none.
#[test]
fn input_noise_without_gain_is_infinite() {
    let mut c = Circuit::new();
    let (a, b, d) = (c.node("a"), c.node("b"), c.node("d"));
    for (name, node) in [("V1", a), ("V2", b)] {
        c.add_device(VoltageSource::new(name, node, GND, 1.0).unwrap())
            .unwrap();
    }
    c.add_device(Resistor::new("R1", b, d, 1e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", d, GND, 1e3).unwrap())
        .unwrap();
    let mut sim = Simulator::new(c).unwrap();
    for (output, noisy) in [("b", false), ("d", true)] {
        let data = noise(&mut sim, v(output), "V1", &[1.0, 10.0]);
        assert_eq!(at(&data, "V(onoise)", 0) > 0.0, noisy);
        assert_eq!(at(&data, "V(inoise)", 0), f64::INFINITY, "{output}");
    }
}

#[test]
fn an_inductors_series_resistance_has_noise() {
    // Rser and L in series with C: 4kTR·|1/(1 - ω²LC + jωRC)|².
    let (l, r, cap) = (1e-3, 50.0, 1e-9);
    let mut c = Circuit::new();
    let (input, out) = (c.node("in"), c.node("out"));
    c.add_device(VoltageSource::new("V1", input, GND, 0.0).unwrap())
        .unwrap();
    c.add_device(
        Inductor::new("L1", input, out, l)
            .unwrap()
            .with_series_resistance(r)
            .unwrap(),
    )
    .unwrap();
    c.add_device(Capacitor::new("C1", out, GND, cap).unwrap())
        .unwrap();
    let frequencies = [1e3, 1.59e5, 1e6];
    let data = noise(
        &mut Simulator::new(c).unwrap(),
        v("out"),
        "V1",
        &frequencies,
    );
    for (point, f) in frequencies.into_iter().enumerate() {
        let w = TAU * f;
        let gain = 1.0 / (1.0 - w * w * l * cap).hypot(w * r * cap);
        close(at(&data, "gain", point), gain, 1e-9);
        close(
            at(&data, "V(onoise)", point),
            (FOUR_KT * r).sqrt() * gain,
            1e-9,
        );
        close(at(&data, "V(inoise)", point), (FOUR_KT * r).sqrt(), 1e-12);
    }
}

#[test]
fn the_noise_of_a_current_output_and_a_current_source() {
    // The current of a 0 V source through 1 kΩ: 4kT/R in A²/Hz.
    let mut c = Circuit::new();
    let a = c.node("a");
    c.add_device(VoltageSource::new("V1", a, GND, 0.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", a, GND, 1e3).unwrap())
        .unwrap();
    let mut sim = Simulator::new(c).unwrap();
    let data = noise(&mut sim, Output::Current("V1".into()), "V1", &[1.0]);
    assert_eq!(data.signals[0].name, "I(onoise)");
    assert_eq!(data.signals[0].kind, SignalKind::CurrentNoise);
    assert_eq!(data.signals[1].name, "V(inoise)");
    assert_eq!(data.signals[2].kind, SignalKind::Conductance);
    close(at(&data, "I(onoise)", 0), (FOUR_KT / 1e3).sqrt(), 1e-12);
    close(at(&data, "I(R1)", 0), (FOUR_KT / 1e3).sqrt(), 1e-12);

    // Referred to a current source, the noise of R1 is a current too.
    let mut c = Circuit::new();
    let a = c.node("a");
    c.add_device(CurrentSource::new("I1", GND, a, 0.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", a, GND, 1e3).unwrap())
        .unwrap();
    let data = noise(&mut Simulator::new(c).unwrap(), v("a"), "I1", &[1.0]);
    assert_eq!(data.signals[1].name, "I(inoise)");
    assert_eq!(data.signals[1].kind, SignalKind::CurrentNoise);
    assert_eq!(data.signals[2].kind, SignalKind::Resistance);
    close(at(&data, "I(inoise)", 0), (FOUR_KT / 1e3).sqrt(), 1e-12);
}

/// `V1 in 0 sin/AC`, `R1 in out`, `C1 out 0`.
fn low_pass() -> Simulator {
    use simf_core::waveform::{AcStimulus, SourceValue};
    let mut c = Circuit::new();
    let (input, out) = (c.node("in"), c.node("out"));
    let value = SourceValue {
        ac: Some(AcStimulus {
            magnitude: 1.0,
            phase: 0.0,
        }),
        ..SourceValue::dc(2.0)
    };
    c.add_device(VoltageSource::with_value("V1", input, GND, value).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", input, out, 1e3).unwrap())
        .unwrap();
    c.add_device(Capacitor::new("C1", out, GND, 1e-6).unwrap())
        .unwrap();
    Simulator::new(c).unwrap()
}

#[test]
fn an_ac_analysis_at_a_list_of_frequencies() {
    let list = FrequencySweep::List(vec![1e3, 50.0, 159.0]);
    let data = low_pass().ac_over(&list).unwrap();
    let f = data.axis.as_ref().unwrap().values.clone();
    assert_eq!(f, vec![50.0, 159.0, 1e3]);
    let out = data.signal("V(out)").unwrap();
    for (point, f) in f.into_iter().enumerate() {
        // 1/(1 + jωRC)
        let x = TAU * f * 1e-3;
        let d = 1.0 + x * x;
        let value = out.complex(point);
        assert!((value.re - 1.0 / d).abs() < 1e-12, "{value}");
        assert!((value.im + x / d).abs() < 1e-12, "{value}");
    }
}

/// What is not recorded changes nothing in what is.
#[test]
fn recorded_signals_are_the_same_bits() {
    let run = |keep: bool| -> Vec<Dataset> {
        let mut sim = low_pass();
        assert_eq!(
            sim.signal_names(),
            ["V(in)", "V(out)", "I(V1)", "I(R1)", "I(C1)"]
        );
        if keep {
            sim.record_where(|name| name == "V(out)" || name == "I(C1)");
        }
        let sweep = DcSweep {
            source: "V1".into(),
            start: 0.0,
            stop: 1.0,
            step: 0.25,
        };
        let mut start = Transient::new(0.0, 2e-3);
        start.uic = true;
        vec![
            sim.op().unwrap(),
            sim.dc_sweep(&sweep).unwrap(),
            sim.transient(&start).unwrap(),
            sim.ac_over(&FrequencySweep::List(vec![1.0, 1e3])).unwrap(),
        ]
    };
    for (all, kept) in run(false).iter().zip(run(true)) {
        let names: Vec<&str> = kept.signals.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["V(out)", "I(C1)"]);
        assert_eq!(all.axis, kept.axis);
        assert!(!kept.is_empty());
        for signal in &kept.signals {
            assert_eq!(all.signal(&signal.name), Some(signal));
        }
    }
}

#[test]
fn nothing_recorded_keeps_the_axis() {
    let mut sim = low_pass();
    sim.record_where(|_| false);
    let data = sim.ac_over(&FrequencySweep::List(vec![1.0, 2.0])).unwrap();
    assert!(data.signals.is_empty());
    assert_eq!(data.len(), 2);
}
