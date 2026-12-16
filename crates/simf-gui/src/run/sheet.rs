//! What results and errors mean on the schematic: the items an error names, the
//! values an operating point writes beside wires and parts, and the signal a click on a
//! wire or a pin plots.

use std::collections::BTreeSet;

use simf_core::Dataset;
use simf_schematic::{
    Catalog, Connectivity, Element, ItemId, LineSource, Part, PartKind, Schematic,
};

use crate::waves::scale::engineering;

/// The names an error message quotes: what it writes between backticks.
pub fn quoted(message: &str) -> Vec<&str> {
    let parts: Vec<&str> = message.split('`').collect();
    // A quote is the text between a backtick and the next; a last one left open is not.
    (1..parts.len().saturating_sub(1))
        .step_by(2)
        .map(|i| parts[i])
        .filter(|s| !s.is_empty())
        .collect()
}

/// `name` without a signal's wrapping: `V(out)` and `I(R1)#2` are `out` and `R1`.
fn unwrapped(name: &str) -> &str {
    let name = name.trim();
    let Some(open) = name.find('(') else {
        return name;
    };
    let head = &name[..open];
    if head.is_empty() || !head.chars().all(|c| c.is_ascii_alphabetic()) {
        return name;
    }
    match name.rfind(')') {
        Some(close) if close > open => &name[open + 1..close],
        _ => name,
    }
}

/// The items the names in an error `message` are: a part (named as itself, or as a
/// device inside it, `X1:D1`), or a net other than ground (its wires; its parts' pins
/// when it has no wire). Names that are neither are left out.
pub fn named_items(
    message: &str,
    schematic: &Schematic,
    connectivity: Option<&Connectivity>,
) -> BTreeSet<ItemId> {
    let mut items = BTreeSet::new();
    for name in quoted(message) {
        let name = unwrapped(name);
        let part_name = name.split(':').next().unwrap_or(name);
        if let Some(part) = schematic.part_named(part_name) {
            items.insert(part.id);
            continue;
        }
        // Ground is in many messages (a loop "between `n1` and `0`") but is never what
        // they are about; drawn, it would mark every ground of the sheet.
        let Some(connectivity) = connectivity.filter(|_| name != "0") else {
            continue;
        };
        let Some(net) = connectivity
            .nets
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(name))
        else {
            continue;
        };
        let wires: Vec<ItemId> = schematic
            .wires
            .iter()
            .filter(|w| {
                connectivity
                    .wire_net(w.id)
                    .is_some_and(|n| n.name == net.name)
            })
            .map(|w| w.id)
            .collect();
        if wires.is_empty() {
            items.extend(net.pins.iter().map(|(part, _)| *part));
        } else {
            items.extend(wires);
        }
    }
    items
}

/// What a line of the netlist a schematic wrote is: a part (its item), the simulation
/// command (`command`), or neither.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineItems {
    /// The part the line is.
    pub items: BTreeSet<ItemId>,
    /// Whether the line is the simulation command.
    pub command: bool,
}

/// What line `line` (1-based) of a schematic's netlist is, from its line map.
pub fn line_items(source: Option<LineSource>) -> LineItems {
    let mut found = LineItems::default();
    match source {
        Some(LineSource::Part(id)) => {
            found.items.insert(id);
        }
        Some(LineSource::Command) => found.command = true,
        _ => {}
    }
    found
}

/// What a value written on the schematic is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelKind {
    /// A net's voltage.
    Voltage,
    /// A part's current.
    Current,
}

/// A value an operating point writes on the schematic.
#[derive(Debug, Clone, PartialEq)]
pub struct OpLabel {
    /// Where, in grid units of the sheet.
    pub at: [f32; 2],
    /// The text, such as `2.5 V`.
    pub text: String,
    /// What it is.
    pub kind: LabelKind,
}

/// The last value of `name` (any case) in `dataset`.
pub fn value(dataset: &Dataset, name: &str) -> Option<f64> {
    dataset
        .signals
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .and_then(|s| s.values.last().copied())
}

/// The values an operating point `dataset` writes on `schematic`: each net's voltage
/// (but ground's) at the middle of its first wire, or at its first pin when it has no
/// wire; and the current of each two-pin part that has one, between its pins.
pub fn op_labels(
    schematic: &Schematic,
    catalog: &Catalog,
    connectivity: &Connectivity,
    dataset: &Dataset,
) -> Vec<OpLabel> {
    let mut labels = Vec::new();
    for net in &connectivity.nets {
        if net.name == "0" {
            continue;
        }
        let Some(volts) = value(dataset, &format!("V({})", net.name)) else {
            continue;
        };
        let wire = schematic.wires.iter().find(|w| {
            connectivity
                .wire_net(w.id)
                .is_some_and(|n| n.name == net.name)
        });
        let at = match wire {
            Some(w) => [
                (w.from.x + w.to.x) as f32 / 2.0,
                (w.from.y + w.to.y) as f32 / 2.0,
            ],
            None => {
                let Some(&(part, pin)) = net.pins.first() else {
                    continue;
                };
                let Some(p) = schematic
                    .part(part)
                    .and_then(|part| catalog.pins(part).ok())
                    .and_then(|pins| pins.get(pin).map(|p| p.at))
                else {
                    continue;
                };
                [p.x as f32, p.y as f32]
            }
        };
        labels.push(OpLabel {
            at,
            text: engineering(volts, "V"),
            kind: LabelKind::Voltage,
        });
    }
    for part in &schematic.parts {
        let PartKind::Element(element) = part.kind else {
            continue;
        };
        if element.pins().len() != 2 {
            continue;
        }
        let Some(amps) = value(dataset, &format!("I({})", part.name)) else {
            continue;
        };
        let Ok(pins) = catalog.pins(part) else {
            continue;
        };
        let (a, b) = (pins[0].at, pins[1].at);
        labels.push(OpLabel {
            at: [(a.x + b.x) as f32 / 2.0, (a.y + b.y) as f32 / 2.0],
            text: engineering(amps, "A"),
            kind: LabelKind::Current,
        });
    }
    labels
}

/// What clicking a pin plots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// A signal of the results.
    Signal(String),
    /// A component's or subcircuit's pin: its current is recorded only when it is asked
    /// for (`instance.pin`, for [`ParseOptions::pin_currents`]), as `signal`.
    ///
    /// [`ParseOptions::pin_currents`]: simf_netlist::ParseOptions::pin_currents
    Ammeter {
        /// The request, such as `X1.a`.
        request: String,
        /// The signal it gives, such as `I(X1:a)`.
        signal: String,
    },
    /// No current flows there; why.
    Nothing(String),
}

/// Of pins near a click, given as (distance to the click, distance from the click to
/// their part's middle, what they plot), the nearest; of pins at the same point (pins
/// of parts that meet there), the one whose part's middle is nearest.
pub fn nearest<T>(candidates: Vec<(f32, f32, T)>) -> Option<T> {
    candidates
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))
        .map(|(_, _, t)| t)
}

/// The current a click on pin `pin` (its index in the part's symbol) of `part` plots.
///
/// - A two-pin element: its current, `I(R1)`, which flows into its first pin and out of
///   its second (the same signal for both pins).
/// - A transistor: the current into the pin, `Ic(Q1)`, `Ib(Q1)`, `Ie(Q1)`;
///   `Id(M1)`, `Ig(M1)`, `Is(M1)`, `Ib(M1)`.
/// - A four-pin controlled source or switch: its output current `I(E1)` at `p` and `n`;
///   its control pins draw none.
/// - A component: its pin's ammeter, `I(X1:a)`.
pub fn probe(part: &Part, pin: usize, pin_name: &str) -> Probe {
    let name = &part.name;
    match &part.kind {
        PartKind::Component(_) => Probe::Ammeter {
            request: format!("{name}.{pin_name}"),
            signal: format!("I({name}:{pin_name})"),
        },
        PartKind::Element(Element::Bjt) => match ["Ic", "Ib", "Ie"].get(pin) {
            Some(i) => Probe::Signal(format!("{i}({name})")),
            None => Probe::Nothing(format!("`{name}` has no pin {}", pin + 1)),
        },
        PartKind::Element(Element::Mosfet) => match ["Id", "Ig", "Is", "Ib"].get(pin) {
            Some(i) => Probe::Signal(format!("{i}({name})")),
            None => Probe::Nothing(format!("`{name}` has no pin {}", pin + 1)),
        },
        PartKind::Element(e) if e.pins().len() == 4 && pin >= 2 => Probe::Nothing(format!(
            "`{name}`'s pin {pin_name} senses a voltage: no current flows into it"
        )),
        PartKind::Element(_) => Probe::Signal(format!("I({name})")),
    }
}

/// The pin requests (`X1.a`) of every part that glows (`[glow]` in its component
/// file): a run records their currents always, for the glow and for a click on the pin.
/// Parts whose component cannot be read are left out (the run names them anyway).
pub fn glow_pins(schematic: &Schematic, catalog: &Catalog) -> Vec<String> {
    schematic
        .parts
        .iter()
        .filter_map(|part| {
            let PartKind::Component(component) = &part.kind else {
                return None;
            };
            let def = catalog.component(component).ok()?;
            let glow = def.glow.as_ref()?;
            Some(format!("{}.{}", part.name, glow.pin))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_names_and_their_wrappings() {
        let message = "`V1` closes a loop of voltage sources between nodes `in` and `0`";
        assert_eq!(quoted(message), ["V1", "in", "0"]);
        assert_eq!(quoted("no quotes"), Vec::<&str>::new());
        assert_eq!(quoted("odd `one"), Vec::<&str>::new());
        assert_eq!(unwrapped("V(n003)"), "n003");
        assert_eq!(unwrapped("I(Q1)#2"), "Q1");
        assert_eq!(unwrapped("Ic(Q1)"), "Q1");
        assert_eq!(unwrapped("X1:D1"), "X1:D1");
        assert_eq!(unwrapped("f(2)x"), "2");
        assert_eq!(unwrapped("(a)"), "(a)");
        assert_eq!(unwrapped("V(open"), "V(open");
    }

    #[test]
    fn a_probe_names_the_current_into_the_pin_clicked() {
        use simf_schematic::Point;
        let part = |name: &str, e: Element| Part::new(name, PartKind::Element(e), Point::new(0, 0));
        let signal = |s: &str| Probe::Signal(s.to_string());
        // Pins in their symbols' order: c b e; d g s b; p n cp cn.
        let q = part("Q1", Element::Bjt);
        for (k, want) in ["Ic(Q1)", "Ib(Q1)", "Ie(Q1)"].into_iter().enumerate() {
            assert_eq!(probe(&q, k, "x"), signal(want));
        }
        assert!(matches!(probe(&q, 3, "x"), Probe::Nothing(_)));
        let m = part("M1", Element::Mosfet);
        for (k, want) in ["Id(M1)", "Ig(M1)", "Is(M1)", "Ib(M1)"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(probe(&m, k, "x"), signal(want));
        }
        let e = part("E1", Element::Vcvs);
        assert_eq!(probe(&e, 0, "p"), signal("I(E1)"));
        assert_eq!(probe(&e, 1, "n"), signal("I(E1)"));
        assert!(matches!(probe(&e, 2, "cp"), Probe::Nothing(_)));
        assert!(matches!(probe(&e, 3, "cn"), Probe::Nothing(_)));
        let r = part("R1", Element::Resistor);
        assert_eq!(probe(&r, 0, "1"), signal("I(R1)"));
        assert_eq!(probe(&r, 1, "2"), signal("I(R1)"));
        let x = Part::new(
            "X1",
            PartKind::Component("potentiometer".into()),
            Point::new(0, 0),
        );
        assert_eq!(
            probe(&x, 0, "a"),
            Probe::Ammeter {
                request: "X1.a".into(),
                signal: "I(X1:a)".into()
            }
        );
    }

    #[test]
    fn the_nearest_pin_wins_then_the_nearest_part() {
        assert_eq!(nearest::<&str>(Vec::new()), None);
        // Two pins of one part: the nearer, whatever its order.
        assert_eq!(nearest(vec![(0.6, 1.0, "c"), (0.2, 1.0, "b")]), Some("b"));
        assert_eq!(nearest(vec![(0.2, 1.0, "b"), (0.6, 1.0, "c")]), Some("b"));
        // Pins of two parts at one point: the part on the click's side.
        assert_eq!(
            nearest(vec![(0.1, 2.1, "X1"), (0.1, 1.9, "R1")]),
            Some("R1")
        );
        assert_eq!(
            nearest(vec![(0.1, 1.9, "R1"), (0.1, 2.1, "X1")]),
            Some("R1")
        );
        // A nearer pin beats a nearer part.
        assert_eq!(
            nearest(vec![(0.3, 0.5, "far"), (0.1, 3.0, "near")]),
            Some("near")
        );
    }

    #[test]
    fn a_device_inside_a_part_names_the_part() {
        let schematic = Schematic::parse(
            "format = 1\n\n[[part]]\nname = \"X1\"\ncomponent = \"potentiometer\"\nat = [0, 0]\n\n\
             [[part]]\nname = \"R1\"\nelement = \"R\"\nat = [4, 0]\nvalue = \"1k\"\n",
        )
        .unwrap();
        let x1 = schematic.part_named("X1").unwrap().id;
        let r1 = schematic.part_named("R1").unwrap().id;
        let items = named_items("`X1:upper`: its value is negative", &schematic, None);
        assert_eq!(items.into_iter().collect::<Vec<_>>(), [x1]);
        let items = named_items("`I(R1)` and `X9:a`", &schematic, None);
        assert_eq!(items.into_iter().collect::<Vec<_>>(), [r1]);
    }
}
