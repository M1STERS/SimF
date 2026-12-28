use super::{VoltageBranch, finite};
use crate::{
    AcContext, AcSolution, Complex64, DcEdge, Device, LoadContext, NodeId, SetupContext, SimError,
    Slot, Stamper,
};

/// Voltage-controlled voltage source (`E`): `V(p) - V(n) = gain · (V(cp) - V(cn))`.
#[derive(Debug, Clone)]
pub struct Vcvs {
    name: String,
    p: NodeId,
    n: NodeId,
    cp: NodeId,
    cn: NodeId,
    gain: f64,
    branch: VoltageBranch,
    control_slots: [Slot; 2],
}

impl Vcvs {
    /// Creates `E name p n cp cn gain`.
    pub fn new(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        (cp, cn): (NodeId, NodeId),
        gain: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let gain = finite(&name, "gain", gain)?;
        Ok(Self {
            name,
            p,
            n,
            cp,
            cn,
            gain,
            branch: VoltageBranch::UNSET,
            control_slots: [Slot::NONE; 2],
        })
    }
}

impl Device for Vcvs {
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
        let k = Some(self.branch.k);
        self.control_slots = [ctx.slot(k, self.cp.row()), ctx.slot(k, self.cn.row())];
        Ok(())
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, _ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        self.branch.stamp(s);
        s.add(self.control_slots[0], -self.gain);
        s.add(self.control_slots[1], self.gain);
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(ctx.x.unknown(self.branch.k));
    }

    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        out.push(x.unknown(self.branch.k));
    }
}

/// Voltage-controlled current source (`G`): a current `gm · (V(cp) - V(cn))` flows from
/// `p`, through the source, to `n`.
#[derive(Debug, Clone)]
pub struct Vccs {
    name: String,
    p: NodeId,
    n: NodeId,
    cp: NodeId,
    cn: NodeId,
    gm: f64,
    slots: [Slot; 4],
}

impl Vccs {
    /// Creates `G name p n cp cn gm`.
    pub fn new(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        (cp, cn): (NodeId, NodeId),
        gm: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let gm = finite(&name, "transconductance", gm)?;
        Ok(Self {
            name,
            p,
            n,
            cp,
            cn,
            gm,
            slots: [Slot::NONE; 4],
        })
    }
}

impl Device for Vccs {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, _out: &mut Vec<DcEdge>) {
        // Current output: no DC path between p and n, and none to the control nodes.
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        let (p, n, cp, cn) = (self.p.row(), self.n.row(), self.cp.row(), self.cn.row());
        self.slots = [
            ctx.slot(p, cp),
            ctx.slot(p, cn),
            ctx.slot(n, cp),
            ctx.slot(n, cn),
        ];
        Ok(())
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, _ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        s.add(self.slots[0], self.gm);
        s.add(self.slots[1], -self.gm);
        s.add(self.slots[2], -self.gm);
        s.add(self.slots[3], self.gm);
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(self.gm * (ctx.x.voltage(self.cp) - ctx.x.voltage(self.cn)));
    }

    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        out.push((x.voltage(self.cp) - x.voltage(self.cn)) * self.gm);
    }
}

/// Finds the branch-current row of the device controlling a current-controlled source.
fn control_branch(ctx: &SetupContext<'_>, device: &str, control: &str) -> Result<usize, SimError> {
    ctx.branch_of(control)
        .ok_or_else(|| SimError::InvalidControl {
            device: device.to_string(),
            control: control.to_string(),
        })
}

/// Current-controlled current source (`F`): a current `gain · I(control)` flows from
/// `p`, through the source, to `n`. `control` names a voltage source.
#[derive(Debug, Clone)]
pub struct Cccs {
    name: String,
    p: NodeId,
    n: NodeId,
    control: String,
    gain: f64,
    control_row: usize,
    slots: [Slot; 2],
}

impl Cccs {
    /// Creates `F name p n control gain`.
    pub fn new(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        control: impl Into<String>,
        gain: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let gain = finite(&name, "gain", gain)?;
        Ok(Self {
            name,
            p,
            n,
            control: control.into(),
            gain,
            control_row: usize::MAX,
            slots: [Slot::NONE; 2],
        })
    }
}

impl Device for Cccs {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, _out: &mut Vec<DcEdge>) {}

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        let kc = control_branch(ctx, &self.name, &self.control)?;
        self.control_row = kc;
        self.slots = [
            ctx.slot(self.p.row(), Some(kc)),
            ctx.slot(self.n.row(), Some(kc)),
        ];
        Ok(())
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, _ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        s.add(self.slots[0], self.gain);
        s.add(self.slots[1], -self.gain);
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(self.gain * ctx.x.unknown(self.control_row));
    }

    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        out.push(x.unknown(self.control_row) * self.gain);
    }
}

/// Current-controlled voltage source (`H`): `V(p) - V(n) = r · I(control)`. `control`
/// names a voltage source.
#[derive(Debug, Clone)]
pub struct Ccvs {
    name: String,
    p: NodeId,
    n: NodeId,
    control: String,
    transresistance: f64,
    branch: VoltageBranch,
    control_slot: Slot,
}

impl Ccvs {
    /// Creates `H name p n control transresistance`.
    pub fn new(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        control: impl Into<String>,
        transresistance: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let transresistance = finite(&name, "transresistance", transresistance)?;
        Ok(Self {
            name,
            p,
            n,
            control: control.into(),
            transresistance,
            branch: VoltageBranch::UNSET,
            control_slot: Slot::NONE,
        })
    }
}

impl Device for Ccvs {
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
        let kc = control_branch(ctx, &self.name, &self.control)?;
        self.branch = VoltageBranch::setup(ctx, self.p, self.n);
        self.control_slot = ctx.slot(Some(self.branch.k), Some(kc));
        Ok(())
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, _ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        self.branch.stamp(s);
        s.add(self.control_slot, -self.transresistance);
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(ctx.x.unknown(self.branch.k));
    }

    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        out.push(x.unknown(self.branch.k));
    }
}
