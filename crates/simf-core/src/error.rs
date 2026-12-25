/// Everything that can go wrong while building or simulating a circuit.
///
/// Messages are written for the person who wrote the netlist: they name the device or
/// node involved and say what to change.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SimError {
    /// Two devices share a name (names are case-insensitive).
    #[error("device name `{0}` is used more than once")]
    DuplicateDevice(String),

    /// A device parameter is out of range.
    #[error("invalid value for `{device}`: {reason}")]
    InvalidParameter {
        /// The device with the bad parameter.
        device: String,
        /// What is wrong with it.
        reason: String,
    },

    /// Some nodes have no DC path to ground, so their voltage is undefined.
    #[error(
        "{} no DC path to ground: {}. Connect {} to the rest of the circuit, for example with a large resistor to ground",
        if nodes.len() == 1 { "node has" } else { "nodes have" },
        nodes.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", "),
        if nodes.len() == 1 { "it" } else { "them" }
    )]
    FloatingNodes {
        /// The floating nodes.
        nodes: Vec<String>,
    },

    /// Some nodes reach ground only through capacitors, so they have no DC solution. A
    /// transient with `uic` still works, because it needs no DC solution.
    #[error(
        "{} no DC path to ground: {} (only capacitors connect {}). Add a resistor to ground, use `uic` on `.tran`, or set `.options rshunt=<ohms>`",
        if nodes.len() == 1 { "node has" } else { "nodes have" },
        nodes.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", "),
        if nodes.len() == 1 { "it" } else { "them" }
    )]
    NoDcPath {
        /// The nodes without a DC path.
        nodes: Vec<String>,
    },

    /// An option is out of range.
    #[error("invalid option `{name}`: {reason}")]
    InvalidOption {
        /// The option.
        name: String,
        /// What is wrong with it.
        reason: String,
    },

    /// Voltage sources (or other voltage-defining elements) form a closed loop, so the
    /// current around the loop is undefined.
    #[error(
        "`{device}` closes a loop of voltage sources between nodes `{a}` and `{b}`; add a resistance in the loop or remove one source"
    )]
    VoltageLoop {
        /// The device that closes the loop.
        device: String,
        /// One end of the loop.
        a: String,
        /// The other end.
        b: String,
    },

    /// A current-controlled source names a control device that does not exist or has
    /// no branch current.
    #[error(
        "`{device}` is controlled by the current of `{control}`, but `{control}` is not a voltage source in this circuit"
    )]
    InvalidControl {
        /// The controlled source.
        device: String,
        /// The control device it names.
        control: String,
    },

    /// The circuit equations have no unique solution.
    #[error(
        "the circuit equations have no unique solution (singular matrix near `{unknown}`); look for floating parts of the circuit or ideal elements that contradict each other"
    )]
    Singular {
        /// The unknown where the problem was found.
        unknown: String,
    },

    /// An analysis failed, and a device reports why: a behavioral formula with no
    /// finite value, for example.
    #[error("`{device}`: {reason}")]
    DeviceFailure {
        /// The device.
        device: String,
        /// What went wrong, and the analysis that failed.
        reason: String,
    },

    /// Newton-Raphson did not converge.
    #[error("{analysis} did not converge after {iterations} iterations")]
    NoConvergence {
        /// The analysis that failed.
        analysis: String,
        /// How many iterations were tried.
        iterations: usize,
    },

    /// An analysis refers to a device that does not exist.
    #[error("no device named `{0}` in the circuit")]
    UnknownDevice(String),

    /// A DC sweep targets something that is not an independent source.
    #[error("`{0}` is not an independent voltage or current source, so it cannot be swept")]
    NotSweepable(String),

    /// The input of a `.tf` or `.noise` is not an independent source.
    #[error("`{0}` is not an independent voltage or current source, so it cannot be the input")]
    NotASource(String),

    /// An output `I(device)` names a device whose current is not an unknown of the
    /// circuit.
    #[error(
        "the output `I({0})` needs a device with a current of its own, such as a voltage source; put a 0 V source in series with `{0}` and use its current"
    )]
    NoBranchCurrent(String),

    /// The sweep range is invalid.
    #[error("invalid sweep: {0}")]
    InvalidSweep(String),

    /// The transient analysis parameters are invalid.
    #[error("invalid transient analysis: {0}")]
    InvalidTransient(String),
    /// An input could not be changed while a transient runs in pieces (see
    /// [`Simulator::set_state`](crate::Simulator::set_state),
    /// [`Simulator::append_waveform`](crate::Simulator::append_waveform),
    /// [`Simulator::send_bytes`](crate::Simulator::send_bytes) and
    /// [`Simulator::send_network`](crate::Simulator::send_network)).
    #[error("cannot change `{what}` during the run: {reason}")]
    LiveInput {
        /// The state, parameter or source.
        what: String,
        /// Why not.
        reason: String,
    },

    /// The run was asked to stop (see [`RunControl::stop`](crate::RunControl::stop)).
    #[error("the run was stopped")]
    Stopped,

    /// The time step needed to meet the accuracy target became too small.
    #[error(
        "time step too small at t = {time:e} s (step {step:e} s); the circuit may have a discontinuity the simulator cannot resolve"
    )]
    TimestepTooSmall {
        /// Simulation time where it happened, in seconds.
        time: f64,
        /// The rejected step, in seconds.
        step: f64,
    },

    /// An analysis refers to a node that does not exist.
    #[error("no node named `{0}` in the circuit")]
    UnknownNode(String),

    /// An internal solver failure that is not a singular matrix.
    #[error("linear solver failed: {0}")]
    Solver(String),

    /// A state variable or a rule is defined twice, or a rule refers to something that
    /// does not exist.
    #[error("invalid state or rule `{name}`: {reason}")]
    InvalidRule {
        /// The state variable or rule.
        name: String,
        /// What is wrong.
        reason: String,
    },

    /// Rules kept changing the state variables at one point: each round of them made
    /// another one fire. At an operating point (`time` is `None`) the circuit has none,
    /// and a transient starts from power-on instead (see
    /// [`SimError::no_operating_point`]).
    #[error(
        "the rules {} keep changing the state variables{}, so they never settle{}",
        rule_list(rules),
        at_time(*time),
        if time.is_none() { OSCILLATES } else { "" }
    )]
    EventCycle {
        /// The rules that fired in the last round.
        rules: Vec<String>,
        /// The time of the point, in seconds; `None` outside a transient.
        time: Option<f64>,
    },

    /// A part simulated by events (see [`crate::subsystem`]) cannot go on, such as
    /// digital gates in a loop with no delay. (A loop with no operating point is
    /// [`SimError::NoOperatingPoint`].)
    #[error("{0}")]
    Subsystem(String),

    /// Parts simulated by events kept changing at a DC solution: each time the circuit
    /// was solved again with their new outputs, they changed again. A transient starts
    /// from power-on instead (see [`SimError::no_operating_point`]).
    #[error(
        "the {subsystem} {} keep changing at the operating point: through the analog circuit between them they form a loop, as a ring of an odd number of inverters{OSCILLATES}",
        rule_list(parts)
    )]
    SubsystemCycle {
        /// What the parts are, such as `digital parts`.
        subsystem: String,
        /// The parts whose outputs changed in the last round.
        parts: Vec<String>,
    },

    /// A subsystem found no consistent state of its own at a DC solution, such as a
    /// ring of an odd number of digital inverters. A transient starts from power-on
    /// instead (see [`SimError::no_operating_point`]).
    #[error("{cause}{OSCILLATES}")]
    NoOperatingPoint {
        /// What has no consistent state, such as "the digital loop through A1, A2, A3
        /// has no consistent state".
        cause: String,
    },
}

/// The end of the message of an error that means the circuit has no operating point.
const OSCILLATES: &str =
    ": the circuit has no operating point; a transient starts it from power-on";

impl SimError {
    /// Why the circuit has no operating point, if that is what this error means: the
    /// rules kept changing the states at an operating point, parts simulated by events
    /// kept changing through the analog circuit, or a subsystem found no consistent
    /// state. A transient starts such a circuit from power-on instead of failing.
    pub fn no_operating_point(&self) -> Option<String> {
        match self {
            SimError::EventCycle { rules, time: None } => Some(format!(
                "the rules {} keep changing the state variables",
                rule_list(rules)
            )),
            SimError::SubsystemCycle { subsystem, parts } => Some(format!(
                "the {subsystem} {} keep changing",
                rule_list(parts)
            )),
            SimError::NoOperatingPoint { cause } => Some(cause.clone()),
            _ => None,
        }
    }
}

/// `a`, `a` and `b`, or `a, b and c`, each in backquotes.
fn rule_list(rules: &[String]) -> String {
    let quoted: Vec<String> = rules.iter().map(|r| format!("`{r}`")).collect();
    match quoted.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn at_time(time: Option<f64>) -> String {
    time.map_or_else(String::new, |t| format!(" at t = {t:e} s"))
}
