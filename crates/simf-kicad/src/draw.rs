//! Draws the SimF schematic of a plan, and checks that it connects what KiCad's file does.
//!
//! The drawing keeps KiCad's wires. A part whose pins line up with KiCad's goes in the same
//! place, joined by short wires. Any other goes to the nearest free place, joined by labels.
//! Then SimF's own nets are compared with KiCad's, pin by pin. A net that came out joined with
//! another is drawn again with labels only; if that does not help, there is no import.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use simf_schematic::{
    Catalog, Element, ItemId, MAX_COORDINATE, Part, PartKind, Point, Rotation, Schematic,
    SymbolPin, connect, strictly_inside, valid_net_name,
};

use crate::KicadError;
use crate::nets::{Design, Nets};
use crate::plan::{Plan, Planned};
use crate::sheet::{At, GRID};

/// The longest wire put between a pin of KiCad's and the same pin of SimF's part.
const LONGEST_STUB: i64 = 6;

/// Room between two sheets drawn side by side.
const BETWEEN_SHEETS: i32 = 12;

/// Room for a label beside a pin.
const LABEL_ROOM: i32 = 7;

/// How often a drawing is made again for the nets it joins, before every net gets labels.
const MOST_DRAWINGS: usize = 10;

/// How many areas may be looked at in search of free places, in one drawing: about a second.
/// After that, parts go under the drawing.
const MOST_LOOKS: usize = 200_000_000;

const TURNS: [Rotation; 4] = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];

/// A rectangle of the sheet, its edges included.
#[derive(Debug, Clone, Copy)]
struct Area {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Area {
    fn of(points: impl IntoIterator<Item = Point>) -> Option<Area> {
        let mut points = points.into_iter();
        let p = points.next()?;
        let first = Area {
            x0: p.x,
            y0: p.y,
            x1: p.x,
            y1: p.y,
        };
        Some(points.fold(first, |a, p| Area {
            x0: a.x0.min(p.x),
            y0: a.y0.min(p.y),
            x1: a.x1.max(p.x),
            y1: a.y1.max(p.y),
        }))
    }

    fn moved(self, by: Point) -> Area {
        Area {
            x0: self.x0 + by.x,
            y0: self.y0 + by.y,
            x1: self.x1 + by.x,
            y1: self.y1 + by.y,
        }
    }

    fn meets(&self, other: &Area) -> bool {
        self.x0 <= other.x1 && other.x0 <= self.x1 && self.y0 <= other.y1 && other.y0 <= self.y1
    }
}

/// Where a part goes.
#[derive(Debug, Clone, Copy)]
struct Place {
    at: Point,
    turn: Rotation,
    mirror: bool,
}

pub(crate) struct Artist<'a> {
    design: &'a Design,
    nets: &'a Nets,
    catalog: &'a Catalog,
    plan: &'a Plan,
    /// How far right each sheet is moved.
    offsets: Vec<i32>,
    /// The nets with a pin of a part of SimF's.
    used: BTreeSet<usize>,
    /// The nets that join nothing: one pin, no wire and no name.
    alone: Vec<bool>,
    /// How many symbols each net joins.
    symbols: Vec<usize>,
    /// What SimF calls each net that needs a name.
    names: Vec<String>,
}

fn grid(v: i64) -> i32 {
    // A sheet is at most some 80,000 steps wide: see `sheet::number`.
    (v + GRID / 2).div_euclid(GRID) as i32
}

impl<'a> Artist<'a> {
    pub fn new(
        design: &'a Design,
        nets: &'a Nets,
        catalog: &'a Catalog,
        plan: &'a Plan,
    ) -> Artist<'a> {
        let mut offsets = Vec::new();
        let mut right = 0i32;
        for i in 0..design.instances.len() {
            let sheet = design.sheet(i);
            let xs = || {
                let wires = sheet.wires.iter().flat_map(|&(a, b)| [a.x, b.x]);
                wires
                    .chain(sheet.symbols.iter().map(|s| s.at.x))
                    .chain(sheet.labels.iter().map(|l| l.at.x))
                    .map(grid)
            };
            let (low, high) = (xs().min().unwrap_or(0), xs().max().unwrap_or(0));
            let offset = if i == 0 { 0 } else { right - low };
            offsets.push(offset);
            right = high + offset + BETWEEN_SHEETS;
        }
        let used: BTreeSet<usize> = plan
            .parts
            .iter()
            .flat_map(|p| p.pins.iter().map(|(k, _)| nets.pins[*k].net))
            .collect();
        let mut pins = vec![0; nets.nets.len()];
        for pin in &nets.pins {
            pins[pin.net] += 1;
        }
        let alone = nets
            .nets
            .iter()
            .zip(&pins)
            .map(|(net, &pins)| pins < 2 && net.names.is_empty() && net.wires.is_empty())
            .collect();
        let mut artist = Artist {
            design,
            nets,
            catalog,
            plan,
            offsets,
            used,
            alone,
            symbols: nets.symbols(),
            names: Vec::new(),
        };
        artist.names = artist.name_nets();
        artist
    }

    /// A name for each net, all different in any case.
    fn name_nets(&self) -> Vec<String> {
        let mut first_pin: HashMap<usize, String> = HashMap::new();
        for part in &self.plan.parts {
            for (k, pin) in &part.pins {
                first_pin
                    .entry(self.nets.pins[*k].net)
                    .or_insert_with(|| format!("{}_{pin}", part.name));
            }
        }
        let mut taken: HashSet<String> = HashSet::from(["0".to_string()]);
        // The numbers tried for a name, not to begin again for each of thousands.
        let mut tried: HashMap<String, usize> = HashMap::new();
        let mut names = vec![String::new(); self.nets.nets.len()];
        // The nets with a name of their own choose first.
        for named in [true, false] {
            for (k, net) in self.nets.nets.iter().enumerate() {
                if net.names.is_empty() == named {
                    continue;
                }
                let name = match net.names.first() {
                    Some(name) => net_name(name.text()),
                    None => first_pin.get(&k).cloned().unwrap_or_default(),
                };
                let base = if valid_net_name(&name) {
                    name
                } else {
                    "net".into()
                };
                let last = tried.entry(base.to_ascii_lowercase()).or_default();
                names[k] = loop {
                    *last += 1;
                    let name = match *last {
                        1 => base.clone(),
                        n => format!("{base}_{n}"),
                    };
                    if !taken.contains(&name.to_ascii_lowercase()) {
                        break name;
                    }
                };
                taken.insert(names[k].to_ascii_lowercase());
            }
        }
        names
    }

    /// Where a point of a sheet is on SimF's.
    fn point(&self, instance: usize, at: At) -> Point {
        Point::new(grid(at.x) + self.offsets[instance], grid(at.y))
    }

    fn pin_point(&self, k: usize) -> Point {
        let pin = &self.nets.pins[k];
        self.point(pin.instance, pin.at)
    }

    /// The drawing, once it connects what KiCad's file does.
    pub fn draw(&self) -> Result<Schematic, KicadError> {
        let mut by_labels = BTreeSet::new();
        // Each turn draws at least one more net with labels only.
        for turn in 1.. {
            let sheet = Sheet::draw(self, &by_labels)?;
            let joined = sheet.joined_wrongly(self)?;
            if joined.is_empty() {
                return Ok(sheet.schematic);
            }
            let before = by_labels.len();
            by_labels.extend(joined.iter().copied());
            if turn == MOST_DRAWINGS {
                by_labels.extend(&self.used);
            }
            if by_labels.len() == before {
                let names: Vec<&str> = joined.iter().map(|&n| self.names[n].as_str()).collect();
                return Err(KicadError::at(
                    0,
                    format!(
                        "SimF could not draw it without joining the nets {}, which are apart in \
                         KiCad's file: nothing was imported",
                        names.join(", ")
                    ),
                ));
            }
        }
        unreachable!("each turn adds a net")
    }
}

/// KiCad's name for a net, as SimF can write it: `~{RESET}` is `RESET_n`.
fn net_name(name: &str) -> String {
    let mut plain = String::new();
    let mut rest = name;
    while let Some((before, after)) = rest.split_once("~{") {
        let Some((over, next)) = after.split_once('}') else {
            break;
        };
        plain.push_str(before);
        plain.push_str(over);
        plain.push_str("_n");
        rest = next;
    }
    plain.push_str(rest);
    plain
        .chars()
        .map(|c| {
            if c.is_whitespace() || "()=,\";{}'".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// A part on the sheet: its pins there, and KiCad's net of each.
struct Drawn {
    id: ItemId,
    pins: Vec<SymbolPin>,
    nets: Vec<Option<usize>>,
}

/// One attempt at the drawing.
struct Sheet {
    schematic: Schematic,
    parts: Vec<Drawn>,
    taken: Vec<Area>,
    /// The points that have a label or a ground already.
    marked: HashSet<(Point, usize)>,
    /// How many areas were looked at.
    looks: Cell<usize>,
    /// The numbers tried for the names of parts, by their letters.
    tried: HashMap<String, usize>,
}

impl Sheet {
    fn draw(artist: &Artist, by_labels: &BTreeSet<usize>) -> Result<Sheet, KicadError> {
        let mut sheet = Sheet {
            schematic: Schematic::new(),
            parts: Vec::new(),
            taken: Vec::new(),
            marked: HashSet::new(),
            looks: Cell::new(0),
            tried: HashMap::new(),
        };
        let parts = &artist.plan.parts;
        let places: Vec<Option<Place>> = parts.iter().map(|p| in_place(artist, p)).collect();
        for (net, item) in artist.nets.nets.iter().enumerate() {
            if !artist.used.contains(&net) || by_labels.contains(&net) {
                continue;
            }
            for &(i, w) in &item.wires {
                let (a, b) = artist.design.sheet(i).wires[w];
                sheet.wire(artist.point(i, a), artist.point(i, b));
            }
        }
        sheet.junctions(artist);
        for (part, place) in parts.iter().zip(&places) {
            if let Some(place) = place {
                sheet.part_in_place(artist, part, *place, by_labels)?;
            }
        }
        sheet.marks(artist, by_labels);
        for (part, place) in parts.iter().zip(&places) {
            if place.is_none() {
                sheet.part_elsewhere(artist, part, by_labels)?;
            }
        }
        sheet.sources(artist)?;
        sheet.join_the_rest(artist);
        sheet.schematic.command.clone_from(&artist.plan.command);
        sheet
            .schematic
            .directives
            .clone_from(&artist.plan.directives);
        let far = |a: &Area| {
            [a.x0, a.y0, a.x1, a.y1]
                .iter()
                .any(|v| v.abs() > MAX_COORDINATE - 1000)
        };
        if sheet.taken.iter().any(far) {
            return Err(KicadError::at(0, "the drawing is larger than a SimF sheet"));
        }
        Ok(sheet)
    }

    fn wire(&mut self, a: Point, b: Point) {
        if a != b {
            self.schematic.add_wire(a, b);
            self.taken.extend(Area::of([a, b]));
        }
    }

    /// Dots where two wires cross and are joined.
    fn junctions(&mut self, artist: &Artist) {
        for i in 0..artist.design.instances.len() {
            for &at in &artist.design.sheet(i).junctions {
                let at = artist.point(i, at);
                let wires = &self.schematic.wires;
                let through = |w: &&simf_schematic::Wire| strictly_inside(at, w.from, w.to);
                if wires.iter().filter(through).count() > 1 {
                    self.schematic.add_junction(at);
                }
            }
        }
    }

    /// Names the net at a point: a ground symbol for node 0.
    fn mark(&mut self, artist: &Artist, at: Point, net: usize) {
        if !self.marked.insert((at, net)) {
            return;
        }
        if artist.plan.ground == Some(net) {
            self.schematic.add_ground(at);
            let (left, right) = (Point::new(at.x - 1, at.y), Point::new(at.x + 1, at.y + 2));
            self.taken.extend(Area::of([left, right]));
        } else {
            let name = artist.names[net].clone();
            // Which way it is written is chosen when it is drawn.
            let long = 3 + name.chars().count() as i32 / 2;
            let (left, right) = (
                Point::new(at.x - long, at.y - 1),
                Point::new(at.x + long, at.y + 1),
            );
            self.taken.extend(Area::of([left, right]));
            self.schematic.add_label(name, at);
        }
    }

    /// KiCad's labels, supply symbols and sheet pins, but for those on nothing that is drawn:
    /// the pins of a part that goes elsewhere.
    fn marks(&mut self, artist: &Artist, by_labels: &BTreeSet<usize>) {
        for mark in &artist.nets.marks {
            if !artist.used.contains(&mark.net) || by_labels.contains(&mark.net) {
                continue;
            }
            let at = artist.point(mark.instance, mark.at);
            let on = |w: &simf_schematic::Wire| {
                at == w.from || at == w.to || strictly_inside(at, w.from, w.to)
            };
            let pins = || self.parts.iter().flat_map(|d| &d.pins);
            if self.schematic.wires.iter().any(on) || pins().any(|p| p.at == at) {
                self.mark(artist, at, mark.net);
            }
        }
    }

    /// Adds a part and remembers its pins and their nets.
    fn add(
        &mut self,
        artist: &Artist,
        planned: &Planned,
        place: Place,
    ) -> Result<usize, KicadError> {
        let mut part = part_at(planned, place);
        if self.schematic.name_taken(&part.name, &part.kind) || part.name.ends_with('_') {
            let letters = part
                .name
                .trim_end_matches(|c: char| !c.is_ascii_alphabetic());
            let prefix = if letters.is_empty() { "X" } else { letters };
            let last = self.tried.entry(prefix.to_string()).or_default();
            part.name = loop {
                *last += 1;
                let name = format!("{prefix}{last}");
                if !self.schematic.name_taken(&name, &part.kind) {
                    break name;
                }
            };
        }
        let fail = |e: String| KicadError::at(0, format!("{}: {e}", planned.name));
        let pins = artist.catalog.pins(&part).map_err(fail)?;
        let net_of = |own: &SymbolPin| {
            let of_pin = planned
                .pins
                .iter()
                .filter(|(_, n)| n.eq_ignore_ascii_case(&own.name))
                .map(|(k, _)| artist.nets.pins[*k].net);
            // Of several pins that are one in SimF, the one that is wired.
            of_pin.max_by_key(|&n| artist.symbols[n])
        };
        let nets = pins.iter().map(net_of).collect();
        let (a, b) = artist.catalog.symbol(&part.kind).map_err(fail)?.body;
        let corners = [a, b].map(|p| simf_schematic::place(p, part.at, part.rotation, part.mirror));
        self.taken.extend(Area::of(corners));
        let id = self.schematic.add_part(part);
        self.parts.push(Drawn { id, pins, nets });
        Ok(self.parts.len() - 1)
    }

    fn part_in_place(
        &mut self,
        artist: &Artist,
        planned: &Planned,
        place: Place,
        by_labels: &BTreeSet<usize>,
    ) -> Result<(), KicadError> {
        let index = self.add(artist, planned, place)?;
        let pins = self.parts[index].pins.clone();
        for pin in &pins {
            for (k, _) in planned.pins.iter().filter(|(_, own)| *own == pin.name) {
                let net = artist.nets.pins[*k].net;
                if is_mosfet(planned) && pin.name == "b" {
                    // The bulk, joined to the source beside it.
                    let at = |name: &str| pins.iter().find(|p| p.name == name).map(|p| p.at);
                    let (Some(source), Some(drain)) = (at("s"), at("d")) else {
                        continue;
                    };
                    let corner = if source.x == drain.x {
                        Point::new(pin.at.x, source.y)
                    } else {
                        Point::new(source.x, pin.at.y)
                    };
                    self.wire(pin.at, corner);
                    self.wire(corner, source);
                } else if by_labels.contains(&net) {
                    self.mark(artist, pin.at, net);
                } else if !artist.alone[net] {
                    self.wire(artist.pin_point(*k), pin.at);
                }
            }
        }
        Ok(())
    }

    /// Puts a part at the nearest free place and joins its pins by labels.
    fn part_elsewhere(
        &mut self,
        artist: &Artist,
        planned: &Planned,
        by_labels: &BTreeSet<usize>,
    ) -> Result<(), KicadError> {
        // Near its own unit, if other pins are another's.
        let unit = |k: usize| (artist.nets.pins[k].instance, artist.nets.pins[k].symbol);
        let first = planned.pins.first().map(|p| unit(p.0));
        let own = planned.pins.iter().map(|p| p.0);
        let own = own
            .filter(|&k| Some(unit(k)) == first)
            .map(|k| artist.pin_point(k));
        let around = Area::of(own).unwrap_or(Area {
            x0: 0,
            y0: 0,
            x1: 0,
            y1: 0,
        });
        let centre = Point::new(
            i32::midpoint(around.x0, around.x1),
            i32::midpoint(around.y0, around.y1),
        );
        let place = self.free_place(artist, planned, centre)?;
        let index = self.add(artist, planned, place)?;
        let drawn = &self.parts[index];
        let ends: Vec<(Point, usize)> = drawn
            .pins
            .iter()
            .zip(&drawn.nets)
            .filter_map(|(p, n)| Some((p.at, (*n)?)))
            .filter(|&(_, n)| !artist.alone[n])
            .collect();
        for (at, net) in ends {
            self.mark(artist, at, net);
        }
        // Where KiCad's pin was, its wires end: they need the name too.
        for (k, _) in &planned.pins {
            let (at, net) = (artist.pin_point(*k), artist.nets.pins[*k].net);
            let mut wires = self.schematic.wires.iter();
            if wires.any(|w| w.from == at || w.to == at) && !by_labels.contains(&net) {
                self.mark(artist, at, net);
            }
        }
        Ok(())
    }

    /// The free place nearest to `centre` for a part and the labels of its pins.
    fn free_place(
        &self,
        artist: &Artist,
        planned: &Planned,
        centre: Point,
    ) -> Result<Place, KicadError> {
        let upright = Place {
            at: Point::new(0, 0),
            turn: Rotation::R0,
            mirror: false,
        };
        let fail = |e: String| KicadError::at(0, format!("{}: {e}", planned.name));
        let part = part_at(planned, upright);
        let symbol = artist.catalog.symbol(&part.kind).map_err(fail)?;
        let pins = artist.catalog.pins(&part).map_err(fail)?;
        let body = [symbol.body.0, symbol.body.1];
        let own = Area::of(body.into_iter().chain(pins.iter().map(|p| p.at)))
            .expect("a body has two corners");
        let side = |labels: bool| if labels { LABEL_ROOM } else { 1 };
        let room = Area {
            x0: own.x0 - side(pins.iter().any(|p| p.at.x == own.x0)),
            y0: own.y0 - side(pins.iter().any(|p| p.at.y == own.y0)),
            x1: own.x1 + side(pins.iter().any(|p| p.at.x == own.x1)),
            y1: own.y1 + side(pins.iter().any(|p| p.at.y == own.y1)),
        };
        let from = Point::new(
            centre.x - i32::midpoint(own.x0, own.x1),
            centre.y - i32::midpoint(own.y0, own.y1),
        );
        // In growing squares round the centre.
        for ring in 0..80 {
            if self.looks.get() > MOST_LOOKS {
                break;
            }
            let far = ring * 3;
            for step in -ring..=ring {
                let near = step * 3;
                for (dx, dy) in [(near, -far), (far, near), (-near, far), (-far, -near)] {
                    let at = Point::new(from.x + dx, from.y + dy);
                    let area = room.moved(at);
                    let meets = self.taken.iter().position(|t| t.meets(&area));
                    let looked = meets.unwrap_or(self.taken.len());
                    self.looks.set(self.looks.get() + looked);
                    if meets.is_none() {
                        return Ok(Place { at, ..upright });
                    }
                }
            }
        }
        let below = self.taken.iter().map(|a| a.y1).max().unwrap_or(0);
        Ok(Place {
            at: Point::new(from.x, below + 2 - room.y0),
            ..upright
        })
    }

    /// The voltage sources of the supplies, under the drawing.
    fn sources(&mut self, artist: &Artist) -> Result<(), KicadError> {
        let corners = |a: &Area| [Point::new(a.x0, a.y0), Point::new(a.x1, a.y1)];
        let Some(all) = Area::of(self.taken.iter().flat_map(corners)) else {
            return Ok(());
        };
        let below = Point::new(all.x0 + 4, all.y1 + 6);
        for source in &artist.plan.sources {
            let kind = PartKind::Element(Element::VoltageSource);
            let planned = Planned {
                name: self.schematic.free_name("V", &kind),
                kind,
                value: source.volts.to_string(),
                parameters: Vec::new(),
                pins: Vec::new(),
            };
            let place = self.free_place(artist, &planned, below)?;
            let index = self.add(artist, &planned, place)?;
            let ends = [Some(source.net), artist.plan.ground];
            for (k, net) in ends.into_iter().enumerate() {
                let at = self.parts[index].pins[k].at;
                self.parts[index].nets[k] = net;
                if let Some(net) = net {
                    self.mark(artist, at, net);
                }
            }
        }
        Ok(())
    }

    fn pins(&self) -> Vec<(ItemId, Vec<SymbolPin>)> {
        self.parts.iter().map(|d| (d.id, d.pins.clone())).collect()
    }

    /// Labels on the pieces of a net that the wires leave apart.
    fn join_the_rest(&mut self, artist: &Artist) {
        let found = connect(&self.schematic, &self.pins());
        // For each net of KiCad's: SimF's nets, each with its first pin.
        let mut pieces: BTreeMap<usize, BTreeMap<String, Point>> = BTreeMap::new();
        for part in &self.parts {
            for (k, net) in part.nets.iter().enumerate() {
                if let (Some(net), Some(own)) = (net, found.connectivity.pin_net((part.id, k))) {
                    pieces
                        .entry(*net)
                        .or_default()
                        .entry(own.name.clone())
                        .or_insert(part.pins[k].at);
                }
            }
        }
        for (net, pieces) in pieces {
            let ground = artist.plan.ground == Some(net);
            if pieces.len() < 2 && !ground {
                continue;
            }
            let wanted = if ground { "0" } else { &artist.names[net] };
            for (name, at) in pieces {
                if !name.eq_ignore_ascii_case(wanted) {
                    self.mark(artist, at, net);
                }
            }
        }
    }

    /// KiCad's nets that this drawing joins with another. An error if it leaves one apart.
    fn joined_wrongly(&self, artist: &Artist) -> Result<BTreeSet<usize>, KicadError> {
        let found = connect(&self.schematic, &self.pins());
        let mut theirs: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
        let mut ours: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::new();
        // Pins that are on nothing in KiCad's file.
        let mut free: Vec<&str> = Vec::new();
        for part in &self.parts {
            for (k, net) in part.nets.iter().enumerate() {
                let Some(own) = found.connectivity.pin_net((part.id, k)) else {
                    continue;
                };
                match net {
                    Some(net) => {
                        theirs.entry(&own.name).or_default().insert(*net);
                        ours.entry(*net).or_default().insert(&own.name);
                    }
                    None => free.push(&own.name),
                }
            }
        }
        let mut wrong: BTreeSet<usize> = BTreeSet::new();
        for own in free {
            wrong.extend(theirs.get(own).into_iter().flatten());
        }
        wrong.extend(theirs.values().filter(|n| n.len() > 1).flatten());
        if let Some(at_zero) = theirs.get("0") {
            wrong.extend(at_zero.iter().filter(|&&n| Some(n) != artist.plan.ground));
        }
        if !wrong.is_empty() {
            return Ok(wrong);
        }
        if let Some((&net, _)) = ours.iter().find(|(_, names)| names.len() > 1) {
            return Err(KicadError::at(
                0,
                format!(
                    "SimF could not draw the net `{}` in one piece: nothing was imported",
                    artist.names[net]
                ),
            ));
        }
        match found.errors.first() {
            Some(problem) => Err(KicadError::at(0, problem.message.clone())),
            None => Ok(wrong),
        }
    }
}

fn is_mosfet(planned: &Planned) -> bool {
    planned.kind == PartKind::Element(Element::Mosfet)
}

fn part_at(planned: &Planned, place: Place) -> Part {
    let mut part = Part::new(planned.name.clone(), planned.kind.clone(), place.at)
        .with_value(planned.value.clone())
        .turned(place.turn, place.mirror);
    for (name, value) in &planned.parameters {
        part = part.with_parameter(name, value);
    }
    part
}

/// The place where every pin of the part is on KiCad's own, or straight across from it.
fn in_place(artist: &Artist, planned: &Planned) -> Option<Place> {
    // Several units of a chip are not in one place, and a board's pins never line up.
    let symbol = |k: usize| (artist.nets.pins[k].instance, artist.nets.pins[k].symbol);
    let first = symbol(planned.pins.first()?.0);
    if planned.pins.len() > 8 || planned.pins.iter().any(|&(k, _)| symbol(k) != first) {
        return None;
    }
    let wanted: Vec<(Point, &str)> = planned
        .pins
        .iter()
        .filter(|(_, own)| !(is_mosfet(planned) && own == "b"))
        .map(|(k, own)| (artist.pin_point(*k), own.as_str()))
        .collect();
    let mut best: Option<(i64, Place)> = None;
    for mirror in [false, true] {
        for turn in TURNS {
            let zero = Place {
                at: Point::new(0, 0),
                turn,
                mirror,
            };
            let pins = artist.catalog.pins(&part_at(planned, zero)).ok()?;
            let pairs: Vec<(Point, Point)> = wanted
                .iter()
                .map(|&(at, own)| {
                    let pin = pins.iter().find(|p| p.name.eq_ignore_ascii_case(own))?;
                    Some((at, pin.at))
                })
                .collect::<Option<_>>()?;
            let shifts = |of: fn(&Point) -> i32| -> Vec<i32> {
                let mut all: Vec<i32> = pairs.iter().map(|(a, p)| of(a) - of(p)).collect();
                all.push(all.iter().sum::<i32>().div_euclid(all.len() as i32));
                all.sort_unstable();
                all.dedup();
                all
            };
            for x in shifts(|p| p.x) {
                for y in shifts(|p| p.y) {
                    let mut cost = 0;
                    let fits = pairs.iter().all(|(a, p)| {
                        let dx = i64::from(a.x - p.x - x);
                        let dy = i64::from(a.y - p.y - y);
                        cost += dx * dx + dy * dy;
                        (dx == 0 || dy == 0) && dx.abs() + dy.abs() <= LONGEST_STUB
                    });
                    if fits && best.is_none_or(|(c, _)| cost < c) {
                        let at = Point::new(x, y);
                        best = Some((cost, Place { at, turn, mirror }));
                    }
                }
            }
        }
    }
    best.map(|(_, place)| place)
}
