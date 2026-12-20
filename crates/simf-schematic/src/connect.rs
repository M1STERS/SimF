//! Which pins a schematic's wires, junctions, labels and grounds connect, and the
//! names of the nets.
//!
//! The rules (also in the user's guide, `schematics.md`):
//!
//! - A wire's ends are connected.
//! - A wire end, a pin, a junction, a label or a ground connects to everything at its
//!   grid point: other wire ends, pins, labels, grounds, and any wire passing through
//!   the point.
//! - Two wires that cross, neither ending there, are **not** connected, unless a
//!   junction is at the crossing.
//! - Labels of the same name (in any case) are one net wherever they are; the label
//!   `0` and the ground symbols are node `0`.
//!
//! Nets get their names from their label, `0` for ground, `nc_<part>_<pin>` in lower
//! case for a pin connected to nothing (with a warning, except for an oscilloscope's
//! channels; `_2`, `_3`, … added if the name is taken), and `n1`, `n2`, … for the
//! others, in order of their topmost, then leftmost, point, skipping names labels use.
//! Ties go by the sheet, never by the order of the file.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::document::{ItemId, Schematic};
use crate::geometry::{Point, strictly_inside};
use crate::symbol::SymbolPin;

/// A mistake (or, among warnings, something suspicious) in a schematic, and the item it
/// is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The item it is about, if one.
    pub item: Option<ItemId>,
    /// What is wrong, naming the item as the user sees it.
    pub message: String,
}

impl Problem {
    pub(crate) fn at(item: ItemId, message: impl Into<String>) -> Self {
        Self {
            item: Some(item),
            message: message.into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// A pin of a part: the part and the pin's index in its symbol.
pub type PinRef = (ItemId, usize);

/// A net with at least one pin on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Net {
    /// Its node name in the netlist.
    pub name: String,
    /// The pins on it, in the order of the parts, then of their pins.
    pub pins: Vec<PinRef>,
}

/// What a schematic's wiring connects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Connectivity {
    /// The nets that have pins, in the order of the parts' first pin on each.
    pub nets: Vec<Net>,
    pin_net: HashMap<PinRef, usize>,
    wire_net: HashMap<ItemId, usize>,
    /// The points where three or more wire ends, wires and pins meet, connected: where
    /// a junction dot is drawn even without a junction item.
    pub dots: Vec<Point>,
}

impl Connectivity {
    /// The net of a pin.
    pub fn pin_net(&self, pin: PinRef) -> Option<&Net> {
        self.pin_net.get(&pin).map(|&i| &self.nets[i])
    }

    /// The net a wire is part of, if it has a pin.
    pub fn wire_net(&self, wire: ItemId) -> Option<&Net> {
        self.wire_net.get(&wire).map(|&i| &self.nets[i])
    }
}

/// What [`connect`] found.
#[derive(Debug, Clone, Default)]
pub struct Connection {
    /// The nets.
    pub connectivity: Connectivity,
    /// Mistakes that stop a netlist from being written.
    pub errors: Vec<Problem>,
    /// Things that may be mistakes.
    pub warnings: Vec<Problem>,
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn find(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            // The smaller index stays the root: the result does not depend on the
            // order of the unions.
            let (low, high) = (a.min(b), a.max(b));
            self.parent[high] = low;
        }
    }
}

/// Whether `name` can be a node name in a netlist.
pub fn valid_net_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| !c.is_whitespace() && !"()=,\";{}'".contains(c))
}

/// Why `name` cannot name a net label, with the message the netlist would give, if it
/// cannot ([`valid_net_name`]).
pub fn label_name_problem(name: &str) -> Option<String> {
    (!valid_net_name(name))
        .then(|| format!("label `{name}`: a label has no spaces and none of ( ) = , \" ; {{ }} '"))
}

/// The most pins an unconnected-pins warning names; past that it names the first
/// [`NAMED_PINS`] and says how many more.
const LISTED_PINS: usize = 4;

/// How many pins a long unconnected-pins warning names.
const NAMED_PINS: usize = 3;

/// The warning about the pins `labels` (as the symbol labels them, in pin order) of
/// part `part`, which are connected to nothing: one line for the part, "pin `p` of R1
/// is not connected", "2 pins of R1 are not connected: `p` and `n`", "20 pins of Uno1
/// are not connected: `D0`, `D1`, `D2` and 17 more".
fn unconnected_message(part: &str, labels: &[String]) -> String {
    let quoted: Vec<String> = labels.iter().map(|l| format!("`{l}`")).collect();
    match quoted.as_slice() {
        [one] => format!("pin {one} of {part} is not connected"),
        _ => {
            let list = if quoted.len() <= LISTED_PINS {
                let (last, rest) = quoted.split_last().expect("two or more");
                format!("{} and {last}", rest.join(", "))
            } else {
                format!(
                    "{} and {} more",
                    quoted[..NAMED_PINS].join(", "),
                    quoted.len() - NAMED_PINS
                )
            };
            format!("{} pins of {part} are not connected: {list}", quoted.len())
        }
    }
}

/// Connects the schematic's items. `pins` gives each part's pins on the sheet (parts
/// whose pins are unknown are left out: their errors are the caller's).
pub fn connect(schematic: &Schematic, pins: &[(ItemId, Vec<SymbolPin>)]) -> Connection {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    // Every grid point that matters, numbered.
    let mut index: HashMap<Point, usize> = HashMap::new();
    let mut points: Vec<Point> = Vec::new();
    let mut number = |p: Point, index: &mut HashMap<Point, usize>| -> usize {
        *index.entry(p).or_insert_with(|| {
            points.push(p);
            points.len() - 1
        })
    };
    for w in &schematic.wires {
        number(w.from, &mut index);
        number(w.to, &mut index);
    }
    for (_, part_pins) in pins {
        for pin in part_pins {
            number(pin.at, &mut index);
        }
    }
    for j in &schematic.junctions {
        number(j.at, &mut index);
    }
    for l in &schematic.labels {
        number(l.at, &mut index);
    }
    for g in &schematic.grounds {
        number(g.at, &mut index);
    }
    let mut sets = UnionFind {
        parent: (0..points.len()).collect(),
    };

    // Wire ends; anything on a wire's inside.
    for w in &schematic.wires {
        sets.union(index[&w.from], index[&w.to]);
    }
    for (i, &p) in points.iter().enumerate() {
        for w in &schematic.wires {
            if strictly_inside(p, w.from, w.to) {
                sets.union(i, index[&w.from]);
            }
        }
    }
    // Labels of one name, and ground.
    let mut first_of_name: HashMap<String, usize> = HashMap::new();
    let mut ground: Option<usize> = None;
    for l in &schematic.labels {
        let i = index[&l.at];
        if l.name == "0" {
            match ground {
                Some(g) => sets.union(g, i),
                None => ground = Some(i),
            }
        }
        let first = *first_of_name
            .entry(l.name.to_ascii_lowercase())
            .or_insert(i);
        sets.union(first, i);
    }
    for g in &schematic.grounds {
        let i = index[&g.at];
        match ground {
            Some(first) => sets.union(first, i),
            None => ground = Some(i),
        }
    }
    let ground_root = ground.map(|g| sets.find(g));

    // Each set: its labels, and its topmost-leftmost point.
    let roots: Vec<usize> = (0..points.len()).map(|i| sets.find(i)).collect();
    let mut first_point: HashMap<usize, Point> = HashMap::new();
    for (i, &p) in points.iter().enumerate() {
        first_point
            .entry(roots[i])
            .and_modify(|q| {
                if p.reading_order() < q.reading_order() {
                    *q = p;
                }
            })
            .or_insert(p);
    }
    // Label names per set: the first spelling, in reading order of the labels, then in
    // byte order of their names (two labels at one point), never in file order.
    let mut labels_by_order: Vec<&crate::document::Label> = schematic.labels.iter().collect();
    labels_by_order
        .sort_by(|a, b| (a.at.reading_order(), &a.name).cmp(&(b.at.reading_order(), &b.name)));
    let mut set_name: HashMap<usize, String> = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    used.insert("0".into());
    for l in &labels_by_order {
        if let Some(message) = label_name_problem(&l.name) {
            errors.push(Problem::at(l.id, message));
            continue;
        }
        used.insert(l.name.to_ascii_lowercase());
        let root = roots[index[&l.at]];
        if Some(root) == ground_root {
            if l.name != "0" {
                errors.push(Problem::at(
                    l.id,
                    format!(
                        "label `{}` is on a ground wire, which is always named 0: remove the label",
                        l.name
                    ),
                ));
            }
            continue;
        }
        match set_name.get(&root) {
            None => {
                set_name.insert(root, l.name.clone());
            }
            Some(name) if name.eq_ignore_ascii_case(&l.name) => {}
            Some(name) => errors.push(Problem::at(
                l.id,
                format!(
                    "labels `{name}` and `{}` are on connected wires: connected wires have one name",
                    l.name
                ),
            )),
        }
    }
    if let Some(g) = ground_root {
        set_name.insert(g, "0".into());
    }

    // The nets with pins.
    let mut pins_of_set: HashMap<usize, Vec<(PinRef, &SymbolPin)>> = HashMap::new();
    let mut set_order: Vec<usize> = Vec::new();
    for (part, part_pins) in pins {
        for (k, pin) in part_pins.iter().enumerate() {
            let root = roots[index[&pin.at]];
            let entry = pins_of_set.entry(root).or_default();
            if entry.is_empty() {
                set_order.push(root);
            }
            entry.push(((*part, k), pin));
        }
    }
    let part_name = |id: ItemId| {
        schematic
            .part(id)
            .map_or_else(|| id.to_string(), |p| p.name.clone())
    };
    // Names: labelled and ground first (already known), then the unconnected pins,
    // then the others in reading order.
    let mut names: HashMap<usize, String> = HashMap::new();
    for &root in &set_order {
        if let Some(name) = set_name.get(&root) {
            names.insert(root, name.clone());
        }
    }
    let fresh = |base: &str, used: &mut HashSet<String>| -> String {
        let mut name = base.to_string();
        let mut n = 2;
        while used.contains(&name.to_ascii_lowercase()) {
            name = format!("{base}_{n}");
            n += 1;
        }
        used.insert(name.to_ascii_lowercase());
        name
    };
    // Lone pins in reading order of their points (one pin each, so no ties): when two
    // want the same name, the sheet decides which gets the suffix, not the file.
    let mut lone: Vec<usize> = set_order
        .iter()
        .copied()
        .filter(|r| !names.contains_key(r) && pins_of_set[r].len() == 1)
        .collect();
    lone.sort_by_key(|r| first_point[r].reading_order());
    // Each part's free pins (index, label), the parts in the order their first is met.
    let mut free: Vec<(ItemId, Vec<(usize, String)>)> = Vec::new();
    for root in lone {
        let on = &pins_of_set[&root];
        let ((id, k), pin) = on[0];
        let part = part_name(id);
        // An oscilloscope's unused channels are no mistake.
        if !pin.optional {
            let shown = if pin.label.is_empty() {
                pin.name.clone()
            } else {
                pin.label.clone()
            };
            match free.iter_mut().find(|(p, _)| *p == id) {
                Some((_, pins)) => pins.push((k, shown)),
                None => free.push((id, vec![(k, shown)])),
            }
        }
        let base = format!("nc_{}_{}", part, pin.name).to_ascii_lowercase();
        names.insert(root, fresh(&base, &mut used));
    }
    for (id, mut pins) in free {
        pins.sort_by_key(|(k, _)| *k);
        let labels: Vec<String> = pins.into_iter().map(|(_, l)| l).collect();
        warnings.push(Problem::at(
            id,
            unconnected_message(&part_name(id), &labels),
        ));
    }
    let mut unnamed: Vec<usize> = set_order
        .iter()
        .copied()
        .filter(|r| !names.contains_key(r))
        .collect();
    unnamed.sort_by_key(|r| first_point[r].reading_order());
    let mut counter = 1;
    for root in unnamed {
        let name = loop {
            let candidate = format!("n{counter}");
            counter += 1;
            if !used.contains(&candidate) {
                break candidate;
            }
        };
        used.insert(name.clone());
        names.insert(root, name);
    }

    let mut connectivity = Connectivity::default();
    let mut net_of_set: HashMap<usize, usize> = HashMap::new();
    for &root in &set_order {
        let n = connectivity.nets.len();
        net_of_set.insert(root, n);
        let pins: Vec<PinRef> = pins_of_set[&root].iter().map(|(r, _)| *r).collect();
        for &pin in &pins {
            connectivity.pin_net.insert(pin, n);
        }
        connectivity.nets.push(Net {
            name: names[&root].clone(),
            pins,
        });
    }
    for w in &schematic.wires {
        if let Some(&n) = net_of_set.get(&roots[index[&w.from]]) {
            connectivity.wire_net.insert(w.id, n);
        }
    }

    // What touches each point: wire ends, insides, pins, and the rest.
    let mut ends: HashMap<Point, usize> = HashMap::new();
    for w in &schematic.wires {
        *ends.entry(w.from).or_default() += 1;
        *ends.entry(w.to).or_default() += 1;
    }
    let mut pins_at: HashMap<Point, usize> = HashMap::new();
    for (_, part_pins) in pins {
        for pin in part_pins {
            *pins_at.entry(pin.at).or_default() += 1;
        }
    }
    let insides = |p: Point| {
        schematic
            .wires
            .iter()
            .filter(|w| strictly_inside(p, w.from, w.to))
            .count()
    };
    let marks: HashSet<Point> = schematic
        .junctions
        .iter()
        .map(|j| j.at)
        .chain(schematic.labels.iter().map(|l| l.at))
        .chain(schematic.grounds.iter().map(|g| g.at))
        .collect();
    for w in &schematic.wires {
        for end in [w.from, w.to] {
            let others = ends[&end] - 1
                + insides(end)
                + pins_at.get(&end).copied().unwrap_or(0)
                + usize::from(marks.contains(&end));
            if others == 0 {
                warnings.push(Problem::at(
                    w.id,
                    format!("the wire end at {end} is not connected to anything"),
                ));
            }
        }
    }
    for (id, at, what) in schematic
        .labels
        .iter()
        .map(|l| (l.id, l.at, format!("label `{}`", l.name)))
        .chain(
            schematic
                .grounds
                .iter()
                .map(|g| (g.id, g.at, "a ground".to_string())),
        )
    {
        let touching = ends.get(&at).copied().unwrap_or(0)
            + insides(at)
            + pins_at.get(&at).copied().unwrap_or(0);
        if touching == 0 {
            warnings.push(Problem::at(
                id,
                format!("{what} at {at} is not on a wire or a pin"),
            ));
        }
    }
    // Dots: wire ends and pins where three or more connections meet.
    let mut dots: Vec<Point> = ends
        .keys()
        .chain(pins_at.keys())
        .copied()
        .collect::<HashSet<Point>>()
        .into_iter()
        .filter(|p| {
            ends.get(p).copied().unwrap_or(0)
                + 2 * insides(*p)
                + pins_at.get(p).copied().unwrap_or(0)
                >= 3
        })
        .collect();
    dots.sort_by_key(|p| p.reading_order());
    connectivity.dots = dots;

    Connection {
        connectivity,
        errors,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::unconnected_message;

    fn labels(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn four_free_pins_are_all_named_and_five_are_cut_short() {
        assert_eq!(
            unconnected_message("U1", &labels(&["a", "b", "c", "d"])),
            "4 pins of U1 are not connected: `a`, `b`, `c` and `d`"
        );
        assert_eq!(
            unconnected_message("U1", &labels(&["a", "b", "c", "d", "e"])),
            "5 pins of U1 are not connected: `a`, `b`, `c` and 2 more"
        );
        assert_eq!(
            unconnected_message("R1", &labels(&["p", "n"])),
            "2 pins of R1 are not connected: `p` and `n`"
        );
        assert_eq!(
            unconnected_message("R1", &labels(&["p"])),
            "pin `p` of R1 is not connected"
        );
    }
}
