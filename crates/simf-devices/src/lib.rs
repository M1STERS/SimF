//! # simf-devices
//!
//! Semiconductor device models for SimF, implemented from their published equations
//! (Berkeley SPICE3 unless a model says otherwise). They plug into the engine through
//! [`simf_core::Device`].
//!
//! - [`Diode`] with its [`DiodeModel`]: the SPICE3 junction diode, with series
//!   resistance, junction and diffusion capacitance, and reverse breakdown.
//! - [`limit`]: the voltage limiting that keeps Newton-Raphson stable on exponential
//!   junctions.
//!
//! Devices are simulated at 27 °C, the default nominal temperature, where every
//! temperature-dependent parameter has its nominal value.

mod diode;
pub mod limit;

pub use diode::{Diode, DiodeModel};

/// Physical constants (exact SI values since 2019).
pub mod constants {
    /// Boltzmann constant, J/K.
    pub const BOLTZMANN: f64 = 1.380_649e-23;
    /// Elementary charge, C.
    pub const CHARGE: f64 = 1.602_176_634e-19;
    /// 0 °C in kelvin.
    pub const ZERO_CELSIUS: f64 = 273.15;
    /// The simulation temperature: SPICE's default of 27 °C, in kelvin.
    pub const TEMPERATURE: f64 = 27.0 + ZERO_CELSIUS;
    /// Thermal voltage `k·T/q` at [`TEMPERATURE`], in volts.
    pub const THERMAL_VOLTAGE: f64 = BOLTZMANN * TEMPERATURE / CHARGE;
}
