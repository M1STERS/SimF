//! Where a microcontroller's pins and inputs are in the circuit, and the electrical
//! values of its pins.

use std::fmt;
use std::sync::Arc;

use simf_core::NodeId;

/// The electrical values of a domain's pins at one supply voltage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Electrical {
    /// The output's resistance when it drives high (ohms), to the supply.
    pub rhigh: f64,
    /// The output's resistance when it drives low (ohms), to ground.
    pub rlow: f64,
    /// The pull-up resistance (ohms), to the supply.
    pub pull_up: f64,
    /// The pull-down resistance (ohms), to ground, of a [`Drive::Pad`](crate::Drive::Pad).
    pub pull_down: f64,
    /// A [`Drive::Pad`](crate::Drive::Pad)'s output resistances (ohms) at each strength,
    /// 0 to 3: high (to the supply), low (to ground).
    pub strengths: [(f64, f64); 4],
    /// A [`Drive::Pad`](crate::Drive::Pad)'s strong pull-ups (ohms), to the supply.
    pub strong_pull_ups: [f64; 2],
    /// The input reads high from this fraction of the supply up.
    pub rising: f64,
    /// The input reads low from this fraction of the supply down; not above `rising`.
    pub falling: f64,
}

/// A domain's electrical values as a function of its supply's voltage.
pub type ElectricalAt = Arc<dyn Fn(f64) -> Electrical + Send + Sync>;

/// The supply voltages a microcontroller's maker says it works at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SupplyRange {
    /// The lowest (volts).
    pub low: f64,
    /// The highest (volts).
    pub high: f64,
    /// Where the maker says so, for the message.
    pub source: &'static str,
}

/// Pins supplied alike: their outputs switch to `supply`, their inputs' thresholds are
/// fractions of it, and their electrical values follow its voltage (against the
/// microcontroller's ground).
#[derive(Clone)]
pub struct Domain {
    /// The name of the [`DigitalDriver`](simf_core::elements::DigitalDriver) device of
    /// its pins, which [`McuSystem::devices`](crate::McuSystem::devices) makes.
    pub device: String,
    /// The supply node.
    pub supply: NodeId,
    /// Its electrical values at a supply voltage.
    pub electrical: ElectricalAt,
    /// The supply's range: the first time point outside it while the microcontroller
    /// is not held in reset ([`Mcu::in_reset`](crate::Mcu::in_reset)) is warned of, once a run.
    /// `None` for no check.
    pub range: Option<SupplyRange>,
}

impl fmt::Debug for Domain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Domain")
            .field("device", &self.device)
            .field("supply", &self.supply)
            .field("range", &self.range)
            .finish_non_exhaustive()
    }
}

/// One side of a comparison: a node's voltage against the microcontroller's ground, or
/// a fixed voltage (an internal reference).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Probe {
    /// The voltage of this node.
    Node(NodeId),
    /// This many volts.
    Volts(f64),
}

/// A delay that follows a domain's supply, such as a comparator's propagation delay:
/// linear in the supply's voltage between two points, and the nearest point's outside
/// them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Delay {
    /// The domain whose supply it follows (an index in [`Wiring::domains`]).
    pub domain: usize,
    /// Two points (supply volts, seconds), the first at the lower voltage.
    pub points: [(f64, f64); 2],
}

impl Delay {
    /// The delay at a supply of `volts`, in seconds.
    pub fn at(&self, volts: f64) -> f64 {
        let [(v0, d0), (v1, d1)] = self.points;
        if volts <= v0 {
            d0
        } else if volts >= v1 {
            d1
        } else {
            d0 + (d1 - d0) * (volts - v0) / (v1 - v0)
        }
    }
}

/// What one input of a microcontroller reads from the circuit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    /// The level of pin `k`'s node, with the thresholds of the pin's domain.
    Pin(usize),
    /// The voltage of `node` against the ground, with fixed thresholds in volts, as a
    /// supply monitor reads it: high from `rising` up, low from `falling` down.
    Level {
        /// The node.
        node: NodeId,
        /// The rising threshold (volts).
        rising: f64,
        /// The falling threshold (volts), not above `rising`.
        falling: f64,
    },
    /// A comparator: high once `plus` is above `minus`, low once below it (no offset;
    /// only a numerical band of ±[`COMPARE_BAND`](crate::COMPARE_BAND), so equal
    /// voltages do not chatter). With a `delay`, what it reads changes that long after
    /// the crossing, at the supply's voltage then. At least one side is a node.
    Compare {
        /// The positive input.
        plus: Probe,
        /// The negative input.
        minus: Probe,
        /// The propagation delay, if any.
        delay: Option<Delay>,
    },
}

/// Where a microcontroller is in a circuit.
#[derive(Debug, Clone)]
pub struct Wiring {
    /// Its name, for messages, such as `X1 (atmega328p)`.
    pub name: String,
    /// The ground its voltages are read against.
    pub ground: NodeId,
    /// Its pins' domains.
    pub domains: Vec<Domain>,
    /// Pin `k`'s node and domain (an index in `domains`), for each pin.
    pub pins: Vec<(NodeId, usize)>,
    /// What input `k` reads, for each input; `None` for one that reads nothing, which
    /// stays low.
    pub inputs: Vec<Option<Input>>,
    /// The nodes whose voltages (against `ground`) it samples as numbers, such as an
    /// ADC's inputs and references: [`Mcu::set_sample`](crate::Mcu::set_sample) gives
    /// them in this order.
    pub analog: Vec<NodeId>,
}
