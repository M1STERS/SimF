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
/// At most this many refinement steps follow a solve (see [`Simulator::refine`]). One
/// was enough for both known failures to converge; with two, the dense and sparse
/// solvers took the same time points on TI's LMx58B model and agreed to 1e-18 V.
const REFINEMENT_STEPS: usize = 2;
/// A refined solve is corrected while its componentwise backward error is above this
/// many `ε`, LAPACK's criterion: a correctly rounded solution is at about `ε` or less.
const BACKWARD_ERROR_LIMIT: f64 = 4.0;
/// A circuit whose DC solution from scratch has a componentwise backward error above
/// this is badly scaled: every later solve is refined. Plain solves of the
/// circuits of `tests/circuits` range from 0.01 `ε` (a CMOS inverter) through hundreds of `ε`
/// (inductors, whose branch equations hold large `a0·L` terms) to 1e9 `ε` = 2e-7
/// (op-amp macromodels), all harmless; TI's LMx58B model is at 1, an equation not
/// satisfied at all. Refining every solve of every circuit cost 6 % to 17 % of the
/// run time in most circuits, mostly for the residual (see `docs/src/performance.md`).
const BADLY_SCALED: f64 = 1e-6;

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
    /// circuit needs a single solve. The solves are refined in a badly scaled circuit
    /// (see [`Simulator::check_scaling`]).
    pub(super) fn newton(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        max_iterations: usize,
        start: Iteration,
        analysis: &str,
    ) -> Result<usize, SimError> {
        let refined = self.badly_scaled;
        self.newton_with(x, point, max_iterations, start, analysis, refined)
    }

    /// [`Simulator::newton`], with every solve refined (see [`Simulator::refine`]) when
    /// `refined` is true.
    pub(super) fn newton_with(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        max_iterations: usize,
        start: Iteration,
        analysis: &str,
        refined: bool,
    ) -> Result<usize, SimError> {
        let max_iterations = if self.nonlinear { max_iterations } else { 1 };
        let mut next = vec![0.0; x.len()];
        let mut iteration = start;
        for count in 1..=max_iterations {
            self.check_stop()?;
            self.stats.newton_iterations += 1;
            let limited = self.load(x, point, iteration);
            // A nonlinear device can overflow far from the solution: that attempt has
            // failed, but the circuit is not broken.
            if self.nonlinear
                && !(self.system.values.iter().all(|v| v.is_finite())
                    && self.system.rhs.iter().all(|v| v.is_finite()))
            {
                break;
            }
            match self.factor() {
                Ok(()) => {}
                // Far from its solution, the linearization of a nonlinear circuit can be
                // numerically singular. A chain of a dozen CMOS inverters, all biased at
                // their switching point, has a gain of about 50 per stage: the pivot of
                // the supply current comes out at 1e-17 against entries of 1. As in
                // SPICE3, that attempt has failed but the circuit is not broken: a DC
                // solution goes on to gmin and source stepping, a time step is cut.
                Err(e @ SimError::Singular { .. }) if self.nonlinear => {
                    self.singular_failure = Some(e);
                    break;
                }
                Err(e) => return Err(e),
            }
            next.copy_from_slice(&self.system.rhs);
            match self.solve(&mut next) {
                Ok(()) => {}
                Err(SolverError::NonFinite) if self.nonlinear => break,
                Err(e) => return Err(self.solver_error(e)),
            }
            if refined {
                self.refine(&mut next);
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

    /// Iterative refinement of `x`, the solution of the equations just factored. While
    /// its componentwise backward error is above [`BACKWARD_ERROR_LIMIT`]·`ε`, the
    /// residual `b − A·x`, computed beyond double precision, is solved for a correction
    /// that is added to `x`; at most [`REFINEMENT_STEPS`] times.
    ///
    /// A solve with LU factors is backward stable as a whole: its solution satisfies
    /// equations that differ from the real ones by rounding relative to the matrix's
    /// largest entries. In a badly scaled matrix, such as a vendor model with nodes held
    /// by 1e9 Ω next to stages carrying 680 A through 1 Ω, that is far more than the
    /// rounding of the equations with small entries. Their unknowns then come out
    /// wrong, and wrong by a different amount after each factorization, because the
    /// pivots change: Newton's iterates differ by more than its tolerance even at the
    /// solution, and the dense and sparse solvers give different results. Refinement
    /// with a precise residual brings every equation to within rounding of its own
    /// terms, whatever the solver.
    fn refine(&mut self, x: &mut [f64]) {
        // Taken out of `self` for the loop, so that `solve` can borrow `self`.
        let mut work = std::mem::take(&mut self.refinement);
        work.correction.resize(x.len(), 0.0);
        for _ in 0..REFINEMENT_STEPS {
            let backward_error = self
                .system
                .residual(x, &mut work.correction, &mut work.scratch);
            if backward_error <= BACKWARD_ERROR_LIMIT * f64::EPSILON
                || self.solve(&mut work.correction).is_err()
            {
                break;
            }
            self.stats.refinements += 1;
            for (x, c) in x.iter_mut().zip(&work.correction) {
                *x += c;
            }
        }
        self.refinement = work;
    }

    /// Checks `x`, a DC solution from scratch, for bad scaling: if its componentwise
    /// backward error is above [`BADLY_SCALED`], one of its equations is not satisfied
    /// beyond rounding, and the circuit is marked badly scaled: `x` is solved again with
    /// refined solves, and so is every later solve of the circuit.
    ///
    /// Refining every solve of every circuit costs the residual, about a pass over the
    /// matrix, in each Newton iteration: 6 % to 17 % of the run time in most circuits,
    /// for solves that are already as good as their equations allow. One check of the
    /// operating point finds the circuits that need it. A circuit that becomes badly
    /// scaled only later, at tiny time steps, is refined where Newton fails there
    /// (see the transient analysis).
    ///
    /// A stop asked for during the second solve ends the analysis
    /// ([`SimError::Stopped`]) rather than keep the first solution.
    fn check_scaling(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        analysis: &str,
    ) -> Result<(), SimError> {
        if self.badly_scaled {
            return Ok(());
        }
        let mut work = std::mem::take(&mut self.refinement);
        work.correction.resize(x.len(), 0.0);
        let backward_error = self
            .system
            .residual(x, &mut work.correction, &mut work.scratch);
        self.refinement = work;
        if backward_error <= BADLY_SCALED {
            return Ok(());
        }
        self.badly_scaled = true;
        let plain = x.to_vec();
        let iterations = self.options.dc_max_iterations;
        match self.newton(x, point, iterations, Iteration::FromSolution, analysis) {
            Ok(_) => {}
            Err(SimError::Stopped) => return Err(SimError::Stopped),
            // The plain solution converged; keep it rather than fail.
            Err(_) => x.copy_from_slice(&plain),
        }
        Ok(())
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
        self.singular_failure = None;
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
                    self.check_scaling(x, point, analysis)?;
                    return Ok(());
                }
                Err(SimError::NoConvergence { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        // A singular matrix that none of the strategies got past says more about the
        // circuit than "no convergence" does.
        if let Some(singular) = self.singular_failure.take() {
            return Err(singular);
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
