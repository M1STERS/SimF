//! What a large part did after the edges before, used again (`analysis/trails.rs`), against exact
//! solutions: one output of a chip charges so many capacitors that the part is too large for its
//! waveforms to be kept. Each has the same resistance and capacitance, or takes next to nothing,
//! so every voltage is a sequence of exponentials all the same.

use simf_core::elements::{
    Capacitor, CurrentSource, DigitalDriver, Resistor, StateSwitch, VoltageSource,
};
use simf_core::waveform::{PiecewiseLinear, SourceValue, Waveform};
use simf_core::{
    AcSolution, Circuit, Complex64, Condition, Dataset, DcEdge, Device, DriverOutput, Formula,
    LoadContext, NodeId, Rule, Segment, Settling, SetupContext, SimError, SimOptions, Simulator,
    Slot, Solution, Stamper, Statistics, Subsystem, Transient, Watch,
};
use simf_expr::{Draws, Names};

const GND: NodeId = NodeId::GROUND;
const VDD: f64 = 5.0;
/// The resistance of the output, how many branches it drives, and the resistance and the
/// capacitance of each.
const ROUT: f64 = 5.0;
const BRANCHES: usize = 14;
const R: f64 = 930.0;
const C: f64 = 1e-9;
/// Seen from a branch, the output's resistance carries the current of all of them.
const OHMS: f64 = R + ROUT * BRANCHES as f64;
const TAU: f64 = OHMS * C;
/// How far a voltage may be off, five times `reltol` of the supply, and a current.
const VOLTS: f64 = 5e-4 * VDD;
const AMPERES: f64 = VOLTS / OHMS;

/// (When, which output, high or low), in order.
type Changes = Vec<(f64, usize, bool)>;

/// A chip that sets its outputs at given times.
#[derive(Debug)]
struct Player {
    drivers: Vec<DriverOutput>,
    changes: Changes,
    next: usize,
    due: Vec<(usize, Segment)>,
}

impl Subsystem for Player {
    fn name(&self) -> &str {
        "player"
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
        self.due.clear();
    }
    fn settle(&mut self, _: &[bool], _: Settling) -> Result<Vec<String>, SimError> {
        Ok(Vec::new())
    }
    fn start(&mut self, _: &[bool]) -> Result<(), SimError> {
        Ok(())
    }
    fn input_changed(&mut self, _: usize, _: bool, _: f64) {}
    fn next_event(&mut self) -> Option<f64> {
        self.changes.get(self.next).map(|c| c.0)
    }
    fn next_corner(&mut self, _: f64) -> Option<f64> {
        None
    }
    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        while let Some(&(at, output, high)) = self.changes.get(self.next).filter(|c| c.0 <= time) {
            self.due.push((output, level(at, high)));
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

fn level(start: f64, high: bool) -> Segment {
    Segment {
        start,
        ..Segment::constant(f64::from(u8::from(high)), 1.0 / ROUT)
    }
}

/// 1 TΩ (1e-12 S), which says that it is nonlinear, as only such parts are followed. From
/// `lies_from` on it is 1 kΩ, which it does not say.
#[derive(Debug)]
struct Odd {
    node: NodeId,
    slots: [Slot; 4],
    lies_from: f64,
}

impl Device for Odd {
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
        let lies = ctx.time >= self.lies_from;
        s.conductance(&self.slots, if lies { 1e-3 } else { 1e-12 });
    }
    fn is_nonlinear(&self) -> bool {
        true
    }
    fn steady_until(&self, _: f64) -> f64 {
        f64::INFINITY
    }
    fn is_repeatable(&self) -> bool {
        true
    }
}

/// Output 0, low at first, with its branches to the nodes a0, a1...; and what the chip does.
struct Bench {
    circuit: Circuit,
    a: Vec<NodeId>,
    /// The output itself.
    pin: NodeId,
    changes: Changes,
    outputs: usize,
}

fn bench(changes: Changes) -> Bench {
    bench_with(SourceValue::dc(VDD), 1, f64::INFINITY, changes)
}

fn bench_with(supply: SourceValue, outputs: usize, lies_from: f64, changes: Changes) -> Bench {
    let mut c = Circuit::new();
    let vdd = c.node("vdd");
    c.add_device(VoltageSource::with_value("V1", vdd, GND, supply).unwrap())
        .unwrap();
    // (A second part: a circuit that is all one part is solved as a whole.)
    let half = c.node("half");
    c.add_device(Resistor::new("Rhigh", vdd, half, 1e9).unwrap())
        .unwrap();
    c.add_device(Resistor::new("Rlow", half, GND, 1e9).unwrap())
        .unwrap();
    let mut driver = DigitalDriver::new("U1", GND).supplied_by(vdd);
    for k in 0..outputs {
        let pin = c.node(&format!("p{k}"));
        let output = driver.add_output(pin, 0.0).unwrap();
        driver.push(output, level(0.0, false));
    }
    c.add_device(driver).unwrap();
    let pin = c.node("p0");
    let a: Vec<NodeId> = (0..BRANCHES).map(|k| c.node(&format!("a{k}"))).collect();
    for (k, &a) in a.iter().enumerate() {
        c.add_device(Resistor::new(format!("R{k}"), pin, a, R).unwrap())
            .unwrap();
        c.add_device(Capacitor::new(format!("C{k}"), a, GND, C).unwrap())
            .unwrap();
    }
    c.add_device(Odd {
        node: a[0],
        slots: [Slot::NONE; 4],
        lies_from,
    })
    .unwrap();
    Bench {
        circuit: c,
        a,
        pin,
        changes,
        outputs,
    }
}

impl Bench {
    fn simulator(mut self, options: SimOptions) -> Simulator {
        let driver = |output| DriverOutput {
            device: "U1".into(),
            output,
        };
        self.circuit.add_subsystem(Box::new(Player {
            drivers: (0..self.outputs).map(driver).collect(),
            changes: self.changes,
            next: 0,
            due: Vec::new(),
        }));
        Simulator::with_options(self.circuit, options).unwrap()
    }

    fn run(self, tstop: f64) -> (Dataset, Statistics) {
        let mut sim = self.simulator(options());
        let data = sim.transient(&Transient::new(1e-6, tstop)).unwrap();
        (data, *sim.stats())
    }
}

fn options() -> SimOptions {
    SimOptions {
        reltol: 1e-4,
        trtol: 0.2,
        ..SimOptions::default()
    }
}

/// Edges at every `period`, high for `high` of it, from `from` on.
fn pulses(output: usize, from: f64, period: f64, high: f64, count: usize) -> Changes {
    let at = |k: usize| from + k as f64 * period;
    (0..count)
        .flat_map(|k| [(at(k), output, true), (at(k) + high, output, false)])
        .collect()
}

fn times(data: &Dataset) -> &[f64] {
    &data.axis.as_ref().unwrap().values
}

fn values<'a>(data: &'a Dataset, name: &str) -> &'a [f64] {
    let signal = data.signal(name);
    &signal.unwrap_or_else(|| panic!("no {name}")).values
}

/// The value of `name` at `t`, read off the line between its points.
fn read(data: &Dataset, name: &str, t: f64) -> f64 {
    let (times, v) = (times(data), values(data, name));
    let k = times.partition_point(|&at| at < t);
    v[k - 1] + (v[k] - v[k - 1]) * (t - times[k - 1]) / (times[k] - times[k - 1])
}

/// Checks `name` at every point but within 1 ps after an edge, where it may jump.
fn check(
    data: &Dataset,
    name: &str,
    tolerance: f64,
    changes: &Changes,
    exact: impl Fn(f64) -> f64,
) {
    let mut checked = 0;
    for (&t, &v) in times(data).iter().zip(values(data, name)) {
        let edge = changes.partition_point(|c| c.0 <= t);
        if edge > 0 && t - changes[edge - 1].0 < 1e-12 {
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

/// The exact voltage of a branch: at each stop (when, the voltage it goes to from there, with
/// which time constant).
fn exact(stops: &[(f64, f64, f64)], t: f64) -> f64 {
    let (mut now, mut volts, mut end, mut tau) = (0.0, 0.0, 0.0, TAU);
    for &(at, to, with) in stops.iter().take_while(|s| s.0 < t) {
        volts = end + (volts - end) * (-(at - now) / tau).exp();
        (now, end, tau) = (at, to, with);
    }
    end + (volts - end) * (-(t - now) / tau).exp()
}

fn stops(changes: &Changes) -> Vec<(f64, f64, f64)> {
    let to = |c: &(f64, usize, bool)| (c.0, if c.2 { VDD } else { 0.0 }, TAU);
    changes.iter().filter(|c| c.1 == 0).map(to).collect()
}

#[test]
fn edges_from_rest_are_solved_a_few_times_only() {
    // 1 µs of time constant, 50 µs apart.
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 50);
    let (data, stats) = bench(changes.clone()).run(5e-3);
    let stops = stops(&changes);
    let current = |t: f64| {
        let end = stops[..stops.partition_point(|s| s.0 < t)].last();
        (end.map_or(0.0, |s| s.1) - exact(&stops, t)) / OHMS
    };
    check(&data, "V(a0)", VOLTS, &changes, |t| exact(&stops, t));
    check(&data, "V(a9)", VOLTS, &changes, |t| exact(&stops, t));
    check(&data, "I(C0)", AMPERES, &changes, current);
    check(&data, "I(R9)", AMPERES, &changes, current);
    // The supply gives what all the branches take, while the output is high.
    let all = BRANCHES as f64;
    check(&data, "I(V1)", all * AMPERES, &changes, |t| {
        -all * current(t).max(0.0)
    });
    // Of the 50 rises and 50 falls, the first, the second and what is compared are solved.
    assert!(
        stats.steps_repeated > 3 * stats.accepted_steps / 4,
        "{stats:?}"
    );
    assert_eq!(stats.waveforms, 0, "{stats:?}");
}

#[test]
fn edges_that_cut_each_other_short_are_as_exact() {
    // 45 % at 700 kHz into 1 µs: each edge starts in the middle of the last one, and the first
    // ones each from somewhere else.
    let period = 1.0 / 700e3;
    let changes = pulses(0, 1e-6, period, 0.45 * period, 60);
    let (data, stats) = bench(changes.clone()).run(90e-6);
    let stops = stops(&changes);
    check(&data, "V(a3)", VOLTS, &changes, |t| exact(&stops, t));
    assert!(stats.steps_hinted > 300, "{stats:?}");
    assert!(stats.steps_repeated > 500, "{stats:?}");
}

#[test]
fn a_very_slow_capacitor_among_fast_ones_does_not_stand_still() {
    // Each pulse adds 5 nV to it, less than two starts may differ by to be the same: it is
    // charged through 1 MΩ, by 5 V for 5 µs each time. The others never come to rest in between.
    let changes = pulses(0, 10e-6, 10e-6, 5e-6, 1000);
    let mut bench = bench(changes);
    let (pin, slow) = (bench.pin, bench.circuit.node("slow"));
    let c = &mut bench.circuit;
    c.add_device(Resistor::new("Rs", pin, slow, 1e6).unwrap())
        .unwrap();
    c.add_device(Capacitor::new("Cs", slow, GND, 5e-3).unwrap())
        .unwrap();
    let (data, stats) = bench.run(10e-3 + 9e-6);
    let wanted = 1000.0 * 5e-6 * VDD / 1e6 / 5e-3;
    let v = *values(&data, "V(slow)").last().unwrap();
    assert!((v - wanted).abs() < 0.01 * wanted, "{v}, not {wanted}");
    assert!(
        stats.steps_repeated > 3 * stats.accepted_steps / 4,
        "{stats:?}"
    );
}

/// Straight lines between `points`.
fn lines(points: Vec<(f64, f64)>) -> SourceValue {
    SourceValue {
        waveform: Some(Waveform::PiecewiseLinear(PiecewiseLinear { points })),
        ..SourceValue::dc(0.0)
    }
}

#[test]
fn after_another_supply_the_edges_are_others() {
    // It goes from 5 V to 4 V while the output is low, so that every rise starts from 0 V.
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 60);
    let moves = 1e-3 + 80e-6;
    let supply = lines(vec![(0.0, VDD), (moves, VDD), (moves + 5e-6, 4.0)]);
    let (data, stats) = bench_with(supply, 1, f64::INFINITY, changes.clone()).run(6e-3);
    let mut stops = stops(&changes);
    for stop in stops.iter_mut().filter(|s| s.0 > moves && s.1 > 0.0) {
        stop.1 = 4.0;
    }
    check(&data, "V(a0)", VOLTS, &changes, |t| exact(&stops, t));
    // (Those after it are found again too, the rises as well as the falls.)
    assert!(stats.steps_repeated > 8000, "{stats:?}");
}

struct NoParameters;

impl Names for NoParameters {
    fn parameter(&self, _name: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}

fn expression(text: &str) -> simf_expr::Expr {
    simf_expr::formula(text, &NoParameters, &Draws::new(0, 0), &["s1".into()]).unwrap()
}

#[test]
fn after_a_rule_the_edges_are_others() {
    // In the middle of a rise it closes a switch at the pin, to ground through the output's own
    // resistance: half the voltage comes from half the resistance. The edges after it have the
    // same drivers and, going up, the same start as those before.
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 20);
    let closes = 10e-6 + 9.0 * 100e-6 + 0.7e-6;
    let mut bench = bench(changes.clone());
    let pin = bench.pin;
    let c = &mut bench.circuit;
    c.add_state("s1", 0.0).unwrap();
    let closed = Formula::from_expr(&expression("s1"), c).unwrap();
    c.add_device(StateSwitch::new("S1", (pin, GND), closed, ROUT, 1e12).unwrap())
        .unwrap();
    let trigger = Condition::from_expr(&expression(&format!("time > {closes:e}")), c).unwrap();
    let one = Formula::from_expr(&expression("1"), c).unwrap();
    c.add_rule(
        Rule::new("close", trigger)
            .unwrap()
            .with_assignment("s1", one),
    )
    .unwrap();
    let (data, stats) = bench.run(2e-3);
    let half = (R + 0.5 * ROUT * BRANCHES as f64) * C;
    let mut stops = stops(&changes);
    for stop in stops.iter_mut().filter(|s| s.0 > closes) {
        *stop = (stop.0, 0.5 * stop.1, half);
    }
    let at = stops.partition_point(|s| s.0 < closes);
    stops.insert(at, (closes, 0.5 * VDD, half));
    check(&data, "V(a0)", 2.0 * VOLTS, &changes, |t| exact(&stops, t));
    assert!(stats.steps_repeated > 200, "{stats:?}");
}

#[test]
fn a_part_with_edges_of_its_own_is_as_exact_and_disturbs_nothing() {
    // A large part that repeats, and a small one whose output changes at any time in between:
    // the steps have to follow both.
    let mut changes = pulses(0, 10e-6, 100e-6, 50e-6, 40);
    changes.extend(pulses(1, 3e-6, 31.7e-6, 12.1e-6, 126));
    changes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut bench = bench_with(SourceValue::dc(VDD), 2, f64::INFINITY, changes.clone());
    let c = &mut bench.circuit;
    let (pin, b) = (c.node("p1"), c.node("b"));
    // (The same time constant.)
    c.add_device(Resistor::new("Rb", pin, b, OHMS - ROUT).unwrap())
        .unwrap();
    c.add_device(Capacitor::new("Cb", b, GND, C).unwrap())
        .unwrap();
    let (data, stats) = bench.run(4e-3);
    let own = changes.iter().filter(|c| c.1 == 1);
    let own: Vec<_> = own.map(|c| (c.0, 0, c.2)).collect();
    let (large, small) = (stops(&changes), stops(&own));
    check(&data, "V(a0)", VOLTS, &changes, |t| exact(&large, t));
    check(&data, "V(b)", VOLTS, &changes, |t| exact(&small, t));
    assert!(stats.steps_hinted > 500, "{stats:?}");
}

#[test]
fn a_source_changed_during_the_run_makes_other_edges() {
    // The source of a current into a0 is given another waveform when the output is low, after
    // many edges. Nothing else tells an edge after it from one before.
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 20);
    let mut bench = bench(changes);
    let far = bench.a[0];
    let c = &mut bench.circuit;
    c.add_device(CurrentSource::with_value("I1", GND, far, lines(vec![(0.0, 0.0)])).unwrap())
        .unwrap();
    let mut sim = bench.simulator(options());
    let mut run = sim.begin_transient(&Transient::new(1e-6, 2e-3)).unwrap();
    let edge = 10e-6 + 12.0 * 100e-6;
    sim.advance(&mut run, edge - 1e-6).unwrap();
    let t = run.time();
    // It has no time to charge a0 by 0.1 µV before the next edge.
    let next = edge - 3e-12;
    assert!(t < next, "{t}");
    let amperes = 20e-6;
    sim.append_waveform(&mut run, "I1", &[(next, 0.0), (next + 1e-12, amperes)])
        .unwrap();
    assert!(sim.stats().steps_repeated > 100, "{:?}", sim.stats());
    run.take_points();
    sim.advance(&mut run, 2e-3).unwrap();
    let data = run.take_points();
    // Nine time constants later, before the part rests: what the current makes of R and of ROUT
    // is on top.
    let v = read(&data, "V(a0)", edge + 9.0 * TAU);
    let wanted = VDD + amperes * (R + ROUT);
    assert!((v - wanted).abs() < VOLTS, "{v}, not {wanted}");
}

#[test]
fn a_part_that_does_not_repeat_is_found_out() {
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 70);
    let last = changes[changes.len() - 1].0;
    let odd = bench_with(SourceValue::dc(VDD), 1, 2e-3, changes);
    let (data, stats) = odd.run(7e-3);
    assert!(stats.steps_repeated > 100, "{stats:?}");
    // At the 32nd use at the latest, long before the last edges. 1 kΩ at a0, and all the
    // branches through ROUT: the others end at the pin's voltage.
    let v = read(&data, "V(a0)", last - 1e-6);
    let wanted = VDD * 1e3 / (1e3 + R + ROUT);
    assert!((v - wanted).abs() < VOLTS, "{v}, not {wanted}");
}

#[test]
fn a_run_in_pieces_is_the_same_run() {
    let changes = pulses(0, 10e-6, 37e-6, 11e-6, 25);
    let spec = Transient::new(1e-6, 1e-3);
    let mut sim = bench(changes.clone()).simulator(options());
    let whole = sim.transient(&spec).unwrap();
    assert!(sim.stats().steps_repeated > 100, "{:?}", sim.stats());
    let mut sim = bench(changes).simulator(options());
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
fn a_run_of_fixed_steps_or_without_waveforms_does_not_look_back() {
    let changes = pulses(0, 10e-6, 100e-6, 50e-6, 5);
    let stops = stops(&changes);
    let without = SimOptions {
        waveforms: false,
        ..options()
    };
    let fixed = Transient {
        fixed_step: true,
        ..Transient::new(1e-6, 0.5e-3)
    };
    let fixed = Transient {
        tmax: Some(0.02e-6),
        ..fixed
    };
    for (options, spec) in [(without, Transient::new(1e-6, 0.5e-3)), (options(), fixed)] {
        let mut sim = bench(changes.clone()).simulator(options);
        let data = sim.transient(&spec).unwrap();
        let stats = sim.stats();
        assert_eq!((stats.steps_hinted, stats.steps_repeated), (0, 0));
        // (SPICE's truncation error lets through that much more, and so do fixed steps of a
        // fiftieth of the time constant.)
        check(&data, "V(a0)", 10.0 * VOLTS, &changes, |t| exact(&stops, t));
    }
}
