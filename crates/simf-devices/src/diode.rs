//! The SPICE3 junction diode.

use std::f64::consts::E;

use simf_core::{
    AcContext, AcSolution, AcStamper, Complex64, DcEdge, Device, Iteration, LoadContext, Mode,
    NodeId, NoiseSources, SetupContext, SimError, Slot, Solution, Stamper, StateHistory,
};

use crate::constants::{CHARGE, THERMAL_VOLTAGE};
use crate::flicker_parameters;
use crate::junction::Depletion;
use crate::limit::{critical_voltage, pnjlim};

/// Parameters of a SPICE3 diode model (`.model name D(...)`). The defaults are
/// SPICE3's.
#[derive(Debug, Clone, PartialEq)]
pub struct DiodeModel {
    /// Saturation current `IS`, in amperes.
    pub is: f64,
    /// Emission coefficient `N`.
    pub n: f64,
    /// Ohmic series resistance `RS`, in ohms.
    pub rs: f64,
    /// Zero-bias junction capacitance `CJO`, in farads.
    pub cjo: f64,
    /// Junction potential `VJ`, in volts.
    pub vj: f64,
    /// Grading coefficient `M`.
    pub m: f64,
    /// Coefficient `FC`: above `FC·VJ` the depletion capacitance is extrapolated
    /// linearly instead of following `(1 - v/VJ)^-M`.
    pub fc: f64,
    /// Transit time `TT`, in seconds: the diffusion charge is `TT·I`.
    pub tt: f64,
    /// Reverse breakdown voltage `BV` (a positive number), in volts. `None`: no
    /// breakdown.
    pub bv: Option<f64>,
    /// Reverse current at the breakdown voltage `IBV`, in amperes.
    pub ibv: f64,
    /// Flicker noise coefficient `KF`.
    pub kf: f64,
    /// Flicker noise exponent `AF`.
    pub af: f64,
}

impl Default for DiodeModel {
    fn default() -> Self {
        Self {
            is: 1e-14,
            n: 1.0,
            rs: 0.0,
            cjo: 0.0,
            vj: 1.0,
            m: 0.5,
            fc: 0.5,
            tt: 0.0,
            bv: None,
            ibv: 1e-3,
            kf: 0.0,
            af: 1.0,
        }
    }
}

impl DiodeModel {
    /// Sets a parameter by its SPICE name (any case). `EG` and `XTI` only matter at
    /// other temperatures, so they are accepted and have no effect yet.
    pub fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
        match name.to_ascii_lowercase().as_str() {
            "is" => self.is = value,
            "n" => self.n = value,
            "rs" => self.rs = value,
            "cjo" | "cj0" => self.cjo = value,
            "vj" => self.vj = value,
            "m" => self.m = value,
            "fc" => self.fc = value,
            "tt" => self.tt = value,
            "bv" => self.bv = Some(value),
            "ibv" => self.ibv = value,
            "kf" => self.kf = value,
            "af" => self.af = value,
            "eg" | "xti" => {}
            "tnom" if value == 27.0 => {}
            "tnom" => {
                return Err(
                    "a TNOM other than 27 °C is not supported yet (devices run at 27 °C)".into(),
                );
            }
            _ => {
                return Err(format!(
                    "`{name}` is not a SPICE3 diode parameter (IS, N, RS, CJO, VJ, M, FC, TT, BV, IBV, EG, XTI, KF, AF, TNOM)"
                ));
            }
        }
        Ok(())
    }

    /// Checks that every parameter is in range.
    pub fn validate(&self) -> Result<(), String> {
        let check = |ok: bool, what: &str, value: f64| {
            if ok {
                Ok(())
            } else {
                Err(format!("{what}, got {value}"))
            }
        };
        let finite = |v: f64| v.is_finite();
        check(
            finite(self.is) && self.is > 0.0,
            "IS must be positive",
            self.is,
        )?;
        check(finite(self.n) && self.n > 0.0, "N must be positive", self.n)?;
        check(
            finite(self.rs) && self.rs >= 0.0,
            "RS must not be negative",
            self.rs,
        )?;
        check(
            finite(self.cjo) && self.cjo >= 0.0,
            "CJO must not be negative",
            self.cjo,
        )?;
        check(
            finite(self.vj) && self.vj > 0.0,
            "VJ must be positive",
            self.vj,
        )?;
        check(
            finite(self.m) && (0.0..1.0).contains(&self.m),
            "M must be at least 0 and below 1",
            self.m,
        )?;
        check(
            finite(self.fc) && (0.0..1.0).contains(&self.fc),
            "FC must be at least 0 and below 1",
            self.fc,
        )?;
        check(
            finite(self.tt) && self.tt >= 0.0,
            "TT must not be negative",
            self.tt,
        )?;
        if let Some(bv) = self.bv {
            check(finite(bv) && bv > 0.0, "BV must be positive", bv)?;
        }
        check(
            finite(self.ibv) && self.ibv > 0.0,
            "IBV must be positive",
            self.ibv,
        )?;
        flicker_parameters(self.kf, self.af)
    }
}

/// The junction at the voltage it was last linearized around.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct OperatingPoint {
    /// Junction voltage.
    vd: f64,
    /// Junction current, including `gmin·vd`.
    cd: f64,
    /// `d(cd)/d(vd)`.
    gd: f64,
    /// Junction charge: depletion plus diffusion (only computed in a transient).
    q: f64,
    /// `dq/d(vd)`.
    c: f64,
}

/// An operating point at no voltage: none is equal to it.
const NOWHERE: OperatingPoint = OperatingPoint {
    vd: f64::NAN,
    cd: 0.0,
    gd: 0.0,
    q: 0.0,
    c: 0.0,
};

/// A junction diode (`D`), with the SPICE3 equations:
///
/// - DC: `I = IS·(e^(V/(N·Vt)) - 1)` in forward and weak reverse bias, SPICE3's cubic
///   approximation `-IS·(1 + (3·N·Vt/(e·V))³)` in reverse bias, and an exponential
///   breakdown current beyond `-BV`, matched to `IBV` at `-BV`. A conductance `gmin`
///   is always in parallel with the junction.
/// - Charge: depletion charge from `CJO`, `VJ`, `M` (linearized above `FC·VJ`) plus
///   diffusion charge `TT·I`.
/// - `RS` in series, through an internal node.
/// - Noise: shot noise `2·q·|I|` and flicker noise `KF·|I|^AF/f` of the junction's
///   current, and thermal noise `4·k·T/RS`.
///
/// `area` multiplies `IS`, `IBV` and `CJO` and divides `RS`. `I(D)` flows from anode
/// to cathode.
#[derive(Debug, Clone)]
pub struct Diode {
    name: String,
    anode: NodeId,
    cathode: NodeId,
    model: DiodeModel,
    off: bool,
    /// `N·Vt`.
    vte: f64,
    /// `IS·area`.
    csat: f64,
    /// `area / RS`; 0 without series resistance.
    gs: f64,
    vcrit: f64,
    /// The breakdown voltage the exponential is placed at so the current at `-BV` is
    /// `IBV`.
    breakdown: Option<f64>,
    /// The depletion charge, from `CJO·area`, `VJ`, `M` and `FC`.
    depletion: Depletion,
    /// The internal node between `RS` and the junction (the anode without `RS`).
    junction: NodeId,
    series_slots: [Slot; 4],
    junction_slots: [Slot; 4],
    op: OperatingPoint,
    /// The last two operating points computed with their charge, and `gmin` there: at the
    /// voltage looked at last, and at the last accepted time point.
    known: [(OperatingPoint, f64); 2],
    charge: StateHistory,
}

impl Diode {
    /// A diode from `anode` to `cathode` with the given model and area factor.
    pub fn new(
        name: impl Into<String>,
        anode: NodeId,
        cathode: NodeId,
        model: DiodeModel,
        area: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let invalid = |reason: String| SimError::InvalidParameter {
            device: name.clone(),
            reason,
        };
        model.validate().map_err(invalid)?;
        if !(area.is_finite() && area > 0.0) {
            return Err(invalid(format!(
                "the area factor must be positive, got {area}"
            )));
        }
        let vte = model.n * THERMAL_VOLTAGE;
        let csat = model.is * area;
        let breakdown = model
            .bv
            .map(|bv| breakdown_voltage(bv, model.ibv * area, csat, vte));
        Ok(Self {
            vte,
            csat,
            gs: if model.rs > 0.0 { area / model.rs } else { 0.0 },
            vcrit: critical_voltage(csat, vte),
            breakdown,
            depletion: Depletion::new(model.cjo * area, model.vj, model.m, model.fc),
            name,
            anode,
            cathode,
            model,
            off: false,
            junction: anode,
            series_slots: [Slot::NONE; 4],
            junction_slots: [Slot::NONE; 4],
            op: OperatingPoint::default(),
            known: [(NOWHERE, 0.0); 2],
            charge: StateHistory::default(),
        })
    }

    /// Marks the diode `off`: a DC solution from scratch starts with its junction at
    /// 0 V instead of at its critical voltage.
    pub fn off(mut self) -> Self {
        self.off = true;
        self
    }

    /// The model parameters.
    pub fn model(&self) -> &DiodeModel {
        &self.model
    }

    fn junction_voltage(&self, x: Solution<'_>) -> f64 {
        x.voltage(self.junction) - x.voltage(self.cathode)
    }

    /// The junction current and its derivative at `vd`, with `gmin` in parallel.
    fn current(&self, vd: f64, gmin: f64) -> (f64, f64) {
        let (vte, csat) = (self.vte, self.csat);
        let (cd, gd) = if vd >= -3.0 * vte {
            let evd = (vd / vte).exp();
            (csat * (evd - 1.0), csat * evd / vte)
        } else if self.breakdown.is_none_or(|bv| vd >= -bv) {
            let arg = (3.0 * vte / (vd * E)).powi(3);
            (-csat * (1.0 + arg), csat * 3.0 * arg / vd)
        } else {
            let bv = self.breakdown.unwrap_or_default();
            let evrev = (-(bv + vd) / vte).exp();
            (-csat * evrev, csat * evrev / vte)
        };
        (cd + gmin * vd, gd + gmin)
    }

    fn has_charge(&self) -> bool {
        self.depletion.is_present() || self.model.tt > 0.0
    }

    /// The full operating point at `vd`; the charge only when `with_charge`.
    fn evaluate(&self, vd: f64, gmin: f64, with_charge: bool) -> OperatingPoint {
        let (cd, gd) = self.current(vd, gmin);
        let (q, c) = if with_charge && self.has_charge() {
            let (qd, cdep) = self.depletion.charge(vd);
            (self.model.tt * cd + qd, self.model.tt * gd + cdep)
        } else {
            (0.0, 0.0)
        };
        OperatingPoint { vd, cd, gd, q, c }
    }

    /// The operating point at `vd` with its charge, if it is known: computed at the very same
    /// numbers, so what is found is what [`evaluate`](Self::evaluate) would give, bit for bit.
    /// A time step needs most of them again: its first iteration starts where the last step
    /// ended, and its truncation error, its charge and its recorded current are all taken at
    /// its solution.
    fn known(&self, vd: f64, gmin: f64) -> Option<OperatingPoint> {
        self.known
            .iter()
            .find(|(op, at)| {
                // (0 and −0 are not the same number, and nothing is the same as a NaN.)
                op.vd == vd && op.vd.to_bits() == vd.to_bits() && at.to_bits() == gmin.to_bits()
            })
            .map(|(op, _)| *op)
    }

    /// [`evaluate`](Self::evaluate) with the charge, kept for the next time.
    fn evaluate_and_keep(&mut self, vd: f64, gmin: f64) -> OperatingPoint {
        self.known(vd, gmin).unwrap_or_else(|| {
            let op = self.evaluate(vd, gmin, true);
            self.known[0] = (op, gmin);
            op
        })
    }

    /// SPICE3's limiting of the junction voltage: `pnjlim` around the forward knee, and
    /// the same around the breakdown knee deep in reverse bias.
    fn limit(&self, new: f64, old: f64) -> (f64, bool) {
        match self.breakdown {
            Some(bv) if new < (-bv + 10.0 * self.vte).min(0.0) => {
                let (v, limited) = pnjlim(-(new + bv), -(old + bv), self.vte, self.vcrit);
                (-(v + bv), limited)
            }
            _ => pnjlim(new, old, self.vte, self.vcrit),
        }
    }
}

/// The voltage the breakdown exponential is placed at, so that the reverse current at
/// `-bv` is `ibv` (SPICE3's iteration, with `N·Vt` and the area-scaled currents).
fn breakdown_voltage(bv: f64, ibv: f64, csat: f64, vte: f64) -> f64 {
    if ibv < csat * bv / vte {
        // IBV is too small to be reached with this IS: breakdown starts at BV itself.
        return bv;
    }
    let mut xbv = bv - vte * (1.0 + ibv / csat).ln();
    for _ in 0..50 {
        xbv = bv - vte * (ibv / csat + 1.0 - xbv / vte).ln();
        let current = csat * (((bv - xbv) / vte).exp() - 1.0 + xbv / vte);
        if (current - ibv).abs() <= 1e-12 * ibv {
            break;
        }
    }
    xbv
}

/// The noise of a junction's or base current `i` in SPICE3's models: the power density
/// of its shot noise, and that of its flicker noise at 1 Hz.
pub(crate) fn shot_and_flicker(i: f64, kf: f64, af: f64) -> (f64, f64) {
    let i = i.abs();
    let flicker = if kf > 0.0 { kf * i.powf(af) } else { 0.0 };
    (2.0 * CHARGE * i, flicker)
}

impl Device for Diode {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        out.push(DcEdge::Conductive(self.anode, self.cathode));
    }

    fn internal_node_count(&self) -> usize {
        usize::from(self.gs > 0.0)
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        if self.gs > 0.0 {
            self.junction = ctx.internal_node(0);
            self.series_slots = ctx.conductance_slots(self.anode, self.junction);
        } else {
            self.junction = self.anode;
        }
        self.junction_slots = ctx.conductance_slots(self.junction, self.cathode);
        Ok(())
    }

    fn is_nonlinear(&self) -> bool {
        true
    }

    fn linearize(&mut self, ctx: &LoadContext<'_>) -> bool {
        let (vd, limited) = match ctx.iteration {
            Iteration::Junction if self.off => (0.0, false),
            Iteration::Junction => (self.vcrit, false),
            Iteration::FromSolution => (self.junction_voltage(ctx.x), false),
            Iteration::Next => self.limit(self.junction_voltage(ctx.x), self.op.vd),
        };
        self.op = if ctx.integration.is_some() {
            self.evaluate_and_keep(vd, ctx.gmin)
        } else {
            self.evaluate(vd, ctx.gmin, false)
        };
        limited
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        if self.gs > 0.0 {
            s.conductance(&self.series_slots, self.gs);
        }
        let op = self.op;
        // The junction current and its slope at the operating point, plus the charging
        // current from the companion model of the charge.
        let (mut current, mut slope) = (op.cd, op.gd);
        if let Some(integration) = ctx.integration {
            let (a0, rest) = self.charge.companion(integration);
            current += a0 * op.q + rest;
            slope += a0 * op.c;
        }
        // Linearized: current + slope·(v - vd), a conductance and a current source.
        let source = current - slope * op.vd;
        s.conductance(&self.junction_slots, slope);
        s.add_rhs(self.junction.row(), -source);
        s.add_rhs(self.cathode.row(), source);
    }

    fn converged(&self, ctx: &LoadContext<'_>) -> bool {
        let op = self.op;
        let predicted = op.cd + op.gd * (self.junction_voltage(ctx.x) - op.vd);
        let tol = ctx.reltol * predicted.abs().max(op.cd.abs()) + ctx.abstol;
        (predicted - op.cd).abs() <= tol
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        let vd = self.junction_voltage(ctx.x);
        let current = match self.known(vd, ctx.gmin) {
            Some(op) => op.cd,
            None => self.current(vd, ctx.gmin).0,
        };
        out.push(match ctx.mode {
            Mode::Transient => current + self.charge.rate(),
            Mode::Dc | Mode::TransientOp { .. } => current,
        });
    }

    fn noise(&self, ctx: &AcContext<'_>, sources: &mut NoiseSources) {
        if self.gs > 0.0 {
            sources.thermal(self.anode, self.junction, self.gs);
        }
        // Without gmin, which is an aid of the solution, not a current of the junction.
        let (current, _) = self.current(self.junction_voltage(ctx.op), 0.0);
        let (shot, flicker) = shot_and_flicker(current, self.model.kf, self.model.af);
        sources.current(self.junction, self.cathode, shot, flicker);
    }

    fn load_ac(&self, ctx: &AcContext<'_>, s: &mut AcStamper<'_>) {
        // The junction's capacitance at the operating point: diffusion (TT·gd) plus
        // depletion. Its conductance is already there, from `load`.
        let op = self.evaluate(self.junction_voltage(ctx.op), ctx.gmin, true);
        s.capacitance(&self.junction_slots, op.c);
    }

    fn currents_ac(
        &self,
        ctx: &AcContext<'_>,
        omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        let op = self.evaluate(self.junction_voltage(ctx.op), ctx.gmin, true);
        let v = x.voltage(self.junction) - x.voltage(self.cathode);
        out.push(Complex64::new(op.gd, omega * op.c) * v);
    }

    fn accept(&mut self, ctx: &LoadContext<'_>) {
        if !self.has_charge() {
            return;
        }
        let op = self.evaluate_and_keep(self.junction_voltage(ctx.x), ctx.gmin);
        self.known[1] = (op, ctx.gmin);
        let q = op.q;
        match (ctx.mode, ctx.integration) {
            (Mode::TransientOp { .. }, _) => self.charge.reset(q),
            (Mode::Transient, Some(integration)) => self.charge.accept(integration, q),
            _ => {}
        }
    }

    fn truncation_step(&mut self, ctx: &LoadContext<'_>) -> f64 {
        match ctx.integration {
            Some(integration) if self.has_charge() => {
                let q = self
                    .evaluate_and_keep(self.junction_voltage(ctx.x), ctx.gmin)
                    .q;
                self.charge.truncation_step(integration, q)
            }
            _ => f64::INFINITY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diode(model: DiodeModel) -> Diode {
        Diode::new("D1", NodeId::GROUND, NodeId::GROUND, model, 1.0).unwrap()
    }

    #[test]
    fn current_is_continuous_between_regions() {
        let d = diode(DiodeModel {
            bv: Some(5.0),
            ..DiodeModel::default()
        });
        let edge = -3.0 * d.vte;
        let (below, _) = d.current(edge - 1e-12, 0.0);
        let (above, _) = d.current(edge, 0.0);
        assert!(
            (below - above).abs() < 1e-9 * above.abs(),
            "{below} {above}"
        );
        let bv = d.breakdown.unwrap();
        assert!(bv < 5.0 && bv > 4.0, "{bv}");
    }

    #[test]
    fn current_at_minus_bv_is_ibv() {
        let model = DiodeModel {
            bv: Some(5.1),
            ibv: 1e-3,
            ..DiodeModel::default()
        };
        let d = diode(model);
        let (i, _) = d.current(-5.1, 0.0);
        assert!((i + 1e-3).abs() < 1e-9, "{i}");
    }

    #[test]
    fn an_operating_point_kept_is_the_one_computed() {
        let model = DiodeModel {
            cjo: 2e-12,
            tt: 5e-9,
            ..DiodeModel::default()
        };
        let mut d = diode(model);
        let next = 0.6f64.next_up();
        // At the last voltage and the one before, at the numbers next to them, and at others.
        for (vd, gmin) in [
            (0.6, 1e-12),
            (0.6, 1e-12),
            (0.6, 1e-3),
            (next, 1e-3),
            (0.6, 1e-3),
            (-0.0, 0.0),
            (0.0, 0.0),
            (-2.0, 0.0),
        ] {
            let bits = |op: OperatingPoint| [op.vd, op.cd, op.gd, op.q, op.c].map(f64::to_bits);
            let wanted = bits(d.evaluate(vd, gmin, true));
            assert_eq!(bits(d.evaluate_and_keep(vd, gmin)), wanted, "{vd} {gmin}");
            assert_eq!(d.known(vd, gmin).map(bits), Some(wanted), "{vd} {gmin}");
        }
        d.known[1] = d.known[0];
        assert!(d.known(-2.0, 1e-12).is_none());
        assert!(d.known(f64::NAN, 0.0).is_none());
    }

    #[test]
    fn slopes_match_finite_differences() {
        let d = diode(DiodeModel {
            cjo: 2e-12,
            tt: 5e-9,
            bv: Some(10.0),
            ..DiodeModel::default()
        });
        for vd in [-12.0, -10.5, -3.0, -0.2, 0.0, 0.3, 0.5, 0.6, 0.75] {
            let h = 1e-7;
            let (lo, hi) = (d.evaluate(vd - h, 0.0, true), d.evaluate(vd + h, 0.0, true));
            let mid = d.evaluate(vd, 0.0, true);
            let gd = (hi.cd - lo.cd) / (2.0 * h);
            let c = (hi.q - lo.q) / (2.0 * h);
            assert!(
                (gd - mid.gd).abs() <= 1e-5 * mid.gd.abs() + 1e-20,
                "gd at {vd}"
            );
            assert!((c - mid.c).abs() <= 1e-5 * mid.c.abs() + 1e-24, "c at {vd}");
        }
    }

    #[test]
    fn invalid_models_are_rejected() {
        for model in [
            DiodeModel {
                is: 0.0,
                ..DiodeModel::default()
            },
            DiodeModel {
                m: 1.0,
                ..DiodeModel::default()
            },
            DiodeModel {
                bv: Some(-5.0),
                ..DiodeModel::default()
            },
        ] {
            let err = Diode::new("D1", NodeId::GROUND, NodeId::GROUND, model, 1.0).unwrap_err();
            assert!(matches!(err, SimError::InvalidParameter { .. }), "{err}");
        }
        let mut model = DiodeModel::default();
        assert!(model.set("Cjo", 1e-12).is_ok());
        assert_eq!(model.cjo, 1e-12);
        assert!(model.set("ikf", 1.0).unwrap_err().contains("not a SPICE3"));
    }
}
