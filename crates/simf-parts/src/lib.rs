//! # simf-parts
//!
//! Chips that a component file uses with `[[chip]]`: their logic is written here, from their
//! datasheets, and works at the edges of their pins. [`ChipSystem`] puts one in a circuit, as
//! one of its [subsystems](simf_core::subsystem).
//!
//! - [`hd44780`]: the controller of character displays.
//! - [`pcf8574`]: eight pins on an I2C bus.

mod font;
pub mod hd44780;
pub mod pcf8574;
mod system;

pub use system::{ChipSystem, Hd44780Nodes, Pcf8574Nodes};
