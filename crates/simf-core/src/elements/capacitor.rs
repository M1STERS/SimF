use super::finite;
use crate::{
    AcContext, AcSolution, AcStamper, Complex64, DcEdge, Device, LoadContext, Mode, NodeId,
    SetupContext, SimError, Slot, Stamper, StateHistory,
};

/// An ideal linear capacitor (`C`).
///
/// At DC it is open; in a transient it integrates its charge `q = C·v` with
/// the analysis' integration method. `I(C)` is positive from `p`, through the
/// capacitor, to `n`.
#[derive(Debug, Clone)]
pub struct Capacitor {
    name: String,
    p: NodeId,
    n: NodeId,
    capacitance: f64,
    initial_voltage: Option<f64>,
    slots: [Slot; 4],
    charge: StateHistory,
}

impl Capacitor {
    /// Creates a capacitor of `capacitance` farads between `p` and `n`.
    pub fn new(
        name: impl Into<String>,
        p: NodeId,
        n: NodeId,
        capacitance: f64,
    ) -> Result<Self, SimError> {
        let name = name.into();
        let capacitance = finite(&name, "capacitance", capacitance)?;
        if capacitance <= 0.0 {
            return Err(SimError::InvalidParameter {
                device: name,
                reason: format!("capacitance must be positive, got {capacitance}"),
            });
        }
        Ok(Self {
            name,
            p,
            n,
            capacitance,
            initial_voltage: None,
            slots: [Slot::NONE; 4],
            charge: StateHistory::default(),
        })
    }

    /// Sets the initial voltage (`ic=`) a transient with `uic` starts from. Without
    /// `uic` it is ignored, as in SPICE3: the transient starts from the operating point.
    pub fn with_initial_voltage(mut self, volts: f64) -> Result<Self, SimError> {
        self.initial_voltage = Some(finite(&self.name, "initial voltage", volts)?);
        Ok(self)
    }

    /// Capacitance in farads.
    pub fn capacitance(&self) -> f64 {
        self.capacitance
    }

    fn voltage(&self, ctx: &LoadContext<'_>) -> f64 {
        ctx.x.voltage(self.p) - ctx.x.voltage(self.n)
    }
}

impl Device for Capacitor {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        out.push(DcEdge::Capacitive(self.p, self.n));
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

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        // Open at DC: nothing to stamp.
        if let Some(integration) = ctx.integration {
            // i = a0·C·v + rest: a conductance plus a current from p to n.
            let (a0, rest) = self.charge.companion(integration);
            s.conductance(&self.slots, a0 * self.capacitance);
            s.add_rhs(self.p.row(), -rest);
            s.add_rhs(self.n.row(), rest);
        }
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(match ctx.mode {
            Mode::Transient => self.charge.rate(),
            Mode::Dc | Mode::TransientOp { .. } => 0.0,
        });
    }

    fn load_ac(&self, _ctx: &AcContext<'_>, s: &mut AcStamper<'_>) {
        s.capacitance(&self.slots, self.capacitance);
    }

    fn currents_ac(
        &self,
        _ctx: &AcContext<'_>,
        omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        // i = jω·C·v
        let v = x.voltage(self.p) - x.voltage(self.n);
        out.push(Complex64::new(0.0, omega * self.capacitance) * v);
    }

    fn accept(&mut self, ctx: &LoadContext<'_>) {
        let q = self.capacitance * self.voltage(ctx);
        match (ctx.mode, ctx.integration) {
            (Mode::TransientOp { uic }, _) => {
                let v = match self.initial_voltage {
                    Some(ic) if uic => ic,
                    _ => self.voltage(ctx),
                };
                self.charge.reset(self.capacitance * v);
            }
            (Mode::Transient, Some(integration)) => self.charge.accept(integration, q),
            _ => {}
        }
    }

    fn truncation_step(&mut self, ctx: &LoadContext<'_>) -> f64 {
        match ctx.integration {
            Some(integration) => self
                .charge
                .truncation_step(integration, self.capacitance * self.voltage(ctx)),
            None => f64::INFINITY,
        }
    }
}
