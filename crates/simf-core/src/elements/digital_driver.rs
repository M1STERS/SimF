use super::{Capacitor, finite};
use crate::subsystem::Segment;
use crate::{
    AcContext, AcSolution, AcStamper, Complex64, DcEdge, Device, LoadContext, Mode, NodeId,
    SetupContext, SimError, Slot, Stamper,
};

/// The past edges an output keeps, at least: a change may be dated a little before the last
/// time point. Up to twice as many wait to be forgotten together.
const EDGES_KEPT: usize = 32;

/// The outputs of an event-driven part on analog nodes, against its common terminal
/// `com`: on each, a level that changes in time behind a conductance, from `com` to the
/// output's node, and optionally a capacitance across them.
///
/// Each output's waveform is a sequence of [`Segment`]s that the part's
/// [`Subsystem`](crate::Subsystem) sets as it changes. Before the first one it drives
/// nothing.
///
/// A driver **supplied by** a node ([`supplied_by`](Self::supplied_by)) is a CMOS
/// output stage instead: its levels are fractions r of the supply, 0 for low and 1 for
/// high, and the output connects to the supply through g·r and to the common through
/// g·(1 − r). Its levels follow the supply at every moment, and the load's current
/// flows through the supply.
///
/// It reports the currents into its terminals when it is given their names
/// ([`report_currents`](Self::report_currents)): each output's, the capacitance
/// included, and the common's, which is what the outputs give out.
#[derive(Debug, Clone)]
pub struct DigitalDriver {
    name: String,
    com: NodeId,
    /// The supply of a CMOS output stage, if it is one.
    supply: Option<NodeId>,
    outputs: Vec<Output>,
    /// The names of the currents it reports: each output's, then the common's.
    currents: Option<(Vec<String>, String)>,
}

/// One output of a [`DigitalDriver`].
#[derive(Debug, Clone)]
struct Output {
    node: NodeId,
    /// The conductance from the node to the common.
    slots: [Slot; 4],
    /// The conductance from the node to the supply, with one.
    supply_slots: [Slot; 4],
    segments: Vec<Segment>,
    capacitor: Option<Capacitor>,
}

impl Output {
    /// The segment that holds at `time`: the last one to start at or before it, or the
    /// first one.
    fn segment(&self, time: f64) -> Option<&Segment> {
        // Nearly always the last one.
        if let Some(last) = self.segments.last()
            && last.start <= time
        {
            return Some(last);
        }
        let k = self.segments.partition_point(|s| s.start <= time);
        self.segments.get(k.saturating_sub(1))
    }
}

impl DigitalDriver {
    /// A driver against `com`, with no outputs yet.
    pub fn new(name: impl Into<String>, com: NodeId) -> Self {
        Self {
            name: name.into(),
            com,
            supply: None,
            outputs: Vec::new(),
            currents: None,
        }
    }

    /// Makes it a CMOS output stage supplied by `supply`: see the type's documentation.
    pub fn supplied_by(mut self, supply: NodeId) -> Self {
        self.supply = Some(supply);
        self
    }

    /// Adds an output on `node`, with a capacitance of `farads` from it to the common
    /// (none if 0), which the level charges through its conductance. Returns its index.
    pub fn add_output(&mut self, node: NodeId, farads: f64) -> Result<usize, SimError> {
        let farads = finite(&self.name, "the output capacitance", farads)?;
        let capacitor = if farads == 0.0 {
            None
        } else {
            Some(Capacitor::new(self.name.clone(), node, self.com, farads)?)
        };
        self.outputs.push(Output {
            node,
            slots: [Slot::NONE; 4],
            supply_slots: [Slot::NONE; 4],
            segments: Vec::new(),
            capacitor,
        });
        Ok(self.outputs.len() - 1)
    }

    /// How many outputs it has.
    pub fn outputs(&self) -> usize {
        self.outputs.len()
    }

    /// Reports the current into each output, under `outputs[k]` for output `k`, and
    /// the current into the common, under `common`.
    ///
    /// # Panics
    /// If `outputs` does not name every output, or if the driver has a supply, whose
    /// current it does not report.
    pub fn report_currents(&mut self, outputs: Vec<String>, common: impl Into<String>) {
        assert!(
            self.supply.is_none(),
            "`{}` has a supply: its currents are not reported",
            self.name
        );
        assert_eq!(
            outputs.len(),
            self.outputs.len(),
            "a name for the current of each output of `{}`",
            self.name
        );
        self.currents = Some((outputs, common.into()));
    }

    /// Sets the waveform of output `output` from `segment.start` on: it replaces the
    /// segments that start at the same time or later. Returns whether the output jumps
    /// there: its level or its conductance changes at once, or it starts to drive.
    pub fn push(&mut self, output: usize, segment: Segment) -> bool {
        let segments = &mut self.outputs[output].segments;
        let keep = segments.partition_point(|s| s.start < segment.start);
        segments.truncate(keep);
        let at = segment.start;
        let differ = |a: f64, b: f64| (a - b).abs() > 1e-12 * a.abs().max(b.abs()).max(1.0);
        let jumps = segments.last().is_none_or(|before| {
            differ(before.level(at), segment.level(at))
                || differ(before.conductance, segment.conductance)
        });
        segments.push(segment);
        jumps
    }

    /// The level output `output` drives at `time` (volts, from `com` to its node), and
    /// the conductance behind it.
    pub fn drive(&self, output: usize, time: f64) -> Option<(f64, f64)> {
        self.outputs[output]
            .segment(time)
            .map(|s| (s.level(time), s.conductance))
    }

    /// The segment output `output` follows at `time`.
    pub(crate) fn segment(&self, output: usize, time: f64) -> Option<&Segment> {
        self.outputs[output].segment(time)
    }

    // One output at a time: outputs share only the driver's supply and common, so where
    // sources fix those, each belongs to its own part of the circuit.

    /// The matrix entries of output `output`.
    pub(crate) fn output_entries(&self, output: usize) -> Vec<usize> {
        // Its capacitance is between the same nodes as its conductance.
        let output = &self.outputs[output];
        let mut entries: Vec<usize> = output
            .slots
            .iter()
            .chain(&output.supply_slots)
            .filter_map(|slot| slot.index())
            .collect();
        entries.sort_unstable();
        entries.dedup();
        entries
    }

    /// [`Device::load`] of output `output`.
    pub(crate) fn load_output(&self, output: usize, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        let output = &self.outputs[output];
        if let Some(segment) = output.segment(ctx.time) {
            let g = segment.conductance;
            if self.supply.is_some() {
                // A CMOS stage: g·r to the supply, g·(1 − r) to the common.
                // Most drive one side only: a conductance of 0 adds nothing.
                let r = segment.level(ctx.time);
                let (low, high) = (g * (1.0 - r), g * r);
                if low != 0.0 {
                    s.conductance(&output.slots, low);
                }
                if high != 0.0 {
                    s.conductance(&output.supply_slots, high);
                }
            } else {
                // A level behind a conductance: its Norton equivalent, a current
                // g·level from com into the output's node.
                let current = g * segment.level(ctx.time) * ctx.source_scale;
                s.conductance(&output.slots, g);
                s.add_rhs(output.node.row(), current);
                s.add_rhs(self.com.row(), -current);
            }
        }
        if let Some(capacitor) = &output.capacitor {
            capacitor.load(ctx, s);
        }
    }

    /// [`Device::accept`] of output `output`.
    pub(crate) fn accept_output(&mut self, output: usize, ctx: &LoadContext<'_>) {
        let output = &mut self.outputs[output];
        if let Some(capacitor) = &mut output.capacitor {
            capacitor.accept(ctx);
        }
        // The time never goes back: a long run would keep every edge there was.
        if ctx.mode == Mode::Transient && output.segments.len() >= 2 * EDGES_KEPT {
            let past = output.segments.partition_point(|s| s.start <= ctx.time);
            output.segments.drain(..past.saturating_sub(EDGES_KEPT));
        }
    }

    /// [`Device::truncation_step`] of output `output`.
    pub(crate) fn output_truncation_step(&mut self, output: usize, ctx: &LoadContext<'_>) -> f64 {
        let capacitor = self.outputs[output].capacitor.as_mut();
        capacitor.map_or(f64::INFINITY, |c| c.truncation_step(ctx))
    }

    /// [`Device::steady_until`] of output `output`.
    pub(crate) fn output_steady_until(&self, output: usize, time: f64) -> f64 {
        let segments = &self.outputs[output].segments;
        let started = segments.partition_point(|s| s.start <= time);
        let next = segments.get(started).map_or(f64::INFINITY, |s| s.start);
        match started.checked_sub(1).map(|k| &segments[k]) {
            Some(now) if now.level(time) != now.to => time,
            _ => next,
        }
    }
}

impl Device for DigitalDriver {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        for output in &self.outputs {
            out.push(DcEdge::Conductive(output.node, self.com));
            if let Some(supply) = self.supply {
                out.push(DcEdge::Conductive(output.node, supply));
            }
        }
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        for output in &mut self.outputs {
            output.slots = ctx.conductance_slots(output.node, self.com);
            if let Some(supply) = self.supply {
                output.supply_slots = ctx.conductance_slots(output.node, supply);
            }
            if let Some(capacitor) = &mut output.capacitor {
                capacitor.setup(ctx)?;
            }
        }
        Ok(())
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        for output in 0..self.outputs.len() {
            self.load_output(output, ctx, s);
        }
    }

    fn current_names(&self) -> Vec<String> {
        self.currents
            .iter()
            .flat_map(|(outputs, common)| outputs.iter().chain([common]).cloned())
            .collect()
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        if self.currents.is_none() {
            return;
        }
        let mut total = 0.0;
        let mut charging = Vec::with_capacity(1);
        for output in &self.outputs {
            // Into the output: through the conductance, from the node down to the level,
            // and into the capacitance.
            let mut current = output.segment(ctx.time).map_or(0.0, |segment| {
                let v = ctx.x.voltage(output.node) - ctx.x.voltage(self.com);
                segment.conductance * (v - segment.level(ctx.time) * ctx.source_scale)
            });
            if let Some(capacitor) = &output.capacitor {
                charging.clear();
                capacitor.currents(ctx, &mut charging);
                current += charging[0];
            }
            total += current;
            out.push(current);
        }
        out.push(-total);
    }

    fn accept(&mut self, ctx: &LoadContext<'_>) {
        for output in 0..self.outputs.len() {
            self.accept_output(output, ctx);
        }
    }

    fn truncation_step(&mut self, ctx: &LoadContext<'_>) -> f64 {
        (0..self.outputs.len())
            .map(|output| self.output_truncation_step(output, ctx))
            .fold(f64::INFINITY, f64::min)
    }

    fn next_breakpoint(&self, time: f64) -> Option<f64> {
        self.outputs
            .iter()
            .filter_map(|output| {
                let segments = &output.segments;
                // Nearly always the last one holds, with nothing after it.
                let last = segments.last()?;
                if last.start <= time {
                    return last.end().filter(|&end| end > time);
                }
                let k = segments.partition_point(|s| s.start <= time);
                let current_end = k
                    .checked_sub(1)
                    .and_then(|i| segments[i].end())
                    .filter(|&end| end > time);
                let next_start = segments.get(k).map(|s| s.start);
                match (current_end, next_start) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                }
            })
            .reduce(f64::min)
    }

    fn load_ac(&self, ctx: &AcContext<'_>, s: &mut AcStamper<'_>) {
        for output in &self.outputs {
            if let Some(capacitor) = &output.capacitor {
                capacitor.load_ac(ctx, s);
            }
        }
    }

    fn currents_ac(
        &self,
        ctx: &AcContext<'_>,
        omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        if self.currents.is_none() {
            return;
        }
        let mut total = Complex64::new(0.0, 0.0);
        let mut charging = Vec::with_capacity(1);
        for output in &self.outputs {
            // The level is constant at the operating point, where every waveform is
            // constant from time 0: only the conductance carries a small signal.
            let g = output.segment(0.0).map_or(0.0, |s| s.conductance);
            let mut current = (x.voltage(output.node) - x.voltage(self.com)) * g;
            if let Some(capacitor) = &output.capacitor {
                charging.clear();
                capacitor.currents_ac(ctx, omega, x, &mut charging);
                current += charging[0];
            }
            total += current;
            out.push(current);
        }
        out.push(-total);
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, time: f64) -> f64 {
        (0..self.outputs.len())
            .map(|output| self.output_steady_until(output, time))
            .fold(f64::INFINITY, f64::min)
    }

    fn as_driver_mut(&mut self) -> Option<&mut DigitalDriver> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Iteration, Solution};

    /// A driver that has switched every microsecond up to `count` µs, accepted at each.
    fn switched(count: usize) -> DigitalDriver {
        let mut driver = DigitalDriver::new("U1", NodeId::GROUND);
        driver.add_output(NodeId::GROUND, 0.0).unwrap();
        for k in 0..count {
            let time = k as f64 * 1e-6;
            driver.push(0, edge(k));
            driver.accept(&at(Mode::Transient, time));
            // What it drives now, and drove at each of the last edges.
            for past in k.saturating_sub(EDGES_KEPT - 1)..=k {
                let level = (past % 2) as f64;
                assert_eq!(driver.drive(0, edge(past).start), Some((level, 0.01)));
            }
        }
        driver
    }

    fn edge(k: usize) -> Segment {
        Segment {
            start: k as f64 * 1e-6,
            ..Segment::constant((k % 2) as f64, 0.01)
        }
    }

    fn at(mode: Mode, time: f64) -> LoadContext<'static> {
        LoadContext {
            x: Solution::new(&[]),
            iteration: Iteration::Next,
            source_scale: 1.0,
            gmin: 1e-12,
            reltol: 1e-3,
            abstol: 1e-12,
            mode,
            dc_sources: false,
            time,
            integration: None,
            states: &[],
        }
    }

    #[test]
    fn a_long_run_does_not_keep_every_edge() {
        let mut driver = switched(10_000);
        assert!(driver.outputs[0].segments.len() <= 2 * EDGES_KEPT);
        // It drives what the last ones say, and a change dated a little before the
        // time point accepted last still finds what it replaces.
        let last = 9_999;
        assert_eq!(driver.drive(0, 1.0), Some((1.0, 0.01)));
        assert_eq!(
            driver.drive(0, (last as f64 - 0.5) * 1e-6),
            Some((0.0, 0.01))
        );
        let as_before = Segment {
            start: edge(last - 1).start,
            ..edge(last - 2)
        };
        assert!(!driver.push(0, as_before));
        // What is still to come stays.
        driver.push(0, edge(last + 5));
        driver.push(0, edge(last + 6));
        driver.accept(&at(Mode::Transient, last as f64 * 1e-6));
        assert_eq!(
            driver.next_breakpoint(last as f64 * 1e-6),
            Some(edge(last + 5).start)
        );
    }

    #[test]
    fn the_end_of_a_ramp_is_a_corner() {
        let mut driver = DigitalDriver::new("U1", NodeId::GROUND);
        driver.add_output(NodeId::GROUND, 0.0).unwrap();
        let ramp = Segment {
            start: 1.0,
            to: 5.0,
            duration: 0.5,
            ..Segment::constant(0.0, 0.01)
        };
        driver.push(0, ramp);
        assert_eq!(driver.next_breakpoint(0.0), Some(1.0));
        assert_eq!(driver.next_breakpoint(1.0), Some(1.5));
        assert_eq!(driver.next_breakpoint(1.25), Some(1.5));
        assert_eq!(driver.next_breakpoint(1.5), None);
        // Cut short by another segment, it ends there.
        driver.push(0, edge(1_200_000));
        assert_eq!(driver.next_breakpoint(1.0), Some(1.2));
    }

    #[test]
    fn an_output_is_steady_until_its_next_change() {
        let mut driver = DigitalDriver::new("U1", NodeId::GROUND);
        driver.add_output(NodeId::GROUND, 0.0).unwrap();
        let steady = |driver: &DigitalDriver, time| driver.output_steady_until(0, time);
        assert_eq!(steady(&driver, 0.0), f64::INFINITY);
        driver.push(0, Segment::constant(0.0, 0.01));
        assert_eq!(steady(&driver, 0.5), f64::INFINITY);
        // A ramp from 1 to 1.5 s, then an exponential from 2 s on.
        let ramp = Segment {
            start: 1.0,
            to: 5.0,
            duration: 0.5,
            ..Segment::constant(0.0, 0.01)
        };
        driver.push(0, ramp);
        let falling = Segment {
            start: 2.0,
            to: 0.0,
            tau: 0.1,
            ..Segment::constant(5.0, 0.01)
        };
        driver.push(0, falling);
        for (time, until) in [
            (0.5, 1.0),
            (1.0, 1.0),
            (1.25, 1.25),
            (1.5, 2.0),
            (2.0, 2.0),
            (3.0, 3.0),
        ] {
            assert_eq!(steady(&driver, time), until, "at {time}");
            assert_eq!(driver.steady_until(time), until, "at {time}");
        }
    }

    #[test]
    fn a_dc_point_forgets_no_edge() {
        let mut driver = DigitalDriver::new("U1", NodeId::GROUND);
        driver.add_output(NodeId::GROUND, 0.0).unwrap();
        for k in 0..1000 {
            driver.push(0, edge(k));
        }
        driver.accept(&at(Mode::Dc, 1.0));
        assert_eq!(driver.outputs[0].segments.len(), 1000);
    }
}
