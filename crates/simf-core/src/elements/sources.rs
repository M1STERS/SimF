use super::{VoltageBranch, finite};
use crate::{
    DcEdge, Device, IndependentSource, LoadContext, NodeId, SetupContext, SignalKind, SimError,
    Stamper,
};

/// An ideal independent voltage source (`V`): `V(p) - V(n) = value`.
#[derive(Debug, Clone)]
pub struct VoltageSource {
    name: String,
    p: NodeId,
    n: NodeId,
    dc: f64,
    branch: VoltageBranch,
}

impl VoltageSource {
    /// Creates a DC voltage source of `dc` volts.
    pub fn new(name: impl Into<String>, p: NodeId, n: NodeId, dc: f64) -> Result<Self, SimError> {
        let name = name.into();
        let dc = finite(&name, "voltage", dc)?;
        Ok(Self {
            name,
            p,
            n,
            dc,
            branch: VoltageBranch::UNSET,
        })
    }
}

impl Device for VoltageSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        out.push(DcEdge::VoltageDefined(self.p, self.n));
    }

    fn branch_count(&self) -> usize {
        1
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        self.branch = VoltageBranch::setup(ctx, self.p, self.n);
        Ok(())
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        self.branch.stamp(s);
        s.add_rhs(Some(self.branch.k), self.dc * ctx.source_scale);
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(ctx.x.unknown(self.branch.k));
    }

    fn as_source_mut(&mut self) -> Option<&mut dyn IndependentSource> {
        Some(self)
    }
}

impl IndependentSource for VoltageSource {
    fn dc_value(&self) -> f64 {
        self.dc
    }

    fn set_dc_value(&mut self, value: f64) {
        self.dc = value;
    }

    fn quantity(&self) -> SignalKind {
        SignalKind::Voltage
    }
}

/// An ideal independent current source (`I`). A positive value flows from `p`, through
/// the source, to `n`, so it pushes current into node `n`.
#[derive(Debug, Clone)]
pub struct CurrentSource {
    name: String,
    p: NodeId,
    n: NodeId,
    dc: f64,
}

impl CurrentSource {
    /// Creates a DC current source of `dc` amperes.
    pub fn new(name: impl Into<String>, p: NodeId, n: NodeId, dc: f64) -> Result<Self, SimError> {
        let name = name.into();
        let dc = finite(&name, "current", dc)?;
        Ok(Self { name, p, n, dc })
    }
}

impl Device for CurrentSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, _out: &mut Vec<DcEdge>) {
        // An ideal current source has infinite impedance: no DC path.
    }

    fn setup(&mut self, _ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        Ok(())
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        let i = self.dc * ctx.source_scale;
        s.add_rhs(self.p.row(), -i);
        s.add_rhs(self.n.row(), i);
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(self.dc * ctx.source_scale);
    }

    fn as_source_mut(&mut self) -> Option<&mut dyn IndependentSource> {
        Some(self)
    }
}

impl IndependentSource for CurrentSource {
    fn dc_value(&self) -> f64 {
        self.dc
    }

    fn set_dc_value(&mut self, value: f64) {
        self.dc = value;
    }

    fn quantity(&self) -> SignalKind {
        SignalKind::Current
    }
}
