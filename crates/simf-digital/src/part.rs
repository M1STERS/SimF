//! The parts of a digital circuit: gates, Schmitt triggers, flip-flops, tri-state
//! buffers and truth tables.

use crate::{DigitalError, Gate, Logic, NetId};

/// The most inputs a gate or a truth table has.
pub const MAX_INPUTS: usize = 8;

/// A truth table of 1 to [`MAX_INPUTS`] inputs: the output for each row, where input
/// `k` is bit `k` of the row's number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TruthTable {
    inputs: usize,
    rows: [u64; 4],
}

impl TruthTable {
    /// The table of `inputs` inputs whose output in row `r` is `output(r)`.
    pub fn new(inputs: usize, output: impl Fn(usize) -> bool) -> Result<Self, String> {
        if !(1..=MAX_INPUTS).contains(&inputs) {
            return Err(format!(
                "a truth table has 1 to {MAX_INPUTS} inputs, got {inputs}"
            ));
        }
        let mut rows = [0; 4];
        for row in 0..1usize << inputs {
            if output(row) {
                rows[row / 64] |= 1 << (row % 64);
            }
        }
        Ok(Self { inputs, rows })
    }

    /// How many inputs it has.
    pub fn inputs(&self) -> usize {
        self.inputs
    }

    /// The output in row `row`.
    pub fn output(&self, row: usize) -> bool {
        self.rows[row / 64] >> (row % 64) & 1 == 1
    }
}

/// When a part's outputs change: the delays, and the ramps that follow them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    /// The propagation delay.
    pub td: f64,
    /// The delay of a change from Z: a tri-state output's enable time.
    pub ten: f64,
    /// The delay of a change to Z: a tri-state output's disable time.
    pub tdis: f64,
    /// The rise time.
    pub trise: f64,
    /// The fall time.
    pub tfall: f64,
}

/// What a part does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Function {
    /// A gate of 1 to [`MAX_INPUTS`] inputs.
    Gate(Gate),
    /// A buffer whose input has two thresholds: it reads high from the rising one up
    /// and low from the falling one down, and keeps its value in between.
    Schmitt,
    /// A D flip-flop. Inputs D, CLK, PRE and CLR: Q takes D on a rising edge of CLK;
    /// PRE (high) sets it and CLR (high) clears it at once. While both are high it
    /// holds, as LTspice's: whichever came first wins, and when one is released the
    /// other acts.
    DFlop,
    /// A set-reset flip-flop. Inputs S and R, both active high; R wins.
    SrFlop,
    /// A tri-state buffer. Inputs data and enable: Q follows the data while the enable is
    /// high, and floats (Z) while it is low. /Q is the complement, and floats with Q.
    Tristate,
    /// A truth table: Q is the table's output for the row its inputs make.
    Table(TruthTable),
}

impl Function {
    /// How many input slots the function has, and their names, for messages.
    fn slots(self) -> Option<(usize, &'static str)> {
        match self {
            Function::Gate(_) => None,
            Function::Schmitt => Some((1, "its input")),
            Function::DFlop => Some((4, "D, CLK, PRE, CLR")),
            Function::SrFlop => Some((2, "S, R")),
            Function::Tristate => Some((2, "data, enable")),
            Function::Table(table) => Some((table.inputs(), "the truth table's inputs")),
        }
    }
}

/// The input slots of a D flip-flop.
pub(crate) const D: usize = 0;
pub(crate) const CLK: usize = 1;
pub(crate) const PRE: usize = 2;
pub(crate) const CLR: usize = 3;
/// The input slots of an SR flip-flop.
pub(crate) const S: usize = 0;
pub(crate) const R: usize = 1;
/// The input slots of a tri-state buffer.
pub(crate) const DATA: usize = 0;
pub(crate) const ENABLE: usize = 1;

/// A part: its function, the nets of its pins, and the electrical description of its
/// outputs and inputs. Voltages are relative to the part's common terminal.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Its name, for messages.
    pub name: String,
    /// What it does.
    pub function: Function,
    /// The net of each input slot, in the function's order; `None` for an unused one.
    pub inputs: Vec<Option<NetId>>,
    /// The net of the output Q, if it is used.
    pub q: Option<NetId>,
    /// The net of the complementary output /Q, if it is used.
    pub q_bar: Option<NetId>,
    /// The output's low level (volts).
    pub vlow: f64,
    /// The output's high level (volts).
    pub vhigh: f64,
    /// The propagation delay (seconds): an output changes this long after the input that
    /// made it change, and only if that input held its value meanwhile (inertial delay).
    pub td: f64,
    /// The delay of a change from Z, a tri-state output's enable time; `td` if not given.
    pub ten: Option<f64>,
    /// The delay of a change to Z, a tri-state output's disable time; the enable time if
    /// not given.
    pub tdis: Option<f64>,
    /// How long the output takes to rise from `vlow` to `vhigh` (0 for a step).
    pub trise: f64,
    /// How long it takes to fall from `vhigh` to `vlow`.
    pub tfall: f64,
    /// Instead of ramps: the time constant (seconds) of an exponential approach to the
    /// new level, 63 % of the way after `tau`. Zero for ramps.
    pub tau: f64,
    /// The input thresholds (rising, falling); `None` for both at (vlow+vhigh)/2.
    pub thresholds: Option<(f64, f64)>,
    /// For a flip-flop: whether Q starts high.
    pub start_high: bool,
}

impl Part {
    /// A part with no pins connected, 0/1 V levels and no delay.
    pub fn new(name: impl Into<String>, function: Function) -> Self {
        Self {
            name: name.into(),
            function,
            inputs: Vec::new(),
            q: None,
            q_bar: None,
            vlow: 0.0,
            vhigh: 1.0,
            td: 0.0,
            ten: None,
            tdis: None,
            trise: 0.0,
            tfall: 0.0,
            tau: 0.0,
            thresholds: None,
            start_high: false,
        }
    }

    /// Connects the input slots, in order, to `nets`.
    pub fn inputs(mut self, nets: &[NetId]) -> Self {
        self.inputs = nets.iter().map(|&n| Some(n)).collect();
        self
    }

    /// Connects the input slots, in order; `None` leaves a slot unused.
    pub fn pins(mut self, nets: Vec<Option<NetId>>) -> Self {
        self.inputs = nets;
        self
    }

    /// Connects the output Q.
    pub fn q(mut self, net: NetId) -> Self {
        self.q = Some(net);
        self
    }

    /// Connects the complementary output /Q.
    pub fn q_bar(mut self, net: NetId) -> Self {
        self.q_bar = Some(net);
        self
    }

    /// The output levels.
    pub fn levels(mut self, vlow: f64, vhigh: f64) -> Self {
        self.vlow = vlow;
        self.vhigh = vhigh;
        self
    }

    /// The propagation delay.
    pub fn delay(mut self, td: f64) -> Self {
        self.td = td;
        self
    }

    /// The delay of a change from Z (a tri-state output's enable time), when it differs
    /// from the propagation delay. It is the disable time too, unless that is given.
    pub fn enable_delay(mut self, ten: f64) -> Self {
        self.ten = Some(ten);
        self
    }

    /// The delay of a change to Z (a tri-state output's disable time), when it differs
    /// from the enable time.
    pub fn disable_delay(mut self, tdis: f64) -> Self {
        self.tdis = Some(tdis);
        self
    }

    /// The delays and ramps.
    pub fn timing(&self) -> Timing {
        let ten = self.ten.unwrap_or(self.td);
        Timing {
            td: self.td,
            ten,
            tdis: self.tdis.unwrap_or(ten),
            trise: self.trise,
            tfall: self.tfall,
        }
    }

    /// Sets the delays and ramps.
    pub(crate) fn set_timing(&mut self, timing: Timing) {
        self.td = timing.td;
        self.ten = Some(timing.ten);
        self.tdis = Some(timing.tdis);
        self.trise = timing.trise;
        self.tfall = timing.tfall;
    }

    /// The rise and fall times of the output.
    pub fn ramps(mut self, trise: f64, tfall: f64) -> Self {
        self.trise = trise;
        self.tfall = tfall;
        self
    }

    /// An exponential approach to each new level with time constant `tau`, instead of
    /// ramps.
    pub fn tau(mut self, tau: f64) -> Self {
        self.tau = tau;
        self
    }

    /// The input thresholds: the input reads high once its level reaches `rising`, and
    /// low once it falls to `falling`. Equal for a plain input, where a level exactly at
    /// the threshold reads high.
    pub fn thresholds(mut self, rising: f64, falling: f64) -> Self {
        self.thresholds = Some((rising, falling));
        self
    }

    /// For a flip-flop: whether Q starts high.
    pub fn start_high(mut self, high: bool) -> Self {
        self.start_high = high;
        self
    }

    /// The input thresholds (rising, falling), with their default.
    pub(crate) fn threshold_levels(&self) -> (f64, f64) {
        self.thresholds.unwrap_or_else(|| {
            let mid = 0.5 * (self.vlow + self.vhigh);
            (mid, mid)
        })
    }

    /// The output level of `value`: unknown and floating values show halfway.
    pub(crate) fn level_of(&self, value: Logic) -> f64 {
        match value {
            Logic::Zero => self.vlow,
            Logic::One => self.vhigh,
            Logic::X | Logic::Z => 0.5 * (self.vlow + self.vhigh),
        }
    }

    /// How an input of this part reads `level`, having read `previous`: a value, or
    /// `None` when a Schmitt input between its thresholds keeps it.
    pub(crate) fn reads(&self, level: f64, previous: Logic) -> Logic {
        let (rising, falling) = self.threshold_levels();
        if rising == falling {
            return Logic::from(level >= rising);
        }
        if level >= rising {
            Logic::One
        } else if level <= falling {
            Logic::Zero
        } else {
            previous
        }
    }

    /// Checks the part, before it is added to an engine.
    pub(crate) fn check(&self) -> Result<(), DigitalError> {
        let invalid = |reason: String| DigitalError::InvalidPart {
            part: self.name.clone(),
            reason,
        };
        match self.function.slots() {
            None => {
                let used = self.inputs.iter().flatten().count();
                if !(1..=MAX_INPUTS).contains(&used) || self.inputs.len() > MAX_INPUTS {
                    return Err(invalid(format!(
                        "a gate needs 1 to {MAX_INPUTS} inputs, got {}",
                        used.max(self.inputs.len())
                    )));
                }
            }
            Some((count, names)) => {
                if self.inputs.len() != count {
                    return Err(invalid(format!(
                        "it has {count} inputs ({names}), got {}",
                        self.inputs.len()
                    )));
                }
                if self.function == Function::Schmitt && self.inputs[0].is_none() {
                    return Err(invalid("its input is not connected".into()));
                }
            }
        }
        if self.q.is_none() && self.q_bar.is_none() {
            return Err(invalid("it has no output connected".into()));
        }
        for (what, value) in [
            ("the delay", self.td),
            ("the enable delay", self.ten.unwrap_or(0.0)),
            ("the disable delay", self.tdis.unwrap_or(0.0)),
            ("the rise time", self.trise),
            ("the fall time", self.tfall),
            ("Tau", self.tau),
        ] {
            if !(value.is_finite() && value >= 0.0) {
                return Err(invalid(format!(
                    "{what} must be zero or positive, got {value}"
                )));
            }
        }
        if self.tau > 0.0 && (self.trise > 0.0 || self.tfall > 0.0) {
            return Err(invalid(
                "give rise and fall times or Tau, not both".to_string(),
            ));
        }
        if !(self.vhigh.is_finite() && self.vlow.is_finite() && self.vhigh > self.vlow) {
            return Err(invalid(format!(
                "Vhigh must be above Vlow, got {} and {}",
                self.vhigh, self.vlow
            )));
        }
        let (rising, falling) = self.threshold_levels();
        if !(rising.is_finite() && falling.is_finite()) {
            return Err(invalid("its thresholds must be finite".into()));
        }
        if falling > rising {
            return Err(invalid(format!(
                "the falling threshold ({falling}) must not be above the rising one ({rising})"
            )));
        }
        Ok(())
    }
}
