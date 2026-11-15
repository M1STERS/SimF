//! Ideal primitive elements: resistor, capacitor, inductor and coupling, independent
//! sources, the four linear controlled sources and their polynomial (`POLY`) form,
//! behavioral sources, whose value is a formula, and the drivers through which
//! event-driven parts set analog nodes.
//!
//! Sign conventions follow SPICE:
//! - Element currents are positive when they flow from the first node, through the
//!   element, to the second node. A voltage source that delivers power therefore
//!   reports a negative current.
//! - A positive current source value pushes current out of its second node.

mod behavioral;
mod capacitor;
mod controlled;
mod digital_driver;
mod inductor;
mod poly;
mod resistor;
mod sources;
mod state_switch;

pub use behavioral::{Behavioral, Quantity};
pub use capacitor::Capacitor;
pub use controlled::{Cccs, Ccvs, Vccs, Vcvs};
pub use digital_driver::DigitalDriver;
pub use inductor::{Inductor, MutualInductance};
pub use poly::{PolyInputs, PolyOutput, PolySource};
pub use resistor::Resistor;
pub use sources::{CurrentSource, VoltageSource};
pub use state_switch::StateSwitch;

use crate::{NodeId, SetupContext, SimError, Slot, Stamper};

/// Rejects NaN and infinite parameters.
fn finite(device: &str, what: &str, value: f64) -> Result<f64, SimError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(SimError::InvalidParameter {
            device: device.to_string(),
            reason: format!("{what} must be a finite number, got {value}"),
        })
    }
}

/// The entries shared by every element that imposes a voltage `V(p) - V(n)` through a
/// branch-current unknown `k`: the branch current enters the KCL rows of `p` and `n`,
/// and row `k` holds the branch equation.
#[derive(Debug, Clone, Copy)]
struct VoltageBranch {
    k: usize,
    slots: [Slot; 4],
}

impl VoltageBranch {
    const UNSET: VoltageBranch = VoltageBranch {
        k: usize::MAX,
        slots: [Slot::NONE; 4],
    };

    fn setup(ctx: &mut SetupContext<'_>, p: NodeId, n: NodeId) -> Self {
        let k = ctx.branch(0);
        let slots = [
            ctx.slot(p.row(), Some(k)),
            ctx.slot(n.row(), Some(k)),
            ctx.slot(Some(k), p.row()),
            ctx.slot(Some(k), n.row()),
        ];
        Self { k, slots }
    }

    /// Stamps `I(k)` into the KCL rows and `V(p) - V(n)` into row `k`. The caller adds
    /// the rest of the branch equation.
    fn stamp(&self, s: &mut Stamper<'_>) {
        s.add(self.slots[0], 1.0);
        s.add(self.slots[1], -1.0);
        s.add(self.slots[2], 1.0);
        s.add(self.slots[3], -1.0);
    }
}
