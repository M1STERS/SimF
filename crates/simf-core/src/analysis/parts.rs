//! The independent parts of a circuit in a transient analysis.
//!
//! An ideal voltage source to ground fixes its node's voltage whatever the circuit draws
//! from it, so what one load of a supply does never reaches another. Such nodes cut the
//! circuit into **parts** that share no unknown: each has its own equations and its own
//! solver, and Newton's iterations go on only where they are needed. Solving them one by one
//! gives the solution of the whole circuit; no approximation is made. The sources' own
//! currents then follow from Kirchhoff's current law at the nodes they fix.
//!
//! A part whose voltages and currents no longer move is **at rest**: its solution stays the
//! same until something outside it changes, so it is not solved until then. This is decided
//! without giving up accuracy (see [`Simulator::comes_to_rest`]).
//!
//! All parts share the time points of the analysis, unless their waveforms can be kept and
//! used again: see [`waves`]. Whatever a part cannot solve the whole circuit does, as it does
//! every other analysis.

pub(super) mod waves;

use std::collections::BTreeSet;
use std::ops::Range;
use std::time::Instant;

use faer::Mat;
use faer::linalg::solvers::Solve;

use super::newton::{BADLY_SCALED, all_finite};
use super::trails::{Causes, Hint, Reached, Trails};
use super::{Point, Simulator, load_context};
use crate::matrix::{MnaSystem, Use};
use crate::solver::{LinearSolver, SolverError};
use crate::{
    Circuit, Integration, IntegrationMethod, Iteration, LoadContext, Mode, SignalKind, SimError,
    SimOptions, Slot, SolverKind, Stamper,
};

/// A part is tried for rest once nothing in it has moved at this many points in a row.
const QUIET_POINTS: u32 = 2;
/// After a trial that failed, the next one waits twice as many points, up to this many.
const LONGEST_WAIT: u32 = 64;
/// A current is at rest when it would still move by less than this part of it (and `abstol`).
const REST_CURRENT: f64 = 1e-6;
/// The Backward Euler step, in seconds, whose solution is the state a part ends up in: a
/// capacitance of 1 F conducts 1e-12 S in it.
const FOREVER: f64 = 1e12;
/// How many iterations a hint of where to start is given: one that needs more is no good.
const HINTED_ITERATIONS: usize = 6;
/// A second step, in seconds, to tell the capacitances from the conductances.
const AN_INSTANT: f64 = 1e-9;
/// The largest part whose natural frequencies are computed to see whether it is stable.
const LARGEST_SPECTRUM: usize = 40;
/// The largest one tested for being passive.
const LARGEST_PASSIVE: usize = 400;

/// A circuit's parts, and the sources between them.
#[derive(Debug)]
pub(super) struct Parts {
    /// The sources that fix nodes, each after the one that fixes the node it stands on.
    supplies: Vec<Supply>,
    /// The entries those sources write.
    supply_entries: Vec<usize>,
    /// The nodes they fix.
    fixed: Vec<usize>,
    parts: Vec<Part>,
    /// The parts to solve at the next point, in order.
    awake: Vec<usize>,
    /// The parts put to rest since the last accepted point: their unknowns are not at their
    /// states of rest yet.
    settling: Vec<usize>,
    /// The first time a part at rest has to be solved again.
    until: f64,
    /// For every output of every subsystem, its part.
    outputs: Vec<Vec<usize>>,
    /// For every part, the watches (subsystem, watch) that a voltage of it may change: those
    /// that read one of its nodes, and all of a subsystem that takes a supply from it, which
    /// may set their thresholds.
    watches: Vec<Vec<(usize, usize)>>,
    /// Which parts hold a supply of a subsystem.
    feeds: Vec<bool>,
    /// Whether the next point must read every watch: a supply that is fixed or at rest moved
    /// at the last one, and a watch's thresholds follow it a point later; or that point was
    /// not solved by parts.
    unread: bool,
    /// The fixed nodes' voltages at the point being solved, by row.
    levels: Vec<f64>,
    /// What flows out of each fixed node, by row, and how much of it into the parts at rest.
    outflow: Vec<f64>,
    into_rest: Vec<f64>,
    /// Whether the last point was solved by parts.
    in_use: bool,
    /// For every subsystem, the parts that hold one of its supplies.
    feeding: Vec<Vec<usize>>,
    /// The largest next step after the point solved last, for the parts whose trails are kept;
    /// and whether that was known from a trail.
    allowed: f64,
    is_known: bool,
    /// Their waveforms.
    waves: waves::Waves,
    /// Work space: every unknown.
    scratch: Vec<f64>,
}

/// An independent voltage source that fixes the voltage of a node.
#[derive(Debug)]
struct Supply {
    device: usize,
    /// The row of its current.
    branch: usize,
    /// The node it fixes: its row, its entry in the source's equation, and the entry of the
    /// source's current in its own.
    node: (usize, usize, usize),
    /// The node it stands on, unless that is ground: the same.
    base: Option<(usize, usize, usize)>,
}

/// A device, or one output of a driver: the outputs of a driver only share its supplies.
#[derive(Debug, Clone, Copy)]
struct Element {
    device: usize,
    output: Option<usize>,
    /// Whether its equations can change with time alone.
    timed: bool,
}

/// Some unknowns that no other part's equations hold, and the devices on them.
#[derive(Debug)]
struct Part {
    elements: Vec<Element>,
    /// The devices among them that are not linear.
    nonlinear: Vec<usize>,
    rows: Vec<usize>,
    /// Of each row: whether it is a current.
    is_current: Vec<bool>,
    /// Every entry its devices write, and the diagonal of its nodes.
    entries: Vec<usize>,
    diagonal: Vec<usize>,
    /// The entries of its own equations, with the row and column in the part.
    own: Vec<usize>,
    pattern: Vec<(usize, usize)>,
    /// Entries of its own equations on a fixed node: the entry, the row in the part, the node.
    couplings: Vec<(usize, usize, usize)>,
    /// The fixed nodes its devices are on, and the sources that fix them, with those they
    /// stand on.
    fixed: Vec<usize>,
    sources: Vec<usize>,
    /// Entries of the fixed nodes' equations: the entry, the node's place in `fixed`, and
    /// the column.
    outflows: Vec<(usize, usize, usize)>,
    /// What it draws from each of `fixed`.
    drawn: Vec<f64>,
    /// The equations of time steps, and those of its state of rest: their matrices differ
    /// so much that they do not share a solver's choice of pivots.
    stepping: Equations,
    resting: Equations,
    /// What it does after each edge is kept (see [`super::trails`]).
    followed: bool,
    /// At rest: it is not solved before `until`, and stays at `rest`.
    asleep: bool,
    until: f64,
    rest: Vec<f64>,
    /// At how many points in a row nothing moved, how many to wait before the next trial,
    /// and how many it waited last.
    quiet: u32,
    left: u32,
    waited: u32,
    /// The last matrices found stable or not (see [`is_stable`]).
    judged: Option<(Vec<f64>, Vec<f64>, bool)>,
}

/// The linear equations of a part.
#[derive(Debug)]
struct Equations {
    solver: Box<dyn LinearSolver>,
    values: Vec<f64>,
    /// The values last factored; empty if there are none.
    factored: Vec<f64>,
    rhs: Vec<f64>,
    solution: Vec<f64>,
}

impl Equations {
    fn new(kind: SolverKind, size: usize, pattern: &[(usize, usize)]) -> Result<Self, SolverError> {
        let mut solver = kind.create_newton();
        solver.analyze(size, pattern)?;
        Ok(Self {
            solver,
            values: vec![0.0; pattern.len()],
            factored: Vec::new(),
            rhs: vec![0.0; size],
            solution: vec![0.0; size],
        })
    }

    /// The largest residual of the solution, relative to its equation's terms.
    fn backward_error(&self, pattern: &[(usize, usize)]) -> f64 {
        let mut residual = self.rhs.clone();
        let mut size: Vec<f64> = self.rhs.iter().map(|b| b.abs()).collect();
        for (&(row, col), &a) in pattern.iter().zip(&self.values) {
            let term = a * self.solution[col];
            residual[row] -= term;
            size[row] += term.abs();
        }
        residual
            .iter()
            .zip(&size)
            .filter(|(_, size)| **size > 0.0)
            .map(|(r, size)| r.abs() / size)
            .fold(0.0, f64::max)
    }
}

/// What the circuit's devices reserved, for [`Parts::new`].
pub(super) struct Layout<'a> {
    /// By device.
    pub(super) uses: &'a [Use],
    /// Each device's branch currents.
    pub(super) branches: &'a [Range<usize>],
    pub(super) pattern: &'a [(usize, usize)],
    pub(super) diagonal: &'a [Slot],
    /// The circuit's unknowns, nodes first.
    pub(super) unknowns: usize,
    /// For every subsystem, the device and output of each of its outputs.
    pub(super) drivers: &'a [Vec<(usize, usize)>],
}

/// Rows joined into groups.
struct Groups(Vec<usize>);

impl Groups {
    fn root(&mut self, mut row: usize) -> usize {
        while self.0[row] != row {
            self.0[row] = self.0[self.0[row]];
            row = self.0[row];
        }
        row
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a.max(b)] = a.min(b);
    }
}

impl Parts {
    /// The parts of `circuit`: `None` if it has only one, or something they do not cover.
    pub(super) fn new(
        circuit: &mut Circuit,
        layout: &Layout<'_>,
        solver: SolverKind,
    ) -> Result<Option<Self>, SolverError> {
        let (pattern, unknowns) = (layout.pattern, layout.unknowns);
        let supplies = find_supplies(circuit, layout);
        let mut role = vec![Role::Free; unknowns];
        for supply in &supplies {
            role[supply.node.0] = Role::Fixed;
            role[supply.branch] = Role::Supply;
        }

        // The rows each element is on, and its entries.
        let mut elements = Vec::new();
        for device in 0..circuit.devices().len() {
            if supplies.iter().any(|s| s.device == device) {
                continue;
            }
            let given = circuit.devices()[device].steady_until(0.0);
            let boxed = &mut circuit.devices_mut()[device];
            let source = boxed.as_source_mut().is_some();
            if let Some(driver) = boxed.as_driver_mut() {
                for output in 0..driver.outputs() {
                    let element = Element {
                        device,
                        output: Some(output),
                        timed: true,
                    };
                    let entries = driver.output_entries(output);
                    elements.push((element, entries, &[][..]));
                }
            } else {
                let element = Element {
                    device,
                    output: None,
                    timed: source || given != f64::INFINITY,
                };
                let used = &layout.uses[device];
                elements.push((element, used.entries.clone(), &used.unknowns[..]));
            }
        }
        let mut groups = Groups((0..unknowns).collect());
        let mut homes = Vec::with_capacity(elements.len());
        for (_, entries, others) in &elements {
            let mut home = None;
            for row in entries
                .iter()
                .flat_map(|&e| [pattern[e].0, pattern[e].1])
                .chain(others.iter().copied())
            {
                match role[row] {
                    Role::Fixed => {}
                    // Nothing else is on a supply's current: see `find_supplies`.
                    Role::Supply => return Ok(None),
                    Role::Free => groups.join(row, *home.get_or_insert(row)),
                }
            }
            homes.push(home);
        }

        // One part for each group, in the order of their first rows, and one without
        // unknowns for the devices between fixed nodes.
        let mut number = vec![usize::MAX; unknowns];
        let mut members: Vec<Vec<usize>> = Vec::new();
        let mut place = vec![usize::MAX; unknowns];
        for row in (0..unknowns).filter(|&row| role[row] == Role::Free) {
            let root = groups.root(row);
            if number[root] == usize::MAX {
                number[root] = members.len();
                members.push(Vec::new());
            }
            number[row] = number[root];
            place[row] = members[number[row]].len();
            members[number[row]].push(row);
        }
        let mut contents: Vec<Vec<usize>> = vec![Vec::new(); members.len()];
        let mut between = Vec::new();
        for (k, home) in homes.iter().enumerate() {
            match home {
                Some(row) => contents[number[*row]].push(k),
                None => between.push(k),
            }
        }
        if contents.iter().any(Vec::is_empty) {
            return Ok(None);
        }
        if !between.is_empty() {
            members.push(Vec::new());
            contents.push(between);
        }
        if members.len() < 2 {
            return Ok(None);
        }

        let mut parts = Vec::with_capacity(members.len());
        for (rows, content) in members.into_iter().zip(contents) {
            let diagonal: Vec<usize> = rows
                .iter()
                .filter_map(|&row| layout.diagonal.get(row).and_then(|slot| slot.index()))
                .collect();
            let mut entries: BTreeSet<usize> = diagonal.iter().copied().collect();
            let mut fixed = BTreeSet::new();
            for &k in &content {
                let (_, own, others) = &elements[k];
                entries.extend(own);
                let rows = own.iter().flat_map(|&e| [pattern[e].0, pattern[e].1]);
                fixed.extend(
                    rows.chain(others.iter().copied())
                        .filter(|&row| role[row] == Role::Fixed),
                );
            }
            let fixed: Vec<usize> = fixed.into_iter().collect();
            let mut sources = BTreeSet::new();
            for &row in &fixed {
                let mut node = Some(row);
                while let Some(supply) = node.and_then(|n| supplies.iter().find(|s| s.node.0 == n))
                {
                    sources.insert(supply.device);
                    node = supply.base.map(|base| base.0);
                }
            }
            let (mut own, mut local) = (Vec::new(), Vec::new());
            let (mut couplings, mut outflows) = (Vec::new(), Vec::new());
            for &entry in &entries {
                let (row, col) = pattern[entry];
                match (role[row], role[col]) {
                    (Role::Free, Role::Free) => {
                        own.push(entry);
                        local.push((place[row], place[col]));
                    }
                    (Role::Free, _) => couplings.push((entry, place[row], col)),
                    _ => {
                        let at = fixed.binary_search(&row).unwrap_or_else(|at| at);
                        outflows.push((entry, at, col));
                    }
                }
            }
            let mut nonlinear: Vec<usize> = content
                .iter()
                .map(|&k| elements[k].0.device)
                .filter(|&d| circuit.devices()[d].is_nonlinear())
                .collect();
            nonlinear.dedup();
            parts.push(Part {
                elements: content.iter().map(|&k| elements[k].0).collect(),
                nonlinear,
                is_current: rows.iter().map(|&r| r >= layout.diagonal.len()).collect(),
                entries: entries.into_iter().collect(),
                diagonal,
                couplings,
                drawn: vec![0.0; fixed.len()],
                fixed,
                sources: sources.into_iter().collect(),
                outflows,
                stepping: Equations::new(solver, rows.len(), &local)?,
                resting: Equations::new(solver, rows.len(), &local)?,
                own,
                pattern: local,
                followed: false,
                asleep: false,
                until: 0.0,
                rest: vec![0.0; rows.len()],
                rows,
                quiet: 0,
                left: 0,
                waited: 0,
                judged: None,
            });
        }

        let part_of = |device: usize, output: usize| {
            parts.iter().position(|part: &Part| {
                part.elements
                    .iter()
                    .any(|e| e.device == device && e.output == Some(output))
            })
        };
        let mut outputs = Vec::with_capacity(layout.drivers.len());
        for drivers in layout.drivers {
            let found: Option<Vec<usize>> = drivers.iter().map(|&(d, o)| part_of(d, o)).collect();
            let Some(found) = found else {
                return Ok(None);
            };
            outputs.push(found);
        }

        let mut watches = vec![Vec::new(); parts.len()];
        let mut feeds = vec![false; parts.len()];
        let mut feeding = vec![Vec::new(); circuit.subsystems().len()];
        for (k, subsystem) in circuit.subsystems().iter().enumerate() {
            let supplies = subsystem.supplies().iter().flat_map(|&(p, n)| [p, n]);
            let supplies: Vec<_> = supplies.collect();
            for row in supplies.iter().filter_map(|node| node.row()) {
                if role[row] == Role::Free {
                    feeds[number[row]] = true;
                    if !feeding[k].contains(&number[row]) {
                        feeding[k].push(number[row]);
                    }
                }
            }
            for (w, watch) in subsystem.watches().iter().enumerate() {
                let own = [watch.p, watch.n].into_iter().chain(watch.supply);
                let homes: BTreeSet<usize> = own
                    .chain(supplies.iter().copied())
                    .filter_map(|node| node.row())
                    .filter(|&row| role[row] == Role::Free)
                    .map(|row| number[row])
                    .collect();
                for home in homes {
                    watches[home].push((k, w));
                }
            }
        }
        let waves = waves::Waves::new(circuit, layout.uses, &parts, &role);
        Ok(Some(Self {
            awake: (0..parts.len()).collect(),
            settling: Vec::new(),
            until: f64::INFINITY,
            supply_entries: supplies
                .iter()
                .flat_map(|s| layout.uses[s.device].entries.iter().copied())
                .collect(),
            fixed: supplies.iter().map(|s| s.node.0).collect(),
            supplies,
            parts,
            outputs,
            watches,
            feeds,
            unread: true,
            levels: vec![0.0; unknowns],
            outflow: vec![0.0; unknowns],
            into_rest: vec![0.0; unknowns],
            in_use: false,
            feeding,
            allowed: f64::INFINITY,
            is_known: false,
            waves,
            scratch: vec![0.0; unknowns],
        }))
    }

    /// How many there are.
    pub(super) fn count(&self) -> usize {
        self.parts.len()
    }

    /// The trails of a transient (see [`super::trails`]), with none yet: of the parts with
    /// nonlinear devices and drivers whose waveforms are not kept.
    pub(super) fn trails(&mut self, circuit: &Circuit, options: &SimOptions) -> Trails {
        let mut causes = Causes::default();
        for (k, part) in self.parts.iter_mut().enumerate() {
            let drivers = part
                .elements
                .iter()
                .filter_map(|e| Some((e.device, e.output?)));
            let before = causes.outputs.len();
            if !part.nonlinear.is_empty() && !self.waves.keeps(k) {
                causes.outputs.extend(drivers);
            }
            part.followed = causes.outputs.len() > before;
            if !part.followed {
                continue;
            }
            causes.fixed.extend(&part.fixed);
            causes.timed.extend(&part.sources);
            let others = part.elements.iter().filter(|e| e.output.is_none());
            causes
                .timed
                .extend(others.filter(|e| e.timed).map(|e| e.device));
            let mut devices = part.elements.iter().map(|e| &circuit.devices()[e.device]);
            causes.forgetful |= !devices.all(|d| d.is_repeatable());
            match self.waves.states(k) {
                Some(states) => causes.states.extend(states),
                None => causes.forgetful = true,
            }
        }
        for list in [&mut causes.fixed, &mut causes.timed, &mut causes.states] {
            list.sort_unstable();
            list.dedup();
        }
        let mut trails = Trails::new(causes, options);
        for (k, part) in self.parts.iter().enumerate().filter(|(_, p)| p.followed) {
            trails.follow(k, &part.rows, &part.is_current, part.fixed.len());
        }
        trails
    }

    /// What the parts whose trails are kept draw at the last point, solved with order `order`,
    /// and what their truncation error allows after it. `None` if it was not solved by parts.
    pub(super) fn followed(&self, order: usize) -> Option<(Vec<f64>, Reached)> {
        self.in_use.then(|| {
            let followed = self.parts.iter().filter(|part| part.followed);
            let drawn = followed.flat_map(|part| part.drawn.iter().copied());
            let allowed = self.allowed;
            (drawn.collect(), Reached { order, allowed })
        })
    }

    /// Whether every one is at rest.
    pub(super) fn is_at_rest(&self) -> bool {
        self.in_use && self.awake.is_empty()
    }

    /// Every part has to be solved again: at the start of an analysis, or when something
    /// changed that any of them may depend on.
    pub(super) fn wake_all(&mut self) {
        if self.waves.active {
            self.waves.unsettled = true;
            return;
        }
        self.unread = true;
        self.wake_where(|_| true);
    }

    /// The watches (subsystem, watch) that may read something new at `x`, reached from
    /// `before`, some of them more than once; `None` if any may.
    pub(super) fn changing_watches(
        &self,
        before: &[f64],
        x: &[f64],
    ) -> Option<impl Iterator<Item = (usize, usize)>> {
        let all = !self.in_use || self.unread || self.fixed.iter().any(|&f| before[f] != x[f]);
        let moving = self.awake.iter().chain(&self.settling);
        (!all).then(|| moving.flat_map(|&k| self.watches[k].iter().copied()))
    }

    fn wake_where(&mut self, wanted: impl Fn(&Part) -> bool) {
        let mut woken = false;
        for part in &mut self.parts {
            if wanted(part) {
                woken |= part.asleep;
                part.wake();
            }
        }
        if woken {
            self.count_rest();
        }
    }

    /// Finds which parts are at rest, until when, and what they draw.
    fn count_rest(&mut self) {
        for &row in &self.fixed {
            self.into_rest[row] = 0.0;
        }
        self.awake.clear();
        self.until = f64::INFINITY;
        for (k, part) in self.parts.iter().enumerate() {
            if !part.asleep {
                self.awake.push(k);
                continue;
            }
            self.until = self.until.min(part.until);
            for (&row, &drawn) in part.fixed.iter().zip(&part.drawn) {
                self.into_rest[row] += drawn;
            }
        }
        let parts = &self.parts;
        self.settling.retain(|&k| parts[k].asleep);
    }

    /// The part with output `output` of subsystem `subsystem` has to be solved again.
    pub(super) fn wake_output(&mut self, subsystem: usize, output: usize) {
        if self.waves.active {
            self.waves.touched.push(self.outputs[subsystem][output]);
            return;
        }
        let part = &mut self.parts[self.outputs[subsystem][output]];
        let slept = part.asleep;
        part.wake();
        if slept {
            self.count_rest();
        }
    }

    /// The next analysis starts, or the last point was solved as a whole.
    pub(super) fn set_aside(&mut self) {
        self.waves.active = false;
        self.wake_all();
        self.in_use = false;
    }
}

/// What an unknown is to the parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// It belongs to one.
    Free,
    /// The voltage of a node that a source fixes.
    Fixed,
    /// The current of such a source.
    Supply,
}

/// The voltage sources that fix a node: those that stand on ground or on a node another one
/// fixes, as long as nothing else depends on their current. A controlled source or a formula
/// that reads it makes the source a device like any other.
fn find_supplies(circuit: &mut Circuit, layout: &Layout<'_>) -> Vec<Supply> {
    let pattern = layout.pattern;
    let mut users = vec![0usize; layout.unknowns];
    for used in layout.uses {
        let mut rows: Vec<usize> = used
            .entries
            .iter()
            .flat_map(|&e| [pattern[e].0, pattern[e].1])
            .chain(used.unknowns.iter().copied())
            .collect();
        rows.sort_unstable();
        rows.dedup();
        for row in rows {
            users[row] += 1;
        }
    }
    // Each candidate's nodes, as in `Supply::node`.
    let mut candidates = Vec::new();
    for (device, used) in layout.uses.iter().enumerate() {
        let voltage = circuit.devices_mut()[device]
            .as_source_mut()
            .is_some_and(|source| source.quantity() == SignalKind::Voltage);
        let branches = &layout.branches[device];
        if !voltage || branches.len() != 1 || users[branches.start] != 1 {
            continue;
        }
        let branch = branches.start;
        let find = |row, col| {
            let at = |&&e: &&usize| pattern[e] == (row, col);
            used.entries.iter().find(at).copied()
        };
        let nodes: Vec<(usize, usize, usize)> = used
            .entries
            .iter()
            .filter(|&&e| pattern[e].0 == branch && pattern[e].1 != branch)
            .filter_map(|&e| Some((pattern[e].1, e, find(pattern[e].1, branch)?)))
            .collect();
        // Nothing but its two nodes in its equation, and its current in theirs.
        if used.entries.len() == 2 * nodes.len() && used.unknowns.is_empty() {
            candidates.push((device, branch, nodes));
        }
    }
    let mut fixed = vec![false; layout.unknowns];
    let mut supplies = Vec::new();
    loop {
        let before = supplies.len();
        candidates.retain(|(device, branch, nodes)| {
            type Nodes = Vec<(usize, usize, usize)>;
            let (known, open): (Nodes, Nodes) = nodes.iter().partition(|node| fixed[node.0]);
            let [node] = open[..] else {
                return true;
            };
            fixed[node.0] = true;
            supplies.push(Supply {
                device: *device,
                branch: *branch,
                node,
                base: known.first().copied(),
            });
            false
        });
        if supplies.len() == before {
            return supplies;
        }
    }
}

impl Element {
    fn load(&self, circuit: &mut Circuit, ctx: &LoadContext<'_>, stamper: &mut Stamper<'_>) {
        let device = &mut circuit.devices_mut()[self.device];
        match self.output {
            None => device.load(ctx, stamper),
            Some(output) => {
                if let Some(driver) = device.as_driver_mut() {
                    driver.load_output(output, ctx, stamper);
                }
            }
        }
    }

    fn accept(&self, circuit: &mut Circuit, ctx: &LoadContext<'_>) {
        let device = &mut circuit.devices_mut()[self.device];
        match self.output {
            None => device.accept(ctx),
            Some(output) => {
                if let Some(driver) = device.as_driver_mut() {
                    driver.accept_output(output, ctx);
                }
            }
        }
    }

    fn truncation_step(&self, circuit: &mut Circuit, ctx: &LoadContext<'_>) -> f64 {
        let device = &mut circuit.devices_mut()[self.device];
        match self.output {
            None => device.truncation_step(ctx),
            Some(output) => device
                .as_driver_mut()
                .map_or(f64::INFINITY, |d| d.output_truncation_step(output, ctx)),
        }
    }

    fn steady_until(&self, circuit: &mut Circuit, time: f64) -> f64 {
        let device = &mut circuit.devices_mut()[self.device];
        match self.output {
            None => device.steady_until(time),
            Some(output) => device
                .as_driver_mut()
                .map_or(time, |d| d.output_steady_until(output, time)),
        }
    }
}

impl Part {
    fn wake(&mut self) {
        self.asleep = false;
        self.quiet = 0;
        self.left = 0;
        self.waited = 0;
    }

    /// Whether the new solution of `equations` and the fixed nodes' `levels` are within
    /// Newton's tolerances of `x`: the test of [`Simulator::converged`], on this part, whose
    /// equations are in `system`.
    fn converged(
        &self,
        equations: &Equations,
        x: &[f64],
        levels: &[f64],
        o: &SimOptions,
        system: &MnaSystem,
    ) -> bool {
        let (rhs, values, pattern) = (&system.rhs, &system.values, &system.pattern);
        let within = |a: f64, b: f64, absolute: f64| {
            (a - b).abs() <= o.reltol * a.abs().max(b.abs()) + absolute
        };
        if !self.fixed.iter().all(|&f| within(x[f], levels[f], o.vntol)) {
            return false;
        }
        let mut currents_failed = false;
        for (k, &row) in self.rows.iter().enumerate() {
            let absolute = if self.is_current[k] {
                o.abstol
            } else {
                o.vntol
            };
            if !within(x[row], equations.solution[k], absolute) {
                if !self.is_current[k] {
                    return false;
                }
                currents_failed = true;
            }
        }
        if !currents_failed {
            return true;
        }
        // What the current equations of its nodes round to: see `Simulator::rounding_floor`.
        let at = |row: usize| match self.rows.binary_search(&row) {
            Ok(k) => equations.solution[k],
            Err(_) => levels[row],
        };
        let nodes = |row: usize| self.is_current_row(row) == Some(false) || self.is_fixed(row);
        let mut sums: Vec<(usize, f64)> = Vec::new();
        for &entry in &self.entries {
            let (row, col) = pattern[entry];
            if nodes(row) {
                let term = (values[entry] * at(col)).abs();
                match sums.iter_mut().find(|(r, _)| *r == row) {
                    Some((_, sum)) => *sum += term,
                    None => sums.push((row, rhs[row].abs() + term)),
                }
            }
        }
        self.rows.iter().enumerate().all(|(k, &branch)| {
            if !self.is_current[k] {
                return true;
            }
            let floor = self
                .entries
                .iter()
                .filter(|&&e| pattern[e].1 == branch)
                .filter_map(|&e| sums.iter().find(|(row, _)| *row == pattern[e].0))
                .map(|(_, sum)| super::ROUNDING_MARGIN * f64::EPSILON * sum)
                .fold(0.0, f64::max);
            within(x[branch], equations.solution[k], o.abstol + floor)
        })
    }

    /// Whether `row` is one of its currents, or one of its nodes; `None` if it is neither.
    fn is_current_row(&self, row: usize) -> Option<bool> {
        let k = self.rows.binary_search(&row).ok()?;
        Some(self.is_current[k])
    }

    fn is_fixed(&self, row: usize) -> bool {
        self.fixed.binary_search(&row).is_ok()
    }

    /// Whether its unknowns moved from `a` to `b` by more than what a part at rest may.
    fn moved(&self, a: impl Iterator<Item = f64>, b: &[f64], options: &SimOptions) -> bool {
        a.zip(b).zip(&self.is_current).any(|((a, b), &current)| {
            let allowed = if current {
                options.abstol + REST_CURRENT * b.abs()
            } else {
                options.vntol
            };
            // Not a number has moved too.
            (a - b).abs().partial_cmp(&allowed) != Some(std::cmp::Ordering::Less) && a != *b
        })
    }
}

impl Simulator {
    /// Solves the time point `point` part by part, from the solution `start` of the last one
    /// into `x`. Returns whether it did: if not, the whole circuit has to be solved. The
    /// iterations of a part that `hint` knows something of start there.
    pub(super) fn solve_by_parts(
        &mut self,
        x: &mut [f64],
        start: &[f64],
        point: &Point<'_>,
        iterations: usize,
        hint: Option<Hint<'_>>,
    ) -> Result<bool, SimError> {
        // With every part at rest nothing else would.
        self.check_stop()?;
        if self.badly_scaled {
            return Ok(false);
        }
        let Some(mut parts) = self.parts.take() else {
            return Ok(false);
        };
        x.copy_from_slice(start);
        let solved = self.solve_each(&mut parts, x, start, point, iterations, hint);
        parts.in_use = matches!(solved, Ok(true));
        if !parts.in_use {
            parts.wake_all();
        }
        self.parts = Some(parts);
        solved
    }

    fn solve_each(
        &mut self,
        all: &mut Parts,
        x: &mut [f64],
        start: &[f64],
        point: &Point<'_>,
        iterations: usize,
        hint: Option<Hint<'_>>,
    ) -> Result<bool, SimError> {
        // The nodes the sources fix.
        for &entry in &all.supply_entries {
            self.system.values[entry] = 0.0;
        }
        let ctx = load_context(&self.options, &self.states, x, point, Iteration::Next);
        for supply in &all.supplies {
            self.system.rhs[supply.branch] = 0.0;
            self.circuit.devices()[supply.device].load(&ctx, &mut self.system.stamper());
            let (row, entry, _) = supply.node;
            let mut volts = self.system.rhs[supply.branch];
            if let Some((base, entry, _)) = supply.base {
                volts -= self.system.values[entry] * all.levels[base];
            }
            all.levels[row] = volts / self.system.values[entry];
        }

        let moved = |row: &usize| all.levels[*row] != start[*row];
        if point.time >= all.until || all.fixed.iter().any(moved) {
            let levels = std::mem::take(&mut all.levels);
            all.wake_where(|part| {
                part.asleep
                    && (point.time >= part.until
                        || part.fixed.iter().any(|&f| levels[f] != start[f]))
            });
            all.levels = levels;
        }
        for &k in &all.settling {
            let part = &all.parts[k];
            for (&row, &value) in part.rows.iter().zip(&part.rest) {
                x[row] = value;
            }
        }
        self.stats.parts_at_rest += (all.parts.len() - all.awake.len()) as u64;

        let mut most = 0;
        all.is_known = false;
        for &k in &all.awake {
            let part = &mut all.parts[k];
            if let Some((hint, values)) = hint
                .as_ref()
                .and_then(|hint| Some((hint, hint.of(k, part.rows.len())?)))
            {
                for (&row, &value) in part.rows.iter().zip(values) {
                    x[row] = value;
                }
                if let Some(drawn) = hint.drawn(k, part.fixed.len()) {
                    part.drawn.copy_from_slice(drawn);
                    all.is_known = true;
                    all.allowed = hint.allowed;
                    self.stats.steps_repeated += 1;
                    continue;
                }
                for &row in &part.fixed {
                    x[row] = all.levels[row];
                }
                let few = iterations.min(HINTED_ITERATIONS);
                if let Some(count) = self.solve_part(part, false, x, &all.levels, point, few)? {
                    self.stats.steps_hinted += 1;
                    most = most.max(count);
                    self.draw(part, x);
                    continue;
                }
                // It was no good: as without it.
                self.stats.newton_iterations += few as u64;
                for &row in &part.rows {
                    x[row] = start[row];
                }
            }
            // The first iteration linearizes at the last solution, where a jump of the fixed
            // nodes has not happened yet.
            for &row in &part.fixed {
                x[row] = start[row];
            }
            match self.solve_part(part, false, x, &all.levels, point, iterations)? {
                Some(count) => most = most.max(count),
                None => {
                    self.stats.newton_iterations += iterations as u64;
                    return Ok(false);
                }
            }
            self.draw(part, x);
        }
        self.stats.newton_iterations += most as u64;

        // The sources' currents: what flows out of the nodes they fix.
        let shunt = self.shunt.unwrap_or(0.0);
        for &row in &all.fixed {
            x[row] = all.levels[row];
            all.outflow[row] = shunt * x[row] + all.into_rest[row];
        }
        for &k in &all.awake {
            let part = &all.parts[k];
            for (&row, &drawn) in part.fixed.iter().zip(&part.drawn) {
                all.outflow[row] += drawn;
            }
        }
        for supply in all.supplies.iter().rev() {
            let (row, _, entry) = supply.node;
            let current = -all.outflow[row] / self.system.values[entry];
            x[supply.branch] = current;
            if let Some((base, _, entry)) = supply.base {
                all.outflow[base] += self.system.values[entry] * current;
            }
        }
        Ok(true)
    }

    /// Newton's iterations on one part, from `x`, with its fixed nodes at `levels`, and
    /// leaving the solution in `x`. Returns how many it took, or `None` if it did not
    /// converge. `resting` says which of the part's equations to solve with.
    fn solve_part(
        &mut self,
        part: &mut Part,
        resting: bool,
        x: &mut [f64],
        levels: &[f64],
        point: &Point<'_>,
        iterations: usize,
    ) -> Result<Option<usize>, SimError> {
        let linear = part.nonlinear.is_empty();
        let iterations = if linear { 1 } else { iterations };
        let mut iteration = Iteration::FromSolution;
        for count in 1..=iterations {
            self.check_stop()?;
            let limited = self.load_part(part, x, point, iteration);
            let equations = if resting {
                &mut part.resting
            } else {
                &mut part.stepping
            };
            for (value, &entry) in equations.values.iter_mut().zip(&part.own) {
                *value = self.system.values[entry];
            }
            for (b, &row) in equations.rhs.iter_mut().zip(&part.rows) {
                *b = self.system.rhs[row];
            }
            for &(entry, row, col) in &part.couplings {
                equations.rhs[row] -= self.system.values[entry] * levels[col];
            }
            if !(all_finite(&equations.values) && all_finite(&equations.rhs)) {
                return Ok(None);
            }
            if !part.rows.is_empty() && !self.solve_equations(equations, &part.pattern) {
                return Ok(None);
            }
            let equations = if resting {
                &part.resting
            } else {
                &part.stepping
            };
            let mut converged = linear
                || (!limited && part.converged(equations, x, levels, &self.options, &self.system));
            for (&row, &value) in part.rows.iter().zip(&equations.solution) {
                x[row] = value;
            }
            for &row in &part.fixed {
                x[row] = levels[row];
            }
            if converged && !linear {
                let ctx = load_context(&self.options, &self.states, x, point, Iteration::Next);
                let devices = self.circuit.devices();
                converged = part.nonlinear.iter().all(|&d| devices[d].converged(&ctx));
            }
            if converged {
                return Ok(Some(count));
            }
            iteration = Iteration::Next;
        }
        Ok(None)
    }

    /// Solves `equations`; `false` if they cannot be, or not well.
    fn solve_equations(&mut self, equations: &mut Equations, pattern: &[(usize, usize)]) -> bool {
        let started = Instant::now();
        let before = equations.solver.fallbacks();
        if equations.factored == equations.values {
            self.stats.reused_factorizations += 1;
        } else {
            equations.factored.clear();
            self.stats.factorizations += 1;
            if equations.solver.factor(&equations.values).is_err() {
                return false;
            }
            equations.factored.clone_from(&equations.values);
        }
        let factored = Instant::now();
        self.stats.factor_time += factored - started;
        equations.solution.copy_from_slice(&equations.rhs);
        let solved = equations.solver.solve(&mut equations.solution);
        self.stats.solve_time += factored.elapsed();
        self.stats.solves += 1;
        let fallbacks = equations.solver.fallbacks() - before;
        self.stats.fallbacks += fallbacks;
        let good =
            solved.is_ok() && (fallbacks == 0 || equations.backward_error(pattern) <= BADLY_SCALED);
        if !good {
            // The same matrix is not to be taken for a good one at the next point.
            equations.factored.clear();
        }
        good
    }

    /// Builds the equations of `part` around `x`, and what it draws from the fixed nodes, in
    /// the circuit's matrix. Returns whether a device limited its voltages.
    fn load_part(
        &mut self,
        part: &Part,
        x: &[f64],
        point: &Point<'_>,
        iteration: Iteration,
    ) -> bool {
        let ctx = load_context(&self.options, &self.states, x, point, iteration);
        let mut started = Instant::now();
        let mut limited = false;
        if !part.nonlinear.is_empty() {
            let devices = self.circuit.devices_mut();
            for &device in &part.nonlinear {
                limited |= devices[device].linearize(&ctx);
            }
            let done = Instant::now();
            self.stats.linearize_time += done - started;
            started = done;
        }
        for &entry in &part.entries {
            self.system.values[entry] = 0.0;
        }
        for &row in part.rows.iter().chain(&part.fixed) {
            self.system.rhs[row] = 0.0;
        }
        let mut stamper = self.system.stamper();
        for element in &part.elements {
            element.load(&mut self.circuit, &ctx, &mut stamper);
        }
        if let Some(shunt) = self.shunt {
            for &entry in &part.diagonal {
                self.system.values[entry] += shunt;
            }
        }
        self.stats.load_time += started.elapsed();
        limited
    }

    /// What `part` draws from the fixed nodes at `x`, by the equations loaded last.
    fn draw(&self, part: &mut Part, x: &[f64]) {
        for (drawn, &row) in part.drawn.iter_mut().zip(&part.fixed) {
            *drawn = -self.system.rhs[row];
        }
        for &(entry, at, col) in &part.outflows {
            part.drawn[at] += self.system.values[entry] * x[col];
        }
    }

    /// Commits the point `x`, reached from `before`, in the parts that were solved for it.
    /// `false` if it was solved as a whole.
    pub(super) fn accept_by_parts(&mut self, x: &[f64], before: &[f64], point: &Point<'_>) -> bool {
        let Some(parts) = self.parts.as_mut().filter(|p| p.in_use) else {
            return false;
        };
        parts.unread = parts.fixed.iter().any(|&f| before[f] != x[f])
            || parts.settling.iter().any(|&k| parts.feeds[k]);
        parts.settling.clear();
        let ctx = load_context(&self.options, &self.states, x, point, Iteration::Next);
        for &k in &parts.awake {
            for element in &parts.parts[k].elements {
                element.accept(&mut self.circuit, &ctx);
            }
        }
        true
    }

    /// The largest next step the parts that were solved allow; `None` if the point was
    /// solved as a whole.
    pub(super) fn truncation_by_parts(&mut self, x: &[f64], point: &Point<'_>) -> Option<f64> {
        let parts = self.parts.as_mut().filter(|p| p.in_use)?;
        let ctx = load_context(&self.options, &self.states, x, point, Iteration::Next);
        // Of the parts whose trails are kept, and of the others.
        let (mut followed, mut largest) = (f64::INFINITY, f64::INFINITY);
        for &k in &parts.awake {
            let part = &parts.parts[k];
            if part.followed && parts.is_known {
                continue;
            }
            let least = if part.followed {
                &mut followed
            } else {
                &mut largest
            };
            for element in &part.elements {
                *least = least.min(element.truncation_step(&mut self.circuit, &ctx));
            }
        }
        if !parts.is_known {
            parts.allowed = followed;
        }
        Some(largest.min(parts.allowed))
    }

    /// Puts to rest the parts that no longer move, at the point `x` accepted at `time` after
    /// `before`. `x` stays as it is: a part at rest is at its state of rest, within `vntol`
    /// of it, from the next point on.
    pub(super) fn rest_parts(
        &mut self,
        x: &mut [f64],
        before: &[f64],
        time: f64,
    ) -> Result<(), SimError> {
        let Some(mut all) = self.parts.take() else {
            return Ok(());
        };
        let mut result = Ok(());
        if all.in_use {
            for &k in &all.awake {
                let part = &mut all.parts[k];
                part.rest.clear();
                part.rest.extend(part.rows.iter().map(|&row| x[row]));
                let last = part.rows.iter().map(|&row| before[row]);
                // On a node that moves, a capacitor carries a current even if nothing in the
                // part does.
                if part.fixed.iter().any(|&f| before[f] != x[f])
                    || part.moved(last, &part.rest, &self.options)
                {
                    part.quiet = 0;
                    continue;
                }
                part.quiet += 1;
                if part.quiet < QUIET_POINTS {
                    continue;
                }
                if part.left > 0 {
                    part.left -= 1;
                    continue;
                }
                let until = part
                    .elements
                    .iter()
                    .filter(|e| e.timed)
                    .map(|e| e.steady_until(&mut self.circuit, time))
                    .fold(f64::INFINITY, f64::min);
                // (Two points of a sine may be at one level.)
                let devices = self.circuit.devices();
                let still = |&source: &usize| devices[source].steady_until(time) > time;
                if until <= time || !part.sources.iter().all(still) {
                    continue;
                }
                match self.comes_to_rest(part, x, &all.levels, time) {
                    Ok(true) => {
                        part.asleep = true;
                        part.until = until;
                        all.settling.push(k);
                    }
                    Ok(false) => {
                        part.waited = (2 * part.waited).clamp(1, LONGEST_WAIT);
                        part.left = part.waited;
                    }
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
            if !all.settling.is_empty() {
                all.count_rest();
            }
        }
        self.parts = Some(all);
        result
    }

    /// Whether the equations loaded last, of `part` in a step of [`FOREVER`], hold at `x`: the
    /// sum of the currents at each of its nodes is 0, and at each fixed node what it was seen
    /// to draw at this point.
    fn is_balanced(&self, part: &Part, x: &[f64]) -> bool {
        let (values, rhs) = (&self.system.values, &self.system.rhs);
        let nodes = self.diagonal.len();
        // For each row: what is left, and the size of what it is the sum of.
        let mut own: Vec<(f64, f64)> = part
            .rows
            .iter()
            .map(|&row| (-rhs[row], rhs[row].abs()))
            .collect();
        let mut add = |row: usize, term: f64| {
            own[row].0 += term;
            own[row].1 += term.abs();
        };
        for (&entry, &(row, col)) in part.own.iter().zip(&part.pattern) {
            add(row, values[entry] * x[part.rows[col]]);
        }
        for &(entry, row, col) in &part.couplings {
            add(row, values[entry] * x[col]);
        }
        let mut drawn: Vec<(f64, f64)> = part
            .fixed
            .iter()
            .zip(&part.drawn)
            .map(|(&row, &drawn)| (-rhs[row] - drawn, rhs[row].abs() + drawn.abs()))
            .collect();
        for &(entry, at, col) in &part.outflows {
            let term = values[entry] * x[col];
            drawn[at].0 += term;
            drawn[at].1 += term.abs();
        }
        let nothing = |&(left, size): &(f64, f64)| {
            left.abs() <= self.options.abstol + super::ROUNDING_MARGIN * f64::EPSILON * size
        };
        // (The equation of a branch is one of voltages: `moved` looks at its current.)
        let mut of_nodes = own.iter().zip(&part.rows).filter(|(_, row)| **row < nodes);
        of_nodes.all(|(sum, _)| nothing(sum)) && drawn.iter().all(nothing)
    }

    /// Whether `part`, which is at `part.rest`, stays there for ever if nothing else changes.
    /// If so, that is made its exact state of rest, and its devices' history that of a
    /// circuit that has always been there.
    ///
    /// No current may flow into a capacitor any more, beyond `abstol` and rounding: through
    /// 1 mΩ, a voltage only 1 µV from its end still carries 1 mA. That nothing moved at the last points is not enough: a slow part moves little in a
    /// short step. So the part is solved for the state it ends up in, where no capacitor
    /// carries a current and no inductor has a voltage, by a Backward Euler step of
    /// [`FOREVER`]: it must be where the part already is, within `vntol`. And a circuit may
    /// be balanced where it does not stay, such as an oscillator before it starts, so the
    /// state must be stable too (see [`is_stable`]).
    fn comes_to_rest(
        &mut self,
        part: &mut Part,
        x: &mut [f64],
        levels: &[f64],
        time: f64,
    ) -> Result<bool, SimError> {
        let integration = |step: f64| {
            let method = IntegrationMethod::BackwardEuler;
            Integration::new(method, 1, [step; 3], &self.options)
        };
        let (forever, instant) = (integration(FOREVER), integration(AN_INSTANT));
        let at = |integration| Point {
            mode: Mode::Transient,
            time,
            integration: Some(integration),
            ..Point::DC
        };
        let restore = |x: &mut [f64], values: &[f64], part: &Part| {
            for (&row, &value) in part.rows.iter().zip(values) {
                x[row] = value;
            }
        };
        // What still flows into the capacitors: what the equations without them miss.
        self.load_part(part, x, &at(&forever), Iteration::FromSolution);
        if !self.is_balanced(part, x) {
            return Ok(false);
        }

        let now = std::mem::take(&mut part.rest);
        let iterations = self.options.tran_max_iterations;
        let solved = self.solve_part(part, true, x, levels, &at(&forever), iterations);
        part.rest.extend(part.rows.iter().map(|&row| x[row]));
        let solved = match solved {
            Ok(solved) => solved.is_some(),
            Err(e) => {
                restore(x, &now, part);
                return Err(e);
            }
        };
        if !solved || part.moved(now.iter().copied(), &part.rest, &self.options) {
            restore(x, &now, part);
            return Ok(false);
        }

        // The matrices of an instant and of ever after, around the state of rest.
        self.load_part(part, x, &at(&instant), Iteration::FromSolution);
        let fast: Vec<f64> = part.own.iter().map(|&e| self.system.values[e]).collect();
        self.load_part(part, x, &at(&forever), Iteration::FromSolution);
        let slow: Vec<f64> = part.own.iter().map(|&e| self.system.values[e]).collect();
        let stable = match part.judged.take() {
            Some((a, b, stable)) if a == slow && b == fast => stable,
            _ => is_stable(&slow, &fast, &part.pattern, &part.is_current),
        };
        part.judged = Some((slow, fast, stable));
        if stable {
            self.draw(part, x);
            let always = Point {
                mode: Mode::TransientOp { uic: false },
                time,
                ..Point::DC
            };
            let ctx = load_context(&self.options, &self.states, x, &always, Iteration::Next);
            for element in &part.elements {
                element.accept(&mut self.circuit, &ctx);
            }
        }
        restore(x, &now, part);
        Ok(stable)
    }
}

/// Whether a linear circuit `G·x + C·dx/dt = 0` comes back to 0 from anywhere near it, given
/// the matrices `G + C/h` of a very long step and of [`AN_INSTANT`]. It says no when it cannot
/// tell.
///
/// A circuit is stable if it is passive: `G`'s symmetric part and `C` have no negative
/// eigenvalue, once the equations of the currents have their sign turned. That covers
/// resistors, capacitors, inductors and diodes. Otherwise (a transistor) its natural
/// frequencies `s`, for which `G + s·C` is singular, must have no positive real part.
fn is_stable(slow: &[f64], fast: &[f64], pattern: &[(usize, usize)], is_current: &[bool]) -> bool {
    let size = is_current.len();
    if size == 0 {
        return true;
    }
    if size > LARGEST_PASSIVE {
        return false;
    }
    let mut conductance = Mat::<f64>::zeros(size, size);
    let mut capacitance = Mat::<f64>::zeros(size, size);
    let rate = 1.0 / AN_INSTANT - 1.0 / FOREVER;
    for ((&(row, col), &slow), &fast) in pattern.iter().zip(slow).zip(fast) {
        conductance[(row, col)] = slow;
        capacitance[(row, col)] = (fast - slow) / rate;
    }
    is_passive(&conductance, &capacitance, is_current)
        || (size <= LARGEST_SPECTRUM && decays(&conductance, &capacitance))
}

fn is_passive(conductance: &Mat<f64>, capacitance: &Mat<f64>, is_current: &[bool]) -> bool {
    let size = is_current.len();
    // An entry is nothing beside the two on the diagonal it stands between, when it is as
    // small as what those round to.
    const ROUNDING: f64 = 1e-12;
    let turned = |m: &Mat<f64>, row: usize, col: usize| {
        if is_current[row] {
            -m[(row, col)]
        } else {
            m[(row, col)]
        }
    };
    for row in 0..size {
        for col in 0..row {
            let (a, b) = (turned(capacitance, row, col), turned(capacitance, col, row));
            // `C` was found by a difference: `G` leaves this much rounding in it.
            let rounding = conductance[(row, col)].abs() + conductance[(col, row)].abs();
            if (a - b).abs() > ROUNDING * (a.abs() + b.abs()) + ROUNDING * AN_INSTANT * rounding {
                return false;
            }
        }
    }
    let half = |m: &Mat<f64>| {
        Mat::from_fn(size, size, |row, col| {
            0.5 * (turned(m, row, col) + turned(m, col, row))
        })
    };
    let of_g: Vec<f64> = (0..size).map(|k| conductance[(k, k)].abs()).collect();
    not_negative(half(conductance), |_| 0.0, ROUNDING)
        && not_negative(half(capacitance), |k| AN_INSTANT * of_g[k], ROUNDING)
}

/// Whether the symmetric matrix `m` has no negative eigenvalue: whether its elimination meets
/// no negative pivot, within the part `rounding` of its diagonal and `extra`.
fn not_negative(mut m: Mat<f64>, extra: impl Fn(usize) -> f64, rounding: f64) -> bool {
    let size = m.nrows();
    let scale: Vec<f64> = (0..size)
        .map(|k| rounding * (m[(k, k)].abs() + extra(k)))
        .collect();
    for k in 0..size {
        let pivot = m[(k, k)];
        // (Not `<`: not a number is not fine.)
        if pivot.is_nan() || pivot < -scale[k] {
            return false;
        }
        if pivot <= scale[k] {
            // Nothing: then its row must be nothing too.
            for j in k + 1..size {
                let allowed = (scale[k] * scale[j]).sqrt();
                if m[(j, k)].is_nan() || m[(j, k)].abs() > allowed {
                    return false;
                }
            }
            continue;
        }
        for j in k + 1..size {
            let factor = m[(j, k)] / pivot;
            if factor != 0.0 {
                for i in j..size {
                    let term = factor * m[(i, k)];
                    m[(i, j)] -= term;
                }
            }
        }
    }
    true
}

/// Whether every natural frequency `s` of `G + s·C` has a negative real part. The eigenvalues
/// `-1/s` of `G⁻¹·C` must then have none either (as `-1/s` and `s` have real parts of one
/// sign), except those that are 0, of equations without memory.
fn decays(conductance: &Mat<f64>, capacitance: &Mat<f64>) -> bool {
    /// In seconds: what is lost in rounding must be faster than this, where no circuit has a
    /// growth or an oscillation.
    const FASTEST: f64 = 1e-12;
    let size = conductance.nrows();
    let times = conductance.partial_piv_lu().solve(capacitance);
    if (0..size).any(|i| (0..size).any(|j| !times[(i, j)].is_finite())) {
        return false;
    }
    let Ok(times) = times.eigenvalues() else {
        return false;
    };
    let longest = times.iter().map(|t| t.norm()).fold(0.0, f64::max);
    let rounding = 16.0 * size as f64 * f64::EPSILON * longest;
    rounding <= FASTEST
        && times
            .iter()
            .all(|t| t.norm() <= rounding || t.re > rounding)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`is_stable`] for the matrices `g` and `c`, by rows.
    fn stable(g: &[f64], c: &[f64], is_current: &[bool]) -> bool {
        let size = is_current.len();
        let pattern: Vec<_> = (0..size * size).map(|k| (k / size, k % size)).collect();
        let at = |step: f64| -> Vec<f64> { g.iter().zip(c).map(|(g, c)| g + c / step).collect() };
        is_stable(&at(FOREVER), &at(AN_INSTANT), &pattern, is_current)
    }

    #[test]
    fn a_resistance_and_a_capacitance_are_stable_if_both_are_positive() {
        assert!(stable(&[1e-3], &[1e-6], &[false]));
        assert!(!stable(&[-1e-3], &[1e-6], &[false]));
        assert!(!stable(&[1e-3], &[-1e-6], &[false]));
        // Without a capacitance there is nothing that could grow.
        assert!(stable(&[1e-3], &[0.0], &[false]));
        assert!(!stable(&[f64::NAN], &[1e-6], &[false]));
        assert!(stable(&[], &[], &[]));
    }

    #[test]
    fn a_small_loss_makes_an_oscillation_die_out_and_a_small_gain_grow() {
        // 1 mH to ground, whose current is the second unknown, 1 µF and a conductance: the
        // equations are C·dv/dt + g·v + i = 0 and v - L·di/dt = 0. Their frequencies have
        // the real part -g/2C.
        let tank = |g: f64| {
            stable(
                &[g, 1.0, 1.0, 0.0],
                &[1e-6, 0.0, 0.0, -1e-3],
                &[false, true],
            )
        };
        assert!(tank(1e-5));
        assert!(!tank(-1e-5));
    }

    #[test]
    fn an_amplifier_is_stable_unless_its_loop_grows() {
        // Two stages of 1 kΩ and 1 nF, each driven by the other through `a` and `b` siemens:
        // the loop's gain is a·b·(1 kΩ)², and it grows if that is above 1.
        let pair = |a: f64, b: f64| {
            stable(
                &[1e-3, -a, -b, 1e-3],
                &[1e-9, 0.0, 0.0, 1e-9],
                &[false, false],
            )
        };
        assert!(pair(0.1, 0.0));
        assert!(pair(0.1, 9e-6));
        assert!(!pair(0.1, 11e-6));
        // Turned round it swings instead, but cannot grow.
        assert!(pair(0.1, -0.1));
    }

    #[test]
    fn a_growth_much_faster_than_the_rest_is_seen() {
        // 1 s beside -1 µs, not coupled except through what makes neither passive.
        let g = [1e-3, 1e-2, 0.0, -1e-3];
        assert!(!stable(&g, &[1e-3, 0.0, 0.0, 1e-9], &[false, false]));
        assert!(stable(
            &[1e-3, 1e-2, 0.0, 1e-3],
            &[1e-3, 0.0, 0.0, 1e-9],
            &[false, false]
        ));
    }

    #[test]
    fn a_fast_oscillation_that_grows_slowly_is_seen_beside_a_slow_part() {
        // 100 µH and 4 pF, 8 MHz, with `g` siemens: it grows at -g/2C. Through a controlled
        // source, which makes the whole not passive, it drives 1 MΩ and 50 µF: 50 s.
        let tank = |g: f64| {
            let conductance = [g, 1.0, 0.0, 1.0, 0.0, 0.0, -1e-6, 0.0, 1e-6];
            let capacitance = [4e-12, 0.0, 0.0, 0.0, -1e-4, 0.0, 0.0, 0.0, 50e-6];
            stable(&conductance, &capacitance, &[false, true, false])
        };
        assert!(!tank(-8e-9));
        assert!(tank(1e-5));
    }

    #[test]
    fn an_inductor_is_passive() {
        // The tank above, and what makes it one that is not.
        let m = |v: [f64; 4]| Mat::from_fn(2, 2, |row, col| v[2 * row + col]);
        let c = m([1e-6, 0.0, 0.0, -1e-3]);
        let currents = [false, true];
        assert!(is_passive(&m([1e-5, 1.0, 1.0, 0.0]), &c, &currents));
        assert!(!is_passive(&m([-1e-5, 1.0, 1.0, 0.0]), &c, &currents));
        assert!(!is_passive(&m([1e-5, 1.0, -1.0, 0.0]), &c, &currents));
    }

    /// A solver that hands every matrix to another, whose solutions miss by 1e-4.
    #[derive(Debug)]
    struct Poor(crate::solver::DenseLu, u64);

    impl LinearSolver for Poor {
        fn analyze(&mut self, _: usize, _: &[(usize, usize)]) -> Result<(), SolverError> {
            unreachable!("done before it is put in place")
        }

        fn factor(&mut self, values: &[f64]) -> Result<(), SolverError> {
            self.1 += 1;
            self.0.factor(values)
        }

        fn solve(&mut self, rhs: &mut [f64]) -> Result<(), SolverError> {
            self.0.solve(rhs)?;
            rhs.iter_mut().for_each(|x| *x *= 1.0 + 1e-4);
            Ok(())
        }

        fn fallbacks(&self) -> u64 {
            self.1
        }
    }

    #[test]
    fn a_part_solved_poorly_is_left_to_the_whole_circuit() {
        use crate::elements::{Resistor, VoltageSource};
        let mut c = Circuit::new();
        let ground = crate::NodeId::GROUND;
        let p = c.node("p");
        c.add_device(VoltageSource::new("V1", p, ground, 2.0).unwrap())
            .unwrap();
        for name in ["a", "b"] {
            let node = c.node(name);
            for (k, to) in [p, ground].into_iter().enumerate() {
                c.add_device(Resistor::new(format!("R{name}{k}"), node, to, 1e3).unwrap())
                    .unwrap();
            }
        }
        let mut sim = Simulator::new(c).unwrap();
        let part = &mut sim.parts.as_mut().unwrap().parts[0];
        let mut inner = crate::solver::DenseLu::new();
        inner.analyze(1, &part.pattern).unwrap();
        part.stepping.solver = Box::new(Poor(inner, 0));
        let data = sim.transient(&crate::Transient::new(1e-3, 1e-2)).unwrap();
        for v in &data.signal("V(a)").unwrap().values {
            assert!((v - 1.0).abs() < 1e-12, "{v}");
        }
        assert!(sim.stats().fallbacks > 0);
    }

    #[test]
    fn capacitors_in_series_leave_no_negative_pivot() {
        // Three nodes with capacitors between them only, and 1 MΩ to ground at one end.
        let c = [1e-9, -1e-9, 0.0, -1e-9, 3e-9, -2e-9, 0.0, -2e-9, 2e-9];
        let g = [1e-6, 0.0, 0.0, 0.0, 1e-6, 0.0, 0.0, 0.0, 1e-6];
        assert!(stable(&g, &c, &[false; 3]));
    }
}
