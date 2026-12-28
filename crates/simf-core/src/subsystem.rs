//! Parts of a circuit simulated by events instead of equations, such as digital logic.
//!
//! A [`Subsystem`] keeps its own state and its own queue of scheduled changes. It meets
//! the analog circuit in two ways:
//! - **Watches** ([`Watch`]): analog voltages it reads as logic values. The simulator
//!   locates in time where a watched voltage crosses a threshold, as it locates the
//!   trigger of a rule (see [`crate::events`]), and tells the subsystem.
//! - **Drivers** ([`DigitalDriver`](crate::elements::DigitalDriver)): devices of the
//!   circuit whose outputs' levels the subsystem sets, as waveforms of [`Segment`]s.
//!
//! The time of the subsystem's next change, and the corners of the signals it reports,
//! are breakpoints of a transient, so the steps end exactly there. It may also ask for a
//! time point where nothing changes ([`Subsystem::next_look`]). At a DC solution the
//! subsystem settles with what its watches read; if a driver changes, the circuit is
//! solved again, until nothing changes. The points of a DC sweep after the first are
//! reached from the one before ([`Settling`]), so a clock that the sweep raises is an
//! edge. A transient with `uic`, or of a circuit with no operating point (a start from
//! power-on), has none: it starts the subsystem from what its watches read at the
//! initial conditions.

use std::fmt;

use crate::{
    AcSolution, Complex64, NetworkInput, NetworkOutput, NodeId, Screen, SimError, Solution,
};

/// An analog voltage a subsystem reads as a logic value: `V(p) - V(n)` reads high from
/// `rising` up and low from `falling` down; in between it keeps what it read. A plain
/// input has both thresholds equal, and a voltage exactly at it reads high.
///
/// With a `supply`, the thresholds are fractions of `V(supply) - V(n)`, as for an input
/// of a CMOS part, and while that is at or below 0 V, an unpowered part, it reads low.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Watch {
    /// The node whose voltage is read.
    pub p: NodeId,
    /// The node it is read against, such as the common terminal of a gate.
    pub n: NodeId,
    /// The supply the thresholds are fractions of, if any.
    pub supply: Option<NodeId>,
    /// The voltage (or the fraction of the supply) from which it reads high.
    pub rising: f64,
    /// The voltage (or the fraction of the supply) from which it reads low; not above
    /// `rising`.
    pub falling: f64,
}

impl Watch {
    /// The voltage read at `x`, and the scale of the thresholds there: 1, or the
    /// supply's voltage.
    fn voltages(&self, x: Solution<'_>) -> (f64, f64) {
        let reference = x.voltage(self.n);
        let scale = self.supply.map_or(1.0, |s| x.voltage(s) - reference);
        (x.voltage(self.p) - reference, scale)
    }

    /// What it reads at the solution `x`, having read `previous`.
    pub fn reads(&self, x: Solution<'_>, previous: bool) -> bool {
        let (v, scale) = self.voltages(x);
        if self.supply.is_some() && scale <= 0.0 {
            return false;
        }
        // (With both thresholds equal, a voltage exactly there reads high whatever it read.)
        v >= self.rising * scale || previous && v > self.falling * scale
    }

    /// How far `x` is from making it read something other than `previous`: it rises
    /// through 0 where what it reads changes, so a crossing can be located by
    /// interpolating it.
    pub(crate) fn distance(&self, x: Solution<'_>, previous: bool) -> f64 {
        let (v, scale) = self.voltages(x);
        let supplied = self.supply.is_some();
        if previous {
            // It also reads low once the supply falls to 0 V.
            let d = self.falling * scale - v;
            if supplied { d.max(-scale) } else { d }
        } else {
            // It reads high only while the supply is above 0 V.
            let d = v - self.rising * scale;
            if supplied { d.min(scale) } else { d }
        }
    }
}

/// An output a subsystem sets: output `output` of the
/// [`DigitalDriver`](crate::elements::DigitalDriver) device named `device`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverOutput {
    /// The device's name.
    pub device: String,
    /// The output's index in the device.
    pub output: usize,
}

/// One change of a driver's level: from `from` at `start` to `to`, linearly over
/// `duration` (0 for a step) or, when `tau` is not zero, exponentially with time
/// constant `tau`. The level is behind the conductance `conductance`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    /// When it starts (seconds).
    pub start: f64,
    /// The level it starts from (volts).
    pub from: f64,
    /// The level it goes to.
    pub to: f64,
    /// How long a linear change takes.
    pub duration: f64,
    /// The time constant of an exponential change; 0 for a linear one.
    pub tau: f64,
    /// The conductance behind the level (siemens); 0 for an output that drives nothing.
    pub conductance: f64,
}

impl Segment {
    /// A constant `level` behind `conductance`, from time 0: an operating point.
    pub fn constant(level: f64, conductance: f64) -> Self {
        Self {
            start: 0.0,
            from: level,
            to: level,
            duration: 0.0,
            tau: 0.0,
            conductance,
        }
    }

    /// The level at `time`.
    pub fn level(&self, time: f64) -> f64 {
        let elapsed = (time - self.start).max(0.0);
        if self.tau > 0.0 {
            self.to + (self.from - self.to) * (-elapsed / self.tau).exp()
        } else if elapsed >= self.duration {
            self.to
        } else {
            self.from + (self.to - self.from) * elapsed / self.duration
        }
    }

    /// The end of a linear change, when it has one.
    pub fn end(&self) -> Option<f64> {
        (self.tau == 0.0 && self.duration > 0.0).then_some(self.start + self.duration)
    }
}

/// How a subsystem got to the DC solution it settles at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settling {
    /// An operating point, or the first point of a DC sweep: found from scratch, so no
    /// input has an edge.
    FromScratch,
    /// A later point of a DC sweep, reached from the last one as if the sweep moved
    /// slowly: an input that changed since the last settle has an edge, so a clock
    /// that rose clocks a flip-flop.
    FromLastPoint,
}

/// A part of the circuit simulated by events: see the [module documentation](self).
///
/// Its watches, drivers and signals are fixed when it is added to a
/// [`Circuit`](crate::Circuit). Every analysis starts by calling
/// [`reset`](Self::reset), then [`settle`](Self::settle) with every watch reading low;
/// a transient with `uic` calls [`start`](Self::start) instead.
pub trait Subsystem: fmt::Debug + Send + Sync {
    /// A name for messages, such as `digital parts`.
    fn name(&self) -> &str;

    /// The analog voltages it reads; watch `k` is the `k`-th.
    fn watches(&self) -> &[Watch];

    /// The outputs of [`DigitalDriver`](crate::elements::DigitalDriver) devices it sets;
    /// its output `k` is the `k`-th.
    fn drivers(&self) -> &[DriverOutput];

    /// The voltages it reports, named like `V(net)`: those of nodes that are not
    /// unknowns of the circuit's equations.
    fn signals(&self) -> &[String];

    /// Goes back to its state before any analysis.
    fn reset(&mut self);

    /// Settles at a DC solution where watch `k` reads `inputs[k]`, from its present
    /// state, reached as `settling` says. Returns the names of its parts whose outputs
    /// on drivers changed: the circuit is then solved again.
    fn settle(&mut self, inputs: &[bool], settling: Settling) -> Result<Vec<String>, SimError>;

    /// Starts a transient with `uic` (or a start from power-on) from the initial
    /// conditions, with no operating point: watch `k` reads `inputs[k]` at time 0, and
    /// every part reacts to what it reads as if everything had just been switched on.
    /// After it, as after
    /// [`settle`](Self::settle), every output's level is constant from time 0.
    fn start(&mut self, inputs: &[bool]) -> Result<(), SimError>;

    /// In a transient, watch `watch` reads `value` from `time` on.
    fn input_changed(&mut self, watch: usize, value: bool, time: f64);

    /// Whether a computer is connected to its port `port` and can send it bytes
    /// ([`send_bytes`](Self::send_bytes)); if not, why.
    fn takes_bytes(&self, port: &str) -> Result<(), String> {
        Err(format!(
            "it has no port {port} that a computer sends bytes to"
        ))
    }

    /// In a transient, a computer connected to its port `port`, no node of the circuit
    /// (a microcontroller's USB port, say), sends it `bytes` at `time`, the solver's.
    /// The error says why it cannot, in words that follow its name; it has then changed
    /// nothing. No such port by default.
    fn send_bytes(&mut self, port: &str, bytes: &[u8], time: f64) -> Result<(), String> {
        let _ = (bytes, time);
        self.takes_bytes(port)
    }

    /// Whether it has a radio that reaches a network outside the circuit
    /// ([`send_network`](Self::send_network)); if not, why.
    fn takes_network(&self) -> Result<(), String> {
        Err("it has no radio".into())
    }

    /// In a transient, the network outside does `input` to it at `time`, the solver's or
    /// later. The error says why it cannot, in words that follow its name; it has then
    /// changed nothing. No network by default.
    fn send_network(&mut self, input: NetworkInput, time: f64) -> Result<(), String> {
        let _ = (input, time);
        self.takes_network()
    }

    /// In a transient, before each step: the step will end at `until` at the latest. A
    /// subsystem that finds its changes by computing ahead, such as a processor running
    /// its program, computes up to there, so that [`next_event`](Self::next_event)
    /// reports a change before it, which the step then ends at. Nothing by default.
    ///
    /// What it computes ahead is not final: a crossing delivered later, at a time it has
    /// passed, may change it.
    fn look_ahead(&mut self, until: f64) -> Result<(), SimError> {
        let _ = until;
        Ok(())
    }

    /// The precision to which the crossings of its watches must be located, if finer
    /// than a transient's own (a billionth of `tstop`): a crossing is read at the first
    /// time point after it, at most this much later. None by default.
    fn time_resolution(&self) -> Option<f64> {
        None
    }

    /// The time of the next change it has scheduled, if any.
    fn next_event(&mut self) -> Option<f64>;

    /// A time where it wants a time point although nothing changes there, such as the
    /// instant a converter samples a voltage. A step then ends there, but the integration
    /// goes on across it, where a [`next_event`](Self::next_event) restarts it. If something does change at that
    /// time, the point is a change's. None by default.
    fn next_look(&mut self) -> Option<f64> {
        None
    }

    /// The first corner after `time` of the signals it reports, such as the end of a
    /// ramp, so that a time point can be put there.
    fn next_corner(&mut self, time: f64) -> Option<f64>;

    /// Processes every change scheduled up to `time`. Returns whether a signal it
    /// reports jumped, changing at once instead of along a ramp: the next step is then
    /// short, so that the jump is drawn as a vertical edge.
    fn advance(&mut self, time: f64) -> Result<bool, SimError>;

    /// Pushes the changes of its outputs since the last call, as (output, segment). A
    /// segment replaces those that start at the same time or later. After
    /// [`settle`](Self::settle), it pushes every output's level, constant from time 0.
    fn take_changes(&mut self, out: &mut Vec<(usize, Segment)>);

    /// Pushes the warnings it has given since the last call, for the simulation's
    /// messages: what it was asked to do and does not model, say. They are taken after
    /// each [`advance`](Self::advance). None by default.
    fn take_warnings(&mut self, out: &mut Vec<String>) {
        let _ = out;
    }

    /// Pushes the events it has to report since the last call, each (time, words), for
    /// the transient's results ([`Dataset::events`](crate::Dataset::events)): a byte a
    /// microcontroller sent, say. The words name the part. Taken after each
    /// [`advance`](Self::advance); an event may be dated before the time advanced to
    /// (the results list the events in time order), but it must be final: given once,
    /// and never taken back. None by default.
    fn take_events(&mut self, out: &mut Vec<(f64, String)>) {
        let _ = out;
    }

    /// Pushes what it did on the network outside the circuit since the last call, each
    /// with its time, final as an event is
    /// ([`take_events`](Self::take_events)). None by default.
    fn take_network(&mut self, out: &mut Vec<(f64, NetworkOutput)>) {
        let _ = out;
    }

    /// Pushes what its screen shows, each time it changed since the last call, with the time.
    /// No screen by default.
    fn take_screens(&mut self, out: &mut Vec<(f64, Screen)>) {
        let _ = out;
    }

    /// Pushes the value of each of its signals at `time`, where the circuit's solution
    /// is `x`.
    fn record(&self, time: f64, x: Solution<'_>, out: &mut Vec<f64>);

    /// Pushes the phasor of each of its signals, for the small-signal solution `x`.
    fn record_ac(&self, x: AcSolution<'_>, out: &mut Vec<Complex64>);

    /// The voltages it samples, each `V(p) - V(n)`, such as the supplies its parts' delays
    /// and output resistances depend on (see [`sample`](Self::sample)). None by default.
    fn supplies(&self) -> &[(NodeId, NodeId)] {
        &[]
    }

    /// Whether the voltage `supply` of its [`supplies`](Self::supplies) counts only at the
    /// moments it asks for with [`next_look`](Self::next_look), as at a microcontroller's
    /// analog input. One that it follows, such as a supply whose changes move its thresholds,
    /// is given at the time steps of the circuit while it moves. No by default.
    fn is_momentary(&self, supply: usize) -> bool {
        let _ = supply;
        false
    }

    /// The voltages of its [`supplies`](Self::supplies) now. They are given at every DC
    /// solution before the subsystem settles there, at the initial conditions of a
    /// transient with `uic`, and at every time point a transient accepts, before the
    /// crossings in its step are delivered, so that the changes it schedules then use
    /// them. Returns the names of its parts whose drivers changed with them: at a DC
    /// solution, the subsystem then settles and the circuit is solved again.
    fn sample(&mut self, values: &[f64]) -> Vec<String> {
        let _ = values;
        Vec::new()
    }
}
