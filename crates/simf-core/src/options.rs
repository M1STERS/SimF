use crate::IntegrationMethod;
use crate::solver::SolverKind;

/// Numerical settings. The defaults are SPICE3's.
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
    /// Asks more of a step than SPICE's rule: its truncation error is compared with the
    /// smaller of the currents at its two ends (for an inductor, of the voltages), not the
    /// larger, and never with the charge itself, whose share `reltol·q/h` is a large
    /// current for a charged capacitor. The steps are then shorter where a current rises or
    /// falls steeply, such as in a rectifier that starts to conduct. Off by default.
    pub strict_steps: bool,
    /// A resistor of this many ohms from every node to ground, in every analysis
    /// (ngspice's `rshunt`). Off by default; it gives a DC solution to circuits with
    /// nodes that only capacitors connect.
    pub rshunt: Option<f64>,
    /// Whether a transient solves the parts of the circuit that do not affect each other one
    /// by one, and leaves out those at rest (see the architecture guide). It changes the
    /// speed: the results differ by less than the tolerances allow them to be wrong. On by default.
    pub parts: bool,
    /// Whether a transient keeps the waveforms of the circuit's independent parts and uses
    /// them again when the same change comes back from the same voltages, and what the larger
    /// ones did, their trails (see the architecture guide). It needs [`parts`](Self::parts) and the trapezoidal method, and
    /// changes the speed and where the time points are. On by default.
    pub waveforms: bool,
    /// The linear solver. It changes the speed, not the results: they all give the
    /// same solution to rounding.
    pub solver: SolverKind,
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
            strict_steps: false,
            rshunt: None,
            parts: true,
            waveforms: true,
            solver: SolverKind::Auto,
        }
    }
}
