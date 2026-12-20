//! What can go wrong in a digital circuit.

use std::fmt;

/// An error of the digital engine.
#[derive(Debug, Clone, PartialEq)]
pub enum DigitalError {
    /// A part is invalid.
    InvalidPart {
        /// The part's name.
        part: String,
        /// What is wrong.
        reason: String,
    },
    /// The operating point does not settle: a loop of parts with no consistent state,
    /// such as a ring of an odd number of inverters.
    NoOperatingPoint {
        /// The parts that kept changing, in the order they were added.
        parts: Vec<String>,
    },
    /// Parts keep changing at one instant of a transient: a loop with no delay.
    ZeroDelayLoop {
        /// The parts that kept changing.
        parts: Vec<String>,
        /// When (seconds).
        time: f64,
    },
}

impl fmt::Display for DigitalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DigitalError::InvalidPart { part, reason } => write!(f, "`{part}`: {reason}"),
            DigitalError::NoOperatingPoint { parts } => write!(
                f,
                "{}: the circuit has no operating point; a transient starts it from power-on",
                DigitalError::loop_cause(parts)
            ),
            DigitalError::ZeroDelayLoop { parts, time } => write!(
                f,
                "the digital loop through {} changes without end at t = {time:e} s: it has no delay; give its parts a delay (`Td`)",
                parts.join(", ")
            ),
        }
    }
}

impl std::error::Error for DigitalError {}

impl DigitalError {
    /// Why a loop of `parts` has no operating point, as the start of a message.
    pub fn loop_cause(parts: &[String]) -> String {
        format!(
            "the digital loop through {} has no consistent state, as a ring of an odd number of inverters",
            parts.join(", ")
        )
    }
}
