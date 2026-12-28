//! The SPICE3 voltage- and current-controlled switches (`S` and `W`).

use simf_core::{
    AcContext, AcSolution, Complex64, DcEdge, Device, Iteration, LoadContext, Mode, NodeId,
    NoiseSources, SetupContext, SimError, Slot, Solution, Stamper,
};

/// What controls a switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchKind {
    /// `S`: the voltage between two control nodes (`.model name SW`).
    Voltage,
    /// `W`: the current through a voltage source (`.model name CSW`).
    Current,
}

/// Parameters of a SPICE3 switch model (`SW` or `CSW`). The defaults are SPICE3's.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchModel {
    /// Voltage- or current-controlled.
    pub kind: SwitchKind,
    /// Threshold `VT` (volts) or `IT` (amperes).
    pub threshold: f64,
    /// Hysteresis `VH` (volts) or `IH` (amperes): the switch turns on above
    /// `threshold + hysteresis` and off below `threshold - hysteresis`.
    pub hysteresis: f64,
    /// On resistance `RON`, in ohms.
    pub ron: f64,
    /// Off resistance `ROFF`, in ohms. `None`: `1/gmin`.
    pub roff: Option<f64>,
}

impl SwitchModel {
    /// A model with SPICE3's defaults: threshold and hysteresis 0, `RON` = 1 Ω,
    /// `ROFF` = 1/gmin.
    pub fn new(kind: SwitchKind) -> Self {
        Self {
            kind,
            threshold: 0.0,
            hysteresis: 0.0,
            ron: 1.0,
            roff: None,
        }
    }

    /// Sets a parameter by its SPICE name (any case).
    pub fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
        let key = name.to_ascii_lowercase();
        match (self.kind, key.as_str()) {
            (SwitchKind::Voltage, "vt") | (SwitchKind::Current, "it") => self.threshold = value,
            (SwitchKind::Voltage, "vh") | (SwitchKind::Current, "ih") => self.hysteresis = value,
            (_, "ron") => self.ron = value,
            (_, "roff") => self.roff = Some(value),
            (SwitchKind::Voltage, _) => {
                return Err(format!(
                    "`{name}` is not a SPICE3 voltage-controlled switch parameter (VT, VH, RON, ROFF)"
                ));
            }
            (SwitchKind::Current, _) => {
                return Err(format!(
                    "`{name}` is not a SPICE3 current-controlled switch parameter (IT, IH, RON, ROFF)"
                ));
            }
        }
        Ok(())
    }

    /// Checks that every parameter is in range.
    pub fn validate(&self) -> Result<(), String> {
        let (t, h) = match self.kind {
            SwitchKind::Voltage => ("VT", "VH"),
            SwitchKind::Current => ("IT", "IH"),
        };
        if !self.threshold.is_finite() {
            return Err(format!(
                "{t} must be a finite number, got {}",
                self.threshold
            ));
        }
        if !(self.hysteresis.is_finite() && self.hysteresis >= 0.0) {
            return Err(format!(
                "{h} must not be negative, got {} (a negative {h} is LTspice's smooth transition, which is not a SPICE3 switch)",
                self.hysteresis
            ));
        }
        if !(self.ron.is_finite() && self.ron > 0.0) {
            return Err(format!("RON must be positive, got {}", self.ron));
        }
        if let Some(roff) = self.roff
            && !(roff.is_finite() && roff > 0.0)
        {
            return Err(format!("ROFF must be positive, got {roff}"));
        }
        Ok(())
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

/// A switch (`S` or `W`) between two nodes, as in SPICE3.
///
/// Its resistance is `RON` or `ROFF`. It turns on when the control is above
/// `threshold + hysteresis`, off when it is below `threshold - hysteresis`, and keeps its
/// state in between. Within a Newton solve the state follows the iterates; a change of
/// state means the iteration has not converged. Every time step starts from the state
/// of the last accepted time point. `I(S)` flows from the first node to the second.
///
/// A DC solution from scratch first settles the state without hysteresis, as SPICE3's
/// `MODEINITJCT`/`MODEINITFIX` phases do: the switch is on when the control is above
/// `threshold + hysteresis`, or, if it was given `on`, unless the control is below
/// `threshold - hysteresis`. Once that state no longer changes, hysteresis applies.
#[derive(Debug, Clone)]
pub struct Switch {
    name: String,
    p: NodeId,
    n: NodeId,
    control: Control,
    model: SwitchModel,
    /// Whether a DC solution from scratch starts with the switch on (`on`, rather than
    /// the default `off`).
    initially_on: bool,
    slots: [Slot; 4],
    /// The state of the current Newton iterate.
    on: bool,
    /// Whether the state is still being settled by the initial rule (from a cold start
    /// until the state stops changing).
    settling: bool,
    /// The state at the last accepted time point.
    accepted: bool,
}

impl Switch {
    /// A voltage-controlled switch (`S`) between `p` and `n`, controlled by
    /// `V(cp) - V(cn)`.
    pub fn voltage_controlled(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        (cp, cn): (NodeId, NodeId),
        model: SwitchModel,
    ) -> Result<Self, SimError> {
        Self::new(name.into(), p, n, Control::Voltage { p: cp, n: cn }, model)
    }

    /// A current-controlled switch (`W`) between `p` and `n`, controlled by the current
    /// through the voltage source `source`.
    pub fn current_controlled(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        source: impl Into<String>,
        model: SwitchModel,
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
        model: SwitchModel,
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
            initially_on: false,
            slots: [Slot::NONE; 4],
            on: false,
            settling: false,
            accepted: false,
        })
    }

    /// Starts DC solutions from scratch with the switch on (SPICE's `on` keyword).
    pub fn initially_on(mut self) -> Self {
        self.initially_on = true;
        self
    }

    /// The model parameters.
    pub fn model(&self) -> &SwitchModel {
        &self.model
    }

    /// Whether the switch is on in the latest iterate.
    pub fn is_on(&self) -> bool {
        self.on
    }

    fn control_value(&self, x: Solution<'_>) -> f64 {
        match &self.control {
            Control::Voltage { p, n } => x.voltage(*p) - x.voltage(*n),
            Control::Current { row, .. } => x.unknown(*row),
        }
    }

    /// The state for control value `v`, starting from state `from`.
    fn next_state(&self, v: f64, from: bool) -> bool {
        let (t, h) = (self.model.threshold, self.model.hysteresis);
        if v > t + h {
            true
        } else if v < t - h {
            false
        } else {
            from
        }
    }

    /// The state at the start of a DC solution from scratch: the `on`/`off` keyword,
    /// unless the control is beyond the trip point the other way.
    fn initial_state(&self, v: f64) -> bool {
        let (t, h) = (self.model.threshold, self.model.hysteresis);
        if self.initially_on {
            v >= t - h
        } else {
            v > t + h
        }
    }

    fn conductance(&self, gmin: f64) -> f64 {
        if self.on {
            1.0 / self.model.ron
        } else {
            self.model.roff.map_or(gmin, |roff| 1.0 / roff)
        }
    }
}

impl Device for Switch {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        out.push(DcEdge::Conductive(self.p, self.n));
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        // It only reads its control: the equations have no slope there.
        match &mut self.control {
            Control::Voltage { p, n } => {
                ctx.uses(p.row());
                ctx.uses(n.row());
            }
            Control::Current { source, row } => {
                *row = ctx
                    .branch_of(source)
                    .ok_or_else(|| SimError::InvalidControl {
                        device: self.name.clone(),
                        control: source.clone(),
                    })?;
                ctx.uses(Some(*row));
            }
        }
        self.slots = ctx.conductance_slots(self.p, self.n);
        Ok(())
    }

    fn is_nonlinear(&self) -> bool {
        true
    }

    fn linearize(&mut self, ctx: &LoadContext<'_>) -> bool {
        let v = self.control_value(ctx.x);
        let (from, state) = match ctx.iteration {
            Iteration::Junction => {
                self.settling = true;
                let state = self.initial_state(v);
                (state, state)
            }
            Iteration::Next if self.settling => {
                let state = self.initial_state(v);
                self.settling = state != self.on;
                (self.on, state)
            }
            // A time step starts from the accepted state, not from a rejected attempt.
            Iteration::FromSolution if ctx.mode == Mode::Transient => {
                self.settling = false;
                (self.accepted, self.next_state(v, self.accepted))
            }
            Iteration::FromSolution | Iteration::Next => {
                self.settling = false;
                (self.on, self.next_state(v, self.on))
            }
        };
        self.on = state;
        state != from
    }

    fn steady_until(&self, _time: f64) -> f64 {
        f64::INFINITY
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        s.conductance(&self.slots, self.conductance(ctx.gmin));
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        let v = ctx.x.voltage(self.p) - ctx.x.voltage(self.n);
        out.push(self.conductance(ctx.gmin) * v);
    }

    fn currents_ac(
        &self,
        ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        // The switch keeps the state of the operating point: a resistor.
        let v = x.voltage(self.p) - x.voltage(self.n);
        out.push(v * self.conductance(ctx.gmin));
    }

    fn noise(&self, ctx: &AcContext<'_>, sources: &mut NoiseSources) {
        sources.thermal(self.p, self.n, self.conductance(ctx.gmin));
    }

    fn accept(&mut self, ctx: &LoadContext<'_>) {
        if ctx.mode == (Mode::TransientOp { uic: true }) {
            // Nothing was solved: the state comes from the initial conditions.
            self.on = self.initial_state(self.control_value(ctx.x));
        }
        self.accepted = self.on;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(kind: SwitchKind) -> SwitchModel {
        let mut m = SwitchModel::new(kind);
        m.threshold = 2.5;
        m.hysteresis = 0.5;
        m
    }

    #[test]
    fn hysteresis_keeps_the_state_inside_the_band() {
        let ground = (NodeId::GROUND, NodeId::GROUND);
        let s =
            Switch::voltage_controlled("S1", ground, ground, model(SwitchKind::Voltage)).unwrap();
        assert!(s.next_state(3.01, false));
        assert!(!s.next_state(2.99, false));
        assert!(s.next_state(2.01, true));
        assert!(!s.next_state(1.99, true));
        assert!(!s.initial_state(2.5));
        assert!(s.clone().initially_on().initial_state(2.5));
        assert!(!s.initially_on().initial_state(1.9));
    }

    #[test]
    fn models_are_checked() {
        let mut m = SwitchModel::new(SwitchKind::Voltage);
        assert!(m.set("it", 1.0).unwrap_err().contains("VT, VH"));
        assert!(m.set("Ron", 0.1).is_ok());
        m.hysteresis = -1.0;
        assert!(m.validate().unwrap_err().contains("smooth transition"));
        let ground = (NodeId::GROUND, NodeId::GROUND);
        let err =
            Switch::current_controlled("W1", ground, "V1", SwitchModel::new(SwitchKind::Voltage))
                .unwrap_err();
        assert!(err.to_string().contains("CSW"), "{err}");
    }
}
