//! The way a new wire takes: round pins and parts, connecting its two ends and nothing
//! else. What is connected is asked of `connect`, which knows nothing of the way.

use std::path::Path;

use simf_schematic::{
    Catalog, Element, MAX_COORDINATE, Net, Part, PartKind, Point, Reading, Rotation, Schematic,
    add_wire, connect, label_places, probe_reading, route, strictly_inside,
};

fn catalog() -> Catalog {
    Catalog::new(vec![
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library"),
    ])
}

fn p(x: i32, y: i32) -> Point {
    Point::new(x, y)
}

/// The way that is there.
fn way(s: &Schematic, c: &Catalog, from: Point, to: Point, down_first: bool) -> Vec<Point> {
    route(s, c, from, to, down_first).expect("a way")
}

fn resistor(name: &str, x: i32, y: i32) -> Part {
    Part::new(name, PartKind::Element(Element::Resistor), p(x, y)).with_value("1k")
}

/// Draws the way from `from` to `to` on `s`.
fn draw(s: &mut Schematic, from: Point, to: Point) -> Vec<Point> {
    let way = self::way(s, &catalog(), from, to, false);
    for pair in way.windows(2) {
        assert!(pair[0].x == pair[1].x || pair[0].y == pair[1].y, "{way:?}");
        add_wire(s, pair[0], pair[1]);
    }
    assert_eq!((way[0], way[way.len() - 1]), (from, to));
    way
}

/// The nets of `s`.
fn nets(s: &Schematic) -> Vec<Net> {
    let c = catalog();
    let pins: Vec<_> = s
        .parts
        .iter()
        .map(|part| (part.id, c.pins(part).unwrap()))
        .collect();
    connect(s, &pins).connectivity.nets
}

/// The nets with more than one pin, as sorted `part.pin` names.
fn joined(s: &Schematic) -> Vec<Vec<String>> {
    let c = catalog();
    let mut nets: Vec<Vec<String>> = nets(s)
        .iter()
        .filter(|n| n.pins.len() > 1)
        .map(|n| {
            let name = |&(id, pin): &(_, usize)| {
                let part = s.part(id).unwrap();
                format!("{}.{}", part.name, c.pins(part).unwrap()[pin].name)
            };
            let mut pins: Vec<String> = n.pins.iter().map(name).collect();
            pins.sort();
            pins
        })
        .collect();
    nets.sort();
    nets
}

#[test]
fn a_clear_wire_has_the_corner_that_was_asked_for() {
    let s = Schematic::new();
    let c = catalog();
    let either = |down_first| way(&s, &c, p(0, 0), p(6, 4), down_first);
    assert_eq!(either(false), [p(0, 0), p(6, 0), p(6, 4)]);
    assert_eq!(either(true), [p(0, 0), p(0, 4), p(6, 4)]);
    assert_eq!(way(&s, &c, p(0, 0), p(6, 0), true), [p(0, 0), p(6, 0)]);
    assert_eq!(way(&s, &c, p(6, 0), p(6, -9), false), [p(6, 0), p(6, -9)]);
    assert_eq!(way(&s, &c, p(2, 2), p(2, 2), false), [p(2, 2)]);
}

#[test]
fn a_wire_past_a_row_of_pins_connects_none_of_them() {
    // Three resistors side by side: from the top of the first to the top of the last.
    let mut s = Schematic::new();
    for (k, name) in ["R1", "R2", "R3"].into_iter().enumerate() {
        s.add_part(resistor(name, 4 * k as i32, 0));
    }
    let way = draw(&mut s, p(0, 0), p(8, 0));
    assert_eq!(joined(&s), [["R1.p", "R3.p"]]);
    // Over the middle one, not through the bodies.
    assert!(way.iter().all(|q| q.y <= 0), "{way:?}");
    assert_eq!(way.len(), 4, "{way:?}");
}

#[test]
fn a_board_s_pin_reaches_a_label_past_its_other_pins() {
    let c = catalog();
    let mut s = Schematic::new();
    s.add_part(Part::new(
        "Uno1",
        PartKind::Component("arduino_uno".into()),
        p(0, 0),
    ));
    let pins = c.pins(&s.parts[0]).unwrap();
    let named = |name: &str| {
        let found = pins.iter().find(|q| q.label.eq_ignore_ascii_case(name));
        found.unwrap_or_else(|| panic!("no {name}")).at
    };
    let (a3, a4) = (named("a3"), named("a4"));
    // The label is on past A4, on the pins' line: the plain wire runs over them.
    let step = a4 - a3;
    let far = pins
        .iter()
        .map(|q| q.at)
        .filter(|q| q.x == a3.x)
        .max_by_key(|q| (q.y - a3.y) * step.y)
        .unwrap();
    let end = p(far.x, far.y + 3 * step.y);
    s.add_label("vusb", end);
    draw(&mut s, a3, end);
    let net = nets(&s).into_iter().find(|n| n.name == "vusb").unwrap();
    assert_eq!(net.pins.len(), 1, "{:?}", net.pins);
    assert_eq!(pins[net.pins[0].1].at, a3);
}

#[test]
fn a_wire_crosses_another_without_joining_it() {
    let mut s = Schematic::new();
    s.add_part(resistor("R1", 0, 0));
    s.add_part(resistor("R2", 12, 0));
    // A wire far longer than the way round it, and its own resistor.
    s.add_part(resistor("R3", 6, -80));
    s.add_wire(p(6, -76), p(6, 80));
    let way = draw(&mut s, p(0, 0), p(12, 0));
    assert_eq!(way, [p(0, 0), p(12, 0)]);
    assert_eq!(joined(&s), [["R1.p", "R2.p"]]);
}

#[test]
fn a_wire_turns_on_no_other_and_runs_along_none() {
    // The plain corner (6, 0) is on a wire; the other one is on a part.
    let mut s = Schematic::new();
    s.add_part(resistor("R1", 0, 0));
    s.add_part(resistor("R2", 6, 10));
    s.add_part(resistor("R3", 6, -9));
    s.add_wire(p(6, -5), p(6, 3));
    draw(&mut s, p(0, 0), p(6, 10));
    assert_eq!(joined(&s), [["R1.p", "R2.p"]]);
    // A wire on the straight line between the two, drawn either way round.
    for (a, b) in [(p(3, 0), p(9, 0)), (p(9, 0), p(3, 0))] {
        let mut s = Schematic::new();
        s.add_part(resistor("R1", 0, 0));
        s.add_part(resistor("R2", 12, 0));
        s.add_wire(a, b);
        draw(&mut s, p(0, 0), p(12, 0));
        assert_eq!(joined(&s), [["R1.p", "R2.p"]]);
        let mut s = Schematic::new();
        s.add_part(resistor("R1", 0, 0));
        s.add_part(resistor("R2", 0, 16));
        s.add_wire(p(a.y, a.x + 4), p(b.y, b.x + 4));
        draw(&mut s, p(0, 4), p(0, 16));
        assert_eq!(joined(&s), [["R1.n", "R2.p"]]);
    }
}

#[test]
fn every_thing_that_connects_is_gone_round() {
    let bare = || {
        let mut s = Schematic::new();
        s.add_part(resistor("R1", 0, 0));
        s.add_part(resistor("R2", 12, 0));
        s
    };
    let c = catalog();
    let straight = |s: &Schematic| way(s, &c, p(0, 0), p(12, 0), false).len() == 2;
    assert!(straight(&bare()));
    let mut with = [bare(), bare(), bare(), bare(), bare()];
    with[0].add_junction(p(6, 0));
    with[1].add_label("x", p(6, 0));
    with[2].add_ground(p(6, 0));
    with[3].add_wire(p(6, 0), p(6, 7));
    with[4].add_wire(p(6, 7), p(6, 0));
    for (k, s) in with.iter().enumerate() {
        assert!(!straight(s), "{k}");
    }
    // A slanted wire is crossed at its points and gone round at its ends.
    let mut slanted = bare();
    slanted.add_wire(p(4, -2), p(8, 2));
    assert!(straight(&slanted));
    let mut touching = bare();
    touching.add_wire(p(6, 0), p(8, 2));
    assert!(!straight(&touching));
}

#[test]
fn a_wire_goes_round_a_part_and_leaves_its_pin_outwards() {
    // From the bottom of R1 to the top of R2 above it: not back through R1.
    let mut s = Schematic::new();
    s.add_part(resistor("R1", 0, 0));
    s.add_part(resistor("R2", 0, -10));
    let way = draw(&mut s, p(0, 4), p(0, -10));
    let c = catalog();
    for part in &s.parts {
        let symbol = c.symbol(&part.kind).unwrap();
        let (low, high) = (symbol.body.0 + part.at, symbol.body.1 + part.at);
        for pair in way.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let inside_x = a.x.max(b.x) > low.x && a.x.min(b.x) < high.x;
            let inside_y = a.y.max(b.y) > low.y && a.y.min(b.y) < high.y;
            assert!(!(inside_x && inside_y), "{} crossed by {a} {b}", part.name);
        }
    }
    assert_eq!(joined(&s), [["R1.n", "R2.p"]]);
}

#[test]
fn a_wire_keeps_off_a_label_s_name_but_for_its_own() {
    let c = catalog();
    let mut s = Schematic::new();
    let label = s.add_label("clock", p(0, 0));
    // To the label, over where it is drawn until then: it moves out of the way.
    let to_it = [p(12, 0), p(0, 0)];
    assert_eq!(way(&s, &c, p(12, 0), p(0, 0), false), to_it);
    let set = |s: &mut Schematic, facing| {
        s.labels.iter_mut().find(|l| l.id == label).unwrap().facing = facing;
    };
    // Unless it was turned that way.
    set(&mut s, Some(Rotation::R0));
    assert!(way(&s, &c, p(12, 0), p(0, 0), false).len() > 2);
    set(&mut s, None);
    // Another wire goes round it: no leg down through the lead or the name.
    let (low, high) = label_places(&s, &c)[&label].area();
    let way = self::way(&s, &c, p(3, -3), p(3, 3), false);
    assert_eq!(way.len(), 4, "{way:?}");
    for leg in way.windows(2).filter(|w| w[0].x == w[1].x) {
        let x = leg[0].x as f32;
        assert!(x < low[0] || x > high[0], "{way:?}");
    }
}

#[test]
fn a_wire_goes_on_from_a_wire_s_end_and_along_the_same_wire() {
    let c = catalog();
    let mut s = Schematic::new();
    s.add_wire(p(0, 0), p(10, 0));
    assert_eq!(way(&s, &c, p(10, 0), p(20, 0), false), [p(10, 0), p(20, 0)]);
    // From its middle: off it at once.
    assert_eq!(
        way(&s, &c, p(5, 0), p(9, 6), false),
        [p(5, 0), p(5, 6), p(9, 6)]
    );
    // Between two of its points: along it, nothing new.
    assert_eq!(way(&s, &c, p(2, 0), p(7, 0), false), [p(2, 0), p(7, 0)]);
}

#[test]
fn where_no_way_is_clear_there_is_none() {
    let c = catalog();
    // One end walled in, then the other.
    let mut s = Schematic::new();
    for (x, y) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        s.add_junction(p(x, y));
    }
    assert_eq!(route(&s, &c, p(0, 0), p(8, 5), false), None);
    assert_eq!(route(&s, &c, p(8, 5), p(0, 0), false), None);
    // But for the other end itself.
    assert_eq!(way(&s, &c, p(0, 0), p(1, 0), false), [p(0, 0), p(1, 0)]);
    // A wall longer than the first look: round it; and one longer than any look.
    for (long, there) in [(60, true), (400, false)] {
        let mut s = Schematic::new();
        for y in -long..=long {
            s.add_junction(p(4, y));
        }
        let way = route(&s, &c, p(0, 0), p(8, 0), false);
        assert_eq!(way.is_some(), there, "{long}");
    }
}

#[test]
fn far_apart_it_is_a_plain_corner_if_that_is_clear() {
    let c = catalog();
    let mut s = Schematic::new();
    let far = p(MAX_COORDINATE, MAX_COORDINATE);
    let near = p(-far.x, -far.y);
    let down = [near, p(near.x, far.y), far];
    let across = [near, p(far.x, near.y), far];
    assert_eq!(way(&s, &c, near, far, true), down);
    // Something on it: the other corner. On both: none.
    s.add_junction(p(near.x, 7));
    assert_eq!(way(&s, &c, near, far, true), across);
    let mut blocked = s.clone();
    blocked.add_wire(p(5, near.y), p(5, 0));
    assert_eq!(route(&blocked, &c, near, far, true), None);
    // Its corner on a wire.
    s.add_wire(p(far.x - 5, near.y), p(far.x, near.y));
    assert_eq!(route(&s, &c, near, far, true), None);
    // A corner in the middle of a slanted wire, whose ends are off the way.
    let mut s = Schematic::new();
    let (from, to) = (p(0, 0), p(600, 600));
    s.add_wire(p(595, -5), p(605, 5));
    assert_eq!(way(&s, &c, from, to, false), [from, p(0, 600), to]);
    // A wire from one end of the sheet to the other is read only where it matters.
    let mut s = Schematic::new();
    s.add_wire(p(near.x, 3), p(far.x, 3));
    s.add_wire(p(4, far.y), p(4, near.y));
    assert_eq!(way(&s, &c, p(6, 1), p(9, 1), false), [p(6, 1), p(9, 1)]);
}

#[test]
fn a_way_stays_on_the_sheet() {
    // Past a pin at the sheet's very edge: round its inner side.
    let c = catalog();
    let edge = MAX_COORDINATE;
    let mut s = Schematic::new();
    s.add_junction(p(5, edge));
    s.add_wire(p(4, edge - 1), p(4, edge - 30));
    let way = self::way(&s, &c, p(0, edge), p(9, edge), false);
    assert!(way.iter().all(|q| q.y <= edge), "{way:?}");
    for leg in way.windows(2) {
        assert!(add_wire(&mut s, leg[0], leg[1]).is_some());
    }
}

#[test]
fn a_wire_does_not_cross_at_a_voltage_probe() {
    let c = catalog();
    let mut s = Schematic::new();
    s.add_part(resistor("R1", 0, 0));
    s.add_part(resistor("R2", 12, 0));
    s.add_part(resistor("R3", 6, -10));
    s.add_wire(p(6, -6), p(6, 20));
    let probe = s.add_voltage_probe(p(6, 0), Rotation::R0);
    draw(&mut s, p(0, 0), p(12, 0));
    let pins: Vec<_> = s
        .parts
        .iter()
        .map(|part| (part.id, c.pins(part).unwrap()))
        .collect();
    let connectivity = connect(&s, &pins).connectivity;
    let probe = s.probe(probe).unwrap();
    let reading = probe_reading(&s, &c, Some(&connectivity), probe);
    assert!(matches!(reading, Reading::Signal(_)), "{reading:?}");
}

/// Numbers for sheets that are the same on every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: i32) -> i32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((self.0 >> 33) % sides as u64) as i32
    }
}

#[test]
fn on_any_sheet_a_wire_joins_its_two_ends_and_nothing_else() {
    let c = catalog();
    let mut dice = Dice(18);
    let (mut bent, mut crossed) = (0, 0);
    for sheet in 0..600 {
        // Resistors, each with a wire from its upper pin, somewhere.
        let mut s = Schematic::new();
        for k in 0..8 {
            let at = p(dice.roll(24), dice.roll(24));
            s.add_part(resistor(&format!("R{k}"), at.x, at.y));
            let long = 3 + dice.roll(14);
            let to = [p(-long, 0), p(long, 0), p(0, -long)][dice.roll(3) as usize];
            s.add_wire(at, at + to);
        }
        let pin = |s: &Schematic, k: usize| c.pins(&s.parts[k]).unwrap()[1].at;
        let (from, to) = (pin(&s, 0), pin(&s, 1));
        let net_of = |nets: &[Net], k: usize| {
            let pin = (s.parts[k].id, 1);
            nets.iter().position(|n| n.pins.contains(&pin)).unwrap()
        };
        let before = nets(&s);
        let (a, b) = (net_of(&before, 0), net_of(&before, 1));
        let sorted = |nets: Vec<Vec<_>>| {
            let mut nets: Vec<Vec<_>> = nets
                .into_iter()
                .map(|mut n: Vec<_>| {
                    n.sort();
                    n
                })
                .collect();
            nets.sort();
            nets
        };
        let mut expected: Vec<_> = before.into_iter().map(|n| n.pins).collect();
        if a != b {
            let other = expected[b].clone();
            expected[a].extend(other);
            expected.remove(b);
        }
        let mut drawn = s.clone();
        let way = self::way(&s, &c, from, to, sheet % 2 == 0);
        for leg in way.windows(2) {
            add_wire(&mut drawn, leg[0], leg[1]);
            let level = leg[0].y == leg[1].y;
            crossed += s
                .wires
                .iter()
                .filter(|w| (w.from.y == w.to.y) != level)
                .filter(|w| {
                    let at = if level {
                        p(w.from.x, leg[0].y)
                    } else {
                        p(leg[0].x, w.from.y)
                    };
                    strictly_inside(at, w.from, w.to) && strictly_inside(at, leg[0], leg[1])
                })
                .count();
        }
        bent += usize::from(way.len() > 3);
        let after = nets(&drawn).into_iter().map(|n| n.pins).collect();
        assert_eq!(sorted(after), sorted(expected), "sheet {sheet}: {way:?}");
    }
    // The sheets were crowded enough to say something.
    assert!(
        bent > 100 && crossed > 100,
        "{bent} bent, {crossed} crossed"
    );
}

#[test]
fn a_wire_goes_round_a_board_and_not_through_it() {
    let c = catalog();
    let mut s = Schematic::new();
    let kind = PartKind::Component("arduino_uno".into());
    s.add_part(Part::new("Uno1", kind.clone(), p(0, 0)));
    let symbol = c.symbol(&kind).unwrap();
    let (low, high) = symbol.body;
    // From above its middle to below it: no pin is on the straight line.
    let x = (low.x + high.x) / 2;
    let way = self::way(&s, &c, p(x, low.y - 3), p(x, high.y + 3), false);
    assert_eq!(way.len(), 4, "{way:?}");
    let side = way.iter().map(|q| q.x).filter(|&q| q != x);
    assert!(side.clone().count() > 0);
    for q in side {
        assert!(q < low.x || q > high.x, "{way:?}");
    }
}

#[test]
fn an_end_among_its_own_wires_is_reached_along_them() {
    let c = catalog();
    let mut s = Schematic::new();
    // A cross of short wires round (0, 0), each going on in a second one.
    for (x, y) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        s.add_wire(p(0, 0), p(x, y));
        s.add_wire(p(x, y), p(6 * x, 6 * y));
    }
    // Two others beside it, which it would join by turning on them: the first on the way
    // to the cross from either side, with a resistor each to tell them by.
    s.add_part(resistor("R1", 9, -3));
    s.add_part(resistor("R2", 3, -12));
    s.add_wire(p(3, -8), p(3, 9));
    s.add_part(resistor("R3", 7, -12));
    s.add_wire(p(7, -8), p(7, 9));
    let before = joined(&s);
    // Something else is on the plain way.
    let other = p(4, -3);
    s.add_junction(other);
    let way = self::way(&s, &c, p(9, -3), p(0, 0), false);
    assert_eq!(way[way.len() - 1], p(0, 0));
    for leg in way.windows(2) {
        assert!(!strictly_inside(other, leg[0], leg[1]), "{way:?}");
        assert!(!leg.contains(&other), "{way:?}");
    }
    for leg in way.windows(2) {
        add_wire(&mut s, leg[0], leg[1]);
    }
    assert_eq!(joined(&s), before);
}

#[test]
fn a_gap_with_a_wire_through_it_is_no_way() {
    let c = catalog();
    let mut s = Schematic::new();
    // A fence between the two ends, with one gap.
    for x in (-20..=32).filter(|&x| x != 6) {
        s.add_junction(p(x, 2));
    }
    let through = |way: &[Point]| {
        way.windows(2)
            .any(|leg| strictly_inside(p(6, 2), leg[0], leg[1]))
    };
    assert!(through(&way(&s, &c, p(0, 0), p(12, 4), false)));
    // A wire along the gap: turning onto it and off it again would join it twice.
    s.add_wire(p(6, -20), p(6, 20));
    let way = self::way(&s, &c, p(0, 0), p(12, 4), false);
    assert!(!through(&way), "{way:?}");
}

#[test]
fn an_end_among_its_own_wires_does_not_use_another_s() {
    let c = catalog();
    let mut s = Schematic::new();
    for (x, y) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        s.add_wire(p(0, 0), p(x, y));
        s.add_wire(p(x, y), p(6 * x, 6 * y));
    }
    let from = p(30, -12);
    assert!(route(&s, &c, from, p(0, 0), false).is_some());
    // A fence with one gap, and another wire along it: as for any other wire, no way.
    for x in (-400..=400).filter(|&x| x != 20) {
        s.add_junction(p(x, -8));
    }
    assert!(route(&s, &c, from, p(0, 0), false).is_some());
    s.add_wire(p(20, -300), p(20, 300));
    assert_eq!(route(&s, &c, from, p(0, 0), false), None);
}
