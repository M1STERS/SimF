use super::{VoltageBranch, finite};
use crate::{
    AcContext, AcSolution, AcStamper, Complex64, DcEdge, Device, LoadContext, Mode, NodeId,
    NoiseSources, SetupContext, SimError, Slot, Stamper, StateHistory,
};

/// A linear inductor (`L`) with an optional series resistance.
///
/// It has a branch-current unknown and the branch equation
/// `V(p) - V(n) = Rser·I + dΦ/dt`, with flux `Φ = L·I`. At DC it is a short circuit (or
/// a resistor `Rser`). `I(L)` is positive from `p`, through the inductor, to `n`.
///
/// Without [`Inductor::with_series_resistance`] the inductor is ideal, as in SPICE3.
#[derive(Debug, Clone)]
pub struct Inductor {
    name: String,
    p: NodeId,
    n: NodeId,
    inductance: f64,
    series_resistance: f64,
    initial_current: Option<f64>,
    branch: VoltageBranch,
    diagonal: Slot,
    flux: StateHistory,
}

impl Inductor {
    /// Creates an ideal inductor of `inductance` henries between `p` and `n`.
    pub fn new(
        name: impl Into<String>,
        p: NodeId,
        n: NodeId,
        inductance: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let inductance = finite(&name, "inductance", inductance)?;
        if inductance <= 0.0 {
            return Err(SimError::InvalidParameter {
                device: name,
                reason: format!("inductance must be positive, got {inductance}"),
            });
        }
        Ok(Self {
            name,
            p,
            n,
            inductance,
            series_resistance: 0.0,
            initial_current: None,
            branch: VoltageBranch::UNSET,
            diagonal: Slot::NONE,
            flux: StateHistory::default(),
        })
    }

    /// Adds a series resistance (`Rser=`) in ohms.
    pub fn with_series_resistance(mut self, ohms: f64) -> Result<Self, SimError> {
        let ohms = finite(&self.name, "series resistance", ohms)?;
        if ohms < 0.0 {
            return Err(SimError::InvalidParameter {
                device: self.name,
                reason: format!("series resistance must not be negative, got {ohms}"),
            });
        }
        self.series_resistance = ohms;
        Ok(self)
    }

    /// Sets the initial current (`ic=`) a transient with `uic` starts from. Without
    /// `uic` it is ignored, as in SPICE3: the transient starts from the operating point.
    pub fn with_initial_current(mut self, amperes: f64) -> Result<Self, SimError> {
        self.initial_current = Some(finite(&self.name, "initial current", amperes)?);
        Ok(self)
    }

    /// Inductance in henries.
    pub fn inductance(&self) -> f64 {
        self.inductance
    }

    /// Series resistance in ohms.
    pub fn series_resistance(&self) -> f64 {
        self.series_resistance
    }

    fn current(&self, ctx: &LoadContext<'_>) -> f64 {
        ctx.x.unknown(self.branch.k)
    }
}

impl Device for Inductor {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        // An ideal inductor is a short circuit at DC, just like a 0 V source.
        out.push(if self.series_resistance > 0.0 {
            DcEdge::Conductive(self.p, self.n)
        } else {
            DcEdge::VoltageDefined(self.p, self.n)
        });
    }

    fn branch_count(&self) -> usize {
        1
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        self.branch = VoltageBranch::setup(ctx, self.p, self.n);
        let k = Some(self.branch.k);
        self.diagonal = ctx.slot(k, k);
        Ok(())
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        let [pk, nk, kp, kn] = self.branch.slots;
        let k = Some(self.branch.k);
        // The branch current leaves p and enters n.
        s.add(pk, 1.0);
        s.add(nk, -1.0);
        match ctx.integration {
            None => {
                // V(p) - V(n) - Rser·I = 0
                s.add(kp, 1.0);
                s.add(kn, -1.0);
                s.add(self.diagonal, -self.series_resistance);
            }
            Some(integration) => {
                // V(p) - V(n) - (Rser + a0·L)·I = rest
                let (a0, rest) = self.flux.companion(integration);
                s.add(kp, 1.0);
                s.add(kn, -1.0);
                s.add(
                    self.diagonal,
                    -(self.series_resistance + a0 * self.inductance),
                );
                s.add_rhs(k, rest);
            }
        }
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(self.current(ctx));
    }

    fn load_ac(&self, _ctx: &AcContext<'_>, s: &mut AcStamper<'_>) {
        // V(p) - V(n) - (Rser + jω·L)·I = 0: the flux L·I enters the branch equation.
        s.add(self.diagonal, -self.inductance);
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

    fn noise(&self, _ctx: &AcContext<'_>, sources: &mut NoiseSources) {
        // Also at 0 Ω, so that the runs of a `.step` of `Rser` have the same signals.
        sources.thermal_in_branch(self.branch.k, self.series_resistance);
    }

    fn apply_initial_conditions(&self, x: &mut [f64]) {
        if let Some(ic) = self.initial_current {
            x[self.branch.k] = ic;
        }
    }

    fn accept(&mut self, ctx: &LoadContext<'_>) {
        let flux = self.inductance * self.current(ctx);
        match (ctx.mode, ctx.integration) {
            (Mode::TransientOp { .. }, _) => self.flux.reset(flux),
            (Mode::Transient, Some(integration)) => self.flux.accept(integration, flux),
            _ => {}
        }
    }

    fn truncation_step(&mut self, ctx: &LoadContext<'_>) -> f64 {
        match ctx.integration {
            Some(integration) => self
                .flux
                .truncation_step(integration, self.inductance * self.current(ctx)),
            None => f64::INFINITY,
        }
    }
}

/// One coupled pair inside a [`MutualInductance`].
#[derive(Debug, Clone)]
struct CoupledPair {
    /// Branch rows of the two inductors.
    rows: [usize; 2],
    /// Mutual inductance `k·√(La·Lb)`.
    mutual: f64,
    /// Entries (a, b) and (b, a).
    slots: [Slot; 2],
    /// Flux `M·I(b)` linked by `a`, and `M·I(a)` linked by `b`.
    flux: [StateHistory; 2],
}

/// Magnetic coupling between inductors (`K`). SPICE3 couples two inductors per `K`;
/// LTspice syntax lets one `K` list several, and then every pair is coupled with the
/// same coefficient `k`. The mutual inductance of a pair is `M = k·√(La·Lb)`, and both
/// inductors' currents enter their first node at the dotted end.
///
/// Each inductor sees the extra flux `M·I(other)`. Because the integration formulas
/// are linear, those fluxes are integrated here, separately from the inductors' own.
#[derive(Debug, Clone)]
pub struct MutualInductance {
    name: String,
    inductors: Vec<(String, f64)>,
    coupling: f64,
    pairs: Vec<CoupledPair>,
}

impl MutualInductance {
    /// Couples the named inductors (name and inductance in henries) with coefficient
    /// `coupling` (`|k| ≤ 1`). The names must be inductors of the same circuit.
    pub fn new(
        name: impl Into<String>,
        inductors: Vec<(String, f64)>,
        coupling: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let invalid = |reason: String| SimError::InvalidParameter {
            device: name.clone(),
            reason,
        };
        let coupling = finite(&name, "coupling coefficient", coupling)?;
        if coupling.abs() > 1.0 {
            return Err(invalid(format!(
                "the coupling coefficient must be between -1 and 1, got {coupling}"
            )));
        }
        if inductors.len() < 2 {
            return Err(invalid("couples fewer than two inductors".into()));
        }
        for (i, (inductor, inductance)) in inductors.iter().enumerate() {
            if !(inductance.is_finite() && *inductance > 0.0) {
                return Err(invalid(format!(
                    "the inductance of `{inductor}` must be positive, got {inductance}"
                )));
            }
            if inductors[..i]
                .iter()
                .any(|(other, _)| other.eq_ignore_ascii_case(inductor))
            {
                return Err(invalid(format!("couples `{inductor}` twice")));
            }
        }
        Ok(Self {
            name,
            inductors,
            coupling,
            pairs: Vec::new(),
        })
    }

    /// The coupling coefficient `k`.
    pub fn coupling(&self) -> f64 {
        self.coupling
    }
}

impl Device for MutualInductance {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, _out: &mut Vec<DcEdge>) {}

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        let mut rows = Vec::with_capacity(self.inductors.len());
        for (inductor, _) in &self.inductors {
            let row = ctx
                .branch_of(inductor)
                .ok_or_else(|| SimError::InvalidParameter {
                    device: self.name.clone(),
                    reason: format!("`{inductor}` is not an inductor in this circuit"),
                })?;
            rows.push(row);
        }
        self.pairs.clear();
        for a in 0..rows.len() {
            for b in a + 1..rows.len() {
                let (ra, rb) = (rows[a], rows[b]);
                self.pairs.push(CoupledPair {
                    rows: [ra, rb],
                    mutual: self.coupling * (self.inductors[a].1 * self.inductors[b].1).sqrt(),
                    slots: [ctx.slot(Some(ra), Some(rb)), ctx.slot(Some(rb), Some(ra))],
                    flux: [StateHistory::default(); 2],
                });
            }
        }
        Ok(())
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        let Some(integration) = ctx.integration else {
            // No contribution at DC: the fluxes are constant.
            return;
        };
        for pair in &self.pairs {
            for side in 0..2 {
                let (a0, rest) = pair.flux[side].companion(integration);
                s.add(pair.slots[side], -a0 * pair.mutual);
                s.add_rhs(Some(pair.rows[side]), rest);
            }
        }
    }

    fn load_ac(&self, _ctx: &AcContext<'_>, s: &mut AcStamper<'_>) {
        // Each inductor's branch equation gains the flux M·I(other).
        for pair in &self.pairs {
            for side in 0..2 {
                s.add(pair.slots[side], -pair.mutual);
            }
        }
    }

    fn accept(&mut self, ctx: &LoadContext<'_>) {
        for pair in &mut self.pairs {
            for side in 0..2 {
                let other = pair.rows[1 - side];
                let flux = pair.mutual * ctx.x.unknown(other);
                match (ctx.mode, ctx.integration) {
                    (Mode::TransientOp { .. }, _) => pair.flux[side].reset(flux),
                    (Mode::Transient, Some(integration)) => {
                        pair.flux[side].accept(integration, flux);
                    }
                    _ => {}
                }
            }
        }
    }

    fn truncation_step(&mut self, ctx: &LoadContext<'_>) -> f64 {
        let Some(integration) = ctx.integration else {
            return f64::INFINITY;
        };
        self.pairs
            .iter()
            .flat_map(|pair| {
                (0..2).map(move |side| {
                    let flux = pair.mutual * ctx.x.unknown(pair.rows[1 - side]);
                    pair.flux[side].truncation_step(integration, flux)
                })
            })
            .fold(f64::INFINITY, f64::min)
    }
}
