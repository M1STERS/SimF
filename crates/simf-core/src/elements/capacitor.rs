use super::finite;
use crate::{
    DcEdge, Device, LoadContext, Mode, NodeId, SetupContext, SimError, Slot, Stamper, StateHistory,
};

/// At DC every capacitor conducts `C × 1e-12` siemens. It makes no
/// measurable difference in normal circuits, but it decides the DC voltage of nodes
/// that only capacitors connect (series capacitors share the voltage by capacitance).
const DC_CONDUCTANCE_PER_FARAD: f64 = 1e-12;

/// During the initial operating point of a transient, a capacitor with `ic=` acts as a
/// voltage source of that value with this series resistance.
const IC_SERIES_RESISTANCE: f64 = 1e-3;

/// An ideal linear capacitor (`C`).
///
/// At DC it is (almost) open; in a transient it integrates its charge `q = C·v` with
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

    /// Sets the initial voltage (`ic=`) the transient starts from.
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

    /// The current the DC model draws: the leakage, plus the `ic=` source
    /// during a transient's initial operating point.
    fn dc_current(&self, ctx: &LoadContext<'_>) -> f64 {
        let v = self.voltage(ctx);
        let mut i = self.capacitance * DC_CONDUCTANCE_PER_FARAD * v;
        if let (Mode::TransientOp, Some(ic)) = (ctx.mode, self.initial_voltage) {
            i += (v - ic) / IC_SERIES_RESISTANCE;
        }
        i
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

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        match ctx.integration {
            None => {
                s.conductance(&self.slots, self.capacitance * DC_CONDUCTANCE_PER_FARAD);
                if let (Mode::TransientOp, Some(ic)) = (ctx.mode, self.initial_voltage) {
                    let g = 1.0 / IC_SERIES_RESISTANCE;
                    s.conductance(&self.slots, g);
                    s.add_rhs(self.p.row(), g * ic);
                    s.add_rhs(self.n.row(), -g * ic);
                }
            }
            Some(integration) => {
                // i = a0·C·v + rest: a conductance plus a current from p to n.
                let (a0, rest) = self.charge.companion(integration);
                s.conductance(&self.slots, a0 * self.capacitance);
                s.add_rhs(self.p.row(), -rest);
                s.add_rhs(self.n.row(), rest);
            }
        }
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(match ctx.mode {
            Mode::Transient => self.charge.rate(),
            Mode::Dc | Mode::TransientOp => self.dc_current(ctx),
        });
    }

    fn accept(&mut self, ctx: &LoadContext<'_>) {
        let q = self.capacitance * self.voltage(ctx);
        match (ctx.mode, ctx.integration) {
            (Mode::TransientOp, _) => {
                let v = self.initial_voltage.unwrap_or_else(|| self.voltage(ctx));
                self.charge.reset(self.capacitance * v);
            }
            (Mode::Transient, Some(integration)) => self.charge.accept(integration, q),
            _ => {}
        }
    }

    fn truncation_step(&self, ctx: &LoadContext<'_>) -> f64 {
        match ctx.integration {
            Some(integration) => self
                .charge
                .truncation_step(integration, self.capacitance * self.voltage(ctx)),
            None => f64::INFINITY,
        }
    }
}
