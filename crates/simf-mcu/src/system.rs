//! The subsystem of a microcontroller: its pins on drivers, its inputs on watches, and
//! the scheduler that runs its program ahead of the circuit's solver.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use simf_core::elements::{DigitalDriver, Resistor};
use simf_core::{
    AcSolution, Complex64, DriverOutput, NetworkInput, NetworkOutput, NodeId, Segment, Settling,
    SimError, Solution, Subsystem, Watch,
};

use crate::wiring::{Delay, ElectricalAt, Input, Probe, SupplyRange};
use crate::{Change, Drive, Electrical, Mcu, Ticks, Wiring};

/// The conductance of a pin that drives nothing: 1 TΩ, as the digital parts' floating
/// outputs, so that its node keeps a DC path.
pub const FLOATING: f64 = 1e-12;

/// A comparison ([`Input::Compare`]) changes only once the difference of its voltages
/// passes ±1 µV: two nodes at the same voltage (two floating pins, say) differ by the
/// solver's rounding, which would make an ideal comparison change at every step.
pub const COMPARE_BAND: f64 = 1e-6;

/// How much a sampled conductance must change, relatively, to count as a change: at a DC
/// solution the circuit is then solved again.
const RESAMPLE_TOLERANCE: f64 = 1e-9;

/// How far outside its range ([`SupplyRange`]) a supply is before it is warned of, in
/// volts: past the solver's rounding of a supply at the range's end.
const RANGE_SLACK: f64 = 1e-3;

/// A time within this fraction of a tick of it (relatively, past one tick) is that tick:
/// the rounding of the time points, which is about 1e-16 of the time.
const TICK_ROUNDING: f64 = 1e-12;

/// How far apart, in seconds, the processor's copies are at least (or as far as its snapshots
/// on the way are, if that is less). The solver's steps after an
/// edge are far shorter, and a copy costs about as much as running it for this long. A
/// snapshot in between is the copy before it and what was asked of the processor since.
const COPY_GAP: f64 = 4e-6;

/// A time for a message: `seconds` to 12 significant digits, so that a tick's time reads
/// as it is (2e-5, not 1.9999999999999998e-5) and a tick at 20 MHz over a minute still
/// shows.
fn readable(seconds: f64) -> f64 {
    format!("{seconds:.11e}").parse().unwrap_or(seconds)
}

/// How far the processor runs ahead of the circuit's solver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speculation {
    /// Never past the solver: each instruction runs once the solver has reached its
    /// start, so the solver steps at every instruction (and at the wake of a sleep that
    /// the inputs given foretell). Much slower; for checking the other mode.
    Off,
    /// Ahead to the end of the solver's next step, to the first change of a pin, or to
    /// `horizon` ticks past the solver's time, whichever is first, with a snapshot where
    /// it starts and every `snapshot` ticks; an input that changes at a tick it has passed
    /// sends it back to the last snapshot before that tick. While it waits (asleep, or held in
    /// reset), it goes to its wake or the step's end, with neither: the horizon then
    /// counts from where it waited.
    Ahead {
        /// The ticks between snapshots.
        snapshot: Ticks,
        /// The furthest it runs past the solver's time, in ticks.
        horizon: Ticks,
    },
}

impl Speculation {
    /// Snapshots every 2¹⁶ clock cycles of `cycle` ticks, at most 2²⁰ cycles ahead.
    pub fn default_for(cycle: Ticks) -> Self {
        Speculation::Ahead {
            snapshot: cycle << 16,
            horizon: cycle << 20,
        }
    }
}

/// What a microcontroller's scheduler did in the last analysis: the counts, and, when
/// recording, the changes it made and the inputs it was given.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Activity {
    /// Whether `changes` and `inputs` are recorded ([`McuSystem::recording`]).
    pub record: bool,
    /// The pins' changes of drive, as made, in time order.
    pub changes: Vec<Change>,
    /// The inputs' changes, as given: tick, input, level.
    pub inputs: Vec<(Ticks, usize, bool)>,
    /// Inputs that changed at or after the earliest tick the processor had not read,
    /// running ahead: no rollback.
    pub inputs_ahead: usize,
    /// Rollbacks to the oldest snapshot, the one at or before the solver's time.
    pub rollbacks_to_base: usize,
    /// Rollbacks to a later snapshot.
    pub rollbacks_to_snapshot: usize,
    /// Snapshots taken.
    pub snapshots: usize,
    /// Copies of the processor taken for them: snapshots less than 4 µs apart share one.
    pub copies: usize,
    /// The most copies held at once, and the most calls kept to repeat on them.
    pub most_copies: usize,
    pub most_calls: usize,
    /// Runs ahead that stopped at the horizon.
    pub horizon_stops: usize,
    /// Errors found ahead that a rollback cleared (running again may find them again).
    pub undone_errors: usize,
    /// Changes made after the solver had passed their time: it accepted a point after
    /// them, as when a crossing could not be located finely enough. None in the tests.
    pub late_changes: usize,
    /// Inputs given at a tick before the earliest that can still take them (without
    /// speculation, one the processor has read; running ahead, one before the solver's
    /// last time): read late, from there.
    pub late_inputs: usize,
    /// The most snapshots held at once.
    pub most_held: usize,
    /// The ticks of running that rollbacks threw away: from each restored snapshot to
    /// where the processor had run.
    pub replayed: Ticks,
    /// Samples given to the processor (again after a rollback that needs them again).
    pub samples: usize,
    /// Samples whose instant the solver had passed without a time point there: read off
    /// the straight line between the time points around it.
    pub late_samples: usize,
}

/// What a processor is given from outside, kept to give it again after a rollback.
#[derive(Debug, Clone)]
enum Given {
    /// An input's level.
    Level(usize, bool),
    /// Bytes sent to a port.
    Bytes(String, Vec<u8>),
    /// What the network outside did.
    Network(NetworkInput),
}

impl Given {
    fn give(&self, mcu: &mut impl Mcu, at: Ticks) {
        match self {
            Given::Level(input, high) => mcu.set_input(*input, *high, at),
            Given::Bytes(port, bytes) => mcu.send_bytes(port, bytes, at),
            Given::Network(input) => mcu.send_network(input, at),
        }
    }
}

/// A call to the processor, kept to repeat it on a copy taken before it.
#[derive(Debug)]
enum Call {
    Run(Ticks),
    Give(Ticks, Given),
    Sample(Ticks, Vec<f64>),
}

/// A state of the processor that a rollback can go back to: the last copy taken by then, once
/// the calls since are repeated on it. They are the same calls, cut at the same ticks, so the
/// state is the same whatever the processor's work depends on.
#[derive(Debug)]
struct Snapshot {
    /// How many of the kept calls came before it.
    calls: usize,
    /// Its [`Mcu::now`], [`Mcu::earliest_input`] and [`Mcu::sample_needed`].
    now: Ticks,
    earliest_input: Ticks,
    sample_needed: Option<Ticks>,
    /// How many events and network outputs the processor had found.
    found: [u64; 2],
}

/// What the processor tells of as it finds it (its events, or what it did on the network),
/// until the solver reaches each one's time. Each has a number: the order in which the
/// processor found it, counted from the start. A peripheral may find one after its time
/// (brought up to date late), so they are told apart by number, not time: a rollback
/// finds those numbered from its snapshot's count on again.
#[derive(Debug)]
struct Told<T> {
    /// Found and not given yet, in time order.
    pending: VecDeque<(u64, Ticks, T)>,
    /// The number of the next one.
    found: u64,
    /// The numbers of those given that a rollback may find again (from the first
    /// snapshot's count on).
    given: Vec<u64>,
}

impl<T> Told<T> {
    fn new() -> Self {
        Told {
            pending: VecDeque::new(),
            found: 0,
            given: Vec::new(),
        }
    }

    /// Takes what the processor just found: one given before a rollback is found again
    /// with its number.
    fn find(&mut self, found: impl Iterator<Item = (Ticks, T)>) {
        for (at, what) in found {
            let n = self.found;
            self.found += 1;
            if self.given.contains(&n) {
                continue;
            }
            let k = self.pending.partition_point(|&(_, t, _)| t <= at);
            self.pending.insert(k, (n, at, what));
        }
    }

    /// The next one due by `until`, given now.
    fn due(&mut self, until: Ticks) -> Option<(Ticks, T)> {
        self.pending.front().filter(|&&(_, at, _)| at <= until)?;
        let (n, at, what) = self.pending.pop_front()?;
        self.given.push(n);
        Some((at, what))
    }

    /// Back to a snapshot that had found `found` of them.
    fn roll_back(&mut self, found: u64) {
        self.pending.retain(|&(n, ..)| n < found);
        self.found = found;
    }

    /// No rollback finds those before `found` again.
    fn settle(&mut self, found: u64) {
        self.given.retain(|&n| n >= found);
    }
}

/// A domain and what its supply now sets.
struct DomainState {
    /// The index of its supply in the sampled voltages.
    supply: usize,
    electrical: ElectricalAt,
    now: Electrical,
    /// Its supply's voltage at the last sample.
    volts: f64,
    /// Its supply's range, if checked, and whether this run has warned of it.
    range: Option<SupplyRange>,
    warned: bool,
}

impl std::fmt::Debug for DomainState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DomainState")
            .field("supply", &self.supply)
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

/// A microcontroller in a circuit, as a [`Subsystem`]: its pins switch drivers supplied
/// by their domains, its inputs read watches, and a scheduler runs its program ahead of
/// the solver (see [`Speculation`]).
///
/// At a DC solution (`.op`, `.dc`, `.ac`, and a transient's operating point) it is held
/// in reset: it does not run, and its pins drive what they drive at reset. A transient
/// starts it at time 0 from what its inputs read there.
#[derive(Debug)]
pub struct McuSystem<M: Mcu> {
    name: String,
    /// The processor as it starts.
    pristine: M,
    /// The processor running.
    mcu: M,
    speculation: Speculation,
    tick: f64,
    /// [`COPY_GAP`] in ticks.
    copy_gap: Ticks,
    resolution: f64,
    ground: NodeId,
    watches: Vec<Watch>,
    /// The input each watch reads, and the domain whose thresholds it takes, if any.
    watch_inputs: Vec<(usize, Option<usize>)>,
    /// Each watch's delay, if any: what it reads changes that long after the crossing.
    watch_delays: Vec<Option<Delay>>,
    /// The index in the sampled voltages of each node of [`Wiring::analog`].
    analog: Vec<usize>,
    /// The analog nodes that are neither a pin's nor a supply's nor the ground: each
    /// gets a floating pin's 1 TΩ to the ground ([`McuSystem::leaks`]).
    leaky: Vec<NodeId>,
    /// The analog nodes' voltages at the last sample, until the solver's time is known.
    latest: Option<Vec<f64>>,
    /// The analog nodes' voltages at the solver's time points, oldest first: from the
    /// last one at or before what a snapshot may still need on.
    history: VecDeque<(f64, Vec<f64>)>,
    driver_outputs: Vec<DriverOutput>,
    /// Each pin's node and domain.
    pins: Vec<(NodeId, usize)>,
    /// Each domain's device and supply node.
    devices: Vec<(String, NodeId)>,
    domains: Vec<DomainState>,
    supplies: Vec<(NodeId, NodeId)>,
    changes: Vec<(usize, Segment)>,
    activity: Arc<Mutex<Activity>>,
    /// The snapshots, oldest first: the first is at or before the solver's time.
    snapshots: Vec<Snapshot>,
    /// Copies of the processor, oldest first, each with how many of `calls` came before it:
    /// the first is at or before the first snapshot.
    copies: Vec<(M, usize)>,
    /// What was asked of it since the first copy (not in lockstep: nothing goes back).
    calls: Vec<Call>,
    /// The most there were, as [`Activity::most_calls`].
    most_calls: usize,
    /// The changes found ahead and not made yet, in time order.
    pending: VecDeque<Change>,
    /// The solver's time, in ticks: the changes up to it are made.
    committed: Ticks,
    /// Where running ahead stopped at the horizon: the limit it reached.
    horizon_stop: Option<Ticks>,
    /// Whether an input was given inside the last instruction the processor ran, which reads
    /// it as it runs on (see [`McuSystem::read_by`]).
    unread: bool,
    /// Where the processor last waited (asleep, or held in reset): the horizon counts
    /// from there or from the solver's time, whichever is later.
    woke: Ticks,
    /// An error found ahead, at the tick of the instruction that failed.
    failed: Option<(Ticks, String)>,
    found: Vec<Change>,
    /// The warnings found ahead and not given yet, in time order; scratch space for
    /// them; and those given, for the simulation.
    pending_warnings: VecDeque<(Ticks, String)>,
    found_warnings: Vec<(Ticks, String)>,
    warnings: Vec<String>,
    /// The solver's time at the end of the last advance: the warnings up to it are
    /// given. None before the first.
    delivered: Option<Ticks>,
    /// The events, and scratch space for those just found.
    told_events: Told<String>,
    found_events: Vec<(Ticks, String)>,
    /// The events given, for the simulation: (time, the processor's name and words).
    events: Vec<(f64, String)>,
    /// What it did on the network outside: likewise.
    told_network: Told<NetworkOutput>,
    found_network: Vec<(Ticks, NetworkOutput)>,
    network: Vec<(f64, NetworkOutput)>,
}

impl<M: Mcu> McuSystem<M> {
    /// `mcu`, as it starts, wired into a circuit by `wiring`, running ahead as
    /// [`Speculation::default_for`] its clock.
    pub fn new(mcu: M, wiring: Wiring) -> Result<Self, SimError> {
        let invalid = |reason: String| SimError::InvalidParameter {
            device: wiring.name.clone(),
            reason,
        };
        if wiring.pins.len() != mcu.pins() {
            return Err(invalid(format!(
                "it has {} pins, but {} are wired",
                mcu.pins(),
                wiring.pins.len()
            )));
        }
        if wiring.inputs.len() != mcu.inputs() {
            return Err(invalid(format!(
                "it has {} inputs, but {} are wired",
                mcu.inputs(),
                wiring.inputs.len()
            )));
        }
        if let Some(&(_, d)) = wiring
            .pins
            .iter()
            .find(|&&(_, d)| d >= wiring.domains.len())
        {
            return Err(invalid(format!(
                "a pin is in domain {d}, which does not exist"
            )));
        }
        let tick = mcu.tick();
        if !(tick.is_finite() && tick > 0.0) || mcu.cycle() == 0 {
            return Err(invalid(format!(
                "its tick must be a positive time, got {tick} s, and its clock period at least one tick"
            )));
        }
        let mut supplies: Vec<(NodeId, NodeId)> = Vec::new();
        let domains: Vec<DomainState> = wiring
            .domains
            .iter()
            .map(|d| {
                let pair = (d.supply, wiring.ground);
                let supply = match supplies.iter().position(|&s| s == pair) {
                    Some(k) => k,
                    None => {
                        supplies.push(pair);
                        supplies.len() - 1
                    }
                };
                DomainState {
                    supply,
                    electrical: Arc::clone(&d.electrical),
                    now: (d.electrical)(0.0),
                    volts: 0.0,
                    range: d.range,
                    warned: false,
                }
            })
            .collect();
        // Each analog node has its own place, after the domains' supplies.
        let analog = wiring
            .analog
            .iter()
            .map(|&node| {
                supplies.push((node, wiring.ground));
                supplies.len() - 1
            })
            .collect();
        let mut leaky: Vec<NodeId> = Vec::new();
        for &node in &wiring.analog {
            let known = node == wiring.ground
                || wiring.pins.iter().any(|&(n, _)| n == node)
                || wiring.domains.iter().any(|d| d.supply == node)
                || leaky.contains(&node);
            if !known {
                leaky.push(node);
            }
        }
        let mut watches = Vec::new();
        let mut watch_inputs = Vec::new();
        let mut watch_delays = Vec::new();
        for (k, input) in wiring.inputs.iter().enumerate() {
            let Some(input) = input else { continue };
            let mut delay = None;
            let (watch, domain) = match *input {
                Input::Pin(pin) => {
                    let Some(&(node, domain)) = wiring.pins.get(pin) else {
                        return Err(invalid(format!(
                            "input {k} reads pin {pin}, which it does not have"
                        )));
                    };
                    // As at 0 V until the first sample, which every analysis takes
                    // before it reads a watch.
                    let now = domains[domain].now;
                    let watch = Watch {
                        p: node,
                        n: wiring.ground,
                        supply: Some(wiring.domains[domain].supply),
                        rising: now.rising,
                        falling: now.falling,
                    };
                    (watch, Some(domain))
                }
                Input::Level {
                    node,
                    rising,
                    falling,
                } => {
                    let watch = Watch {
                        p: node,
                        n: wiring.ground,
                        supply: None,
                        rising,
                        falling,
                    };
                    (watch, None)
                }
                Input::Compare {
                    plus,
                    minus,
                    delay: d,
                } => {
                    // V(p) - V(n) against a threshold: plus - minus against 0, with a
                    // fixed side moved into the threshold.
                    let ground = wiring.ground;
                    let (p, n, threshold) = match (plus, minus) {
                        (Probe::Node(a), Probe::Node(b)) => (a, b, 0.0),
                        (Probe::Node(a), Probe::Volts(v)) => (a, ground, v),
                        (Probe::Volts(v), Probe::Node(b)) => (ground, b, -v),
                        (Probe::Volts(_), Probe::Volts(_)) => {
                            return Err(invalid(format!(
                                "input {k} compares two fixed voltages: one side must be a node"
                            )));
                        }
                    };
                    if let Some(d) = d {
                        if d.domain >= wiring.domains.len() {
                            return Err(invalid(format!(
                                "input {k}'s delay follows domain {}, which does not exist",
                                d.domain
                            )));
                        }
                        let [(low, _), (high, _)] = d.points;
                        if low.partial_cmp(&high) != Some(std::cmp::Ordering::Less) {
                            return Err(invalid(format!(
                                "input {k}'s delay must give its points the lower voltage first"
                            )));
                        }
                    }
                    delay = d;
                    let watch = Watch {
                        p,
                        n,
                        supply: None,
                        rising: threshold + COMPARE_BAND,
                        falling: threshold - COMPARE_BAND,
                    };
                    (watch, None)
                }
            };
            watches.push(watch);
            watch_inputs.push((k, domain));
            watch_delays.push(delay);
        }
        let mut counts = vec![0; wiring.domains.len()];
        let driver_outputs = wiring
            .pins
            .iter()
            .map(|&(_, d)| {
                counts[d] += 1;
                DriverOutput {
                    device: wiring.domains[d].device.clone(),
                    output: counts[d] - 1,
                }
            })
            .collect();
        let resolution = tick * mcu.cycle() as f64 / 4.0;
        Ok(Self {
            name: wiring.name,
            speculation: Speculation::default_for(mcu.cycle()),
            mcu: mcu.clone(),
            pristine: mcu,
            tick,
            copy_gap: (COPY_GAP / tick).ceil() as Ticks,
            resolution,
            ground: wiring.ground,
            watches,
            watch_inputs,
            watch_delays,
            analog,
            leaky,
            latest: None,
            history: VecDeque::new(),
            driver_outputs,
            pins: wiring.pins.clone(),
            devices: wiring
                .domains
                .iter()
                .map(|d| (d.device.clone(), d.supply))
                .collect(),
            domains,
            supplies,
            changes: Vec::new(),
            activity: Arc::new(Mutex::new(Activity::default())),
            snapshots: Vec::new(),
            copies: Vec::new(),
            calls: Vec::new(),
            most_calls: 0,
            pending: VecDeque::new(),
            committed: 0,
            horizon_stop: None,
            unread: false,
            woke: 0,
            failed: None,
            found: Vec::new(),
            pending_warnings: VecDeque::new(),
            found_warnings: Vec::new(),
            warnings: Vec::new(),
            delivered: None,
            told_events: Told::new(),
            found_events: Vec::new(),
            events: Vec::new(),
            told_network: Told::new(),
            found_network: Vec::new(),
            network: Vec::new(),
        })
    }

    /// Runs ahead as `speculation` says instead.
    ///
    /// # Panics
    /// If its snapshots or its horizon are 0 ticks apart.
    pub fn with_speculation(mut self, speculation: Speculation) -> Self {
        if let Speculation::Ahead { snapshot, horizon } = speculation {
            assert!(
                snapshot > 0 && horizon > 0,
                "snapshots and the horizon must be at least a tick apart"
            );
        }
        self.speculation = speculation;
        self
    }

    /// Records the changes it makes and the inputs it is given in its
    /// [`activity`](Self::activity).
    pub fn recording(self) -> Self {
        self.activity.lock().unwrap().record = true;
        self
    }

    /// What its scheduler did in the last analysis, shared: it stays readable once the
    /// subsystem is in a circuit.
    pub fn activity(&self) -> Arc<Mutex<Activity>> {
        Arc::clone(&self.activity)
    }

    /// The driver devices of its pins, one per domain, to add to the circuit with it:
    /// CMOS stages supplied by their domain's supply, against its ground.
    pub fn devices(&self) -> Result<Vec<DigitalDriver>, SimError> {
        let mut devices: Vec<DigitalDriver> = self
            .devices
            .iter()
            .map(|(name, supply)| {
                DigitalDriver::new(name.clone(), self.ground).supplied_by(*supply)
            })
            .collect();
        for &(node, domain) in &self.pins {
            devices[domain].add_output(node, 0.0)?;
        }
        Ok(devices)
    }

    /// The resistors to add to the circuit with it: 1 TΩ from each analog node that is
    /// not a pin's or a supply's (an ADC's external reference, say) to its ground, as a
    /// floating pin has, so that a node only on it keeps a DC path.
    pub fn leaks(&self) -> Result<Vec<Resistor>, SimError> {
        self.leaky
            .iter()
            .enumerate()
            .map(|(k, &node)| {
                Resistor::new(
                    format!("{} analog {k}", self.name),
                    node,
                    self.ground,
                    1.0 / FLOATING,
                )
            })
            .collect()
    }

    /// The segment of a pin that drives `drive` from `start` on, with its domain's
    /// values now.
    fn segment(&self, pin: usize, drive: Drive, start: f64) -> Segment {
        let e = self.domains[self.pins[pin].1].now;
        let (level, conductance) = match drive {
            Drive::High => (1.0, 1.0 / e.rhigh),
            Drive::Low => (0.0, 1.0 / e.rlow),
            Drive::Input { pull_up: true } => (1.0, 1.0 / e.pull_up),
            Drive::Input { pull_up: false } => (0.0, FLOATING),
            Drive::Pad {
                out,
                strength,
                pull_up,
                pull_down,
                strong_pull_up,
            } => {
                // Each part on is a conductance to the supply (level 1) or to ground
                // (level 0): together one source, at their weighted level.
                let (rhigh, rlow) = e.strengths[usize::from(strength)];
                let strong =
                    strong_pull_up.map_or(f64::INFINITY, |k| e.strong_pull_ups[usize::from(k)]);
                let parts = [
                    (out == Some(true), 1.0, rhigh),
                    (out == Some(false), 0.0, rlow),
                    (pull_up, 1.0, e.pull_up),
                    (pull_down, 0.0, e.pull_down),
                    (strong_pull_up.is_some(), 1.0, strong),
                ];
                let (g, weighted) = parts
                    .iter()
                    .filter(|p| p.0)
                    .fold((0.0, 0.0), |(g, w), &(_, level, r)| {
                        (g + 1.0 / r, w + level / r)
                    });
                if g == 0.0 {
                    (0.0, FLOATING)
                } else {
                    (weighted / g, g)
                }
            }
        };
        Segment {
            start,
            from: level,
            to: level,
            duration: 0.0,
            tau: 0.0,
            conductance,
        }
    }

    /// Puts the processor back as it starts, with nothing run ahead.
    fn rewind(&mut self) {
        self.mcu = self.pristine.clone();
        self.snapshots.clear();
        self.copies.clear();
        self.calls.clear();
        self.most_calls = 0;
        self.pending.clear();
        self.committed = 0;
        self.horizon_stop = None;
        self.unread = false;
        self.woke = 0;
        self.failed = None;
        self.pending_warnings.clear();
        self.warnings.clear();
        for domain in &mut self.domains {
            domain.warned = false;
        }
        self.delivered = None;
        self.told_events = Told::new();
        self.events.clear();
        self.told_network = Told::new();
        self.network.clear();
        self.history.clear();
    }

    /// Puts the processor back as it starts, with each watched input reading what its
    /// watch reads (`inputs`), from before the start, and every pin's drive constant
    /// from time 0. The analog nodes' last sample is their voltages at time 0.
    fn restart(&mut self, inputs: &[bool]) {
        self.rewind();
        if let Some(values) = self.latest.take() {
            self.history.push_back((0.0, values));
        }
        for (&(input, _), &high) in self.watch_inputs.iter().zip(inputs) {
            self.mcu.set_initial_input(input, high);
        }
        self.keep_snapshot();
        for pin in 0..self.pins.len() {
            let segment = self.segment(pin, self.mcu.drive(pin), 0.0);
            self.changes.push((pin, segment));
        }
    }

    /// The time of `ticks`, in seconds.
    fn seconds(&self, ticks: Ticks) -> f64 {
        ticks as f64 * self.tick
    }

    /// The tick of `time`: the first at or after it (`up`), or the last at or before it.
    /// A time within rounding of a tick is that tick.
    fn ticks(&self, time: f64, up: bool) -> Ticks {
        let x = (time / self.tick).max(0.0);
        let nearest = x.round();
        if (x - nearest).abs() <= TICK_ROUNDING * x.max(1.0) {
            nearest as Ticks
        } else if up {
            x.ceil() as Ticks
        } else {
            x.floor() as Ticks
        }
    }

    /// Runs the processor from where it is up to `until` (the instructions that start
    /// before it), its next change, or an error, whichever comes first, with a snapshot
    /// every so many ticks; ahead of the solver (`ahead`), also no further than the
    /// horizon past the solver's time, and with a snapshot where it starts, so that a
    /// rollback replays about one step of the solver (and first repeats what came between
    /// the last copy and the snapshot, [`COPY_GAP`] at most in a processor that runs).
    ///
    /// While the processor waits (asleep, or held in reset: its next step is not now),
    /// running is cheap and so is running again: it goes to its known wake or to
    /// `until`, with no horizon and no snapshots on the way, and the horizon then counts
    /// from where it waited.
    fn run_ahead(&mut self, until: Ticks, ahead: bool) {
        let Speculation::Ahead { snapshot, horizon } = self.speculation else {
            return;
        };
        let mut limit = until;
        let mut first = true;
        while self.failed.is_none() && self.pending.is_empty() {
            let now = self.mcu.now();
            let wake = self.mcu.next_step();
            let waiting = wake != Some(now);
            limit = if ahead && !waiting {
                self.committed.max(self.woke).saturating_add(horizon)
            } else {
                until
            };
            let end = until.min(limit);
            if now >= end {
                break;
            }
            if first {
                first = false;
                if ahead && self.snapshots.last().is_none_or(|s| s.now < now) {
                    self.take_snapshot();
                }
            }
            if waiting {
                self.step(wake.map_or(end, |w| w.min(end)));
                if self.mcu.now() == now {
                    // A processor that does not move while it waits (outside the trait's
                    // contract): what it has run is what there is.
                    break;
                }
                self.woke = self.mcu.now();
                continue;
            }
            let last = self.snapshots.last().map_or(0, |s| s.now);
            if now >= last.saturating_add(snapshot) {
                self.take_snapshot();
            }
            let last = self.snapshots.last().map_or(0, |s| s.now);
            let stop = end.min(last.saturating_add(snapshot));
            self.step(stop);
            if self.mcu.now() == now && self.pending.is_empty() && self.failed.is_none() {
                // It waits for a sample the solver has not reached: it goes on once the
                // solver gives it.
                break;
            }
        }
        if ahead {
            let stopped = self.pending.is_empty()
                && self.failed.is_none()
                && self.mcu.now() >= limit
                && limit < until;
            if stopped && self.horizon_stop != Some(limit) {
                self.activity.lock().unwrap().horizon_stops += 1;
            }
            self.horizon_stop = stopped.then_some(limit);
        }
    }

    /// How far the processor has to run at least, whatever the solver's time: past the start of
    /// its next instruction if an input was given inside the last one. It reads the input only
    /// then, and what the input does may be dated inside the last instruction too: found after
    /// the solver has passed that tick, it would be taken for made already.
    fn read_by(&self) -> Ticks {
        if self.unread && self.speculation != Speculation::Off {
            self.mcu.now() + 1
        } else {
            0
        }
    }

    /// Keeps a snapshot of the processor as it is now, on the way.
    fn take_snapshot(&mut self) {
        let copied = self.keep_snapshot();
        let mut activity = self.activity.lock().unwrap();
        activity.snapshots += 1;
        activity.copies += usize::from(copied);
        activity.most_copies = activity.most_copies.max(self.copies.len());
        activity.most_held = activity.most_held.max(self.snapshots.len());
    }

    /// Keeps a snapshot of the processor as it is now, with a copy of it unless the last one
    /// is from shortly before ([`COPY_GAP`], or as many ticks as snapshots are apart).
    /// Returns whether it was copied.
    fn keep_snapshot(&mut self) -> bool {
        let now = self.mcu.now();
        self.snapshots.push(Snapshot {
            calls: self.calls.len(),
            now,
            earliest_input: self.mcu.earliest_input(),
            sample_needed: self.mcu.sample_needed(),
            found: [self.told_events.found, self.told_network.found],
        });
        let gap = match self.speculation {
            Speculation::Off => self.copy_gap,
            Speculation::Ahead { snapshot, .. } => self.copy_gap.min(snapshot),
        };
        let shared = self.copies.last();
        if shared.is_some_and(|(copy, _)| now < copy.now().saturating_add(gap)) {
            return false;
        }
        self.copies.push((self.mcu.clone(), self.calls.len()));
        true
    }

    /// Keeps `call`, just made to the processor, for the rollbacks.
    fn keep(&mut self, call: Call) {
        if let Speculation::Ahead { .. } = self.speculation {
            self.calls.push(call);
        }
    }

    /// Runs, without speculation, every instruction that starts at or before `until`:
    /// what they read is known. Stops after one that changes a pin, or an error.
    fn run_in_step(&mut self, until: Ticks) {
        while self.failed.is_none() && self.pending.is_empty() && self.mcu.now() <= until {
            let before = self.mcu.now();
            self.step(until + 1);
            if self.mcu.now() == before {
                break;
            }
        }
    }

    /// Runs the processor to `until` or its next change, keeping what it changes, or
    /// the error that stopped it.
    ///
    /// Running ahead, a change at or before the solver's time is made already: running
    /// again after a rollback to a snapshot before such a change would find it again,
    /// the same, as what it read before the input that sent it back is the same. It is
    /// dropped. (A guard: a look-ahead after a change takes a snapshot at or after it
    /// that can take any later input, so the transient never sends it back that far.)
    /// In lockstep nothing is run again: such a change is new, made by an input read
    /// at its own tick after the processor passed it (an asynchronous clock on a pin),
    /// and it is made late.
    fn step(&mut self, until: Ticks) {
        self.feed();
        self.unread = false;
        if let Err(e) = self.mcu.run(until) {
            self.failed = Some((self.mcu.now(), e.to_string()));
        }
        self.keep(Call::Run(until));
        self.mcu.take_changes(&mut self.found);
        let made = match self.speculation {
            Speculation::Off => None,
            Speculation::Ahead { .. } => Some(self.committed),
        };
        self.pending.extend(
            self.found
                .drain(..)
                .filter(|c| made.is_none_or(|m| c.ticks > m)),
        );
        // Warnings likewise: one up to the last advance was given, and found again after
        // a rollback to a snapshot before it.
        self.mcu.take_warnings(&mut self.found_warnings);
        let given = self.delivered;
        self.pending_warnings.extend(
            self.found_warnings
                .drain(..)
                .filter(|(at, _)| given.is_none_or(|g| *at > g)),
        );
        self.mcu.take_events(&mut self.found_events);
        self.told_events.find(self.found_events.drain(..));
        self.mcu.take_network(&mut self.found_network);
        self.told_network.find(self.found_network.drain(..));
    }

    /// Whether `time` is tick `ticks`, within rounding.
    fn is_tick(&self, time: f64, ticks: Ticks) -> bool {
        self.ticks(time, false) == ticks && self.ticks(time, true) == ticks
    }

    /// The tick of the solver's last time point the analog nodes were sampled at.
    fn sampled_to(&self) -> Option<Ticks> {
        self.history.back().map(|&(t, _)| self.ticks(t, false))
    }

    /// The sample the processor needs, if the solver has passed its instant: the time
    /// point's there, or (late) the straight line's between the two around it.
    fn feed(&mut self) {
        let Some(at) = self.mcu.sample_needed() else {
            return;
        };
        if self.sampled_to().is_none_or(|last| last < at) {
            return;
        }
        let k = self
            .history
            .partition_point(|&(t, _)| self.ticks(t, false) < at);
        let (t1, v1) = &self.history[k];
        let exact = self.is_tick(*t1, at);
        let volts = if exact || k == 0 {
            v1.clone()
        } else {
            let (t0, v0) = &self.history[k - 1];
            let x = (self.seconds(at) - t0) / (t1 - t0);
            v0.iter().zip(v1).map(|(a, b)| a + (b - a) * x).collect()
        };
        self.mcu.set_sample(at, &volts);
        self.keep(Call::Sample(at, volts));
        let mut activity = self.activity.lock().unwrap();
        activity.samples += 1;
        if !exact {
            activity.late_samples += 1;
        }
    }

    /// Makes the changes found up to `until`, the solver's time `time` in ticks: each
    /// pin's driver gets its new drive from its tick on. A change before `time` is late:
    /// the solver has passed it. Returns whether one was made.
    fn commit(&mut self, until: Ticks, time: f64) -> bool {
        let mut made = false;
        let passed = self.ticks(time, true);
        while let Some(&change) = self.pending.front()
            && change.ticks <= until
        {
            self.pending.pop_front();
            let segment = self.segment(change.pin, change.drive, self.seconds(change.ticks));
            self.changes.push((change.pin, segment));
            let mut activity = self.activity.lock().unwrap();
            if change.ticks < passed {
                activity.late_changes += 1;
            }
            if activity.record {
                activity.changes.push(change);
            }
            made = true;
        }
        while let Some((at, _)) = self.pending_warnings.front()
            && *at <= until
        {
            let (at, message) = self.pending_warnings.pop_front().unwrap();
            self.warnings.push(format!(
                "{}: at t = {:e} s, {message}",
                self.name,
                readable(self.seconds(at))
            ));
        }
        // An event found after the solver passed its time is given now, at its time.
        while let Some((at, words)) = self.told_events.due(until) {
            self.events
                .push((self.seconds(at), format!("{} {words}", self.name)));
        }
        while let Some((at, what)) = self.told_network.due(until) {
            self.network.push((self.seconds(at), what));
        }
        made
    }

    /// Warns of a supply outside its range at the time point `time`, once a run, unless
    /// the processor is held in reset (where it has run to, which may be ahead: a supply
    /// that leaves its range just before a reset already foreseen is not warned of).
    fn check_supplies(&mut self, time: f64) {
        if self.mcu.in_reset() {
            return;
        }
        for domain in &mut self.domains {
            let Some(range) = domain.range.filter(|_| !domain.warned) else {
                continue;
            };
            let volts = domain.volts;
            if (range.low - RANGE_SLACK..=range.high + RANGE_SLACK).contains(&volts) {
                continue;
            }
            domain.warned = true;
            // To the millivolt; a voltage just outside still reads as outside.
            let shown = (volts * 1e3).round() / 1e3;
            self.warnings.push(format!(
                "{}: at t = {:e} s, its supply is at {shown} V, outside the {} to {} V it \
                 works at ({}): SimF runs it on as inside them",
                self.name,
                readable(time),
                range.low,
                range.high,
                range.source
            ));
        }
    }

    /// The error found at or before `until`, as the simulation's.
    fn error_by(&self, until: Ticks) -> Result<(), SimError> {
        match &self.failed {
            Some((at, message)) if *at <= until => Err(SimError::Subsystem(format!(
                "{}: {message}, at t = {:e} s",
                self.name,
                readable(self.seconds(*at))
            ))),
            _ => Ok(()),
        }
    }

    /// Goes back to the last snapshot that may still take an input at tick `at`, and
    /// gives it the inputs given since it was taken.
    fn roll_back(&mut self, at: Ticks) {
        let k = self
            .snapshots
            .iter()
            .rposition(|s| s.earliest_input <= at)
            .unwrap_or(0);
        self.snapshots.truncate(k + 1);
        let snapshot = &self.snapshots[k];
        // The events it had not found when it was taken, it finds again.
        self.told_events.roll_back(snapshot.found[0]);
        self.told_network.roll_back(snapshot.found[1]);
        let replayed = self.mcu.now().saturating_sub(snapshot.now);
        // Where it waited, as far as the snapshot knows.
        self.woke = self.woke.min(snapshot.now);
        let after = self.calls.split_off(snapshot.calls);
        let c = self
            .copies
            .iter()
            .rposition(|&(_, calls)| calls <= snapshot.calls)
            .unwrap_or(0);
        self.copies.truncate(c + 1);
        let (copy, before) = &self.copies[c];
        self.mcu = copy.clone();
        for call in &self.calls[*before..] {
            match call {
                Call::Run(until) => {
                    // What it finds is found already. (An error stops running ahead: no
                    // snapshot comes after one.)
                    let _ = self.mcu.run(*until);
                    self.mcu.take_changes(&mut self.found);
                    self.mcu.take_warnings(&mut self.found_warnings);
                    self.mcu.take_events(&mut self.found_events);
                    self.mcu.take_network(&mut self.found_network);
                    self.found.clear();
                    self.found_warnings.clear();
                    self.found_events.clear();
                    self.found_network.clear();
                }
                Call::Give(tick, given) => given.give(&mut self.mcu, *tick),
                Call::Sample(tick, volts) => self.mcu.set_sample(*tick, volts),
            }
        }
        debug_assert_eq!(
            (
                self.mcu.now(),
                self.mcu.earliest_input(),
                self.mcu.sample_needed()
            ),
            (
                snapshot.now,
                snapshot.earliest_input,
                snapshot.sample_needed
            ),
            "{}: repeated, it ran otherwise",
            self.name
        );
        // From there it runs anew, with the inputs given since.
        for call in after {
            if let Call::Give(tick, given) = &call {
                given.give(&mut self.mcu, *tick);
                self.unread |= *tick < self.mcu.now();
                self.calls.push(call);
            }
        }
        // Every change and error found ahead came after the snapshot: they stop running
        // ahead, so no snapshot is taken past one. A warning does not: one found before
        // the snapshot stays, as the snapshot has warned of it and will not again.
        let resumed = self.mcu.now();
        self.pending.clear();
        self.pending_warnings.retain(|(at, _)| *at < resumed);
        self.horizon_stop = None;
        let mut activity = self.activity.lock().unwrap();
        activity.replayed += replayed;
        if self.failed.take().is_some() {
            activity.undone_errors += 1;
        }
        if k == 0 {
            activity.rollbacks_to_base += 1;
        } else {
            activity.rollbacks_to_snapshot += 1;
        }
    }

    /// Gives the processor `given` from the first tick at or after `time` that still can
    /// take it, going back to a snapshot if it has run past it: that tick.
    fn give(&mut self, given: Given, time: f64) -> Ticks {
        let mut at = self.ticks(time, true);
        // What the processor did at the solver's tick is given already: an answer to the
        // network at that same tick could come before it, and take its number.
        if let Given::Network(_) = given {
            at = at.max(self.committed + 1);
        }
        // A crossing comes after the solver's last time, where everything is made: one
        // before it (located less finely than the time resolution asks) is read late,
        // from the earliest tick that still can.
        let floor = match self.speculation {
            Speculation::Off => self.mcu.earliest_input(),
            Speculation::Ahead { .. } => self.committed,
        };
        if at < floor {
            self.activity.lock().unwrap().late_inputs += 1;
            at = floor;
        }
        if let Speculation::Ahead { .. } = self.speculation {
            if at < self.mcu.earliest_input() {
                self.roll_back(at);
            } else {
                self.activity.lock().unwrap().inputs_ahead += 1;
            }
        }
        given.give(&mut self.mcu, at);
        self.keep(Call::Give(at, given));
        self.unread |= at < self.mcu.now();
        at
    }

    /// Takes the supply voltages `values`: each domain's electrical values, and its
    /// watches' thresholds. Returns whether a pin's conductances changed.
    fn apply_samples(&mut self, values: &[f64]) -> bool {
        let mut changed = false;
        let mut moved = false;
        for domain in &mut self.domains {
            // Most supplies stay where they are from one time point to the next.
            if values[domain.supply] == domain.volts {
                continue;
            }
            moved = true;
            let now = (domain.electrical)(values[domain.supply]);
            let differs =
                |a: f64, b: f64| (a - b).abs() > RESAMPLE_TOLERANCE * a.abs().max(b.abs());
            changed |= differs(now.rhigh, domain.now.rhigh)
                || differs(now.rlow, domain.now.rlow)
                || differs(now.pull_up, domain.now.pull_up)
                || differs(now.pull_down, domain.now.pull_down)
                || now
                    .strong_pull_ups
                    .iter()
                    .zip(&domain.now.strong_pull_ups)
                    .any(|(&a, &b)| differs(a, b))
                || now
                    .strengths
                    .iter()
                    .zip(&domain.now.strengths)
                    .any(|(a, b)| differs(a.0, b.0) || differs(a.1, b.1));
            domain.now = now;
            domain.volts = values[domain.supply];
        }
        if !self.analog.is_empty() {
            self.latest = Some(self.analog.iter().map(|&k| values[k]).collect());
        }
        if !moved {
            return changed;
        }
        for (watch, &(_, domain)) in self.watches.iter_mut().zip(&self.watch_inputs) {
            if let Some(d) = domain {
                watch.rising = self.domains[d].now.rising;
                watch.falling = self.domains[d].now.falling;
            }
        }
        changed
    }
}

impl<M: Mcu> Subsystem for McuSystem<M> {
    fn name(&self) -> &str {
        &self.name
    }

    fn watches(&self) -> &[Watch] {
        &self.watches
    }

    fn drivers(&self) -> &[DriverOutput] {
        &self.driver_outputs
    }

    fn signals(&self) -> &[String] {
        &[]
    }

    fn reset(&mut self) {
        self.rewind();
        self.latest = None;
        self.changes.clear();
        let mut activity = self.activity.lock().unwrap();
        *activity = Activity {
            record: activity.record,
            ..Activity::default()
        };
        drop(activity);
        self.keep_snapshot();
    }

    fn settle(&mut self, inputs: &[bool], _settling: Settling) -> Result<Vec<String>, SimError> {
        // Held in reset: it does not run.
        // Its drives do not follow its inputs; a change of its pins' values with the
        // supply is what `sample` reports.
        self.restart(inputs);
        Ok(Vec::new())
    }

    fn start(&mut self, inputs: &[bool]) -> Result<(), SimError> {
        self.restart(inputs);
        Ok(())
    }

    fn input_changed(&mut self, watch: usize, value: bool, time: f64) {
        let input = self.watch_inputs[watch].0;
        // A comparator's output follows its inputs' crossing after its delay, at the
        // supply's voltage now.
        let delay = self.watch_delays[watch].map_or(0.0, |d| d.at(self.domains[d.domain].volts));
        let at = self.give(Given::Level(input, value), time + delay);
        let mut activity = self.activity.lock().unwrap();
        if activity.record {
            activity.inputs.push((at, input, value));
        }
    }

    fn takes_bytes(&self, port: &str) -> Result<(), String> {
        self.mcu.takes_bytes(port)
    }

    fn send_bytes(&mut self, port: &str, bytes: &[u8], time: f64) -> Result<(), String> {
        self.mcu.takes_bytes(port)?;
        self.give(Given::Bytes(port.to_string(), bytes.to_vec()), time);
        Ok(())
    }

    fn takes_network(&self) -> Result<(), String> {
        self.mcu.takes_network()
    }

    fn send_network(&mut self, input: NetworkInput, time: f64) -> Result<(), String> {
        self.mcu.takes_network()?;
        self.give(Given::Network(input), time);
        Ok(())
    }

    fn take_network(&mut self, out: &mut Vec<(f64, NetworkOutput)>) {
        out.append(&mut self.network);
    }

    fn look_ahead(&mut self, until: f64) -> Result<(), SimError> {
        match self.speculation {
            // Only what starts by the solver's time: at the start of a transient, the
            // instruction at tick 0, whose end is then the first time point.
            Speculation::Off => self.run_in_step(self.committed),
            Speculation::Ahead { .. } => {
                let until = self.ticks(until, true);
                self.run_ahead(until.max(self.read_by()), true);
            }
        }
        Ok(())
    }

    fn time_resolution(&self) -> Option<f64> {
        Some(self.resolution)
    }

    fn next_event(&mut self) -> Option<f64> {
        // An error found ahead is not one: it stands once the solver reaches its time.
        self.pending
            .front()
            .map(|change| self.seconds(change.ticks))
    }

    fn next_look(&mut self) -> Option<f64> {
        // With a change to make first, where it runs on from is not known yet.
        let stop = if self.pending.is_empty() {
            match self.speculation {
                Speculation::Off => self.mcu.next_step(),
                Speculation::Ahead { .. } => self.horizon_stop.map(|_| self.mcu.now()),
            }
        } else {
            None
        };
        // A sample the solver has not reached: a time point there, the sample's own.
        let sample = self
            .mcu
            .sample_needed()
            .filter(|&s| self.sampled_to().is_none_or(|last| s > last));
        // What it says to the other radios of the circuit leaves at its own time.
        let mut pending = self.told_network.pending.iter();
        let air = pending.find(|(_, _, what)| matches!(what, NetworkOutput::Air(_)));
        let all = [stop, sample, air.map(|&(_, at, _)| at)];
        let at = all.into_iter().flatten().min();
        at.map(|at| self.seconds(at))
    }

    fn next_corner(&mut self, _time: f64) -> Option<f64> {
        None
    }

    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        // The analog nodes' voltages sampled at this time point.
        if let Some(values) = self.latest.take() {
            self.history.push_back((time, values));
            // A processor waiting ahead for this instant has it now.
            self.feed();
        }
        let until = self.ticks(time, false);
        let mut made = self.commit(until, time);
        // Every instruction that starts by now runs (after a rollback it is behind: it
        // runs again, whatever the horizon, which only bounds how far it runs past the
        // solver).
        while self.failed.is_none()
            && self.pending.is_empty()
            && (self.mcu.now() <= until || self.read_by() > 0)
        {
            let before = self.mcu.now();
            match self.speculation {
                Speculation::Off => self.run_in_step(until),
                Speculation::Ahead { .. } => {
                    self.run_ahead((until + 1).max(self.read_by()), false);
                }
            }
            made |= self.commit(until, time);
            if self.mcu.now() == before && self.pending.is_empty() {
                break;
            }
        }
        self.error_by(until)?;
        self.check_supplies(time);
        self.committed = until;
        self.delivered = Some(until);
        if self.horizon_stop.is_some() && until >= self.mcu.now() {
            // The solver has reached where it stopped.
            self.horizon_stop = None;
        }
        if self.calls.len() > self.most_calls {
            self.most_calls = self.calls.len();
            self.activity.lock().unwrap().most_calls = self.most_calls;
        }
        // The snapshots the solver has passed are dropped, but the last of them.
        let k = self
            .snapshots
            .iter()
            .rposition(|s| s.now <= until)
            .unwrap_or(0);
        if k > 0 {
            self.snapshots.drain(..k);
            // No rollback finds the events before the first snapshot's again.
            let first = &self.snapshots[0];
            self.told_events.settle(first.found[0]);
            self.told_network.settle(first.found[1]);
            // Nor needs the copies before the one it shares, or the calls before that.
            let c = self
                .copies
                .iter()
                .rposition(|&(_, calls)| calls <= first.calls)
                .unwrap_or(0);
            if c > 0 {
                self.copies.drain(..c);
                let before = self.copies[0].1;
                self.calls.drain(..before);
                for snapshot in &mut self.snapshots {
                    snapshot.calls -= before;
                }
                for (_, calls) in &mut self.copies {
                    *calls -= before;
                }
            }
        }
        // The time points nothing can need: the processor needs samples from the instant
        // it waits for on, and running ahead a snapshot from its own time on, or from the
        // instant it still waits for (which may lie before it). In lockstep nothing goes
        // back to a snapshot.
        let snapshots = match self.speculation {
            Speculation::Off => &[][..],
            Speculation::Ahead { .. } => &self.snapshots[..],
        };
        let needed = snapshots
            .iter()
            .map(|s| s.sample_needed.map_or(s.now, |at| at.min(s.now)))
            .chain(self.mcu.sample_needed())
            .min()
            .map_or(until, |t| t.min(until));
        let keep = self
            .history
            .partition_point(|&(t, _)| self.ticks(t, true) <= needed);
        if keep > 1 {
            self.history.drain(..keep - 1);
        }
        Ok(made)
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

    fn record(&self, _time: f64, _x: Solution<'_>, _out: &mut Vec<f64>) {}

    fn record_ac(&self, _x: AcSolution<'_>, _out: &mut Vec<Complex64>) {}

    fn supplies(&self) -> &[(NodeId, NodeId)] {
        &self.supplies
    }

    /// An analog node counts at the instants of its conversions. (Its comparisons are watches.)
    fn is_momentary(&self, supply: usize) -> bool {
        self.analog.contains(&supply)
    }

    fn sample(&mut self, values: &[f64]) -> Vec<String> {
        if self.apply_samples(values) {
            vec![self.name.clone()]
        } else {
            Vec::new()
        }
    }
}
