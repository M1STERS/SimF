//! The way a wire takes between two points: along the grid, connecting nothing on its
//! way.
//!
//! A wire joins whatever its ends, its corners or its inside meet at a grid point (see
//! `connect.rs`), so a wire drawn straight over a row of pins shorts them. [`route`]
//! looks for the cheapest way that touches none of them (A* over the grid points round
//! the two ends): short, with few corners, off the parts, and with the corner the person
//! chose where that is as good.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

use crate::document::{ItemId, ProbeKind, Schematic, Wire};
use crate::edit::{Area, float, ground_area, part_area, through};
use crate::geometry::{MAX_COORDINATE, Point, strictly_inside};
use crate::label::label_places;
use crate::symbol::Catalog;

/// What a step of one grid unit costs, and what is added to it.
const STEP: u32 = 10;
/// A corner.
const CORNER: u32 = 30;
/// Crossing a wire, which connects nothing but is harder to read.
const CROSSING: u32 = 10;
/// Starting the other way from the one asked for: more than a crossing (the person's
/// choice), less than a corner.
const OTHER_WAY: u32 = 15;
/// A step through a part: only where there is no other way.
const THROUGH_PART: u32 = 400;
/// A step over a label's drawing or a ground's.
const OVER_LABEL: u32 = 60;
/// A step along a part's edge.
const ALONG_PART: u32 = 2;

/// How far past the two ends a way is looked for, in grid units: round a board, then
/// further.
const MARGINS: [i32; 2] = [40, 150];

/// The most grid points looked at: ends further apart get a plain corner, if it is clear.
const MOST_POINTS: i64 = 200_000;

/// The points where something connects, or that a wire passes.
#[derive(Clone, Copy, Default)]
struct Spot {
    /// A pin, a wire's end, a junction, a label or a ground: a wire here joins it.
    joins: bool,
    /// A wire passes: one with a corner here would join it, one straight across does not.
    /// (To run along it, a way would have to turn onto it, or pass its end.)
    wire: bool,
    /// What the steps to the right and down from here cost more.
    right: u32,
    down: u32,
}

/// The box of grid points looked at.
#[derive(Clone, Copy)]
struct Bounds {
    low: Point,
    high: Point,
}

impl Bounds {
    /// The box `margin` round the two points, on the sheet (`None` when one is off it).
    fn round(a: Point, b: Point, margin: i32) -> Option<Self> {
        let on = |p: Point| p.x.abs() <= MAX_COORDINATE && p.y.abs() <= MAX_COORDINATE;
        if !on(a) || !on(b) {
            return None;
        }
        let low = |a: i32, b: i32| (a.min(b) - margin).max(-MAX_COORDINATE);
        let high = |a: i32, b: i32| (a.max(b) + margin).min(MAX_COORDINATE);
        Some(Self {
            low: Point::new(low(a.x, b.x), low(a.y, b.y)),
            high: Point::new(high(a.x, b.x), high(a.y, b.y)),
        })
    }

    fn points(&self) -> i64 {
        i64::from(self.high.x - self.low.x + 1) * i64::from(self.high.y - self.low.y + 1)
    }
}

/// The grid points looked at.
struct Sheet {
    low: Point,
    width: i32,
    height: i32,
    spots: Vec<Spot>,
}

impl Sheet {
    fn index(&self, p: Point) -> Option<usize> {
        let (x, y) = (p.x - self.low.x, p.y - self.low.y);
        let inside = (0..self.width).contains(&x) && (0..self.height).contains(&y);
        inside.then(|| (y * self.width + x) as usize)
    }

    fn at(&mut self, p: Point) -> Option<&mut Spot> {
        self.index(p).map(|i| &mut self.spots[i])
    }

    fn joins(&mut self, p: Point) {
        if let Some(spot) = self.at(p) {
            spot.joins = true;
        }
    }

    /// Adds `cost` to the steps through the inside of `area`.
    fn add_cost(&mut self, area: Area, cost: u32) {
        let clip = |v: f32, low: i32, size: i32| (v as i32).clamp(low, low + size - 1);
        let columns = clip(area.low[0].floor(), self.low.x, self.width)
            ..=clip(area.high[0].ceil(), self.low.x, self.width);
        for y in clip(area.low[1].floor(), self.low.y, self.height)
            ..=clip(area.high[1].ceil(), self.low.y, self.height)
        {
            for x in columns.clone() {
                let p = Point::new(x, y);
                let spot = self.at(p).expect("within the sheet");
                for (way, to) in [
                    (&mut spot.right, Point::new(x + 1, y)),
                    (&mut spot.down, Point::new(x, y + 1)),
                ] {
                    if through(area, p, to) {
                        *way += cost;
                    }
                }
            }
        }
    }

    /// Notes the wire from `a` to `b`: its ends and what it passes.
    fn add_wire(&mut self, a: Point, b: Point) {
        self.joins(a);
        self.joins(b);
        let d = b - a;
        let steps = gcd(d.x.unsigned_abs(), d.y.unsigned_abs()) as i32;
        if steps == 0 {
            return;
        }
        let one = Point::new(d.x / steps, d.y / steps);
        // Only the part that is on the sheet of a wire along the grid (a slanted one has
        // few points).
        let (first, last) = if one.x.abs() + one.y.abs() == 1 {
            let along = |p: Point| (p.x - a.x) * one.x + (p.y - a.y) * one.y;
            let far = Point::new(self.low.x + self.width, self.low.y + self.height);
            let (s, t) = (along(self.low), along(far));
            (s.min(t).clamp(0, steps), s.max(t).clamp(0, steps))
        } else {
            (0, steps)
        };
        for k in first..=last {
            let p = Point::new(a.x + one.x * k, a.y + one.y * k);
            if let Some(spot) = self.at(p) {
                spot.wire = true;
            }
        }
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The plain way from `from` to `to`, whatever it passes: one corner, across first or down
/// first.
pub fn plain_way(from: Point, to: Point, down_first: bool) -> Vec<Point> {
    let corner = if down_first {
        Point::new(from.x, to.y)
    } else {
        Point::new(to.x, from.y)
    };
    let mut way = vec![from, corner, to];
    way.dedup();
    way
}

/// The points of a wire drawn from `from` to `to`: the two ends and the corners between
/// them. It passes no pin, wire end, junction, label or ground but those at its ends,
/// turns on no wire and runs along none, so it connects its two ends and nothing else;
/// it goes round the parts and the labels where it can. Of the ways as good, it takes
/// the one with a corner across first, or down first with `down_first`.
///
/// Where there is no such way because an end has wires of its own on every side, it goes
/// along or over those, which connects nothing more. Two points of one wire are joined
/// along it. It does not pass where a voltage probe is, which would then be on two nets.
///
/// `None` when no such way was found: an end is walled in by other pins, the way round is
/// longer than what is looked at, or the ends are hundreds of units apart and neither
/// plain corner is clear.
pub fn route(
    schematic: &Schematic,
    catalog: &Catalog,
    from: Point,
    to: Point,
    down_first: bool,
) -> Option<Vec<Point>> {
    if from == to {
        return Some(vec![from]);
    }
    if schematic.wires.iter().any(|w| on(w, from) && on(w, to)) {
        return Some(vec![from, to]);
    }
    let looked_at = |margin| Bounds::round(from, to, margin).filter(|b| b.points() <= MOST_POINTS);
    if looked_at(MARGINS[0]).is_none() {
        let ways = [down_first, !down_first].map(|down| plain_way(from, to, down));
        return ways.into_iter().find(|w| clear(schematic, catalog, w));
    }
    // An end may have its own wires on every side: along them, then.
    let own = own_wires(schematic, catalog, from, to);
    let none = HashSet::new();
    for bounds in MARGINS.into_iter().filter_map(looked_at) {
        for own in [&none, &own] {
            let way = search(schematic, catalog, from, to, down_first, own, bounds);
            if way.is_some() {
                return way;
            }
        }
    }
    None
}

/// Whether `way` touches nothing but at its ends.
fn clear(schematic: &Schematic, catalog: &Catalog, way: &[Point]) -> bool {
    let mut closed = connecting(schematic, catalog);
    closed.extend(schematic.wires.iter().flat_map(|w| [w.from, w.to]));
    closed.extend(probed(schematic));
    let (from, to) = (way[0], way[way.len() - 1]);
    let corners = &way[1..way.len() - 1];
    let leg = |w: &[Point], p: Point| p == w[0] || p == w[1] || strictly_inside(p, w[0], w[1]);
    !closed
        .iter()
        .any(|&p| p != from && p != to && way.windows(2).any(|w| leg(w, p)))
        && !corners
            .iter()
            .any(|&c| schematic.wires.iter().any(|w| on(w, c)))
}

/// Where the voltage probes are.
fn probed(schematic: &Schematic) -> impl Iterator<Item = Point> {
    schematic.probes.iter().filter_map(|p| match p.kind {
        ProbeKind::Voltage { at, .. } => Some(at),
        ProbeKind::Current { .. } => None,
    })
}

/// Whether `w` passes `p` or ends there.
fn on(w: &Wire, p: Point) -> bool {
    p == w.from || p == w.to || strictly_inside(p, w.from, w.to)
}

/// The points where something connects but for the wires' ends: pins, junctions, labels and
/// grounds.
fn connecting(schematic: &Schematic, catalog: &Catalog) -> Vec<Point> {
    let mut points: Vec<Point> = Vec::new();
    for part in &schematic.parts {
        points.extend(catalog.pins(part).unwrap_or_default().iter().map(|p| p.at));
    }
    points.extend(schematic.junctions.iter().map(|j| j.at));
    points.extend(schematic.labels.iter().map(|l| l.at));
    points.extend(schematic.grounds.iter().map(|g| g.at));
    points
}

/// The wires joined to `from` or `to` already, straight or through others: a wire between
/// the two may touch them, which connects nothing more.
fn own_wires(schematic: &Schematic, catalog: &Catalog, from: Point, to: Point) -> HashSet<ItemId> {
    let mut points = connecting(schematic, catalog);
    points.extend(schematic.wires.iter().flat_map(|w| [w.from, w.to]));
    let mut own = HashSet::new();
    let mut reached = vec![from, to];
    while let Some(at) = reached.pop() {
        for w in schematic.wires.iter().filter(|w| on(w, at)) {
            if own.insert(w.id) {
                reached.extend(points.iter().copied().filter(|&p| on(w, p)));
            }
        }
    }
    own
}

/// The cheapest way within `bounds` that touches nothing but the wires `own` and what is on them, if any.
fn search(
    schematic: &Schematic,
    catalog: &Catalog,
    from: Point,
    to: Point,
    down_first: bool,
    own: &HashSet<ItemId>,
    bounds: Bounds,
) -> Option<Vec<Point>> {
    let low = bounds.low;
    let (width, height) = (bounds.high.x - low.x + 1, bounds.high.y - low.y + 1);
    let mut sheet = Sheet {
        low,
        width,
        height,
        spots: vec![Spot::default(); bounds.points() as usize],
    };
    for part in &schematic.parts {
        let body = part_area(catalog, part);
        sheet.add_cost(body, THROUGH_PART);
        sheet.add_cost(body.grown(0.5), ALONG_PART);
    }
    let places = label_places(schematic, catalog);
    for label in &schematic.labels {
        // One at an end goes to another side of its point once the wire is there, unless
        // its way is set.
        if label.facing.is_some() || (label.at != from && label.at != to) {
            let (low, high) = places[&label.id].area();
            sheet.add_cost(Area::new(low, high), OVER_LABEL);
        }
    }
    for g in &schematic.grounds {
        sheet.add_cost(ground_area(catalog, g.at), OVER_LABEL);
    }
    let (own, others): (Vec<&Wire>, Vec<&Wire>) =
        schematic.wires.iter().partition(|w| own.contains(&w.id));
    for p in connecting(schematic, catalog) {
        if !own.iter().any(|w| on(w, p)) {
            sheet.joins(p);
        }
    }
    for w in others {
        sheet.add_wire(w.from, w.to);
    }
    for p in probed(schematic) {
        sheet.joins(p);
    }
    // An end closed in on its four sides: nothing to look for.
    for (end, other) in [(from, to), (to, from)] {
        let closed = |d: Point| {
            let p = end + d;
            p != other && sheet.index(p).is_none_or(|i| sheet.spots[i].joins)
        };
        let sides = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        if sides.into_iter().all(|(x, y)| closed(Point::new(x, y))) {
            return None;
        }
    }

    // A state is a point and whether it was reached going down or up (1) or across (0).
    // `from` is both: its first step makes no corner.
    let (start, end) = (sheet.index(from)?, sheet.index(to)?);
    let left = |p: Point| STEP * (p.x.abs_diff(to.x) + p.y.abs_diff(to.y));
    let mut least = vec![u32::MAX; 2 * sheet.spots.len()];
    let mut came: Vec<u32> = vec![u32::MAX; 2 * sheet.spots.len()];
    let mut next = BinaryHeap::new();
    for axis in 0..2 {
        least[2 * start + axis] = 0;
        next.push(Reverse((left(from), 0, 2 * start + axis)));
    }
    while let Some(Reverse((_, cost, state))) = next.pop() {
        if cost > least[state] {
            continue;
        }
        let (here, axis) = (state / 2, state % 2);
        if here == end {
            return Some(corners(&sheet, &came, state));
        }
        let at = Point::new(low.x + here as i32 % width, low.y + here as i32 / width);
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let to_axis = usize::from(dy != 0);
            let turns = to_axis != axis;
            if here == start && turns {
                continue; // The other state of `from` goes that way.
            }
            if turns && sheet.spots[here].wire {
                continue;
            }
            let there = Point::new(at.x + dx, at.y + dy);
            let Some(index) = sheet.index(there) else {
                continue;
            };
            let holder = &sheet.spots[if dx + dy > 0 { here } else { index }];
            let more = if dy == 0 { holder.right } else { holder.down };
            let spot = sheet.spots[index];
            if spot.joins && index != end {
                continue;
            }
            let mut step = STEP + more;
            if turns {
                step += CORNER;
            }
            if spot.wire && index != end {
                step += CROSSING;
            }
            if here == start && (to_axis == 1) != down_first {
                step += OTHER_WAY;
            }
            let (state, cost) = ((2 * index + to_axis), cost + step);
            if cost < least[state] {
                least[state] = cost;
                came[state] = (2 * here + axis) as u32;
                next.push(Reverse((cost + left(there), cost, state)));
            }
        }
    }
    None
}

/// The ends and corners of the way that led to `state`, from its start.
fn corners(sheet: &Sheet, came: &[u32], state: usize) -> Vec<Point> {
    let point = |state: usize| {
        let index = (state / 2) as i32;
        sheet.low + Point::new(index % sheet.width, index / sheet.width)
    };
    let mut way = vec![point(state)];
    let mut state = state;
    while came[state] != u32::MAX {
        let before = came[state] as usize;
        // A corner is where the way in differs from the way out.
        if came[before] == u32::MAX || before % 2 != state % 2 {
            way.push(point(before));
        }
        state = before;
    }
    way.reverse();
    debug_assert!(way.windows(2).all(|w| float(w[0]) != float(w[1])));
    way
}
