//! Stamping the linearization of a device current that depends on several voltages.
//!
//! A multi-terminal device (a transistor) is described as currents flowing between its
//! nodes, each a nonlinear function of a few controlling voltages. Around the operating
//! point `v*` where the device was linearized, a current from `from` to `to` becomes
//!
//! ```text
//! i(v) ≈ i(v*) + Σ_k g_k·(v_k - v_k*)        g_k = ∂i/∂v_k
//! ```
//!
//! which is a voltage-controlled current source for each `g_k` plus a constant current.
//! [`Branch`] reserves the matrix entries once and stamps that.

use simf_core::{NodeId, SetupContext, Slot, Stamper};

/// A controlling voltage: `V(p) - V(n)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Port {
    pub p: NodeId,
    pub n: NodeId,
}

impl Port {
    pub fn new(p: NodeId, n: NodeId) -> Self {
        Self { p, n }
    }
}

/// A current from `from` to `to` (through the device) that depends on the voltages of
/// `N` ports.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Branch<const N: usize> {
    from: NodeId,
    to: NodeId,
    /// For each port: (from,p), (from,n), (to,p), (to,n).
    slots: [[Slot; 4]; N],
}

impl<const N: usize> Branch<N> {
    /// A branch whose matrix entries are not reserved; stamping it does nothing.
    pub fn unconnected() -> Self {
        Self {
            from: NodeId::GROUND,
            to: NodeId::GROUND,
            slots: [[Slot::NONE; 4]; N],
        }
    }

    /// Reserves the entries for a current from `from` to `to` controlled by `ports`.
    pub fn setup(ctx: &mut SetupContext<'_>, from: NodeId, to: NodeId, ports: [Port; N]) -> Self {
        let (f, t) = (from.row(), to.row());
        let slots = ports.map(|port| {
            let (p, n) = (port.p.row(), port.n.row());
            [
                ctx.slot(f, p),
                ctx.slot(f, n),
                ctx.slot(t, p),
                ctx.slot(t, n),
            ]
        });
        Self { from, to, slots }
    }

    /// Stamps `i ≈ current + Σ slopes[k]·(v_k - at[k])`: the current at the operating
    /// point `at` (the port voltages it was evaluated at) and its partial derivatives.
    pub fn stamp(&self, s: &mut Stamper<'_>, current: f64, slopes: [f64; N], at: [f64; N]) {
        let mut constant = current;
        for ((slots, g), v) in self.slots.iter().zip(slopes).zip(at) {
            s.add(slots[0], g);
            s.add(slots[1], -g);
            s.add(slots[2], -g);
            s.add(slots[3], g);
            constant -= g * v;
        }
        // The constant part leaves `from` and enters `to`.
        s.add_rhs(self.from.row(), -constant);
        s.add_rhs(self.to.row(), constant);
    }
}

/// The current the linearization `current + Σ slopes[k]·(v_k - at[k])` predicts at the
/// port voltages `v`.
pub(crate) fn predict<const N: usize>(
    current: f64,
    slopes: [f64; N],
    at: [f64; N],
    v: [f64; N],
) -> f64 {
    current
        + slopes
            .iter()
            .zip(at.iter().zip(v))
            .map(|(g, (a, b))| g * (b - a))
            .sum::<f64>()
}

/// SPICE's device convergence test: the current `predicted` at the new iterate is within
/// `reltol·max(|predicted|, |current|) + abstol` of the `current` at the operating point.
pub(crate) fn close(predicted: f64, current: f64, reltol: f64, abstol: f64) -> bool {
    (predicted - current).abs() <= reltol * predicted.abs().max(current.abs()) + abstol
}
