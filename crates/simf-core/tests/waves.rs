//! Waveforms of single parts, stored and used again (`analysis/parts/waves.rs`), against exact
//! solutions: everything here is a resistor and a capacitor behind the output of a chip, so
//! each voltage is a sequence of exponentials.

use std::sync::{Arc, Mutex};

use simf_core::elements::{
    Capacitor, CurrentSource, DigitalDriver, Resistor, StateSwitch, VoltageSource,
};
use simf_core::waveform::{PiecewiseLinear, SourceValue, Waveform};
use simf_core::{
    AcSolution, Circuit, Complex64, Condition, Dataset, DcEdge, Device, DriverOutput, Formula,
    LoadContext, NodeId, Recording, Rule, Segment, Settling, SetupContext, SignalKind, SimError,
    SimOptions, Simulator, Slot, Solution, Stamper, Stretch, Subsystem, Tape, Transient, Watch,
};
use simf_expr::{Draws, Names};

const GND: NodeId = NodeId::GROUND;
/// The supply, the resistance of the chip's outputs, and that behind them.
const VDD: f64 = 5.0;
const ROUT: f64 = 50.0;
const R: f64 = 950.0;
/// Each of two resistors in series on the supply, which draw nothing else.
const IDLE: f64 = 1e9;
/// The output's resistance and `R`.
const OHMS: f64 = 1e3;

type Told = Arc<Mutex<Vec<(f64, usize, bool)>>>;

/// A chip that sets its outputs, high or low, at given times, and keeps what its inputs read.
#[derive(Debug)]
struct Player {
    drivers: Vec<DriverOutput>,
    /// (When, which output, high or low), in order.
    changes: Vec<(f64, usize, bool)>,
    /// The resistance of the output after each change, if not `ROUT`.
    ohms: Vec<f64>,
    next: usize,
    due: Vec<(usize, Segment)>,
    watches: Vec<Watch>,
    told: Told,
}

impl Subsystem for Player {
    fn name(&self) -> &str {
        "player"
    }
    fn watches(&self) -> &[Watch] {
        &self.watches
    }
    fn drivers(&self) -> &[DriverOutput] {
        &self.drivers
    }
    fn signals(&self) -> &[String] {
        &[]
    }
    fn reset(&mut self) {
        self.next = 0;
        self.due.clear();
    }
    fn settle(&mut self, _: &[bool], _: Settling) -> Result<Vec<String>, SimError> {
        Ok(Vec::new())
    }
    fn start(&mut self, _: &[bool]) -> Result<(), SimError> {
        Ok(())
    }
    fn input_changed(&mut self, watch: usize, value: bool, time: f64) {
        self.told.lock().unwrap().push((time, watch, value));
    }
    fn next_event(&mut self) -> Option<f64> {
        self.changes.get(self.next).map(|c| c.0)
    }
    fn next_corner(&mut self, _: f64) -> Option<f64> {
        None
    }
    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        while let Some(&(at, output, high)) = self.changes.get(self.next).filter(|c| c.0 <= time) {
            let ohms = self.ohms.get(self.next).copied().unwrap_or(ROUT);
            let conductance = 1.0 / ohms;
            self.due.push((
                output,
                Segment {
                    conductance,
                    ..level(at, high)
                },
            ));
            self.next += 1;
        }
        Ok(false)
    }
    fn take_changes(&mut self, out: &mut Vec<(usize, Segment)>) {
        out.append(&mut self.due);
    }
    fn record(&self, _: f64, _: Solution<'_>, _: &mut Vec<f64>) {}
    fn record_ac(&self, _: AcSolution<'_>, _: &mut Vec<Complex64>) {}
}

/// An output of a CMOS stage from `start` on.
fn level(start: f64, high: bool) -> Segment {
    Segment {
        start,
        ..Segment::constant(f64::from(u8::from(high)), 1.0 / ROUT)
    }
}

/// `outputs` outputs supplied by V1, low at first, each through `R` to the node a0, a1...,
/// with the capacitance `farads` to ground there; `changes` is what the chip does.
struct Bench {
    circuit: Circuit,
    nodes: Vec<NodeId>,
    player: Player,
}

fn bench(farads: &[f64], changes: Vec<(f64, usize, bool)>) -> Bench {
    bench_on(SourceValue::dc(VDD), farads, changes)
}

/// The same on another supply.
fn bench_on(supply: SourceValue, farads: &[f64], changes: Vec<(f64, usize, bool)>) -> Bench {
    let mut c = Circuit::new();
    let vdd = c.node("vdd");
    c.add_device(VoltageSource::with_value("V1", vdd, GND, supply).unwrap())
        .unwrap();
    // (A second part: a circuit that is all one part is solved as a whole.)
    let half = c.node("half");
    for (name, p, n) in [("Rhigh", vdd, half), ("Rlow", half, GND)] {
        c.add_device(Resistor::new(name, p, n, IDLE).unwrap())
            .unwrap();
    }
    let mut driver = DigitalDriver::new("U1", GND).supplied_by(vdd);
    let (mut nodes, mut drivers) = (Vec::new(), Vec::new());
    for (k, &farads) in farads.iter().enumerate() {
        let (pin, a) = (c.node(&format!("p{k}")), c.node(&format!("a{k}")));
        let output = driver.add_output(pin, 0.0).unwrap();
        driver.push(output, level(0.0, false));
        drivers.push(DriverOutput {
            device: "U1".into(),
            output,
        });
        c.add_device(Resistor::new(format!("R{k}"), pin, a, R).unwrap())
            .unwrap();
        c.add_device(Capacitor::new(format!("C{k}"), a, GND, farads).unwrap())
            .unwrap();
        nodes.push(a);
    }
    c.add_device(driver).unwrap();
    let player = Player {
        drivers,
        changes,
        ohms: Vec::new(),
        next: 0,
        due: Vec::new(),
        watches: Vec::new(),
        told: Arc::default(),
    };
    Bench {
        circuit: c,
        nodes,
        player,
    }
}

impl Bench {
    /// An input of the chip on `p` against `n`.
    fn watch(&mut self, p: NodeId, n: NodeId, rising: f64, falling: f64) {
        self.player.watches.push(Watch {
            p,
            n,
            supply: None,
            rising,
            falling,
        });
    }

    fn simulator(mut self, options: SimOptions) -> (Simulator, Told) {
        let told = Arc::clone(&self.player.told);
        self.circuit.add_subsystem(Box::new(self.player));
        (
            Simulator::with_options(self.circuit, options).unwrap(),
            told,
        )
    }
}

fn options() -> SimOptions {
    SimOptions {
        reltol: 1e-4,
        ..SimOptions::default()
    }
}

/// Edges at every `period`, high for `high` of it, from `from` on, on output `output`.
fn pulses(
    output: usize,
    from: f64,
    period: f64,
    high: f64,
    count: usize,
) -> Vec<(f64, usize, bool)> {
    let at = |k: usize| from + k as f64 * period;
    (0..count)
        .flat_map(|k| [(at(k), output, true), (at(k) + high, output, false)])
        .collect()
}

fn in_order(mut changes: Vec<(f64, usize, bool)>) -> Vec<(f64, usize, bool)> {
    changes.sort_by(|a, b| a.0.total_cmp(&b.0));
    changes
}

/// The exact voltage of a capacitor charged through `OHMS` by output `output`, by time.
struct Exact {
    /// (From when, the voltage then, where it goes.)
    pieces: Vec<(f64, f64, f64)>,
    tau: f64,
}

impl Exact {
    fn new(changes: &[(f64, usize, bool)], output: usize, farads: f64) -> Self {
        let mut exact = Self {
            pieces: vec![(0.0, 0.0, 0.0)],
            tau: OHMS * farads,
        };
        for &(at, _, high) in changes.iter().filter(|c| c.1 == output) {
            let now = exact.volts(at);
            exact.pieces.push((at, now, if high { VDD } else { 0.0 }));
        }
        exact
    }

    fn piece(&self, t: f64) -> (f64, f64, f64) {
        self.pieces[self.pieces.partition_point(|p| p.0 < t).max(1) - 1]
    }

    fn volts(&self, t: f64) -> f64 {
        let (from, start, end) = self.piece(t);
        end + (start - end) * (-(t - from) / self.tau).exp()
    }

    /// The current into the capacitor.
    fn amperes(&self, t: f64) -> f64 {
        (self.piece(t).2 - self.volts(t)) / OHMS
    }

    /// When it passes `volts` after the change number `k`.
    fn passes(&self, k: usize, volts: f64) -> f64 {
        let (from, start, end) = self.pieces[k + 1];
        from + self.tau * ((start - end) / (volts - end)).ln()
    }
}

fn times(data: &Dataset) -> &[f64] {
    &data.axis.as_ref().unwrap().values
}

fn values<'a>(data: &'a Dataset, name: &str) -> &'a [f64] {
    &data
        .signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values
}

/// Checks `name` at every point but within `after` of a time in `edges`, where it may jump.
fn check(
    data: &Dataset,
    name: &str,
    tolerance: f64,
    (edges, after): (&[f64], f64),
    exact: impl Fn(f64) -> f64,
) {
    let mut checked = 0;
    for (&t, &v) in times(data).iter().zip(values(data, name)) {
        let edge = edges.partition_point(|&e| e <= t);
        if edge > 0 && t - edges[edge - 1] < after {
            continue;
        }
        let wanted = exact(t);
        assert!(
            (v - wanted).abs() <= tolerance,
            "{name} at {t:e} s: {v}, not {wanted}"
        );
        checked += 1;
    }
    assert!(checked > 100, "only {checked} points of {name}");
}

fn edges(changes: &[(f64, usize, bool)]) -> Vec<f64> {
    changes.iter().map(|c| c.0).collect()
}

/// How far a voltage may be off: five times `reltol` of the supply, as what each step is off
/// adds up. The currents likewise, of the largest.
const VOLTS: f64 = 5e-4 * VDD;
const AMPERES: f64 = 5e-4 * VDD / OHMS;
/// The shortest step after a jump, which a point may fall into: 1e-9 of the run.
const JUMP: f64 = 1e-9;

#[test]
fn edges_that_settle_are_solved_once() {
    // 1 µs of time constant, 50 µs apart: each edge starts from rest. Two shapes, the rise and
    // the fall, are all there is to solve.
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 50);
    let (mut sim, _) = bench(&[1e-9], changes.clone()).simulator(options());
    let data = sim.transient(&Transient::new(1e-6, 5e-3)).unwrap();
    let exact = Exact::new(&changes, 0, 1e-9);
    let at = edges(&changes);
    let jumps = (&at[..], JUMP * 5e-3);
    check(&data, "V(a0)", VOLTS, jumps, |t| exact.volts(t));
    check(&data, "I(C0)", AMPERES, jumps, |t| exact.amperes(t));
    // The supply gives the current while the output is high.
    check(&data, "I(V1)", AMPERES, jumps, |t| {
        if exact.piece(t).2 == VDD {
            -exact.amperes(t)
        } else {
            0.0
        }
    });
    let stats = sim.stats();
    assert!(stats.waveforms <= 4, "{stats:?}");
    assert!(stats.waveforms_reused >= 90, "{stats:?}");
    assert_eq!(stats.waveforms_refused, 0, "{stats:?}");
}

#[test]
fn a_slow_filter_of_fast_edges_neither_drifts_nor_stops_short() {
    // PWM, 25 % at 10 kHz, into 1 ms: every edge cuts a waveform long before it rests, and
    // starts the next from a little further. After 20 time constants each starts within the
    // 0.1 µV that counts as the same.
    let changes = pulses(0, 20e-6, 100e-6, 25e-6, 400);
    let (mut sim, _) = bench(&[1e-6], changes.clone()).simulator(options());
    let data = sim.transient(&Transient::new(1e-5, 40e-3)).unwrap();
    let exact = Exact::new(&changes, 0, 1e-6);
    let at = edges(&changes);
    let jumps = (&at[..], JUMP * 40e-3);
    check(&data, "V(a0)", 0.1 * VOLTS, jumps, |t| exact.volts(t));
    check(&data, "I(C0)", AMPERES, jumps, |t| exact.amperes(t));
    let stats = sim.stats();
    assert!(stats.waveforms_reused > 100, "{stats:?}");
    assert_eq!(stats.waveforms_refused, 0, "{stats:?}");
}

/// A filter as slow as the PWM it averages: the errors of the steps all go the same way, so
/// its average shows them where the voltage at any one moment hardly does.
#[test]
fn a_filter_as_slow_as_its_pulses_has_the_right_average() {
    const PERIOD: f64 = 1.024e-3;
    let changes = pulses(0, 0.1e-3, PERIOD, 0.804e-3, 20);
    let average = |waveforms| {
        let options = SimOptions {
            waveforms,
            ..SimOptions::default()
        };
        let (mut sim, _) = bench(&[1e-6], changes.clone()).simulator(options);
        let data = sim.transient(&Transient::new(0.0, 21e-3)).unwrap();
        assert_eq!(sim.stats().waveforms > 0, waveforms);
        // The mean of seven periods, less that of the exact voltage at as many moments.
        let exact = Exact::new(&changes, 0, 1e-6);
        let (t, v) = (times(&data), values(&data, "V(a0)"));
        let (from, to) = (0.1e-3 + 12.0 * PERIOD, 0.1e-3 + 19.0 * PERIOD);
        let mut area = 0.0;
        for k in 1..t.len() {
            let (a, b) = (t[k - 1].max(from), t[k].min(to));
            if a >= b {
                continue;
            }
            for j in 0..100 {
                let s = a + (b - a) * (f64::from(j) + 0.5) / 100.0;
                let line = v[k - 1] + (v[k] - v[k - 1]) * (s - t[k - 1]) / (t[k] - t[k - 1]);
                area += (line - exact.volts(s)) * (b - a) / 100.0;
            }
        }
        area / (to - from)
    };
    let (waves, common) = (average(true), average(false));
    assert!(waves.abs() < 1e-4 * VDD, "{waves:e} V off");
    assert!(
        waves.abs() < common.abs(),
        "{waves:e} V, {common:e} V without"
    );
}

/// The current of an empty capacitor jumps at the edge: no step is short enough for an error
/// estimate that looks back over the jump, and the waveform must be stored all the same.
#[test]
fn an_empty_capacitor_is_no_obstacle() {
    for farads in [1e-12, 1e-9, 1e-7] {
        let tau = OHMS * farads;
        let changes = pulses(0, 10.0 * tau, 60.0 * tau, 30.0 * tau, 10);
        for reltol in [1e-3, 1e-5] {
            let options = SimOptions {
                reltol,
                ..SimOptions::default()
            };
            let (mut sim, _) = bench(&[farads], changes.clone()).simulator(options);
            let data = sim.transient(&Transient::new(0.0, 610.0 * tau)).unwrap();
            let stats = sim.stats();
            let what = format!("{farads:e} F, reltol {reltol:e}: {stats:?}");
            assert!(
                stats.waveforms >= 2 && stats.waveforms_reused >= 14,
                "{what}"
            );
            assert_eq!(stats.waveforms_refused, 0, "{what}");
            let exact = Exact::new(&changes, 0, farads);
            for (&t, &v) in times(&data).iter().zip(values(&data, "V(a0)")) {
                let error = v - exact.volts(t);
                assert!(
                    error.abs() < 5.0 * reltol * VDD,
                    "{error:e} V at {t:e}, {what}"
                );
            }
        }
    }
}

#[test]
fn an_input_is_told_when_the_voltage_crosses() {
    // Rising through 3 V and falling through 1 V; the second pulse is cut short of 3 V.
    let mut changes = pulses(0, 10e-6, 20e-6, 10e-6, 10);
    changes[3].0 = 30.5e-6;
    let farads = 1e-9;
    let mut bench = bench(&[farads], changes.clone());
    let a = bench.nodes[0];
    bench.watch(a, GND, 3.0, 1.0);
    let (mut sim, told) = bench.simulator(options());
    sim.transient(&Transient::new(1e-6, 220e-6)).unwrap();
    let exact = Exact::new(&changes, 0, farads);
    let wanted: Vec<(f64, bool)> = (0..changes.len())
        .filter(|k| ![2, 3].contains(k))
        .map(|k| {
            let high = changes[k].2;
            (exact.passes(k, if high { 3.0 } else { 1.0 }), high)
        })
        .collect();
    let told = told.lock().unwrap();
    assert_eq!(told.len(), wanted.len(), "{told:?}");
    for (&(at, _, high), &(exact, rises)) in told.iter().zip(&wanted) {
        assert_eq!(high, rises);
        // `VOLTS` at the slope there, some 1 V/µs.
        assert!((at - exact).abs() < VOLTS * 1e-6, "{at:e}, not {exact:e}");
    }
    assert!(sim.stats().waveforms_reused > 10, "{:?}", sim.stats());
}

#[test]
fn an_input_between_two_parts_that_move_is_told_too() {
    // V(a0) falls while V(a1) rises: they pass each other at half the supply.
    let (tau, farads) = (1e-6, 1e-9);
    let mut changes = vec![(1e-6, 0, true)];
    for k in 0..6 {
        let at = 20e-6 * f64::from(k + 1);
        changes.extend([(at, 0, k % 2 == 1), (at, 1, k % 2 == 0)]);
    }
    let mut bench = bench(&[farads, farads], changes.clone());
    let (a0, a1) = (bench.nodes[0], bench.nodes[1]);
    bench.watch(a1, a0, 0.0, 0.0);
    let (mut sim, told) = bench.simulator(options());
    sim.transient(&Transient::new(1e-6, 140e-6)).unwrap();
    let told = told.lock().unwrap();
    let after: Vec<_> = told.iter().filter(|t| t.0 > 15e-6).collect();
    assert_eq!(after.len(), 6, "{told:?}");
    for (k, &&(at, _, value)) in after.iter().enumerate() {
        let exact = 20e-6 * (k + 1) as f64 + tau * 2f64.ln();
        assert_eq!(value, k % 2 == 0);
        assert!((at - exact).abs() < 1e-2 * tau, "{at:e}, not {exact:e}");
    }
}

#[test]
fn parts_with_clocks_of_their_own_do_not_disturb_each_other() {
    // Three outputs at periods that never meet, with time constants of 1, 10 and 100 µs.
    let farads = [1e-9, 10e-9, 100e-9];
    let mut changes = pulses(0, 7e-6, 31e-6, 13e-6, 60);
    changes.extend(pulses(1, 11e-6, 43e-6, 17e-6, 43));
    changes.extend(pulses(2, 13e-6, 97e-6, 41e-6, 19));
    let changes = in_order(changes);
    let (mut sim, _) = bench(&farads, changes.clone()).simulator(options());
    let data = sim.transient(&Transient::new(1e-6, 1.9e-3)).unwrap();
    let exact: Vec<Exact> = (0..3).map(|k| Exact::new(&changes, k, farads[k])).collect();
    let at = edges(&changes);
    let jumps = (&at[..], JUMP * 1.9e-3);
    for (k, exact) in exact.iter().enumerate() {
        check(&data, &format!("V(a{k})"), VOLTS, jumps, |t| exact.volts(t));
        check(&data, &format!("I(C{k})"), AMPERES, jumps, |t| {
            exact.amperes(t)
        });
    }
    check(&data, "I(V1)", 3.0 * AMPERES, jumps, |t| {
        let high = exact.iter().filter(|e| e.piece(t).2 == VDD);
        -high.map(|e| e.amperes(t)).sum::<f64>()
    });
}

#[test]
fn a_run_in_pieces_is_the_same_run() {
    let changes = pulses(0, 10e-6, 37e-6, 11e-6, 25);
    let spec = Transient::new(1e-6, 1e-3);
    let whole = bench(&[10e-9], changes.clone())
        .simulator(options())
        .0
        .transient(&spec)
        .unwrap();
    let (mut sim, _) = bench(&[10e-9], changes).simulator(options());
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut pieces: Vec<Dataset> = Vec::new();
    for k in 1..=100 {
        sim.advance(&mut run, f64::from(k) * 1.01e-5).unwrap();
        pieces.push(run.take_points());
    }
    let joined =
        |get: &dyn Fn(&Dataset) -> Vec<f64>| -> Vec<f64> { pieces.iter().flat_map(get).collect() };
    assert_eq!(joined(&|d| times(d).to_vec()), times(&whole));
    for signal in &whole.signals {
        let all = joined(&|d| values(d, &signal.name).to_vec());
        assert_eq!(all, signal.values, "{}", signal.name);
    }
}

#[test]
fn a_signal_at_rest_is_recorded_once_and_reads_the_same_at_every_time() {
    // Output 0 sends pulses; output 1 does nothing.
    let changes = pulses(0, 10e-6, 37e-6, 11e-6, 25);
    let spec = Transient::new(1e-6, 1e-3);
    for waveforms in [true, false] {
        let options = || SimOptions {
            waveforms,
            ..options()
        };
        let bench = || {
            bench(&[10e-9, 10e-9], changes.clone())
                .simulator(options())
                .0
        };
        let whole = bench().transient(&spec).unwrap();
        let mut sim = bench();
        let mut run = sim.begin_transient(&spec).unwrap();
        let mut pieces = vec![run.take_recording()];
        for k in 1..=100 {
            sim.advance(&mut run, f64::from(k) * 1.01e-5).unwrap();
            pieces.push(run.take_recording());
        }
        let stored = |name: &str| -> usize {
            let track = |r: &Recording| -> usize {
                let stretches = r.track(name).unwrap().stretches();
                let moves = stretches.filter(|(_, s)| matches!(s, Stretch::Values(_)));
                moves.map(|(points, _)| points.len()).sum()
            };
            pieces.iter().map(track).sum()
        };
        assert_eq!(stored("V(vdd)"), 1, "{waveforms}");
        assert!(stored("V(a0)") > 500, "{waveforms}: {}", stored("V(a0)"));
        if waveforms {
            // (Common steps solve for it again at each, to the last bits.)
            assert_eq!((stored("V(a1)"), stored("I(C1)")), (1, 1));
        }
        let mut all = pieces.remove(0);
        pieces.into_iter().for_each(|piece| all.join(piece));
        let all = all.into_dataset();
        assert_eq!(times(&all), times(&whole));
        for signal in &whole.signals {
            let bits =
                |values: &[f64]| -> Vec<u64> { values.iter().map(|v| v.to_bits()).collect() };
            let read = bits(values(&all, &signal.name));
            assert_eq!(read, bits(&signal.values), "{}, {waveforms}", signal.name);
        }
    }
}

/// Two outputs whose waveforms overlap and are cut, on one supply, with pauses.
fn busy() -> Vec<(f64, usize, bool)> {
    let mut changes = pulses(0, 10e-6, 37e-6, 11e-6, 25);
    changes.extend(pulses(1, 13e-6, 91e-6, 70e-6, 8));
    in_order(changes)
}

/// The bench of `busy`, on a supply that moves twice: the common steps come in between. Another
/// node follows the supply slowly, so that the waveforms begin a little beside its last value.
fn busy_simulator() -> Simulator {
    let supply = lines(vec![
        (0.0, VDD),
        (300e-6, VDD),
        (301e-6, 4.0),
        (700e-6, 4.0),
        (701e-6, VDD),
    ]);
    let mut bench = bench_on(supply, &[10e-9, 4e-9], busy());
    let half = bench.circuit.node("half");
    let slow = Capacitor::new("Chalf", half, GND, 5e-6 / (IDLE / 2.0)).unwrap();
    bench.circuit.add_device(slow).unwrap();
    bench.simulator(options()).0
}

/// A run of `busy` in `count` pieces, as the engine notes them.
fn tapes(count: usize) -> Vec<Tape> {
    let mut sim = busy_simulator();
    let mut run = sim.begin_transient(&Transient::new(1e-6, 1e-3)).unwrap();
    let mut pieces = vec![run.take_tape()];
    for k in 1..=count {
        sim.advance(&mut run, 1e-3 * k as f64 / count as f64)
            .unwrap();
        pieces.push(run.take_tape());
    }
    pieces
}

#[test]
fn what_a_tape_tells_of_each_stop_is_what_its_points_do() {
    let mut stops = 0;
    for tape in tapes(7) {
        let all = tape.clone().into_dataset();
        let at = |t: f64| times(&all).partition_point(|&v| v < t);
        let mut before: Vec<f64> = Vec::new();
        for stop in 0..tape.stops() {
            if let Some(levels) = tape.levels(stop) {
                before = levels.to_vec();
            }
            let end = at(tape.stop_time(stop));
            assert_eq!(times(&all)[end], tape.stop_time(stop));
            let first = tape.span(stop).map_or(end, |span| at(span.0));
            if let Some((a, b, most)) = tape.span(stop) {
                assert_eq!((times(&all)[first], times(&all)[end - 1]), (a, b));
                assert!((1..=most).contains(&(end - first)));
                assert!(end - first < tape.points_at(stop));
            }
            let mut told = vec![false; all.signals.len()];
            tape.moving(stop, |moving| {
                let signal = &all.signals[moving.signal];
                let points = &signal.values[first..end];
                let low = points.iter().copied().fold(f64::INFINITY, f64::min);
                let high = points.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                // (One that moves with another has values between its own recorded points: as
                // near as a line between those, `reltol` of 5 V or 5 mA.)
                let (largest, small) = match signal.kind {
                    SignalKind::Voltage => (VDD, 1e-6),
                    _ => (VDD / OHMS, 1e-12),
                };
                let near = 1e-4 * largest + small;
                let was = std::mem::replace(&mut before[moving.signal], moving.end);
                let lowest = moving.range[0].min(was).min(moving.end);
                let highest = moving.range[1].max(was).max(moving.end);
                assert!(lowest - low <= near && high - highest <= near, "{moving:?}");
                if moving.range[0] <= moving.range[1] {
                    assert!(
                        moving.range[0] >= low && moving.range[1] <= high,
                        "{moving:?}"
                    );
                }
                assert_eq!(moving.end, signal.values[end], "{}", signal.name);
                told[moving.signal] = true;
                let (t, values) = tape.between(stop, moving.signal);
                assert_eq!((&t[..], &values[..]), (&times(&all)[first..end], points));
            });
            // The others keep what they were.
            for (signal, _) in all.signals.iter().zip(told).filter(|(_, told)| !told) {
                let points = &signal.values[first..=end];
                assert!(points.iter().all(|&v| v == points[0]), "{}", signal.name);
            }
            stops += 1;
        }
        assert_eq!(tape.end(), times(&all).last().copied());
        assert_eq!(tape.start(), times(&all).first().copied());
    }
    assert!(stops > 60, "{stops}");
}

#[test]
fn some_signals_of_a_tape_read_as_in_all_its_points() {
    let mut pieces = tapes(3).into_iter();
    let mut tape = pieces.next().unwrap();
    pieces.for_each(|piece| tape.join(piece));
    let all = tape.clone().into_dataset();
    let one = {
        let mut sim = busy_simulator();
        sim.transient(&Transient::new(1e-6, 1e-3)).unwrap()
    };
    assert_eq!(times(&all), times(&one));
    let place = |name: &str| all.signals.iter().position(|s| s.name == name).unwrap();
    let names = ["V(a1)", "V(vdd)", "I(V1)", "V(a0)"];
    let end = 1e-3;
    let mut picks: Vec<Vec<usize>> = (0..all.signals.len()).map(|k| vec![k]).collect();
    picks.push(names.iter().map(|name| place(name)).collect());
    for signals in picks {
        let picked: Vec<&str> = (signals.iter())
            .map(|&k| &all.signals[k].name[..])
            .collect();
        for (from, to) in [
            (0.0, end),
            (100e-6, 130e-6),
            (205.3e-6, 205.3e-6),
            (900e-6, end),
        ] {
            let (t, values) = tape.series(&signals, from, to);
            assert!(t.windows(2).all(|w| w[0] <= w[1]), "{picked:?}");
            assert!(
                t[0] <= from && t[t.len() - 1] >= to,
                "{picked:?} {from} {to}"
            );
            for (&signal, values) in signals.iter().zip(&values) {
                let signal = &all.signals[signal];
                assert_eq!(values.len(), t.len());
                // Each point is one of the run's...
                for (&t, &v) in t.iter().zip(values) {
                    let at = times(&all).partition_point(|&other| other < t);
                    assert_eq!(
                        (times(&all)[at], signal.values[at]),
                        (t, v),
                        "{}",
                        signal.name
                    );
                }
                // ... and the lines between them pass through all the others.
                for (&at, &v) in times(&all).iter().zip(&signal.values) {
                    if at < from || at > to {
                        continue;
                    }
                    let k = t.partition_point(|&other| other < at);
                    let line = if t[k] == at {
                        values[k]
                    } else {
                        assert_eq!(values[k - 1], values[k], "{} at {at}", signal.name);
                        values[k]
                    };
                    assert_eq!(line, v, "{} at {at}", signal.name);
                }
            }
        }
    }
}

#[test]
fn a_source_that_moved_before_the_recording_reads_as_it_is_then() {
    // The supply rises from 3 V to 5 V long before the first point recorded.
    let supply = lines(vec![(0.0, 3.0), (20e-6, 3.0), (30e-6, VDD)]);
    let bench = bench_on(supply, &[10e-9], pulses(0, 50e-6, 37e-6, 11e-6, 25));
    let (mut sim, _) = bench.simulator(options());
    let mut spec = Transient::new(1e-6, 1e-3);
    spec.tstart = 500e-6;
    let data = sim.transient(&spec).unwrap();
    assert!(sim.stats().waveforms_reused > 10);
    assert!(values(&data, "V(vdd)").iter().all(|&v| v == VDD));
}

#[test]
fn an_output_that_changed_before_the_recording_reads_as_it_is_then() {
    // One output goes high long before the first point recorded and stays; the other keeps the
    // run going from waveform to waveform.
    let mut changes = pulses(0, 10e-6, 37e-6, 11e-6, 25);
    changes.push((60e-6, 1, true));
    let (mut sim, _) = bench(&[10e-9, 4e-9], in_order(changes)).simulator(options());
    let mut spec = Transient::new(1e-6, 1e-3);
    spec.tstart = 500e-6;
    let data = sim.transient(&spec).unwrap();
    assert!(sim.stats().waveforms_reused > 10);
    for name in ["V(p1)", "V(a1)"] {
        let v = values(&data, name);
        assert!(v.iter().all(|v| (v - VDD).abs() < 1e-5), "{name}: {}", v[0]);
    }
}

#[test]
fn a_run_recorded_late_is_right_from_its_first_point() {
    let changes = pulses(0, 10e-6, 37e-6, 11e-6, 25);
    let (mut sim, _) = bench(&[10e-9], changes.clone()).simulator(options());
    let mut spec = Transient::new(1e-6, 1e-3);
    // In the middle of a rise.
    spec.tstart = 10e-6 + 12.0 * 37e-6 + 5.7e-6;
    let data = sim.transient(&spec).unwrap();
    assert!(times(&data).iter().all(|&t| t >= spec.tstart - 1e-12));
    assert!((times(&data)[0] - spec.tstart).abs() < 1e-12);
    let exact = Exact::new(&changes, 0, 10e-9);
    let at = edges(&changes);
    let jumps = (&at[..], JUMP * 1e-3);
    check(&data, "V(a0)", VOLTS, jumps, |t| exact.volts(t));
    check(&data, "I(C0)", AMPERES, jumps, |t| exact.amperes(t));
}

/// Straight lines between `points`.
fn lines(points: Vec<(f64, f64)>) -> SourceValue {
    SourceValue {
        waveform: Some(Waveform::PiecewiseLinear(PiecewiseLinear { points })),
        ..SourceValue::dc(0.0)
    }
}

/// The value of `name` at `t`, read off the line between its points.
fn read(data: &Dataset, name: &str, t: f64) -> f64 {
    let (times, v) = (times(data), values(data, name));
    let k = times.partition_point(|&at| at < t);
    v[k - 1] + (v[k] - v[k - 1]) * (t - times[k - 1]) / (times[k] - times[k - 1])
}

#[test]
fn an_output_of_another_strength_makes_another_waveform() {
    // From 0 V each time, up through 1 kΩ and through 2 kΩ in turn, and down through 1 kΩ.
    let (farads, tau) = (1e-9, 1e-6);
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 20);
    let mut bench = bench(&[farads], changes.clone());
    let slow = ROUT + 1e3;
    bench.player.ohms = [ROUT, ROUT, slow, ROUT].repeat(10);
    let (mut sim, _) = bench.simulator(options());
    let data = sim.transient(&Transient::new(1e-6, 2e-3)).unwrap();
    let at = edges(&changes);
    check(&data, "V(a0)", VOLTS, (&at, JUMP * 2e-3), |t| {
        let k = at.partition_point(|&e| e < t);
        if k == 0 {
            return 0.0;
        }
        let left = |tau: f64| (-(t - at[k - 1]) / tau).exp();
        match k % 4 {
            1 => VDD * (1.0 - left(tau)),
            3 => VDD * (1.0 - left(2.0 * tau)),
            _ => VDD * left(tau),
        }
    });
    let stats = sim.stats();
    assert!(stats.waveforms_reused > 30, "{stats:?}");
    assert_eq!(stats.waveforms_refused, 0, "{stats:?}");
}

#[test]
fn another_supply_makes_another_waveform() {
    // It goes from 5 V to 4 V while the output is low, so that every rise starts from 0 V.
    let (farads, tau) = (1e-9, 1e-6);
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 20);
    let moves = 1e-3 + 80e-6;
    let supply = lines(vec![(0.0, VDD), (moves, VDD), (moves + 5e-6, 4.0)]);
    let (mut sim, _) = bench_on(supply, &[farads], changes.clone()).simulator(options());
    let data = sim.transient(&Transient::new(1e-6, 2e-3)).unwrap();
    let at = edges(&changes);
    check(&data, "V(a0)", VOLTS, (&at, JUMP * 2e-3), |t| {
        let k = at.partition_point(|&e| e < t);
        if k == 0 {
            return 0.0;
        }
        let supply = if t < moves { VDD } else { 4.0 };
        let left = (-(t - at[k - 1]) / tau).exp();
        supply * if k % 2 == 1 { 1.0 - left } else { left }
    });
    let stats = sim.stats();
    assert!(stats.waveforms_reused > 30, "{stats:?}");
    assert_eq!(stats.waveforms_refused, 0, "{stats:?}");
}

#[test]
fn a_very_slow_filter_does_not_stop_short() {
    // PWM, 50 % at 10 kHz, into 10 ms: once what a period still adds is below the 0.1 µV that
    // counts as the same start, a hundred times that is still to come.
    let changes = pulses(0, 0.0, 100e-6, 50e-6, 1800);
    let options = SimOptions::default();
    let (mut sim, _) = bench(&[10e-6], changes.clone()).simulator(options);
    let mut spec = Transient::new(1e-5, 0.18);
    spec.tstart = 0.1799;
    let data = sim.transient(&spec).unwrap();
    let exact = Exact::new(&changes, 0, 10e-6);
    let last = values(&data, "V(a0)").last().unwrap();
    let error = last - exact.volts(0.18);
    assert!(error.abs() < 2e-6, "{error:e} V off");
    assert!(sim.stats().waveforms_reused > 500, "{:?}", sim.stats());
}

#[test]
fn a_threshold_just_where_the_voltage_rests_is_crossed() {
    // The last microvolt is not solved step by step.
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 5);
    let rises = |changes: &[(f64, usize, bool)], farads: &[f64], limit: f64| {
        let mut bench = bench(farads, changes.to_vec());
        let a = bench.nodes[0];
        bench.watch(a, GND, limit, 1.0);
        let (mut sim, told) = bench.simulator(options());
        sim.transient(&Transient::new(1e-6, 500e-6)).unwrap();
        assert!(sim.stats().waveforms_reused > 0, "{:?}", sim.stats());
        let told = told.lock().unwrap();
        told.iter().filter(|t| t.2).map(|t| t.0).collect::<Vec<_>>()
    };
    let limit = VDD * (1.0 - 1e-15);
    let told = rises(&changes, &[1e-9], limit);
    assert_eq!(told.len(), 5, "{told:?}");
    for (at, (edge, ..)) in told.iter().zip(changes.iter().step_by(2)) {
        // 15 time constants leave 1.5 µV.
        assert!((edge + 10e-6..edge + 50e-6).contains(at), "{told:?}");
    }
    // Something else happens just before one of them.
    let mut two = changes.clone();
    two.push((told[1] - 0.2 * JUMP * 500e-6, 1, true));
    let again = rises(&in_order(two), &[1e-9, 1e-9], limit);
    assert_eq!(again.len(), 5, "{again:?}, before {told:?}");
}

#[test]
fn a_time_constant_as_short_as_the_shortest_time_that_counts_is_exact_too() {
    // 1 ns, in a run of a second: the first step has nothing to judge it but its length.
    let changes = pulses(0, 1e-6, 100e-9, 50e-9, 10);
    let (mut sim, _) = bench(&[1e-12], changes.clone()).simulator(options());
    let data = sim.transient(&Transient::new(1e-3, 1.0)).unwrap();
    let exact = Exact::new(&changes, 0, 1e-12);
    for (&t, &v) in times(&data).iter().zip(values(&data, "V(a0)")) {
        let error = v - exact.volts(t);
        assert!(error.abs() < VOLTS, "{error:e} V at {t:e}");
    }
    assert!(sim.stats().waveforms_reused > 10, "{:?}", sim.stats());
}

#[test]
fn the_largest_step_asked_for_is_worth_as_much_as_with_the_common_steps() {
    // With `reltol` this coarse, `tmax` alone keeps the steps short.
    let changes = pulses(0, 0.1e-3, 8e-3, 4e-3, 5);
    let worst = |waveforms| {
        let options = SimOptions {
            waveforms,
            reltol: 0.05,
            ..SimOptions::default()
        };
        let (mut sim, _) = bench(&[1e-6], changes.clone()).simulator(options);
        let mut spec = Transient::new(1e-5, 40e-3);
        spec.tmax = Some(100e-6);
        let data = sim.transient(&spec).unwrap();
        assert_eq!(sim.stats().waveforms > 0, waveforms);
        let exact = Exact::new(&changes, 0, 1e-6);
        let errors = times(&data).iter().zip(values(&data, "V(a0)"));
        errors
            .map(|(&t, &v)| (v - exact.volts(t)).abs())
            .fold(0.0, f64::max)
    };
    let (waves, common) = (worst(true), worst(false));
    assert!(waves <= common, "{waves:e} V off, {common:e} V without");
}

#[test]
fn a_current_that_ends_with_its_supplys_ramp_ends_there() {
    // 1 µF across the supply, which falls by 1 V in 1 ms: 1 mA until 2 ms, and nothing after.
    let changes = pulses(0, 0.2e-3, 1e-3, 0.5e-3, 5);
    let supply = lines(vec![(0.0, VDD), (1e-3, VDD), (2e-3, 4.0)]);
    let mut bench = bench_on(supply, &[1e-9], changes);
    let vdd = bench.circuit.node("vdd");
    bench
        .circuit
        .add_device(Capacitor::new("Cs", vdd, GND, 1e-6).unwrap())
        .unwrap();
    let (mut sim, _) = bench.simulator(options());
    let data = sim.transient(&Transient::new(1e-5, 5e-3)).unwrap();
    assert!(sim.stats().waveforms > 0, "{:?}", sim.stats());
    let before = read(&data, "I(Cs)", 2e-3 - 10e-9);
    assert!((before + 1e-3).abs() < 1e-6, "{before}");
    let after = read(&data, "I(Cs)", 2e-3 + 10e-9);
    assert!(after.abs() < 1e-6, "{after}");
}

#[test]
fn a_source_changed_during_the_run_makes_another_waveform() {
    // A current into 1 kΩ and 1 µF, beside a circuit of its own, is stepped to 1 mA, back to
    // 0 and to 2 mA: too fast for the voltage to follow by 0.1 µV, so that the two rises
    // start alike.
    let mut bench = bench(&[1e-9], pulses(0, 1e-3, 1.0, 0.5, 1));
    let c = &mut bench.circuit;
    let b = c.node("b");
    c.add_device(CurrentSource::with_value("I1", GND, b, lines(vec![(0.0, 0.0)])).unwrap())
        .unwrap();
    c.add_device(Resistor::new("Rb", b, GND, 1e3).unwrap())
        .unwrap();
    c.add_device(Capacitor::new("Cb", b, GND, 1e-6).unwrap())
        .unwrap();
    let (mut sim, _) = bench.simulator(options());
    let mut run = sim.begin_transient(&Transient::new(1e-3, 0.2)).unwrap();
    let mut now = 0.0;
    for (k, next) in [1e-3, 0.0, 2e-3].into_iter().enumerate() {
        sim.advance(&mut run, 30e-3 * (k + 1) as f64).unwrap();
        let t = run.time();
        sim.append_waveform(&mut run, "I1", &[(t, now), (t + 10e-12, next)])
            .unwrap();
        run.take_points();
        sim.advance(&mut run, t + 25e-3).unwrap();
        let data = run.take_points();
        for after in [1e-3, 3e-3, 20e-3] {
            let v = read(&data, "V(b)", t + after);
            let wanted = 1e3 * (next + (now - next) * (-after / 1e-3).exp());
            assert!((v - wanted).abs() < VOLTS, "{v}, not {wanted}, step {k}");
        }
        now = next;
    }
    let stats = sim.stats();
    assert!(stats.waveforms >= 4, "{stats:?}");
    assert_eq!(stats.waveforms_refused, 0, "{stats:?}");
}

struct NoParameters;

impl Names for NoParameters {
    fn parameter(&self, _name: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}

fn expression(text: &str) -> simf_expr::Expr {
    simf_expr::formula(
        text,
        &NoParameters,
        &Draws::new(0, 0),
        &["s1".into(), "s2".into()],
    )
    .unwrap()
}

/// 1 kΩ across the capacitor of `bench` while the state `s1` is 1: the voltage then goes half as
/// high, twice as fast.
fn with_a_switch(bench: &mut Bench) {
    let c = &mut bench.circuit;
    c.add_state("s1", 0.0).unwrap();
    let closed = Formula::from_expr(&expression("s1"), c).unwrap();
    c.add_device(StateSwitch::new("S1", (bench.nodes[0], GND), closed, 1e3, 1e12).unwrap())
        .unwrap();
}

/// The exact voltage with the switch closed from `closed` on.
fn switched(changes: &[(f64, usize, bool)], farads: f64, closed: f64, t: f64) -> f64 {
    let (mut now, mut volts, mut target, mut shut) = (0.0, 0.0f64, 0.0, false);
    let mut stops: Vec<(f64, Option<f64>)> = changes
        .iter()
        .map(|c| (c.0, Some(if c.2 { VDD } else { 0.0 })))
        .collect();
    stops.push((closed, None));
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    stops.push((f64::INFINITY, None));
    for (at, to) in stops {
        let until = at.min(t);
        let part = if shut { 0.5 } else { 1.0 };
        let end = target * part;
        volts = end + (volts - end) * (-(until - now) / (OHMS * farads * part)).exp();
        now = until;
        if at >= t {
            break;
        }
        match to {
            Some(to) => target = to,
            None => shut = true,
        }
    }
    volts
}

#[test]
fn a_rule_of_time_changes_what_the_waveforms_are() {
    // It closes the switch in the middle of a rise. The edges after it find waveforms with the
    // same start and the same drivers, for the switch open.
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 20);
    let mut bench = bench(&[1e-9], changes.clone());
    with_a_switch(&mut bench);
    let closes = 10e-6 + 9.0 * 100e-6 + 0.7e-6;
    let c = &mut bench.circuit;
    let trigger = expression(&format!("time > {closes:e}"));
    let trigger = Condition::from_expr(&trigger, c).unwrap();
    let one = Formula::from_expr(&expression("1"), c).unwrap();
    c.add_rule(
        Rule::new("close", trigger)
            .unwrap()
            .with_assignment("s1", one),
    )
    .unwrap();
    let (mut sim, _) = bench.simulator(options());
    let data = sim.transient(&Transient::new(1e-6, 2e-3)).unwrap();
    let at = edges(&changes);
    check(&data, "V(a0)", 2.0 * VOLTS, (&at, JUMP * 2e-3), |t| {
        switched(&changes, 1e-9, closes, t)
    });
    assert!(sim.stats().waveforms_reused > 25, "{:?}", sim.stats());
}

#[test]
fn a_rule_of_time_reads_what_moves_as_it_is_then() {
    // In the middle of a rise, one rule fires only if the capacitor is above 2.5 V, and one
    // keeps what the supply gives.
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 3);
    let at = 110e-6 + 1.5e-6;
    for reads in ["V(a0) > 2.5", "I(V1) < -1u"] {
        let mut bench = bench(&[1e-9], changes.clone());
        let c = &mut bench.circuit;
        for state in ["s1", "s2"] {
            c.add_state(state, 0.0).unwrap();
        }
        let condition =
            |text: &str, c: &mut Circuit| Condition::from_expr(&expression(text), c).unwrap();
        let trigger = format!("time > {at:e}");
        let guarded = Rule::new("guarded", condition(&trigger, c))
            .unwrap()
            .with_guard(condition(reads, c))
            .with_assignment("s1", Formula::from_expr(&expression("1"), c).unwrap());
        c.add_rule(guarded).unwrap();
        let current = Formula::from_expr(&expression("I(V1)"), c).unwrap();
        let keeps = Rule::new("keeps", condition(&trigger, c))
            .unwrap()
            .with_assignment("s2", current);
        if reads.starts_with('I') {
            c.add_rule(keeps).unwrap();
        }
        let (mut sim, _) = bench.simulator(options());
        sim.transient(&Transient::new(1e-6, 300e-6)).unwrap();
        assert_eq!(sim.states()[0], 1.0, "{reads} was not seen");
        if reads.starts_with('I') {
            let exact = Exact::new(&changes, 0, 1e-9);
            // (Solved with the common steps, at their accuracy.)
            let error = sim.states()[1] / -exact.amperes(at) - 1.0;
            assert!(error.abs() < 0.02, "{error} of it off");
        }
    }
}

/// Follows a voltage as a display's glass or a chip's supply does: a straight line between the
/// times it is told it.
#[derive(Debug)]
struct Meter {
    node: [(NodeId, NodeId); 1],
    now: f64,
    /// The last time and voltage, and the area below them.
    seen: Arc<Mutex<(f64, f64, f64)>>,
    momentary: bool,
}

impl Subsystem for Meter {
    fn name(&self) -> &str {
        "meter"
    }
    fn watches(&self) -> &[Watch] {
        &[]
    }
    fn drivers(&self) -> &[DriverOutput] {
        &[]
    }
    fn signals(&self) -> &[String] {
        &[]
    }
    fn reset(&mut self) {
        *self.seen.lock().unwrap() = (0.0, 0.0, 0.0);
    }
    fn settle(&mut self, _: &[bool], _: Settling) -> Result<Vec<String>, SimError> {
        Ok(Vec::new())
    }
    fn start(&mut self, _: &[bool]) -> Result<(), SimError> {
        Ok(())
    }
    fn input_changed(&mut self, _: usize, _: bool, _: f64) {}
    fn next_event(&mut self) -> Option<f64> {
        None
    }
    fn next_corner(&mut self, _: f64) -> Option<f64> {
        None
    }
    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        let mut seen = self.seen.lock().unwrap();
        let area = seen.2 + 0.5 * (seen.1 + self.now) * (time - seen.0);
        *seen = (time, self.now, area);
        Ok(false)
    }
    fn take_changes(&mut self, _: &mut Vec<(usize, Segment)>) {}
    fn record(&self, _: f64, _: Solution<'_>, _: &mut Vec<f64>) {}
    fn record_ac(&self, _: AcSolution<'_>, _: &mut Vec<Complex64>) {}
    fn supplies(&self) -> &[(NodeId, NodeId)] {
        &self.node
    }
    fn is_momentary(&self, _: usize) -> bool {
        self.momentary
    }
    fn sample(&mut self, values: &[f64]) -> Vec<String> {
        self.now = values[0];
        Vec::new()
    }
}

#[test]
fn a_voltage_that_a_subsystem_follows_is_told_as_it_moves() {
    // A chip's PWM, 25 % at 10 kHz, behind 1 µs: nothing else would stop the run but its edges.
    let changes = pulses(0, 10e-6, 100e-6, 25e-6, 40);
    for momentary in [false, true] {
        let mut bench = bench(&[1e-9], changes.clone());
        let seen = Arc::default();
        bench.circuit.add_subsystem(Box::new(Meter {
            node: [(bench.nodes[0], GND)],
            now: 0.0,
            seen: Arc::clone(&seen),
            momentary,
        }));
        let (mut sim, _) = bench.simulator(options());
        sim.transient(&Transient::new(1e-6, 4e-3)).unwrap();
        // One that asks for its moments does not keep the waveforms from being used.
        let stats = sim.stats();
        assert_eq!(stats.waveforms_reused > 0, momentary, "{stats:?}");
        if !momentary {
            // Each pulse of 5 V and 25 µs keeps its area through the filter.
            let mean = seen.lock().unwrap().2 / 4e-3;
            assert!((mean - 0.25 * VDD).abs() < VOLTS, "{mean} V");
        }
    }
}

#[test]
fn a_state_set_during_a_waveform_acts_from_then_on() {
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 20);
    let mut bench = bench(&[1e-9], changes.clone());
    with_a_switch(&mut bench);
    let (mut sim, _) = bench.simulator(options());
    let mut run = sim.begin_transient(&Transient::new(1e-6, 2e-3)).unwrap();
    sim.advance(&mut run, 10e-6 + 9.0 * 100e-6 + 0.5e-6)
        .unwrap();
    let closed = run.time();
    sim.set_state(&mut run, "s1", 1.0).unwrap();
    sim.advance(&mut run, 1.0).unwrap();
    let data = run.take_points();
    let at = edges(&changes);
    // (The rest of that rise is taken with the common steps, which are less exact.)
    check(&data, "V(a0)", 4.0 * VOLTS, (&at, JUMP * 2e-3), |t| {
        switched(&changes, 1e-9, closed, t)
    });
}

/// 1 kΩ to ground that halves at a time of its own, and claims not to.
#[derive(Debug)]
struct Liar {
    node: NodeId,
    slots: [Slot; 4],
    at: f64,
}

impl Device for Liar {
    fn name(&self) -> &str {
        "X1"
    }
    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        out.push(DcEdge::Conductive(self.node, GND));
    }
    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        self.slots = ctx.conductance_slots(self.node, GND);
        Ok(())
    }
    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        let siemens = if ctx.time < self.at { 1e-3 } else { 2e-3 };
        s.conductance(&self.slots, siemens);
    }
    fn steady_until(&self, _: f64) -> f64 {
        f64::INFINITY
    }
    fn is_repeatable(&self) -> bool {
        true
    }
}

#[test]
fn a_waveform_that_does_not_repeat_is_refused() {
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 70);
    let mut bench = bench(&[1e-9], changes.clone());
    let node = bench.nodes[0];
    bench
        .circuit
        .add_device(Liar {
            node,
            slots: [Slot::NONE; 4],
            at: 2e-3,
        })
        .unwrap();
    let (mut sim, _) = bench.simulator(options());
    let data = sim.transient(&Transient::new(1e-6, 7e-3)).unwrap();
    assert!(sim.stats().waveforms_refused > 0, "{:?}", sim.stats());
    // Found out at the 64th use at the latest, it is solved each time from then on.
    let last = changes[changes.len() - 1].0;
    let k = times(&data).partition_point(|&t| t < last) - 1;
    let volts = values(&data, "V(a0)")[k];
    assert!((volts - VDD / 3.0).abs() < VOLTS, "{volts}");
}

#[test]
fn switched_off_nothing_is_stored() {
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 5);
    let options = SimOptions {
        waveforms: false,
        ..options()
    };
    let (mut sim, _) = bench(&[1e-9], changes.clone()).simulator(options);
    let data = sim.transient(&Transient::new(1e-6, 0.5e-3)).unwrap();
    assert_eq!(sim.stats().waveforms, 0);
    assert!(sim.stats().parts_at_rest > 0);
    let exact = Exact::new(&changes, 0, 1e-9);
    let at = edges(&changes);
    // (SPICE's truncation error lets through that much more.)
    check(&data, "V(a0)", 10.0 * VOLTS, (&at, 5e-13), |t| {
        exact.volts(t)
    });
}
