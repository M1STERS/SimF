use super::VoltageBranch;
use crate::waveform::{FunctionSettings, SourceValue};
use crate::{
    AcContext, AcSolution, AcStamper, Complex64, DcEdge, Device, IndependentSource, LoadContext,
    Mode, NodeId, SetupContext, SignalKind, SimError, Stamper,
};

/// The value a source imposes in the current solve, including source stepping.
fn present_value(value: &SourceValue, ctx: &LoadContext<'_>) -> f64 {
    let v = match ctx.mode {
        _ if ctx.dc_sources => value.dc_value(),
        Mode::Dc => value.dc_value(),
        Mode::TransientOp { .. } | Mode::Transient => value.transient_value(ctx.time),
    };
    v * ctx.source_scale
}

fn checked(name: &str, value: SourceValue) -> Result<SourceValue, SimError> {
    value
        .validate()
        .map(|()| value)
        .map_err(|reason| SimError::InvalidParameter {
            device: name.to_string(),
            reason,
        })
}

/// An ideal independent voltage source (`V`): `V(p) - V(n) = value`.
#[derive(Debug, Clone)]
pub struct VoltageSource {
    name: String,
    p: NodeId,
    n: NodeId,
    value: SourceValue,
    /// The value before points were added during a run, to be restored for the next.
    original: Option<SourceValue>,
    branch: VoltageBranch,
}

impl VoltageSource {
    /// Creates a DC voltage source of `dc` volts.
    pub fn new(name: impl Into<String>, p: NodeId, n: NodeId, dc: f64) -> Result<Self, SimError> {
        Self::with_value(name, p, n, SourceValue::dc(dc))
    }

    /// Creates a voltage source with a DC value and/or a waveform.
    pub fn with_value(
        name: impl Into<String>,
        p: NodeId,
        n: NodeId,
        value: SourceValue,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let value = checked(&name, value)?;
        Ok(Self {
            name,
            p,
            n,
            value,
            original: None,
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

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, time: f64) -> f64 {
        let waveform = self.value.waveform.as_ref();
        waveform.map_or(f64::INFINITY, |w| w.constant_until(time))
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        self.branch.stamp(s);
        s.add_rhs(Some(self.branch.k), present_value(&self.value, ctx));
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(ctx.x.unknown(self.branch.k));
    }

    fn load_ac(&self, _ctx: &AcContext<'_>, s: &mut AcStamper<'_>) {
        // V(p) - V(n) = the AC value; 0 without one, which makes the source a short.
        s.add_rhs(Some(self.branch.k), self.value.ac_phasor());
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

    fn as_source_mut(&mut self) -> Option<&mut dyn IndependentSource> {
        Some(self)
    }

    fn next_breakpoint(&self, time: f64) -> Option<f64> {
        self.value.waveform.as_ref()?.next_breakpoint(time)
    }

    fn max_step(&self) -> Option<f64> {
        self.value.waveform.as_ref()?.max_step()
    }
}

impl IndependentSource for VoltageSource {
    fn dc_value(&self) -> f64 {
        self.value.dc_value()
    }

    fn set_dc_value(&mut self, value: f64) {
        self.value.dc = Some(value);
    }

    fn quantity(&self) -> SignalKind {
        SignalKind::Voltage
    }

    fn unit_stimulus(&self) -> Vec<(Option<usize>, f64)> {
        vec![(Some(self.branch.k), 1.0)]
    }

    fn append_waveform(&mut self, now: f64, points: &[(f64, f64)]) -> Result<(), String> {
        let before = self.value.clone();
        self.value.append(now, points)?;
        self.original.get_or_insert(before);
        Ok(())
    }

    fn retune(&mut self, now: f64, settings: &FunctionSettings) -> Result<bool, String> {
        let before = self.value.clone();
        let changed = self.value.retune(now, settings)?;
        if changed {
            self.original.get_or_insert(before);
        }
        Ok(changed)
    }

    fn restore_waveform(&mut self) {
        if let Some(original) = self.original.take() {
            self.value = original;
        }
    }
}

/// An ideal independent current source (`I`). A positive value flows from `p`, through
/// the source, to `n`, so it pushes current into node `n`.
#[derive(Debug, Clone)]
pub struct CurrentSource {
    name: String,
    p: NodeId,
    n: NodeId,
    value: SourceValue,
    /// The value before points were added during a run, to be restored for the next.
    original: Option<SourceValue>,
}

impl CurrentSource {
    /// Creates a DC current source of `dc` amperes.
    pub fn new(name: impl Into<String>, p: NodeId, n: NodeId, dc: f64) -> Result<Self, SimError> {
        Self::with_value(name, p, n, SourceValue::dc(dc))
    }

    /// Creates a current source with a DC value and/or a waveform.
    pub fn with_value(
        name: impl Into<String>,
        p: NodeId,
        n: NodeId,
        value: SourceValue,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let value = checked(&name, value)?;
        Ok(Self {
            name,
            p,
            n,
            value,
            original: None,
        })
    }
}

impl Device for CurrentSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, _out: &mut Vec<DcEdge>) {
        // An ideal current source has infinite impedance: no DC path.
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        // It only adds to the right-hand side.
        ctx.uses(self.p.row());
        ctx.uses(self.n.row());
        Ok(())
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, time: f64) -> f64 {
        let waveform = self.value.waveform.as_ref();
        waveform.map_or(f64::INFINITY, |w| w.constant_until(time))
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        let i = present_value(&self.value, ctx);
        s.add_rhs(self.p.row(), -i);
        s.add_rhs(self.n.row(), i);
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(present_value(&self.value, ctx));
    }

    fn load_ac(&self, _ctx: &AcContext<'_>, s: &mut AcStamper<'_>) {
        // Without an AC value the source is an open circuit.
        let i = self.value.ac_phasor();
        s.add_rhs(self.p.row(), -i);
        s.add_rhs(self.n.row(), i);
    }

    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        _omega: f64,
        _x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        out.push(self.value.ac_phasor());
    }

    fn as_source_mut(&mut self) -> Option<&mut dyn IndependentSource> {
        Some(self)
    }

    fn next_breakpoint(&self, time: f64) -> Option<f64> {
        self.value.waveform.as_ref()?.next_breakpoint(time)
    }

    fn max_step(&self) -> Option<f64> {
        self.value.waveform.as_ref()?.max_step()
    }
}

impl IndependentSource for CurrentSource {
    fn dc_value(&self) -> f64 {
        self.value.dc_value()
    }

    fn set_dc_value(&mut self, value: f64) {
        self.value.dc = Some(value);
    }

    fn quantity(&self) -> SignalKind {
        SignalKind::Current
    }

    fn unit_stimulus(&self) -> Vec<(Option<usize>, f64)> {
        vec![(self.p.row(), -1.0), (self.n.row(), 1.0)]
    }

    fn append_waveform(&mut self, now: f64, points: &[(f64, f64)]) -> Result<(), String> {
        let before = self.value.clone();
        self.value.append(now, points)?;
        self.original.get_or_insert(before);
        Ok(())
    }

    fn retune(&mut self, now: f64, settings: &FunctionSettings) -> Result<bool, String> {
        let before = self.value.clone();
        let changed = self.value.retune(now, settings)?;
        if changed {
            self.original.get_or_insert(before);
        }
        Ok(changed)
    }

    fn restore_waveform(&mut self) {
        if let Some(original) = self.original.take() {
            self.value = original;
        }
    }
}
