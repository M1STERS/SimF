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
        nodes.join(", "),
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

    /// The sweep range is invalid.
    #[error("invalid DC sweep: {0}")]
    InvalidSweep(String),

    /// The transient analysis parameters are invalid.
    #[error("invalid transient analysis: {0}")]
    InvalidTransient(String),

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
}
