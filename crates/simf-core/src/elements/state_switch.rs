//! A switch controlled by state variables.

use std::sync::Mutex;

use super::{Quantity, finite};
use crate::events::FormulaScratch;
use crate::{
    AcContext, AcSolution, Complex64, DcEdge, Device, Formula, LoadContext, NodeId, NoiseSources,
    SetupContext, SimError, Slot, Stamper,
};

/// A switch between two nodes that is closed while a formula of state variables is
/// true (above 0.5): a resistance `ron` when closed, `roff` when open.
///
/// Its formula may read only state variables (and constants), so the switch changes
/// only at events, never during a Newton iteration: between events it is a linear
/// resistor, and Newton never meets its discontinuity.
#[derive(Debug)]
pub struct StateSwitch {
    name: String,
    p: NodeId,
    n: NodeId,
    closed: Formula,
    ron: f64,
    roff: f64,
    slots: [Slot; 4],
    scratch: Mutex<FormulaScratch>,
}

impl StateSwitch {
    /// A switch between `p` and `n`, closed while `closed` is above 0.5.
    pub fn new(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        closed: Formula,
        ron: f64,
        roff: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let ron = finite(&name, "ron", ron)?;
        let roff = finite(&name, "roff", roff)?;
        let invalid = |reason: String| SimError::InvalidParameter {
            device: name.clone(),
            reason,
        };
        if ron <= 0.0 || roff <= 0.0 {
            return Err(invalid(format!(
                "ron and roff must be positive, got {ron} and {roff}"
            )));
        }
        let other = closed.quantities().iter().find_map(|q| match q {
            Quantity::Voltage(_) => Some("a node voltage".to_string()),
            Quantity::Current(device) => Some(format!("`I({device})`")),
            Quantity::Time => Some("`time`".to_string()),
            Quantity::State(_) => None,
        });
        if let Some(other) = other {
            return Err(invalid(format!(
                "its formula reads {other}, but it may read only state variables, so that \
                 the switch changes only at events"
            )));
        }
        Ok(Self {
            name,
            p,
            n,
            closed,
            ron,
            roff,
            slots: [Slot::NONE; 4],
            scratch: Mutex::new(FormulaScratch::default()),
        })
    }

    /// The switch's resistance with the state variables `states`.
    fn resistance(&self, states: &[f64]) -> f64 {
        let mut scratch = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        if self.closed.value(&[], 0.0, states, &mut scratch) > 0.5 {
            self.ron
        } else {
            self.roff
        }
    }
}

impl Device for StateSwitch {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        out.push(DcEdge::Conductive(self.p, self.n));
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        self.closed
            .resolve(|_| None, |state| ctx.state(state))
            .map_err(|reason| SimError::InvalidParameter {
                device: self.name.clone(),
                reason,
            })?;
        self.slots = ctx.conductance_slots(self.p, self.n);
        Ok(())
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        s.conductance(&self.slots, 1.0 / self.resistance(ctx.states));
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        let volts = ctx.x.voltage(self.p) - ctx.x.voltage(self.n);
        out.push(volts / self.resistance(ctx.states));
    }

    fn currents_ac(
        &self,
        ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        out.push((x.voltage(self.p) - x.voltage(self.n)) / self.resistance(ctx.states));
    }

    fn noise(&self, ctx: &AcContext<'_>, sources: &mut NoiseSources) {
        sources.thermal(self.p, self.n, 1.0 / self.resistance(ctx.states));
    }
}
