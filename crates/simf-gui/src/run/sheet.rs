//! What results and errors mean on the schematic: the items an error names, the
//! values an operating point writes beside wires and parts, and the signal a click on a
//! wire or a pin plots (what a pin reads is `simf_schematic::pin_reading`).

use std::collections::BTreeSet;

use simf_core::Dataset;
use simf_schematic::{Catalog, Connectivity, ItemId, LineSource, PartKind, Schematic};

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

/// `name`, from a run (a device, `XLED1:d1`, or a signal, `I(XLED1:a)`), with the part
/// it starts with named as the window names it (`LED1:d1`, `I(LED1:a)`): a run names
/// parts by their netlist names ([`simf_schematic::Part::netlist_name`]). Other names
/// (nets, parts whose two names are one) are kept.
pub fn shown_name(name: &str, schematic: &Schematic) -> String {
    shown_name_in(name, &renamed_parts(schematic))
}

/// The parts of `schematic` whose netlist name is not their name, each as its netlist
/// name and its name (`XLED1`, `LED1`): what [`shown_name_in`] renames.
pub fn renamed_parts(schematic: &Schematic) -> Vec<(String, String)> {
    schematic
        .parts
        .iter()
        .map(|p| (p.netlist_name(), p.name.clone()))
        .filter(|(netlist, name)| netlist != name)
        .collect()
}

/// `name` as [`shown_name`] shows it, the parts given as [`renamed_parts`] gives them.
pub fn shown_name_in(name: &str, parts: &[(String, String)]) -> String {
    let inner = unwrapped(name);
    // `unwrapped` gives a piece of `name`: where it starts.
    let start = inner.as_ptr() as usize - name.as_ptr() as usize;
    let head = inner.split([':', '.']).next().unwrap_or(inner);
    // Inside V(…) is a net, which may be named as a part is in the netlist: only a pin
    // (`V(XLED1:a)`) or a node inside a subcircuit (`V(XU1.pd0)`) starts with a part's
    // name.
    let wrapper = name[..start].trim_start().trim_end_matches('(');
    if wrapper.eq_ignore_ascii_case("v") && !inner[head.len()..].starts_with(['.', ':']) {
        return name.to_string();
    }
    match parts
        .iter()
        .find(|(netlist, _)| netlist.eq_ignore_ascii_case(head))
    {
        Some((_, shown)) => format!("{}{shown}{}", &name[..start], &name[start + head.len()..]),
        None => name.to_string(),
    }
}

/// Where a message names the part a netlist line is, as the window writes it
/// (`part `{PART_SLOT}`: …`): [`shown_message`] puts the part's name there after it
/// has shown the run's names, so that the name is not taken for a netlist name.
pub const PART_SLOT: &str = "\u{1}part\u{1}";

/// `message`, from a run, with each name it quotes shown as [`shown_name`] shows it,
/// but for the nets of `connectivity` (a net may be named as a part is in the netlist);
/// then `part` (a part's name as shown) put where [`PART_SLOT`] is.
pub fn shown_message(
    message: &str,
    schematic: &Schematic,
    connectivity: Option<&Connectivity>,
    part: Option<&str>,
) -> String {
    let is_net = |name: &str| {
        connectivity.is_some_and(|c| c.nets.iter().any(|n| n.name.eq_ignore_ascii_case(name)))
    };
    shown_message_in(message, &renamed_parts(schematic), part, &is_net)
}

/// [`shown_message`], the parts given as [`renamed_parts`] gives them and the nets by
/// `is_net`.
fn shown_message_in(
    message: &str,
    parts: &[(String, String)],
    part: Option<&str>,
    is_net: &dyn Fn(&str) -> bool,
) -> String {
    let pieces: Vec<&str> = message.split('`').collect();
    let last = pieces.len().saturating_sub(1);
    pieces
        .iter()
        .enumerate()
        .map(|(i, piece)| {
            // As in `quoted`: odd pieces are quotes, but for a last one left open.
            if i % 2 == 1 && i < last && !is_net(unwrapped(piece)) {
                shown_name_in(piece, parts)
            } else {
                piece.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("`")
        .replace(PART_SLOT, part.unwrap_or_default())
}

/// The names `message` quotes that are not a pin's: a pin's is right after the word
/// "pin", in a list after "pins" or "pins are", or right before "is not a pin".
fn quoted_but_pins(message: &str) -> Vec<&str> {
    let pieces: Vec<&str> = message.split('`').collect();
    let mut names = Vec::new();
    let mut listing = false;
    // As in `quoted`: each quote, with the words before it.
    for k in (1..pieces.len().saturating_sub(1)).step_by(2) {
        let words: Vec<&str> = pieces[k - 1].split_whitespace().collect();
        let goes_on = matches!(words[..], [","] | ["and"] | ["or"] | [",", "and" | "or"]);
        listing = listing && goes_on || matches!(words[..], [.., "pins"] | [.., "pins", "are"]);
        let said_not = pieces[k + 1].starts_with(" is not a pin");
        if !listing && !said_not && words.last() != Some(&"pin") && !pieces[k].is_empty() {
            names.push(pieces[k]);
        }
    }
    names
}

/// The items the names in an error `message` are: a part (named as itself, or as a
/// device inside it, `X1:D1`), or a net other than ground (its wires; its parts' pins
/// when it has no wire). Names that are neither are left out, and so are the names of
/// pins, which a part may have too.
pub fn named_items(
    message: &str,
    schematic: &Schematic,
    connectivity: Option<&Connectivity>,
) -> BTreeSet<ItemId> {
    let mut items = BTreeSet::new();
    for name in quoted_but_pins(message) {
        let name = unwrapped(name);
        let part_name = name.split(':').next().unwrap_or(name);
        if let Some(part) = schematic.part_named(part_name).or_else(|| {
            schematic
                .parts
                .iter()
                .find(|p| p.netlist_name().eq_ignore_ascii_case(part_name))
        }) {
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
        let Some(amps) = value(dataset, &format!("I({})", part.netlist_name())) else {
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

/// Of pins near a click, given as (distance to the click, distance from the click to
/// their part's middle, what they plot), the nearest; of pins at the same point (pins
/// of parts that meet there), the one whose part's middle is nearest.
pub fn nearest<T>(candidates: Vec<(f32, f32, T)>) -> Option<T> {
    candidates
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))
        .map(|(_, _, t)| t)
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
            Some(format!("{}.{}", part.netlist_name(), glow.pin))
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

    #[test]
    fn a_pin_in_a_message_is_not_the_part_of_its_name() {
        let schematic = Schematic::parse(
            "format = 1\n\n[[part]]\nname = \"XU1\"\ncomponent = \"potentiometer\"\nat = [0, 0]\n\n\
             [[part]]\nname = \"D1\"\nelement = \"D\"\nat = [4, 0]\nvalue = \"DX\"\n\n\
             [[part]]\nname = \"D2\"\nelement = \"D\"\nat = [8, 0]\nvalue = \"DX\"\n",
        )
        .unwrap();
        let id = |name: &str| schematic.part_named(name).unwrap().id;
        let named = |message: &str| {
            named_items(message, &schematic, None)
                .into_iter()
                .collect::<Vec<_>>()
        };
        for message in [
            "`XU1`: `XU1` has no pin `d1`; its pins are d1, d2",
            "`XU1`: the pin `d1` is connected twice",
            "`XU1` has pins `d1`, `d2` and `d3`",
            "`XU1`: `d1` is not a pin of `potentiometer`",
            "`XU1` has no pin `x`; its pins are `d1`, `d2`",
        ] {
            assert_eq!(named(message), [id("XU1")], "{message}");
        }
        // The part itself, also after a pin of another.
        assert_eq!(named("`D1`: its value is negative"), [id("D1")]);
        assert_eq!(named("the pin `a` of `D1` is not connected"), [id("D1")]);
        assert_eq!(named("its pins are `d1`, `d2`; `D2` has none"), [id("D2")]);
        // `pin` inside a word is no pin.
        assert_eq!(named("the spin `D1`"), [id("D1")]);
    }

    /// LED1 (XLED1 in the netlist), Load (RLoad), Amp (QAmp), XUNO (an old name), a net n1.
    fn friendly() -> Schematic {
        Schematic::parse(
            "format = 1\n\n[[part]]\nname = \"LED1\"\ncomponent = \"led\"\nat = [0, 0]\n\n\
             [[part]]\nname = \"Load\"\nelement = \"R\"\nat = [4, 0]\nvalue = \"1k\"\n\n\
             [[part]]\nname = \"Amp\"\nelement = \"Q\"\nat = [8, 0]\n\n\
             [[part]]\nname = \"XUNO\"\ncomponent = \"arduino_uno\"\nat = [20, 0]\n",
        )
        .unwrap()
    }

    #[test]
    fn a_name_from_the_run_is_shown_as_the_window_names_the_part() {
        let s = friendly();
        for (run, shown) in [
            ("I(XLED1:a)", "I(LED1:a)"),
            ("xled1:d1", "LED1:d1"),
            ("XLED1.a", "LED1.a"),
            ("RLoad", "Load"),
            ("I(rload)#2", "I(Load)#2"),
            ("Ic(QAmp)", "Ic(Amp)"),
            ("XUNO:chip", "XUNO:chip"),
            ("V(n1)", "V(n1)"),
            // Inside V(…) is a net: a net may be named as a part is in the netlist. Only a
            // pin (`V(XLED1:a)`, a voltage probe on a pin) or a node inside a subcircuit
            // starts with a part's name.
            ("V(XLED1:a)", "V(LED1:a)"),
            ("V(RLoad)", "V(RLoad)"),
            ("V(XLED1.a)", "V(LED1.a)"),
            ("v(xled1.a)", "v(LED1.a)"),
            ("XLED10", "XLED10"),
            ("LED1", "LED1"),
        ] {
            assert_eq!(shown_name(run, &s), shown, "{run}");
        }
        assert_eq!(
            shown_message(
                "`XLED1:d1` is singular between `n1` and `RLoad`",
                &s,
                None,
                None
            ),
            "`LED1:d1` is singular between `n1` and `Load`"
        );
        assert_eq!(shown_message("no `quote", &s, None, None), "no `quote");
        // A quote that is a net is a net, whatever part has its name in the netlist.
        let parts = renamed_parts(&s);
        let is_net = |name: &str| name == "RLoad";
        assert_eq!(
            shown_message_in("`RLoad` and `XLED1` touch", &parts, None, &is_net),
            "`RLoad` and `LED1` touch"
        );
        // The part the window names in the message is put in as it is, after: a part
        // named `RLoad` (a component) is not the resistor `Load`, whose netlist name it is.
        assert_eq!(
            shown_message_in(
                &format!("part `{PART_SLOT}`: `RLoad` is short"),
                &parts,
                Some("RLoad"),
                &|_| false
            ),
            "part `RLoad`: `Load` is short"
        );
    }

    #[test]
    fn a_part_is_found_by_its_netlist_name_too() {
        let s = friendly();
        let led = s.part_named("LED1").unwrap().id;
        let load = s.part_named("Load").unwrap().id;
        let items = named_items("`XLED1:d1` and `I(RLoad)`", &s, None);
        assert_eq!(items.into_iter().collect::<Vec<_>>(), [led, load]);
    }
}
