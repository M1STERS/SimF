//! The interface of parts simulated by events, with a small one: it reads `V(in)` and,
//! `td` later, drives its output to the value it read (or its complement), 0 or 1 V
//! behind 1 Ω.

use std::sync::{Arc, Mutex};

use simf_core::elements::{DigitalDriver, Resistor, VoltageSource};
use simf_core::waveform::{PiecewiseLinear, SourceValue, Waveform};
use simf_core::{
    AcSolution, Circuit, Complex64, Dataset, DcSweep, DriverOutput, NodeId, Segment, Settling,
    SimError, Simulator, Solution, Subsystem, Transient, Watch,
};

/// What a follower was told: every crossing (time, value), how it settled each time,
/// how many times it started without settling, and the supply voltages it sampled.
#[derive(Debug, Default, Clone)]
struct Log {
    crossings: Vec<(f64, bool)>,
    settles: Vec<Settling>,
    starts: usize,
    samples: Vec<f64>,
}

type Shared = Arc<Mutex<Log>>;

#[derive(Debug)]
struct Follower {
    watches: Vec<Watch>,
    drivers: Vec<DriverOutput>,
    signals: Vec<String>,
    td: f64,
    invert: bool,
    value: bool,
    pending: Option<(f64, bool)>,
    changes: Vec<(usize, Segment)>,
    log: Shared,
    /// The voltages it samples.
    supplies: Vec<(NodeId, NodeId)>,
    /// The conductance behind its output.
    g: f64,
    /// When given, the conductance is this many siemens per volt of the sampled supply.
    g_per_volt: Option<f64>,
}

fn level(value: bool) -> f64 {
    if value { 1.0 } else { 0.0 }
}

impl Subsystem for Follower {
    fn name(&self) -> &str {
        "followers"
    }
    fn watches(&self) -> &[Watch] {
        &self.watches
    }
    fn drivers(&self) -> &[DriverOutput] {
        &self.drivers
    }
    fn signals(&self) -> &[String] {
        &self.signals
    }
    fn reset(&mut self) {
        self.value = false;
        self.pending = None;
        self.changes.clear();
    }
    fn settle(&mut self, inputs: &[bool], settling: Settling) -> Result<Vec<String>, SimError> {
        self.log.lock().unwrap().settles.push(settling);
        let wanted = inputs[0] ^ self.invert;
        let changed = wanted != self.value;
        self.value = wanted;
        self.pending = None;
        self.changes
            .push((0, Segment::constant(level(wanted), self.g)));
        Ok(if changed {
            vec!["F1".into()]
        } else {
            Vec::new()
        })
    }
    fn start(&mut self, inputs: &[bool]) -> Result<(), SimError> {
        self.log.lock().unwrap().starts += 1;
        // Low, as just switched on; what it reads shows td later.
        self.changes.push((0, Segment::constant(0.0, self.g)));
        let wanted = inputs[0] ^ self.invert;
        if wanted {
            self.pending = Some((self.td, wanted));
        }
        Ok(())
    }
    fn input_changed(&mut self, _watch: usize, value: bool, time: f64) {
        self.log.lock().unwrap().crossings.push((time, value));
        self.pending = Some((time + self.td, value ^ self.invert));
    }
    fn next_event(&mut self) -> Option<f64> {
        self.pending.map(|(at, _)| at)
    }
    fn next_corner(&mut self, _time: f64) -> Option<f64> {
        None
    }
    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        if let Some((at, value)) = self.pending
            && at <= time
        {
            self.pending = None;
            self.changes.push((
                0,
                Segment {
                    start: at,
                    from: level(self.value),
                    to: level(value),
                    duration: 0.0,
                    tau: 0.0,
                    conductance: self.g,
                },
            ));
            self.value = value;
            // V(state) jumps.
            return Ok(true);
        }
        Ok(false)
    }
    fn take_changes(&mut self, out: &mut Vec<(usize, Segment)>) {
        out.append(&mut self.changes);
    }
    fn record(&self, _time: f64, _x: Solution<'_>, out: &mut Vec<f64>) {
        out.push(level(self.value));
    }
    fn record_ac(&self, _x: AcSolution<'_>, out: &mut Vec<Complex64>) {
        out.push(Complex64::new(0.0, 0.0));
    }
    fn supplies(&self) -> &[(NodeId, NodeId)] {
        &self.supplies
    }
    fn sample(&mut self, values: &[f64]) -> Vec<String> {
        self.log.lock().unwrap().samples.push(values[0]);
        if let Some(k) = self.g_per_volt {
            let g = k * values[0];
            if (g - self.g).abs() > 1e-12 {
                self.g = g;
                return vec!["F1".into()];
            }
        }
        Vec::new()
    }
}

/// `V(in)` from `input`; the follower drives `out`, loaded by 1 Ω. Its watch reads
/// `watched`.
fn circuit(input: SourceValue, watched: &str, td: f64, invert: bool) -> (Simulator, Shared) {
    let mut c = Circuit::new();
    let (input_node, out) = (c.node("in"), c.node("out"));
    c.add_device(VoltageSource::with_value("V1", input_node, NodeId::GROUND, input).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", input_node, NodeId::GROUND, 1e3).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", out, NodeId::GROUND, 1.0).unwrap())
        .unwrap();
    let mut driver = DigitalDriver::new("F1", NodeId::GROUND);
    driver.add_output(out, 0.0).unwrap();
    c.add_device(driver).unwrap();
    let watched = c.node(watched);
    let log = Shared::default();
    c.add_subsystem(Box::new(Follower {
        watches: vec![Watch {
            p: watched,
            n: NodeId::GROUND,
            supply: None,
            rising: 0.25,
            falling: 0.25,
        }],
        drivers: vec![DriverOutput {
            device: "F1".into(),
            output: 0,
        }],
        signals: vec!["V(state)".into()],
        td,
        invert,
        value: false,
        pending: None,
        changes: Vec::new(),
        log: Arc::clone(&log),
        supplies: Vec::new(),
        g: 1.0,
        g_per_volt: None,
    }));
    (Simulator::new(c).unwrap(), log)
}

/// A follower supplied by `V(vcc)` from `vcc`: it reads `V(in)` from `input` against
/// half its supply (inverted if `invert`), and its output switches to VCC or to ground
/// through its conductance (1 S, or `g_per_volt` siemens per volt of the supply), into
/// 1 Ω.
fn supplied(
    vcc: SourceValue,
    input: SourceValue,
    invert: bool,
    g_per_volt: Option<f64>,
) -> (Simulator, Shared) {
    let mut c = Circuit::new();
    let (input_node, out, supply) = (c.node("in"), c.node("out"), c.node("vcc"));
    c.add_device(VoltageSource::with_value("V1", input_node, NodeId::GROUND, input).unwrap())
        .unwrap();
    c.add_device(VoltageSource::with_value("VCC", supply, NodeId::GROUND, vcc).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", out, NodeId::GROUND, 1.0).unwrap())
        .unwrap();
    let mut driver = DigitalDriver::new("F1", NodeId::GROUND).supplied_by(supply);
    driver.add_output(out, 0.0).unwrap();
    c.add_device(driver).unwrap();
    let log = Shared::default();
    c.add_subsystem(Box::new(Follower {
        watches: vec![Watch {
            p: input_node,
            n: NodeId::GROUND,
            supply: Some(supply),
            rising: 0.5,
            falling: 0.5,
        }],
        drivers: vec![DriverOutput {
            device: "F1".into(),
            output: 0,
        }],
        signals: vec!["V(state)".into()],
        td: 10e-9,
        invert,
        value: false,
        pending: None,
        changes: Vec::new(),
        log: Arc::clone(&log),
        supplies: vec![(supply, NodeId::GROUND)],
        g: 1.0,
        g_per_volt,
    }));
    (Simulator::new(c).unwrap(), log)
}

fn ramp(to: f64) -> SourceValue {
    SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 0.0), (1e-6, to)],
    }))
}

fn values<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name).unwrap().values
}

#[test]
fn a_crossing_is_located_and_the_change_it_schedules_is_a_breakpoint() {
    // V(in) ramps from 0 to 1 V over 1 µs: it crosses 0.25 V at 250 ns, and the output
    // goes high 213 ns later, at 463 ns (where no step ends by chance), to 0.5 V across
    // R2.
    let ramp = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 0.0), (1e-6, 1.0)],
    }));
    let (mut sim, log) = circuit(ramp, "in", 213e-9, false);
    let tran = sim.transient(&Transient::new(0.0, 2e-6)).unwrap();
    let crossings = log.lock().unwrap().crossings.clone();
    assert_eq!(crossings.len(), 1, "{crossings:?}");
    let (at, value) = crossings[0];
    assert!(value && (at - 250e-9).abs() < 1e-14, "{at}");

    let time = &tran.axis.as_ref().unwrap().values;
    let out = values(&tran, "V(out)");
    let k = time
        .iter()
        .position(|&t| (t - 463e-9).abs() < 1e-15)
        .expect("a time point at the change");
    // The point at the change is solved before it; the next one after.
    assert_eq!(out[k], 0.0);
    assert!((out[k + 1] - 0.5).abs() < 1e-12, "{}", out[k + 1]);
    assert!(out[..k].iter().all(|&v| v == 0.0));
    assert!(out[k + 1..].iter().all(|&v| (v - 0.5).abs() < 1e-12));
    // The reported signal follows the value the follower drives.
    let state = values(&tran, "V(state)");
    assert_eq!((state[k], state[k + 1]), (0.0, 1.0));
}

#[test]
fn a_dc_solution_settles_the_subsystem() {
    let (mut sim, _) = circuit(SourceValue::dc(1.0), "in", 200e-9, false);
    let op = sim.op().unwrap();
    assert!((values(&op, "V(out)")[0] - 0.5).abs() < 1e-12);
    assert_eq!(values(&op, "V(state)"), [1.0]);
    // Again, from the start: every analysis resets it.
    let op = sim.op().unwrap();
    assert!((values(&op, "V(out)")[0] - 0.5).abs() < 1e-12);
    // The transient starts from the same operating point.
    let tran = sim.transient(&Transient::new(0.0, 1e-6)).unwrap();
    assert!((values(&tran, "V(out)")[0] - 0.5).abs() < 1e-12);
}

#[test]
fn a_loop_through_the_analog_circuit_with_no_operating_point_is_an_error() {
    // The follower inverts what it reads from its own output.
    let (mut sim, _) = circuit(SourceValue::dc(0.0), "out", 200e-9, true);
    let error = sim.op().unwrap_err();
    assert!(
        matches!(&error, SimError::SubsystemCycle { parts, .. } if parts == &["F1"]),
        "{error}"
    );
    let message = error.to_string();
    assert!(
        message.contains("the followers `F1` keep changing"),
        "{message}"
    );
}

#[test]
fn with_uic_the_watches_read_the_initial_conditions() {
    // No DC solution: the follower starts, without settling, from V(in) = 0 V, the
    // initial condition, so the source's 1 V at the first step is a crossing at once,
    // and the output goes high td later.
    let (mut sim, log) = circuit(SourceValue::dc(1.0), "in", 200e-9, false);
    let spec = Transient {
        uic: true,
        ..Transient::new(0.0, 1e-6)
    };
    let tran = sim.transient(&spec).unwrap();
    let log = log.lock().unwrap().clone();
    assert_eq!((log.starts, log.settles.len()), (1, 0));
    let crossings = log.crossings;
    assert_eq!(crossings.len(), 1, "{crossings:?}");
    let out = values(&tran, "V(out)");
    assert_eq!(out[1], 0.0);
    assert!((out.last().unwrap() - 0.5).abs() < 1e-12);
}

#[test]
fn the_later_points_of_a_dc_sweep_settle_from_the_last_one() {
    // V(in) from 0 to 1 V: the watch reads high from 0.25 V. The analysis starts by
    // settling with every watch low; the first point is from scratch, the others are
    // reached from the one before.
    let (mut sim, log) = circuit(SourceValue::dc(0.0), "in", 200e-9, false);
    let sweep = DcSweep {
        source: "V1".into(),
        start: 0.0,
        stop: 1.0,
        step: 0.5,
    };
    let ds = sim.dc_sweep(&sweep).unwrap();
    assert_eq!(values(&ds, "V(state)"), [0.0, 1.0, 1.0]);
    let settles = log.lock().unwrap().settles.clone();
    assert_eq!(settles, [Settling::FromScratch, Settling::FromLastPoint]);
    // An operating point is from scratch, also after a sweep.
    log.lock().unwrap().settles.clear();
    sim.op().unwrap();
    assert!(
        log.lock()
            .unwrap()
            .settles
            .iter()
            .all(|&s| s == Settling::FromScratch)
    );
}

#[test]
fn a_watch_with_a_supply_reads_a_fraction_of_it() {
    // V(in) is 2.5 V, read against half of V(vcc), which ramps from 0 to 10 V over 1 µs.
    // Unpowered at t = 0, the input reads low; it reads high as soon as the supply rises,
    // and low again once half the supply passes 2.5 V, at 500 ns.
    let (mut sim, log) = supplied(ramp(10.0), SourceValue::dc(2.5), false, None);
    let op = sim.op().unwrap();
    assert_eq!(values(&op, "V(state)"), [0.0]);
    sim.transient(&Transient::new(0.0, 1e-6)).unwrap();
    let crossings = log.lock().unwrap().crossings.clone();
    assert_eq!(crossings.len(), 2, "{crossings:?}");
    assert!(crossings[0].1 && crossings[0].0 < 1e-12, "{crossings:?}");
    assert!(
        !crossings[1].1 && (crossings[1].0 - 500e-9).abs() < 1e-14,
        "{crossings:?}"
    );
}

#[test]
fn a_driver_with_a_supply_switches_its_output_to_it() {
    // High: 1 Ω to VCC into 1 Ω, so half the supply, and the load's current comes out of
    // the supply. Low: 1 Ω to ground.
    let (mut sim, _) = supplied(SourceValue::dc(4.0), SourceValue::dc(3.0), false, None);
    let op = sim.op().unwrap();
    assert!((values(&op, "V(out)")[0] - 2.0).abs() < 1e-12);
    assert!((values(&op, "I(VCC)")[0] + 2.0).abs() < 1e-12);
    let (mut sim, _) = supplied(SourceValue::dc(4.0), SourceValue::dc(1.0), false, None);
    let op = sim.op().unwrap();
    assert!(values(&op, "V(out)")[0].abs() < 1e-12);
    assert!(values(&op, "I(VCC)")[0].abs() < 1e-12);
    // A supply that steps from 4 to 6 V, with the input above half of either: the high
    // output follows it at once.
    let step = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 4.0), (500e-9, 4.0), (501e-9, 6.0)],
    }));
    let (mut sim, _) = supplied(step, SourceValue::dc(3.5), false, None);
    let tran = sim.transient(&Transient::new(0.0, 1e-6)).unwrap();
    let out = values(&tran, "V(out)");
    assert!((out[0] - 2.0).abs() < 1e-12 && (out.last().unwrap() - 3.0).abs() < 1e-12);
}

#[test]
fn the_subsystems_sample_their_supplies() {
    // The follower's conductance is V(vcc)/8 siemens: sampled at the operating point it
    // is 0.5 S at 4 V, and the circuit is solved again with it. It inverts its input,
    // which stays low, so its output is high from the start and only the sample
    // changes it.
    let (mut sim, log) = supplied(
        SourceValue::dc(4.0),
        SourceValue::dc(1.0),
        true,
        Some(1.0 / 8.0),
    );
    let op = sim.op().unwrap();
    assert!((values(&op, "V(out)")[0] - 4.0 / 3.0).abs() < 1e-12);
    assert!(log.lock().unwrap().samples.contains(&4.0));
    // A transient samples at every point it accepts.
    log.lock().unwrap().samples.clear();
    let tran = sim.transient(&Transient::new(0.0, 1e-6)).unwrap();
    let points = tran.axis.as_ref().unwrap().values.len();
    let samples = log.lock().unwrap().samples.len();
    assert!(samples >= points - 1, "{samples} samples, {points} points");
}
