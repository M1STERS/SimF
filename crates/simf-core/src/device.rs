use std::collections::HashMap;
use std::fmt;
use std::ops::Range;

use num_complex::Complex64;

use crate::elements::DigitalDriver;
use crate::matrix::PatternBuilder;
use crate::waveform::FunctionSettings;
use crate::{Integration, NodeId, NoiseSources, SignalKind, SimError};

/// A reserved entry of the MNA matrix, handed out once during setup.
///
/// Devices keep their slots and write into them on every [`Device::load`], so the
/// sparsity pattern never changes during a simulation. Entries that involve ground are
/// [`Slot::NONE`] and writes to them are ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Slot(u32);

impl Slot {
    /// A slot for an entry in a ground row or column, which does not exist in the system.
    pub const NONE: Slot = Slot(u32::MAX);

    pub(crate) fn from_index(index: usize) -> Self {
        let raw = u32::try_from(index).expect("matrix slot index exceeds u32");
        assert!(raw != u32::MAX, "matrix slot index exceeds u32");
        Slot(raw)
    }

    pub(crate) fn index(self) -> Option<usize> {
        (self != Self::NONE).then_some(self.0 as usize)
    }
}

/// How a device connects two nodes. Used to report bad topologies (floating nodes,
/// loops of voltage sources) with clear messages before any matrix is solved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DcEdge {
    /// A path with finite impedance, such as a resistor.
    Conductive(NodeId, NodeId),
    /// The voltage between the two nodes is imposed, as by a voltage source (or an
    /// ideal inductor, which is a short circuit at DC).
    VoltageDefined(NodeId, NodeId),
    /// A capacitor: open at DC, but a finite impedance during a transient.
    Capacitive(NodeId, NodeId),
}

/// An element that contributes equations to the circuit.
///
/// The lifecycle is:
/// 1. [`branch_count`](Device::branch_count) and
///    [`internal_node_count`](Device::internal_node_count): how many extra unknowns
///    (branch currents, internal nodes) the device needs.
/// 2. [`setup`](Device::setup), called once: reserve matrix [`Slot`]s and remember the
///    rows of the device's nodes and branches.
/// 3. [`load`](Device::load), called on every Newton iteration: add Jacobian entries
///    and right-hand-side values. It takes `&self`, so loads can run in parallel later.
///
/// Nonlinear devices also implement [`linearize`](Device::linearize), called before
/// every `load`: it takes the device's controlling voltages from the iterate, limits
/// their change (SPICE's `pnjlim`), and stores the operating point `load` stamps.
/// [`converged`](Device::converged) then checks the device's own currents.
///
/// Devices with memory (capacitors, inductors) also take part in transient analysis:
/// they keep the history of their charge or flux, update it in
/// [`accept`](Device::accept) when a time point is accepted, and limit the time step
/// through [`truncation_step`](Device::truncation_step). Sources with waveforms report
/// their corners through [`next_breakpoint`](Device::next_breakpoint).
///
/// In an AC analysis the circuit is linearized around its operating point and solved
/// for phasors, `(G + jω·C)·x = b`. `G` is what `load` stamps at the operating point.
/// Devices that store charge or flux, and sources with an AC value, add `C` and `b`
/// in [`load_ac`](Device::load_ac). [`currents_ac`](Device::currents_ac) reports the
/// phasors of the device's currents.
pub trait Device: fmt::Debug + Send + Sync {
    /// The instance name as written in the netlist, such as `R1`.
    fn name(&self) -> &str;

    /// Reports how the device connects its terminals at DC.
    fn dc_edges(&self, out: &mut Vec<DcEdge>);

    /// Number of branch-current unknowns this device adds to the system.
    fn branch_count(&self) -> usize {
        0
    }

    /// Number of internal nodes this device adds, such as the node between a diode's
    /// junction and its series resistance. They are unknowns like any node, but are not
    /// reported in the results. [`SetupContext::internal_node`] gives their ids.
    fn internal_node_count(&self) -> usize {
        0
    }

    /// Reserves matrix slots. Called once before any analysis.
    ///
    /// A transient solves the parts of a circuit that do not affect each other
    /// separately, and finds them from what each device reserves here. A device that reads
    /// an unknown, or adds to the right-hand side of a row, without reserving an entry
    /// that involves it, must say so with [`SetupContext::uses`].
    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError>;

    /// Adds this device's contribution for the current Newton iterate.
    fn load(&self, ctx: &LoadContext<'_>, stamper: &mut Stamper<'_>);

    /// Whether the device's equations depend on the solution. Linear circuits are solved
    /// with a single factorization.
    fn is_nonlinear(&self) -> bool {
        false
    }

    /// Prepares a nonlinear device for the next [`load`](Device::load): reads its
    /// controlling voltages from `ctx.x` (as [`LoadContext::iteration`] says), limits
    /// their change since the previous iteration, and stores the operating point to
    /// linearize around. Returns `true` if a voltage was limited; the iteration then
    /// cannot count as converged. Called once per Newton iteration, before `load`.
    fn linearize(&mut self, _ctx: &LoadContext<'_>) -> bool {
        false
    }

    /// Whether the device's own currents have converged, for the new iterate in
    /// `ctx.x`: the current its linearization predicts there is close enough to the one
    /// at the operating point it was linearized around (SPICE's device convergence test).
    fn converged(&self, _ctx: &LoadContext<'_>) -> bool {
        true
    }

    /// Why the device's last linearization could not be used, if it could not, such as
    /// a behavioral formula that gave no finite value. When an analysis fails to
    /// converge, it reports this as the likely cause.
    fn failure(&self) -> Option<String> {
        None
    }

    /// Names of the currents this device reports, such as `I(R1)`.
    fn current_names(&self) -> Vec<String> {
        Vec::new()
    }

    /// Pushes the values of the currents named by
    /// [`current_names`](Device::current_names), in the same order.
    fn currents(&self, _ctx: &LoadContext<'_>, _out: &mut Vec<f64>) {}

    /// Gives access to an independent source's value, so a DC sweep can change it.
    fn as_source_mut(&mut self) -> Option<&mut dyn IndependentSource> {
        None
    }

    /// Gives access to a driver's waveform, so its [`Subsystem`](crate::Subsystem) can
    /// set it.
    fn as_driver_mut(&mut self) -> Option<&mut DigitalDriver> {
        None
    }

    /// Writes this device's initial conditions into the unknowns before a transient
    /// with `uic` starts, such as an inductor's `ic=` current into its branch current.
    /// Not called without `uic`, where `ic=` values do not apply (as in SPICE3).
    fn apply_initial_conditions(&self, _x: &mut [f64]) {}

    /// Commits a time point. Called once with the initial point of a transient
    /// ([`Mode::TransientOp`]) and then after every accepted step ([`Mode::Transient`]).
    fn accept(&mut self, _ctx: &LoadContext<'_>) {}

    /// The largest next time step, in seconds, that keeps this device's local truncation
    /// error within tolerance, given the step just solved in `ctx`. Only called in
    /// [`Mode::Transient`]. The result may depend on nothing but `ctx` and the history; the
    /// device may keep what it computes, for [`accept`](Device::accept) at the same point.
    fn truncation_step(&mut self, _ctx: &LoadContext<'_>) -> f64 {
        f64::INFINITY
    }

    /// The first time strictly after `time` where the device's stimulus has a corner,
    /// so a time step can end exactly there.
    fn next_breakpoint(&self, _time: f64) -> Option<f64> {
        None
    }

    /// Until when, from `time` on, the device's equations change only with the unknowns,
    /// the circuit's states and its own history: a source that is constant until its next
    /// corner gives that corner, one that never changes infinity. Until then, a part of the
    /// circuit at rest stays there and need not be solved. `time` itself, the default,
    /// says that they may change at once.
    ///
    /// A device that says infinity at time 0, before any analysis, is taken to have no
    /// [`next_breakpoint`](Device::next_breakpoint) either, and is not asked again.
    ///
    /// It must hold for [`linearize`](Device::linearize), [`load`](Device::load) and
    /// [`accept`](Device::accept) alike.
    fn steady_until(&self, time: f64) -> f64 {
        time
    }

    /// Whether the device does exactly the same again from the same start: its equations
    /// depend on nothing but the unknowns, the circuit's states, the waveform it follows (see
    /// [`steady_until`](Device::steady_until)) and the charges and fluxes it integrates,
    /// whose history [`accept`](Device::accept) starts anew at a [`Mode::TransientOp`]
    /// point. The waveform of a part of the circuit made of such devices can be kept and
    /// used again. A device with a memory of its own, such as a switch with hysteresis,
    /// says `false`, the default.
    fn is_repeatable(&self) -> bool {
        false
    }

    /// The largest step, in seconds, a transient may take while this device is in the
    /// circuit, for a stimulus that has no corners to stop at, such as a function
    /// generator's sine (see [`Waveform::max_step`](crate::waveform::Waveform::max_step)).
    /// The transient takes the smallest of its own and the devices' limits, at its
    /// start and again after [`Simulator::retune`](crate::Simulator::retune). `None`,
    /// the default, sets no limit.
    fn max_step(&self) -> Option<f64> {
        None
    }

    /// Adds what the device's small-signal model has beyond the conductances `load`
    /// stamps at the operating point: its capacitances and inductances (the matrix `C`
    /// of `(G + jω·C)·x = b`) and, for a source with an AC value, its stimulus `b`.
    /// Called once per AC analysis, after `linearize` and `load` at the operating
    /// point; it does not depend on the frequency.
    fn load_ac(&self, _ctx: &AcContext<'_>, _stamper: &mut AcStamper<'_>) {}

    /// Pushes the phasors of the currents named by
    /// [`current_names`](Device::current_names), in the same order, for the
    /// small-signal solution `x` at the angular frequency `omega` (rad/s). A device
    /// that pushes fewer has the rest reported as NaN.
    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        _omega: f64,
        _x: AcSolution<'_>,
        _out: &mut Vec<Complex64>,
    ) {
    }

    /// Reports the device's sources of noise at the operating point `ctx.op`, for a
    /// noise analysis (see [`Simulator::noise`](crate::Simulator::noise)). Called once
    /// per analysis, after `linearize` and `load` at that point. A device that reports
    /// none, the default, has no noise.
    fn noise(&self, _ctx: &AcContext<'_>, _sources: &mut NoiseSources) {}
}

/// An independent voltage or current source whose DC value can be swept.
pub trait IndependentSource {
    /// The DC value in volts or amperes.
    fn dc_value(&self) -> f64;
    /// Replaces the DC value.
    fn set_dc_value(&mut self, value: f64);
    /// Whether the source imposes a voltage or a current.
    fn quantity(&self) -> SignalKind;
    /// What one volt or one ampere of the source adds to the right-hand side of the
    /// circuit's equations: rows (`None` for ground) and values.
    fn unit_stimulus(&self) -> Vec<(Option<usize>, f64)>;
    /// Adds points to its PWL waveform while a transient is at `now` (see
    /// [`PiecewiseLinear::append`](crate::waveform::PiecewiseLinear::append)).
    fn append_waveform(&mut self, now: f64, points: &[(f64, f64)]) -> Result<(), String>;
    /// Sets its function generator to `settings` after `now` (see
    /// [`Function::retune`](crate::waveform::Function::retune)). Returns whether
    /// anything changed.
    fn retune(&mut self, now: f64, settings: &FunctionSettings) -> Result<bool, String>;
    /// Takes back the points added with [`IndependentSource::append_waveform`] and the
    /// changes made with [`IndependentSource::retune`]: each analysis starts with the
    /// waveform the circuit was built with.
    fn restore_waveform(&mut self);
}

/// What a device can see and reserve during [`Device::setup`].
#[derive(Debug)]
pub struct SetupContext<'a> {
    pub(crate) own_branches: Range<usize>,
    pub(crate) own_nodes: Range<usize>,
    pub(crate) branch_lookup: &'a HashMap<String, usize>,
    pub(crate) state_lookup: &'a HashMap<String, usize>,
    pub(crate) pattern: &'a mut PatternBuilder,
}

impl SetupContext<'_> {
    /// Row of this device's `k`-th branch-current unknown.
    ///
    /// # Panics
    /// If `k` is not below the device's [`Device::branch_count`].
    pub fn branch(&self, k: usize) -> usize {
        assert!(
            k < self.own_branches.len(),
            "device asked for branch {k} but declared only {}",
            self.own_branches.len()
        );
        self.own_branches.start + k
    }

    /// Id of this device's `k`-th internal node.
    ///
    /// # Panics
    /// If `k` is not below the device's [`Device::internal_node_count`].
    pub fn internal_node(&self, k: usize) -> NodeId {
        assert!(
            k < self.own_nodes.len(),
            "device asked for internal node {k} but declared only {}",
            self.own_nodes.len()
        );
        NodeId::from_index(self.own_nodes.start + k)
    }

    /// Row of the first branch current of another device, such as the voltage source
    /// that controls a current-controlled source. `None` if the device does not exist or
    /// has no branch current.
    pub fn branch_of(&self, device: &str) -> Option<usize> {
        self.branch_lookup
            .get(&device.to_ascii_lowercase())
            .copied()
    }

    /// Index of the state variable `name` (case-insensitive) in
    /// [`LoadContext::states`]. `None` if the circuit has no such state.
    pub fn state(&self, name: &str) -> Option<usize> {
        let state = self.state_lookup.get(&name.to_ascii_lowercase()).copied();
        self.pattern.reads_state(state);
        state
    }

    /// Reserves the matrix entry at (`row`, `col`). Returns [`Slot::NONE`] if either is
    /// ground (`None`). Reserving the same entry twice returns the same slot.
    pub fn slot(&mut self, row: Option<usize>, col: Option<usize>) -> Slot {
        self.pattern.slot(row, col)
    }

    /// Says that the device uses the unknown in `row`, or its equation, without reserving
    /// an entry for it: it reads the unknown (the control of a switch with a state), or adds
    /// only to the right-hand side (a current source). Ground (`None`) is ignored.
    pub fn uses(&mut self, row: Option<usize>) {
        self.pattern.uses(row);
    }

    /// Reserves the four entries a conductance between `p` and `n` needs, in the order
    /// expected by [`Stamper::conductance`]: (p,p), (p,n), (n,p), (n,n).
    pub fn conductance_slots(&mut self, p: NodeId, n: NodeId) -> [Slot; 4] {
        let (p, n) = (p.row(), n.row());
        [
            self.slot(p, p),
            self.slot(p, n),
            self.slot(n, p),
            self.slot(n, n),
        ]
    }
}

/// Read-only view of the current values of all unknowns.
#[derive(Debug, Clone, Copy)]
pub struct Solution<'a> {
    values: &'a [f64],
}

impl<'a> Solution<'a> {
    /// Wraps a vector of unknowns: node voltages first, then branch currents.
    pub fn new(values: &'a [f64]) -> Self {
        Self { values }
    }

    /// Voltage of a node; ground is always 0 V.
    pub fn voltage(&self, node: NodeId) -> f64 {
        node.row().map_or(0.0, |r| self.values[r])
    }

    /// Value of the unknown in row `index`.
    pub fn unknown(&self, index: usize) -> f64 {
        self.values[index]
    }
}

/// Read-only view of the phasors of all unknowns in an AC analysis.
#[derive(Debug, Clone, Copy)]
pub struct AcSolution<'a> {
    values: &'a [Complex64],
}

impl<'a> AcSolution<'a> {
    /// Wraps a vector of unknowns: node voltages first, then branch currents.
    pub fn new(values: &'a [Complex64]) -> Self {
        Self { values }
    }

    /// Voltage of a node; ground is always 0 V.
    pub fn voltage(&self, node: NodeId) -> Complex64 {
        node.row()
            .map_or(Complex64::new(0.0, 0.0), |r| self.values[r])
    }

    /// Value of the unknown in row `index`.
    pub fn unknown(&self, index: usize) -> Complex64 {
        self.values[index]
    }
}

/// What a device needs to build its small-signal model: the operating point the
/// circuit is linearized around.
#[derive(Debug, Clone, Copy)]
pub struct AcContext<'a> {
    /// The DC operating point.
    pub op: Solution<'a>,
    /// Minimum conductance nonlinear devices add across their junctions, in siemens.
    pub gmin: f64,
    /// The state variables at the operating point; an AC analysis does not change them.
    pub states: &'a [f64],
}

/// Write access to the reactive matrix `C` and the stimulus `b` of the small-signal
/// equations `(G + jω·C)·x = b`, during [`Device::load_ac`].
#[derive(Debug)]
pub struct AcStamper<'a> {
    reactive: &'a mut [f64],
    rhs: &'a mut [Complex64],
}

impl<'a> AcStamper<'a> {
    pub(crate) fn new(reactive: &'a mut [f64], rhs: &'a mut [Complex64]) -> Self {
        Self { reactive, rhs }
    }

    /// Adds `value` to an entry of `C`: the derivative of a charge (or flux) with
    /// respect to an unknown, in the equation of the slot's row. Writes to
    /// [`Slot::NONE`] are ignored.
    #[inline]
    pub fn add(&mut self, slot: Slot, value: f64) {
        if let Some(i) = slot.index() {
            self.reactive[i] += value;
        }
    }

    /// Stamps a capacitance `c` between two nodes, using the slots from
    /// [`SetupContext::conductance_slots`].
    #[inline]
    pub fn capacitance(&mut self, slots: &[Slot; 4], c: f64) {
        self.add(slots[0], c);
        self.add(slots[1], -c);
        self.add(slots[2], -c);
        self.add(slots[3], c);
    }

    /// Adds a phasor to the stimulus of `row`. Ground (`None`) is ignored.
    #[inline]
    pub fn add_rhs(&mut self, row: Option<usize>, value: Complex64) {
        if let Some(i) = row {
            self.rhs[i] += value;
        }
    }
}

/// Which kind of solution is being computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A DC analysis (`.op`, `.dc`): capacitors are open, inductors short, sources use
    /// their DC value.
    Dc,
    /// The initial point of a transient. Without `uic` it is a DC solution like
    /// [`Mode::Dc`], but sources use their waveform at t = 0 and `.ic` node voltages are
    /// held. With `uic` nothing is solved: the transient starts from the initial
    /// conditions, including the devices' `ic=` values, which apply only then.
    TransientOp {
        /// Whether the transient uses initial conditions (`uic`) instead of a solve.
        uic: bool,
    },
    /// A time step of a transient analysis.
    Transient,
}

/// How a Newton iteration starts, which decides how nonlinear devices take their
/// controlling voltages from [`LoadContext::x`] in [`Device::linearize`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Iteration {
    /// The first iteration of a solve from scratch: the iterate holds no solution yet,
    /// so each junction starts from its critical voltage instead (or 0 V if the device
    /// is marked `off`), as in SPICE's `MODEINITJCT`.
    Junction,
    /// The first iteration from a solution (the previous time point, sweep point or
    /// stepping stage): the voltages are taken from the iterate as they are.
    FromSolution,
    /// Any later iteration: the change since the previous iteration is limited.
    Next,
}

/// Everything a device needs to compute its stamps.
#[derive(Debug, Clone, Copy)]
pub struct LoadContext<'a> {
    /// The current Newton iterate.
    pub x: Solution<'a>,
    /// How this Newton iteration started.
    pub iteration: Iteration,
    /// Multiplier for independent sources, below 1.0 during source stepping.
    pub source_scale: f64,
    /// Minimum conductance nonlinear devices add across their junctions, in siemens.
    pub gmin: f64,
    /// Relative convergence tolerance, for devices' own convergence tests.
    pub reltol: f64,
    /// Absolute current tolerance in amperes, for devices' own convergence tests.
    pub abstol: f64,
    /// What is being solved.
    pub mode: Mode,
    /// Whether independent sources have their DC values even in [`Mode::Transient`]: a
    /// pseudo-transient then looks for the operating point of a DC analysis.
    pub dc_sources: bool,
    /// Simulation time in seconds: 0 outside transient steps.
    pub time: f64,
    /// The integration formula of the current step; `Some` only in [`Mode::Transient`].
    pub integration: Option<&'a Integration>,
    /// The values of the circuit's state variables (see [`crate::events`]), in the
    /// order of [`Circuit::states`](crate::Circuit::states). They change only at
    /// events, never during a Newton iteration.
    pub states: &'a [f64],
}

/// Write access to the matrix values and right-hand side during [`Device::load`].
#[derive(Debug)]
pub struct Stamper<'a> {
    values: &'a mut [f64],
    rhs: &'a mut [f64],
}

impl<'a> Stamper<'a> {
    pub(crate) fn new(values: &'a mut [f64], rhs: &'a mut [f64]) -> Self {
        Self { values, rhs }
    }

    /// Adds `value` to a reserved matrix entry. Writes to [`Slot::NONE`] are ignored.
    #[inline]
    pub fn add(&mut self, slot: Slot, value: f64) {
        if let Some(i) = slot.index() {
            self.values[i] += value;
        }
    }

    /// Adds `value` to the right-hand side of `row`. Ground (`None`) is ignored.
    #[inline]
    pub fn add_rhs(&mut self, row: Option<usize>, value: f64) {
        if let Some(i) = row {
            self.rhs[i] += value;
        }
    }

    /// Stamps a conductance `g` between two nodes, using the slots from
    /// [`SetupContext::conductance_slots`].
    #[inline]
    pub fn conductance(&mut self, slots: &[Slot; 4], g: f64) {
        self.add(slots[0], g);
        self.add(slots[1], -g);
        self.add(slots[2], -g);
        self.add(slots[3], g);
    }
}
