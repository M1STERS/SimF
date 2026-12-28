//! The interface of parts simulated by events, with a small one: it reads `V(in)` and,
//! `td` later, drives its output to the value it read (or its complement), 0 or 1 V
//! behind 1 Ω.

use std::sync::{Arc, Mutex};

use simf_core::elements::{Capacitor, DigitalDriver, Resistor, VoltageSource};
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
    /// The precision it asks its crossings to be located to.
    resolution: Option<f64>,
    /// A warning for each change of its output, until taken.
    warnings: Vec<String>,
    /// For each change of its output, the events "F1 went high" (or low) at the change
    /// and, after it, "F1 saw high" at the crossing that caused it, until taken.
    events: Vec<(f64, String)>,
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
        self.warnings.clear();
        self.events.clear();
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
            let went = if value { "high" } else { "low" };
            self.warnings.push(format!("F1 went {went}"));
            self.events.push((at, format!("F1 went {went}")));
            let saw = if value ^ self.invert { "high" } else { "low" };
            self.events.push((at - self.td, format!("F1 saw {saw}")));
            // V(state) jumps.
            return Ok(true);
        }
        Ok(false)
    }
    fn take_changes(&mut self, out: &mut Vec<(usize, Segment)>) {
        out.append(&mut self.changes);
    }
    fn take_warnings(&mut self, out: &mut Vec<String>) {
        out.append(&mut self.warnings);
    }
    fn take_events(&mut self, out: &mut Vec<(f64, String)>) {
        out.append(&mut self.events);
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
    fn time_resolution(&self) -> Option<f64> {
        self.resolution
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
    resolved(input, watched, td, invert, None)
}

/// As [`circuit`], with a follower that asks for its crossings to be located to
/// `resolution`.
fn resolved(
    input: SourceValue,
    watched: &str,
    td: f64,
    invert: bool,
    resolution: Option<f64>,
) -> (Simulator, Shared) {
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
        resolution,
        warnings: Vec::new(),
        events: Vec::new(),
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
        resolution: None,
        warnings: Vec::new(),
        events: Vec::new(),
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
fn a_subsystems_warnings_are_the_simulators_each_once() {
    // V(in) is a 1 V pulse from 1 to 3 µs: the follower goes high and low, a warning
    // each. A second transient gives the same warnings, which are not repeated.
    let pulse = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![
            (0.0, 0.0),
            (1e-6, 0.0),
            (1.1e-6, 1.0),
            (3e-6, 1.0),
            (3.1e-6, 0.0),
        ],
    }));
    let (mut sim, _) = circuit(pulse, "in", 100e-9, false);
    sim.op().unwrap();
    assert!(sim.warnings().is_empty(), "{:?}", sim.warnings());
    sim.transient(&Transient::new(0.0, 5e-6)).unwrap();
    assert_eq!(sim.warnings(), ["F1 went high", "F1 went low"]);
    sim.transient(&Transient::new(0.0, 5e-6)).unwrap();
    assert_eq!(sim.warnings(), ["F1 went high", "F1 went low"]);
}

#[test]
fn a_subsystems_events_are_the_transients_in_time_order() {
    // The same pulse: V(in) crosses 0.25 V at 1.025 µs and 3.075 µs, and the follower
    // changes 100 ns after each. It gives each change's event before the event of its
    // crossing, dated earlier: the results list them in time order. A second transient
    // lists the same events, and the operating point none.
    let pulse = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![
            (0.0, 0.0),
            (1e-6, 0.0),
            (1.1e-6, 1.0),
            (3e-6, 1.0),
            (3.1e-6, 0.0),
        ],
    }));
    let (mut sim, _) = circuit(pulse, "in", 100e-9, false);
    let expected = [
        (1.025e-6, "F1 saw high"),
        (1.125e-6, "F1 went high"),
        (3.075e-6, "F1 saw low"),
        (3.175e-6, "F1 went low"),
    ];
    for _ in 0..2 {
        let tran = sim.transient(&Transient::new(0.0, 5e-6)).unwrap();
        assert_eq!(tran.events.len(), expected.len(), "{:?}", tran.events);
        for (event, (time, what)) in tran.events.iter().zip(expected) {
            assert_eq!((event.what.as_str(), event.sweep), (what, None));
            assert!((event.time - time).abs() < 1e-12, "{event:?}");
        }
    }
    assert!(sim.op().unwrap().events.is_empty());
}

#[test]
fn events_at_the_same_time_keep_the_order_they_were_given_in() {
    // With no delay, the follower's change and its crossing are at the same time: it
    // gives "went" first, then "saw", and the results keep that order.
    let pulse = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 0.0), (1e-6, 0.0), (1.1e-6, 1.0)],
    }));
    let (mut sim, _) = circuit(pulse, "in", 0.0, false);
    let tran = sim.transient(&Transient::new(0.0, 2e-6)).unwrap();
    let got: Vec<&str> = tran.events.iter().map(|e| e.what.as_str()).collect();
    assert_eq!(got, ["F1 went high", "F1 saw high"], "{:?}", tran.events);
    assert_eq!(tran.events[0].time, tran.events[1].time);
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
fn a_loop_through_the_analog_circuit_with_no_operating_point_starts_from_power_on() {
    // The follower inverts what it reads from its own output.
    let (mut sim, _) = circuit(SourceValue::dc(0.0), "out", 200e-9, true);
    let error = sim.op().unwrap_err();
    assert!(
        matches!(&error, SimError::SubsystemCycle { parts, .. } if parts == &["F1"]),
        "{error}"
    );
    let message = error.to_string();
    assert!(
        message.contains("the followers `F1` keep changing")
            && message.ends_with("a transient starts it from power-on"),
        "{message}"
    );
    // A transient starts as `uic` would, and says why.
    let spec = Transient::new(0.0, 1e-6);
    let fallen = sim.transient(&spec).unwrap_or_else(|e| panic!("{e}"));
    // The test follower also gives a warning at each change of its output.
    let power_on = |sim: &Simulator| -> Vec<String> {
        sim.warnings()
            .iter()
            .filter(|w| w.starts_with("the circuit has no operating point"))
            .cloned()
            .collect()
    };
    let notes = power_on(&sim);
    assert_eq!(notes.len(), 1, "{:?}", sim.warnings());
    assert!(
        notes[0]
            .starts_with("the circuit has no operating point (the followers `F1` keep changing)"),
        "{}",
        notes[0]
    );
    let (mut asked, _) = circuit(SourceValue::dc(0.0), "out", 200e-9, true);
    let uic = Transient { uic: true, ..spec };
    assert_eq!(fallen, asked.transient(&uic).unwrap());
    assert!(power_on(&asked).is_empty(), "{:?}", asked.warnings());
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
fn an_input_exactly_at_its_threshold_reads_high_and_stays_so() {
    // 0.25 V against 0.25 V, and 2.5 V against half of 5 V: high at every time point.
    let at_supply = supplied(SourceValue::dc(5.0), SourceValue::dc(2.5), false, None);
    let plain = circuit(SourceValue::dc(0.25), "in", 1e-9, false);
    for (mut sim, log) in [plain, at_supply] {
        let tran = sim.transient(&Transient::new(0.0, 1e-6)).unwrap();
        let log = log.lock().unwrap();
        assert!(log.crossings.is_empty(), "{:?}", log.crossings);
        assert!(values(&tran, "V(state)").iter().all(|&v| v == 1.0));
    }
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

/// The time points of a transient.
fn times(ds: &Dataset) -> &[f64] {
    &ds.axis.as_ref().unwrap().values
}

#[test]
fn a_subsystem_may_ask_for_its_crossings_to_be_located_more_finely() {
    // V(in) ramps from 0 to 1 V over 1 s and crosses 0.25 V at 250 ms. A crossing is
    // read at the first point after it, which must be within 1e-9 of tstop (1 ns) of it,
    // or within what the subsystem asks for, if that is finer: 10 ps here.
    let ramp = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 0.0), (1.0, 1.0)],
    }));
    let mut gaps = Vec::new();
    for resolution in [None, Some(10e-12)] {
        let (mut sim, log) = resolved(ramp.clone(), "in", 1e-3, false, resolution);
        let tran = sim.transient(&Transient::new(0.0, 1.0)).unwrap();
        let crossings = log.lock().unwrap().crossings.clone();
        assert_eq!(crossings.len(), 1, "{crossings:?}");
        let at = crossings[0].0;
        assert!((at - 0.25).abs() < 1e-12, "{at}");
        let after = times(&tran)
            .iter()
            .copied()
            .find(|&t| t >= at)
            .expect("a point after the crossing");
        gaps.push(after - at);
    }
    // Without a resolution the step ends within 1 ns, but not within 10 ps.
    assert!(gaps[0] <= 1e-9 && gaps[0] > 10e-12, "{gaps:?}");
    assert!(gaps[1] <= 10e-12, "{gaps:?}");
}

#[test]
fn after_a_jump_the_step_is_short_enough_for_the_finest_resolution() {
    // The output jumps 1 ms after the crossing: the step after it is at most half the
    // tolerance, so that a watch on a node that jumped with it crosses within it.
    let ramp = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 0.0), (1.0, 1.0)],
    }));
    for (resolution, tolerance) in [(None, 1e-9), (Some(10e-12), 10e-12)] {
        let (mut sim, _) = resolved(ramp.clone(), "in", 1e-3, false, resolution);
        let tran = sim.transient(&Transient::new(0.0, 1.0)).unwrap();
        let time = times(&tran);
        let out = values(&tran, "V(out)");
        let k = (1..out.len())
            .find(|&k| out[k] != out[k - 1])
            .expect("the output jumps");
        let step = time[k] - time[k - 1];
        assert!(
            step <= 0.5 * tolerance * (1.0 + 1e-6),
            "{resolution:?}: step {step} after the jump"
        );
    }
}

/// What a planner was asked: where each look-ahead ends, the time of each advance, and
/// each change it made, with the time of the advance that made it.
#[derive(Debug, Default, Clone)]
struct Plan {
    looks: Vec<f64>,
    advances: Vec<f64>,
    made: Vec<(f64, f64)>,
    /// Advances past the furthest look-ahead.
    beyond: Vec<f64>,
}

/// A part that toggles its output at the times `toggles`, but finds each one only once
/// it has looked ahead to it, as a processor finds its next pin change by running its
/// program ahead. It may also want time points where nothing changes.
#[derive(Debug)]
struct Planner {
    drivers: Vec<DriverOutput>,
    toggles: Vec<f64>,
    next: usize,
    seen: f64,
    value: bool,
    changes: Vec<(usize, Segment)>,
    plan: Arc<Mutex<Plan>>,
    /// Where it wants a time point.
    looks: Vec<f64>,
    looked: usize,
    /// Its toggles are not announced: it finds them only where it wanted a point.
    silent: bool,
}

impl Subsystem for Planner {
    fn name(&self) -> &str {
        "planners"
    }
    fn watches(&self) -> &[Watch] {
        &[]
    }
    fn drivers(&self) -> &[DriverOutput] {
        &self.drivers
    }
    fn signals(&self) -> &[String] {
        &[]
    }
    fn reset(&mut self) {
        self.next = 0;
        self.seen = 0.0;
        self.looked = 0;
        self.value = false;
        self.changes.clear();
    }
    fn settle(&mut self, _inputs: &[bool], _settling: Settling) -> Result<Vec<String>, SimError> {
        self.changes.push((0, Segment::constant(0.0, 1.0)));
        Ok(Vec::new())
    }
    fn start(&mut self, _inputs: &[bool]) -> Result<(), SimError> {
        self.changes.push((0, Segment::constant(0.0, 1.0)));
        Ok(())
    }
    fn input_changed(&mut self, _watch: usize, _value: bool, _time: f64) {
        unreachable!("a planner watches nothing")
    }
    fn look_ahead(&mut self, until: f64) -> Result<(), SimError> {
        self.plan.lock().unwrap().looks.push(until);
        self.seen = self.seen.max(until);
        Ok(())
    }
    fn next_event(&mut self) -> Option<f64> {
        self.toggles
            .get(self.next)
            .copied()
            .filter(|&at| at <= self.seen && !self.silent)
    }
    fn next_look(&mut self) -> Option<f64> {
        self.looks.get(self.looked).copied()
    }
    fn next_corner(&mut self, _time: f64) -> Option<f64> {
        None
    }
    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        let mut plan = self.plan.lock().unwrap();
        plan.advances.push(time);
        while self.looks.get(self.looked).is_some_and(|&at| at <= time) {
            self.looked += 1;
        }
        if time > self.seen {
            plan.beyond.push(time);
        }
        let mut jumped = false;
        while let Some(&at) = self.toggles.get(self.next)
            && at <= time
            && at <= self.seen
        {
            self.value = !self.value;
            self.changes.push((
                0,
                Segment {
                    start: at,
                    from: level(!self.value),
                    to: level(self.value),
                    duration: 0.0,
                    tau: 0.0,
                    conductance: 1.0,
                },
            ));
            plan.made.push((at, time));
            self.next += 1;
            jumped = true;
        }
        Ok(jumped)
    }
    fn take_changes(&mut self, out: &mut Vec<(usize, Segment)>) {
        out.append(&mut self.changes);
    }
    fn record(&self, _time: f64, _x: Solution<'_>, _out: &mut Vec<f64>) {}
    fn record_ac(&self, _x: AcSolution<'_>, _out: &mut Vec<Complex64>) {}
}

#[test]
fn a_subsystem_looks_ahead_to_the_end_of_each_step() {
    // The planner finds each toggle only by looking ahead to it: the transient tells it,
    // before each step, where the step will end at the latest, so each toggle becomes a
    // breakpoint and is made exactly at its time, and no step ends beyond what it saw.
    let toggles = vec![123.4e-6, 456.7e-6, 789.1e-6];
    let mut c = Circuit::new();
    let out = c.node("out");
    c.add_device(Resistor::new("R1", out, NodeId::GROUND, 1.0).unwrap())
        .unwrap();
    let mut driver = DigitalDriver::new("P1", NodeId::GROUND);
    driver.add_output(out, 0.0).unwrap();
    c.add_device(driver).unwrap();
    let plan = Arc::new(Mutex::new(Plan::default()));
    c.add_subsystem(Box::new(Planner {
        drivers: vec![DriverOutput {
            device: "P1".into(),
            output: 0,
        }],
        toggles: toggles.clone(),
        next: 0,
        seen: 0.0,
        value: false,
        changes: Vec::new(),
        plan: Arc::clone(&plan),
        looks: Vec::new(),
        looked: 0,
        silent: false,
    }));
    let mut sim = Simulator::new(c).unwrap();
    let tran = sim.transient(&Transient::new(0.0, 1e-3)).unwrap();
    let plan = plan.lock().unwrap().clone();
    assert!(!plan.looks.is_empty());
    assert!(plan.beyond.is_empty(), "advanced beyond: {:?}", plan.beyond);
    let made: Vec<(f64, f64)> = toggles.iter().map(|&t| (t, t)).collect();
    assert_eq!(plan.made, made);
    let (time, v) = (times(&tran), values(&tran, "V(out)"));
    for (k, &at) in toggles.iter().enumerate() {
        let i = time
            .iter()
            .position(|&t| t == at)
            .expect("a point at the toggle");
        // Half the drive across the 1 Ω load once it is high.
        let high = if k % 2 == 0 { 0.5 } else { 0.0 };
        assert!((v[i + 1] - high).abs() < 1e-12, "after {at}: {}", v[i + 1]);
    }
}

#[test]
fn a_look_ahead_covers_a_step_that_ends_on_a_corner_just_past_it() {
    // Fixed steps of `tmax`: the step from 99·tmax wants to end at 100·tmax, but a
    // source's corner lies within `hmin` after it, so the step ends on the corner. The
    // planner's toggle between the two is covered by the look-ahead, which reaches
    // `hmin` past the step's end, and is made at its time.
    let tmax = 2f64.powi(-20);
    let tstop = 2f64.powi(-12);
    let hmin = (1e-11 * tmax).max(1e-14 * tstop);
    let end = 100.0 * tmax;
    let (corner, toggle) = (end + 0.5 * hmin, end + 0.25 * hmin);
    let mut c = Circuit::new();
    let (out, src) = (c.node("out"), c.node("src"));
    c.add_device(Resistor::new("R1", out, NodeId::GROUND, 1.0).unwrap())
        .unwrap();
    let pwl = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 0.0), (corner, 0.0), (tstop, 1.0)],
    }));
    c.add_device(VoltageSource::with_value("V1", src, NodeId::GROUND, pwl).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", src, NodeId::GROUND, 1.0).unwrap())
        .unwrap();
    let mut driver = DigitalDriver::new("P1", NodeId::GROUND);
    driver.add_output(out, 0.0).unwrap();
    c.add_device(driver).unwrap();
    let plan = Arc::new(Mutex::new(Plan::default()));
    c.add_subsystem(Box::new(Planner {
        drivers: vec![DriverOutput {
            device: "P1".into(),
            output: 0,
        }],
        toggles: vec![toggle],
        next: 0,
        seen: 0.0,
        value: false,
        changes: Vec::new(),
        plan: Arc::clone(&plan),
        looks: Vec::new(),
        looked: 0,
        silent: false,
    }));
    let mut sim = Simulator::new(c).unwrap();
    let spec = Transient {
        tmax: Some(tmax),
        fixed_step: true,
        ..Transient::new(0.0, tstop)
    };
    sim.transient(&spec).unwrap();
    let plan = plan.lock().unwrap().clone();
    assert!(plan.beyond.is_empty(), "advanced beyond: {:?}", plan.beyond);
    assert_eq!(plan.made, [(toggle, toggle)]);
}

/// The multiples of `every` in 3 ms.
fn multiples(every: f64) -> Vec<f64> {
    (1..)
        .map(|k| f64::from(k) * every)
        .take_while(|&t| t < 3e-3)
        .collect()
}

/// 1 V behind 1 kΩ charging 1 µF (τ = 1 ms) from 0 V for 3 ms, beside a planner that
/// toggles its own output at `toggles` and wants a time point at each of `looks`.
fn charging(toggles: Vec<f64>, looks: Vec<f64>, silent: bool) -> (Dataset, u64) {
    let mut c = Circuit::new();
    let (src, rc, out) = (c.node("src"), c.node("rc"), c.node("out"));
    c.add_device(VoltageSource::new("V1", src, NodeId::GROUND, 1.0).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R1", src, rc, 1e3).unwrap())
        .unwrap();
    c.add_device(Capacitor::new("C1", rc, NodeId::GROUND, 1e-6).unwrap())
        .unwrap();
    c.add_device(Resistor::new("R2", out, NodeId::GROUND, 1.0).unwrap())
        .unwrap();
    let mut driver = DigitalDriver::new("P1", NodeId::GROUND);
    driver.add_output(out, 0.0).unwrap();
    c.add_device(driver).unwrap();
    c.add_subsystem(Box::new(Planner {
        drivers: vec![DriverOutput {
            device: "P1".into(),
            output: 0,
        }],
        toggles,
        next: 0,
        seen: 0.0,
        value: false,
        changes: Vec::new(),
        plan: Arc::default(),
        looks,
        looked: 0,
        silent,
    }));
    let mut sim = Simulator::new(c).unwrap();
    let tran = sim
        .transient(&Transient {
            uic: true,
            ..Transient::new(0.0, 3e-3)
        })
        .unwrap();
    (tran, sim.stats().rejected_steps)
}

/// The largest error of `V(rc)` against 1 − e^(−t/τ).
fn charging_error(tran: &Dataset) -> f64 {
    times(tran)
        .iter()
        .zip(values(tran, "V(rc)"))
        .map(|(t, v)| (v - (1.0 - (-t / 1e-3).exp())).abs())
        .fold(0.0, f64::max)
}

#[test]
fn a_look_does_not_restart_the_integration() {
    // The steps of the charging alone grow to 60 µs. With a point wanted every 10 µs,
    // they soon span each interval in one: a corner there would restart the integration
    // with a tenth of the step, several points in each.
    let every = 10e-6;
    let (alone, _) = charging(vec![], vec![], false);
    let (looking, rejected) = charging(vec![], multiples(every), false);
    let time = times(&looking);
    for k in 1..300 {
        let at = f64::from(k) * every;
        assert!(time.contains(&at), "no point at {at}");
    }
    let late = time.iter().filter(|&&t| t > 1.0005e-3).count();
    assert_eq!(
        late, 200,
        "a point at each look from 1.01 ms to 3 ms, and no other"
    );
    assert_eq!(rejected, 0);
    let (few, many) = (charging_error(&alone), charging_error(&looking));
    assert!(many <= few, "{many} V with the looks, {few} V without");
}

#[test]
fn every_subsystem_gets_a_point_where_it_looks() {
    // Three planners whose looks interleave, the later ones given both first and last.
    let node = |k: usize| format!("out{k}");
    let looks = |k: usize| -> Vec<f64> {
        let first = [2e-4, 1e-4, 3e-4][k];
        (0..3).map(|m| first + 3e-4 * f64::from(m)).collect()
    };
    let mut c = Circuit::new();
    for k in 0..3 {
        let out = c.node(&node(k));
        c.add_device(Resistor::new(format!("R{k}"), out, NodeId::GROUND, 1.0).unwrap())
            .unwrap();
        let device = format!("P{k}");
        let mut driver = DigitalDriver::new(device.clone(), NodeId::GROUND);
        driver.add_output(out, 0.0).unwrap();
        c.add_device(driver).unwrap();
        c.add_subsystem(Box::new(Planner {
            drivers: vec![DriverOutput { device, output: 0 }],
            toggles: Vec::new(),
            next: 0,
            seen: 0.0,
            value: false,
            changes: Vec::new(),
            plan: Arc::default(),
            looks: looks(k),
            looked: 0,
            silent: false,
        }));
    }
    let mut sim = Simulator::new(c).unwrap();
    let tran = sim
        .transient(&Transient {
            tmax: Some(1e-3),
            ..Transient::new(0.0, 1e-2)
        })
        .unwrap();
    for at in (0..3).flat_map(looks) {
        assert!(times(&tran).contains(&at), "no point at {at}");
    }
}

#[test]
fn after_a_look_the_steps_go_on_as_long_as_they_were() {
    // Two points wanted a nanosecond apart at 2 ms: the step of a nanosecond between
    // them does not make the next one short.
    let (alone, _) = charging(vec![], vec![], false);
    let (looking, _) = charging(vec![], vec![2e-3, 2e-3 + 1e-9], false);
    let after = |ds: &Dataset| times(ds).iter().filter(|&&t| t > 2.000002e-3).count();
    assert!(
        after(&looking) <= after(&alone) + 1,
        "{} points after the looks, {} without",
        after(&looking),
        after(&alone)
    );
}

#[test]
fn a_look_where_a_driver_changes_is_a_corner() {
    // The output toggles at 500 µs, where a point is wanted too: announced as a change,
    // or found only once the solver is there, the steps are the same.
    let (announced, _) = charging(vec![500e-6], multiples(100e-6), false);
    let (found, _) = charging(vec![500e-6], multiples(100e-6), true);
    let (quiet, _) = charging(vec![], multiples(100e-6), false);
    assert_eq!(times(&found), times(&announced));
    assert_eq!(values(&found, "V(out)"), values(&announced, "V(out)"));
    // A change restarts the integration; the look alone does not.
    assert!(times(&quiet).len() < times(&found).len());
}
