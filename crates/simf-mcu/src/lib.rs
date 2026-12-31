//! # simf-mcu
//!
//! Microcontrollers in SimF's circuits, whatever their core: what the scheduler needs of
//! one (the [`Mcu`] trait), where its pins and inputs are in the circuit ([`Wiring`]),
//! and the [`Subsystem`](simf_core::Subsystem) that joins the two ([`McuSystem`]).
//!
//! - **Pins** are outputs of [`DigitalDriver`](simf_core::elements::DigitalDriver)
//!   devices, one per supply domain, each a CMOS stage switched to its supply: high and
//!   low through their resistances, a pull-up through its resistor, an input through
//!   1 TΩ. The resistances and the inputs' thresholds follow the supply's voltage,
//!   sampled at every solution ([`Electrical`]): the thresholds at once, a pin's
//!   resistance at once at a DC solution and from its next change on in a transient.
//! - **Inputs** are watches: a pin's node against fractions of its supply, a supply
//!   against fixed thresholds (a power-on or brown-out detector), or one voltage against
//!   another (a comparator, with a delay that may follow a supply). Their crossings are
//!   located to a quarter of the processor's clock period.
//! - **Samples** are voltages read as numbers at an instant the processor names (an
//!   ADC's sample-and-hold): a time point of the solver is put there, and the processor
//!   waits for it.
//! - **The scheduler** runs the program ahead of the circuit's solver, to the end of the
//!   solver's next step at most, stopping at the first change of a pin, which becomes a
//!   breakpoint; it keeps snapshots, and when an input changes at a time it has passed,
//!   it goes back to the last snapshot before then and runs again ([`Speculation`]).
//! - **At a DC solution** the processor is held in reset; a transient starts it at time
//!   0.
//! - **Firmware from source code** is compiled with arduino-cli, found on the user's
//!   machine ([`arduino`]), or from a Rust project with cargo ([`cargo`]).

pub mod arduino;
pub mod cargo;
pub mod crates;
pub mod esp;
mod framing;
pub mod host;
mod mcu;
pub mod progress;
mod serial;
mod system;
mod wiring;

pub use framing::Framing;
pub use mcu::{Change, Drive, Mcu, Ticks};
pub use serial::SerialEvent;
pub use system::{Activity, COMPARE_BAND, FLOATING, McuSystem, Speculation};
pub use wiring::{Delay, Domain, Electrical, ElectricalAt, Input, Probe, SupplyRange, Wiring};
