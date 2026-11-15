use super::{Capacitor, finite};
use crate::subsystem::Segment;
use crate::{
    AcContext, AcSolution, AcStamper, Complex64, DcEdge, Device, LoadContext, NodeId, SetupContext,
    SimError, Slot, Stamper,
};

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
        for output in &self.outputs {
            if let Some(segment) = output.segment(ctx.time) {
                let g = segment.conductance;
                if self.supply.is_some() {
                    // A CMOS stage: g·r to the supply, g·(1 − r) to the common.
                    let r = segment.level(ctx.time);
                    s.conductance(&output.slots, g * (1.0 - r));
                    s.conductance(&output.supply_slots, g * r);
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
        for output in &mut self.outputs {
            if let Some(capacitor) = &mut output.capacitor {
                capacitor.accept(ctx);
            }
        }
    }

    fn truncation_step(&self, ctx: &LoadContext<'_>) -> f64 {
        self.outputs
            .iter()
            .filter_map(|o| o.capacitor.as_ref())
            .map(|c| c.truncation_step(ctx))
            .fold(f64::INFINITY, f64::min)
    }

    fn next_breakpoint(&self, time: f64) -> Option<f64> {
        self.outputs
            .iter()
            .filter_map(|output| {
                let segments = &output.segments;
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

    fn as_driver_mut(&mut self) -> Option<&mut DigitalDriver> {
        Some(self)
    }
}
