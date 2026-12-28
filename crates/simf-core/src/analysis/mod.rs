use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use crate::events::FormulaScratch;
use crate::matrix::{MnaSystem, PatternBuilder};
use crate::solver::{LinearSolver, SolverError};
use crate::{
    AnalysisKind, Circuit, Dataset, DriverOutput, Event, Integration, Iteration, LoadContext, Mode,
    NodeId, RunControl, Segment, Settling, SetupContext, Signal, SignalKind, SimError, SimOptions,
    Slot, Solution, Statistics, Subsystem, topology,
};

mod ac;
mod newton;
mod parts;
mod small_signal;
mod trails;
mod transient;

pub use ac::{AcScale, AcSweep, FrequencySweep};
pub use newton::DcStrategy;
pub use small_signal::{Noise, Output, TransferFunction};
pub use transient::{NetworkEvent, Progress, ScreenEvent, Transient, TransientRun};

/// Largest number of points a single DC sweep may have.
const MAX_SWEEP_POINTS: usize = 10_000_000;
/// A DC solution is solved again at most this many times while rules change the
/// states (see [`Simulator::settle`]).
const MAX_SETTLING_ROUNDS: usize = 10;
/// See [`Simulator::rounding_floor`].
const ROUNDING_MARGIN: f64 = 16.0;

/// A linear DC sweep of one independent source (`.dc SRC start stop step`).
#[derive(Debug, Clone, PartialEq)]
pub struct DcSweep {
    /// Name of the voltage or current source to sweep.
    pub source: String,
    /// First value.
    pub start: f64,
    /// Last value (included when the range is a whole number of steps).
    pub stop: f64,
    /// Increment; its sign must lead from `start` towards `stop`.
    pub step: f64,
}

impl DcSweep {
    /// The swept values. Each is computed as `start + k·step` so rounding errors do not
    /// accumulate.
    pub fn values(&self) -> Result<Vec<f64>, SimError> {
        if !(self.start.is_finite() && self.stop.is_finite() && self.step.is_finite()) {
            return Err(SimError::InvalidSweep(
                "start, stop and step must be finite numbers".into(),
            ));
        }
        if self.step == 0.0 {
            return Err(SimError::InvalidSweep("step must not be zero".into()));
        }
        let steps = (self.stop - self.start) / self.step;
        // Allow a little rounding slack so that e.g. 0 to 1 in steps of 0.1 includes 1.
        const SLACK: f64 = 1e-9;
        if steps < -SLACK {
            return Err(SimError::InvalidSweep(format!(
                "a step of {} never gets from {} to {}",
                self.step, self.start, self.stop
            )));
        }
        let count = (steps + SLACK).floor() + 1.0;
        if count > MAX_SWEEP_POINTS as f64 {
            return Err(SimError::InvalidSweep(format!(
                "the sweep would have {count} points; the limit is {MAX_SWEEP_POINTS}"
            )));
        }
        Ok((0..count as usize)
            .map(|k| self.start + k as f64 * self.step)
            .collect())
    }
}

#[derive(Debug, Clone)]
struct Unknown {
    name: String,
    kind: SignalKind,
}

/// What one solve is about: the mode, the time, the integration formula of a transient
/// step, node voltages forced by `.ic` or `.nodeset`, and the state of the convergence
/// aids.
#[derive(Debug, Clone, Copy)]
struct Point<'a> {
    mode: Mode,
    time: f64,
    integration: Option<&'a Integration>,
    /// `(row, volts)`: the node's equation is replaced by `V(node) = volts`.
    forced: &'a [(usize, f64)],
    /// Multiplier for independent sources (and forced voltages): below 1 during source
    /// stepping.
    source_scale: f64,
    /// Conductance from every node to ground during gmin stepping, in siemens.
    diag_gmin: f64,
    /// The unknowns of the pseudo-transient's last time point: `diag_gmin` then goes from
    /// each node to its voltage there instead of to ground, as the companion model of a
    /// capacitor with Backward Euler does.
    held: Option<&'a [f64]>,
    /// Independent sources have their DC values whatever the mode.
    dc_sources: bool,
}

impl Point<'_> {
    const DC: Point<'static> = Point {
        mode: Mode::Dc,
        time: 0.0,
        integration: None,
        forced: &[],
        source_scale: 1.0,
        diag_gmin: 0.0,
        held: None,
        dc_sources: false,
    };
}

/// A circuit prepared for simulation: topology checked, unknowns numbered and matrix
/// entries reserved. Runs any number of analyses.
#[derive(Debug)]
pub struct Simulator {
    circuit: Circuit,
    options: SimOptions,
    unknowns: Vec<Unknown>,
    /// Rows of the circuit's named nodes: the first unknowns, and the only voltages
    /// reported.
    named_nodes: usize,
    current_names: Vec<String>,
    /// How many currents each device reports.
    current_counts: Vec<usize>,
    system: MnaSystem,
    solver: Box<dyn LinearSolver>,
    nonlinear: bool,
    /// The circuit's independent parts, if it has several.
    // (Taken out and put back many times at each stop.)
    parts: Option<Box<parts::Parts>>,
    /// The devices that can have corners.
    timed: Vec<usize>,
    /// The diagonal entry of every node row.
    diagonal: Vec<Slot>,
    /// For every node row, the indices of its matrix entries.
    row_entries: Vec<Vec<usize>>,
    /// Nodes that only capacitors connect: they have no DC solution.
    no_dc_path: Vec<String>,
    /// The conductance `.options rshunt` puts from every node to ground.
    shunt: Option<f64>,
    /// Node voltages from `.nodeset`: held during the first DC solution, then released.
    nodesets: Vec<(usize, f64)>,
    /// How the last DC solution from scratch was found.
    last_dc_strategy: Option<DcStrategy>,
    /// The matrix values of the last successful factorization.
    factored: Option<Vec<f64>>,
    /// A singular matrix that ended a Newton attempt of the current DC solution.
    singular_failure: Option<SimError>,
    /// Work space of iterative refinement, kept to avoid allocating at every solve.
    refinement: Refinement,
    /// A DC solution showed the circuit's matrix to be badly scaled, so every solve is
    /// refined (see `Simulator::check_scaling`).
    badly_scaled: bool,
    /// How many solutions of the solver fallen back to were checked for it.
    fallbacks_checked: u32,
    /// The values of the state variables now, in the order of [`Circuit::states`].
    states: Vec<f64>,
    /// The rules that fired in the last analysis.
    events: Vec<Event>,
    /// While a transient runs in pieces, the events logged and not yet handed to the
    /// run, in the order they were logged; `None` otherwise.
    fresh_events: Option<Vec<Event>>,
    /// While such a run goes on, what the parts did on their networks and the run has
    /// not taken yet.
    fresh_network: Vec<NetworkEvent>,
    /// And what their screens showed.
    fresh_screens: Vec<ScreenEvent>,
    /// The number of the analysis now running, or last run: each starts by raising it,
    /// so that a [`TransientRun`](crate::TransientRun) can tell that another analysis
    /// has started since it began.
    analysis: u64,
    /// The subsystems' warnings, over every analysis, each once.
    warnings: Vec<String>,
    /// For evaluating the rules' formulas.
    formulas: FormulaScratch,
    /// For every subsystem of the circuit, the device index of each of its outputs,
    /// and the output's index in that device.
    drivers: Vec<Vec<(usize, usize)>>,
    /// For every subsystem, what each of its watches reads now.
    watch_values: Vec<Vec<bool>>,
    /// How the DC solutions now being settled were reached: from scratch, except at the
    /// later points of a DC sweep.
    settling: Settling,
    /// How many signals the subsystems report, after the node voltages.
    subsystem_signals: usize,
    /// Which signals the analyses record, by their place among all of them; `None`: all
    /// (see [`Simulator::record_where`]).
    keep: Option<Vec<bool>>,
    /// Work space for the subsystems' output changes.
    changes: Vec<(usize, Segment)>,
    /// Work space for the voltages a subsystem samples.
    sampled: Vec<f64>,
    stats: Statistics,
    /// The run's control, if a caller watches it.
    control: Option<Arc<RunControl>>,
}

/// What the changes of subsystems' outputs did to their drivers, from least to most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Driven {
    /// No output changed.
    Nothing,
    /// An output changed continuously, as when a ramp starts.
    Changed,
    /// An output jumped: its level or its conductance changed at once.
    Jumped,
}

/// A watched voltage that crossed a threshold during a step: the subsystem, the
/// watch, what it reads now, and when it crossed.
#[derive(Debug, Clone, Copy)]
struct WatchCrossing {
    subsystem: usize,
    watch: usize,
    value: bool,
    time: f64,
}

/// Work space of [`Simulator::refine`]: the correction, and the residual's per-row
/// rounding errors and magnitudes.
#[derive(Debug, Default)]
struct Refinement {
    correction: Vec<f64>,
    scratch: Vec<f64>,
}

impl Simulator {
    /// Prepares `circuit` with default options.
    pub fn new(circuit: Circuit) -> Result<Self, SimError> {
        Self::with_options(circuit, SimOptions::default())
    }

    /// Prepares `circuit` with the given options.
    pub fn with_options(mut circuit: Circuit, options: SimOptions) -> Result<Self, SimError> {
        if let Some(ohms) = options.rshunt
            && !(ohms.is_finite() && ohms > 0.0)
        {
            return Err(SimError::InvalidOption {
                name: "rshunt".into(),
                reason: format!("the resistance must be positive, got {ohms}"),
            });
        }
        let no_dc_path = topology::check(&circuit, options.rshunt.is_some())?
            .into_iter()
            .map(|node| circuit.node_name(node).to_string())
            .collect();
        let shunt = options.rshunt.map(|ohms| 1.0 / ohms);

        let named_nodes = circuit.node_count() - 1;
        let mut unknowns: Vec<Unknown> = (1..circuit.node_count())
            .map(|i| Unknown {
                name: format!("V({})", circuit.node_name(NodeId::from_index(i))),
                kind: SignalKind::Voltage,
            })
            .collect();

        // Internal nodes come right after the named ones, so their ids continue the
        // circuit's numbering.
        let mut node_ranges = Vec::with_capacity(circuit.devices().len());
        let mut next_node = circuit.node_count();
        for device in circuit.devices() {
            let count = device.internal_node_count();
            for k in 0..count {
                unknowns.push(Unknown {
                    name: format!("V({}#{k})", device.name()),
                    kind: SignalKind::Voltage,
                });
            }
            node_ranges.push(next_node..next_node + count);
            next_node += count;
        }
        let node_unknowns = unknowns.len();

        // Branch currents come after the node voltages.
        let mut branch_lookup = HashMap::new();
        let mut branch_ranges = Vec::with_capacity(circuit.devices().len());
        for device in circuit.devices() {
            let start = unknowns.len();
            let count = device.branch_count();
            if count > 0 {
                branch_lookup.insert(device.name().to_ascii_lowercase(), start);
            }
            for k in 0..count {
                let name = if count == 1 {
                    format!("I({})", device.name())
                } else {
                    format!("I({})#{k}", device.name())
                };
                unknowns.push(Unknown {
                    name,
                    kind: SignalKind::Current,
                });
            }
            branch_ranges.push(start..start + count);
        }

        let state_lookup: HashMap<String, usize> = circuit
            .states()
            .iter()
            .enumerate()
            .map(|(i, (name, _))| (name.to_ascii_lowercase(), i))
            .collect();
        let branch = |device: &str| branch_lookup.get(&device.to_ascii_lowercase()).copied();
        let state = |name: &str| state_lookup.get(&name.to_ascii_lowercase()).copied();
        for rule in circuit.rules_mut() {
            rule.resolve(branch, state)?;
        }
        let states = circuit.states().iter().map(|&(_, value)| value).collect();

        let mut pattern = PatternBuilder::default();
        let mut uses = Vec::with_capacity(circuit.devices().len());
        for ((device, own_branches), own_nodes) in circuit
            .devices_mut()
            .iter_mut()
            .zip(branch_ranges.iter().cloned())
            .zip(node_ranges)
        {
            let mut ctx = SetupContext {
                own_branches,
                own_nodes,
                branch_lookup: &branch_lookup,
                state_lookup: &state_lookup,
                pattern: &mut pattern,
            };
            device.setup(&mut ctx)?;
            uses.push(pattern.take_use());
        }
        // Every node row gets a diagonal entry, for `rshunt`, gmin stepping and forcing
        // node voltages with `.ic` and `.nodeset`.
        let diagonal: Vec<Slot> = (0..node_unknowns)
            .map(|row| pattern.slot(Some(row), Some(row)))
            .collect();

        let system = MnaSystem::new(unknowns.len(), pattern.into_entries());
        let mut row_entries = vec![Vec::new(); node_unknowns];
        for (index, &(row, _)) in system.pattern.iter().enumerate() {
            if row < node_unknowns {
                row_entries[row].push(index);
            }
        }
        let mut solver = options.solver.create_newton();
        solver
            .analyze(system.size, &system.pattern)
            .map_err(|e| SimError::Solver(e.to_string()))?;

        let nonlinear = circuit.devices().iter().any(|d| d.is_nonlinear());
        let names: Vec<Vec<String>> = circuit
            .devices()
            .iter()
            .map(|d| d.current_names())
            .collect();
        let current_counts = names.iter().map(Vec::len).collect();
        let current_names = names.into_iter().flatten().collect();
        let (drivers, watch_values) = resolve_subsystems(&mut circuit)?;
        let parts = if options.parts {
            let layout = parts::Layout {
                uses: &uses,
                branches: &branch_ranges,
                pattern: &system.pattern,
                diagonal: &diagonal,
                unknowns: system.size,
                drivers: &drivers,
            };
            parts::Parts::new(&mut circuit, &layout, options.solver)
                .map_err(|e| SimError::Solver(e.to_string()))?
                .map(Box::new)
        } else {
            None
        };
        let timed = (0..circuit.devices().len())
            .filter(|&k| {
                let device = &mut circuit.devices_mut()[k];
                device.as_source_mut().is_some()
                    || device.as_driver_mut().is_some()
                    || device.steady_until(0.0) != f64::INFINITY
            })
            .collect();
        let stats = Statistics {
            unknowns: system.size,
            matrix_entries: system.pattern.len(),
            parts: parts.as_deref().map_or(0, parts::Parts::count),
            ..Statistics::default()
        };
        let subsystem_signals = circuit.subsystems().iter().map(|s| s.signals().len()).sum();

        Ok(Self {
            circuit,
            options,
            unknowns,
            named_nodes,
            current_names,
            current_counts,
            system,
            solver,
            nonlinear,
            parts,
            timed,
            diagonal,
            row_entries,
            no_dc_path,
            shunt,
            nodesets: Vec::new(),
            last_dc_strategy: None,
            factored: None,
            singular_failure: None,
            refinement: Refinement::default(),
            badly_scaled: false,
            fallbacks_checked: 0,
            states,
            events: Vec::new(),
            fresh_events: None,
            fresh_network: Vec::new(),
            fresh_screens: Vec::new(),
            analysis: 0,
            warnings: Vec::new(),
            formulas: FormulaScratch::default(),
            drivers,
            sampled: Vec::new(),
            watch_values,
            settling: Settling::FromScratch,
            subsystem_signals,
            keep: None,
            changes: Vec::new(),
            stats,
            control: None,
        })
    }

    /// Lets `control` watch and stop the analyses this simulator runs from now on (see
    /// [`RunControl`]); `None` removes it. Results do not depend on it.
    pub fn set_control(&mut self, control: Option<Arc<RunControl>>) {
        self.control = control;
    }

    /// The error that ends an analysis once its control was stopped.
    fn check_stop(&self) -> Result<(), SimError> {
        match &self.control {
            Some(control) if control.is_stopped() => Err(SimError::Stopped),
            _ => Ok(()),
        }
    }

    /// Tells the control, if any, how far the analysis is (0 to 1).
    fn report(&self, fraction: f64) {
        if let Some(control) = &self.control {
            control.set_fraction(fraction);
        }
    }

    /// The names of the signals an analysis can record, in the order of its results: the
    /// node voltages, the subsystems' signals, the devices' currents.
    pub fn signal_names(&self) -> Vec<String> {
        self.unknowns[..self.named_nodes]
            .iter()
            .map(|u| u.name.clone())
            .chain(self.subsystem_signal_names())
            .chain(self.current_names.iter().cloned())
            .collect()
    }

    /// Makes the operating points, sweeps, transients and AC analyses run from now on
    /// record only the signals whose name `keep` accepts, which saves memory. The axis is
    /// always recorded. It changes nothing else: the recorded values are the same.
    pub fn record_where(&mut self, keep: impl Fn(&str) -> bool) {
        self.keep = Some(self.signal_names().iter().map(|name| keep(name)).collect());
    }

    /// Those of `signals`, one for each signal there is, that are recorded.
    fn recorded(&self, signals: impl Iterator<Item = Signal>) -> Vec<Signal> {
        self.recorded_values(signals).collect()
    }

    /// Those of `values`, one for each signal there is, whose signal is recorded.
    fn recorded_values<T>(&self, values: impl Iterator<Item = T>) -> impl Iterator<Item = T> {
        let keep = self.keep.as_deref();
        values
            .enumerate()
            .filter(move |(k, _)| keep.is_none_or(|keep| keep[*k]))
            .map(|(_, value)| value)
    }

    /// The work done so far, over every analysis this simulator ran.
    pub fn stats(&self) -> &Statistics {
        &self.stats
    }

    /// The simulated circuit.
    pub fn circuit(&self) -> &Circuit {
        &self.circuit
    }

    /// The rules that fired in the last analysis, in order. A DC solution lists those
    /// that changed the states while it settled (at time 0); a transient also lists
    /// each crossing, at the time it was found. A run begun with
    /// [`Simulator::begin_transient`] gives its events with
    /// [`TransientRun::take_events`](crate::TransientRun::take_events) instead, and
    /// leaves this list empty.
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// The warnings the circuit's subsystems gave, over every analysis this simulator
    /// ran, in the order they came, each once (see [`Subsystem::take_warnings`]).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Adds `warning` to [`Simulator::warnings`], unless it is there already.
    pub fn warn(&mut self, warning: String) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    /// The state variables' values now: after an analysis, those at its last point.
    pub fn states(&self) -> &[f64] {
        &self.states
    }

    /// Every analysis starts with the states at their initial values, and with each
    /// subsystem reset and settled with all its watches reading low, which sets its
    /// drivers for the first solution.
    fn start_analysis(&mut self) -> Result<(), SimError> {
        self.reset_analysis();
        for k in 0..self.watch_values.len() {
            let subsystem = &mut self.circuit.subsystems_mut()[k];
            subsystem.settle(&self.watch_values[k], Settling::FromScratch)?;
            self.apply_changes(k);
        }
        Ok(())
    }

    /// The states at their initial values, no events, and each subsystem reset, with
    /// its watches reading low.
    fn reset_analysis(&mut self) {
        self.report(0.0);
        for (value, &(_, initial)) in self.states.iter_mut().zip(self.circuit.states()) {
            *value = initial;
        }
        self.events.clear();
        self.fresh_events = None;
        self.fresh_network.clear();
        self.fresh_screens.clear();
        self.analysis += 1;
        for device in self.circuit.devices_mut() {
            if let Some(source) = device.as_source_mut() {
                source.restore_waveform();
            }
        }
        self.settling = Settling::FromScratch;
        for k in 0..self.watch_values.len() {
            self.watch_values[k].fill(false);
            self.circuit.subsystems_mut()[k].reset();
        }
    }

    /// A transient with `uic`, or a start from power-on, starts each subsystem, with no
    /// operating point, from what its watches read at the initial conditions `x`.
    fn start_subsystems(&mut self, x: &[f64]) -> Result<(), SimError> {
        let solution = Solution::new(x);
        for k in 0..self.watch_values.len() {
            let subsystem = &mut self.circuit.subsystems_mut()[k];
            sample(subsystem.as_mut(), solution, &mut self.sampled);
            for (watch, value) in subsystem.watches().iter().zip(&mut self.watch_values[k]) {
                *value = watch.reads(solution, false);
            }
            subsystem.start(&self.watch_values[k])?;
            self.apply_changes(k);
        }
        Ok(())
    }

    /// Gives the drivers of subsystem `k` the changes of its outputs. Returns what
    /// that did to them.
    fn apply_changes(&mut self, k: usize) -> Driven {
        let mut changes = std::mem::take(&mut self.changes);
        changes.clear();
        self.circuit.subsystems_mut()[k].take_changes(&mut changes);
        let devices = self.circuit.devices_mut();
        let mut driven = Driven::Nothing;
        for &(output, segment) in &changes {
            let (device, pin) = self.drivers[k][output];
            if let Some(parts) = &mut self.parts {
                parts.wake_output(k, output);
            }
            if let Some(driver) = devices[device].as_driver_mut() {
                let jumped = driver.push(pin, segment);
                driven = driven.max(if jumped {
                    Driven::Jumped
                } else {
                    Driven::Changed
                });
            }
        }
        self.changes = changes;
        driven
    }

    /// Settles the subsystems at the DC solution `x`: each one whose watches read
    /// something new settles with it. Returns the names of the parts whose drivers
    /// changed, with the subsystem's name: if there are any, the circuit must be solved
    /// again.
    fn update_subsystems(&mut self, x: &[f64]) -> Result<Option<(String, Vec<String>)>, SimError> {
        let solution = Solution::new(x);
        let mut changing: Option<(String, Vec<String>)> = None;
        for k in 0..self.watch_values.len() {
            let subsystem = &mut self.circuit.subsystems_mut()[k];
            // Drivers that changed with the supplies need settling again too.
            let resampled = sample(subsystem.as_mut(), solution, &mut self.sampled);
            let mut new = false;
            for (watch, value) in subsystem.watches().iter().zip(&mut self.watch_values[k]) {
                let reads = watch.reads(solution, *value);
                new |= reads != *value;
                *value = reads;
            }
            if !new && resampled.is_empty() {
                continue;
            }
            let mut parts = subsystem.settle(&self.watch_values[k], self.settling)?;
            for part in resampled {
                if !parts.contains(&part) {
                    parts.push(part);
                }
            }
            let name = subsystem.name().to_string();
            self.apply_changes(k);
            if !parts.is_empty() {
                changing
                    .get_or_insert_with(|| (name, Vec::new()))
                    .1
                    .extend(parts);
            }
        }
        Ok(changing)
    }

    /// How many voltages the subsystems watch.
    fn watch_count(&self) -> usize {
        self.watch_values.iter().map(Vec::len).sum()
    }

    /// The rules whose trigger and guards hold at `x`, at `time`.
    fn holding_rules(&mut self, x: &[f64], time: f64) -> Vec<usize> {
        let (states, scratch) = (&self.states, &mut self.formulas);
        self.circuit
            .rules()
            .iter()
            .enumerate()
            .filter(|(_, rule)| {
                rule.trigger().holds(x, time, states, scratch)
                    && rule.guards_hold(x, time, states, scratch)
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Applies the assignments of the rules `fired`, in order, so that a later rule
    /// wins. Every formula is evaluated with the states before any of them changes.
    /// Returns whether a state changed.
    fn apply_rules(&mut self, fired: &[usize], x: &[f64], time: f64) -> Result<bool, SimError> {
        let mut updates = Vec::new();
        let rules = self.circuit.rules();
        for &i in fired {
            let start = updates.len();
            rules[i].assignments(x, time, &self.states, &mut self.formulas, &mut updates);
            if let Some(&(state, value)) = updates[start..].iter().find(|(_, v)| !v.is_finite()) {
                return Err(SimError::InvalidRule {
                    name: rules[i].name().to_string(),
                    reason: format!("it sets `{}` to {value}", self.circuit.states()[state].0),
                });
            }
        }
        let before = self.states.clone();
        for (state, value) in updates {
            self.states[state] = value;
        }
        let changed = self.states != before;
        if changed {
            self.wake_parts();
        }
        Ok(changed)
    }

    /// Something changed that any part of the circuit may depend on.
    fn wake_parts(&mut self) {
        if let Some(parts) = &mut self.parts {
            parts.wake_all();
        }
    }

    /// Logs the rules `fired` as events at `time`.
    fn log_events(&mut self, fired: &[usize], time: f64) {
        for &i in fired {
            let event = Event {
                time,
                sweep: None,
                what: self.circuit.rules()[i].name().to_string(),
            };
            self.log_event(event, false);
        }
        self.stats.events += fired.len() as u64;
    }

    /// Logs `event`: while a run begun with [`Simulator::begin_transient`] goes on,
    /// into the events it has not given yet (and nowhere else, so that a long run's
    /// memory stays the caller's to bound); otherwise into the analysis's list, at its
    /// end, or with `in_time_order` after every event of its time or before (a part
    /// may report an event dated before others already listed).
    fn log_event(&mut self, event: Event, in_time_order: bool) {
        if let Some(fresh) = self.fresh_events.as_mut() {
            fresh.push(event);
        } else if in_time_order {
            let at = self.events.partition_point(|e| e.time <= event.time);
            self.events.insert(at, event);
        } else {
            self.events.push(event);
        }
    }

    /// Settles the states at the DC solution `x`: applies the rules whose triggers hold
    /// (and whose guards do), solves again from `x` if that changed a state, and repeats
    /// until nothing changes. A trigger that holds at a DC solution is one that a
    /// transient would have seen become true on the way there.
    ///
    /// Rules that are still changing the states after [`MAX_SETTLING_ROUNDS`] solutions
    /// are a cycle, such as a rule that flips a state whenever a voltage is high, or an
    /// astable circuit that has no operating point; they are an error that names them
    /// (from which a transient starts from power-on instead: see
    /// [`SimError::no_operating_point`]).
    ///
    /// Subsystems settle in the same rounds: each one whose watches read something new
    /// settles with it, and if that changes a driver, the circuit is solved again. A
    /// chain of parts that each read the last one through an analog node takes one
    /// round per part, so the rounds allowed grow with the number of watches.
    fn settle(&mut self, x: &mut [f64], point: &Point<'_>, analysis: &str) -> Result<(), SimError> {
        if self.circuit.rules().is_empty() && self.watch_values.is_empty() {
            return Ok(());
        }
        let rounds = MAX_SETTLING_ROUNDS + 4 * self.watch_count();
        for round in 0..=rounds {
            let fired = self.holding_rules(x, point.time);
            let rules_changed = self.apply_rules(&fired, x, point.time)?;
            if rules_changed {
                self.log_events(&fired, point.time);
            }
            let changing = self.update_subsystems(x)?;
            if !rules_changed && changing.is_none() {
                return Ok(());
            }
            if round == rounds {
                return Err(match changing {
                    Some((subsystem, parts)) if !rules_changed => {
                        SimError::SubsystemCycle { subsystem, parts }
                    }
                    _ => {
                        let rules = self.circuit.rules();
                        SimError::EventCycle {
                            rules: fired.iter().map(|&i| rules[i].name().to_string()).collect(),
                            time: (point.time > 0.0).then_some(point.time),
                        }
                    }
                });
            }
            self.solve_dc_from(x, point, analysis)?;
        }
        Ok(())
    }

    /// The numerical options in use.
    pub fn options(&self) -> &SimOptions {
        &self.options
    }

    /// How the last DC solution from scratch (an operating point, the first point of a
    /// sweep, the start of a transient) was found: `None` before the first one.
    pub fn last_dc_strategy(&self) -> Option<DcStrategy> {
        self.last_dc_strategy
    }

    /// Sets `.nodeset` voltages: initial guesses for the DC solutions that start from
    /// scratch (`.op`, the first point of `.dc`, the initial point of `.tran`). The nodes
    /// are held at these voltages for a first solution, then released, as in SPICE3.
    pub fn set_nodesets(&mut self, nodesets: &[(String, f64)]) -> Result<(), SimError> {
        self.nodesets = self.forced_rows(nodesets)?;
        Ok(())
    }

    /// Rows of the named nodes, with their voltages.
    fn forced_rows(&self, voltages: &[(String, f64)]) -> Result<Vec<(usize, f64)>, SimError> {
        voltages
            .iter()
            .map(|(name, volts)| {
                if !volts.is_finite() {
                    return Err(SimError::InvalidParameter {
                        device: format!("V({name})"),
                        reason: format!("the voltage must be a finite number, got {volts}"),
                    });
                }
                self.circuit
                    .find_node(name)
                    .and_then(|node| node.row())
                    .map(|row| (row, *volts))
                    .ok_or_else(|| SimError::UnknownNode(name.clone()))
            })
            .collect()
    }

    /// Fails if some nodes only capacitors connect, since they have no DC solution.
    fn require_dc_path(&self) -> Result<(), SimError> {
        if self.no_dc_path.is_empty() {
            Ok(())
        } else {
            Err(SimError::NoDcPath {
                nodes: self.no_dc_path.clone(),
            })
        }
    }

    /// A failed analysis, with the cause a device reports if there is one: when Newton
    /// cannot converge, a device whose last linearization was unusable is the likely
    /// reason.
    pub(crate) fn explain(&self, error: SimError) -> SimError {
        if !matches!(
            error,
            SimError::NoConvergence { .. } | SimError::TimestepTooSmall { .. }
        ) {
            return error;
        }
        let failure = self
            .circuit
            .devices()
            .iter()
            .find_map(|d| d.failure().map(|reason| (d.name().to_string(), reason)));
        match failure {
            Some((device, reason)) => SimError::DeviceFailure {
                device,
                reason: format!("{reason}, so the {error}"),
            },
            None => error,
        }
    }

    /// The end of every analysis: its results get the events it logged, and an error
    /// is explained.
    pub(crate) fn finish(&self, result: Result<Dataset, SimError>) -> Result<Dataset, SimError> {
        match result {
            Ok(mut dataset) => {
                dataset.events = self.events.clone();
                Ok(dataset)
            }
            Err(e) => Err(self.explain(e)),
        }
    }

    /// Computes the DC operating point (`.op`).
    pub fn op(&mut self) -> Result<Dataset, SimError> {
        let result = self.run_op();
        self.finish(result)
    }

    fn run_op(&mut self) -> Result<Dataset, SimError> {
        self.require_dc_path()?;
        self.start_analysis()?;
        let mut x = vec![0.0; self.system.size];
        self.solve_dc(&mut x, &Point::DC, "DC operating point")?;
        self.settle(&mut x, &Point::DC, "DC operating point")?;
        let mut dataset = self.empty_dataset(AnalysisKind::OperatingPoint, None);
        self.record(&x, &Point::DC, &mut dataset);
        Ok(dataset)
    }

    /// Runs a DC sweep (`.dc`). The source gets its original value back afterwards, even
    /// if the sweep fails.
    pub fn dc_sweep(&mut self, sweep: &DcSweep) -> Result<Dataset, SimError> {
        let result = self.run_dc_sweep(sweep);
        self.finish(result)
    }

    fn run_dc_sweep(&mut self, sweep: &DcSweep) -> Result<Dataset, SimError> {
        self.require_dc_path()?;
        let index = self
            .circuit
            .device_index(&sweep.source)
            .ok_or_else(|| SimError::UnknownDevice(sweep.source.clone()))?;
        let values = sweep.values()?;
        let count = values.len();

        let device = &mut self.circuit.devices_mut()[index];
        let name = device.name().to_string();
        let source = device
            .as_source_mut()
            .ok_or_else(|| SimError::NotSweepable(name.clone()))?;
        let original = source.dc_value();
        let axis = Signal::new(name, source.quantity());

        let mut dataset = self.empty_dataset(AnalysisKind::DcSweep, Some(axis));
        let mut x = vec![0.0; self.system.size];
        let mut outcome = Ok(());
        // The states carry over from one point to the next, so hysteresis shows.
        self.start_analysis()?;
        for (i, value) in values.into_iter().enumerate() {
            self.set_source_value(index, value);
            let logged = self.events.len();
            // The first point starts from scratch, the others from the previous one.
            if i > 0 {
                self.settling = Settling::FromLastPoint;
            }
            let solved = if i == 0 {
                self.solve_dc(&mut x, &Point::DC, "DC sweep")
            } else {
                self.solve_dc_from(&mut x, &Point::DC, "DC sweep")
            }
            .and_then(|()| self.settle(&mut x, &Point::DC, "DC sweep"));
            for event in &mut self.events[logged..] {
                event.sweep = Some(value);
            }
            if let Err(e) = solved {
                outcome = Err(e);
                break;
            }
            if let Some(axis) = dataset.axis.as_mut() {
                axis.values.push(value);
            }
            self.record(&x, &Point::DC, &mut dataset);
            self.report((i + 1) as f64 / count as f64);
        }
        self.set_source_value(index, original);
        self.settling = Settling::FromScratch;
        outcome.map(|()| dataset)
    }

    fn set_source_value(&mut self, index: usize, value: f64) {
        if let Some(source) = self.circuit.devices_mut()[index].as_source_mut() {
            source.set_dc_value(value);
        }
    }

    /// Factors the matrix, unless it is identical to the one factored last time (a
    /// linear circuit at a constant time step, or a linear DC sweep).
    fn factor(&mut self) -> Result<(), SimError> {
        if self.factored.as_deref() == Some(self.system.values.as_slice()) {
            self.stats.reused_factorizations += 1;
            return Ok(());
        }
        let mut factored_values = self.factored.take().unwrap_or_default();
        let started = Instant::now();
        let before = self.solver.fallbacks();
        let factored = self.solver.factor(&self.system.values);
        self.stats.factor_time += started.elapsed();
        self.stats.fallbacks += self.solver.fallbacks() - before;
        self.stats.factorizations += 1;
        factored.map_err(|e| self.solver_error(e))?;
        factored_values.clone_from(&self.system.values);
        self.factored = Some(factored_values);
        Ok(())
    }

    /// Solves with the last factorization, replacing `rhs` by the solution.
    fn solve(&mut self, rhs: &mut [f64]) -> Result<(), SolverError> {
        let started = Instant::now();
        let before = self.solver.fallbacks();
        let solved = self.solver.solve(rhs);
        self.stats.solve_time += started.elapsed();
        self.stats.fallbacks += self.solver.fallbacks() - before;
        self.stats.solves += 1;
        solved
    }

    fn context<'a>(
        &'a self,
        x: &'a [f64],
        point: &Point<'a>,
        iteration: Iteration,
    ) -> LoadContext<'a> {
        load_context(&self.options, &self.states, x, point, iteration)
    }

    /// Builds the equations of `point` around the iterate `x`. Returns `true` if a
    /// nonlinear device limited its voltages.
    fn load(&mut self, x: &[f64], point: &Point<'_>, iteration: Iteration) -> bool {
        // Built from the fields, not `self.context`, so that the devices can be borrowed
        // mutably while it is alive.
        let ctx = load_context(&self.options, &self.states, x, point, iteration);
        let mut limited = false;
        let mut started = Instant::now();
        if self.nonlinear {
            for device in self.circuit.devices_mut() {
                limited |= device.linearize(&ctx);
            }
            let done = Instant::now();
            self.stats.linearize_time += done - started;
            started = done;
        }
        self.system.clear();
        let mut stamper = self.system.stamper();
        for device in self.circuit.devices() {
            device.load(&ctx, &mut stamper);
        }
        let shunt = self.shunt.unwrap_or(0.0) + point.diag_gmin;
        if shunt > 0.0 {
            for &slot in &self.diagonal {
                stamper.add(slot, shunt);
            }
        }
        if let Some(held) = point.held {
            for (rhs, volts) in self.system.rhs[..self.diagonal.len()].iter_mut().zip(held) {
                *rhs += point.diag_gmin * volts;
            }
        }
        for &(row, volts) in point.forced {
            for &entry in &self.row_entries[row] {
                self.system.values[entry] = 0.0;
            }
            if let Some(diagonal) = self.diagonal[row].index() {
                self.system.values[diagonal] = 1.0;
            }
            self.system.rhs[row] = volts * point.source_scale;
        }
        self.stats.load_time += started.elapsed();
        limited
    }

    /// SPICE convergence test: every unknown changed by less than
    /// `reltol·|value| + vntol` (voltages) or `+ abstol` (currents).
    ///
    /// A current is never asked to be more precise than the equations can make it (see
    /// [`Simulator::rounding_floor`]): when the plain test fails only for currents,
    /// they are tested again with that floor added to their tolerance.
    fn converged(&self, old: &[f64], new: &[f64]) -> bool {
        let o = &self.options;
        let tolerance = |a: f64, b: f64, kind: SignalKind| {
            let absolute = match kind {
                SignalKind::Current => o.abstol,
                _ => o.vntol,
            };
            o.reltol * a.abs().max(b.abs()) + absolute
        };
        let mut currents_failed = false;
        for ((&a, &b), unknown) in old.iter().zip(new).zip(&self.unknowns) {
            if (a - b).abs() > tolerance(a, b, unknown.kind) {
                if unknown.kind != SignalKind::Current {
                    return false;
                }
                currents_failed = true;
            }
        }
        if !currents_failed {
            return true;
        }
        let floor = self.rounding_floor(new);
        old.iter()
            .zip(new)
            .zip(&self.unknowns)
            .zip(&floor)
            .all(|(((&a, &b), unknown), &floor)| {
                (a - b).abs() <= tolerance(a, b, unknown.kind) + floor
            })
    }

    /// How precisely the current equations determine each unknown current: zero for
    /// voltages.
    ///
    /// A branch current enters the KCL equations of its nodes, and is computed from
    /// them. Its precision is therefore limited by the rounding of those sums: about
    /// `ε` times the sum of the magnitudes of their terms. Normally that is far below
    /// `abstol`. In a transient step of 1e-17 s, though, a 50 fF capacitance is a
    /// conductance of 1e4 S, a supply's KCL row sums terms of 5e4 A, and its current
    /// cannot be known to better than about 1e-11 A. Asking for `abstol` (1e-12 A)
    /// there makes Newton fail on rounding noise; measured changes between iterates
    /// were 0.3 to 5 times `ε` times the sum, so the floor is 16 times.
    fn rounding_floor(&self, x: &[f64]) -> Vec<f64> {
        let node_rows = self.row_entries.len();
        let mut row_sum: Vec<f64> = self.system.rhs[..node_rows]
            .iter()
            .map(|b| b.abs())
            .collect();
        for (&(row, col), &value) in self.system.pattern.iter().zip(&self.system.values) {
            if row < node_rows {
                row_sum[row] += (value * x[col]).abs();
            }
        }
        let mut floor = vec![0.0; x.len()];
        for &(row, col) in &self.system.pattern {
            if row < node_rows && self.unknowns[col].kind == SignalKind::Current {
                floor[col] = f64::max(floor[col], ROUNDING_MARGIN * f64::EPSILON * row_sum[row]);
            }
        }
        floor
    }

    fn solver_error(&self, error: SolverError) -> SimError {
        match error {
            SolverError::Singular { unknown } => SimError::Singular {
                unknown: self
                    .unknowns
                    .get(unknown)
                    .map_or_else(|| format!("unknown #{unknown}"), |u| u.name.clone()),
            },
            other => SimError::Solver(other.to_string()),
        }
    }

    fn empty_dataset(&self, analysis: AnalysisKind, axis: Option<Signal>) -> Dataset {
        let voltages = self.unknowns[..self.named_nodes]
            .iter()
            .map(|u| Signal::new(u.name.clone(), SignalKind::Voltage));
        let currents = self
            .current_names
            .iter()
            .map(|name| Signal::new(name.clone(), SignalKind::Current));
        Dataset {
            analysis,
            axis,
            signals: self.recorded(
                voltages
                    .chain(
                        self.subsystem_signal_names()
                            .map(|name| Signal::new(name, SignalKind::Voltage)),
                    )
                    .chain(currents),
            ),
            events: Vec::new(),
        }
    }

    /// The names of the signals the subsystems report, in order.
    fn subsystem_signal_names(&self) -> impl Iterator<Item = String> + '_ {
        self.circuit
            .subsystems()
            .iter()
            .flat_map(|s| s.signals().iter().cloned())
    }

    /// Appends one point: every node voltage, the subsystems' signals, then every device
    /// current, of those that are recorded.
    fn record(&self, x: &[f64], point: &Point<'_>, dataset: &mut Dataset) {
        let values = self.other_values(x, point);
        let all = x[..self.named_nodes].iter().chain(&values);
        for (signal, &value) in dataset.signals.iter_mut().zip(self.recorded_values(all)) {
            signal.values.push(value);
        }
    }

    /// The values of the recorded signals at the solution `x`.
    fn signal_values(&self, x: &[f64], point: &Point<'_>) -> Vec<f64> {
        let values = self.other_values(x, point);
        let all = x[..self.named_nodes].iter().chain(&values).copied();
        self.recorded_values(all).collect()
    }

    /// The values at `x` of the signals after the node voltages: the subsystems' and the
    /// currents.
    fn other_values(&self, x: &[f64], point: &Point<'_>) -> Vec<f64> {
        let expected = self.subsystem_signals + self.current_names.len();
        let mut values = Vec::with_capacity(expected);
        for subsystem in self.circuit.subsystems() {
            subsystem.record(point.time, Solution::new(x), &mut values);
        }
        let ctx = self.context(x, point, Iteration::Next);
        for device in self.circuit.devices() {
            device.currents(&ctx, &mut values);
        }
        debug_assert_eq!(
            values.len(),
            expected,
            "a device or a subsystem reported the wrong number of values"
        );
        values
    }
}

/// Gives `subsystem` the voltages of its supplies at `x` (see [`Subsystem::sample`]).
/// Returns the names of its parts whose drivers changed with them. `values` is work space.
pub(crate) fn sample(
    subsystem: &mut dyn Subsystem,
    x: Solution<'_>,
    values: &mut Vec<f64>,
) -> Vec<String> {
    if subsystem.supplies().is_empty() {
        return Vec::new();
    }
    values.clear();
    let supplies = subsystem.supplies().iter();
    values.extend(supplies.map(|&(p, n)| x.voltage(p) - x.voltage(n)));
    subsystem.sample(values)
}

/// For every subsystem of a circuit: the device and output index of each of its
/// outputs, and what each of its watches reads.
type SubsystemLinks = (Vec<Vec<(usize, usize)>>, Vec<Vec<bool>>);

/// Finds the drivers of every subsystem of `circuit` among its devices, and checks
/// that its watches read nodes of the circuit. Every watch reads low, before any
/// analysis.
fn resolve_subsystems(circuit: &mut Circuit) -> Result<SubsystemLinks, SimError> {
    let mut drivers = Vec::new();
    let mut watch_values = Vec::new();
    let nodes = circuit.node_count();
    for k in 0..circuit.subsystems().len() {
        let subsystem = &circuit.subsystems()[k];
        if let Some(watch) = subsystem
            .watches()
            .iter()
            .find(|w| w.p.index() >= nodes || w.n.index() >= nodes)
        {
            return Err(SimError::UnknownNode(format!(
                "#{}",
                watch.p.index().max(watch.n.index())
            )));
        }
        watch_values.push(vec![false; subsystem.watches().len()]);
        let outputs = subsystem.drivers().to_vec();
        let mut indices = Vec::with_capacity(outputs.len());
        for DriverOutput { device, output } in outputs {
            let index = circuit
                .device_index(&device)
                .ok_or_else(|| SimError::UnknownDevice(device.clone()))?;
            let reason = match circuit.devices_mut()[index].as_driver_mut() {
                None => "a part simulated by events drives it, but it is not a digital driver",
                Some(driver) if output >= driver.outputs() => {
                    "a part simulated by events drives an output it does not have"
                }
                Some(_) => {
                    indices.push((index, output));
                    continue;
                }
            };
            return Err(SimError::InvalidParameter {
                device,
                reason: reason.into(),
            });
        }
        drivers.push(indices);
    }
    Ok((drivers, watch_values))
}

/// The context in which devices are loaded at the iterate `x` of `point`.
fn load_context<'a>(
    options: &SimOptions,
    states: &'a [f64],
    x: &'a [f64],
    point: &Point<'a>,
    iteration: Iteration,
) -> LoadContext<'a> {
    LoadContext {
        x: Solution::new(x),
        iteration,
        source_scale: point.source_scale,
        gmin: options.gmin,
        reltol: options.reltol,
        abstol: options.abstol,
        mode: point.mode,
        dc_sources: point.dc_sources,
        time: point.time,
        integration: point.integration,
        states,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sweep(start: f64, stop: f64, step: f64) -> Result<Vec<f64>, SimError> {
        DcSweep {
            source: "V1".into(),
            start,
            stop,
            step,
        }
        .values()
    }

    #[test]
    fn sweep_values_include_both_ends() {
        assert_eq!(
            sweep(0.0, 5.0, 1.0).unwrap(),
            vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0]
        );
        assert_eq!(sweep(0.0, 1.0, 0.1).unwrap().len(), 11);
        assert_eq!(sweep(5.0, 0.0, -2.5).unwrap(), vec![5.0, 2.5, 0.0]);
        assert_eq!(sweep(1.0, 1.0, 1.0).unwrap(), vec![1.0]);
    }

    #[test]
    fn sweep_rejects_bad_ranges() {
        assert!(sweep(0.0, 5.0, 0.0).is_err());
        assert!(sweep(0.0, 5.0, -1.0).is_err());
        assert!(sweep(0.0, f64::NAN, 1.0).is_err());
        assert!(sweep(0.0, 1.0, 1e-12).is_err());
    }
}
