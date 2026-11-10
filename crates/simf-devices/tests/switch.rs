//! Switch circuits: hysteresis in DC sweeps and transients, and current control.

use simf_core::elements::{Resistor, VoltageSource};
use simf_core::waveform::{PiecewiseLinear, SourceValue, Waveform};
use simf_core::{Circuit, DcSweep, NodeId, SimError, Simulator, Transient};
use simf_devices::{Switch, SwitchKind, SwitchModel};

const GND: NodeId = NodeId::GROUND;

fn model(kind: SwitchKind) -> SwitchModel {
    let mut m = SwitchModel::new(kind);
    m.threshold = 2.5;
    m.hysteresis = 0.5;
    m.ron = 10.0;
    m.roff = Some(1e6);
    m
}

/// `V1 ctl 0 <control>; V2 in 0 1; R1 in out 990; S1 out 0 ctl 0 <model>`: the output
/// is 1·10/1000 = 10 mV with the switch on, about 1 V with it off.
fn divider(control: SourceValue, on: bool) -> Circuit {
    let mut c = Circuit::new();
    let (ctl, input, out) = (c.node("ctl"), c.node("in"), c.node("out"));
    c.add_device(VoltageSource::with_value("V1", ctl, GND, control).unwrap())
        .unwrap();
    c.add_device(VoltageSource::new("V2", input, GND, 1.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", input, out, 990.0).unwrap())
        .unwrap();
    let s = Switch::voltage_controlled("S1", (out, GND), (ctl, GND), model(SwitchKind::Voltage))
        .unwrap();
    c.add_device(if on { s.initially_on() } else { s }).unwrap();
    c
}

const ON: f64 = 0.01;
const OFF: f64 = 1e6 / (1e6 + 990.0);

#[test]
fn operating_point_inside_the_band_depends_on_the_initial_state() {
    for (volts, on, expected) in [
        (0.0, false, OFF),
        (5.0, false, ON),
        (2.5, false, OFF),
        (2.5, true, ON),
        (1.0, true, OFF),
    ] {
        let op = Simulator::new(divider(SourceValue::dc(volts), on))
            .unwrap()
            .op()
            .unwrap();
        let out = op.signal("V(out)").unwrap().values[0];
        assert!((out - expected).abs() < 1e-9, "{volts} V, on={on}: {out}");
        let i = op.signal("I(S1)").unwrap().values[0];
        let g = if expected == ON { 0.1 } else { 1e-6 };
        assert!((i - g * out).abs() < 1e-15, "{i}");
    }
}

#[test]
fn dc_sweeps_show_the_hysteresis() {
    let mut sim = Simulator::new(divider(SourceValue::dc(0.0), false)).unwrap();
    let state = |sweep: &simf_core::Dataset| -> Vec<bool> {
        sweep
            .signal("V(out)")
            .unwrap()
            .values
            .iter()
            .map(|&v| v < 0.5)
            .collect()
    };
    let up = sim
        .dc_sweep(&DcSweep {
            source: "V1".into(),
            start: 0.0,
            stop: 5.0,
            step: 0.25,
        })
        .unwrap();
    // Turns on above 3 V.
    let on: Vec<bool> = (0..=20).map(|k| f64::from(k) * 0.25 > 3.0).collect();
    assert_eq!(state(&up), on);
    let down = sim
        .dc_sweep(&DcSweep {
            source: "V1".into(),
            start: 5.0,
            stop: 0.0,
            step: -0.25,
        })
        .unwrap();
    // The second sweep starts from scratch at 5 V (on) and turns off below 2 V.
    let on: Vec<bool> = (0..=20).map(|k| 5.0 - f64::from(k) * 0.25 >= 2.0).collect();
    assert_eq!(state(&down), on);
}

#[test]
fn transients_keep_the_state_between_the_trip_points() {
    // 0 -> 2.8 V (stays off) -> 3.2 V (on) -> 2.2 V (stays on) -> 1.8 V (off) -> 2.8 V.
    let points = vec![
        (0.0, 0.0),
        (1e-3, 2.8),
        (2e-3, 2.8),
        (2.001e-3, 3.2),
        (3e-3, 3.2),
        (3.001e-3, 2.2),
        (4e-3, 2.2),
        (4.001e-3, 1.8),
        (5e-3, 1.8),
        (5.001e-3, 2.8),
    ];
    let control = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear { points }));
    let mut sim = Simulator::new(divider(control, false)).unwrap();
    let mut spec = Transient::new(0.0, 6e-3);
    spec.tmax = Some(1e-4);
    let tran = sim.transient(&spec).unwrap();
    let times = &tran.axis.as_ref().unwrap().values;
    let out = &tran.signal("V(out)").unwrap().values;
    for (&t, &v) in times.iter().zip(out) {
        let expected = if (2.001e-3..4.001e-3).contains(&t) {
            ON
        } else {
            OFF
        };
        // Points strictly between the edges' breakpoints.
        let near_edge = [2e-3, 3e-3, 4e-3, 5e-3]
            .iter()
            .any(|&edge| t > edge && t < edge + 1e-6);
        if !near_edge {
            assert!((v - expected).abs() < 1e-9, "t = {t}: {v}");
        }
    }
}

#[test]
fn current_controlled_switch_follows_the_source_current() {
    // V1 drives 1 mA·k through R1 = 1 kΩ; W1 is on above 1.5 mA.
    let build = |volts: f64| {
        let mut c = Circuit::new();
        let (a, input, out) = (c.node("a"), c.node("in"), c.node("out"));
        c.add_device(VoltageSource::new("V1", a, GND, volts).unwrap())
            .unwrap();
        c.add_device(Resistor::new("R1", a, GND, 1e3).unwrap())
            .unwrap();
        c.add_device(VoltageSource::new("V2", input, GND, 1.0).unwrap())
            .unwrap();
        c.add_device(Resistor::new("R2", input, out, 990.0).unwrap())
            .unwrap();
        let mut m = model(SwitchKind::Current);
        m.threshold = -1.5e-3;
        m.hysteresis = 0.0;
        // The current through V1 flows from its + node through the source: -V1/R1.
        c.add_device(Switch::current_controlled("W1", (out, GND), "V1", m).unwrap())
            .unwrap();
        c
    };
    for (volts, expected) in [(1.0, ON), (2.0, OFF)] {
        let op = Simulator::new(build(volts)).unwrap().op().unwrap();
        let out = op.signal("V(out)").unwrap().values[0];
        assert!((out - expected).abs() < 1e-9, "{volts} V: {out}");
    }
}

#[test]
fn a_current_switch_needs_a_voltage_source() {
    let mut c = Circuit::new();
    let a = c.node("a");
    c.add_device(Resistor::new("R1", a, GND, 1.0).unwrap())
        .unwrap();
    c.add_device(
        Switch::current_controlled("W1", (a, GND), "Vmissing", model(SwitchKind::Current)).unwrap(),
    )
    .unwrap();
    let err = Simulator::new(c).unwrap_err();
    assert!(matches!(err, SimError::InvalidControl { .. }), "{err}");
}
