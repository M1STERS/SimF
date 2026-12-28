//! Newton-Raphson, and the aids SPICE uses when it does not converge from scratch:
//! gmin stepping, source stepping and a pseudo-transient.

use super::{Point, Simulator};
use crate::integration::Integration;
use crate::solver::SolverError;
use crate::{IntegrationMethod, Iteration, Mode, SimError};

/// gmin stepping starts with this conductance from every node to ground, in siemens.
const GMIN_STEPPING_START: f64 = 1e-2;
/// The largest factor gmin stepping divides that conductance by from one stage to the
/// next. After a failed stage the factor shrinks, after a success it grows back.
const GMIN_STEPPING_FACTOR: f64 = 10.0;
/// Source stepping's first increase of the source scale.
const SOURCE_STEP_START: f64 = 0.1;
/// Stepping gives up when its step shrinks below this.
const SMALLEST_STEP: f64 = 1e-4;
/// The capacitor the pseudo-transient puts from every node to ground, in farads. It is
/// small beside those that settle a circuit's loops, and gives a voltage in time to the
/// nodes that have none.
const PSEUDO_CAPACITANCE: f64 = 1e-12;
/// The pseudo-transient's first time step, in seconds. That capacitor then conducts as
/// much as the first stage of gmin stepping (1e-2 S), which holds the circuit near 0 V.
const PSEUDO_START: f64 = 1e-10;
/// The factor by which the step grows after an easy one, and that divides a failed one.
const PSEUDO_GROWTH: f64 = 2.0;
const PSEUDO_CUT: f64 = 8.0;
/// The pseudo-transient gives up when even a step this short fails, in seconds,
const PSEUDO_SHORTEST: f64 = 1e-21;
/// or after this many steps.
const PSEUDO_STEPS: usize = 1000;
/// Newton iterations for one step of the pseudo-transient; a step that needs more is cut.
const PSEUDO_ITERATIONS: usize = 30;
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
pub(super) const BADLY_SCALED: f64 = 1e-6;

/// How many points solved by the solver that [`FixedPivotLu`](crate::solver::FixedPivotLu)
/// falls back to are checked for bad scaling. The first few tell of the circuit, and a
/// circuit that falls back every time would pay for a check each time.
const FALLBACKS_CHECKED: u32 = 64;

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
    /// Newton needed a pseudo-transient: the sources at their full value from the start,
    /// and the circuit, with its own capacitors and a small one at every node, followed
    /// in time until nothing changes.
    PseudoTransient,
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
            if self.nonlinear && !(all_finite(&self.system.values) && all_finite(&self.system.rhs))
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
                // As from the factorization: a solver may hand the matrix to another here.
                Err(e @ SolverError::Singular { .. }) if self.nonlinear => {
                    self.singular_failure = Some(self.solver_error(e));
                    break;
                }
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
    pub(super) fn refine(&mut self, x: &mut [f64]) {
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
        if !self.is_poorly_solved(x) {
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

    /// [`Simulator::check_scaling`] of `x`, a solution found after the first, if the solver
    /// fell back to another since it had fallen back `before` times: the first check says
    /// nothing of a solver that did not solve that point.
    pub(super) fn check_fallback(
        &mut self,
        before: u64,
        x: &mut [f64],
        point: &Point<'_>,
        analysis: &str,
    ) -> Result<(), SimError> {
        if self.badly_scaled
            || self.solver.fallbacks() == before
            || self.fallbacks_checked == FALLBACKS_CHECKED
        {
            return Ok(());
        }
        self.fallbacks_checked += 1;
        self.check_scaling(x, point, analysis)
    }

    /// Whether `x` misses one of the equations just solved by more than [`BADLY_SCALED`].
    fn is_poorly_solved(&mut self, x: &[f64]) -> bool {
        let work = &mut self.refinement;
        work.correction.resize(x.len(), 0.0);
        let backward_error = self
            .system
            .residual(x, &mut work.correction, &mut work.scratch);
        backward_error > BADLY_SCALED
    }

    /// Whether every device's own currents have converged at the new iterate `x`.
    fn devices_converged(&self, x: &[f64], point: &Point<'_>) -> bool {
        let ctx = self.context(x, point, Iteration::Next);
        self.circuit.devices().iter().all(|d| d.converged(&ctx))
    }

    /// A DC solution from scratch (an operating point, the first point of a sweep, the
    /// start of a transient). When Newton alone does not converge, it tries gmin
    /// stepping, then source stepping, then a pseudo-transient, as SPICE programs do.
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
            DcStrategy::PseudoTransient,
        ];
        for strategy in strategies {
            let result = match strategy {
                DcStrategy::Newton => self.direct(x, point, analysis),
                DcStrategy::GminStepping => self.gmin_stepping(x, point, analysis),
                DcStrategy::SourceStepping => self.source_stepping(x, point, analysis),
                DcStrategy::PseudoTransient => self.pseudo_transient(x, point, analysis),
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
            analysis: format!(
                "{analysis} (also with gmin and source stepping and a pseudo-transient)"
            ),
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
        let fallbacks = self.solver.fallbacks();
        match self.newton(x, point, iterations, Iteration::FromSolution, analysis) {
            Ok(_) => self.check_fallback(fallbacks, x, point, analysis),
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

    /// A pseudo-transient: the circuit is followed in time from 0 V, with its sources on,
    /// until it settles. Its settled state is a DC solution, because then no capacitor
    /// carries a current and no inductor has a voltage.
    ///
    /// Gmin and source stepping follow one solution as they change the circuit, and stop
    /// where it ends: a latch, or a stage with positive feedback, then has to jump to
    /// another one. A circuit in time jumps as the real one does. Its own capacitors and
    /// inductors take part, since they are what keeps an amplifier's loop from
    /// oscillating, and every node also gets [`PSEUDO_CAPACITANCE`] to ground.
    ///
    /// The time points in between do not have to be accurate: only a step whose Newton
    /// iterations fail is cut, and the steps grow until time no longer matters. Backward
    /// Euler damps whatever is faster than its steps.
    ///
    /// The solves are refined (see [`Simulator::refine`]): this is the last resort, and
    /// the scaling of the circuit is not known yet.
    fn pseudo_transient(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        analysis: &str,
    ) -> Result<(), SimError> {
        let iterations = self.options.dc_max_iterations.min(PSEUDO_ITERATIONS);
        x.fill(0.0);
        // The charges and fluxes start as those of 0 V and 0 A.
        let initial = Point {
            mode: Mode::TransientOp { uic: false },
            ..*point
        };
        self.accept(x, &initial);
        let mut good = x.to_vec();
        let mut step = PSEUDO_START;
        let mut start = Iteration::Junction;
        for _ in 0..PSEUDO_STEPS {
            let integration = Integration::new(
                IntegrationMethod::BackwardEuler,
                1,
                [step; 3],
                &self.options,
            );
            let next = Point {
                mode: Mode::Transient,
                integration: Some(&integration),
                diag_gmin: PSEUDO_CAPACITANCE / step,
                held: Some(&good),
                dc_sources: point.mode == Mode::Dc,
                ..*point
            };
            match self.newton_with(x, &next, iterations, start, analysis, true) {
                Ok(used) => {
                    self.accept(x, &next);
                    start = Iteration::FromSolution;
                    good.copy_from_slice(x);
                    if used <= iterations / 2 {
                        step *= PSEUDO_GROWTH;
                    }
                    // Once the small capacitors conduct less than the devices' own gmin,
                    // the circuit is tried without any.
                    if PSEUDO_CAPACITANCE / step <= self.options.gmin {
                        let iterations = self.options.dc_max_iterations;
                        match self.newton_with(x, point, iterations, start, analysis, true) {
                            Ok(_) => return Ok(()),
                            Err(SimError::NoConvergence { .. }) => x.copy_from_slice(&good),
                            Err(e) => return Err(e),
                        }
                    }
                }
                Err(SimError::NoConvergence { .. }) => {
                    x.copy_from_slice(&good);
                    step /= PSEUDO_CUT;
                    if step < PSEUDO_SHORTEST {
                        break;
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Err(SimError::NoConvergence {
            analysis: analysis.to_string(),
            iterations: self.options.dc_max_iterations,
        })
    }
}

/// Whether every value is finite. Looks at all of them, with no early exit, so that the
/// compiler can take several at a time: they nearly always are.
pub(super) fn all_finite(values: &[f64]) -> bool {
    const EXPONENT: u64 = 0x7ff0_0000_0000_0000;
    !values
        .iter()
        .fold(false, |bad, v| bad | (v.to_bits() & EXPONENT == EXPONENT))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::{PolyInputs, PolyOutput, PolySource, Resistor, VoltageSource};
    use crate::solver::{DenseLu, LinearSolver};
    use crate::{Circuit, NodeId, Transient};

    /// A solver that hands every matrix to another, whose solutions miss by `error` after the
    /// first `sound` ones, or which finds the first `singular` matrices singular only when it solves.
    #[derive(Debug)]
    struct Poor {
        inner: DenseLu,
        error: f64,
        sound: u32,
        singular: u32,
        fallbacks: u64,
    }

    impl LinearSolver for Poor {
        fn analyze(&mut self, _: usize, _: &[(usize, usize)]) -> Result<(), SolverError> {
            unreachable!("done before it is put in place")
        }

        fn factor(&mut self, values: &[f64]) -> Result<(), SolverError> {
            self.fallbacks += 1;
            self.inner.factor(values)
        }

        fn solve(&mut self, rhs: &mut [f64]) -> Result<(), SolverError> {
            if self.singular > 0 {
                self.singular -= 1;
                return Err(SolverError::Singular { unknown: 0 });
            }
            self.inner.solve(rhs)?;
            if self.sound > 0 {
                self.sound -= 1;
                return Ok(());
            }
            for (k, x) in rhs.iter_mut().enumerate() {
                *x *= 1.0 + self.error * (k + 1) as f64;
            }
            Ok(())
        }

        fn fallbacks(&self) -> u64 {
            self.fallbacks
        }
    }

    /// 10 V into 1 kΩ and `last` to ground, solved by a [`Poor`] solver.
    fn poorly_solved(
        last: impl FnOnce(NodeId) -> Box<dyn crate::Device>,
        error: f64,
        (sound, singular): (u32, u32),
    ) -> Simulator {
        let mut c = Circuit::new();
        let (a, b) = (c.node("a"), c.node("b"));
        c.add_device(VoltageSource::new("V1", a, NodeId::GROUND, 10.0).unwrap())
            .unwrap();
        c.add_device(Resistor::new("R1", a, b, 1e3).unwrap())
            .unwrap();
        c.add_boxed(last(b)).unwrap();
        let mut sim = Simulator::new(c).unwrap();
        let mut inner = DenseLu::new();
        inner.analyze(sim.system.size, &sim.system.pattern).unwrap();
        sim.solver = Box::new(Poor {
            inner,
            error,
            sound,
            singular,
            fallbacks: 0,
        });
        sim
    }

    #[test]
    fn the_solutions_of_the_solver_fallen_back_to_are_checked() {
        // With `uic` no operating point is there to check the scaling at.
        let load = |b| -> Box<dyn crate::Device> {
            Box::new(Resistor::new("R2", b, NodeId::GROUND, 1e3).unwrap())
        };
        let mut sim = poorly_solved(load, 1e-4, (0, 0));
        let spec = Transient {
            uic: true,
            ..Transient::new(1e-3, 1e-2)
        };
        let tran = sim.transient(&spec).unwrap();
        for v in &tran.signal("V(b)").unwrap().values[1..] {
            // Two corrections, each 2e-4 of the last.
            assert!((v - 5.0).abs() < 1e-9, "{v}");
        }
        assert!(sim.stats().fallbacks > 0, "and they are counted");
    }

    /// A load that draws V(b)² mA: with 1 kΩ before it, V(b)² + V(b) = V(a).
    fn squared(b: NodeId) -> Box<dyn crate::Device> {
        let source = PolySource::new(
            "G1",
            (b, NodeId::GROUND),
            PolyOutput::Current,
            PolyInputs::Voltages(vec![(b, NodeId::GROUND)]),
            &[0.0, 0.0, 1e-3],
        );
        Box::new(source.unwrap())
    }

    #[test]
    fn so_are_those_of_a_sweep_after_its_first_point() {
        let sweep = |stop| crate::DcSweep {
            source: "V1".into(),
            start: 6.0,
            stop,
            step: 6.0,
        };
        // The first point, which is checked always, is solved well.
        let mut first = poorly_solved(squared, 0.0, (0, 0));
        first.dc_sweep(&sweep(6.0)).unwrap();
        let sound = first.stats().solves as u32;
        let mut sim = poorly_solved(squared, 1e-4, (sound, 0));
        let dc = sim.dc_sweep(&sweep(12.0)).unwrap();
        let v = &dc.signal("V(b)").unwrap().values;
        assert!(
            (v[0] - 2.0).abs() < 1e-5 && (v[1] - 3.0).abs() < 1e-5,
            "{v:?}"
        );
    }

    #[test]
    fn a_matrix_found_singular_by_the_solve_ends_the_attempt_only() {
        let mut sim = poorly_solved(squared, 0.0, (0, 1));
        let op = sim.op().unwrap();
        let v = op.signal("V(b)").unwrap().values[0];
        let exact = (41_f64.sqrt() - 1.0) / 2.0;
        assert!((v - exact).abs() < 1e-3, "{v}, not {exact}");
        assert_ne!(sim.last_dc_strategy(), Some(DcStrategy::Newton));
    }

    #[test]
    fn one_value_that_is_not_finite_is_found_anywhere() {
        let good = [0.0, -0.0, 1.5, -f64::MAX, f64::MIN_POSITIVE, 5e-324, 3.0];
        assert!(all_finite(&good) && all_finite(&[]));
        for k in 0..good.len() {
            for bad in [f64::NAN, -f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                let mut values = good;
                values[k] = bad;
                assert!(!all_finite(&values), "{bad} at {k}");
            }
        }
    }
}
