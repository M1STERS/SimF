//! LTspice's digital `A` lines: `Annn n1 n2 n3 n4 n5 n6 n7 n8 model [name=value ...]`.
//!
//! Pins 1 to 5 are inputs, 6 is the complementary output /Q, 7 the output Q, and 8 the
//! common terminal that levels and thresholds are relative to. As LTspice documents, a
//! pin tied to the common is unused: that is how one `AND` is a 2- to 5-input gate, and
//! a `BUF` through pin 6 an inverter. An input at a 0 V source, on another node, is a
//! used input that is false.

pub(crate) mod build;

use simf_expr::parse_value;

use crate::ast::{DigitalModel, DigitalParams, DigitalSpec, ElementKind};
use crate::parser::{Line, ParseError};

const FORM: &str = "Annn n1 n2 n3 n4 n5 n6 n7 n8 model [name=value ...]";

/// The parameters of every digital part, and those of a Schmitt trigger.
const COMMON: [&str; 10] = [
    "Vhigh", "Vlow", "Trise", "Tfall", "Tau", "Cout", "Rout", "Rhigh", "Rlow", "Td",
];

/// Parses an `A` line.
pub(crate) fn parse(line: &Line) -> Result<ElementKind, ParseError> {
    let t = &line.tokens;
    let error = |message: String| ParseError::new(line.number, message);
    if t.len() < 10 || t[1..10].iter().any(|f| f == "=") {
        return Err(error(format!("expected `{FORM}`")));
    }
    let model_name = &t[9];
    let model = model(model_name).map_err(error)?;
    let pins: Vec<&str> = t[1..9].iter().map(String::as_str).collect();
    let com = pins[7];
    let used = |pin: usize| {
        let node = pins[pin - 1];
        (!node.eq_ignore_ascii_case(com)).then(|| node.to_string())
    };
    // Pins that a model does not read must be tied to the common.
    let unused = |numbers: &[usize]| -> Result<(), ParseError> {
        match numbers.iter().find(|&&pin| used(pin).is_some()) {
            Some(pin) => Err(error(format!(
                "pin {pin} of a {} is not used; tie it to the common (pin 8)",
                model.name()
            ))),
            None => Ok(()),
        }
    };
    let inputs: Vec<Option<String>> = match model {
        DigitalModel::Buf | DigitalModel::And | DigitalModel::Or | DigitalModel::Xor => {
            (1..=5).map(used).collect()
        }
        DigitalModel::Schmitt => {
            unused(&[2, 3, 4, 5])?;
            vec![used(1)]
        }
        DigitalModel::DFlop => {
            unused(&[2])?;
            vec![used(1), used(3), used(4), used(5)]
        }
        DigitalModel::SrFlop => {
            unused(&[3, 4, 5])?;
            vec![used(1), used(2)]
        }
        DigitalModel::Tristate | DigitalModel::Table(_) => {
            unreachable!("only component files make {}", model.name())
        }
    };
    let needs_input = !matches!(model, DigitalModel::DFlop | DigitalModel::SrFlop);
    if needs_input && inputs.iter().all(Option::is_none) {
        return Err(error(format!(
            "no input is connected: pins 1 to 5 are all tied to the common (pin 8) `{com}`"
        )));
    }
    let (q_bar, q) = (used(6), used(7));
    if q.is_none() && q_bar.is_none() {
        return Err(error(
            "neither output is connected (pin 6 is /Q, pin 7 is Q): both are tied to the common (pin 8)"
                .into(),
        ));
    }
    let params = parameters(line, model, &t[10..])?;
    Ok(ElementKind::Digital(DigitalSpec {
        model,
        inputs,
        q,
        q_bar,
        com: com.to_string(),
        params,
        supply: None,
    }))
}

fn model(name: &str) -> Result<DigitalModel, String> {
    Ok(match name.to_ascii_uppercase().as_str() {
        "BUF" => DigitalModel::Buf,
        "AND" => DigitalModel::And,
        "OR" => DigitalModel::Or,
        "XOR" => DigitalModel::Xor,
        "SCHMITT" => DigitalModel::Schmitt,
        "DFLOP" => DigitalModel::DFlop,
        "SRFLOP" => DigitalModel::SrFlop,
        "INV" | "NAND" | "NOR" | "XNOR" | "SCHMTBUF" | "SCHMTINV" => {
            let (model, pin) = match name.to_ascii_uppercase().as_str() {
                "INV" => ("BUF", "6 (/Q)"),
                "NAND" => ("AND", "6 (/Q)"),
                "NOR" => ("OR", "6 (/Q)"),
                "XNOR" => ("XOR", "6 (/Q)"),
                "SCHMTBUF" => ("SCHMITT", "7 (Q)"),
                _ => ("SCHMITT", "6 (/Q)"),
            };
            return Err(format!(
                "`{name}` is a symbol, not a model: use {model} with the output on pin {pin}"
            ));
        }
        "COUNTER" | "PHASEDET" => {
            return Err(format!(
                "`{name}` is not supported: LTspice does not document its behavior"
            ));
        }
        "VARISTOR" | "MODULATE" | "OTA" | "OTA2" | "MOTA" | "MOTA2" | "MOTA3" | "MOTA8"
        | "DIFFSCHMITT" | "DIFFSCHMTBUF" | "DIFFSCHMTINV" => {
            return Err(format!(
                "the `{name}` special function is not supported yet"
            ));
        }
        _ => {
            return Err(format!(
                "`{name}` is not a digital model; expected BUF, AND, OR, XOR, SCHMITT, DFLOP or SRFLOP"
            ));
        }
    })
}

/// Reads the `name=value` parameters of a part of `model`.
fn parameters(
    line: &Line,
    model: DigitalModel,
    tokens: &[String],
) -> Result<DigitalParams, ParseError> {
    let error = |message: String| ParseError::new(line.number, message);
    let schmitt = model == DigitalModel::Schmitt;
    let flop = matches!(model, DigitalModel::DFlop | DigitalModel::SrFlop);
    let mut valid: Vec<&str> = COMMON.to_vec();
    if schmitt {
        valid.extend(["Vt", "Vh"]);
    } else {
        valid.insert(2, "Ref");
    }
    if flop {
        valid.push("ic");
    }
    valid.push("tripdt");

    let mut p = DigitalParams::default();
    let mut rest = tokens;
    while !rest.is_empty() {
        let [key, eq, value, tail @ ..] = rest else {
            return Err(error(format!(
                "expected `name=value`, found `{}`",
                rest.join(" ")
            )));
        };
        if eq != "=" {
            return Err(error(format!("expected `name=value`, found `{key}`")));
        }
        rest = tail;
        let Some(name) = valid.iter().find(|v| v.eq_ignore_ascii_case(key)) else {
            return Err(error(format!(
                "`{key}` is not a parameter of {}; expected one of {}",
                model.name(),
                valid.join(", ")
            )));
        };
        let number = parse_value(value)
            .ok_or_else(|| error(format!("expected a number for {name}, found `{value}`")))?;
        match name.to_ascii_lowercase().as_str() {
            "vhigh" => p.vhigh = number,
            "vlow" => p.vlow = number,
            "ref" => p.reference = Some(number),
            "vt" => p.vt = Some(number),
            "vh" => p.vh = Some(number),
            "trise" => p.trise = number,
            "tfall" => p.tfall = Some(number),
            "tau" => p.tau = number,
            "cout" => p.cout = number,
            "rout" => p.rout = number,
            "rhigh" => p.rhigh = Some(number),
            "rlow" => p.rlow = Some(number),
            "td" => p.td = number,
            "ic" if number == 0.0 || number == 1.0 => p.start_high = number == 1.0,
            "ic" => return Err(error(format!("`ic` must be 0 or 1, got {number}"))),
            // A largest time step across a change: SimF finds every crossing, so it has
            // nothing to do.
            _ => {}
        }
    }
    if p.tau > 0.0 && (p.trise > 0.0 || p.tfall.is_some_and(|t| t > 0.0)) {
        return Err(error(
            "give Trise/Tfall or Tau, not both: the output either slews or follows an RC".into(),
        ));
    }
    Ok(p)
}
