//! # simf-digital
//!
//! SimF's event-driven digital engine. A digital circuit is made of **nets** and
//! **parts** (gates, Schmitt triggers, flip-flops, tri-state buffers, truth tables).
//! Nothing is computed between events: a change of a net is an event, and it schedules
//! the changes it causes.
//!
//! - **Values** are 0, 1, X (unknown) and Z (floating). An input reads a floating net
//!   as unknown, and a known input that decides a gate wins over unknown ones.
//! - **Delays are inertial**, as those of LTspice's gates and VHDL's default: an output
//!   changes `td` after the input change that caused it, and only if the inputs held
//!   meanwhile. A pulse shorter than `td` does not get through.
//! - **Outputs ramp** over their rise or fall time, between their levels; each load
//!   reads the new value when the ramp reaches that load's threshold, so loads with
//!   different thresholds switch at different times, as on a real wire.
//! - **The operating point** is found by evaluating every part with no delay until
//!   nothing changes; a loop with no consistent state is an error naming it.
//!
//! [`DigitalSystem`] joins an engine to the analog circuit of `simf-core`, as one of its
//! [subsystems](simf_core::subsystem): where an analog voltage crosses an input's
//! threshold, it drives the input's net from outside ([`Engine::drive`]); where an
//! output is on an analog node, a driver device puts the output's level on it. A part
//! can follow its supply, as a CMOS IC's do: its levels and thresholds are fractions of
//! the supply, and its delays, output resistances and thresholds a function of the
//! supply's voltage ([`DigitalSystem::timed`]).

mod engine;
mod error;
mod logic;
mod part;
mod system;

pub use engine::{Engine, NetId, PartId, Transition};
pub use error::DigitalError;
pub use logic::{Gate, Logic};
pub use part::{Function, MAX_INPUTS, Part, Timing, TruthTable};
pub use system::{Conductances, DigitalSystem, FLOATING, SupplyTiming};
