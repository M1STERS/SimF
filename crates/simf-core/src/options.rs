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
}

impl Default for SimOptions {
    fn default() -> Self {
        Self {
            reltol: 1e-3,
            vntol: 1e-6,
            abstol: 1e-12,
            gmin: 1e-12,
            dc_max_iterations: 100,
        }
    }
}
