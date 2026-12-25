//! Physical constants (exact SI values since 2019) and the simulation temperature.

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
