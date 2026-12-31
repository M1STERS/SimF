//! Transient analysis (`.tran`).
//!
//! The loop follows SPICE: an initial operating point (or the initial conditions with
//! `uic`), then steps whose size is set by the devices' local truncation error, ending
//! exactly on every breakpoint. The first step after t = 0 and after every breakpoint
//! uses Backward Euler, which stops the trapezoidal rule from ringing after a corner; so
//! does the step after a value was seen to ring all the same (see `Ringing`).

use super::parts::waves::may_play;
use super::trails::{Causes, Hint, Trails};
use super::{Driven, MAX_SETTLING_ROUNDS, Point, Simulator, WatchCrossing, load_context, sample};
use crate::waveform::FunctionSettings;
use crate::{
    AnalysisKind, Dataset, Event, Integration, IntegrationMethod, Iteration, Mode, NetworkInput,
    NetworkOutput, Recording, Screen, Signal, SignalKind, SimError, Solution, Tape,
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
/// A change from one point to the next smaller than this part of the value (or than
/// [`RINGING_FLOOR`]) is rounding, not ringing.
const RINGING_TOLERANCE: f64 = 1e-9;
/// See [`RINGING_TOLERANCE`]: in volts or amperes.
const RINGING_FLOOR: f64 = 1e-12;
/// A change that rings takes back the one before it to within this part. The trapezoidal
/// rule turns the error of a part that settles `k` times faster than the step round by
/// `(k/2 - 1)/(k/2 + 1)`: one that is not so close to 1 dies out by itself.
const RINGING_MATCH: f64 = 0.05;
/// A value that turned round so at this many points in a row rings.
const RINGING_TURNS: u8 = 2;
/// See [`Ringing::wait_longer`].
const RINGING_LONGEST_WAIT: u32 = 16;
/// After a driver's level or conductance jumps, or a signal a subsystem reports does,
/// the next step is at most this fraction of the finest event tolerance: a node that
/// jumps with the driver, such as one on a resistor, has jumped at its end, so a watch
/// reading the node crosses within the tolerance, and the jump is drawn as a vertical
/// edge.
const AFTER_DRIVEN: f64 = 0.5;
/// When the common time steps take over from the parts' own (see [`super::parts::waves`]), the
/// step after the first is this part of the largest, unless the truncation error asks for
/// less.
const RESUMED: f64 = 1e-3;
/// How long what a part sends by radio takes to the circuit's other parts, in seconds
/// (assumed: a short packet's time).
const ON_THE_AIR: f64 = 100e-6;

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
    /// Run on past `tstop`, until the caller stops advancing it (see
    /// [`Simulator::begin_transient`]): `tstop` then only sets the run's scale (the
    /// default maximum step, the first step and the tolerance of events) and is not a
    /// breakpoint. [`Simulator::transient`] ignores it and stops at `tstop`.
    pub open_ended: bool,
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
            open_ended: false,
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

/// The solution a step starts from and the one it ends at, each with its time.
type Step<'a> = ((&'a [f64], f64), (&'a [f64], f64));

/// How far a [`TransientRun`] has gone, after [`Simulator::advance`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    /// The run can go on; its last accepted point is at `time`.
    Running {
        /// The time of the last accepted point, in seconds.
        time: f64,
    },
    /// The run reached `tstop`, or failed, or the simulator ran another analysis
    /// since it began: it takes no more steps.
    Finished,
}

/// A transient analysis run in pieces: begun by [`Simulator::begin_transient`], taken
/// further by [`Simulator::advance`], with its points and events taken as they come.
///
/// It holds everything the analysis's loop carries from one step to the next, so where
/// the pieces end never changes the steps: the run takes the same points, with the
/// same values, as [`Simulator::transient`] does in one call.
#[derive(Debug)]
pub struct TransientRun {
    pub(super) spec: Transient,
    /// The simulator's analysis this run is (see `Simulator::analysis`).
    analysis: u64,
    pub(super) tmax: f64,
    /// The smallest step, as set at the start; an open-ended run raises it with the
    /// time (see [`Simulator::advance`]).
    pub(super) hmin: f64,
    method: IntegrationMethod,
    pub(super) event_tolerance: f64,
    /// Each subsystem's watches are read within its time resolution, if finer.
    tolerances: Vec<f64>,
    pub(super) finest: f64,
    /// The time of the last accepted point, and its solution.
    pub(super) t: f64,
    pub(super) x: Vec<f64>,
    /// Work space: the solution of the point being tried.
    next: Vec<f64>,
    /// Accepted steps, most recent first (only the first is meaningful at the start,
    /// where the history of every device is constant).
    steps: [f64; 3],
    order: usize,
    ringing: Ringing,
    /// The next step is with Backward Euler only because a value rings.
    damping: bool,
    /// The next step wanted.
    h: f64,
    first_step: bool,
    /// The time a crossing was located at, which the steps must reach exactly, and how
    /// many times the step was retaken to locate it.
    event_target: Option<f64>,
    retakes: usize,
    watched: Vec<WatchCrossing>,
    /// After a jump, the step that was due after it, taken once the short step that
    /// shows the change has been accepted.
    after_change: Option<f64>,
    /// The last point ended with a jump, which the next one solves for: a driver's output
    /// or a rule's state changed at once.
    jumped: bool,
    /// What the large parts did after the edges before (see [`super::trails`]).
    trails: Trails,
    /// The points accepted and not yet taken.
    pub(super) points: Tape,
    /// The events logged and not yet taken.
    events: Vec<Event>,
    /// What the parts did on their networks, not yet taken.
    network: Vec<NetworkEvent>,
    /// What the parts' screens showed, not yet taken.
    screens: Vec<ScreenEvent>,
    finished: bool,
}

/// What a part's screen shows from a time on.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenEvent {
    /// When, in seconds.
    pub time: f64,
    /// The part, named as the circuit names it.
    pub part: String,
    /// What it shows.
    pub screen: Screen,
}

/// What a part of the circuit did on the network outside it.
#[derive(Debug, Clone, PartialEq)]
pub struct NetworkEvent {
    /// When, in seconds.
    pub time: f64,
    /// The part, named as the circuit names it.
    pub part: String,
    /// What.
    pub what: NetworkOutput,
}

/// Finds the trapezoidal rule's ringing. The rule keeps the size of an error in a part of
/// the circuit much faster than the step (an LED's capacitance through its resistor,
/// once the steps have grown after an edge) and turns its sign at every step, so a value
/// that should be at rest jumps up and down for ever, each time by as much as before. The
/// next step is then taken with Backward Euler, which takes such an error out at once.
///
/// That it turns round is not enough to tell: an oscillation small next to its bias, such
/// as an oscillator's start, has a truncation error small enough for steps of half a
/// period and more, and damping it would keep the oscillator from starting. But its
/// changes from point to point differ in size, up to steps of some two periods. (With longer
/// ones, which only an oscillation under about 1e-4 of its bias allows, it can be damped;
/// a largest step below the period avoids that.)
#[derive(Debug, Clone, Default)]
struct Ringing {
    /// Each unknown's last change, and at how many points in a row it turned round.
    changes: Vec<(f64, u8)>,
    /// How many points are left before it looks again, and how many it waited last,
    /// after damped steps that were no use.
    left: u32,
    waited: u32,
}

impl Ringing {
    /// Takes the point `x` reached from `before` by a step of order `order`, and says
    /// whether a value rings. Only steps of the trapezoidal rule itself count.
    fn after(&mut self, before: &[f64], x: &[f64], order: usize) -> bool {
        if order < 2 {
            self.changes.clear();
            return false;
        }
        if self.left > 0 {
            self.left -= 1;
            return false;
        }
        self.changes.resize(x.len(), (0.0, 0));
        let mut rings = false;
        for ((change, turns), (&from, &to)) in self.changes.iter_mut().zip(before.iter().zip(x)) {
            let now = to - from;
            let counts = now.abs() > RINGING_TOLERANCE * to.abs() + RINGING_FLOOR;
            *turns = if counts && (now + *change).abs() <= RINGING_MATCH * now.abs() {
                *turns + 1
            } else {
                0
            };
            *change = now;
            rings |= *turns >= RINGING_TURNS;
        }
        if rings {
            self.changes.clear();
        }
        rings
    }
}

impl Ringing {
    /// The damped step was no use, as other parts of the circuit move: in one where they
    /// always do, it is tried less and less often, but at least every
    /// [`RINGING_LONGEST_WAIT`] points and a few.
    fn wait_longer(&mut self) {
        self.changes.clear();
        self.waited = (2 * self.waited).clamp(1, RINGING_LONGEST_WAIT);
        self.left = self.waited;
    }
}

impl TransientRun {
    /// Its steps start again at its time, as after a driver's jump: something may have
    /// changed there, and the steps before it are not known.
    pub(super) fn resume(&mut self) {
        self.steps = [self.tmax; 3];
        self.order = 1;
        self.ringing = Ringing::default();
        self.damping = false;
        self.jumped = true;
        self.event_target = None;
        self.retakes = 0;
        self.h = AFTER_DRIVEN * self.finest;
        self.after_change = Some(RESUMED * self.tmax);
    }

    /// The same where every part is at rest and nothing jumps: no step as short as after a jump
    /// is needed first. (Of a part that moves, the error estimate of such a step would know
    /// nothing.)
    pub(super) fn resume_smoothly(&mut self) {
        self.resume();
        self.jumped = false;
        self.h = RESUMED * self.tmax;
        self.after_change = None;
    }

    /// The time of the last accepted point, in seconds.
    pub fn time(&self) -> f64 {
        self.t
    }

    /// Whether the run takes no more steps: it reached `tstop`, failed, or the
    /// simulator ran another analysis.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// The points accepted since the last call (the first call also has the initial
    /// point, unless `tstart` is after it), with the signals of [`Simulator::transient`]'s results. The run keeps
    /// none of them, so a long run's memory is the caller's.
    pub fn take_points(&mut self) -> Dataset {
        self.take_recording().into_dataset()
    }

    /// As [`take_points`](TransientRun::take_points), but each signal only where it changes:
    /// in a circuit most of whose signals rest, far less to store and to read.
    pub fn take_recording(&mut self) -> Recording {
        self.take_tape().into_recording()
    }

    /// As [`take_recording`](TransientRun::take_recording), but what was played from stored
    /// waveforms is not written out as points yet: that can be done elsewhere, or not at all.
    pub fn take_tape(&mut self) -> Tape {
        self.points.take()
    }

    /// The events logged since the last call, in the order they were logged. A part
    /// may report an event dated before one already taken (a microcontroller tells of
    /// a byte once it is sent), so a caller that wants them in time order sorts them;
    /// [`Simulator::transient`]'s list is in time order, those of the same time in
    /// the order they were logged.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// What the parts did on the networks outside the circuit since the last call: each
    /// part's in time order. A run made in one call ([`Simulator::transient`]) has no
    /// network, and keeps none of it.
    pub fn take_network(&mut self) -> Vec<NetworkEvent> {
        std::mem::take(&mut self.network)
    }

    /// What the parts' screens showed since the last call, each part's in time order. A run
    /// made in one call ([`Simulator::transient`]) keeps none of it.
    pub fn take_screens(&mut self) -> Vec<ScreenEvent> {
        std::mem::take(&mut self.screens)
    }
}

impl Simulator {
    /// Runs a transient analysis (`.tran`) and returns every accepted time point from
    /// `tstart` to `tstop`.
    pub fn transient(&mut self, spec: &Transient) -> Result<Dataset, SimError> {
        let result = self.run_transient(spec);
        self.finish(result)
    }

    fn run_transient(&mut self, spec: &Transient) -> Result<Dataset, SimError> {
        // It ends at `tstop`, open-ended or not.
        let ended;
        let spec = if spec.open_ended {
            ended = Transient {
                open_ended: false,
                ..spec.clone()
            };
            &ended
        } else {
            spec
        };
        let mut run = self.start_transient(spec, false)?;
        self.step_transient(&mut run, spec.tstop, &mut || true)?;
        Ok(run.points.into_dataset())
    }

    /// Begins a transient analysis to be run in pieces with [`Simulator::advance`]:
    /// computes the initial operating point (or applies the initial conditions with
    /// `uic`, or for a circuit with no operating point), whose point is the first that
    /// [`TransientRun::take_points`] gives.
    ///
    /// With [`Transient::open_ended`] the run has no end: `tstop` only sets its scale.
    /// Running any other analysis on this simulator ends the run.
    pub fn begin_transient(&mut self, spec: &Transient) -> Result<TransientRun, SimError> {
        let result = self.start_transient(spec, true);
        result.map_err(|e| self.explain(e))
    }

    /// Takes the run's steps while its time is before `until` (the last one may end
    /// after it, as the steps never depend on where a piece ends), and stops at
    /// `tstop` unless the run is open-ended. An open-ended run advanced until
    /// `f64::INFINITY` never returns: advance it piece by piece.
    ///
    /// An error ends the run: it is returned once, and the run is finished. The
    /// points accepted before it are still in the run.
    pub fn advance(&mut self, run: &mut TransientRun, until: f64) -> Result<Progress, SimError> {
        self.advance_while(run, until, &mut || true)
    }

    /// As [`Simulator::advance`], but the piece also ends as soon as `go_on`, asked before
    /// each step, says no: a caller with little time (a window) gets the run back
    /// after the step under way, which is never cut. Where a piece ends still changes nothing.
    pub fn advance_while(
        &mut self,
        run: &mut TransientRun,
        until: f64,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Progress, SimError> {
        if run.finished {
            return Ok(Progress::Finished);
        }
        if run.analysis != self.analysis {
            run.finished = true;
            return Err(SimError::InvalidTransient(
                "the simulator ran another analysis since this run began".into(),
            ));
        }
        let result = self.step_transient(run, until, go_on);
        if let Some(fresh) = self.fresh_events.as_mut() {
            run.events.append(fresh);
        }
        run.network.append(&mut self.fresh_network);
        run.screens.append(&mut self.fresh_screens);
        match result {
            Ok(()) if run.finished => Ok(Progress::Finished),
            Ok(()) => Ok(Progress::Running { time: run.t }),
            Err(e) => {
                run.finished = true;
                Err(self.explain(e))
            }
        }
    }

    /// Sets the state variable `state` (named as [`Circuit::states`](crate::Circuit::states)
    /// lists it, in any case) to `value` at the run's time, as a rule firing there
    /// would: the run's last point keeps the value it was solved with, the change is
    /// logged as an event ("`state` = `value`"), the rules it makes true fire at once,
    /// and the next step is short and starts again with Backward Euler, as after any
    /// corner. Setting the value the state already has changes nothing.
    pub fn set_state(
        &mut self,
        run: &mut TransientRun,
        state: &str,
        value: f64,
    ) -> Result<(), SimError> {
        let fail = |reason: String| SimError::LiveInput {
            what: state.to_string(),
            reason,
        };
        self.check_live(run).map_err(fail)?;
        if !value.is_finite() {
            return Err(fail(format!(
                "the value must be a finite number, got {value}"
            )));
        }
        let index = self
            .circuit
            .states()
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case(state))
            .ok_or_else(|| fail("the circuit has no state of that name".into()))?;
        if self.states[index] == value {
            return Ok(());
        }
        self.stop_playing(run)?;
        let (x, t) = (&run.x, run.t);
        // The rules whose trigger holds before the change, to find those it makes true.
        let before: Vec<bool> = {
            let (states, scratch) = (&self.states, &mut self.formulas);
            self.circuit
                .rules()
                .iter()
                .map(|rule| rule.trigger().holds(x, t, states, scratch))
                .collect()
        };
        self.states[index] = value;
        self.wake_parts();
        let event = Event {
            time: t,
            sweep: None,
            what: format!("{} = {value}", self.circuit.states()[index].0),
        };
        self.log_event(event, false);
        self.stats.events += 1;
        let fired: Vec<usize> = self
            .holding_rules(x, t)
            .into_iter()
            .filter(|&i| !before[i])
            .collect();
        let result = if fired.is_empty() {
            Ok(())
        } else {
            self.fire(fired, x, t)
        };
        if let Some(fresh) = self.fresh_events.as_mut() {
            run.events.append(fresh);
        }
        if let Err(e) = result {
            run.finished = true;
            return Err(self.explain(e));
        }
        run.trails.meet_corner();
        // The circuit has changed: the next step is short, as after a rule firing.
        let gap = self.next_breakpoint(t, &run.spec, run.hmin) - t;
        run.h = run.h.min(AFTER_BREAKPOINT * run.steps[0].min(gap));
        run.order = 1;
        run.damping = false;
        run.jumped = true;
        Ok(())
    }

    /// Adds `points` (time, value) to the PWL waveform of the independent source
    /// `source` (named in any case) at the run's time (see
    /// [`PiecewiseLinear::append`](crate::waveform::PiecewiseLinear::append)): what is
    /// already simulated does not change, and the new corners are breakpoints.
    pub fn append_waveform(
        &mut self,
        run: &mut TransientRun,
        source: &str,
        points: &[(f64, f64)],
    ) -> Result<(), SimError> {
        let fail = |reason: String| SimError::LiveInput {
            what: source.to_string(),
            reason,
        };
        self.check_live(run).map_err(fail)?;
        self.stop_playing(run)?;
        let device = self
            .circuit
            .devices_mut()
            .iter_mut()
            .find(|d| d.name().eq_ignore_ascii_case(source))
            .ok_or_else(|| fail("there is no device of that name".into()))?;
        let independent = device
            .as_source_mut()
            .ok_or_else(|| fail("it is not an independent source".into()))?;
        independent.append_waveform(run.t, points).map_err(fail)?;
        self.wake_parts();
        self.forget_waves();
        run.trails.forget();
        Ok(())
    }

    /// Sends `bytes` at the run's time to the port `port` of the subsystem named `part`
    /// (in any case), as a computer connected to it would: `X1:chip`'s `USB Serial/JTAG`,
    /// say (see [`Subsystem::send_bytes`](crate::Subsystem::send_bytes)). What is already
    /// simulated does not change, nor does the circuit: only what the subsystem does with
    /// the bytes.
    pub fn send_bytes(
        &mut self,
        run: &TransientRun,
        part: &str,
        port: &str,
        bytes: &[u8],
    ) -> Result<(), SimError> {
        let fail = |reason: String| SimError::LiveInput {
            what: part.to_string(),
            reason,
        };
        self.check_live(run).map_err(fail)?;
        self.circuit
            .subsystems_mut()
            .iter_mut()
            .find(|s| s.name().eq_ignore_ascii_case(part))
            .ok_or_else(|| fail("there is no part of that name that runs a program".into()))?
            .send_bytes(port, bytes, run.t)
            .map_err(fail)
    }

    /// Does `input` from the network outside to the subsystem named `part` (in any case),
    /// at `at`: the run's time, or later (see
    /// [`Subsystem::send_network`](crate::Subsystem::send_network)). What is already
    /// simulated does not change: at the run's time, the part takes it from its next tick.
    pub fn send_network(
        &mut self,
        run: &TransientRun,
        part: &str,
        input: NetworkInput,
        at: f64,
    ) -> Result<(), SimError> {
        let fail = |reason: String| SimError::LiveInput {
            what: part.to_string(),
            reason,
        };
        self.check_live(run).map_err(fail)?;
        if !(at.is_finite() && at >= run.t) {
            return Err(fail(format!(
                "the run is at {} s, and what the network does at {at} s would be in its past",
                run.t
            )));
        }
        self.circuit
            .subsystems_mut()
            .iter_mut()
            .find(|s| s.name().eq_ignore_ascii_case(part))
            .ok_or_else(|| fail("there is no part of that name that runs a program".into()))?
            .send_network(input, at)
            .map_err(fail)
    }

    /// Sets the function generator of the independent source `source` (named in any
    /// case) to `settings` at the run's time, as turning a real generator's knob would
    /// (see [`Function::retune`](crate::waveform::Function::retune)): what is already
    /// simulated does not change, the cycle goes on from where it was, the change is
    /// logged as an event ("`V1` = `sine 2 kHz 2 Vpp offset 0 V`"), and the next step
    /// is short and starts again with Backward Euler, as after any corner. The run's
    /// largest step is taken again from the devices' limits (see
    /// [`Device::max_step`](crate::Device::max_step)), so a new sine's period sets
    /// it. Settings equal to those in force change nothing.
    pub fn retune(
        &mut self,
        run: &mut TransientRun,
        source: &str,
        settings: &FunctionSettings,
    ) -> Result<(), SimError> {
        let fail = |reason: String| SimError::LiveInput {
            what: source.to_string(),
            reason,
        };
        self.check_live(run).map_err(fail)?;
        self.stop_playing(run)?;
        let device = self
            .circuit
            .devices_mut()
            .iter_mut()
            .find(|d| d.name().eq_ignore_ascii_case(source))
            .ok_or_else(|| fail("there is no device of that name".into()))?;
        let name = device.name().to_string();
        let independent = device
            .as_source_mut()
            .ok_or_else(|| fail("it is not an independent source".into()))?;
        if !independent.retune(run.t, settings).map_err(fail)? {
            return Ok(());
        }
        let t = run.t;
        self.wake_parts();
        self.forget_waves();
        run.trails.forget();
        run.trails.meet_corner();
        self.log_event(
            Event {
                time: t,
                sweep: None,
                what: format!("{name} = {settings}"),
            },
            false,
        );
        self.stats.events += 1;
        if let Some(fresh) = self.fresh_events.as_mut() {
            run.events.append(fresh);
        }
        run.tmax = self.largest_step(&run.spec);
        // The source may have jumped: the next step is short, as after a corner.
        let gap = self.next_breakpoint(t, &run.spec, run.hmin) - t;
        run.h = run.h.min(AFTER_BREAKPOINT * run.steps[0].min(gap));
        run.order = 1;
        run.damping = false;
        run.jumped = true;
        Ok(())
    }

    /// The largest step of a transient `spec`: its own (`tmax`, or SPICE's default),
    /// or a device's limit if one is smaller (see [`Device::max_step`](crate::Device::max_step)).
    fn largest_step(&self, spec: &Transient) -> f64 {
        self.circuit
            .devices()
            .iter()
            .filter_map(|d| d.max_step())
            .fold(spec.max_step(), f64::min)
    }

    /// Whether `run` can still be changed: not finished, and the simulator's analysis.
    fn check_live(&self, run: &TransientRun) -> Result<(), String> {
        if run.finished {
            Err("the run is finished".into())
        } else if run.analysis != self.analysis {
            Err("the simulator ran another analysis since this run began".into())
        } else {
            Ok(())
        }
    }

    /// The operating point a transient starts from, at `point`, into `x`: the states and
    /// subsystems start again, and the rules and subsystems settle on the solution.
    /// With `stream`, the events logged are also kept for the run.
    fn initial_operating_point(
        &mut self,
        x: &mut [f64],
        point: &Point<'_>,
        stream: bool,
    ) -> Result<(), SimError> {
        self.start_analysis()?;
        if stream {
            self.fresh_events = Some(Vec::new());
        }
        self.solve_dc(x, point, "transient initial operating point")?;
        self.settle(x, point, "transient initial operating point")
    }

    /// The start of a transient: the initial point, and the loop's state before its
    /// first step. With `stream`, the events logged are also kept for the run.
    fn start_transient(
        &mut self,
        spec: &Transient,
        stream: bool,
    ) -> Result<TransientRun, SimError> {
        spec.validate()?;
        if !spec.uic {
            // The initial operating point is a DC solution.
            self.require_dc_path()?;
        }
        let forced = self.forced_rows(&spec.initial_voltages)?;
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

        let mut points = self.empty_tape();
        let mut x = vec![0.0; self.system.size];

        // The initial point: the operating point, unless `uic` skips it or the circuit
        // has none (an oscillator), when the run starts from power-on as `uic` does.
        let mut power_on = spec.uic;
        if !spec.uic {
            let operating_point = Point {
                mode: Mode::TransientOp { uic: false },
                forced: &forced,
                ..Point::DC
            };
            match self.initial_operating_point(&mut x, &operating_point, stream) {
                Ok(()) => {
                    if spec.tstart <= 0.0 {
                        self.record_time(&x, 0.0, &operating_point, &mut points);
                    }
                }
                Err(error) => {
                    let cause = error.no_operating_point().ok_or(error)?;
                    self.warn(format!(
                        "the circuit has no operating point ({cause}), so the transient starts from power-on: every node at 0 V and every inductor at 0 A, except the `.ic` and `ic=` values given, and the states and digital parts at their start"
                    ));
                    power_on = true;
                }
            }
        }
        let initial = Point {
            mode: Mode::TransientOp { uic: power_on },
            forced: &forced,
            ..Point::DC
        };
        if power_on {
            // Whatever a failed operating point left is forgotten.
            self.reset_analysis();
            if stream {
                self.fresh_events = Some(Vec::new());
            }
            x.fill(0.0);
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
        }
        self.accept(&x, &initial);
        if power_on && spec.tstart <= 0.0 {
            // Not a solved point: the initial-condition vector, with capacitors at rest.
            let start = Point {
                mode: Mode::Transient,
                ..initial
            };
            self.record_time(&x, 0.0, &start, &mut points);
        }

        // Taken once the initial point has restored every source's waveform (an earlier
        // run may have retuned a generator), so a device's limit is the built one.
        let tmax = self.largest_step(spec);
        // Below this, steps are no longer meaningful (SPICE uses 1e-11·tmax); the
        // second term keeps `t + h` distinguishable from `t` in double precision.
        let hmin = (1e-11 * tmax).max(1e-14 * spec.tstop);
        let t = 0.0;
        if let Some(parts) = &mut self.parts {
            parts.set_aside();
            parts.prepare_waves(&self.circuit, self.named_nodes, self.keep.as_deref());
        }
        let trails = match &mut self.parts {
            Some(parts) if may_play(spec, &self.options) => {
                parts.trails(&self.circuit, &self.options)
            }
            _ => Trails::default(),
        };
        let first_gap = self.next_breakpoint(t, spec, hmin) - t;
        let h = if spec.fixed_step {
            tmax
        } else {
            initial_step(spec, tmax, first_gap)
        };
        let next = x.clone();
        let events = self
            .fresh_events
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        Ok(TransientRun {
            spec: spec.clone(),
            analysis: self.analysis,
            tmax,
            hmin,
            method,
            event_tolerance,
            tolerances,
            finest,
            t,
            x,
            next,
            steps: [tmax; 3],
            order: 1,
            ringing: Ringing::default(),
            damping: false,
            h,
            first_step: true,
            event_target: None,
            retakes: 0,
            watched: Vec::new(),
            after_change: None,
            // A source may jump at 0, and from power-on everything does.
            jumped: true,
            trails,
            points,
            events,
            network: Vec::new(),
            screens: Vec::new(),
            finished: false,
        })
    }

    /// The analysis's loop: steps while the run's time is before `until` (and before
    /// `tstop`, unless the run is open-ended) and `go_on` says so, recording each accepted
    /// point in the run.
    fn step_transient(
        &mut self,
        run: &mut TransientRun,
        until: f64,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<(), SimError> {
        let playable = self.parts.is_some() && may_play(&run.spec, &self.options);
        let (method, event_tolerance, finest) = (run.method, run.event_tolerance, run.finest);
        while run.t < until && (run.spec.open_ended || run.t < run.spec.tstop) && go_on() {
            let spec = &run.spec;
            let tmax = run.tmax;
            // An open-ended run can go on far past `tstop`, where `hmin` (a fraction of
            // `tstop`) would no longer keep `t + h` apart from `t`.
            let hmin = if spec.open_ended {
                run.hmin.max(1e-14 * run.t)
            } else {
                run.hmin
            };
            if self.is_playing() {
                self.play(run, hmin)?;
                run.trails.meet_corner();
                continue;
            }
            let t = run.t;
            if run.trails.at_corner() {
                let (now, steady) = self.causes(run.trails.causes(), &run.x, t);
                run.trails.turn(t, &run.x, now, steady);
            }
            let mut wanted = run.h.min(tmax);
            if run.event_target.is_some() {
                // It has to end somewhere.
                run.trails.leave();
            } else if let Some((step, order)) = run.trails.next(t) {
                wanted = step;
                run.order = order;
                run.damping = false;
            } else if run.after_change.is_none() {
                // (The short step after a jump stays as it is.)
                wanted = run.trails.step(t, wanted, run.jumped).min(tmax);
            }
            // The step ends at `t + wanted` at the latest (or on a corner within `hmin`
            // after it): a subsystem that computes its changes ahead computes them up to
            // there, so that its next change before it is a breakpoint.
            for subsystem in self.circuit.subsystems_mut() {
                subsystem.look_ahead(t + wanted + hmin)?;
            }
            let breakpoint = self.next_breakpoint(t, spec, hmin);
            // A crossing being located is a corner the steps must end on, like a
            // breakpoint, until it is reached.
            let target = run.event_target.filter(|&e| e < breakpoint - hmin);
            // A subsystem may want a point before that, where nothing changes.
            let end = target.unwrap_or(breakpoint);
            let look = self.next_look(t, hmin).filter(|&at| at < end - hmin);
            let corner = look.unwrap_or(end);
            let mut step = wanted;
            let mut at_corner = false;
            if t + step >= corner - hmin {
                step = corner - t;
                at_corner = true;
            } else if corner - (t + step) < 0.5 * step {
                // Split the rest evenly instead of leaving a sliver before the corner.
                step = 0.5 * (corner - t);
            }
            let at_look = at_corner && look.is_some();
            let at_breakpoint = at_corner && !at_look && target.is_none();
            let new_t = if at_corner { corner } else { t + step };

            let integration = Integration::new(
                method,
                run.order,
                [step, run.steps[0], run.steps[1]],
                &self.options,
            );
            let point = Point {
                mode: Mode::Transient,
                time: new_t,
                integration: Some(&integration),
                ..Point::DC
            };
            // A source with no rise time has jumped at its corner (PWL) or jumps just
            // after it (PULSE).
            let jumped = run.jumped || at_breakpoint;
            let hint = run.trails.hint(&run.x, t, new_t, integration.order());
            if !self.solve_time_point(&mut run.next, &run.x, &point, jumped, hint)? {
                self.stats.rejected_steps += 1;
                run.trails.leave();
                run.h = step / NEWTON_CUT;
                run.order = 1;
                run.damping = false;
                if run.h < hmin {
                    return Err(SimError::TimestepTooSmall {
                        time: t,
                        step: run.h,
                    });
                }
                continue;
            }

            let lte = if spec.fixed_step {
                f64::INFINITY
            } else {
                self.truncation_step(&run.next, &point)
            };
            // A damped step may not cost a shorter one: where the rest of the circuit
            // moves, it is taken again with the trapezoidal rule.
            if std::mem::take(&mut run.damping) {
                if lte < step {
                    self.stats.rejected_steps += 1;
                    run.ringing.wait_longer();
                    // The step wanted (`run.h`) stays, so this one is as long as before.
                    run.order = method.max_order();
                    continue;
                }
                run.ringing.waited = 0;
            }
            if !run.first_step && lte < REJECT_BELOW * step {
                self.stats.rejected_steps += 1;
                run.trails.leave();
                run.h = lte;
                if run.h < hmin {
                    return Err(SimError::TimestepTooSmall {
                        time: t,
                        step: run.h,
                    });
                }
                continue;
            }

            // A rule whose trigger became true during the step fires at the crossing,
            // and a watched voltage that crossed a threshold is read there: if that is
            // further before the end of the step than its tolerance, the step is retaken
            // to end just after it.
            let crossing = self.first_crossing(&run.x, t, &run.next, new_t);
            self.watch_crossings(&run.x, t, &run.next, new_t, &mut run.watched);
            let retake = run
                .watched
                .iter()
                .map(|c| (c.time, run.tolerances[c.subsystem]))
                .chain(crossing.as_ref().map(|(time, _)| (*time, event_tolerance)))
                .filter(|&(time, tolerance)| time < new_t - tolerance)
                .map(|(time, tolerance)| time + 0.5 * tolerance)
                .fold(f64::INFINITY, f64::min);
            if retake.is_finite() && run.retakes < MAX_EVENT_RETAKES {
                run.retakes += 1;
                self.stats.rejected_steps += 1;
                run.trails.leave();
                run.event_target = Some(retake);
                run.h = retake - t;
                continue;
            }

            // Accept the point.
            std::mem::swap(&mut run.x, &mut run.next);
            if !self.accept_by_parts(&run.x, &run.next, &point) {
                self.accept(&run.x, &point);
            }
            self.stats.accepted_steps += 1;
            run.t = new_t;
            let t = new_t;
            if !spec.open_ended {
                self.report(t / spec.tstop);
            }
            run.steps = [step, run.steps[0], run.steps[1]];
            run.first_step = false;
            if t >= spec.tstart {
                self.record_time(&run.x, t, &point, &mut run.points);
            }
            if run.trails.any() {
                self.note_trail(&mut run.trails, t, &run.x, integration.order());
            }
            self.rest_parts(&mut run.x, &run.next, t)?;
            // The point is recorded with the states it was solved with; the new states
            // apply from the next step on.
            let fired = match crossing {
                Some((_, rules)) => {
                    self.fire(rules, &run.x, t)?;
                    true
                }
                None => false,
            };
            // The subsystems sample their supplies here, read their watches' new values
            // from the crossings on, then make every change due by now.
            let solution = Solution::new(&run.x);
            for subsystem in self.circuit.subsystems_mut() {
                sample(subsystem.as_mut(), solution, &mut self.sampled);
            }
            let read = !run.watched.is_empty();
            for crossing in run.watched.drain(..) {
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
                run.event_target = None;
                run.retakes = 0;
            }

            // After an event the circuit has changed, as after a source's corner.
            let corner = at_breakpoint || fired || driven != Driven::Nothing;
            if corner {
                run.trails.meet_corner();
            }
            // This point was the short step after a jump: the steps go on as they would
            // have from the change.
            let resumed = run.after_change.take();
            if spec.fixed_step {
                run.h = tmax;
                run.order = if corner { 1 } else { method.max_order() };
            } else if let Some(due) = resumed {
                let gap = self.next_breakpoint(t, spec, hmin) - t;
                run.h = due.min(gap);
                run.order = 1;
            } else if corner {
                let gap = self.next_breakpoint(t, spec, hmin) - t;
                run.h = (MAX_GROWTH * step)
                    .min(lte)
                    .min(AFTER_BREAKPOINT * wanted.min(gap));
                run.order = 1;
            } else {
                // A step cut short by a look says nothing of how long the next may be.
                let grown = MAX_GROWTH * step;
                let due = if at_look { grown.max(wanted) } else { grown };
                run.h = due.min(lte);
                // One damped step takes the ringing out (see `Ringing`).
                let rings = method == IntegrationMethod::Trapezoidal
                    && run.ringing.after(&run.next, &run.x, integration.order());
                run.damping = rings;
                run.order = if rings { 1 } else { method.max_order() };
            }
            // (The step after a jump's short one is the first long enough for a node with
            // some capacitance to follow it.)
            run.jumped = at_breakpoint || fired || driven == Driven::Jumped || resumed.is_some();
            if driven == Driven::Jumped && !spec.fixed_step {
                // A node that follows the driver at once has jumped at the end of a
                // short step, where a watch reading it then crosses (see
                // `AFTER_DRIVEN`), instead of somewhere in a longer step, which a
                // crossing's search would retake many times to find.
                run.after_change = Some(resumed.unwrap_or(run.h));
                run.h = run.h.min(AFTER_DRIVEN * finest);
            }
            if playable && (corner || self.is_at_rest()) {
                self.start_playing(run);
            }
        }
        if !run.spec.open_ended && run.t >= run.spec.tstop {
            run.finished = true;
        }
        Ok(())
    }

    /// All that `causes` stand for at `t`, where the circuit is at `x`, as numbers to compare,
    /// and whether nothing of it changes before the next edge.
    fn causes(&mut self, causes: &Causes, x: &[f64], t: f64) -> (Vec<u64>, bool) {
        let mut now = Vec::with_capacity(5 * causes.outputs.len() + 8);
        let devices = self.circuit.devices_mut();
        let mut steady = true;
        for &(device, output) in &causes.outputs {
            let Some(driver) = devices[device].as_driver_mut() else {
                continue;
            };
            // (What it does next begins with an edge.)
            steady &= driver.output_steady_until(output, t) > t;
            let numbers = driver.segment(output, t).map_or([f64::NAN; 5], |s| {
                [s.from, s.to, s.duration, s.tau, s.conductance]
            });
            now.extend(numbers.map(f64::to_bits));
        }
        now.extend(causes.fixed.iter().map(|&row| x[row].to_bits()));
        now.extend(causes.states.iter().map(|&s| self.states[s].to_bits()));
        let mut timed = causes.timed.iter();
        steady &= timed.all(|&device| devices[device].steady_until(t) == f64::INFINITY);
        (now, steady)
    }

    /// Notes the accepted point `x` at `t`, solved with order `order`, in the trail being made.
    fn note_trail(&self, trails: &mut Trails, t: f64, x: &[f64], order: usize) {
        match self.parts.as_ref().and_then(|parts| parts.followed(order)) {
            Some((drawn, reached)) => trails.note(t, x, &drawn, reached),
            None => trails.spoil(),
        }
    }

    /// A source follows another waveform from now on: those stored hold no more.
    fn forget_waves(&mut self) {
        if let Some(parts) = &mut self.parts {
            parts.forget_waves();
        }
    }

    /// Whether the run is played from the parts' waveforms now (see
    /// [`super::parts::waves`]).
    fn is_playing(&self) -> bool {
        self.parts.as_ref().is_some_and(|parts| parts.is_playing())
    }

    /// Whether every part of the circuit is at rest.
    fn is_at_rest(&self) -> bool {
        self.parts.as_ref().is_some_and(|parts| parts.is_at_rest())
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
    ///
    /// A circuit of several independent parts is solved part by part (see [`super::parts`]);
    /// only if one of them fails is it solved as a whole.
    ///
    /// A point gets few iterations because a shorter step is a smaller change, which
    /// needs fewer. Not after a jump (`jumped`): a node with no capacitance follows it at
    /// once, however short the step, and an LED's junction voltage may rise by only a few
    /// thermal voltages per iteration. Such a point gets as many as a DC solution.
    ///
    /// The iterations of a part start at `hint` instead, if it has something for it, as
    /// long as they converge from there.
    fn solve_time_point(
        &mut self,
        x: &mut [f64],
        start: &[f64],
        point: &Point<'_>,
        jumped: bool,
        hint: Option<Hint<'_>>,
    ) -> Result<bool, SimError> {
        let mut iterations = self.options.tran_max_iterations;
        if jumped {
            iterations = iterations.max(self.options.dc_max_iterations);
        }
        if self.solve_by_parts(x, start, point, iterations, hint)? {
            return Ok(true);
        }
        let first = self.badly_scaled;
        for refined in [first, true] {
            x.copy_from_slice(start);
            let fallbacks = self.solver.fallbacks();
            match self.newton_with(
                x,
                point,
                iterations,
                Iteration::FromSolution,
                "transient",
                refined,
            ) {
                Ok(_) => {
                    self.check_fallback(fallbacks, x, point, "transient")?;
                    return Ok(true);
                }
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
    pub(super) fn fire(
        &mut self,
        mut fired: Vec<usize>,
        x: &[f64],
        time: f64,
    ) -> Result<(), SimError> {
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

    /// The first time more than `hmin` after `t` where a subsystem wants a time point
    /// although nothing changes there.
    fn next_look(&mut self, t: f64, hmin: f64) -> Option<f64> {
        self.circuit
            .subsystems_mut()
            .iter_mut()
            .filter_map(|subsystem| subsystem.next_look())
            .filter(|&at| at > t + hmin)
            .min_by(f64::total_cmp)
    }

    /// The first breakpoint more than `hmin` after `t`: a device corner, the next change
    /// a subsystem scheduled or a corner of its signals, `tstart` or `tstop` (not in an
    /// open-ended run; infinite when there is none).
    fn next_breakpoint(&mut self, t: f64, spec: &Transient, hmin: f64) -> f64 {
        let mut next = if spec.open_ended {
            f64::INFINITY
        } else {
            spec.tstop
        };
        if spec.tstart > t + hmin {
            next = next.min(spec.tstart);
        }
        for &index in &self.timed {
            let device = &self.circuit.devices()[index];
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
        let changing = self
            .parts
            .as_ref()
            .and_then(|parts| parts.changing_watches(x0, x1));
        let step = ((x0, t0), (x1, t1));
        let Some(changing) = changing else {
            self.every_crossing(step, out);
            return;
        };
        out.extend(changing.filter_map(|(k, w)| self.crossing(k, w, step)));
        if out.len() > 1 {
            out.sort_unstable_by_key(|c| (c.subsystem, c.watch));
            out.dedup_by_key(|c| (c.subsystem, c.watch));
        }
        #[cfg(debug_assertions)]
        {
            let mut all = Vec::new();
            self.every_crossing(step, &mut all);
            let which = |c: &WatchCrossing| (c.subsystem, c.watch);
            assert!(
                all.iter().map(which).eq(out.iter().map(which)),
                "a watch left out at {t1} s read something new"
            );
        }
    }

    /// The crossings of every watch in `step`, in order.
    fn every_crossing(&self, step: Step<'_>, out: &mut Vec<WatchCrossing>) {
        for (k, values) in self.watch_values.iter().enumerate() {
            out.extend((0..values.len()).filter_map(|w| self.crossing(k, w, step)));
        }
    }

    /// Whether, and when, watch `watch` of subsystem `subsystem` crossed a threshold in
    /// `step`.
    fn crossing(&self, subsystem: usize, watch: usize, step: Step<'_>) -> Option<WatchCrossing> {
        let ((x0, t0), (x1, t1)) = step;
        let (before, after) = (Solution::new(x0), Solution::new(x1));
        let w = &self.circuit.subsystems()[subsystem].watches()[watch];
        let value = self.watch_values[subsystem][watch];
        if w.reads(after, value) == value {
            return None;
        }
        let (d0, d1) = (w.distance(before, value), w.distance(after, value));
        let fraction = if d1 > d0 {
            (-d0 / (d1 - d0)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        Some(WatchCrossing {
            subsystem,
            watch,
            value: !value,
            time: t0 + fraction * (t1 - t0),
        })
    }

    /// Makes every subsystem's changes due by `time` and gives its drivers their new
    /// waveforms. Returns what that did to the drivers; a signal a subsystem reports
    /// that jumped counts as a driver that did.
    fn advance_subsystems(&mut self, time: f64) -> Result<Driven, SimError> {
        let mut driven = Driven::Nothing;
        for k in 0..self.watch_values.len() {
            driven = driven.max(self.advance_subsystem(k, time)?);
        }
        Ok(driven)
    }

    /// The same for subsystem `k` alone.
    pub(super) fn advance_subsystem(&mut self, k: usize, time: f64) -> Result<Driven, SimError> {
        let mut driven = Driven::Nothing;
        let mut given = Vec::new();
        let mut events = Vec::new();
        let mut network = Vec::new();
        let mut screens = Vec::new();
        let subsystem = &mut self.circuit.subsystems_mut()[k];
        let jumped = subsystem.advance(time)?;
        subsystem.take_warnings(&mut given);
        subsystem.take_events(&mut events);
        subsystem.take_network(&mut network);
        // What it sent by radio reaches the circuit's other radios.
        let sent: Vec<(f64, NetworkInput)> = network
            .iter()
            .filter_map(|(at, what)| match what {
                NetworkOutput::Air(air) => Some((*at, NetworkInput::Air(air.clone()))),
                _ => None,
            })
            .collect();
        if self.fresh_events.is_some() && !network.is_empty() {
            let part = subsystem.name();
            let named = |(time, what)| NetworkEvent {
                time,
                part: part.to_string(),
                what,
            };
            self.fresh_network.extend(network.drain(..).map(named));
        }
        subsystem.take_screens(&mut screens);
        if self.fresh_events.is_some() && !screens.is_empty() {
            let part = subsystem.name();
            let named = |(time, screen)| ScreenEvent {
                time,
                part: part.to_string(),
                screen,
            };
            self.fresh_screens.extend(screens.drain(..).map(named));
        }
        for (at, input) in sent {
            // On its way for ON_THE_AIR; never before what is already simulated.
            let at = (at + ON_THE_AIR).max(time);
            for (j, other) in self.circuit.subsystems_mut().iter_mut().enumerate() {
                if j != k && other.takes_network().is_ok() {
                    let _ = other.send_network(input.clone(), at);
                }
            }
        }
        if jumped {
            driven = Driven::Jumped;
        }
        driven = driven.max(self.apply_changes(k));
        for warning in given {
            self.warn(warning);
        }
        for (time, what) in events {
            let event = Event {
                time,
                sweep: None,
                what,
            };
            self.log_event(event, true);
        }
        Ok(driven)
    }

    fn truncation_step(&mut self, x: &[f64], point: &Point<'_>) -> f64 {
        if let Some(step) = self.truncation_by_parts(x, point) {
            return step;
        }
        let ctx = load_context(&self.options, &self.states, x, point, Iteration::Next);
        self.circuit
            .devices_mut()
            .iter_mut()
            .map(|d| d.truncation_step(&ctx))
            .fold(f64::INFINITY, f64::min)
    }

    pub(super) fn accept(&mut self, x: &[f64], point: &Point<'_>) {
        let ctx = load_context(&self.options, &self.states, x, point, Iteration::Next);
        for device in self.circuit.devices_mut() {
            device.accept(&ctx);
        }
    }

    /// A transient's signals, with no points.
    fn empty_tape(&self) -> Tape {
        let time = Signal::new("time", SignalKind::Time);
        let empty = self.empty_dataset(AnalysisKind::Transient, Some(time));
        Tape::new(Recording::from_dataset(&empty).expect("real signals and an axis"))
    }

    fn record_time(&self, x: &[f64], t: f64, point: &Point<'_>, points: &mut Tape) {
        points.journal.going = false;
        let points = &mut points.solved;
        points.axis.values.push(t);
        let values = self.other_values(x, point);
        let all = x[..self.named_nodes].iter().chain(&values);
        for (track, &value) in points.tracks.iter_mut().zip(self.recorded_values(all)) {
            track.push(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Ringing;

    /// Whether a value at `points`, all reached with order 2, is seen to ring, and at
    /// which point first.
    fn rings_at(points: &[f64]) -> Option<usize> {
        let mut ringing = Ringing::default();
        (1..points.len()).find(|&k| ringing.after(&points[k - 1..k], &points[k..=k], 2))
    }

    #[test]
    fn a_value_that_takes_its_change_back_twice_rings() {
        assert_eq!(rings_at(&[5.0, 5.1, 5.0, 5.1, 5.0]), Some(3));
        // A little less each time, as the rule makes it.
        assert_eq!(rings_at(&[5.0, 5.1, 5.003, 5.098]), Some(3));
        // One that dies out by itself, one that turns once, one that goes on.
        assert_eq!(rings_at(&[0.0, 1.0, 0.2, 0.84, 0.33, 0.74]), None);
        assert_eq!(rings_at(&[0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), None);
        assert_eq!(rings_at(&[0.0, 1.0, 2.0, 3.0]), None);
        // Rounding.
        assert_eq!(rings_at(&[5.0, 5.0 + 1e-9, 5.0, 5.0 + 1e-9, 5.0]), None);
        // A sine at steps of 0.31 to 0.45 of its period turns at most points.
        for degrees in (112..=162).step_by(5) {
            let wave: Vec<f64> = (0..200)
                .map(|k| 5.0 + 1e-3 * f64::from(k * degrees).to_radians().sin())
                .collect();
            assert_eq!(rings_at(&wave), None, "{degrees}° a step");
        }
    }

    #[test]
    fn after_a_damped_step_of_no_use_it_waits_longer_each_time() {
        // It rings at every point; each damped step is of no use.
        let mut ringing = Ringing::default();
        let mut found = Vec::new();
        for k in 0..120 {
            let (a, b) = if k % 2 == 0 { (0.0, 1.0) } else { (1.0, 0.0) };
            if ringing.after(&[a], &[b], 2) {
                found.push(k);
                ringing.wait_longer();
            }
        }
        // Three points to find it, after waits of 1, 2, 4, 8, 16 and 16.
        assert_eq!(found, [2, 6, 11, 18, 29, 48, 67, 86, 105]);
    }

    #[test]
    fn a_step_of_order_1_starts_the_count_again() {
        let mut ringing = Ringing::default();
        assert!(!ringing.after(&[0.0], &[1.0], 2));
        assert!(!ringing.after(&[1.0], &[0.0], 2));
        assert!(!ringing.after(&[0.0], &[1.0], 1));
        assert!(!ringing.after(&[1.0], &[0.0], 2));
        assert!(!ringing.after(&[0.0], &[1.0], 2));
        // Any unknown counts.
        let mut ringing = Ringing::default();
        assert!(!ringing.after(&[3.0, 0.0], &[3.0, 1.0], 2));
        assert!(!ringing.after(&[3.0, 1.0], &[3.0, 0.0], 2));
        assert!(ringing.after(&[3.0, 0.0], &[3.0, 1.0], 2));
    }
}
