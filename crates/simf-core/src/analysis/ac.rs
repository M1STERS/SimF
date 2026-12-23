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

use super::{MAX_SWEEP_POINTS, Point, Simulator};
use crate::{
    AcContext, AcSolution, AcStamper, AnalysisKind, Dataset, Iteration, Signal, SignalKind,
    SimError, Solution,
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

impl Simulator {
    /// Runs an AC analysis (`.ac`): the phasor of every node voltage and device current
    /// at each frequency of `sweep`, for the AC values of the independent sources.
    ///
    /// The operating point is found as [`Simulator::op`] finds it. The results are
    /// complex [`Signal`]s; the axis is the frequency in hertz.
    pub fn ac(&mut self, sweep: &AcSweep) -> Result<Dataset, SimError> {
        let result = self.run_ac(sweep);
        self.finish(result)
    }

    fn run_ac(&mut self, sweep: &AcSweep) -> Result<Dataset, SimError> {
        let frequencies = sweep.frequencies()?;
        self.require_dc_path()?;
        self.start_analysis()?;
        let mut op = vec![0.0; self.system.size];
        self.solve_dc(&mut op, &Point::DC, "AC operating point")?;
        // The states settle at the operating point and stay there for the sweep.
        self.settle(&mut op, &Point::DC, "AC operating point")?;

        // G: the DC equations linearized exactly at the operating point. Newton's last
        // linearization was around the iterate before it.
        self.load(&op, &Point::DC, Iteration::FromSolution);
        let conductances = self.system.values.clone();

        // C and b, from the devices.
        let size = self.system.size;
        let mut reactive = vec![0.0; conductances.len()];
        let mut stimulus = vec![Complex64::new(0.0, 0.0); size];
        let ctx = AcContext {
            op: Solution::new(&op),
            gmin: self.options.gmin,
            states: &self.states,
        };
        let started = Instant::now();
        let mut stamper = AcStamper::new(&mut reactive, &mut stimulus);
        for device in self.circuit.devices() {
            device.load_ac(&ctx, &mut stamper);
        }
        self.stats.load_time += started.elapsed();

        let fallbacks = self.stats.ac_fallbacks;
        let mut solver = self.options.solver.create_ac();
        solver
            .analyze(size, &self.system.pattern)
            .map_err(|e| SimError::Solver(e.to_string()))?;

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
            signals: voltages.chain(own).chain(currents).collect(),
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
            let started = Instant::now();
            let factored = solver.factor(&matrix);
            self.stats.factor_time += started.elapsed();
            self.stats.factorizations += 1;
            self.stats.ac_fallbacks = fallbacks + solver.fallbacks();
            factored.map_err(|e| self.solver_error(e))?;
            x.copy_from_slice(&stimulus);
            let started = Instant::now();
            let solved = solver.solve(&mut x);
            self.stats.solve_time += started.elapsed();
            self.stats.solves += 1;
            self.stats.ac_fallbacks = fallbacks + solver.fallbacks();
            solved.map_err(|e| self.solver_error(e))?;

            if let Some(axis) = dataset.axis.as_mut() {
                axis.values.push(frequency);
            }
            let (voltages, rest) = dataset.signals.split_at_mut(self.named_nodes);
            let (own, currents) = rest.split_at_mut(self.subsystem_signals);
            for (signal, &value) in voltages.iter_mut().zip(&x) {
                signal.push_complex(value);
            }
            let solution = AcSolution::new(&x);
            own_values.clear();
            for subsystem in self.circuit.subsystems() {
                subsystem.record_ac(solution, &mut own_values);
            }
            for (signal, &value) in own.iter_mut().zip(&own_values) {
                signal.push_complex(value);
            }
            device_currents.clear();
            for (device, &count) in self.circuit.devices().iter().zip(&self.current_counts) {
                let expected = device_currents.len() + count;
                device.currents_ac(&ctx, omega, solution, &mut device_currents);
                // A device that does not report a current in AC must not shift the
                // others: its currents are "not a number".
                device_currents.resize(expected, Complex64::new(f64::NAN, f64::NAN));
            }
            for (signal, &value) in currents.iter_mut().zip(&device_currents) {
                signal.push_complex(value);
            }
            self.report((i + 1) as f64 / count as f64);
        }
        Ok(dataset)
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
