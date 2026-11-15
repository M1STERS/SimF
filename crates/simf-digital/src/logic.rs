//! Logic values and the functions of the gates.

use std::ops::Not;

/// The value of a digital net or pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Logic {
    /// Low.
    Zero,
    /// High.
    One,
    /// Unknown: two outputs that disagree on a net, or an input that is unknown itself.
    X,
    /// High impedance: nothing drives the net.
    Z,
}

impl From<bool> for Logic {
    fn from(high: bool) -> Self {
        if high { Logic::One } else { Logic::Zero }
    }
}

impl Not for Logic {
    type Output = Logic;

    /// The complement. An unknown or floating value has an unknown complement.
    fn not(self) -> Logic {
        match self {
            Logic::Zero => Logic::One,
            Logic::One => Logic::Zero,
            Logic::X | Logic::Z => Logic::X,
        }
    }
}

impl Logic {
    /// Whether the value is 0 or 1.
    pub fn is_known(self) -> bool {
        matches!(self, Logic::Zero | Logic::One)
    }

    /// The value as an input reads it: a floating input is unknown.
    pub fn as_input(self) -> Logic {
        match self {
            Logic::Z => Logic::X,
            other => other,
        }
    }

    /// The value of a net that several outputs drive: equal values agree, different
    /// ones make it unknown, and a high-impedance output yields to any other. With no
    /// output driving it, the net floats.
    pub fn resolve(values: impl IntoIterator<Item = Logic>) -> Logic {
        values
            .into_iter()
            .fold(Logic::Z, |net, value| match (net, value) {
                (Logic::Z, v) | (v, Logic::Z) => v,
                (a, b) if a == b => a,
                _ => Logic::X,
            })
    }
}

/// The function of a gate, as LTspice's `A` devices define it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Its input. With its complementary output, an inverter.
    Buf,
    /// High when every input is high. Complemented, a NAND.
    And,
    /// High when an input is high. Complemented, a NOR.
    Or,
    /// High when exactly one input is high (LTspice's definition, which differs from the
    /// parity of three or more inputs). Complemented, an XNOR.
    Xor,
}

impl Gate {
    /// The output for `inputs`. A known input that decides the result wins over
    /// unknown ones; otherwise an unknown or floating input makes the output unknown.
    pub fn eval(self, inputs: &[Logic]) -> Logic {
        let inputs = inputs.iter().map(|v| v.as_input());
        match self {
            Gate::Buf => inputs.into_iter().next().unwrap_or(Logic::X),
            Gate::And => {
                let mut result = Logic::One;
                for v in inputs {
                    match v {
                        Logic::Zero => return Logic::Zero,
                        Logic::X => result = Logic::X,
                        _ => {}
                    }
                }
                result
            }
            Gate::Or => {
                let mut result = Logic::Zero;
                for v in inputs {
                    match v {
                        Logic::One => return Logic::One,
                        Logic::X => result = Logic::X,
                        _ => {}
                    }
                }
                result
            }
            Gate::Xor => {
                let mut ones = 0;
                for v in inputs {
                    match v {
                        Logic::One => ones += 1,
                        Logic::X => return Logic::X,
                        _ => {}
                    }
                }
                Logic::from(ones == 1)
            }
        }
    }
}
