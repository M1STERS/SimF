//! Independent parts at rest, and what must wake them during a run: see
//! `analysis/parts.rs`. The circuits are 1 kΩ and 1 µF each; the solutions are exponentials.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use simf_core::elements::{Capacitor, CurrentSource, Resistor, StateSwitch, VoltageSource};
use simf_core::waveform::{
    Function, FunctionSettings, PiecewiseLinear, Pulse, Shape, SourceValue, Waveform,
};
use simf_core::{
    AcSolution, Circuit, Complex64, Condition, Dataset, Device, DriverOutput, Formula, LoadContext,
    NodeId, Rule, RunControl, Segment, Settling, SetupContext, SimError, SimOptions, Simulator,
    Solution, Stamper, Subsystem, Transient, Watch,
};

use simf_expr::{Draws, Names};

const GND: NodeId = NodeId::GROUND;
const TAU: f64 = 1e-3;

struct NoParameters;

impl Names for NoParameters {
    fn parameter(&self, _name: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}

/// The node `name`, on `from` through a resistor, with a capacitor to ground.
fn rc(c: &mut Circuit, name: &str, from: NodeId) {
    let out = c.node(name);
    c.add_device(Resistor::new(format!("R{name}"), from, out, 1e3).unwrap())
        .unwrap();
    c.add_device(Capacitor::new(format!("C{name}"), out, GND, 1e-6).unwrap())
        .unwrap();
}

/// Runs `sim` to 60 ms in pieces, doing `act` at 30 ms.
fn run(
    sim: &mut Simulator,
    act: impl Fn(&mut Simulator, &mut simf_core::TransientRun),
) -> (Dataset, f64) {
    let mut run = sim.begin_transient(&Transient::new(5e-5, 60e-3)).unwrap();
    sim.advance(&mut run, 30e-3).unwrap();
    let rested = sim.stats().parts_at_rest;
    assert!(rested > 100, "nothing is at rest: {:?}", sim.stats());
    let at = run.time();
    act(sim, &mut run);
    sim.advance(&mut run, 1.0).unwrap();
    (run.take_points(), at)
}

/// Checks V(a) from `at` on: from `before` to `after` with the time constant `tau`.
fn check_change(data: &Dataset, at: f64, (before, after): (f64, f64), tau: f64) {
    let times = &data.axis.as_ref().unwrap().values;
    let values = &data.signal("V(a)").unwrap().values;
    for (&t, &v) in times.iter().zip(values) {
        let exact = if t <= at {
            before
        } else {
            after + (before - after) * (-(t - at) / tau).exp()
        };
        // Until 15 ms the circuit may still settle from its start.
        if t > 15e-3 {
            assert!((v - exact).abs() < 5e-3, "at {t:e} s: {v}, not {exact}");
        }
    }
    assert!(*times.last().unwrap() > at + 20.0 * tau);
}

#[test]
fn a_state_set_from_outside_wakes_them() {
    let mut c = Circuit::new();
    let (p, a) = (c.node("p"), c.node("a"));
    c.add_device(VoltageSource::new("V1", p, GND, 5.0).unwrap())
        .unwrap();
    rc(&mut c, "a", p);
    rc(&mut c, "b", p);
    c.add_state("on", 0.0).unwrap();
    let on = simf_expr::formula("on", &NoParameters, &Draws::new(0, 0), &["on".into()]).unwrap();
    let closed = Formula::from_expr(&on, &mut c).unwrap();
    c.add_device(StateSwitch::new("S1", (a, GND), closed, 1e3, 1e12).unwrap())
        .unwrap();
    let mut sim = Simulator::new(c).unwrap();
    assert_eq!(sim.stats().parts, 2);
    let (data, at) = run(&mut sim, |sim, run| {
        sim.set_state(run, "on", 1.0).unwrap();
    });
    check_change(&data, at, (5.0, 2.5), TAU / 2.0);
}

/// V1 with the waveform given feeds V(a), and a fixed 5 V V(b).
fn two_sources(waveform: Waveform) -> Simulator {
    let mut c = Circuit::new();
    let (p, q) = (c.node("p"), c.node("q"));
    let value = SourceValue::waveform(waveform);
    c.add_device(VoltageSource::with_value("V1", p, GND, value).unwrap())
        .unwrap();
    c.add_device(VoltageSource::new("V2", q, GND, 5.0).unwrap())
        .unwrap();
    rc(&mut c, "a", p);
    rc(&mut c, "b", q);
    let sim = Simulator::new(c).unwrap();
    assert_eq!(sim.stats().parts, 2);
    sim
}

/// I1 with the waveform given, in mA, into V(a), which has 1 kΩ and 1 µF to ground, and a
/// fixed 5 V behind V(b). No fixed node tells the part of `a` that I1 has changed.
fn current_source(waveform: Waveform) -> Simulator {
    let mut c = Circuit::new();
    let (q, a) = (c.node("q"), c.node("a"));
    c.add_device(VoltageSource::new("V2", q, GND, 5.0).unwrap())
        .unwrap();
    rc(&mut c, "a", GND);
    rc(&mut c, "b", q);
    let value = SourceValue::waveform(waveform);
    c.add_device(CurrentSource::with_value("I1", GND, a, value).unwrap())
        .unwrap();
    let sim = Simulator::new(c).unwrap();
    assert_eq!(sim.stats().parts, 2);
    sim
}

#[test]
fn a_current_source_changed_during_a_run_wakes_its_part() {
    let mut sim = current_source(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 1e-3)],
    }));
    let (data, at) = run(&mut sim, |sim, run| {
        let t = run.time();
        sim.append_waveform(run, "I1", &[(t, 1e-3), (t + 1e-6, 3e-3)])
            .unwrap();
    });
    check_change(&data, at, (1.0, 3.0), TAU);

    let high = |offset| FunctionSettings {
        shape: Shape::Square,
        frequency: 1.0,
        amplitude: 2e-3,
        offset,
        duty: 0.9,
        symmetry: 0.5,
        rise: 0.0,
    };
    let mut sim = current_source(Waveform::Function(Function::new(high(0.0))));
    let (data, at) = run(&mut sim, |sim, run| {
        sim.retune(run, "I1", &high(2e-3)).unwrap();
    });
    check_change(&data, at, (1.0, 3.0), TAU);
}

#[test]
fn a_rule_that_changes_a_state_wakes_them() {
    let mut c = Circuit::new();
    let (p, a) = (c.node("p"), c.node("a"));
    c.add_device(VoltageSource::new("V1", p, GND, 5.0).unwrap())
        .unwrap();
    rc(&mut c, "a", p);
    rc(&mut c, "b", p);
    c.add_state("on", 0.0).unwrap();
    let states = ["on".to_string()];
    let expr = |text| simf_expr::formula(text, &NoParameters, &Draws::new(0, 0), &states).unwrap();
    let closed = Formula::from_expr(&expr("on"), &mut c).unwrap();
    c.add_device(StateSwitch::new("S1", (a, GND), closed, 1e3, 1e12).unwrap())
        .unwrap();
    let late = Condition::from_expr(&expr("time > 30m"), &mut c).unwrap();
    let one = Formula::from_expr(&expr("1"), &mut c).unwrap();
    c.add_rule(Rule::new("late", late).unwrap().with_assignment("on", one))
        .unwrap();
    let mut sim = Simulator::new(c).unwrap();
    assert_eq!(sim.stats().parts, 2);
    let (data, _) = run(&mut sim, |_, _| {});
    check_change(&data, 30e-3, (5.0, 2.5), TAU / 2.0);
}

#[test]
fn points_added_to_a_source_wake_what_it_feeds() {
    let mut sim = two_sources(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, 1.0)],
    }));
    let (data, at) = run(&mut sim, |sim, run| {
        let t = run.time();
        sim.append_waveform(run, "V1", &[(t, 1.0), (t + 1e-6, 3.0)])
            .unwrap();
    });
    check_change(&data, at, (1.0, 3.0), TAU);
}

#[test]
fn a_retuned_generator_wakes_what_it_feeds() {
    // A square wave that stays high for the whole run, whose offset is raised by 2 V.
    let high = |offset| FunctionSettings {
        shape: Shape::Square,
        frequency: 1.0,
        amplitude: 2.0,
        offset,
        duty: 0.9,
        symmetry: 0.5,
        rise: 0.0,
    };
    let mut sim = two_sources(Waveform::Function(Function::new(high(0.0))));
    let (data, at) = run(&mut sim, |sim, run| {
        sim.retune(run, "V1", &high(2.0)).unwrap();
    });
    check_change(&data, at, (1.0, 3.0), TAU);
}

/// Where the pieces of a run end changes nothing, although parts go to rest and wake.
#[test]
fn a_run_in_pieces_is_the_run_in_one() {
    let pulse = Waveform::Pulse(Pulse {
        v1: 0.0,
        v2: 5.0,
        delay: 10e-3,
        rise: 1e-6,
        fall: 1e-6,
        width: 25e-3,
        period: f64::INFINITY,
        cycles: None,
    });
    let spec = Transient::new(5e-5, 60e-3);
    let whole = two_sources(pulse.clone()).transient(&spec).unwrap();
    let mut sim = two_sources(pulse);
    // The simulator is not new: another run left its parts at rest.
    sim.transient(&spec).unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    for piece in 1..=600 {
        sim.advance(&mut run, f64::from(piece) * 1e-4).unwrap();
    }
    let pieces = run.take_points();
    assert_eq!(whole.axis, pieces.axis);
    assert_eq!(whole.signals, pieces.signals);
    assert!(sim.stats().parts_at_rest > 1000, "{:?}", sim.stats());
}

/// A device whose current steps at a time it tells nobody of, except that it says nothing of
/// being steady: the default.
#[derive(Debug)]
struct Untold {
    to: NodeId,
}

impl Device for Untold {
    fn name(&self) -> &str {
        "X1"
    }

    fn dc_edges(&self, _: &mut Vec<simf_core::DcEdge>) {}

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        ctx.uses(self.to.row());
        Ok(())
    }

    fn load(&self, ctx: &LoadContext<'_>, stamper: &mut Stamper<'_>) {
        stamper.add_rhs(self.to.row(), if ctx.time > 30e-3 { 2e-3 } else { 0.0 });
    }
}

#[test]
fn a_device_that_does_not_say_it_is_steady_keeps_its_part_awake() {
    let mut c = Circuit::new();
    let p = c.node("p");
    c.add_device(VoltageSource::new("V1", p, GND, 1.0).unwrap())
        .unwrap();
    rc(&mut c, "a", p);
    rc(&mut c, "b", p);
    let a = c.node("a");
    c.add_device(Untold { to: a }).unwrap();
    let mut sim = Simulator::new(c).unwrap();
    assert_eq!(sim.stats().parts, 2);
    let (data, _) = run(&mut sim, |_, _| {});
    // It gives no corner to end a step at, so when it is seen depends on the steps.
    let times = &data.axis.as_ref().unwrap().values;
    let values = &data.signal("V(a)").unwrap().values;
    let before = values[times.partition_point(|&t| t < 29e-3)];
    let last = values.last().unwrap();
    assert!((before - 1.0).abs() < 1e-5, "{before}");
    assert!((last - 3.0).abs() < 1e-5, "{last}");
}

#[test]
fn it_can_be_switched_off() {
    let mut c = Circuit::new();
    let p = c.node("p");
    c.add_device(VoltageSource::new("V1", p, GND, 1.0).unwrap())
        .unwrap();
    rc(&mut c, "a", p);
    rc(&mut c, "b", p);
    let options = SimOptions {
        parts: false,
        ..SimOptions::default()
    };
    let mut sim = Simulator::with_options(c, options).unwrap();
    sim.transient(&Transient::new(5e-5, 60e-3)).unwrap();
    assert_eq!((sim.stats().parts, sim.stats().parts_at_rest), (0, 0));
}

#[test]
fn a_run_with_every_part_at_rest_can_be_stopped() {
    let mut c = Circuit::new();
    let p = c.node("p");
    c.add_device(VoltageSource::new("V1", p, GND, 1.0).unwrap())
        .unwrap();
    rc(&mut c, "a", p);
    rc(&mut c, "b", p);
    let mut sim = Simulator::new(c).unwrap();
    let mut run = sim.begin_transient(&Transient::new(5e-5, 60e-3)).unwrap();
    sim.advance(&mut run, 30e-3).unwrap();
    let solves = sim.stats().solves;
    sim.advance(&mut run, 40e-3).unwrap();
    assert_eq!(sim.stats().solves, solves, "a part is still solved");
    let control = Arc::new(RunControl::default());
    control.stop();
    sim.set_control(Some(control));
    let stopped = sim.advance(&mut run, 50e-3);
    assert!(matches!(stopped, Err(SimError::Stopped)), "{stopped:?}");
}

/// Reads `V(in)` against half of `V(s)`, a threshold it sets where it samples `V(s)`, and
/// keeps what it was told.
#[derive(Debug)]
struct Comparing {
    watches: [Watch; 1],
    supplies: [(NodeId, NodeId); 1],
    told: Arc<Mutex<Vec<(f64, bool)>>>,
}

impl Subsystem for Comparing {
    fn name(&self) -> &str {
        "comparing"
    }
    fn watches(&self) -> &[Watch] {
        &self.watches
    }
    fn drivers(&self) -> &[DriverOutput] {
        &[]
    }
    fn signals(&self) -> &[String] {
        &[]
    }
    fn reset(&mut self) {}
    fn settle(&mut self, _: &[bool], _: Settling) -> Result<Vec<String>, SimError> {
        Ok(Vec::new())
    }
    fn start(&mut self, _: &[bool]) -> Result<(), SimError> {
        Ok(())
    }
    fn input_changed(&mut self, _: usize, value: bool, time: f64) {
        self.told.lock().unwrap().push((time, value));
    }
    fn next_event(&mut self) -> Option<f64> {
        None
    }
    fn next_corner(&mut self, _: f64) -> Option<f64> {
        None
    }
    fn advance(&mut self, _: f64) -> Result<bool, SimError> {
        Ok(false)
    }
    fn take_changes(&mut self, _: &mut Vec<(usize, Segment)>) {}
    fn record(&self, _: f64, _: Solution<'_>, _: &mut Vec<f64>) {}
    fn record_ac(&self, _: AcSolution<'_>, _: &mut Vec<Complex64>) {}
    fn supplies(&self) -> &[(NodeId, NodeId)] {
        &self.supplies
    }
    fn sample(&mut self, values: &[f64]) -> Vec<String> {
        self.watches[0].rising = 0.5 * values[0];
        self.watches[0].falling = 0.5 * values[0];
        Vec::new()
    }
}

/// When [`moving_source`] moves.
const JUMP: f64 = 1e-3;

/// `V(p)`, at `from`, jumps to `to` right after [`JUMP`]: in a single step of the solver.
fn moving_source(c: &mut Circuit, from: f64, to: f64) -> NodeId {
    let p = c.node("p");
    let moves = Waveform::PiecewiseLinear(PiecewiseLinear {
        points: vec![(0.0, from), (JUMP, from), (JUMP.next_up(), to)],
    });
    c.add_device(VoltageSource::with_value("V1", p, GND, SourceValue::waveform(moves)).unwrap())
        .unwrap();
    p
}

/// Adds a [`Comparing`] of `input` with half of `supply`, runs the circuit for 60 ms with
/// parts at rest, and gives its points and what the [`Comparing`] was told.
fn compared(c: Circuit, input: NodeId, supply: NodeId) -> (Dataset, Vec<(f64, bool)>) {
    compared_with(c, input, None, supply)
}

/// The same with the watch's own supply `scale`: half of `supply` times V(`scale`).
fn compared_with(
    mut c: Circuit,
    input: NodeId,
    scale: Option<NodeId>,
    supply: NodeId,
) -> (Dataset, Vec<(f64, bool)>) {
    let told = Arc::new(Mutex::new(Vec::new()));
    c.add_subsystem(Box::new(Comparing {
        watches: [Watch {
            p: input,
            n: GND,
            supply: scale,
            rising: 0.0,
            falling: 0.0,
        }],
        supplies: [(supply, GND)],
        told: Arc::clone(&told),
    }));
    let mut sim = Simulator::new(c).unwrap();
    let data = sim.transient(&Transient::new(5e-5, 60e-3)).unwrap();
    assert!(sim.stats().parts_at_rest > 100, "{:?}", sim.stats());
    let told = told.lock().unwrap().clone();
    (data, told)
}

#[test]
fn a_threshold_follows_a_supply_to_its_state_of_rest() {
    // The supply follows V(p), 5 V and then 4 V, through 1 kΩ into 1 µF; the input, another part, is at 2 V. It
    // reads high once half the supply is down to 2 V, which an exponential never is: only its
    // state of rest. So the change comes then, long after the edge, a point after that part is
    // left out.
    let mut c = Circuit::new();
    let (p, input) = (moving_source(&mut c, 5.0, 4.0), c.node("in"));
    c.add_device(VoltageSource::new("V2", input, GND, 2.0).unwrap())
        .unwrap();
    rc(&mut c, "s", p);
    rc(&mut c, "b", input);
    let supply = c.node("s");
    let (data, told) = compared(c, input, supply);
    assert_eq!(*data.signal("V(s)").unwrap().values.last().unwrap(), 4.0);
    let after = 1e-3 + 10.0 * TAU;
    assert!(
        matches!(told[..], [(at, true)] if at > after),
        "after {after} s: {told:?}"
    );
}

#[test]
fn an_input_is_read_at_its_state_of_rest() {
    // As above, the other way around: V(s), going from 4 V to 5 V, is the input, against half
    // of 10 V. It is up to 5 V only at its state of rest, the point where its part is left out.
    let mut c = Circuit::new();
    let (p, supply) = (moving_source(&mut c, 4.0, 5.0), c.node("in"));
    c.add_device(VoltageSource::new("V2", supply, GND, 10.0).unwrap())
        .unwrap();
    rc(&mut c, "s", p);
    rc(&mut c, "b", supply);
    let input = c.node("s");
    let (_, told) = compared(c, input, supply);
    let after = 1e-3 + 10.0 * TAU;
    assert!(
        matches!(told[..], [(at, true)] if at > after),
        "after {after} s: {told:?}"
    );
}

/// A device that draws nothing, but whose equations cannot be solved the first time they are
/// loaded for a point at or after `at`.
#[derive(Debug)]
struct FailsOnce {
    to: NodeId,
    at: f64,
    failed: Arc<AtomicBool>,
}

impl Device for FailsOnce {
    fn name(&self) -> &str {
        "X1"
    }

    fn dc_edges(&self, _: &mut Vec<simf_core::DcEdge>) {}

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        ctx.uses(self.to.row());
        Ok(())
    }

    fn load(&self, ctx: &LoadContext<'_>, stamper: &mut Stamper<'_>) {
        let fails = ctx.time >= self.at && !self.failed.swap(true, Ordering::Relaxed);
        stamper.add_rhs(self.to.row(), if fails { f64::NAN } else { 0.0 });
    }
}

/// The threshold follows V(p) itself, 5 V and then 4 V, at rest again a step after [`JUMP`]: the input, a
/// node at 2 V that no part moves, reads high at the next point, where nothing it depends on
/// moved. With `fails`, the point it jumps at is solved as a whole.
fn check_threshold_of_a_source(fails: bool) {
    let mut c = Circuit::new();
    let (p, input) = (moving_source(&mut c, 5.0, 4.0), c.node("in"));
    c.add_device(VoltageSource::new("V2", input, GND, 2.0).unwrap())
        .unwrap();
    rc(&mut c, "a", p);
    rc(&mut c, "b", input);
    let failed = Arc::new(AtomicBool::new(false));
    if fails {
        let (to, failed) = (c.node("a"), Arc::clone(&failed));
        let at = JUMP.next_up();
        c.add_device(FailsOnce { to, at, failed }).unwrap();
    }
    let (data, told) = compared(c, input, p);
    assert_eq!(failed.load(Ordering::Relaxed), fails);
    let times = &data.axis.as_ref().unwrap().values;
    let k = times.partition_point(|&t| t <= JUMP);
    assert_eq!(data.signal("V(p)").unwrap().values[k - 1..=k], [5.0, 4.0]);
    let next = times[k + 1];
    assert_eq!(told, [(next, true)]);
}

#[test]
fn a_threshold_follows_a_source_to_its_last_corner() {
    check_threshold_of_a_source(false);
}

#[test]
fn a_threshold_set_at_a_point_solved_as_a_whole_is_read_at_the_next() {
    check_threshold_of_a_source(true);
}

/// Half of V(s), which goes from 5 V to 4 V through 1 kΩ into 1 µF, passes the input, at rest at
/// 2.25 V, a time constant's ln 2 after it starts. The threshold follows V(s) as the subsystem
/// samples it, or (`own`) as the watch's own supply.
fn check_threshold_passing_an_input_at_rest(own: bool) {
    let mut c = Circuit::new();
    let (p, input, one) = (moving_source(&mut c, 5.0, 4.0), c.node("in"), c.node("one"));
    for (name, node, volts) in [("V2", input, 2.25), ("V3", one, 1.0)] {
        c.add_device(VoltageSource::new(name, node, GND, volts).unwrap())
            .unwrap();
    }
    rc(&mut c, "s", p);
    rc(&mut c, "b", input);
    let s = c.node("s");
    let (_, told) = if own {
        compared_with(c, input, Some(s), one)
    } else {
        compared(c, input, s)
    };
    let at = JUMP + TAU * 2.0_f64.ln();
    // Within a step (50 µs at most) and the threshold's sample, a step late.
    assert!(
        matches!(told[..], [(t, true)] if (t - at).abs() < 1e-4),
        "{at}: {told:?}"
    );
}

#[test]
fn a_sampled_threshold_passes_an_input_at_rest() {
    check_threshold_passing_an_input_at_rest(false);
}

#[test]
fn a_watchs_own_supply_passes_an_input_at_rest() {
    check_threshold_passing_an_input_at_rest(true);
}
