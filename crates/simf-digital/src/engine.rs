//! The engine: nets, the event queue, and settling.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, VecDeque};

use crate::part::{CLK, CLR, D, DATA, ENABLE, PRE, R, S};
use crate::{DigitalError, Function, Logic, Part, Timing};

/// A net of the digital circuit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NetId(usize);

/// A part added to an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PartId(usize);

/// A change of a net's level: from `from` at `start`, linearly to `to` over `duration`
/// (0 for a step), or, when `tau` is not zero, exponentially with time constant `tau`.
/// The first transition of every net is its operating point: a constant level from
/// time 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    /// When it starts (seconds).
    pub start: f64,
    /// The level it starts from (volts, relative to the driver's common terminal).
    pub from: f64,
    /// The level it goes to.
    pub to: f64,
    /// How long a linear change takes; 0 for a step or an exponential one.
    pub duration: f64,
    /// The time constant of an exponential change; 0 for a linear one.
    pub tau: f64,
    /// The net's value once it starts.
    pub value: Logic,
}

impl Transition {
    /// The level at `time`, which must not be before `start`.
    pub fn level(&self, time: f64) -> f64 {
        if self.tau > 0.0 {
            let elapsed = (time - self.start).max(0.0);
            self.to + (self.from - self.to) * (-elapsed / self.tau).exp()
        } else if time >= self.start + self.duration || self.duration == 0.0 {
            self.to
        } else if time <= self.start {
            self.from
        } else {
            self.from + (self.to - self.from) * (time - self.start) / self.duration
        }
    }

    /// When the level reaches `threshold`, if it does: rising or falling, as the
    /// transition goes.
    fn reaches(&self, threshold: f64) -> Option<f64> {
        let rising = self.to > self.from;
        let ahead = |level: f64| {
            if rising {
                level >= threshold
            } else {
                level <= threshold
            }
        };
        if ahead(self.from) {
            return Some(self.start);
        }
        if self.tau > 0.0 {
            // The level only approaches `to`: a threshold exactly at it is never reached.
            let strictly = if rising {
                self.to > threshold
            } else {
                self.to < threshold
            };
            return strictly.then(|| {
                self.start + self.tau * ((self.from - self.to) / (threshold - self.to)).ln()
            });
        }
        ahead(self.to).then(|| {
            let fraction = ((threshold - self.from) / (self.to - self.from)).clamp(0.0, 1.0);
            self.start + fraction * self.duration
        })
    }
}

/// The end of a ramp, ordered so that a heap gives the earliest first.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Corner(f64);

impl Eq for Corner {}

impl PartialOrd for Corner {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Corner {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0)
    }
}

/// Which output of a part.
const Q: usize = 0;
const Q_BAR: usize = 1;

#[derive(Debug)]
struct Net {
    name: String,
    /// The outputs that drive it.
    drivers: Vec<(PartId, usize)>,
    /// The inputs it feeds: part and slot.
    loads: Vec<(PartId, usize)>,
    /// A value set from outside the engine (by [`Engine::drive`]).
    external: Option<Logic>,
    /// Its value now: the resolution of what drives it.
    value: Logic,
    history: Vec<Transition>,
    /// Counts the transitions, so that a crossing of an older ramp is recognized.
    version: u64,
}

#[derive(Debug)]
struct PartState {
    spec: Part,
    /// Each input as the part reads it.
    seen: Vec<Logic>,
    /// What each output drives now (Q, /Q).
    outputs: [Logic; 2],
    /// A change of each output that is scheduled but has not started.
    pending: [Option<Logic>; 2],
    /// Counts the schedules of each output, so that a cancelled change is recognized.
    versions: [u64; 2],
    /// A flip-flop's Q.
    state: Logic,
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    /// A value set from outside reaches the net.
    External { net: NetId, value: Logic },
    /// An output starts to change.
    Output {
        part: PartId,
        output: usize,
        value: Logic,
        version: u64,
    },
    /// A ramp on a net reaches the threshold of one of its loads.
    Input {
        part: PartId,
        slot: usize,
        value: Logic,
        net: NetId,
        version: u64,
    },
}

#[derive(Debug, Clone, Copy)]
struct Event {
    time: f64,
    /// The order the event was scheduled in, which breaks ties of time.
    order: u64,
    kind: Kind,
}

impl PartialEq for Event {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Event {}

impl PartialOrd for Event {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Event {
    /// Reversed, so that the heap gives the earliest event first.
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .time
            .total_cmp(&self.time)
            .then(other.order.cmp(&self.order))
    }
}

/// An event-driven digital circuit.
///
/// Every change of an output is scheduled `td` after the input change that caused it,
/// and cancelled if the inputs go back before then (inertial delay, as LTspice's
/// gates and VHDL's default). A changing output ramps over its rise or fall time, and
/// each load reads the new value when the ramp reaches that load's threshold.
#[derive(Debug, Default)]
pub struct Engine {
    nets: Vec<Net>,
    names: HashMap<String, NetId>,
    parts: Vec<PartState>,
    queue: BinaryHeap<Event>,
    order: u64,
    time: f64,
    settled: bool,
    /// The ends of the ramps that started, earliest first.
    corners: BinaryHeap<Corner>,
    /// A net that parts drive jumped since [`take_jumped`](Self::take_jumped) was last
    /// called.
    jumped: bool,
}

/// How many evaluations settling, or one instant of a transient, may take per part
/// before the circuit is taken to be oscillating.
const EVALUATIONS_PER_PART: usize = 100;

/// The work of one settle: the parts left to evaluate, which of them are queued, how
/// many evaluations it may still take, and the parts that changed last, which the
/// error names if it never ends.
struct SettleRun {
    work: VecDeque<PartId>,
    queued: Vec<bool>,
    left: usize,
    recent: VecDeque<PartId>,
}

/// The output of `table` for `inputs`: its value if it is the same whatever the unknown
/// inputs are, and X otherwise.
fn table_output(table: &crate::TruthTable, inputs: &[Logic]) -> Logic {
    let mut known = 0;
    let mut unknown = Vec::new();
    for (k, v) in inputs.iter().enumerate() {
        match v {
            Logic::One => known |= 1 << k,
            Logic::Zero => {}
            Logic::X | Logic::Z => unknown.push(k),
        }
    }
    let first = table.output(known);
    for choice in 1..1usize << unknown.len() {
        let mut row = known;
        for (bit, &k) in unknown.iter().enumerate() {
            if choice >> bit & 1 == 1 {
                row |= 1 << k;
            }
        }
        if table.output(row) != first {
            return Logic::X;
        }
    }
    Logic::from(first)
}

/// `f` of two inputs that may be unknown: its value if it is the same whatever the
/// unknown ones are, and X otherwise.
fn either_way(a: Logic, b: Logic, f: impl Fn(bool, bool) -> Logic) -> Logic {
    let options = |v: Logic| match v {
        Logic::Zero => &[false][..],
        Logic::One => &[true][..],
        Logic::X | Logic::Z => &[false, true][..],
    };
    let mut outcome = None;
    for &x in options(a) {
        for &y in options(b) {
            let value = f(x, y);
            match outcome {
                None => outcome = Some(value),
                Some(seen) if seen != value => return Logic::X,
                Some(_) => {}
            }
        }
    }
    outcome.unwrap_or(Logic::X)
}

impl Engine {
    /// An empty circuit.
    pub fn new() -> Self {
        Self::default()
    }

    /// The net `name`, created if new.
    pub fn net(&mut self, name: &str) -> NetId {
        if let Some(&id) = self.names.get(name) {
            return id;
        }
        let id = NetId(self.nets.len());
        self.nets.push(Net {
            name: name.to_string(),
            drivers: Vec::new(),
            loads: Vec::new(),
            external: None,
            value: Logic::Z,
            history: Vec::new(),
            version: 0,
        });
        self.names.insert(name.to_string(), id);
        id
    }

    /// The name of `net`.
    pub fn net_name(&self, net: NetId) -> &str {
        &self.nets[net.0].name
    }

    /// The name of `part`.
    pub fn part_name(&self, part: PartId) -> &str {
        &self.parts[part.0].spec.name
    }

    /// Adds `part`, after checking it.
    pub fn add(&mut self, part: Part) -> Result<PartId, DigitalError> {
        part.check()?;
        let id = PartId(self.parts.len());
        for (slot, net) in part.inputs.iter().enumerate() {
            if let Some(net) = net {
                self.nets[net.0].loads.push((id, slot));
            }
        }
        for (output, net) in [(Q, part.q), (Q_BAR, part.q_bar)] {
            if let Some(net) = net {
                self.nets[net.0].drivers.push((id, output));
            }
        }
        let state = Logic::from(part.start_high);
        let seen = vec![Logic::Zero; part.inputs.len()];
        self.parts.push(PartState {
            spec: part,
            seen,
            outputs: [Logic::Zero; 2],
            pending: [None; 2],
            versions: [0; 2],
            state,
        });
        Ok(id)
    }

    /// Sets the value of `net` from outside the engine (an analog input crossing its
    /// threshold, or a test) from `time` on. Before [`settle`](Self::settle), at time
    /// 0, it is the value the operating point starts from, as with [`set`](Self::set).
    pub fn drive(&mut self, net: NetId, value: Logic, time: f64) {
        if !self.settled && time <= 0.0 {
            self.set(net, value);
            return;
        }
        self.schedule(time, Kind::External { net, value });
    }

    /// Sets the value of `net` from outside the engine for the next
    /// [`settle`](Self::settle): an operating point, or the next point of a DC sweep.
    pub fn set(&mut self, net: NetId, value: Logic) {
        self.nets[net.0].external = Some(value);
    }

    /// Back to the state the parts were added in: no value set from outside, every
    /// output and input low, flip-flops at their start value, nothing scheduled.
    pub fn reset(&mut self) {
        for net in &mut self.nets {
            net.external = None;
            net.value = Logic::Z;
            net.history.clear();
            net.version += 1;
        }
        for part in &mut self.parts {
            part.seen.fill(Logic::Zero);
            part.outputs = [Logic::Zero; 2];
            part.pending = [None; 2];
            part.versions[0] += 1;
            part.versions[1] += 1;
            part.state = Logic::from(part.spec.start_high);
        }
        self.queue.clear();
        self.corners.clear();
        self.jumped = false;
        self.time = 0.0;
        self.settled = false;
    }

    /// Sets the delays and ramps of `part`, for the changes scheduled from now on: a change
    /// already scheduled keeps its time, and ramps as the part does when it starts.
    pub fn set_timing(&mut self, part: PartId, timing: Timing) {
        self.parts[part.0].spec.set_timing(timing);
    }

    /// Sets the input thresholds (rising, falling) of `part`, for the changes of the
    /// nets it reads that start from now on.
    pub fn set_thresholds(&mut self, part: PartId, rising: f64, falling: f64) {
        self.parts[part.0].spec.thresholds = Some((rising, falling));
    }

    /// The input nets of `part`, in its slot order; `None` for an unused slot.
    pub fn part_inputs(&self, part: PartId) -> &[Option<NetId>] {
        &self.parts[part.0].spec.inputs
    }

    /// Whether a net that parts drive jumped, changing at once instead of along a ramp,
    /// since the last call (or since the engine last settled or started).
    pub fn take_jumped(&mut self) -> bool {
        std::mem::take(&mut self.jumped)
    }

    /// The end of the first ramp still going on after `time`, if there is one: a
    /// corner of the waveform of a net.
    pub fn next_corner(&mut self, time: f64) -> Option<f64> {
        while let Some(&Corner(end)) = self.corners.peek() {
            if end > time {
                return Some(end);
            }
            self.corners.pop();
        }
        None
    }

    /// The value of `net` now.
    pub fn value(&self, net: NetId) -> Logic {
        self.nets[net.0].value
    }

    /// The level of `net` at `time` (volts, relative to its driver's common terminal).
    pub fn level(&self, net: NetId, time: f64) -> f64 {
        let history = &self.nets[net.0].history;
        let k = history.partition_point(|t| t.start <= time);
        history
            .get(k.saturating_sub(1))
            .map_or(f64::NAN, |t| t.level(time))
    }

    /// Every transition of `net`, from its operating point on.
    pub fn transitions(&self, net: NetId) -> &[Transition] {
        &self.nets[net.0].history
    }

    /// The time the engine has reached.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// The time of the next scheduled change, if there is one.
    pub fn next_event(&mut self) -> Option<f64> {
        while let Some(event) = self.queue.peek() {
            if self.is_stale(&event.kind) {
                self.queue.pop();
            } else {
                return Some(event.time);
            }
        }
        None
    }

    fn schedule(&mut self, time: f64, kind: Kind) {
        self.order += 1;
        self.queue.push(Event {
            time,
            order: self.order,
            kind,
        });
    }

    /// Whether a scheduled change was cancelled or overtaken.
    fn is_stale(&self, kind: &Kind) -> bool {
        match *kind {
            Kind::External { .. } => false,
            Kind::Output {
                part,
                output,
                version,
                ..
            } => self.parts[part.0].versions[output] != version,
            Kind::Input { net, version, .. } => self.nets[net.0].version != version,
        }
    }

    /// The value of `net` from what drives it.
    fn resolved(&self, net: NetId) -> Logic {
        let n = &self.nets[net.0];
        let outputs = n
            .drivers
            .iter()
            .map(|&(part, output)| self.parts[part.0].outputs[output]);
        Logic::resolve(n.external.into_iter().chain(outputs))
    }

    /// The part whose levels describe `net`: its first driver, or none for a net only
    /// driven from outside.
    fn level_part(&self, net: NetId) -> Option<&Part> {
        self.nets[net.0]
            .drivers
            .first()
            .map(|&(part, _)| &self.parts[part.0].spec)
    }

    fn level_of(&self, net: NetId, value: Logic) -> f64 {
        match self.level_part(net) {
            Some(part) => part.level_of(value),
            // A net driven from outside: its value as 0 or 1 volt.
            None => match value {
                Logic::Zero => 0.0,
                Logic::One => 1.0,
                _ => 0.5,
            },
        }
    }

    /// The outputs `part` wants, from what its inputs read. A flip-flop's edges are
    /// taken only when `clocked` (not while settling an operating point), with `edge`
    /// the input slot that just changed and its previous value.
    fn evaluate(&mut self, part: PartId, edge: Option<(usize, Logic)>) -> [Logic; 2] {
        let p = &self.parts[part.0];
        // An unused input reads low: an unused PRE or CLR never acts.
        let input = |slot: usize| match p.spec.inputs.get(slot) {
            Some(Some(_)) => p.seen[slot].as_input(),
            _ => Logic::Zero,
        };
        let q = match p.spec.function {
            Function::Gate(gate) => {
                let used: Vec<Logic> = p
                    .spec
                    .inputs
                    .iter()
                    .enumerate()
                    .filter(|(_, net)| net.is_some())
                    .map(|(slot, _)| p.seen[slot])
                    .collect();
                gate.eval(&used)
            }
            Function::Schmitt => input(0),
            Function::DFlop => {
                let state = p.state;
                let clocked = if edge == Some((CLK, Logic::Zero)) && input(CLK) == Logic::One {
                    input(D)
                } else {
                    state
                };
                either_way(input(PRE), input(CLR), |pre, clr| match (pre, clr) {
                    // Both: it holds, as LTspice's.
                    (true, true) => state,
                    (true, false) => Logic::One,
                    (false, true) => Logic::Zero,
                    (false, false) => clocked,
                })
            }
            Function::SrFlop => {
                let state = p.state;
                either_way(input(S), input(R), |s, r| match (s, r) {
                    (_, true) => Logic::Zero,
                    (true, false) => Logic::One,
                    (false, false) => state,
                })
            }
            Function::Tristate => {
                // Q and /Q float together while the enable is low.
                let q = match input(ENABLE) {
                    Logic::One => input(DATA),
                    Logic::Zero => Logic::Z,
                    _ => Logic::X,
                };
                let q_bar = if q == Logic::Z { Logic::Z } else { !q };
                return [q, q_bar];
            }
            Function::Table(table) => {
                let inputs: Vec<Logic> = (0..table.inputs()).map(input).collect();
                table_output(&table, &inputs)
            }
        };
        self.parts[part.0].state = q;
        [q, !q]
    }

    /// The net of output `output` of `part`.
    fn output_net(&self, part: PartId, output: usize) -> Option<NetId> {
        let spec = &self.parts[part.0].spec;
        if output == Q { spec.q } else { spec.q_bar }
    }

    /// Finds the operating point: every part evaluated with no delay until nothing
    /// changes. Flip-flops keep their state, since no clock edge happens at DC.
    ///
    /// It can be called again after [`set`](Self::set) gives new values, as at the next
    /// point of a DC sweep: it starts from the last state, drops whatever was scheduled,
    /// and every net is again constant from time 0.
    pub fn settle(&mut self) -> Result<(), DigitalError> {
        self.settle_with(false)
    }

    /// Settles at the next point of a DC sweep, reached from the last point settled as
    /// if the sweep moved slowly: as [`settle`](Self::settle) does, and a D flip-flop
    /// whose clock read low then and reads high now is clocked, with D as it reads at
    /// the new point. What that changes can clock other flip-flops at the same point,
    /// as in a ripple counter.
    pub fn settle_sweep_point(&mut self) -> Result<(), DigitalError> {
        self.settle_with(true)
    }

    fn settle_with(&mut self, edges: bool) -> Result<(), DigitalError> {
        self.drop_scheduled();
        let mut clocks: Vec<Logic> = (0..self.parts.len())
            .map(|k| self.clock(PartId(k)))
            .collect();
        // Flip-flops drive their state; then every net takes the value of what drives
        // it, and every input reads it, before any part is evaluated.
        for part in &mut self.parts {
            if matches!(part.spec.function, Function::DFlop | Function::SrFlop) {
                part.outputs = [part.state, !part.state];
            }
        }
        self.resolve_all();

        let mut run = SettleRun {
            work: (0..self.parts.len()).map(PartId).collect(),
            queued: vec![true; self.parts.len()],
            left: EVALUATIONS_PER_PART * self.parts.len() + 1000,
            recent: VecDeque::new(),
        };
        loop {
            while let Some(part) = run.work.pop_front() {
                run.queued[part.0] = false;
                if run.left == 0 {
                    return Err(DigitalError::NoOperatingPoint {
                        parts: self.names_of(run.recent.iter().copied()),
                    });
                }
                run.left -= 1;
                let wanted = self.evaluate(part, None);
                self.settle_outputs(part, wanted, &mut run);
            }
            if !edges {
                break;
            }
            // The clocks that rose since the last point, or in this one so far.
            let mut clocked = false;
            for (k, before) in clocks.iter_mut().enumerate() {
                let now = self.clock(PartId(k));
                if *before == Logic::Zero && now == Logic::One {
                    let wanted = self.evaluate(PartId(k), Some((CLK, Logic::Zero)));
                    self.settle_outputs(PartId(k), wanted, &mut run);
                    clocked = true;
                }
                *before = now;
            }
            if !clocked {
                break;
            }
        }
        self.constant_histories();
        Ok(())
    }

    /// Starts from everything switched on at once, instead of from an operating point,
    /// as a transient with `uic` does: after [`reset`](Self::reset), every output is
    /// low, each input reads its net, and every part schedules what disagrees with its
    /// inputs `td` later. A ring of inverters, which has no operating point, starts
    /// this way.
    pub fn start(&mut self) {
        self.drop_scheduled();
        self.resolve_all();
        self.constant_histories();
        for k in 0..self.parts.len() {
            self.inputs_changed(PartId(k), 0.0, None);
        }
    }

    /// Drops every change scheduled or pending.
    fn drop_scheduled(&mut self) {
        self.queue.clear();
        self.corners.clear();
        self.jumped = false;
        for part in &mut self.parts {
            if part.pending.iter().any(Option::is_some) {
                part.pending = [None; 2];
                part.versions[0] += 1;
                part.versions[1] += 1;
            }
        }
    }

    /// Every net takes the value of what drives it, and every input reads it.
    fn resolve_all(&mut self) {
        for k in 0..self.nets.len() {
            let net = NetId(k);
            self.nets[k].value = self.resolved(net);
        }
        for k in 0..self.parts.len() {
            self.refresh_inputs(PartId(k));
        }
    }

    /// Every net is constant at its value from time 0, the engine's time.
    fn constant_histories(&mut self) {
        for k in 0..self.nets.len() {
            let net = NetId(k);
            let value = self.nets[k].value;
            let level = self.level_of(net, value);
            self.nets[k].history = vec![Transition {
                start: 0.0,
                from: level,
                to: level,
                duration: 0.0,
                tau: 0.0,
                value,
            }];
            self.nets[k].version += 1;
        }
        self.time = 0.0;
        self.settled = true;
    }

    /// What the clock of `part` reads, if it is a D flip-flop with a clock; Z otherwise,
    /// which is never an edge.
    fn clock(&self, part: PartId) -> Logic {
        let p = &self.parts[part.0];
        match (p.spec.function, p.spec.inputs.get(CLK)) {
            (Function::DFlop, Some(Some(_))) => p.seen[CLK],
            _ => Logic::Z,
        }
    }

    /// While settling, `part`'s outputs become `wanted` at once, and the parts whose
    /// inputs that changes are queued.
    fn settle_outputs(&mut self, part: PartId, wanted: [Logic; 2], run: &mut SettleRun) {
        for output in [Q, Q_BAR] {
            if wanted[output] == self.parts[part.0].outputs[output] {
                continue;
            }
            self.parts[part.0].outputs[output] = wanted[output];
            run.recent.push_back(part);
            if run.recent.len() > 4 * self.parts.len() {
                run.recent.pop_front();
            }
            let Some(net) = self.output_net(part, output) else {
                continue;
            };
            let value = self.resolved(net);
            if value == self.nets[net.0].value {
                continue;
            }
            self.nets[net.0].value = value;
            let loads = self.nets[net.0].loads.clone();
            for (load, _) in loads {
                if self.refresh_inputs(load) && !run.queued[load.0] {
                    run.queued[load.0] = true;
                    run.work.push_back(load);
                }
            }
        }
    }

    /// Updates what `part`'s inputs read from the final levels of their nets, as at an
    /// operating point. Returns whether one changed.
    fn refresh_inputs(&mut self, part: PartId) -> bool {
        let mut changed = false;
        for slot in 0..self.parts[part.0].spec.inputs.len() {
            let Some(net) = self.parts[part.0].spec.inputs[slot] else {
                continue;
            };
            let value = self.nets[net.0].value;
            let read = if value.is_known() && !self.nets[net.0].drivers.is_empty() {
                let level = self.level_of(net, value);
                let previous = self.parts[part.0].seen[slot];
                self.parts[part.0].spec.reads(level, previous)
            } else {
                value
            };
            if read != self.parts[part.0].seen[slot] {
                self.parts[part.0].seen[slot] = read;
                changed = true;
            }
        }
        changed
    }

    /// The names of `parts`, without repeats, in the order they were added.
    fn names_of(&self, parts: impl Iterator<Item = PartId>) -> Vec<String> {
        let mut ids: Vec<usize> = parts.map(|p| p.0).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter()
            .map(|k| self.parts[k].spec.name.clone())
            .collect()
    }

    /// Processes every change scheduled up to `until`, which becomes the engine's time.
    pub fn advance(&mut self, until: f64) -> Result<(), DigitalError> {
        let budget = EVALUATIONS_PER_PART * self.parts.len() + 1000;
        let mut at_once = 0;
        let mut instant = f64::NEG_INFINITY;
        let mut recent: VecDeque<PartId> = VecDeque::new();
        while let Some(&event) = self.queue.peek() {
            if event.time > until {
                break;
            }
            self.queue.pop();
            if self.is_stale(&event.kind) {
                continue;
            }
            if event.time == instant {
                at_once += 1;
                if at_once > budget {
                    return Err(DigitalError::ZeroDelayLoop {
                        parts: self.names_of(recent.iter().copied()),
                        time: instant,
                    });
                }
            } else {
                instant = event.time;
                at_once = 0;
                recent.clear();
            }
            self.time = event.time;
            if let Some(part) = self.process(event) {
                recent.push_back(part);
                if recent.len() > 4 * self.parts.len() {
                    recent.pop_front();
                }
            }
        }
        self.time = self.time.max(until);
        Ok(())
    }

    /// Handles one event. Returns the part whose output changed, if one did.
    fn process(&mut self, event: Event) -> Option<PartId> {
        let time = event.time;
        match event.kind {
            Kind::External { net, value } => {
                self.nets[net.0].external = Some(value);
                self.net_changed(net, time, None);
                None
            }
            Kind::Output {
                part,
                output,
                value,
                ..
            } => {
                let p = &mut self.parts[part.0];
                p.outputs[output] = value;
                p.pending[output] = None;
                if let Some(net) = self.output_net(part, output) {
                    self.net_changed(net, time, Some(part));
                }
                Some(part)
            }
            Kind::Input {
                part, slot, value, ..
            } => {
                let previous = self.parts[part.0].seen[slot];
                if previous != value {
                    self.parts[part.0].seen[slot] = value;
                    self.inputs_changed(part, time, Some((slot, previous)));
                }
                None
            }
        }
    }

    /// `net`'s drivers changed at `time`: if its value did, a transition starts, and each
    /// load is told when it reads the new value. `driver` is the part that changed, whose
    /// ramp the transition takes.
    fn net_changed(&mut self, net: NetId, time: f64, driver: Option<PartId>) {
        let value = self.resolved(net);
        if value == self.nets[net.0].value {
            return;
        }
        let from = self.level(net, time);
        let to = self.level_of(net, value);
        let (duration, tau) = match driver.map(|d| &self.parts[d.0].spec) {
            Some(part) if value.is_known() && part.tau > 0.0 => (0.0, part.tau),
            Some(part) if value.is_known() => {
                let span = part.vhigh - part.vlow;
                let ramp = if to > from { part.trise } else { part.tfall };
                (ramp * (to - from).abs() / span, 0.0)
            }
            _ => (0.0, 0.0),
        };
        if duration > 0.0 {
            self.corners.push(Corner(time + duration));
        }
        let transition = Transition {
            start: time,
            from,
            to,
            duration,
            tau,
            value,
        };
        let n = &mut self.nets[net.0];
        n.value = value;
        n.version += 1;
        n.history.push(transition);
        let version = n.version;
        let external = n.drivers.is_empty();
        self.jumped |= !external && duration == 0.0 && tau == 0.0;
        let loads = n.loads.clone();
        let gradual = duration > 0.0 || tau > 0.0;
        for (part, slot) in loads {
            let crossing = if external || !value.is_known() || !gradual {
                let read = if external || !value.is_known() {
                    value
                } else {
                    self.parts[part.0]
                        .spec
                        .reads(to, self.parts[part.0].seen[slot])
                };
                Some((time, read))
            } else {
                // When the change reaches the load's threshold, if it does.
                let (rising, falling) = self.parts[part.0].spec.threshold_levels();
                let threshold = if to > from { rising } else { falling };
                let read = if to > from { Logic::One } else { Logic::Zero };
                transition.reaches(threshold).map(|at| (at, read))
            };
            if let Some((at, read)) = crossing {
                self.schedule(
                    at,
                    Kind::Input {
                        part,
                        slot,
                        value: read,
                        net,
                        version,
                    },
                );
            }
        }
    }

    /// `part`'s inputs changed at `time`: its outputs are scheduled `td` later, and a
    /// change still pending that is no longer wanted is cancelled.
    fn inputs_changed(&mut self, part: PartId, time: f64, edge: Option<(usize, Logic)>) {
        let wanted = self.evaluate(part, edge);
        let timing = self.parts[part.0].spec.timing();
        for output in [Q, Q_BAR] {
            if self.output_net(part, output).is_none() {
                continue;
            }
            let p = &mut self.parts[part.0];
            let future = p.pending[output].unwrap_or(p.outputs[output]);
            if wanted[output] == future {
                continue;
            }
            p.versions[output] += 1;
            if wanted[output] == p.outputs[output] {
                // Back to what it drives already: the pending change is cancelled.
                p.pending[output] = None;
                continue;
            }
            p.pending[output] = Some(wanted[output]);
            let version = p.versions[output];
            // A tri-state output turns off after its disable delay, and on after its
            // enable delay.
            let delay = if wanted[output] == Logic::Z {
                timing.tdis
            } else if p.outputs[output] == Logic::Z {
                timing.ten
            } else {
                timing.td
            };
            self.schedule(
                time + delay,
                Kind::Output {
                    part,
                    output,
                    value: wanted[output],
                    version,
                },
            );
        }
    }
}
