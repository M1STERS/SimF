//! The schematic itself: parts, wires, junctions, labels and grounds, and the
//! simulation it runs.

use std::collections::BTreeMap;
use std::fmt;

use crate::geometry::{Point, Rotation};
use crate::text::{SheetText, TextSize};

/// An item's identity while the schematic is open: given when the item is added (or
/// read from a file), never given to another item of the same schematic, even across
/// undo and redo in a [`Document`](crate::Document), and not written to the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u64);

impl fmt::Display for ItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// The SPICE elements a schematic can place directly, each written as
/// `name node… value` with its value text as given. Elements whose number of nodes
/// varies (POLY sources), couplings (`K`) and the dot commands go in the
/// schematic's directives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Element {
    /// `R`: resistor.
    Resistor,
    /// `C`: capacitor.
    Capacitor,
    /// `L`: inductor.
    Inductor,
    /// `D`: diode.
    Diode,
    /// `V`: independent voltage source.
    VoltageSource,
    /// `I`: independent current source.
    CurrentSource,
    /// `B`: behavioral source.
    Behavioral,
    /// `E`: voltage-controlled voltage source.
    Vcvs,
    /// `G`: voltage-controlled current source.
    Vccs,
    /// `F`: current-controlled current source.
    Cccs,
    /// `H`: current-controlled voltage source.
    Ccvs,
    /// `S`: voltage-controlled switch.
    VoltageSwitch,
    /// `W`: current-controlled switch.
    CurrentSwitch,
    /// `Q`: bipolar transistor (collector, base, emitter).
    Bjt,
    /// `M`: MOSFET (drain, gate, source, body).
    Mosfet,
}

impl Element {
    /// Every element, in the order a parts list shows them.
    pub const ALL: [Element; 15] = [
        Element::Resistor,
        Element::Capacitor,
        Element::Inductor,
        Element::Diode,
        Element::VoltageSource,
        Element::CurrentSource,
        Element::Behavioral,
        Element::Vcvs,
        Element::Vccs,
        Element::Cccs,
        Element::Ccvs,
        Element::VoltageSwitch,
        Element::CurrentSwitch,
        Element::Bjt,
        Element::Mosfet,
    ];

    /// The letter its name starts with.
    pub fn letter(self) -> char {
        match self {
            Element::Resistor => 'R',
            Element::Capacitor => 'C',
            Element::Inductor => 'L',
            Element::Diode => 'D',
            Element::VoltageSource => 'V',
            Element::CurrentSource => 'I',
            Element::Behavioral => 'B',
            Element::Vcvs => 'E',
            Element::Vccs => 'G',
            Element::Cccs => 'F',
            Element::Ccvs => 'H',
            Element::VoltageSwitch => 'S',
            Element::CurrentSwitch => 'W',
            Element::Bjt => 'Q',
            Element::Mosfet => 'M',
        }
    }

    /// The element whose letter is `letter` (in any case).
    pub fn from_letter(letter: &str) -> Option<Self> {
        let mut chars = letter.chars();
        let c = chars.next()?.to_ascii_uppercase();
        if chars.next().is_some() {
            return None;
        }
        Self::ALL.into_iter().find(|e| e.letter() == c)
    }

    /// Its pins, in the order its line names their nodes.
    pub fn pins(self) -> &'static [&'static str] {
        match self {
            Element::Diode => &["a", "k"],
            Element::Vcvs | Element::Vccs | Element::VoltageSwitch => &["p", "n", "cp", "cn"],
            Element::Bjt => &["c", "b", "e"],
            Element::Mosfet => &["d", "g", "s", "b"],
            _ => &["p", "n"],
        }
    }

    /// What it is, in a few words.
    pub fn description(self) -> &'static str {
        match self {
            Element::Resistor => "Resistor",
            Element::Capacitor => "Capacitor",
            Element::Inductor => "Inductor",
            Element::Diode => "Diode (value: its model)",
            Element::VoltageSource => "Voltage source (value: DC, PULSE(...), SIN(...), ...)",
            Element::CurrentSource => "Current source (value: DC, PULSE(...), SIN(...), ...)",
            Element::Behavioral => "Behavioral source (value: V=... or I=...)",
            Element::Vcvs => "Voltage-controlled voltage source (value: gain)",
            Element::Vccs => "Voltage-controlled current source (value: transconductance)",
            Element::Cccs => "Current-controlled current source (value: source and gain)",
            Element::Ccvs => "Current-controlled voltage source (value: source and gain)",
            Element::VoltageSwitch => "Voltage-controlled switch (value: its model)",
            Element::CurrentSwitch => "Current-controlled switch (value: source and model)",
            Element::Bjt => "Bipolar transistor (value: its model)",
            Element::Mosfet => "MOSFET (value: its model and sizes)",
        }
    }
}

/// What a part is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PartKind {
    /// A SPICE element, written as `name node… value`.
    Element(Element),
    /// A component file (`<name>.toml`), written as an `X` line.
    Component(String),
}

impl PartKind {
    /// The letter its netlist line starts with: its element's, `X` for a component.
    pub fn letter(&self) -> char {
        match self {
            PartKind::Element(e) => e.letter(),
            PartKind::Component(_) => 'X',
        }
    }
}

/// A part on the sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Its identity while the schematic is open.
    pub id: ItemId,
    /// Its name, as the window shows it and the file stores it (`R1`, `LED1`, `Uno1`).
    /// Its netlist line may put a letter in front: see [`Part::netlist_name`].
    pub name: String,
    /// What it is.
    pub kind: PartKind,
    /// Where its symbol's origin is.
    pub at: Point,
    /// How its symbol is turned.
    pub rotation: Rotation,
    /// Whether its symbol is mirrored (before it is turned).
    pub mirror: bool,
    /// An element's value: the rest of its line, as written (`10k`, `PULSE(0 5 0 1n 1n
    /// 1m 2m)`, `QN`). Empty for a component.
    pub value: String,
    /// A component's parameters, as written; the others keep their defaults. Empty for
    /// an element.
    pub parameters: BTreeMap<String, String>,
    /// How its knobs are set (an instrument's), as a schematic editor writes them. They
    /// are saved with the schematic but are never part of its netlist, so changing one
    /// changes nothing the simulation reads; this crate keeps them without reading them.
    pub settings: BTreeMap<String, String>,
}

impl Part {
    /// Its name in the netlist: [`name`](Self::name) with SPICE's letter in front (its
    /// element's letter, `X` for a component) when it does not start with that letter
    /// already, in any case: `LED1` is `XLED1`, while `R1`, an old file's `XUNO` and
    /// `xled` stay as they are. A run's results name the part this way (`I(XLED1:a)`).
    pub fn netlist_name(&self) -> String {
        let letter = self.kind.letter();
        if self.name.starts_with([letter, letter.to_ascii_lowercase()]) {
            self.name.clone()
        } else {
            format!("{letter}{}", self.name)
        }
    }

    /// A part with no rotation, no mirror, no value, no parameters and no settings; its
    /// id is given when it is added to a schematic.
    pub fn new(name: impl Into<String>, kind: PartKind, at: Point) -> Self {
        Self {
            id: ItemId(0),
            name: name.into(),
            kind,
            at,
            rotation: Rotation::R0,
            mirror: false,
            value: String::new(),
            parameters: BTreeMap::new(),
            settings: BTreeMap::new(),
        }
    }

    /// The same part with `value` (an element's).
    pub fn with_value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self
    }

    /// The same part with the parameter `name` set to `value` (a component's).
    pub fn with_parameter(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.parameters.insert(name.into(), value.into());
        self
    }

    /// The same part turned by `rotation` and mirrored if `mirror`.
    pub fn turned(mut self, rotation: Rotation, mirror: bool) -> Self {
        self.rotation = rotation;
        self.mirror = mirror;
        self
    }
}

/// A wire: a straight segment between two grid points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wire {
    /// Its identity while the schematic is open.
    pub id: ItemId,
    /// One end.
    pub from: Point,
    /// The other end.
    pub to: Point,
}

/// A junction: connects every wire that passes through its point, which crossing wires
/// otherwise do not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Junction {
    /// Its identity while the schematic is open.
    pub id: ItemId,
    /// Where it is.
    pub at: Point,
}

/// A net label: names the net at its point. Labels of the same name are one net,
/// wherever they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    /// Its identity while the schematic is open.
    pub id: ItemId,
    /// The net's name (`0` is ground).
    pub name: String,
    /// Where it is.
    pub at: Point,
    /// Which way it is drawn from its point: right, turned clockwise. `None`: whichever
    /// is free ([`label_places`](crate::label_places)).
    pub facing: Option<Rotation>,
}

/// A ground symbol: the net at its point is node `0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ground {
    /// Its identity while the schematic is open.
    pub id: ItemId,
    /// Where it is.
    pub at: Point,
}

/// What a probe reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeKind {
    /// The voltage of the net at its point: a wire's end or inside, a pin's end, a
    /// label, a junction or a ground there. It connects nothing: dropped where two wires
    /// cross, it does not join them.
    Voltage {
        /// Where its tip is.
        at: Point,
        /// Which way its tag points from the tip: up as drawn, turned clockwise.
        rotation: Rotation,
    },
    /// The current of a part's pin, drawn at the pin's end. It moves, turns and goes
    /// with its part.
    Current {
        /// The part.
        part: ItemId,
        /// The pin's name in the part's symbol.
        pin: String,
    },
}

/// A probe: shows on the sheet what the circuit does at a net or a pin. It is not in
/// the netlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// Its identity while the schematic is open.
    pub id: ItemId,
    /// What it reads.
    pub kind: ProbeKind,
}

/// A schematic: what is on the sheet, and the simulation to run. Two schematics are
/// equal when they hold the same items with the same ids, whatever ids they would give
/// next.
#[derive(Debug, Clone, Default)]
pub struct Schematic {
    /// The netlist's title line; empty for none (the file's name is used then).
    pub title: String,
    /// The simulation command (`.tran 0 10m`), as written; empty for none yet.
    pub command: String,
    /// Lines written into the netlist after the parts, as written: `.model`, `.param`,
    /// `.include`, `.step`, `.options`, couplings, POLY sources.
    pub directives: Vec<String>,
    /// The parts, in the order they are written.
    pub parts: Vec<Part>,
    /// The wires.
    pub wires: Vec<Wire>,
    /// The junctions.
    pub junctions: Vec<Junction>,
    /// The net labels.
    pub labels: Vec<Label>,
    /// The ground symbols.
    pub grounds: Vec<Ground>,
    /// The probes.
    pub probes: Vec<Probe>,
    /// The titles and notes: they connect nothing.
    pub texts: Vec<SheetText>,
    /// The last id given: the next added item gets the one after it.
    next_id: u64,
}

impl PartialEq for Schematic {
    fn eq(&self, other: &Self) -> bool {
        // Everything but `next_id`.
        self.title == other.title
            && self.command == other.command
            && self.directives == other.directives
            && self.parts == other.parts
            && self.wires == other.wires
            && self.junctions == other.junctions
            && self.labels == other.labels
            && self.grounds == other.grounds
            && self.probes == other.probes
            && self.texts == other.texts
    }
}

/// A reference to one item of a schematic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Item<'a> {
    /// A part.
    Part(&'a Part),
    /// A wire.
    Wire(&'a Wire),
    /// A junction.
    Junction(&'a Junction),
    /// A net label.
    Label(&'a Label),
    /// A ground symbol.
    Ground(&'a Ground),
    /// A probe.
    Probe(&'a Probe),
    /// A title or a note.
    Text(&'a SheetText),
}

impl Schematic {
    /// An empty schematic.
    pub fn new() -> Self {
        Self::default()
    }

    /// The last id given.
    pub(crate) fn last_id(&self) -> u64 {
        self.next_id
    }

    /// Gives no id up to `last` again.
    pub(crate) fn skip_ids_to(&mut self, last: u64) {
        self.next_id = self.next_id.max(last);
    }

    fn take_id(&mut self) -> ItemId {
        self.next_id += 1;
        ItemId(self.next_id)
    }

    /// Adds `part` (its `id` is replaced) and returns its id.
    pub fn add_part(&mut self, mut part: Part) -> ItemId {
        let id = self.take_id();
        part.id = id;
        self.parts.push(part);
        id
    }

    /// Adds a wire from `from` to `to` and returns its id.
    pub fn add_wire(&mut self, from: Point, to: Point) -> ItemId {
        let id = self.take_id();
        self.wires.push(Wire { id, from, to });
        id
    }

    /// Adds a junction at `at` and returns its id.
    pub fn add_junction(&mut self, at: Point) -> ItemId {
        let id = self.take_id();
        self.junctions.push(Junction { id, at });
        id
    }

    /// Adds a net label `name` at `at` and returns its id.
    pub fn add_label(&mut self, name: impl Into<String>, at: Point) -> ItemId {
        self.add_label_facing(name, at, None)
    }

    /// Adds a net label `name` at `at`, drawn towards `facing` (`None`: whichever side is
    /// free), and returns its id.
    pub fn add_label_facing(
        &mut self,
        name: impl Into<String>,
        at: Point,
        facing: Option<Rotation>,
    ) -> ItemId {
        let id = self.take_id();
        self.labels.push(Label {
            id,
            name: name.into(),
            at,
            facing,
        });
        id
    }

    /// Adds a ground symbol at `at` and returns its id.
    pub fn add_ground(&mut self, at: Point) -> ItemId {
        let id = self.take_id();
        self.grounds.push(Ground { id, at });
        id
    }

    /// Adds a voltage probe with its tip at `at`, its tag turned by `rotation`, and
    /// returns its id.
    pub fn add_voltage_probe(&mut self, at: Point, rotation: Rotation) -> ItemId {
        let id = self.take_id();
        self.probes.push(Probe {
            id,
            kind: ProbeKind::Voltage { at, rotation },
        });
        id
    }

    /// Adds a current probe on the pin `pin` of the part `part` and returns its id.
    pub fn add_current_probe(&mut self, part: ItemId, pin: impl Into<String>) -> ItemId {
        let id = self.take_id();
        self.probes.push(Probe {
            id,
            kind: ProbeKind::Current {
                part,
                pin: pin.into(),
            },
        });
        id
    }

    /// Adds a text whose upper left corner is at `at` and returns its id.
    pub fn add_text(&mut self, text: impl Into<String>, at: Point, size: TextSize) -> ItemId {
        let id = self.take_id();
        self.texts.push(SheetText {
            id,
            at,
            text: text.into(),
            size,
        });
        id
    }

    /// The item `id`, if the schematic has it.
    pub fn item(&self, id: ItemId) -> Option<Item<'_>> {
        if let Some(p) = self.parts.iter().find(|p| p.id == id) {
            return Some(Item::Part(p));
        }
        if let Some(w) = self.wires.iter().find(|w| w.id == id) {
            return Some(Item::Wire(w));
        }
        if let Some(j) = self.junctions.iter().find(|j| j.id == id) {
            return Some(Item::Junction(j));
        }
        if let Some(l) = self.labels.iter().find(|l| l.id == id) {
            return Some(Item::Label(l));
        }
        if let Some(g) = self.grounds.iter().find(|g| g.id == id) {
            return Some(Item::Ground(g));
        }
        if let Some(p) = self.probes.iter().find(|p| p.id == id) {
            return Some(Item::Probe(p));
        }
        self.texts.iter().find(|t| t.id == id).map(Item::Text)
    }

    /// Whether the schematic has the item `id`.
    pub fn contains(&self, id: ItemId) -> bool {
        self.item(id).is_some()
    }

    /// The part `id`, if it is one.
    pub fn part(&self, id: ItemId) -> Option<&Part> {
        self.parts.iter().find(|p| p.id == id)
    }

    /// The probe `id`, if it is one.
    pub fn probe(&self, id: ItemId) -> Option<&Probe> {
        self.probes.iter().find(|p| p.id == id)
    }

    /// The probe `id`, to change it.
    pub fn probe_mut(&mut self, id: ItemId) -> Option<&mut Probe> {
        self.probes.iter_mut().find(|p| p.id == id)
    }

    /// The part `id`, to change it.
    pub fn part_mut(&mut self, id: ItemId) -> Option<&mut Part> {
        self.parts.iter_mut().find(|p| p.id == id)
    }

    /// The part named `name` (in any case).
    pub fn part_named(&self, name: &str) -> Option<&Part> {
        self.parts
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Removes the item `id`; whether there was one. A part takes its current probes
    /// with it.
    pub fn remove(&mut self, id: ItemId) -> bool {
        let before = self.len();
        self.parts.retain(|p| p.id != id);
        self.wires.retain(|w| w.id != id);
        self.junctions.retain(|j| j.id != id);
        self.labels.retain(|l| l.id != id);
        self.grounds.retain(|g| g.id != id);
        self.probes.retain(|p| {
            p.id != id && !matches!(p.kind, ProbeKind::Current { part, .. } if part == id)
        });
        self.texts.retain(|t| t.id != id);
        self.len() != before
    }

    /// How many items the sheet has.
    pub fn len(&self) -> usize {
        self.parts.len()
            + self.wires.len()
            + self.junctions.len()
            + self.labels.len()
            + self.grounds.len()
            + self.probes.len()
            + self.texts.len()
    }

    /// Whether the sheet is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether a new part of the kind `kind` named `name` would clash: another part has
    /// that name in any case, or the same [netlist name](Part::netlist_name).
    pub fn name_taken(&self, name: &str, kind: &PartKind) -> bool {
        let netlist = Part::new(name, kind.clone(), Point::new(0, 0)).netlist_name();
        self.parts.iter().any(|p| {
            p.name.eq_ignore_ascii_case(name) || p.netlist_name().eq_ignore_ascii_case(&netlist)
        })
    }

    /// The first free name `<prefix><n>` (n from 1) for a part of the kind `kind`: no
    /// part's name in any case (`R3` after `R1` and `R2`), and no part's
    /// [netlist name](Part::netlist_name) once its own is written (`LED2` when an old
    /// file has `XLED1`).
    pub fn free_name(&self, prefix: &str, kind: &PartKind) -> String {
        (1..)
            .map(|n| format!("{prefix}{n}"))
            .find(|name| !self.name_taken(name, kind))
            .expect("some number is free")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_never_reused() {
        let mut s = Schematic::new();
        let a = s.add_wire(Point::new(0, 0), Point::new(1, 0));
        let b = s.add_part(Part::new(
            "R1",
            PartKind::Element(Element::Resistor),
            Point::new(0, 0),
        ));
        assert_ne!(a, b);
        assert_eq!(s.part(b).unwrap().id, b);
        assert!(s.remove(a));
        assert!(!s.remove(a));
        let c = s.add_ground(Point::new(0, 0));
        assert!(c != a && c != b);
        assert!(matches!(s.item(c), Some(Item::Ground(_))));
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn free_names_skip_any_case() {
        let mut s = Schematic::new();
        let r = PartKind::Element(Element::Resistor);
        s.add_part(Part::new("R1", r.clone(), Point::new(0, 0)));
        s.add_part(Part::new("r2", r, Point::new(0, 0)));
        assert_eq!(
            s.free_name("R", &PartKind::Element(Element::Resistor)),
            "R3"
        );
        assert_eq!(
            s.free_name("C", &PartKind::Element(Element::Capacitor)),
            "C1"
        );
    }

    #[test]
    fn letters_name_elements() {
        for e in Element::ALL {
            assert_eq!(Element::from_letter(&e.letter().to_string()), Some(e));
            assert_eq!(
                Element::from_letter(&e.letter().to_ascii_lowercase().to_string()),
                Some(e)
            );
        }
        assert_eq!(Element::from_letter("X"), None);
        assert_eq!(Element::from_letter("RR"), None);
        assert_eq!(Element::from_letter(""), None);
    }
}
