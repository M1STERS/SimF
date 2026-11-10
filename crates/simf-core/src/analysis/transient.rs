//! Transient analysis (`.tran`).
//!
//! The loop follows SPICE: an initial operating point (or the initial conditions with
//! `uic`), then steps whose size is set by the devices' local truncation error, ending
//! exactly on every breakpoint. The first step after t = 0 and after every breakpoint
//! uses Backward Euler, which stops the trapezoidal rule from ringing after a corner.

use super::{Point, Simulator};
use crate::{
    AnalysisKind, Dataset, Integration, LoadContext, Mode, Signal, SignalKind, SimError, Solution,
};

/// A step whose truncation error asks for less than this fraction of it is rejected
/// and retried with the smaller step.
const REJECT_BELOW: f64 = 0.9;
/// A step may grow by at most this factor from one point to the next.
const MAX_GROWTH: f64 = 2.0;
/// After a breakpoint the step is at most this fraction of the previous step and of the
/// gap to the next breakpoint.
const AFTER_BREAKPOINT: f64 = 0.1;
/// When Newton fails at a time point, the step is divided by this factor.
const NEWTON_CUT: f64 = 8.0;
/// The first step, as a fraction of the maximum step. The first step has no history, so
/// its truncation error cannot be estimated and it is accepted unchecked; starting this
/// small keeps that unchecked error negligible, and doubling reaches the maximum step
/// in about 17 steps.
const FIRST_STEP: f64 = 1e-5;

/// A transient analysis: `.tran tstep tstop [tstart [tmax]] [uic]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Transient {
    /// Suggested output interval in seconds (`tstep`); it also caps the default maximum
    /// step. Zero when not given.
    pub tstep: f64,
    /// End time in seconds.
    pub tstop: f64,
    /// Time from which points are saved, in seconds.
    pub tstart: f64,
    /// Largest allowed step, in seconds. `None` uses SPICE's default,
    /// `min(tstep, (tstop - tstart)/50)`.
    pub tmax: Option<f64>,
    /// Skip the initial operating point and start from the initial conditions (`uic`).
    pub uic: bool,
    /// Node voltages from `.ic`: held during the initial operating point, or the
    /// starting voltages with `uic`.
    pub initial_voltages: Vec<(String, f64)>,
    /// Take every step at `tmax`, ignoring the truncation error (breakpoints are still
    /// hit). Meant for convergence studies of the integration methods.
    pub fixed_step: bool,
}

impl Transient {
    /// A transient from 0 to `tstop` with default settings.
    pub fn new(tstep: f64, tstop: f64) -> Self {
        Self {
            tstep,
            tstop,
            tstart: 0.0,
            tmax: None,
            uic: false,
            initial_voltages: Vec::new(),
            fixed_step: false,
        }
    }

    /// The largest step the analysis takes.
    pub fn max_step(&self) -> f64 {
        self.tmax.unwrap_or_else(|| {
            let span = (self.tstop - self.tstart) / 50.0;
            if self.tstep > 0.0 {
                self.tstep.min(span)
            } else {
                span
            }
        })
    }

    fn validate(&self) -> Result<(), SimError> {
        let invalid = |m: String| Err(SimError::InvalidTransient(m));
        let times = [
            ("tstep", self.tstep),
            ("tstop", self.tstop),
            ("tstart", self.tstart),
        ];
        if let Some((what, value)) = times.iter().find(|(_, v)| !v.is_finite() || *v < 0.0) {
            return invalid(format!("{what} must be a non-negative number, got {value}"));
        }
        if self.tstop <= 0.0 {
            return invalid("tstop must be greater than 0".into());
        }
        if self.tstart >= self.tstop {
            return invalid(format!(
                "tstart ({}) must be before tstop ({})",
                self.tstart, self.tstop
            ));
        }
        if let Some(tmax) = self.tmax
            && !(tmax.is_finite() && tmax > 0.0)
        {
            return invalid(format!("the maximum step must be positive, got {tmax}"));
        }
        Ok(())
    }
}

impl Simulator {
    /// Runs a transient analysis (`.tran`) and returns every accepted time point from
    /// `tstart` to `tstop`.
    pub fn transient(&mut self, spec: &Transient) -> Result<Dataset, SimError> {
        spec.validate()?;
        if !spec.uic {
            // The initial operating point is a DC solution.
            self.require_dc_path()?;
        }
        let forced = self.forced_rows(&spec.initial_voltages)?;
        let tmax = spec.max_step();
        // Below this, steps are no longer meaningful (SPICE uses 1e-11·tmax); the
        // second term keeps `t + h` distinguishable from `t` in double precision.
        let hmin = (1e-11 * tmax).max(1e-14 * spec.tstop);
        let method = self.options.method;

        let mut dataset = self.empty_dataset(
            AnalysisKind::Transient,
            Some(Signal::new("time", SignalKind::Time)),
        );
        let mut x = vec![0.0; self.system.size];

        // The initial point.
        let initial = Point {
            mode: Mode::TransientOp { uic: spec.uic },
            time: 0.0,
            integration: None,
            forced: &forced,
        };
        if spec.uic {
            // Device `ic=` values apply only here, as in SPICE3.
            for &(row, volts) in &forced {
                x[row] = volts;
            }
            for device in self.circuit.devices() {
                device.apply_initial_conditions(&mut x);
            }
        } else {
            self.solve(
                &mut x,
                &initial,
                self.options.dc_max_iterations,
                "transient initial operating point",
            )?;
            if spec.tstart <= 0.0 {
                self.record_time(&x, 0.0, &initial, &mut dataset);
            }
        }
        self.accept(&x, &initial);
        if spec.uic && spec.tstart <= 0.0 {
            // Not a solved point: the initial-condition vector, with capacitors at rest.
            let start = Point {
                mode: Mode::Transient,
                ..initial
            };
            self.record_time(&x, 0.0, &start, &mut dataset);
        }

        let mut t = 0.0;
        // Accepted steps, most recent first (only the first is meaningful at the start,
        // where the history of every device is constant).
        let mut steps = [tmax; 3];
        let mut order = 1;
        let first_gap = self.next_breakpoint(t, spec, hmin) - t;
        let mut h = if spec.fixed_step {
            tmax
        } else {
            // Start tiny and let the step double (see FIRST_STEP). This also resolves
            // jumps just after t = 0, such as source nodes that start at 0 under uic.
            (FIRST_STEP * tmax).min(AFTER_BREAKPOINT * first_gap)
        };
        let mut first_step = true;
        let mut next = x.clone();

        while t < spec.tstop {
            let breakpoint = self.next_breakpoint(t, spec, hmin);
            let wanted = h.min(tmax);
            let mut step = wanted;
            let mut at_breakpoint = false;
            if t + step >= breakpoint - hmin {
                step = breakpoint - t;
                at_breakpoint = true;
            } else if breakpoint - (t + step) < 0.5 * step {
                // Split the rest evenly instead of leaving a sliver before the corner.
                step = 0.5 * (breakpoint - t);
            }
            let new_t = if at_breakpoint { breakpoint } else { t + step };

            let integration =
                Integration::new(method, order, [step, steps[0], steps[1]], &self.options);
            let point = Point {
                mode: Mode::Transient,
                time: new_t,
                integration: Some(&integration),
                forced: &[],
            };
            next.copy_from_slice(&x);
            match self.solve(
                &mut next,
                &point,
                self.options.tran_max_iterations,
                "transient",
            ) {
                Ok(_) => {}
                Err(SimError::NoConvergence { .. }) => {
                    h = step / NEWTON_CUT;
                    order = 1;
                    if h < hmin {
                        return Err(SimError::TimestepTooSmall { time: t, step: h });
                    }
                    continue;
                }
                Err(e) => return Err(e),
            }

            let lte = if spec.fixed_step {
                f64::INFINITY
            } else {
                self.truncation_step(&next, &point)
            };
            if !first_step && lte < REJECT_BELOW * step {
                h = lte;
                if h < hmin {
                    return Err(SimError::TimestepTooSmall { time: t, step: h });
                }
                continue;
            }

            // Accept the point.
            std::mem::swap(&mut x, &mut next);
            self.accept(&x, &point);
            t = new_t;
            steps = [step, steps[0], steps[1]];
            first_step = false;
            if t >= spec.tstart {
                self.record_time(&x, t, &point, &mut dataset);
            }

            if spec.fixed_step {
                h = tmax;
                order = if at_breakpoint { 1 } else { method.max_order() };
            } else if at_breakpoint {
                let gap = self.next_breakpoint(t, spec, hmin) - t;
                h = (MAX_GROWTH * step)
                    .min(lte)
                    .min(AFTER_BREAKPOINT * wanted.min(gap));
                order = 1;
            } else {
                h = (MAX_GROWTH * step).min(lte);
                order = method.max_order();
            }
        }
        Ok(dataset)
    }

    /// Rows of the nodes named in `.ic`, with their voltages.
    fn forced_rows(&self, initial: &[(String, f64)]) -> Result<Vec<(usize, f64)>, SimError> {
        initial
            .iter()
            .map(|(name, volts)| {
                self.circuit
                    .find_node(name)
                    .and_then(|node| node.row())
                    .map(|row| (row, *volts))
                    .ok_or_else(|| SimError::UnknownNode(name.clone()))
            })
            .collect()
    }

    /// The first breakpoint more than `hmin` after `t`: a device corner, `tstart` or
    /// `tstop`.
    fn next_breakpoint(&self, t: f64, spec: &Transient, hmin: f64) -> f64 {
        let mut next = spec.tstop;
        if spec.tstart > t + hmin {
            next = next.min(spec.tstart);
        }
        for device in self.circuit.devices() {
            let mut from = t;
            while let Some(corner) = device.next_breakpoint(from) {
                if corner > t + hmin {
                    next = next.min(corner);
                    break;
                }
                from = corner;
            }
        }
        next
    }

    fn truncation_step(&self, x: &[f64], point: &Point<'_>) -> f64 {
        let ctx = self.context(x, point);
        self.circuit
            .devices()
            .iter()
            .map(|d| d.truncation_step(&ctx))
            .fold(f64::INFINITY, f64::min)
    }

    fn accept(&mut self, x: &[f64], point: &Point<'_>) {
        let ctx = LoadContext {
            x: Solution::new(x),
            source_scale: 1.0,
            gmin: self.options.gmin,
            mode: point.mode,
            time: point.time,
            integration: point.integration,
        };
        for device in self.circuit.devices_mut() {
            device.accept(&ctx);
        }
    }

    fn record_time(&self, x: &[f64], t: f64, point: &Point<'_>, dataset: &mut Dataset) {
        if let Some(axis) = dataset.axis.as_mut() {
            axis.values.push(t);
        }
        self.record(x, point, dataset);
    }
}
