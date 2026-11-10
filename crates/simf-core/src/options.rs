use crate::IntegrationMethod;

/// Numerical settings. The defaults are SPICE's.
#[derive(Debug, Clone, PartialEq)]
pub struct SimOptions {
    /// Relative convergence tolerance.
    pub reltol: f64,
    /// Absolute convergence tolerance for voltages, in volts.
    pub vntol: f64,
    /// Absolute convergence tolerance for currents, in amperes.
    pub abstol: f64,
    /// Minimum conductance nonlinear devices add across junctions, in siemens.
    pub gmin: f64,
    /// Maximum Newton iterations for a DC solution (SPICE `itl1`).
    pub dc_max_iterations: usize,
    /// Maximum Newton iterations per transient time point (SPICE `itl4`).
    pub tran_max_iterations: usize,
    /// Integration method for transient analysis (`.options method=`).
    pub method: IntegrationMethod,
    /// Truncation-error overestimation factor: larger values allow larger time steps
    /// (SPICE `trtol`).
    pub trtol: f64,
    /// Charge tolerance used by the truncation-error estimate, in coulombs (SPICE
    /// `chgtol`).
    pub chgtol: f64,
}

impl Default for SimOptions {
    fn default() -> Self {
        Self {
            reltol: 1e-3,
            vntol: 1e-6,
            abstol: 1e-12,
            gmin: 1e-12,
            dc_max_iterations: 100,
            tran_max_iterations: 10,
            method: IntegrationMethod::Trapezoidal,
            trtol: 7.0,
            chgtol: 1e-14,
        }
    }
}
