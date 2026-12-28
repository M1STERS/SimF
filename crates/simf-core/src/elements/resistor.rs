use super::finite;
use crate::{
    AcContext, AcSolution, Complex64, DcEdge, Device, LoadContext, NodeId, NoiseSources,
    SetupContext, SimError, Slot, Stamper,
};

/// An ideal linear resistor (`R`).
#[derive(Debug, Clone)]
pub struct Resistor {
    name: String,
    p: NodeId,
    n: NodeId,
    resistance: f64,
    slots: [Slot; 4],
}

impl Resistor {
    /// Creates a resistor of `resistance` ohms between `p` and `n`. Negative values are
    /// allowed; zero is not, because it would need a branch current (use a 0 V source).
    pub fn new(
        name: impl Into<String>,
        p: NodeId,
        n: NodeId,
        resistance: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let resistance = finite(&name, "resistance", resistance)?;
        if resistance == 0.0 {
            return Err(SimError::InvalidParameter {
                device: name,
                reason: "resistance must not be zero; use a 0 V voltage source for a short circuit"
                    .into(),
            });
        }
        Ok(Self {
            name,
            p,
            n,
            resistance,
            slots: [Slot::NONE; 4],
        })
    }

    /// Resistance in ohms.
    pub fn resistance(&self) -> f64 {
        self.resistance
    }
}

impl Device for Resistor {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        out.push(DcEdge::Conductive(self.p, self.n));
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        self.slots = ctx.conductance_slots(self.p, self.n);
        Ok(())
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, _ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        s.conductance(&self.slots, 1.0 / self.resistance);
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push((ctx.x.voltage(self.p) - ctx.x.voltage(self.n)) / self.resistance);
    }

    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        out.push((x.voltage(self.p) - x.voltage(self.n)) / self.resistance);
    }

    fn noise(&self, _ctx: &AcContext<'_>, sources: &mut NoiseSources) {
        sources.thermal(self.p, self.n, 1.0 / self.resistance);
    }
}
