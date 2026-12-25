//! AC (small-signal frequency) analysis.
//!
//! The circuit is linearized around its DC operating point. For a sinusoidal stimulus
//! of angular frequency `ω`, every voltage and current is then a phasor, and the
//! phasors solve the linear system
//!
//! ```text
//! (G + jω·C)·x = b
//! ```
//!
//! - `G` holds the conductances: the Jacobian of the DC equations at the operating
//!   point, which is exactly what [`Device::load`](crate::Device::load) stamps there.
//! - `C` holds the capacitances and inductances: the derivatives of the charges and
//!   fluxes the devices differentiate in time.
//! - `b` holds the AC values of the independent sources.
//!
//! `C` and `b` come from [`Device::load_ac`](crate::Device::load_ac). None of the three
//! depends on the frequency, so each frequency costs one complex factorization.

use std::f64::consts::TAU;
use std::time::Instant;

use num_complex::Complex64;

use super::{MAX_SWEEP_POINTS, Simulator};
use crate::solver::LinearSolver;
use crate::{
    AcContext, AcSolution, AcStamper, AnalysisKind, Dataset, Signal, SignalKind, SimError, Solution,
};

/// How the frequencies of an AC sweep are spaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcScale {
    /// `dec`: the same number of points in every decade.
    Decade,
    /// `oct`: the same number of points in every octave.
    Octave,
    /// `lin`: evenly spaced points.
    Linear,
}

/// The frequencies of an AC analysis (`.ac dec|oct|lin N fstart fstop`).
#[derive(Debug, Clone, PartialEq)]
pub struct AcSweep {
    /// How the points are spaced.
    pub scale: AcScale,
    /// Points per decade or per octave; for a linear sweep, the total number of points.
    pub points: usize,
    /// First frequency in hertz.
    pub start: f64,
    /// Last frequency in hertz.
    pub stop: f64,
}

impl AcSweep {
    /// The frequencies in hertz, from `start` up to `stop`.
    ///
    /// A logarithmic sweep steps by a fixed ratio from `start` and includes `stop` only
    /// when it is one of those steps. Each frequency is computed from `start` directly,
    /// so rounding errors do not accumulate. A linear sweep always ends at `stop`,
    /// unless it has a single point, which is `start`.
    pub fn frequencies(&self) -> Result<Vec<f64>, SimError> {
        let invalid = |reason: String| Err(SimError::InvalidSweep(reason));
        let (start, stop) = (self.start, self.stop);
        if !(start.is_finite() && stop.is_finite()) {
            return invalid("the start and stop frequencies must be finite numbers".into());
        }
        if start <= 0.0 {
            return invalid(format!(
                "the start frequency must be positive, got {start} Hz"
            ));
        }
        if stop < start {
            return invalid(format!(
                "the stop frequency ({stop} Hz) is below the start frequency ({start} Hz)"
            ));
        }
        if self.points == 0 {
            return invalid("the number of points must be at least 1".into());
        }
        let too_many = |count: f64| {
            invalid(format!(
                "the sweep would have {count} points; the limit is {MAX_SWEEP_POINTS}"
            ))
        };
        let base: f64 = match self.scale {
            AcScale::Decade => 10.0,
            AcScale::Octave => 2.0,
            AcScale::Linear => {
                if self.points > MAX_SWEEP_POINTS {
                    return too_many(self.points as f64);
                }
                if self.points == 1 {
                    return Ok(vec![start]);
                }
                let last = (self.points - 1) as f64;
                return Ok((0..self.points)
                    .map(|k| start + (stop - start) * (k as f64 / last))
                    .collect());
            }
        };
        let per_step = self.points as f64;
        // Allow a little rounding slack so that e.g. 1 Hz to 1 kHz includes 1 kHz.
        const SLACK: f64 = 1e-9;
        let steps = ((stop / start).log(base) * per_step + SLACK).floor();
        if steps + 1.0 > MAX_SWEEP_POINTS as f64 {
            return too_many(steps + 1.0);
        }
        Ok((0..=steps as usize)
            .map(|k| start * base.powf(k as f64 / per_step))
            .collect())
    }
}

/// The frequencies of an AC or noise analysis: a sweep, or a list of them.
#[derive(Debug, Clone, PartialEq)]
pub enum FrequencySweep {
    /// `dec|oct|lin N fstart fstop`.
    Spaced(AcSweep),
    /// `list f1 f2 ...`: these frequencies in hertz. The analysis takes them in rising
    /// order, each once.
    List(Vec<f64>),
}

impl From<AcSweep> for FrequencySweep {
    fn from(sweep: AcSweep) -> Self {
        Self::Spaced(sweep)
    }
}

impl FrequencySweep {
    /// The frequencies in hertz, in rising order.
    pub fn frequencies(&self) -> Result<Vec<f64>, SimError> {
        let list = match self {
            Self::Spaced(sweep) => return sweep.frequencies(),
            Self::List(list) => list,
        };
        if list.is_empty() {
            return Err(SimError::InvalidSweep("the list has no frequencies".into()));
        }
        if let Some(wrong) = list.iter().find(|f| !(f.is_finite() && **f > 0.0)) {
            return Err(SimError::InvalidSweep(format!(
                "every frequency of the list must be positive, got {wrong} Hz"
            )));
        }
        let mut frequencies = list.clone();
        frequencies.sort_by(f64::total_cmp);
        frequencies.dedup();
        Ok(frequencies)
    }
}

impl Simulator {
    /// Runs an AC analysis (`.ac`): the phasor of every node voltage and device current
    /// at each frequency of `sweep`, for the AC values of the independent sources.
    ///
    /// The operating point is found as [`Simulator::op`] finds it. The results are
    /// complex [`Signal`]s; the axis is the frequency in hertz.
    pub fn ac(&mut self, sweep: &AcSweep) -> Result<Dataset, SimError> {
        self.ac_over(&sweep.clone().into())
    }

    /// [`Simulator::ac`] at the frequencies of `sweep`, which may be a list of them.
    pub fn ac_over(&mut self, sweep: &FrequencySweep) -> Result<Dataset, SimError> {
        let result = self.run_ac(sweep);
        self.finish(result)
    }

    fn run_ac(&mut self, sweep: &FrequencySweep) -> Result<Dataset, SimError> {
        let frequencies = sweep.frequencies()?;
        // G, at the operating point. The states settled there, and stay for the sweep.
        let op = self.settled_operating_point("AC operating point")?;
        let conductances = self.system.values.clone();

        // C and b, from the devices.
        let size = self.system.size;
        let mut reactive = vec![0.0; conductances.len()];
        let mut stimulus = vec![Complex64::new(0.0, 0.0); size];
        self.load_ac(&op, &mut reactive, &mut stimulus);
        let mut solver = self.ac_solver(&self.system.pattern)?;

        let voltages = self.unknowns[..self.named_nodes]
            .iter()
            .map(|u| Signal::new_complex(u.name.clone(), SignalKind::Voltage));
        let currents = self
            .current_names
            .iter()
            .map(|name| Signal::new_complex(name.clone(), SignalKind::Current));
        let own = self
            .subsystem_signal_names()
            .map(|name| Signal::new_complex(name, SignalKind::Voltage));
        let mut dataset = Dataset {
            analysis: AnalysisKind::Ac,
            axis: Some(Signal::new("frequency", SignalKind::Frequency)),
            signals: self.recorded(voltages.chain(own).chain(currents)),
            events: Vec::new(),
        };
        let mut own_values = Vec::with_capacity(self.subsystem_signals);

        let mut matrix = vec![Complex64::new(0.0, 0.0); conductances.len()];
        let mut x = vec![Complex64::new(0.0, 0.0); size];
        let mut device_currents = Vec::with_capacity(self.current_names.len());
        let count = frequencies.len();
        for (i, frequency) in frequencies.into_iter().enumerate() {
            self.check_stop()?;
            let omega = TAU * frequency;
            for ((entry, &g), &c) in matrix.iter_mut().zip(&conductances).zip(&reactive) {
                *entry = Complex64::new(g, omega * c);
            }
            x.copy_from_slice(&stimulus);
            self.solve_ac(&mut solver, &matrix, &mut x)?;

            if let Some(axis) = dataset.axis.as_mut() {
                axis.values.push(frequency);
            }
            let solution = AcSolution::new(&x);
            own_values.clear();
            for subsystem in self.circuit.subsystems() {
                subsystem.record_ac(solution, &mut own_values);
            }
            own_values.resize(self.subsystem_signals, Complex64::new(f64::NAN, f64::NAN));
            device_currents.clear();
            let ctx = self.ac_context(&op);
            for (device, &count) in self.circuit.devices().iter().zip(&self.current_counts) {
                let expected = device_currents.len() + count;
                device.currents_ac(&ctx, omega, solution, &mut device_currents);
                // A device that does not report a current in AC must not shift the
                // others: its currents are "not a number".
                device_currents.resize(expected, Complex64::new(f64::NAN, f64::NAN));
            }
            let values = x[..self.named_nodes]
                .iter()
                .chain(&own_values)
                .chain(&device_currents);
            for (signal, &value) in dataset.signals.iter_mut().zip(self.recorded_values(values)) {
                signal.push_complex(value);
            }
            self.report((i + 1) as f64 / count as f64);
        }
        Ok(dataset)
    }

    /// What the devices' small-signal models need of the operating point `op`.
    pub(super) fn ac_context<'a>(&'a self, op: &'a [f64]) -> AcContext<'a> {
        AcContext {
            op: Solution::new(op),
            gmin: self.options.gmin,
            states: &self.states,
        }
    }

    /// Adds `C` and `b` of the small-signal equations at the operating point `op`.
    pub(super) fn load_ac(&mut self, op: &[f64], reactive: &mut [f64], stimulus: &mut [Complex64]) {
        let ctx = AcContext {
            op: Solution::new(op),
            gmin: self.options.gmin,
            states: &self.states,
        };
        let started = Instant::now();
        let mut stamper = AcStamper::new(reactive, stimulus);
        for device in self.circuit.devices() {
            device.load_ac(&ctx, &mut stamper);
        }
        self.stats.load_time += started.elapsed();
    }

    /// The solver of a complex matrix with the entries `pattern`.
    pub(super) fn ac_solver(
        &self,
        pattern: &[(usize, usize)],
    ) -> Result<Box<dyn LinearSolver<Complex64>>, SimError> {
        let mut solver = self.options.solver.create_ac();
        solver
            .analyze(self.system.size, pattern)
            .map_err(|e| SimError::Solver(e.to_string()))?;
        Ok(solver)
    }

    /// Factors `matrix` with `solver` and solves for the right-hand side in `x`,
    /// replacing it by the solution.
    pub(super) fn solve_ac(
        &mut self,
        solver: &mut Box<dyn LinearSolver<Complex64>>,
        matrix: &[Complex64],
        x: &mut [Complex64],
    ) -> Result<(), SimError> {
        let before = solver.fallbacks();
        let started = Instant::now();
        let factored = solver.factor(matrix);
        self.stats.factor_time += started.elapsed();
        self.stats.factorizations += 1;
        let solved = factored.and_then(|()| {
            let started = Instant::now();
            let solved = solver.solve(x);
            self.stats.solve_time += started.elapsed();
            self.stats.solves += 1;
            solved
        });
        self.stats.ac_fallbacks += solver.fallbacks() - before;
        solved.map_err(|e| self.solver_error(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sweep(scale: AcScale, points: usize, start: f64, stop: f64) -> Result<Vec<f64>, SimError> {
        AcSweep {
            scale,
            points,
            start,
            stop,
        }
        .frequencies()
    }

    fn close(actual: &[f64], expected: &[f64]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() <= 1e-12 * e, "{actual:?} vs {expected:?}");
        }
    }

    #[test]
    fn logarithmic_sweeps_step_by_a_fixed_ratio() {
        let f = sweep(AcScale::Decade, 1, 1.0, 1e3).unwrap();
        close(&f, &[1.0, 10.0, 100.0, 1e3]);
        let f = sweep(AcScale::Decade, 10, 1.0, 1e6).unwrap();
        assert_eq!(f.len(), 61);
        assert!((f[60] - 1e6).abs() < 1e-6, "{}", f[60]);
        assert!((f[3] - 10f64.powf(0.3)).abs() < 1e-12);
        let f = sweep(AcScale::Octave, 2, 100.0, 800.0).unwrap();
        close(
            &f,
            &[
                100.0,
                100.0 * 2f64.sqrt(),
                200.0,
                200.0 * 2f64.sqrt(),
                400.0,
                400.0 * 2f64.sqrt(),
                800.0,
            ],
        );
        // The stop frequency is not a step of the ratio: the sweep ends below it.
        let f = sweep(AcScale::Decade, 2, 1.0, 50.0).unwrap();
        close(&f, &[1.0, 10f64.sqrt(), 10.0, 10.0 * 10f64.sqrt()]);
        assert_eq!(sweep(AcScale::Decade, 5, 3.0, 3.0).unwrap(), vec![3.0]);
    }

    #[test]
    fn linear_sweeps_include_both_ends() {
        let f = sweep(AcScale::Linear, 5, 100.0, 500.0).unwrap();
        assert_eq!(f, vec![100.0, 200.0, 300.0, 400.0, 500.0]);
        assert_eq!(
            sweep(AcScale::Linear, 1, 100.0, 500.0).unwrap(),
            vec![100.0]
        );
        assert_eq!(sweep(AcScale::Linear, 2, 1.0, 2.0).unwrap(), vec![1.0, 2.0]);
    }

    #[test]
    fn a_list_is_taken_in_rising_order_each_frequency_once() {
        let list = |f: &[f64]| FrequencySweep::List(f.to_vec()).frequencies();
        assert_eq!(
            list(&[1e3, 50.0, 1e3, 60.0]).unwrap(),
            vec![50.0, 60.0, 1e3]
        );
        for (wrong, expected) in [
            (&[][..], "no frequencies"),
            (&[1.0, 0.0], "must be positive, got 0 Hz"),
            (&[-5.0], "must be positive, got -5 Hz"),
            (&[f64::NAN], "must be positive"),
        ] {
            let error = list(wrong).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn bad_sweeps_are_rejected() {
        for (scale, points, start, stop, expected) in [
            (
                AcScale::Decade,
                10,
                0.0,
                1e3,
                "start frequency must be positive",
            ),
            (
                AcScale::Linear,
                10,
                -1.0,
                1e3,
                "start frequency must be positive",
            ),
            (AcScale::Decade, 10, 1e3, 1.0, "below the start frequency"),
            (AcScale::Octave, 0, 1.0, 1e3, "at least 1"),
            (AcScale::Decade, 10, 1.0, f64::INFINITY, "finite"),
            (AcScale::Decade, 10_000_000, 1.0, 1e3, "the limit is"),
            (AcScale::Linear, 20_000_000, 1.0, 1e3, "the limit is"),
        ] {
            let error = sweep(scale, points, start, stop).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }
}
