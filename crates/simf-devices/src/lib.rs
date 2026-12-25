//! # simf-devices
//!
//! Semiconductor device models for SimF, implemented from their published equations
//! (Berkeley SPICE3 unless a model says otherwise). They plug into the engine through
//! [`simf_core::Device`].
//!
//! - [`Diode`] with its [`DiodeModel`]: the SPICE3 junction diode, with series
//!   resistance, junction and diffusion capacitance, and reverse breakdown.
//! - [`Bjt`] with its [`BjtModel`]: the SPICE3 Gummel-Poon bipolar transistor.
//! - [`Mosfet`] with its [`MosModel`] and [`MosGeometry`]: the SPICE3 level-1 MOSFET
//!   (Shichman-Hodges) with Meyer's gate capacitance.
//! - [`Switch`] with its [`SwitchModel`]: the SPICE3 voltage- and current-controlled
//!   switches, with hysteresis.
//! - [`limit`]: the voltage limiting that keeps Newton-Raphson stable on exponential
//!   junctions.
//!
//! Devices are simulated at 27 °C, the default nominal temperature, where every
//! temperature-dependent parameter has its nominal value.

mod bjt;
mod branch;
mod diode;
mod junction;
pub mod limit;
mod mosfet;
mod smooth_switch;
mod switch;

pub use bjt::{Bjt, BjtModel, BjtPolarity};
pub use diode::{Diode, DiodeModel};
pub use mosfet::{DEFAULT_LENGTH, DEFAULT_WIDTH, MosGeometry, MosModel, MosPolarity, Mosfet};
pub use smooth_switch::{SmoothSwitch, SmoothSwitchModel};
pub use switch::{Switch, SwitchKind, SwitchModel};

pub use simf_core::constants;

/// Checks the parameters of a model's flicker noise.
fn flicker_parameters(kf: f64, af: f64) -> Result<(), String> {
    if !(kf.is_finite() && kf >= 0.0) {
        return Err(format!("KF must not be negative, got {kf}"));
    }
    if !(af.is_finite() && af > 0.0) {
        return Err(format!("AF must be positive, got {af}"));
    }
    Ok(())
}
