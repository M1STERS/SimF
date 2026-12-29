//! Editing a schematic: what lies under a point or inside a box, placing parts and
//! drawing wires, and moving, turning, mirroring, deleting, copying and pasting items.
//!
//! Each function changes a [`Schematic`]; the GUI calls one inside
//! [`Document::change`](crate::Document::change), which makes it one undo step.
//! Everything stays on the grid.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::document::{Element, ItemId, Part, PartKind, ProbeKind, Schematic};
use crate::file::FileError;
use crate::geometry::{MAX_COORDINATE, Point, Rotation, place, strictly_inside};
use crate::label::label_places;
use crate::probe::drawn_place;
use crate::symbol::Catalog;

/// A box on the sheet, in grid units: its two corners.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Area {
    pub(crate) low: [f32; 2],
    pub(crate) high: [f32; 2],
}

impl Area {
    pub(crate) fn new(a: [f32; 2], b: [f32; 2]) -> Self {
        Self {
            low: [a[0].min(b[0]), a[1].min(b[1])],
            high: [a[0].max(b[0]), a[1].max(b[1])],
        }
    }

    fn of_point(p: Point) -> Self {
        let p = [p.x as f32, p.y as f32];
        Self { low: p, high: p }
    }

    /// The box round both.
    pub(crate) fn with(self, other: Area) -> Self {
        let (low, high) = (|a: f32, b: f32| a.min(b), |a: f32, b: f32| a.max(b));
        Self {
            low: [
                low(self.low[0], other.low[0]),
                low(self.low[1], other.low[1]),
            ],
            high: [
                high(self.high[0], other.high[0]),
                high(self.high[1], other.high[1]),
            ],
        }
    }

    /// Whether they share more than an edge.
    pub(crate) fn meets(self, other: Area) -> bool {
        (0..2).all(|k| self.low[k].max(other.low[k]) < self.high[k].min(other.high[k]))
    }

    pub(crate) fn grown(self, by: f32) -> Self {
        Self {
            low: [self.low[0] - by, self.low[1] - by],
            high: [self.high[0] + by, self.high[1] + by],
        }
    }

    pub(crate) fn contains(self, p: [f32; 2]) -> bool {
        (self.low[0]..=self.high[0]).contains(&p[0]) && (self.low[1]..=self.high[1]).contains(&p[1])
    }

    fn holds(self, other: Area) -> bool {
        self.contains(other.low) && self.contains(other.high)
    }
}

pub(crate) fn float(p: Point) -> [f32; 2] {
    [p.x as f32, p.y as f32]
}

/// The box a part is clicked in: its symbol's body, placed; a box of one grid unit
/// round its position when its symbol is unknown.
pub(crate) fn part_area(catalog: &Catalog, part: &Part) -> Area {
    match catalog.symbol(&part.kind) {
        Ok(symbol) => Area::new(
            float(place(symbol.body.0, part.at, part.rotation, part.mirror)),
            float(place(symbol.body.1, part.at, part.rotation, part.mirror)),
        ),
        Err(_) => Area::of_point(part.at).grown(1.0),
    }
}

/// The box of a ground symbol at `at`.
pub(crate) fn ground_area(catalog: &Catalog, at: Point) -> Area {
    match catalog.ground() {
        Ok(symbol) => Area::new(
            float(place(symbol.body.0, at, Rotation::R0, false)),
            float(place(symbol.body.1, at, Rotation::R0, false)),
        ),
        Err(_) => Area::of_point(at),
    }
}

/// Whether the segment from `a` to `b`, horizontal or vertical, passes through the
/// inside of `area` (not only along or up to its edge).
pub(crate) fn through(area: Area, a: Point, b: Point) -> bool {
    let ([x0, y0], [x1, y1]) = (float(a), float(b));
    let (x0, x1) = (x0.min(x1), x0.max(x1));
    let (y0, y1) = (y0.min(y1), y0.max(y1));
    let across = |lo: f32, hi: f32, low: f32, high: f32| lo.max(low) < hi.min(high);
    let within = |v: f32, low: f32, high: f32| low < v && v < high;
    if x0 == x1 {
        within(x0, area.low[0], area.high[0]) && across(y0, y1, area.low[1], area.high[1])
    } else if y0 == y1 {
        within(y0, area.low[1], area.high[1]) && across(x0, x1, area.low[0], area.high[0])
    } else {
        false
    }
}

/// The distance from `p` to the segment from `a` to `b`, in grid units.
fn distance_to_segment(p: [f32; 2], a: Point, b: Point) -> f32 {
    distance_to_segment_f(p, float(a), float(b))
}

/// [`distance_to_segment`] between points off the grid.
fn distance_to_segment_f(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let length2 = d[0] * d[0] + d[1] * d[1];
    let t = if length2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / length2).clamp(0.0, 1.0)
    };
    let q = [a[0] + t * d[0], a[1] + t * d[1]];
    ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt()
}

/// The item under the point `at` of the sheet (grid units, fractions allowed), within
/// `tolerance` grid units, if any. Probes come first (their tags and stems are drawn
/// over everything), then the small things (junctions, labels, grounds), then a part
/// whose body holds the point, then a wire, then a part whose body is within
/// `tolerance`, and last a text. Among items of one kind, the one drawn last (on top) wins. A probe's
/// tag counts as [`PROBE_TAG_WIDTH`](crate::PROBE_TAG_WIDTH) wide: [`hit_drawn`] takes
/// the boxes tags were drawn in.
pub fn hit(
    schematic: &Schematic,
    catalog: &Catalog,
    at: [f32; 2],
    tolerance: f32,
) -> Option<ItemId> {
    hit_drawn(schematic, catalog, at, tolerance, &TagBoxes::new())
}

/// Where probes' tags were drawn: each probe's tag box, two corners in grid units of
/// the sheet. A tag's size follows its text and the zoom, which the sheet does not know.
pub type TagBoxes = HashMap<ItemId, ([f32; 2], [f32; 2])>;

/// The item under the point `at` as [`hit`] finds it, a probe's tag taken by the box it
/// was drawn in (`drawn`), when it was drawn.
pub fn hit_drawn(
    schematic: &Schematic,
    catalog: &Catalog,
    at: [f32; 2],
    tolerance: f32,
    drawn: &TagBoxes,
) -> Option<ItemId> {
    if let Some(p) = schematic.probes.iter().rev().find(|p| {
        drawn_place(schematic, catalog, p).is_some_and(|place| {
            let (low, high) = drawn
                .get(&p.id)
                .copied()
                .unwrap_or_else(|| place.tag_box(crate::probe::PROBE_TAG_WIDTH));
            Area::new(low, high).grown(tolerance).contains(at)
                || distance_to_segment_f(at, place.tip, place.anchor()) <= tolerance
        })
    }) {
        return Some(p.id);
    }
    if let Some(j) = schematic
        .junctions
        .iter()
        .rev()
        .find(|j| Area::of_point(j.at).grown(tolerance).contains(at))
    {
        return Some(j.id);
    }
    let places = label_places(schematic, catalog);
    if let Some(l) = schematic
        .labels
        .iter()
        .rev()
        .find(|l| places[&l.id].contains(at, tolerance))
    {
        return Some(l.id);
    }
    if let Some(g) = schematic
        .grounds
        .iter()
        .rev()
        .find(|g| ground_area(catalog, g.at).grown(tolerance).contains(at))
    {
        return Some(g.id);
    }
    if let Some(p) = schematic
        .parts
        .iter()
        .rev()
        .find(|p| part_area(catalog, p).contains(at))
    {
        return Some(p.id);
    }
    if let Some(w) = schematic
        .wires
        .iter()
        .rev()
        .find(|w| distance_to_segment(at, w.from, w.to) <= tolerance)
    {
        return Some(w.id);
    }
    if let Some(p) = schematic
        .parts
        .iter()
        .rev()
        .find(|p| part_area(catalog, p).grown(tolerance).contains(at))
    {
        return Some(p.id);
    }
    // A text lies under everything: what is drawn over it is what is meant.
    schematic
        .texts
        .iter()
        .rev()
        .find(|t| t.area().contains(at))
        .map(|t| t.id)
}

/// The items lying entirely inside the box with corners `a` and `b` (grid units), in
/// the order of the schematic's lists.
pub fn items_in(schematic: &Schematic, catalog: &Catalog, a: [f32; 2], b: [f32; 2]) -> Vec<ItemId> {
    let area = Area::new(a, b);
    let places = label_places(schematic, catalog);
    let mut found = Vec::new();
    found.extend(
        schematic
            .parts
            .iter()
            .filter(|p| area.holds(part_area(catalog, p)))
            .map(|p| p.id),
    );
    found.extend(
        schematic
            .wires
            .iter()
            .filter(|w| area.contains(float(w.from)) && area.contains(float(w.to)))
            .map(|w| w.id),
    );
    found.extend(
        schematic
            .junctions
            .iter()
            .filter(|j| area.contains(float(j.at)))
            .map(|j| j.id),
    );
    found.extend(
        schematic
            .labels
            .iter()
            .filter(|l| {
                let (low, high) = places[&l.id].area();
                area.holds(Area { low, high })
            })
            .map(|l| l.id),
    );
    found.extend(
        schematic
            .grounds
            .iter()
            .filter(|g| area.holds(ground_area(catalog, g.at)))
            .map(|g| g.id),
    );
    found.extend(
        schematic
            .probes
            .iter()
            .filter(|p| {
                drawn_place(schematic, catalog, p).is_some_and(|place| area.holds(place.area()))
            })
            .map(|p| p.id),
    );
    found.extend(
        schematic
            .texts
            .iter()
            .filter(|t| area.holds(t.area()))
            .map(|t| t.id),
    );
    found
}

/// The grid points of the item `id` that matter for its place: a part's position and
/// its body's corners, a wire's ends, the point of a junction, label, ground or voltage
/// probe (and a ground's body's corners), a text's corners. A current probe has none: it is where its
/// part is.
fn item_points(schematic: &Schematic, catalog: &Catalog, id: ItemId) -> Vec<Point> {
    use crate::document::Item;
    match schematic.item(id) {
        Some(Item::Part(part)) => {
            let mut points = vec![part.at];
            if let Ok(symbol) = catalog.symbol(&part.kind) {
                points.push(place(symbol.body.0, part.at, part.rotation, part.mirror));
                points.push(place(symbol.body.1, part.at, part.rotation, part.mirror));
            }
            points
        }
        Some(Item::Wire(w)) => vec![w.from, w.to],
        Some(Item::Junction(j)) => vec![j.at],
        Some(Item::Label(l)) => vec![l.at],
        Some(Item::Ground(g)) => {
            let mut points = vec![g.at];
            if let Ok(symbol) = catalog.ground() {
                points.push(place(symbol.body.0, g.at, Rotation::R0, false));
                points.push(place(symbol.body.1, g.at, Rotation::R0, false));
            }
            points
        }
        Some(Item::Probe(p)) => match p.kind {
            ProbeKind::Voltage { at, .. } => vec![at],
            ProbeKind::Current { .. } => Vec::new(),
        },
        Some(Item::Text(t)) => vec![t.at, t.end()],
        None => Vec::new(),
    }
}

/// Every item's id, in the order of the schematic's lists.
pub fn all_items(schematic: &Schematic) -> Vec<ItemId> {
    let mut ids: Vec<ItemId> = schematic.parts.iter().map(|p| p.id).collect();
    ids.extend(schematic.wires.iter().map(|w| w.id));
    ids.extend(schematic.junctions.iter().map(|j| j.id));
    ids.extend(schematic.labels.iter().map(|l| l.id));
    ids.extend(schematic.grounds.iter().map(|g| g.id));
    ids.extend(schematic.probes.iter().map(|p| p.id));
    ids.extend(schematic.texts.iter().map(|t| t.id));
    ids
}

/// The corners of the items `ids` (of every item when `None`), lowest and highest, of
/// the grid points that matter for their place: each part's position and its body's
/// corners, each wire's ends, the point of each junction, label or ground (and a
/// ground's body's corners), and each text's corners, whose room is an estimate.
pub fn bounds(
    schematic: &Schematic,
    catalog: &Catalog,
    ids: Option<&BTreeSet<ItemId>>,
) -> Option<(Point, Point)> {
    let ids: Vec<ItemId> = match ids {
        Some(ids) => ids.iter().copied().collect(),
        None => all_items(schematic),
    };
    let points: Vec<Point> = ids
        .into_iter()
        .flat_map(|id| item_points(schematic, catalog, id))
        .collect();
    let first = *points.first()?;
    Some(points.iter().fold((first, first), |(lo, hi), p| {
        (
            Point::new(lo.x.min(p.x), lo.y.min(p.y)),
            Point::new(hi.x.max(p.x), hi.y.max(p.y)),
        )
    }))
}

/// The value a new element gets: one it runs with, where one value is enough.
/// Elements that need a model or a controlling source start empty.
pub fn default_value(element: Element) -> &'static str {
    match element {
        Element::Resistor => "1k",
        Element::Capacitor => "1u",
        Element::Inductor => "1m",
        Element::VoltageSource => "5",
        Element::CurrentSource => "1m",
        Element::Behavioral => "V=0",
        Element::Vcvs | Element::Vccs => "1",
        Element::Diode
        | Element::Cccs
        | Element::Ccvs
        | Element::VoltageSwitch
        | Element::CurrentSwitch
        | Element::Bjt
        | Element::Mosfet => "",
    }
}

/// The letters a new part's name starts with: its element's letter; for a component,
/// the `prefix` its file gives (`LED`, `Uno`), or `X` when it gives none or cannot be
/// read.
pub fn name_prefix(kind: &PartKind, catalog: &Catalog) -> String {
    match kind {
        PartKind::Element(e) => e.letter().to_string(),
        PartKind::Component(name) => catalog
            .component(name)
            .ok()
            .map(|def| def.prefix.clone())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "X".into()),
    }
}

/// Adds a new part of the kind `kind` at `at`, turned and mirrored as given, with the
/// first free name for its kind (`R3` after `R1` and `R2`, `LED1`: see [`name_prefix`]
/// and [`Schematic::free_name`]) and, for an element, its
/// [`default_value`]. Returns its id.
pub fn place_part(
    schematic: &mut Schematic,
    catalog: &Catalog,
    kind: PartKind,
    at: Point,
    rotation: Rotation,
    mirror: bool,
) -> ItemId {
    let name = schematic.free_name(&name_prefix(&kind, catalog), &kind);
    let value = match &kind {
        PartKind::Element(e) => default_value(*e),
        PartKind::Component(_) => "",
    };
    schematic.add_part(
        Part::new(name, kind, at)
            .with_value(value)
            .turned(rotation, mirror),
    )
}

/// Whether `p` is a point a file may hold.
fn fits(p: Point) -> bool {
    p.x.abs() <= MAX_COORDINATE && p.y.abs() <= MAX_COORDINATE
}

/// `a × b` and `a · b` of grid vectors, without overflow.
fn cross(a: Point, b: Point) -> i128 {
    i128::from(a.x) * i128::from(b.y) - i128::from(a.y) * i128::from(b.x)
}

fn dot(a: Point, b: Point) -> i128 {
    i128::from(a.x) * i128::from(b.x) + i128::from(a.y) * i128::from(b.y)
}

/// Draws a wire from `from` to `to` and returns it, kept tidy: a wire of no length is
/// not drawn (`None`), and one lying along an existing wire, sharing more than a point
/// with it, joins it: the existing wire grows to cover both (and any others the grown
/// one then overlaps), and its id is returned. Wires that only meet end to end stay
/// two, and so do two whose joining would leave an end that lies on a third wire's
/// inside inside the joined one (the third wire would then only cross it, which does
/// not connect). Joining never changes what is connected: whatever lay on either wire
/// lies on the joined one.
pub fn add_wire(schematic: &mut Schematic, from: Point, to: Point) -> Option<ItemId> {
    if from == to || !fits(from) || !fits(to) {
        return None;
    }
    let (mut a, mut b) = (from, to);
    let mut kept: Option<ItemId> = None;
    let mut apart: HashSet<ItemId> = HashSet::new();
    loop {
        let d = b - a;
        let length = dot(d, d);
        let along = |p: Point| dot(p - a, d);
        let overlapping = schematic.wires.iter().find(|w| {
            Some(w.id) != kept
                && !apart.contains(&w.id)
                && cross(d, w.from - a) == 0
                && cross(d, w.to - a) == 0
                && {
                    let (s, t) = (along(w.from), along(w.to));
                    s.min(t).max(0) < s.max(t).min(length)
                }
        });
        let Some(other) = overlapping.cloned() else {
            break;
        };
        // The union: the two ends furthest apart along the line.
        let mut ends = [a, b, other.from, other.to];
        ends.sort_by_key(|&p| along(p));
        // The ends it would swallow must not be a T on a third wire.
        let swallowed = [ends[1], ends[2]];
        let t_joint = schematic.wires.iter().any(|w| {
            w.id != other.id
                && Some(w.id) != kept
                && swallowed.iter().any(|&p| strictly_inside(p, w.from, w.to))
        });
        if t_joint {
            apart.insert(other.id);
            continue;
        }
        // From the end first in reading order: the same wire whichever way it was drawn.
        (a, b) = if ends[0].reading_order() <= ends[3].reading_order() {
            (ends[0], ends[3])
        } else {
            (ends[3], ends[0])
        };
        match kept {
            None => {
                kept = Some(other.id);
            }
            Some(_) => {
                schematic.remove(other.id);
            }
        }
        let id = kept.expect("set");
        let wire = schematic
            .wires
            .iter_mut()
            .find(|w| w.id == id)
            .expect("kept wire");
        wire.from = a;
        wire.to = b;
    }
    Some(match kept {
        Some(id) => id,
        None => schematic.add_wire(a, b),
    })
}

/// Moves the items `ids` by `delta` grid units, keeping what they are connected to:
///
/// - a wire not among them with one end on a moved point (a moved part's pin, a moved
///   wire's end, a moved junction's, label's or ground's point) has that end follow.
///   A wire that was horizontal or vertical and would turn slanted stays square
///   instead: it gets one corner and becomes two wires. The corner is put where the
///   new wires pass over no other connection point (pins, wire ends, junctions,
///   labels, grounds) and through no part's body, the side that keeps the wire's
///   direction at the moved end first; when neither side is clear, the wire turns
///   slanted. Such a wire is first cut at every connection point on its inside, so
///   that what lay on it stays on the end of a piece: the pieces between moved points
///   move whole, those between staying points stay, and the one left stretches. A
///   wire with both ends on moved points moves whole; one whose ends meet is removed.
/// - a junction, label or ground not among them on a moved point moves with it.
/// - a moved point that touched something that cannot follow (a pin of a part that is
///   not moved, or the inside of a wire that does not move), and a point that stays on
///   the inside of a wire that moves whole, get a new wire from where they were to
///   where they went, with one corner when the move is slanted and a clear corner
///   exists. A new wire along the move is drawn straight even when it passes over
///   other connection points, which it then joins.
/// - new wires and cut pieces lying along a wire join it ([`add_wire`]).
///
/// Nothing moves (`false`) when a point would leave the sheet ([`MAX_COORDINATE`]).
pub fn move_items(
    schematic: &mut Schematic,
    catalog: &Catalog,
    ids: &BTreeSet<ItemId>,
    delta: Point,
) -> bool {
    if delta == Point::default() || ids.is_empty() {
        return false;
    }
    // The points that move: where the moved items connect.
    let mut moving: HashSet<Point> = HashSet::new();
    for part in schematic.parts.iter().filter(|p| ids.contains(&p.id)) {
        if !fits(part.at + delta) {
            return false;
        }
        if let Ok(pins) = catalog.pins(part) {
            moving.extend(pins.iter().map(|p| p.at));
        }
    }
    for w in schematic.wires.iter().filter(|w| ids.contains(&w.id)) {
        moving.extend([w.from, w.to]);
    }
    moving.extend(
        schematic
            .junctions
            .iter()
            .filter(|j| ids.contains(&j.id))
            .map(|j| j.at),
    );
    moving.extend(
        schematic
            .labels
            .iter()
            .filter(|l| ids.contains(&l.id))
            .map(|l| l.at),
    );
    moving.extend(
        schematic
            .grounds
            .iter()
            .filter(|g| ids.contains(&g.id))
            .map(|g| g.at),
    );
    if moving.iter().any(|&p| !fits(p + delta)) {
        return false;
    }
    // A probe connects nothing: it moves when it is moved, or when its point does (as
    // a label does), and never takes anything with it.
    let probe_moves = |id: ItemId, at: Point| ids.contains(&id) || moving.contains(&at);
    if schematic.probes.iter().any(|p| match p.kind {
        ProbeKind::Voltage { at, .. } => probe_moves(p.id, at) && !fits(at + delta),
        ProbeKind::Current { .. } => false,
    }) {
        return false;
    }
    // A text connects nothing: it moves only when it is moved itself.
    if (schematic.texts.iter()).any(|t| ids.contains(&t.id) && !fits(t.at + delta)) {
        return false;
    }
    // Every connection point before the move.
    let mut points: HashSet<Point> = HashSet::new();
    for part in &schematic.parts {
        if let Ok(pins) = catalog.pins(part) {
            points.extend(pins.iter().map(|p| p.at));
        }
    }
    points.extend(schematic.wires.iter().flat_map(|w| [w.from, w.to]));
    points.extend(schematic.junctions.iter().map(|j| j.at));
    points.extend(schematic.labels.iter().map(|l| l.at));
    points.extend(schematic.grounds.iter().map(|g| g.at));
    // A wire that will stretch is first cut at every connection point on its inside,
    // and at every voltage probe on it, so that each piece stays, moves whole or
    // stretches, and what lay on it stays on the end of a piece. (A probe only cuts:
    // it connects nothing, so it never gets a wire of its own.)
    let mut cuts = points.clone();
    cuts.extend(schematic.probes.iter().filter_map(|p| match p.kind {
        ProbeKind::Voltage { at, .. } => Some(at),
        ProbeKind::Current { .. } => None,
    }));
    let mut pieces: Vec<ItemId> = Vec::new();
    for index in 0..schematic.wires.len() {
        let w = schematic.wires[index];
        if ids.contains(&w.id) || moving.contains(&w.from) == moving.contains(&w.to) {
            continue;
        }
        let mut inside: Vec<Point> = cuts
            .iter()
            .copied()
            .filter(|&p| strictly_inside(p, w.from, w.to))
            .collect();
        if inside.is_empty() {
            continue;
        }
        inside.sort_by_key(|&p| dot(p - w.from, w.to - w.from));
        schematic.wires[index].to = inside[0];
        pieces.push(w.id);
        inside.push(w.to);
        for pair in inside.windows(2) {
            pieces.push(schematic.add_wire(pair[0], pair[1]));
        }
    }
    // Points that something staying connects to right there get a new wire from
    // where they were to where they went: a moved point on a pin of a part that stays
    // or on the inside of a wire that does not move, and a point that stays on the
    // inside of a wire that moves whole.
    let mut staying_pins: HashSet<Point> = HashSet::new();
    for part in schematic.parts.iter().filter(|p| !ids.contains(&p.id)) {
        if let Ok(pins) = catalog.pins(part) {
            staying_pins.extend(pins.iter().map(|p| p.at));
        }
    }
    let whole = |w: &crate::document::Wire| {
        ids.contains(&w.id) || (moving.contains(&w.from) && moving.contains(&w.to))
    };
    let mut anchors: Vec<Point> = moving
        .iter()
        .copied()
        .filter(|&p| {
            staying_pins.contains(&p)
                || schematic.wires.iter().any(|w| {
                    !ids.contains(&w.id)
                        && !moving.contains(&w.from)
                        && !moving.contains(&w.to)
                        && strictly_inside(p, w.from, w.to)
                })
        })
        .chain(points.iter().copied().filter(|&q| {
            !moving.contains(&q)
                && schematic
                    .wires
                    .iter()
                    .any(|w| whole(w) && strictly_inside(q, w.from, w.to))
        }))
        .collect();
    anchors.sort_by_key(|p| p.reading_order());
    let shift = |id: ItemId, p: &mut Point| {
        if ids.contains(&id) || moving.contains(p) {
            *p = *p + delta;
        }
    };
    for part in &mut schematic.parts {
        if ids.contains(&part.id) {
            part.at = part.at + delta;
        }
    }
    for j in &mut schematic.junctions {
        shift(j.id, &mut j.at);
    }
    for l in &mut schematic.labels {
        shift(l.id, &mut l.at);
    }
    for g in &mut schematic.grounds {
        shift(g.id, &mut g.at);
    }
    for p in &mut schematic.probes {
        if let ProbeKind::Voltage { at, .. } = &mut p.kind {
            shift(p.id, at);
        }
    }
    for t in &mut schematic.texts {
        if ids.contains(&t.id) {
            t.at = t.at + delta;
        }
    }

    // Wires: those that move whole, and those with one end following, which may need
    // a corner (decided once every end is known).
    struct Stretch {
        index: usize,
        /// Whether the end that follows is `from`.
        from_moves: bool,
        fixed: Point,
        end: Point,
        moved: Point,
    }
    let mut stretches = Vec::new();
    for (index, w) in schematic.wires.iter_mut().enumerate() {
        let (f, t) = (moving.contains(&w.from), moving.contains(&w.to));
        if ids.contains(&w.id) || (f && t) {
            w.from = w.from + delta;
            w.to = w.to + delta;
        } else if f || t {
            let (fixed, end) = if f { (w.to, w.from) } else { (w.from, w.to) };
            stretches.push(Stretch {
                index,
                from_moves: f,
                fixed,
                end,
                moved: end + delta,
            });
        }
    }
    // Every connection point once the move is done, but for the corners.
    let mut taken: HashSet<Point> = HashSet::new();
    for part in &schematic.parts {
        if let Ok(pins) = catalog.pins(part) {
            taken.extend(pins.iter().map(|p| p.at));
        }
    }
    taken.extend(schematic.junctions.iter().map(|j| j.at));
    taken.extend(schematic.labels.iter().map(|l| l.at));
    taken.extend(schematic.grounds.iter().map(|g| g.at));
    for (index, w) in schematic.wires.iter().enumerate() {
        match stretches.iter().find(|s| s.index == index) {
            Some(s) => taken.extend([s.fixed, s.moved]),
            None => taken.extend([w.from, w.to]),
        }
    }
    // Whether a wire from `a` to `b` would pass over a connection point.
    // The parts' bodies, where a wire would look like a short.
    let bodies: Vec<Area> = schematic
        .parts
        .iter()
        .map(|p| part_area(catalog, p))
        .collect();
    // Whether a wire from `a` to `b` (across or along the grid) would pass over a
    // connection point or through a part's body.
    let crosses = |taken: &HashSet<Point>, a: Point, b: Point| {
        taken.iter().any(|&p| strictly_inside(p, a, b))
            || bodies.iter().any(|&body| through(body, a, b))
    };

    let mut corners: Vec<(Point, Point)> = Vec::new();
    let mut gone: Vec<ItemId> = Vec::new();
    for s in &stretches {
        let (fixed, end, moved) = (s.fixed, s.end, s.moved);
        let corner = if moved.x != fixed.x && moved.y != fixed.y {
            // Keeping the direction at the moved end puts the corner on the fixed
            // end's side; the other corner keeps it at the fixed end.
            let sides = if fixed.y == end.y {
                [Point::new(fixed.x, moved.y), Point::new(moved.x, fixed.y)]
            } else if fixed.x == end.x {
                [Point::new(moved.x, fixed.y), Point::new(fixed.x, moved.y)]
            } else {
                [fixed, fixed] // slanted: it stays slanted
            };
            sides.into_iter().find(|&c| {
                c != fixed
                    && !taken.contains(&c)
                    && !crosses(&taken, fixed, c)
                    && !crosses(&taken, c, moved)
            })
        } else {
            None
        };
        if let Some(c) = corner {
            taken.insert(c);
            corners.push((c, moved));
        }
        let new_end = corner.unwrap_or(moved);
        let w = &mut schematic.wires[s.index];
        if s.from_moves {
            w.from = new_end;
        } else {
            w.to = new_end;
        }
        if w.from == w.to {
            gone.push(w.id);
        }
    }
    // A new wire from each anchor to where its point went, square where it can be.
    for &a in &anchors {
        let moved = a + delta;
        taken.extend([a, moved]);
        let corner = if delta.x != 0 && delta.y != 0 {
            [Point::new(a.x, moved.y), Point::new(moved.x, a.y)]
                .into_iter()
                .find(|&c| {
                    !taken.contains(&c) && !crosses(&taken, a, c) && !crosses(&taken, c, moved)
                })
        } else {
            None
        };
        match corner {
            Some(c) => {
                taken.insert(c);
                corners.push((a, c));
                corners.push((c, moved));
            }
            None => corners.push((a, moved)),
        }
    }
    for &id in &gone {
        schematic.remove(id);
    }
    for (a, b) in corners {
        add_wire(schematic, a, b);
    }
    // A cut piece that now lies along another wire (one stretched back over its
    // neighbour) joins it.
    for id in pieces.into_iter().filter(|id| !gone.contains(id)) {
        if let Some(w) = schematic.wires.iter().find(|w| w.id == id).copied() {
            schematic.remove(id);
            add_wire(schematic, w.from, w.to);
        }
    }
    true
}

/// The point several items turn about: kept between turns of the same items, so that
/// four quarter turns give them back where they were ([`turn_pivot`],
/// [`rotate_items_about`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pivot {
    /// Its coordinates, doubled: the middle of a box may fall half way between grid
    /// points.
    twice: (i64, i64),
}

/// Where the items `ids` turn about: the middle of their [`bounds`] when turning about
/// it keeps grid points on the grid, otherwise the grid's half point just left of it.
/// `None` when no item of `ids` is there.
pub fn turn_pivot(
    schematic: &Schematic,
    catalog: &Catalog,
    ids: &BTreeSet<ItemId>,
) -> Option<Pivot> {
    let (lo, hi) = bounds(schematic, catalog, Some(ids))?;
    let (mut x, y) = (
        i64::from(lo.x) + i64::from(hi.x),
        i64::from(lo.y) + i64::from(hi.y),
    );
    // A quarter turn about (x/2, y/2) takes grid points to grid points only when x + y
    // is even.
    if (x + y) % 2 != 0 {
        x -= 1;
    }
    Some(Pivot { twice: (x, y) })
}

/// Applies `point` to every point of the items `ids`, and `part` to each of their
/// parts (after its position), `text` to every text's corner, by the room it takes, `turn` to the side of each probe's tag and `face` to the way
/// each label goes, if set, unless a point would leave the sheet.
fn transform(
    schematic: &mut Schematic,
    ids: &BTreeSet<ItemId>,
    point: impl Fn(Point) -> Option<Point>,
    part: impl Fn(&mut Part),
    text: impl Fn(Point, Point) -> Option<Point>,
    turn: impl Fn(Rotation) -> Rotation,
    face: impl Fn(Rotation) -> Rotation,
) -> bool {
    let mut points = Vec::new();
    points.extend(
        schematic
            .parts
            .iter()
            .filter(|p| ids.contains(&p.id))
            .map(|p| p.at),
    );
    for w in schematic.wires.iter().filter(|w| ids.contains(&w.id)) {
        points.extend([w.from, w.to]);
    }
    points.extend(
        schematic
            .junctions
            .iter()
            .filter(|j| ids.contains(&j.id))
            .map(|j| j.at),
    );
    points.extend(
        schematic
            .labels
            .iter()
            .filter(|l| ids.contains(&l.id))
            .map(|l| l.at),
    );
    points.extend(
        schematic
            .grounds
            .iter()
            .filter(|g| ids.contains(&g.id))
            .map(|g| g.at),
    );
    points.extend(schematic.probes.iter().filter_map(|p| match p.kind {
        ProbeKind::Voltage { at, .. } if ids.contains(&p.id) => Some(at),
        _ => None,
    }));
    let mut texts = Vec::new();
    for (index, t) in schematic.texts.iter().enumerate() {
        if ids.contains(&t.id) {
            let Some(to) = text(t.at, t.room()).filter(|&to| fits(to)) else {
                return false;
            };
            texts.push((index, to));
        }
    }
    if points.is_empty() && texts.is_empty()
        || points.iter().any(|&p| point(p).is_none_or(|q| !fits(q)))
    {
        return false;
    }
    for (index, to) in texts {
        schematic.texts[index].at = to;
    }
    let point = |p: Point| point(p).expect("checked");
    for p in schematic.parts.iter_mut().filter(|p| ids.contains(&p.id)) {
        p.at = point(p.at);
        part(p);
    }
    for w in schematic.wires.iter_mut().filter(|w| ids.contains(&w.id)) {
        w.from = point(w.from);
        w.to = point(w.to);
    }
    for j in schematic
        .junctions
        .iter_mut()
        .filter(|j| ids.contains(&j.id))
    {
        j.at = point(j.at);
    }
    for l in schematic.labels.iter_mut().filter(|l| ids.contains(&l.id)) {
        l.at = point(l.at);
        l.facing = l.facing.map(&face);
    }
    for g in schematic.grounds.iter_mut().filter(|g| ids.contains(&g.id)) {
        g.at = point(g.at);
    }
    for p in schematic.probes.iter_mut().filter(|p| ids.contains(&p.id)) {
        if let ProbeKind::Voltage { at, rotation } = &mut p.kind {
            *at = point(*at);
            *rotation = turn(*rotation);
        }
    }
    true
}

/// A grid point from doubled coordinates, if they are even and on the sheet's range.
fn halved(x: i64, y: i64) -> Option<Point> {
    if x % 2 != 0 || y % 2 != 0 {
        return None;
    }
    Some(Point::new(
        i32::try_from(x / 2).ok()?,
        i32::try_from(y / 2).ok()?,
    ))
}

/// Whether `ids` is one part of `schematic`, alone.
fn lone_part(schematic: &Schematic, ids: &BTreeSet<ItemId>) -> Option<ItemId> {
    lone(ids).filter(|&id| schematic.part(id).is_some())
}

/// Whether `ids` is one voltage probe of `schematic`, alone: it turns its tag about its
/// tip.
fn lone_probe(schematic: &Schematic, ids: &BTreeSet<ItemId>) -> Option<ItemId> {
    lone(ids).filter(|&id| {
        schematic
            .probe(id)
            .is_some_and(|p| matches!(p.kind, ProbeKind::Voltage { .. }))
    })
}

/// The one item of `ids`, if it holds one.
fn lone(ids: &BTreeSet<ItemId>) -> Option<ItemId> {
    let mut iter = ids.iter();
    match (iter.next(), iter.next()) {
        (Some(&id), None) => Some(id),
        _ => None,
    }
}

/// Turns the tag of the voltage probe `id` by `turn`.
fn turn_probe(schematic: &mut Schematic, id: ItemId, turn: impl Fn(Rotation) -> Rotation) {
    if let Some(ProbeKind::Voltage { rotation, .. }) = schematic.probe_mut(id).map(|p| &mut p.kind)
    {
        *rotation = turn(*rotation);
    }
}

/// The way a label facing `facing` goes once left and right are swapped.
fn mirrored(facing: Rotation) -> Rotation {
    match facing {
        Rotation::R0 => Rotation::R180,
        Rotation::R180 => Rotation::R0,
        up_or_down => up_or_down,
    }
}

/// Whether `ids` is one label of `schematic`, alone: it turns about its point.
fn lone_label(schematic: &Schematic, ids: &BTreeSet<ItemId>) -> Option<ItemId> {
    lone(ids).filter(|&id| schematic.labels.iter().any(|l| l.id == id))
}

/// Whether `ids` is one text of `schematic`, alone: it is always level, so it neither turns
/// nor is mirrored.
fn is_lone_text(schematic: &Schematic, ids: &BTreeSet<ItemId>) -> bool {
    lone(ids).is_some_and(|id| schematic.texts.iter().any(|t| t.id == id))
}

/// Sets the way the label `id` goes to `turn` of the way it is drawn.
fn turn_label(
    schematic: &mut Schematic,
    catalog: &Catalog,
    id: ItemId,
    turn: impl Fn(Rotation) -> Rotation,
) {
    let facing = label_places(schematic, catalog)[&id].facing;
    if let Some(l) = schematic.labels.iter_mut().find(|l| l.id == id) {
        l.facing = Some(turn(facing));
    }
}

/// Turns the items `ids` a quarter turn clockwise (as [`Rotation::next`]): one part
/// about its own position, several items about their [`turn_pivot`]. Whether
/// anything turned. To turn the same items again, [`rotate_items_about`] the same
/// pivot: the pivot of the turned items may differ by half a grid unit.
pub fn rotate_items(schematic: &mut Schematic, catalog: &Catalog, ids: &BTreeSet<ItemId>) -> bool {
    match turn_pivot(schematic, catalog, ids) {
        Some(pivot) => rotate_items_about(schematic, catalog, ids, pivot),
        None => false,
    }
}

/// [`rotate_items`] about `pivot` (one part, probe or label alone still turns about its
/// position).
pub fn rotate_items_about(
    schematic: &mut Schematic,
    catalog: &Catalog,
    ids: &BTreeSet<ItemId>,
    pivot: Pivot,
) -> bool {
    if let Some(id) = lone_part(schematic, ids) {
        let part = schematic.part_mut(id).expect("a part");
        part.rotation = part.rotation.next();
        return true;
    }
    if let Some(id) = lone_probe(schematic, ids) {
        turn_probe(schematic, id, Rotation::next);
        return true;
    }
    if let Some(id) = lone_label(schematic, ids) {
        turn_label(schematic, catalog, id, Rotation::next);
        return true;
    }
    if is_lone_text(schematic, ids) {
        return false;
    }
    let (cx, cy) = pivot.twice;
    // Right becomes down, as `place` turns: (x, y) - c → (-(y - c.y), x - c.x).
    let turned = |p: Point| {
        let (x, y) = (2 * i64::from(p.x), 2 * i64::from(p.y));
        halved(cx - (y - cy), cy + (x - cx))
    };
    transform(
        schematic,
        ids,
        turned,
        |part| part.rotation = part.rotation.next(),
        // Its corner goes round and it stays level.
        |at, _| turned(at),
        Rotation::next,
        Rotation::next,
    )
}

/// Mirrors the items `ids` left to right on the sheet: one part about its own
/// position, several items about the vertical line through the middle of their
/// [`bounds`] (which keeps grid points on the grid). Whether anything changed.
pub fn mirror_items(schematic: &mut Schematic, catalog: &Catalog, ids: &BTreeSet<ItemId>) -> bool {
    // A part is mirrored before it is turned: mirroring it on the sheet turns it back.
    let flip = |part: &mut Part| {
        part.mirror = !part.mirror;
        part.rotation = part.rotation.reversed();
    };
    if let Some(id) = lone_part(schematic, ids) {
        flip(schematic.part_mut(id).expect("a part"));
        return true;
    }
    if let Some(id) = lone_probe(schematic, ids) {
        turn_probe(schematic, id, Rotation::reversed);
        return true;
    }
    if let Some(id) = lone_label(schematic, ids) {
        turn_label(schematic, catalog, id, mirrored);
        return true;
    }
    if is_lone_text(schematic, ids) {
        return false;
    }
    let Some((lo, hi)) = bounds(schematic, catalog, Some(ids)) else {
        return false;
    };
    let twice = i64::from(lo.x) + i64::from(hi.x);
    let across = |p: Point| Some(Point::new(i32::try_from(twice - i64::from(p.x)).ok()?, p.y));
    transform(
        schematic,
        ids,
        across,
        flip,
        // The room it takes is mirrored: what was its right side is its left one.
        |at, room| across(Point::new(at.x.checked_add(room.x)?, at.y)),
        Rotation::reversed,
        mirrored,
    )
}

/// Removes the items `ids`; whether any was there. Wires connected to a removed part
/// stay.
pub fn delete_items(schematic: &mut Schematic, ids: &BTreeSet<ItemId>) -> bool {
    let mut any = false;
    for &id in ids {
        any |= schematic.remove(id);
    }
    any
}

/// The items `ids` as the text of a `.simf` file holding only them (no title,
/// command or directives): what copying puts on the clipboard. `None` when none of
/// them is in the schematic.
pub fn copy_items(schematic: &Schematic, ids: &BTreeSet<ItemId>) -> Option<String> {
    let mut copied_parts = std::collections::HashMap::new();
    let mut fragment = Schematic::new();
    for p in schematic.parts.iter().filter(|p| ids.contains(&p.id)) {
        copied_parts.insert(p.id, fragment.add_part(p.clone()));
    }
    for w in schematic.wires.iter().filter(|w| ids.contains(&w.id)) {
        fragment.add_wire(w.from, w.to);
    }
    for j in schematic.junctions.iter().filter(|j| ids.contains(&j.id)) {
        fragment.add_junction(j.at);
    }
    for l in schematic.labels.iter().filter(|l| ids.contains(&l.id)) {
        fragment.add_label_facing(l.name.clone(), l.at, l.facing);
    }
    for g in schematic.grounds.iter().filter(|g| ids.contains(&g.id)) {
        fragment.add_ground(g.at);
    }
    for p in &schematic.probes {
        match &p.kind {
            ProbeKind::Voltage { at, rotation } => {
                if ids.contains(&p.id) {
                    fragment.add_voltage_probe(*at, *rotation);
                }
            }
            // A current probe goes with its part, selected or not (as deleting the
            // part takes it), and never alone.
            ProbeKind::Current { part, pin } => {
                if let Some(&copied) = copied_parts.get(part) {
                    fragment.add_current_probe(copied, pin.clone());
                }
            }
        }
    }
    for t in schematic.texts.iter().filter(|t| ids.contains(&t.id)) {
        fragment.add_text(t.text.clone(), t.at, t.size);
    }
    (!fragment.is_empty()).then(|| fragment.to_file_text())
}

/// Adds the items of `text` (a `.simf` file, as [`copy_items`] writes) so that their
/// top-left grid point (the lowest x and y of their positions, wire ends and points)
/// lands on `at`. A part whose name is taken (in any case), or whose netlist name
/// another part's has (`LED1` when the sheet has an old `XLED1`), gets the first free
/// name with the same letters (`R1` → `R3` after `R1` and `R2`; `XPOT` → `XPOT1`;
/// `LED1` → `LED2`).
/// The file's title, command and directives are not used. Returns the new items' ids.
pub fn paste(schematic: &mut Schematic, text: &str, at: Point) -> Result<Vec<ItemId>, FileError> {
    let fragment = Schematic::parse(text)?;
    let mut points: Vec<Point> = fragment.parts.iter().map(|p| p.at).collect();
    for w in &fragment.wires {
        points.extend([w.from, w.to]);
    }
    points.extend(fragment.junctions.iter().map(|j| j.at));
    points.extend(fragment.labels.iter().map(|l| l.at));
    points.extend(fragment.grounds.iter().map(|g| g.at));
    points.extend(fragment.probes.iter().filter_map(|p| match p.kind {
        ProbeKind::Voltage { at, .. } => Some(at),
        ProbeKind::Current { .. } => None,
    }));
    points.extend(fragment.texts.iter().map(|t| t.at));
    let Some(low) = points
        .iter()
        .copied()
        .reduce(|a, b| Point::new(a.x.min(b.x), a.y.min(b.y)))
    else {
        return Ok(Vec::new());
    };
    let delta = at - low;
    if points.iter().any(|&p| !fits(p + delta)) {
        return Err(FileError {
            line: 0,
            message: "the items would leave the sheet".into(),
        });
    }
    let mut added = Vec::new();
    let mut pasted_parts = std::collections::HashMap::new();
    for part in fragment.parts {
        let mut part = part;
        let from = part.id;
        part.at = part.at + delta;
        if schematic.name_taken(&part.name, &part.kind) {
            let prefix = part.name.trim_end_matches(|c: char| c.is_ascii_digit());
            part.name = schematic.free_name(prefix, &part.kind);
        }
        let id = schematic.add_part(part);
        pasted_parts.insert(from, id);
        added.push(id);
    }
    for w in fragment.wires {
        added.push(schematic.add_wire(w.from + delta, w.to + delta));
    }
    for j in fragment.junctions {
        added.push(schematic.add_junction(j.at + delta));
    }
    for l in fragment.labels {
        added.push(schematic.add_label_facing(l.name, l.at + delta, l.facing));
    }
    for g in fragment.grounds {
        added.push(schematic.add_ground(g.at + delta));
    }
    for p in fragment.probes {
        match p.kind {
            ProbeKind::Voltage { at, rotation } => {
                added.push(schematic.add_voltage_probe(at + delta, rotation));
            }
            ProbeKind::Current { part, pin } => {
                if let Some(&pasted) = pasted_parts.get(&part) {
                    added.push(schematic.add_current_probe(pasted, pin));
                }
            }
        }
    }
    for t in fragment.texts {
        added.push(schematic.add_text(t.text, t.at + delta, t.size));
    }
    Ok(added)
}

/// Whether something connects at the grid point `at`: a part's pin, a wire's end or
/// inside, a junction, a label or a ground. A wire being drawn ends there.
pub fn is_connection_point(schematic: &Schematic, catalog: &Catalog, at: Point) -> bool {
    schematic.parts.iter().any(|part| {
        catalog
            .pins(part)
            .is_ok_and(|pins| pins.iter().any(|p| p.at == at))
    }) || schematic
        .wires
        .iter()
        .any(|w| w.from == at || w.to == at || strictly_inside(at, w.from, w.to))
        || schematic.junctions.iter().any(|j| j.at == at)
        || schematic.labels.iter().any(|l| l.at == at)
        || schematic.grounds.iter().any(|g| g.at == at)
}
