//! The chips of `simf-parts` in netlists: the models a component file's `[[chip]]` may name,
//! the element an instance becomes, and how it is built into the circuit.

use simf_components::{ComponentDef, Part, PartKind, Text};
use simf_core::{Circuit, NodeId, SimError};
use simf_parts::{ChipSystem, Hd44780Nodes, Pcf8574Nodes};

use crate::ast::{ChipModel, ChipSpec, ElementKind, Netlist};
use crate::build::BuildError;
use crate::parser::ParseError;

const PCF8574: [&str; 15] = [
    "vdd", "gnd", "scl", "sda", "a0", "a1", "a2", "p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7",
];
const HD44780: [&str; 14] = [
    "vdd", "gnd", "vo", "e", "rs", "rw", "db0", "db1", "db2", "db3", "db4", "db5", "db6", "db7",
];

/// A whole-number parameter of a model: its name, and what it may be, for a message and as a
/// test.
type Parameter = (&'static str, &'static str, fn(f64) -> bool);

/// What a `[[chip]]` says: its model, its pins with their nodes, and its parameters.
type Chip<'a> = (&'a str, &'a [(String, String)], &'a [(String, Text)]);

/// Checks that the `[screen]` of `def` names a chip that has a display. (Only the reading of
/// `def` itself is done before: not which models have one, nor what is inside a
/// subcomponent.)
pub(crate) fn check_screen(def: &ComponentDef) -> Result<(), ParseError> {
    let Some(screen) = &def.screen else {
        return Ok(());
    };
    let named = |def: &ComponentDef, name: &str| {
        let part = def.parts.iter().find(|p| p.name.eq_ignore_ascii_case(name));
        part.map(|p| p.kind.clone())
    };
    let mut path = screen.chip.split(':');
    let mut found = path.next().and_then(|first| named(def, first));
    for name in path {
        found = match found {
            Some(PartKind::Subcomponent {
                definition: Some(inner),
                ..
            }) => named(&inner, name),
            _ => None,
        };
    }
    let wrong = match found {
        Some(PartKind::Chip { model, .. }) if model.eq_ignore_ascii_case("hd44780") => {
            return Ok(());
        }
        Some(PartKind::Chip { model, .. }) => format!("is a {model}, which has no display"),
        _ => "is not a [[chip]]".to_string(),
    };
    Err(ParseError {
        line: 0,
        file: Some(def.file.clone()),
        message: format!("[screen]: `{}` {wrong}; name an hd44780", screen.chip),
    })
}

/// The element that the `[[chip]]` `part` of an instance becomes. `node` gives a node of the
/// component in the flat circuit; `number` evaluates a formula of the instance's parameters.
pub(crate) fn expand(
    def: &ComponentDef,
    part: &Part,
    (model, connect, parameters): Chip,
    node: impl Fn(&str) -> String,
    number: impl Fn(&Text) -> Result<f64, ParseError>,
) -> Result<ElementKind, ParseError> {
    let label = format!("[[chip]] `{}`", part.name);
    let fail = |line: usize, message: String| ParseError {
        line,
        file: Some(def.file.clone()),
        message,
    };
    let (pins, known): (&[&str], &[Parameter]) = match model.to_ascii_lowercase().as_str() {
        "pcf8574" => (
            &PCF8574,
            &[("base", "32 (0x20) or 56 (0x38)", |v| v == 32.0 || v == 56.0)],
        ),
        "hd44780" => (
            &HD44780,
            &[
                ("columns", "from 1 to 40", |v| (1.0..=40.0).contains(&v)),
                ("rows", "1, 2 or 4", |v| [1.0, 2.0, 4.0].contains(&v)),
            ],
        ),
        _ => {
            return Err(fail(
                part.line,
                format!("{label}: there is no chip `{model}`; SimF has pcf8574, hd44780"),
            ));
        }
    };
    if let Some((pin, _)) = connect
        .iter()
        .find(|(pin, _)| !pins.iter().any(|p| p.eq_ignore_ascii_case(pin)))
    {
        return Err(fail(
            part.line,
            format!(
                "the `connect` of {label}: the chip has no pin `{pin}`; its pins are {}",
                pins.join(", ")
            ),
        ));
    }
    let nodes = pins
        .iter()
        .map(|pin| {
            let given = connect.iter().find(|(p, _)| p.eq_ignore_ascii_case(pin));
            match given {
                Some((_, n)) => Ok(node(n)),
                None if def.node(pin).is_some() => Ok(node(pin)),
                None => Err(fail(
                    part.line,
                    format!("{label}: the pin `{pin}` is not connected: name it in `connect`, or give the component a pin or node `{pin}`"),
                )),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some((name, text)) = parameters
        .iter()
        .find(|(name, _)| !known.iter().any(|(k, ..)| k.eq_ignore_ascii_case(name)))
    {
        let names: Vec<&str> = known.iter().map(|(k, ..)| *k).collect();
        return Err(fail(
            text.line,
            format!(
                "{label}: the chip has no parameter `{name}`; it has {}",
                names.join(", ")
            ),
        ));
    }
    let mut values = Vec::new();
    for (name, what, valid) in known {
        let Some((_, text)) = parameters
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        else {
            return Err(fail(
                part.line,
                format!("{label}: give its parameter `{name}`, {what}"),
            ));
        };
        let value = number(text)?;
        if value.fract() != 0.0 || !valid(value) {
            return Err(fail(
                text.line,
                format!("{label}: `{name}` is {what}, not {value}"),
            ));
        }
        values.push(value as usize);
    }
    if let [columns, 4] = values[..]
        && columns > 20
    {
        return Err(fail(
            part.line,
            format!("{label}: with 4 rows it has at most 20 columns, not {columns}"),
        ));
    }
    let model = match values[..] {
        [columns, rows] => ChipModel::Hd44780 { columns, rows },
        _ => ChipModel::Pcf8574 {
            base: values[0] as u8,
        },
    };
    Ok(ElementKind::Chip(Box::new(ChipSpec { model, nodes })))
}

/// Adds the netlist's chips to `circuit`, each with the driver of its pins.
pub(crate) fn build(netlist: &Netlist, circuit: &mut Circuit) -> Result<(), BuildError> {
    for element in &netlist.elements {
        let ElementKind::Chip(spec) = &element.kind else {
            continue;
        };
        let n: Vec<NodeId> = spec.nodes.iter().map(|n| circuit.node(n)).collect();
        let eight = |first: usize| std::array::from_fn(|k| n[first + k]);
        let system = match spec.model {
            ChipModel::Pcf8574 { base } => {
                let nodes = Pcf8574Nodes {
                    vdd: n[0],
                    gnd: n[1],
                    scl: n[2],
                    sda: n[3],
                    address: [n[4], n[5], n[6]],
                    port: eight(7),
                };
                ChipSystem::pcf8574(&element.name, &nodes, base)
            }
            ChipModel::Hd44780 { columns, rows } => {
                let nodes = Hd44780Nodes {
                    vdd: n[0],
                    gnd: n[1],
                    vo: n[2],
                    e: n[3],
                    rs: n[4],
                    rw: n[5],
                    db: eight(6),
                };
                ChipSystem::hd44780(&element.name, &nodes, columns, rows)
            }
        };
        let failed = |error: SimError| BuildError {
            line: element.line,
            error,
        };
        let device = system.device().map_err(failed)?;
        circuit.add_device(device).map_err(failed)?;
        circuit.add_subsystem(Box::new(system));
    }
    Ok(())
}
