//! Newton-Raphson, and the aids SPICE uses when it does not converge from scratch:
//! gmin stepping and source stepping.

use super::{Point, Simulator};
use crate::solver::SolverError;
use crate::{Iteration, SimError};

/// gmin stepping starts with this conductance from every node to ground, in siemens.
const GMIN_STEPPING_START: f64 = 1e-2;
/// The largest factor gmin stepping divides that conductance by from one stage to the
/// next. After a failed stage the factor shrinks, after a success it grows back.
const GMIN_STEPPING_FACTOR: f64 = 10.0;
/// Source stepping's first increase of the source scale.
const SOURCE_STEP_START: f64 = 0.1;
/// Stepping gives up when its step shrinks below this.
const SMALLEST_STEP: f64 = 1e-4;

/// How a DC solution from scratch was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DcStrategy {
    /// Newton-Raphson converged on its own.
    Newton,
    /// Newton needed gmin stepping: a conductance from every node to ground, reduced
    /// stage by stage until it is gone.
    GminStepping,
    /// Newton needed source stepping: the sources raised from 0 to their full value.
    SourceStepping,
}

impl Simulator {
    /// Newton-Raphson on the equations of `point`, starting from `x` as `start` says,
    /// and leaving the result in `x`. Returns the number of iterations. A linear
    /// circuit needs a single solve.
    pub(super) fn newton(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        max_iterations: usize,
        start: Iteration,
        analysis: &str,
    ) -> Result<usize, SimError> {
        let max_iterations = if self.nonlinear { max_iterations } else { 1 };
        let mut next = vec![0.0; x.len()];
        let mut iteration = start;
        for count in 1..=max_iterations {
            let limited = self.load(x, point, iteration);
            // A nonlinear device can overflow far from the solution: that attempt has
            // failed, but the circuit is not broken.
            if self.nonlinear
                && !(self.system.values.iter().all(|v| v.is_finite())
                    && self.system.rhs.iter().all(|v| v.is_finite()))
            {
                break;
            }
            self.factor()?;
            next.copy_from_slice(&self.system.rhs);
            match self.solver.solve(&mut next) {
                Ok(()) => {}
                Err(SolverError::NonFinite) if self.nonlinear => break,
                Err(e) => return Err(self.solver_error(e)),
            }
            // The first iteration of a cold start linearizes at fixed junction voltages,
            // not at `x`, so it cannot be the last one.
            let converged = !self.nonlinear
                || (!limited
                    && iteration != Iteration::Junction
                    && self.converged(x, &next)
                    && self.devices_converged(&next, point));
            x.copy_from_slice(&next);
            if converged {
                return Ok(count);
            }
            iteration = Iteration::Next;
        }
        Err(SimError::NoConvergence {
            analysis: analysis.to_string(),
            iterations: max_iterations,
        })
    }

    /// Whether every device's own currents have converged at the new iterate `x`.
    fn devices_converged(&self, x: &[f64], point: &Point<'_>) -> bool {
        let ctx = self.context(x, point, Iteration::Next);
        self.circuit.devices().iter().all(|d| d.converged(&ctx))
    }

    /// A DC solution from scratch (an operating point, the first point of a sweep, the
    /// start of a transient). When Newton alone does not converge, it tries gmin
    /// stepping and then source stepping, as SPICE does.
    pub(super) fn solve_dc(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        analysis: &str,
    ) -> Result<(), SimError> {
        self.last_dc_strategy = None;
        let strategies = [
            DcStrategy::Newton,
            DcStrategy::GminStepping,
            DcStrategy::SourceStepping,
        ];
        for strategy in strategies {
            let result = match strategy {
                DcStrategy::Newton => self.direct(x, point, analysis),
                DcStrategy::GminStepping => self.gmin_stepping(x, point, analysis),
                DcStrategy::SourceStepping => self.source_stepping(x, point, analysis),
            };
            match result {
                Ok(()) => {
                    self.last_dc_strategy = Some(strategy);
                    return Ok(());
                }
                Err(SimError::NoConvergence { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        Err(SimError::NoConvergence {
            analysis: format!("{analysis} (also with gmin and source stepping)"),
            iterations: self.options.dc_max_iterations,
        })
    }

    /// A DC solution starting from the solution already in `x` (the previous point of a
    /// sweep); if that fails, a solution from scratch.
    pub(super) fn solve_dc_from(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        analysis: &str,
    ) -> Result<(), SimError> {
        let saved = x.to_vec();
        let iterations = self.options.dc_max_iterations;
        match self.newton(x, point, iterations, Iteration::FromSolution, analysis) {
            Ok(_) => Ok(()),
            Err(SimError::NoConvergence { .. }) => {
                x.copy_from_slice(&saved);
                self.solve_dc(x, point, analysis)
            }
            Err(e) => Err(e),
        }
    }

    /// Plain Newton from scratch. Nodes with a `.nodeset` are held at their voltages
    /// for a first solution, then released (`.ic` voltages win over `.nodeset`).
    fn direct(&mut self, x: &mut [f64], point: &Point<'_>, analysis: &str) -> Result<(), SimError> {
        x.fill(0.0);
        let iterations = self.options.dc_max_iterations;
        if self.nodesets.is_empty() {
            return self
                .newton(x, point, iterations, Iteration::Junction, analysis)
                .map(drop);
        }
        let held: Vec<(usize, f64)> = point
            .forced
            .iter()
            .copied()
            .chain(
                self.nodesets
                    .iter()
                    .filter(|(row, _)| !point.forced.iter().any(|(r, _)| r == row))
                    .copied(),
            )
            .collect();
        let holding = Point {
            forced: &held,
            ..*point
        };
        self.newton(x, &holding, iterations, Iteration::Junction, analysis)?;
        self.newton(x, point, iterations, Iteration::FromSolution, analysis)
            .map(drop)
    }

    /// gmin stepping: a conductance from every node to ground makes the circuit nearly
    /// linear. Each converged stage starts the next one with a smaller conductance,
    /// until it is removed altogether.
    fn gmin_stepping(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        analysis: &str,
    ) -> Result<(), SimError> {
        let iterations = self.options.dc_max_iterations;
        let stage = |diag_gmin: f64| Point {
            diag_gmin,
            ..*point
        };
        let mut gmin = GMIN_STEPPING_START;
        x.fill(0.0);
        self.newton(x, &stage(gmin), iterations, Iteration::Junction, analysis)?;
        let mut good = x.to_vec();
        let mut factor = GMIN_STEPPING_FACTOR;
        loop {
            // Below the devices' own gmin, the stepping conductance no longer matters.
            let next = if gmin / factor <= self.options.gmin {
                0.0
            } else {
                gmin / factor
            };
            match self.newton(
                x,
                &stage(next),
                iterations,
                Iteration::FromSolution,
                analysis,
            ) {
                Ok(_) if next == 0.0 => return Ok(()),
                Ok(_) => {
                    gmin = next;
                    good.copy_from_slice(x);
                    factor = (factor * factor).min(GMIN_STEPPING_FACTOR);
                }
                Err(SimError::NoConvergence { .. }) => {
                    x.copy_from_slice(&good);
                    factor = factor.sqrt();
                    if factor - 1.0 < SMALLEST_STEP {
                        return Err(SimError::NoConvergence {
                            analysis: analysis.to_string(),
                            iterations,
                        });
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Source stepping: every independent source starts at 0 and is raised to its full
    /// value in steps, each starting from the previous solution.
    fn source_stepping(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        analysis: &str,
    ) -> Result<(), SimError> {
        let iterations = self.options.dc_max_iterations;
        let stage = |source_scale: f64| Point {
            source_scale,
            ..*point
        };
        x.fill(0.0);
        self.newton(x, &stage(0.0), iterations, Iteration::Junction, analysis)?;
        let mut good = x.to_vec();
        let (mut scale, mut step) = (0.0, SOURCE_STEP_START);
        loop {
            let next = (scale + step).min(1.0);
            match self.newton(
                x,
                &stage(next),
                iterations,
                Iteration::FromSolution,
                analysis,
            ) {
                Ok(_) if next >= 1.0 => return Ok(()),
                Ok(used) => {
                    scale = next;
                    good.copy_from_slice(x);
                    if used <= iterations / 4 {
                        step *= 2.0;
                    }
                }
                Err(SimError::NoConvergence { .. }) => {
                    x.copy_from_slice(&good);
                    step /= 4.0;
                    if step < SMALLEST_STEP {
                        return Err(SimError::NoConvergence {
                            analysis: analysis.to_string(),
                            iterations,
                        });
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
}
