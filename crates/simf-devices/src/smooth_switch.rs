//! PSpice's voltage- and current-controlled switches (`VSWITCH` and `ISWITCH` models on
//! `S` and `W` lines): a resistance that moves smoothly between `RON` and `ROFF`.

use simf_core::{
    AcContext, AcSolution, Complex64, DcEdge, Device, LoadContext, NodeId, NoiseSources,
    SetupContext, SimError, Slot, Solution, Stamper,
};

use crate::SwitchKind;

/// Parameters of a PSpice switch model, `VSWITCH` or `ISWITCH`. The defaults are
/// PSpice's.
///
/// The resistance is `RON` when the control is at or beyond `VON` (`ION`), `ROFF` at or
/// beyond `VOFF` (`IOFF`), and in between follows PSpice's cubic law in its logarithm:
///
/// ```text
/// R = exp(Lm + Lr·(1.5·f − 2·f³)),   f = (c − (VON + VOFF)/2) / (VON − VOFF)
/// Lm = ln √(RON·ROFF),   Lr = ln(RON / ROFF)
/// ```
///
/// which meets `RON` and `ROFF` with zero slope. `VON` may be below `VOFF`; the switch is
/// then on for low controls.
#[derive(Debug, Clone, PartialEq)]
pub struct SmoothSwitchModel {
    /// Voltage- (`VSWITCH`) or current-controlled (`ISWITCH`).
    pub kind: SwitchKind,
    /// On resistance `RON`, in ohms.
    pub ron: f64,
    /// Off resistance `ROFF`, in ohms.
    pub roff: f64,
    /// `VON` (volts) or `ION` (amperes): from here the switch is fully on.
    pub on: f64,
    /// `VOFF` (volts) or `IOFF` (amperes): from here the switch is fully off.
    pub off: f64,
}

impl SmoothSwitchModel {
    /// A model with PSpice's defaults: `RON` = 1 Ω, `ROFF` = 1 MΩ, `VON` = 1 V and
    /// `VOFF` = 0, or `ION` = 1 mA and `IOFF` = 0.
    pub fn new(kind: SwitchKind) -> Self {
        Self {
            kind,
            ron: 1.0,
            roff: 1e6,
            on: match kind {
                SwitchKind::Voltage => 1.0,
                SwitchKind::Current => 1e-3,
            },
            off: 0.0,
        }
    }

    /// Sets a parameter by its PSpice name (any case).
    pub fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
        match (self.kind, name.to_ascii_lowercase().as_str()) {
            (_, "ron") => self.ron = value,
            (_, "roff") => self.roff = value,
            (SwitchKind::Voltage, "von") | (SwitchKind::Current, "ion") => self.on = value,
            (SwitchKind::Voltage, "voff") | (SwitchKind::Current, "ioff") => self.off = value,
            (SwitchKind::Voltage, _) => {
                return Err(format!(
                    "`{name}` is not a VSWITCH parameter (RON, ROFF, VON, VOFF)"
                ));
            }
            (SwitchKind::Current, _) => {
                return Err(format!(
                    "`{name}` is not an ISWITCH parameter (RON, ROFF, ION, IOFF)"
                ));
            }
        }
        Ok(())
    }

    /// Checks that every parameter is in range.
    pub fn validate(&self) -> Result<(), String> {
        let (on, off) = match self.kind {
            SwitchKind::Voltage => ("VON", "VOFF"),
            SwitchKind::Current => ("ION", "IOFF"),
        };
        for (what, value) in [("RON", self.ron), ("ROFF", self.roff)] {
            if !(value.is_finite() && value > 0.0) {
                return Err(format!("{what} must be positive, got {value}"));
            }
        }
        if !(self.on.is_finite() && self.off.is_finite()) {
            return Err(format!("{on} and {off} must be finite numbers"));
        }
        if self.on == self.off {
            return Err(format!(
                "{on} and {off} must differ, got {} for both",
                self.on
            ));
        }
        Ok(())
    }

    /// The conductance at the control value `c`, and its derivative with respect to `c`.
    pub fn conductance(&self, c: f64) -> (f64, f64) {
        let width = self.on - self.off;
        // How far along from off (-0.5) to on (0.5) the control is.
        let f = (c - 0.5 * (self.on + self.off)) / width;
        if f >= 0.5 {
            return (1.0 / self.ron, 0.0);
        }
        if f <= -0.5 {
            return (1.0 / self.roff, 0.0);
        }
        let lm = 0.5 * (self.ron * self.roff).ln();
        let lr = (self.ron / self.roff).ln();
        let g = (-(lm + lr * (1.5 * f - 2.0 * f * f * f))).exp();
        let d_ln_r = lr * (1.5 - 6.0 * f * f) / width;
        (g, -g * d_ln_r)
    }
}

#[derive(Debug, Clone)]
enum Control {
    Voltage {
        p: NodeId,
        n: NodeId,
    },
    Current {
        source: String,
        /// Row of the source's branch current, known after setup.
        row: usize,
    },
}

/// A PSpice switch between two nodes: a conductance `G(c)` set by the control `c`, so
/// its current is `G(c)·V(p, n)`.
///
/// It has no state and no hysteresis. On each iteration it stamps its linearization:
/// the conductance `G` between its nodes, and the transconductance `dG/dc·V(p, n)` from
/// its control.
#[derive(Debug, Clone)]
pub struct SmoothSwitch {
    name: String,
    p: NodeId,
    n: NodeId,
    control: Control,
    model: SmoothSwitchModel,
    slots: [Slot; 4],
    /// The entries from the control into the rows of `p` and `n`, with their signs.
    control_slots: Vec<(Slot, f64)>,
    /// The linearization point: control, voltage across, conductance and its slope.
    at: (f64, f64, f64, f64),
}

impl SmoothSwitch {
    /// A switch (`S` with a `VSWITCH` model) controlled by `V(cp) - V(cn)`.
    pub fn voltage_controlled(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        (cp, cn): (NodeId, NodeId),
        model: SmoothSwitchModel,
    ) -> Result<Self, SimError> {
        Self::new(name.into(), p, n, Control::Voltage { p: cp, n: cn }, model)
    }

    /// A switch (`W` with an `ISWITCH` model) controlled by the current through the
    /// voltage source `source`.
    pub fn current_controlled(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        source: impl Into<String>,
        model: SmoothSwitchModel,
    ) -> Result<Self, SimError> {
        let control = Control::Current {
            source: source.into(),
            row: usize::MAX,
        };
        Self::new(name.into(), p, n, control, model)
    }

    fn new(
        name: String,
        p: NodeId,
        n: NodeId,
        control: Control,
        model: SmoothSwitchModel,
    ) -> Result<Self, SimError> {
        let expected = match control {
            Control::Voltage { .. } => SwitchKind::Voltage,
            Control::Current { .. } => SwitchKind::Current,
        };
        let invalid = |reason: String| SimError::InvalidParameter {
            device: name.clone(),
            reason,
        };
        if model.kind != expected {
            return Err(invalid(match expected {
                SwitchKind::Voltage => "an S switch needs an SW or VSWITCH model".into(),
                SwitchKind::Current => "a W switch needs a CSW or ISWITCH model".into(),
            }));
        }
        model.validate().map_err(invalid)?;
        Ok(Self {
            name,
            p,
            n,
            control,
            model,
            slots: [Slot::NONE; 4],
            control_slots: Vec::new(),
            at: (0.0, 0.0, 0.0, 0.0),
        })
    }

    fn control_value(&self, x: Solution<'_>) -> f64 {
        match &self.control {
            Control::Voltage { p, n } => x.voltage(*p) - x.voltage(*n),
            Control::Current { row, .. } => x.unknown(*row),
        }
    }

    fn voltage(&self, x: Solution<'_>) -> f64 {
        x.voltage(self.p) - x.voltage(self.n)
    }
}

impl Device for SmoothSwitch {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        out.push(DcEdge::Conductive(self.p, self.n));
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        let columns: Vec<(Option<usize>, f64)> = match &mut self.control {
            Control::Voltage { p, n } => vec![(p.row(), 1.0), (n.row(), -1.0)],
            Control::Current { source, row } => {
                *row = ctx
                    .branch_of(source)
                    .ok_or_else(|| SimError::InvalidControl {
                        device: self.name.clone(),
                        control: source.clone(),
                    })?;
                vec![(Some(*row), 1.0)]
            }
        };
        self.slots = ctx.conductance_slots(self.p, self.n);
        self.control_slots.clear();
        for (column, column_sign) in columns {
            for (row, row_sign) in [(self.p.row(), 1.0), (self.n.row(), -1.0)] {
                self.control_slots
                    .push((ctx.slot(row, column), row_sign * column_sign));
            }
        }
        Ok(())
    }

    fn is_nonlinear(&self) -> bool {
        true
    }

    fn linearize(&mut self, ctx: &LoadContext<'_>) -> bool {
        let c = self.control_value(ctx.x);
        let (g, slope) = self.model.conductance(c);
        self.at = (c, self.voltage(ctx.x), g, slope);
        false
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, _ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        // i ≈ G·v + gm·(c − c*), with gm = dG/dc·v*: the current leaves `p`.
        let (c, v, g, slope) = self.at;
        let gm = slope * v;
        s.conductance(&self.slots, g);
        for &(slot, sign) in &self.control_slots {
            s.add(slot, sign * gm);
        }
        s.add_rhs(self.p.row(), gm * c);
        s.add_rhs(self.n.row(), -gm * c);
    }

    fn converged(&self, ctx: &LoadContext<'_>) -> bool {
        // SPICE3's device test: the current the linearization predicts at the new
        // iterate is close to the switch's own current there.
        let (c0, v0, g0, slope) = self.at;
        let (c, v) = (self.control_value(ctx.x), self.voltage(ctx.x));
        let predicted = g0 * v + slope * v0 * (c - c0);
        let actual = self.model.conductance(c).0 * v;
        let tolerance = ctx.reltol * actual.abs().max(predicted.abs()) + ctx.abstol;
        (actual - predicted).abs() <= tolerance
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        let g = self.model.conductance(self.control_value(ctx.x)).0;
        out.push(g * self.voltage(ctx.x));
    }

    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        let (_, v, g, slope) = self.at;
        let control = match &self.control {
            Control::Voltage { p, n } => x.voltage(*p) - x.voltage(*n),
            Control::Current { row, .. } => x.unknown(*row),
        };
        out.push((x.voltage(self.p) - x.voltage(self.n)) * g + control * (slope * v));
    }

    fn noise(&self, ctx: &AcContext<'_>, sources: &mut NoiseSources) {
        let (g, _) = self.model.conductance(self.control_value(ctx.op));
        sources.thermal(self.p, self.n, g);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SwitchKind;

    /// `RON=10 ROFF=1e6 VON=1 VOFF=0`.
    fn model() -> SmoothSwitchModel {
        let mut m = SmoothSwitchModel::new(SwitchKind::Voltage);
        m.set("ron", 10.0).unwrap();
        m.set("roff", 1e6).unwrap();
        m.set("von", 1.0).unwrap();
        m.set("voff", 0.0).unwrap();
        m
    }

    #[test]
    fn the_conductance_follows_pspices_cubic_law() {
        // R = exp(Lm + Lr·(1.5f − 2f³)), with Lm = ln √(RON·ROFF), Lr = ln(RON/ROFF)
        // and f from -1/2 at VOFF to 1/2 at VON, held outside them.
        let m = model();
        let (lm, lr) = ((10.0f64 * 1e6).sqrt().ln(), (10.0f64 / 1e6).ln());
        for control in [-0.1, 0.1, 0.25, 0.5, 0.75, 0.9, 1.1] {
            let g = m.conductance(control).0;
            let f = f64::clamp(control, 0.0, 1.0) - 0.5;
            let expected = (-(lm + lr * (1.5 * f - 2.0 * f * f * f))).exp();
            assert!(
                (g - expected).abs() <= 1e-12 * expected,
                "at {control}: {g}, expected {expected}"
            );
        }
        // The ends join smoothly: exactly RON and ROFF, with no slope.
        assert_eq!(m.conductance(1.0), (0.1, 0.0));
        assert_eq!(m.conductance(0.0), (1e-6, 0.0));
    }

    #[test]
    fn von_below_voff_turns_the_switch_on_below() {
        let mut m = model();
        m.set("von", 0.0).unwrap();
        m.set("voff", 1.0).unwrap();
        let g = m.conductance(0.25).0;
        assert!((g - model().conductance(0.75).0).abs() <= 1e-15 * g);
        assert_eq!(m.conductance(-1.0).0, 0.1);
        assert_eq!(m.conductance(2.0).0, 1e-6);
    }

    #[test]
    fn the_slope_is_the_derivative_of_the_conductance() {
        let m = model();
        for control in [0.05, 0.3, 0.5, 0.71, 0.95] {
            let (_, slope) = m.conductance(control);
            let h = 1e-6;
            let numeric = (m.conductance(control + h).0 - m.conductance(control - h).0) / (2.0 * h);
            assert!(
                (slope - numeric).abs() <= 1e-6 * numeric.abs(),
                "at {control}: {slope} against {numeric}"
            );
        }
    }

    #[test]
    fn pspice_defaults_and_checks() {
        let v = SmoothSwitchModel::new(SwitchKind::Voltage);
        assert_eq!((v.ron, v.roff, v.on, v.off), (1.0, 1e6, 1.0, 0.0));
        let i = SmoothSwitchModel::new(SwitchKind::Current);
        assert_eq!((i.ron, i.roff, i.on, i.off), (1.0, 1e6, 1e-3, 0.0));
        let mut m = SmoothSwitchModel::new(SwitchKind::Current);
        m.set("ion", 2e-3).unwrap();
        m.set("ioff", 1e-3).unwrap();
        assert_eq!((m.on, m.off), (2e-3, 1e-3));
        assert!(m.set("von", 1.0).unwrap_err().contains("ISWITCH"));
        let mut equal = model();
        equal.set("voff", 1.0).unwrap();
        assert!(equal.validate().unwrap_err().contains("must differ"));
        let mut negative = model();
        negative.set("ron", 0.0).unwrap();
        assert!(negative.validate().unwrap_err().contains("RON"));
    }
}
