//! Transient analysis (`.tran`).
//!
//! The loop follows SPICE: an initial operating point (or the initial conditions with
//! `uic`), then steps whose size is set by the devices' local truncation error, ending
//! exactly on every breakpoint. The first step after t = 0 and after every breakpoint
//! uses Backward Euler, which stops the trapezoidal rule from ringing after a corner.

use super::{Driven, MAX_SETTLING_ROUNDS, Point, Simulator, WatchCrossing, load_context, sample};
use crate::{
    AnalysisKind, Dataset, Event, Integration, Iteration, Mode, Signal, SignalKind, SimError,
    Solution,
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
/// The very first step is this many times smaller than a step after any other
/// breakpoint (see [`initial_step`]).
const FIRST_POINT_CUT: f64 = 10.0;
/// A rule fires at a time point when its trigger crossed less than this fraction of
/// `tstop` before it; otherwise the step is retaken to end at the crossing. A watch of a
/// subsystem is read the same way, within the subsystem's time resolution if that is
/// finer.
const EVENT_TOLERANCE: f64 = 1e-9;
/// At most this many retakes locate one crossing; then the rule fires where it is.
const MAX_EVENT_RETAKES: usize = 10;
/// After a driver's level or conductance jumps, or a signal a subsystem reports does,
/// the next step is at most this fraction of the finest event tolerance: a node that
/// jumps with the driver, such as one on a resistor, has jumped at its end, so a watch
/// reading the node crosses within the tolerance, and the jump is drawn as a vertical
/// edge.
const AFTER_DRIVEN: f64 = 0.5;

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

/// SPICE3's first step (`dctran.c`): `min(tstop/100, tstep)/10`, at most `tmax`, and,
/// as after any breakpoint, at most a tenth of `tstop/50` and of the gap to the first
/// breakpoint; then ten times smaller again, because the first step has no history:
/// its truncation error cannot be estimated and it is accepted unchecked. A `tstep` of
/// 0 (not given) leaves its term out.
///
/// The step must not be much smaller than that. At a step of `h` a capacitance `C` is a
/// conductance `C/h`, and a source's current is a sum of such terms over its node: in
/// a femtosecond step, femtofarads become siemens and the rounding of the node voltages
/// alone moves that sum by more than `abstol`, so Newton cannot converge.
fn initial_step(spec: &Transient, tmax: f64, gap: f64) -> f64 {
    let suggested = if spec.tstep > 0.0 {
        (spec.tstop / 100.0).min(spec.tstep)
    } else {
        spec.tstop / 100.0
    } / 10.0;
    suggested
        .min(tmax)
        .min(AFTER_BREAKPOINT * (spec.tstop / 50.0).min(gap))
        / FIRST_POINT_CUT
}

impl Simulator {
    /// Runs a transient analysis (`.tran`) and returns every accepted time point from
    /// `tstart` to `tstop`.
    pub fn transient(&mut self, spec: &Transient) -> Result<Dataset, SimError> {
        let result = self.run_transient(spec);
        self.finish(result)
    }

    fn run_transient(&mut self, spec: &Transient) -> Result<Dataset, SimError> {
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
        let event_tolerance = EVENT_TOLERANCE * spec.tstop;
        // Each subsystem's watches are read within its time resolution, if finer.
        let tolerances: Vec<f64> = self
            .circuit
            .subsystems()
            .iter()
            .map(|s| {
                s.time_resolution()
                    .filter(|r| *r > 0.0)
                    .map_or(event_tolerance, |r| r.min(event_tolerance))
            })
            .collect();
        let finest = tolerances.iter().copied().fold(event_tolerance, f64::min);
        if spec.uic {
            self.reset_analysis();
        } else {
            self.start_analysis()?;
        }

        let mut dataset = self.empty_dataset(
            AnalysisKind::Transient,
            Some(Signal::new("time", SignalKind::Time)),
        );
        let mut x = vec![0.0; self.system.size];

        // The initial point.
        let initial = Point {
            mode: Mode::TransientOp { uic: spec.uic },
            forced: &forced,
            ..Point::DC
        };
        if spec.uic {
            // Device `ic=` values apply only here, as in SPICE3.
            for &(row, volts) in &forced {
                x[row] = volts;
            }
            for device in self.circuit.devices() {
                device.apply_initial_conditions(&mut x);
            }
            // With no operating point, the subsystems start from what their watches
            // read there.
            self.start_subsystems(&x)?;
        } else {
            self.solve_dc(&mut x, &initial, "transient initial operating point")?;
            self.settle(&mut x, &initial, "transient initial operating point")?;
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
            initial_step(spec, tmax, first_gap)
        };
        let mut first_step = true;
        let mut next = x.clone();
        // The time a crossing was located at, which the steps must reach exactly, and
        // how many times the step was retaken to locate it.
        let mut event_target: Option<f64> = None;
        let mut retakes = 0;
        let mut watched = Vec::new();
        // After a jump, the step that was due after it, taken once the short step that
        // shows the change has been accepted.
        let mut after_change: Option<f64> = None;

        while t < spec.tstop {
            let wanted = h.min(tmax);
            // The step ends at `t + wanted` at the latest (or on a corner within `hmin`
            // after it): a subsystem that computes its changes ahead computes them up to
            // there, so that its next change before it is a breakpoint.
            for subsystem in self.circuit.subsystems_mut() {
                subsystem.look_ahead(t + wanted + hmin)?;
            }
            let breakpoint = self.next_breakpoint(t, spec, hmin);
            // A crossing being located is a corner the steps must end on, like a
            // breakpoint, until it is reached.
            let target = event_target.filter(|&e| e < breakpoint - hmin);
            let corner = target.unwrap_or(breakpoint);
            let mut step = wanted;
            let mut at_corner = false;
            if t + step >= corner - hmin {
                step = corner - t;
                at_corner = true;
            } else if corner - (t + step) < 0.5 * step {
                // Split the rest evenly instead of leaving a sliver before the corner.
                step = 0.5 * (corner - t);
            }
            let at_breakpoint = at_corner && target.is_none();
            let new_t = if at_corner { corner } else { t + step };

            let integration =
                Integration::new(method, order, [step, steps[0], steps[1]], &self.options);
            let point = Point {
                mode: Mode::Transient,
                time: new_t,
                integration: Some(&integration),
                ..Point::DC
            };
            if !self.solve_time_point(&mut next, &x, &point)? {
                self.stats.rejected_steps += 1;
                h = step / NEWTON_CUT;
                order = 1;
                if h < hmin {
                    return Err(SimError::TimestepTooSmall { time: t, step: h });
                }
                continue;
            }

            let lte = if spec.fixed_step {
                f64::INFINITY
            } else {
                self.truncation_step(&next, &point)
            };
            if !first_step && lte < REJECT_BELOW * step {
                self.stats.rejected_steps += 1;
                h = lte;
                if h < hmin {
                    return Err(SimError::TimestepTooSmall { time: t, step: h });
                }
                continue;
            }

            // A rule whose trigger became true during the step fires at the crossing,
            // and a watched voltage that crossed a threshold is read there: if that is
            // further before the end of the step than its tolerance, the step is retaken
            // to end just after it.
            let crossing = self.first_crossing(&x, t, &next, new_t);
            self.watch_crossings(&x, t, &next, new_t, &mut watched);
            let retake = watched
                .iter()
                .map(|c| (c.time, tolerances[c.subsystem]))
                .chain(crossing.as_ref().map(|(time, _)| (*time, event_tolerance)))
                .filter(|&(time, tolerance)| time < new_t - tolerance)
                .map(|(time, tolerance)| time + 0.5 * tolerance)
                .fold(f64::INFINITY, f64::min);
            if retake.is_finite() && retakes < MAX_EVENT_RETAKES {
                retakes += 1;
                self.stats.rejected_steps += 1;
                event_target = Some(retake);
                h = retake - t;
                continue;
            }

            // Accept the point.
            std::mem::swap(&mut x, &mut next);
            self.accept(&x, &point);
            self.stats.accepted_steps += 1;
            t = new_t;
            steps = [step, steps[0], steps[1]];
            first_step = false;
            if t >= spec.tstart {
                self.record_time(&x, t, &point, &mut dataset);
            }
            // The point is recorded with the states it was solved with; the new states
            // apply from the next step on.
            let fired = match crossing {
                Some((_, rules)) => {
                    self.fire(rules, &x, t)?;
                    true
                }
                None => false,
            };
            // The subsystems sample their supplies here, read their watches' new values
            // from the crossings on, then make every change due by now.
            let solution = Solution::new(&x);
            for subsystem in self.circuit.subsystems_mut() {
                sample(subsystem.as_mut(), solution);
            }
            let read = !watched.is_empty();
            for crossing in watched.drain(..) {
                self.watch_values[crossing.subsystem][crossing.watch] = crossing.value;
                self.circuit.subsystems_mut()[crossing.subsystem].input_changed(
                    crossing.watch,
                    crossing.value,
                    crossing.time,
                );
                self.stats.events += 1;
            }
            let driven = self.advance_subsystems(t)?;
            if fired || read || target.is_some_and(|e| e <= t) {
                event_target = None;
                retakes = 0;
            }

            // After an event the circuit has changed, as after a source's corner.
            let corner = at_breakpoint || fired || driven != Driven::Nothing;
            // This point was the short step after a jump: the steps go on as they would
            // have from the change.
            let resumed = after_change.take();
            if spec.fixed_step {
                h = tmax;
                order = if corner { 1 } else { method.max_order() };
            } else if let Some(due) = resumed {
                let gap = self.next_breakpoint(t, spec, hmin) - t;
                h = due.min(gap);
                order = 1;
            } else if corner {
                let gap = self.next_breakpoint(t, spec, hmin) - t;
                h = (MAX_GROWTH * step)
                    .min(lte)
                    .min(AFTER_BREAKPOINT * wanted.min(gap));
                order = 1;
            } else {
                h = (MAX_GROWTH * step).min(lte);
                order = method.max_order();
            }
            if driven == Driven::Jumped && !spec.fixed_step {
                // A node that follows the driver at once has jumped at the end of a
                // short step, where a watch reading it then crosses (see
                // `AFTER_DRIVEN`), instead of somewhere in a longer step, which a
                // crossing's search would retake many times to find.
                after_change = Some(resumed.unwrap_or(h));
                h = h.min(AFTER_DRIVEN * finest);
            }
        }
        Ok(dataset)
    }

    /// Newton at a time point, from the previous point's solution `start`, leaving the
    /// solution in `x`. Returns whether it converged.
    ///
    /// When Newton does not converge, the point is solved once more with refined solves
    /// (unless every solve already is), before the caller cuts the step. A small step
    /// makes the capacitances large conductances and can make the matrix badly scaled:
    /// rounding then moves the solution by more than Newton's tolerance, differently in
    /// each iteration, so Newton cannot converge (see [`Simulator::refine`]), and every
    /// cut of the step makes it worse, down to "time step too small". Circuits that
    /// converge without it never get here, so their results do not change.
    fn solve_time_point(
        &mut self,
        x: &mut [f64],
        start: &[f64],
        point: &Point<'_>,
    ) -> Result<bool, SimError> {
        let iterations = self.options.tran_max_iterations;
        let first = self.badly_scaled;
        for refined in [first, true] {
            x.copy_from_slice(start);
            match self.newton_with(
                x,
                point,
                iterations,
                Iteration::FromSolution,
                "transient",
                refined,
            ) {
                Ok(_) => return Ok(true),
                Err(SimError::NoConvergence { .. }) if !first => {}
                Err(SimError::NoConvergence { .. }) => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    /// The rules whose trigger became true between the solution `x0` at `t0` and `x1`
    /// at `t1`, with their guards holding at `t1`, and the time where the earliest of
    /// them crossed: the root of its trigger's distance (see `Condition::distance`),
    /// interpolated linearly between the two points.
    fn first_crossing(
        &mut self,
        x0: &[f64],
        t0: f64,
        x1: &[f64],
        t1: f64,
    ) -> Option<(f64, Vec<usize>)> {
        let (states, scratch) = (&self.states, &mut self.formulas);
        let mut earliest = f64::INFINITY;
        let mut rules = Vec::new();
        for (i, rule) in self.circuit.rules().iter().enumerate() {
            let trigger = rule.trigger();
            if trigger.holds(x0, t0, states, scratch)
                || !trigger.holds(x1, t1, states, scratch)
                || !rule.guards_hold(x1, t1, states, scratch)
            {
                continue;
            }
            let before = trigger.distance(x0, t0, states, scratch);
            let after = trigger.distance(x1, t1, states, scratch);
            let fraction = if after > before {
                (-before / (after - before)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            earliest = earliest.min(t0 + fraction * (t1 - t0));
            rules.push(i);
        }
        (!rules.is_empty()).then_some((earliest, rules))
    }

    /// Fires the rules `fired` at the accepted solution `x` at `time`, then every rule
    /// whose trigger became true because of the new states, at the same instant, until
    /// none does.
    fn fire(&mut self, mut fired: Vec<usize>, x: &[f64], time: f64) -> Result<(), SimError> {
        for round in 0..=MAX_SETTLING_ROUNDS {
            let before: Vec<bool> = {
                let (states, scratch) = (&self.states, &mut self.formulas);
                self.circuit
                    .rules()
                    .iter()
                    .map(|rule| rule.trigger().holds(x, time, states, scratch))
                    .collect()
            };
            self.apply_rules(&fired, x, time)?;
            self.log_events(&fired, time);
            fired = self
                .holding_rules(x, time)
                .into_iter()
                .filter(|&i| !before[i])
                .collect();
            if fired.is_empty() {
                return Ok(());
            }
            if round == MAX_SETTLING_ROUNDS {
                let rules = self.circuit.rules();
                return Err(SimError::EventCycle {
                    rules: fired.iter().map(|&i| rules[i].name().to_string()).collect(),
                    time: Some(time),
                });
            }
        }
        Ok(())
    }

    /// The first breakpoint more than `hmin` after `t`: a device corner, the next change
    /// a subsystem scheduled or a corner of its signals, `tstart` or `tstop`.
    fn next_breakpoint(&mut self, t: f64, spec: &Transient, hmin: f64) -> f64 {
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
        for subsystem in self.circuit.subsystems_mut() {
            let mut from = t;
            while let Some(corner) = subsystem.next_corner(from) {
                if corner > t + hmin {
                    next = next.min(corner);
                    break;
                }
                from = corner;
            }
            // A change scheduled within `hmin` of `t` is made at the end of the next
            // step, as no step is that short.
            if let Some(event) = subsystem.next_event()
                && event > t + hmin
            {
                next = next.min(event);
            }
        }
        next
    }

    /// The watched voltages that crossed a threshold between the solution `x0` at `t0`
    /// and `x1` at `t1`, each with the time it crossed: the root of the watch's
    /// distance, interpolated linearly between the two points. Replaces `out`.
    fn watch_crossings(
        &self,
        x0: &[f64],
        t0: f64,
        x1: &[f64],
        t1: f64,
        out: &mut Vec<WatchCrossing>,
    ) {
        out.clear();
        let (before, after) = (Solution::new(x0), Solution::new(x1));
        for (subsystem, (s, values)) in self
            .circuit
            .subsystems()
            .iter()
            .zip(&self.watch_values)
            .enumerate()
        {
            for (watch, (w, &value)) in s.watches().iter().zip(values).enumerate() {
                if w.reads(after, value) == value {
                    continue;
                }
                let (d0, d1) = (w.distance(before, value), w.distance(after, value));
                let fraction = if d1 > d0 {
                    (-d0 / (d1 - d0)).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                out.push(WatchCrossing {
                    subsystem,
                    watch,
                    value: !value,
                    time: t0 + fraction * (t1 - t0),
                });
            }
        }
    }

    /// Makes every subsystem's changes due by `time` and gives its drivers their new
    /// waveforms. Returns what that did to the drivers; a signal a subsystem reports
    /// that jumped counts as a driver that did.
    fn advance_subsystems(&mut self, time: f64) -> Result<Driven, SimError> {
        let mut driven = Driven::Nothing;
        let mut given = Vec::new();
        let mut events = Vec::new();
        for k in 0..self.watch_values.len() {
            let subsystem = &mut self.circuit.subsystems_mut()[k];
            let jumped = subsystem.advance(time)?;
            subsystem.take_warnings(&mut given);
            subsystem.take_events(&mut events);
            if jumped {
                driven = Driven::Jumped;
            }
            driven = driven.max(self.apply_changes(k));
        }
        for warning in given {
            if !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
        }
        for (time, what) in events {
            // In time order: an event may be dated before others already listed; at the
            // same time, after them.
            let at = self.events.partition_point(|e| e.time <= time);
            self.events.insert(
                at,
                Event {
                    time,
                    sweep: None,
                    what,
                },
            );
        }
        Ok(driven)
    }

    fn truncation_step(&self, x: &[f64], point: &Point<'_>) -> f64 {
        let ctx = self.context(x, point, Iteration::Next);
        self.circuit
            .devices()
            .iter()
            .map(|d| d.truncation_step(&ctx))
            .fold(f64::INFINITY, f64::min)
    }

    fn accept(&mut self, x: &[f64], point: &Point<'_>) {
        let ctx = load_context(&self.options, &self.states, x, point, Iteration::Next);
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
