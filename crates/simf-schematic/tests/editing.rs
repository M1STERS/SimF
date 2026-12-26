//! Editing: clicks and boxes, placing, wires, moving with connections kept, turning,
//! mirroring, deleting, copying and pasting.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use simf_schematic::{
    Catalog, Document, Element, ItemId, Part, PartKind, Point, Rotation, Schematic, add_wire,
    bounds, connect, copy_items, default_value, delete_items, generate, hit, items_in,
    mirror_items, move_items, name_problem, paste, place_part, rotate_items, rotate_items_about,
    turn_pivot,
};

fn catalog() -> Catalog {
    Catalog::new(Vec::new())
}

fn p(x: i32, y: i32) -> Point {
    Point::new(x, y)
}

/// A resistor whose pins are at `(x, y)` and `(x, y + 4)`.
fn resistor(s: &mut Schematic, name: &str, x: i32, y: i32) -> ItemId {
    s.add_part(Part::new(name, PartKind::Element(Element::Resistor), p(x, y)).with_value("1k"))
}

fn set(ids: &[ItemId]) -> BTreeSet<ItemId> {
    ids.iter().copied().collect()
}

/// The wires as (from, to) pairs, in list order.
fn wires(s: &Schematic) -> Vec<(Point, Point)> {
    s.wires.iter().map(|w| (w.from, w.to)).collect()
}

/// Which pins share a net: for each pin (part name, pin number), the set of pins on its
/// net. Independent of the nets' names.
fn partition(s: &Schematic, catalog: &Catalog) -> BTreeSet<BTreeSet<(String, usize)>> {
    let generated = generate(s, catalog, "t").unwrap_or_else(|e| panic!("{e:?}"));
    let names: HashMap<ItemId, String> = s.parts.iter().map(|p| (p.id, p.name.clone())).collect();
    generated
        .connectivity
        .nets
        .iter()
        .map(|net| {
            net.pins
                .iter()
                .map(|(id, pin)| (names[id].clone(), *pin))
                .collect()
        })
        .collect()
}

#[test]
fn clicks_find_the_item_on_top() {
    let c = catalog();
    let mut s = Schematic::new();
    let r = resistor(&mut s, "R1", 0, 0);
    let w = s.add_wire(p(0, 4), p(6, 4));
    let j = s.add_junction(p(3, 4));
    let l = s.add_label("out", p(6, 4));
    let g = s.add_ground(p(0, 10));
    assert_eq!(hit(&s, &c, [0.0, 2.0], 0.3), Some(r));
    assert_eq!(hit(&s, &c, [1.5, 4.1], 0.3), Some(w));
    assert_eq!(hit(&s, &c, [3.1, 4.0], 0.3), Some(j));
    assert_eq!(hit(&s, &c, [6.6, 3.5], 0.3), Some(l));
    assert_eq!(hit(&s, &c, [0.0, 10.5], 0.3), Some(g));
    assert_eq!(hit(&s, &c, [20.0, 20.0], 0.3), None);
    // Beside the wire, further than the tolerance.
    assert_eq!(hit(&s, &c, [1.5, 5.0], 0.3), None);
    // On the wire's line but past its end, where the label is: the label, and nothing
    // without it.
    assert_eq!(hit(&s, &c, [8.5, 4.0], 0.3), Some(l));
    let mut bare = s.clone();
    bare.remove(l);
    assert_eq!(hit(&bare, &c, [8.5, 4.0], 0.3), None);
    // Two resistors on top of each other: the one drawn last.
    let r2 = resistor(&mut s, "R2", 0, 0);
    assert_eq!(hit(&s, &c, [0.0, 2.0], 0.3), Some(r2));
}

#[test]
fn a_box_takes_what_lies_entirely_inside() {
    let c = catalog();
    let mut s = Schematic::new();
    let r = resistor(&mut s, "R1", 0, 0);
    let inside = s.add_wire(p(0, 4), p(4, 4));
    let _across = s.add_wire(p(4, 4), p(20, 4));
    let l = s.add_label("a", p(2, 6));
    assert_eq!(items_in(&s, &c, [-2.0, -1.0], [5.0, 7.0]), [r, inside, l]);
    // Corners in any order.
    assert_eq!(items_in(&s, &c, [5.0, 7.0], [-2.0, -1.0]), [r, inside, l]);
    // Half of the resistor: not taken.
    assert_eq!(items_in(&s, &c, [-2.0, -1.0], [5.0, 2.0]), []);
}

#[test]
fn new_parts_get_free_names_and_values_that_run() {
    let mut s = Schematic::new();
    let r = PartKind::Element(Element::Resistor);
    let a = place_part(&mut s, &catalog(), r.clone(), p(0, 0), Rotation::R90, true);
    let b = place_part(&mut s, &catalog(), r, p(4, 0), Rotation::R0, false);
    let x = place_part(
        &mut s,
        &catalog(),
        PartKind::Component("potentiometer".into()),
        p(8, 0),
        Rotation::R0,
        false,
    );
    let names: Vec<&str> = [a, b, x]
        .iter()
        .map(|&id| s.part(id).unwrap().name.as_str())
        .collect();
    assert_eq!(names, ["R1", "R2", "POT1"]);
    let first = s.part(a).unwrap();
    assert_eq!(first.value, "1k");
    assert_eq!((first.rotation, first.mirror), (Rotation::R90, true));
    assert_eq!(s.part(x).unwrap().value, "");
    // The values new elements start with.
    let values: Vec<(char, &str)> = Element::ALL
        .iter()
        .map(|&e| (e.letter(), default_value(e)))
        .collect();
    assert_eq!(
        values,
        [
            ('R', "1k"),
            ('C', "1u"),
            ('L', "1m"),
            ('D', ""),
            ('V', "5"),
            ('I', "1m"),
            ('B', "V=0"),
            ('E', "1"),
            ('G', "1"),
            ('F', ""),
            ('H', ""),
            ('S', ""),
            ('W', ""),
            ('Q', ""),
            ('M', ""),
        ]
    );
    // Every value given runs: a sheet of one element of each with a default and a
    // resistor to ground is read by the netlist.
    for e in Element::ALL {
        let value = default_value(e);
        if value.is_empty() {
            continue;
        }
        let mut s = Schematic::new();
        place_part(
            &mut s,
            &catalog(),
            PartKind::Element(e),
            p(0, 0),
            Rotation::R0,
            false,
        );
        s.command = ".op".into();
        let generated = generate(&s, &catalog(), "t").unwrap();
        let text = generated.text;
        // Unconnected pins get their own nets; tie every node to ground with resistors
        // so the operating point exists.
        let nodes: BTreeSet<&str> = text
            .lines()
            .nth(1)
            .unwrap()
            .split_whitespace()
            .skip(1)
            .take(e.pins().len())
            .collect();
        let mut ties = String::new();
        for (k, node) in nodes.iter().enumerate() {
            ties.push_str(&format!("RT{k} {node} 0 1k\n"));
        }
        let text = text.replace(".op", &format!("{ties}.op"));
        simf_netlist::parse_with(&text, Path::new("."), &Default::default())
            .unwrap_or_else(|e| panic!("{text}\n{e}"));
    }
}

#[test]
fn names_are_checked_as_the_netlist_checks_them() {
    let mut s = Schematic::new();
    let r1 = resistor(&mut s, "R1", 0, 0);
    let r2 = resistor(&mut s, "R2", 4, 0);
    assert_eq!(name_problem(&s, r1, "R1"), None);
    assert_eq!(name_problem(&s, r1, "Rload"), None);
    // The netlist speaks of the later part, naming the first: R1 is first here.
    assert_eq!(
        name_problem(&s, r1, "r2").as_deref(),
        Some("two parts are named `R2` and `r2`: names differ in more than case")
    );
    assert_eq!(
        name_problem(&s, r2, "r1").as_deref(),
        Some("two parts are named `r1` and `R1`: names differ in more than case")
    );
    for (id, name) in [(r1, "r2"), (r2, "r1")] {
        let mut renamed = s.clone();
        renamed.part_mut(id).unwrap().name = name.into();
        let problems = generate(&renamed, &catalog(), "t").unwrap_err();
        assert_eq!(
            Some(problems[0].message.as_str()),
            name_problem(&s, id, name).as_deref()
        );
    }
    // C1 is fine for a resistor (RC1 in the netlist), unless that is R2's netlist name.
    assert_eq!(name_problem(&s, r1, "C1"), None);
    s.part_mut(r2).unwrap().name = "RC1".into();
    assert_eq!(
        name_problem(&s, r1, "C1").as_deref(),
        Some("parts `C1` and `RC1` would both be `RC1` in the netlist: rename one")
    );
    assert_eq!(
        name_problem(&s, r1, "R 1").as_deref(),
        Some("part `R 1`: a name is letters, digits and _, starting with a letter")
    );
    // The same messages as the netlist gives.
    s.part_mut(r1).unwrap().name = "C1".into();
    let problems = generate(&s, &catalog(), "t").unwrap_err();
    assert_eq!(
        problems[0].message,
        "parts `C1` and `RC1` would both be `RC1` in the netlist: rename one"
    );
    s.part_mut(r1).unwrap().name = "R 1".into();
    let problems = generate(&s, &catalog(), "t").unwrap_err();
    assert_eq!(
        Some(problems[0].message.as_str()),
        name_problem(&s, r1, "R 1").as_deref()
    );
}

#[test]
fn wires_of_no_length_are_not_drawn_and_overlaps_join() {
    let mut s = Schematic::new();
    assert_eq!(add_wire(&mut s, p(1, 1), p(1, 1)), None);
    let a = add_wire(&mut s, p(0, 0), p(4, 0)).unwrap();
    // Overlapping: joins, keeps the first wire's id.
    assert_eq!(add_wire(&mut s, p(6, 0), p(2, 0)), Some(a));
    assert_eq!(wires(&s), [(p(0, 0), p(6, 0))]);
    // Inside it: nothing changes.
    assert_eq!(add_wire(&mut s, p(1, 0), p(3, 0)), Some(a));
    assert_eq!(wires(&s), [(p(0, 0), p(6, 0))]);
    // End to end: two wires.
    let b = add_wire(&mut s, p(6, 0), p(9, 0)).unwrap();
    assert_ne!(a, b);
    // Across, and parallel beside: not joined.
    add_wire(&mut s, p(3, -2), p(3, 2)).unwrap();
    add_wire(&mut s, p(0, 1), p(6, 1)).unwrap();
    assert_eq!(s.wires.len(), 4);
    // One wire over two: all three become one.
    let mut s = Schematic::new();
    let first = add_wire(&mut s, p(0, 0), p(2, 0)).unwrap();
    add_wire(&mut s, p(4, 0), p(6, 0)).unwrap();
    assert_eq!(add_wire(&mut s, p(1, 0), p(5, 0)), Some(first));
    assert_eq!(wires(&s), [(p(0, 0), p(6, 0))]);
    // Slanted wires join too.
    let mut s = Schematic::new();
    add_wire(&mut s, p(0, 0), p(2, 2)).unwrap();
    add_wire(&mut s, p(1, 1), p(3, 3)).unwrap();
    assert_eq!(wires(&s), [(p(0, 0), p(3, 3))]);
    // A wire with one end on the new one's line, the other off it: not joined.
    let mut s = Schematic::new();
    add_wire(&mut s, p(1, 0), p(3, 1)).unwrap();
    add_wire(&mut s, p(0, 0), p(4, 0)).unwrap();
    assert_eq!(s.wires.len(), 2);
}

#[test]
fn a_moved_part_takes_its_wire_ends_and_keeps_them_square() {
    let c = catalog();
    let mut s = Schematic::new();
    let r = resistor(&mut s, "R1", 0, 0); // pins (0, 0) and (0, 4)
    s.add_wire(p(0, 4), p(6, 4)); // horizontal, from the lower pin
    s.add_wire(p(0, -4), p(0, 0)); // vertical, to the upper pin
    let label = s.add_label("top", p(0, -4)); // on the vertical wire's far end
    let pinned = s.add_label("bottom", p(0, 4)); // on the lower pin
    resistor(&mut s, "R2", 6, 4);
    let before = partition(&s, &c);

    // Sideways: the horizontal wire just stretches; the vertical one stays square:
    // a corner at its far end, so it still leaves the pin upwards.
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[r]), p(2, 0)));
    assert_eq!(
        wires(&moved),
        [
            (p(2, 4), p(6, 4)),
            (p(0, -4), p(2, -4)),
            (p(2, -4), p(2, 0))
        ]
    );
    assert_eq!(moved.part(r).unwrap().at, p(2, 0));
    assert_eq!(partition(&moved, &c), before);
    // The label on the pin went with it; the other one stayed.
    let at = |s: &Schematic, id| s.labels.iter().find(|l| l.id == id).unwrap().at;
    assert_eq!(at(&moved, pinned), p(2, 4));
    assert_eq!(at(&moved, label), p(0, -4));

    // Down: the vertical wire stretches. A corner for the horizontal one would run
    // through R2's body (at its far end) or R1's (at the pin): it turns slanted.
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[r]), p(0, 3)));
    assert_eq!(wires(&moved), [(p(0, 7), p(6, 4)), (p(0, -4), p(0, 3))]);
    assert_eq!(partition(&moved, &c), before);

    // Onto the wire's far end: the wire, now of no length, goes.
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[r]), p(0, -4)));
    assert!(!wires(&moved).contains(&(p(0, -4), p(0, -4))));
    assert_eq!(moved.wires.len(), 2);
}

#[test]
fn corners_go_where_nothing_else_is() {
    let c = catalog();
    // A label at a wire's end, moved down: the corner goes at the far end, so the wire
    // still leaves the label sideways.
    let mut s = Schematic::new();
    s.add_wire(p(0, 4), p(6, 4));
    let l = s.add_label("a", p(0, 4));
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[l]), p(0, 3)));
    assert_eq!(wires(&moved), [(p(6, 7), p(6, 4)), (p(6, 7), p(0, 7))]);
    // Something on that path (a ground at (6, 6)): the corner goes at the label.
    s.add_ground(p(6, 6));
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[l]), p(0, 3)));
    assert_eq!(wires(&moved), [(p(0, 4), p(6, 4)), (p(0, 4), p(0, 7))]);
    // Both paths blocked (a junction at (0, 5) too): slanted.
    s.add_junction(p(0, 5));
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[l]), p(0, 3)));
    assert_eq!(wires(&moved), [(p(0, 7), p(6, 4))]);
    // A corner never lands on another connection point.
    let mut s = Schematic::new();
    s.add_wire(p(0, 4), p(6, 4));
    let l = s.add_label("a", p(0, 4));
    s.add_label("b", p(6, 7));
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[l]), p(0, 3)));
    assert_eq!(wires(&moved), [(p(0, 4), p(6, 4)), (p(0, 4), p(0, 7))]);
}

#[test]
fn a_pin_leaving_a_pin_or_a_wire_it_touched_draws_a_wire_back() {
    let c = catalog();
    let mut s = Schematic::new();
    let r1 = resistor(&mut s, "R1", 0, 0); // pins (0, 0) and (0, 4)
    resistor(&mut s, "R2", 0, 4); // its upper pin on R1's lower pin, no wire
    s.add_wire(p(-4, 0), p(4, 0)); // R1's upper pin on this wire's inside
    let before = partition(&s, &c);
    // Straight away: one wire each; the one along the wire the pin was on joins it.
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[r1]), p(6, 0)));
    assert_eq!(wires(&moved), [(p(-4, 0), p(6, 0)), (p(0, 4), p(6, 4))]);
    assert_eq!(partition(&moved, &c), before);
    // Diagonally: two wires each, square.
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[r1]), p(6, -8)));
    assert_eq!(moved.wires.len(), 5, "{:?}", wires(&moved));
    assert!(
        moved
            .wires
            .iter()
            .all(|w| w.from.x == w.to.x || w.from.y == w.to.y),
        "{:?}",
        wires(&moved)
    );
    assert_eq!(partition(&moved, &c), before);
}

#[test]
fn slanted_wires_follow_straight_and_wires_between_moved_things_move_whole() {
    let c = catalog();
    let mut s = Schematic::new();
    let r1 = resistor(&mut s, "R1", 0, 0);
    let r2 = resistor(&mut s, "R2", 6, 0);
    s.add_wire(p(0, 4), p(6, 4)); // between the two lower pins
    s.add_wire(p(0, 0), p(-3, -3)); // slanted
    assert!(move_items(&mut s, &c, &set(&[r1, r2]), p(1, 2)));
    assert_eq!(wires(&s), [(p(1, 6), p(7, 6)), (p(1, 2), p(-3, -3))]);
    // Off the sheet: nothing moves.
    let before = s.clone();
    assert!(!move_items(&mut s, &c, &set(&[r1]), p(2_000_000, 0)));
    assert_eq!(s, before);
    // A wire alone, too.
    let w = s.wires[0].id;
    assert!(!move_items(&mut s, &c, &set(&[w]), p(0, -2_000_000)));
    assert_eq!(s, before);
    // No move, no change.
    assert!(!move_items(&mut s, &c, &set(&[r1]), p(0, 0)));
}

/// The pins' groups as a set, to compare before and after.
fn groups(s: &Schematic, c: &Catalog) -> BTreeSet<BTreeSet<(String, usize)>> {
    pin_groups(s, c).into_iter().collect()
}

#[test]
fn a_wire_moved_whole_keeps_what_lay_on_it() {
    let c = catalog();
    let mut s = Schematic::new();
    let w = s.add_wire(p(0, 0), p(10, 0));
    resistor(&mut s, "R1", 0, 0); // a pin at the wire's end
    resistor(&mut s, "R2", 4, 0); // a pin on its inside
    s.add_wire(p(8, 0), p(8, 6)); // a wire's end on its inside...
    resistor(&mut s, "R3", 8, 6); // ...going to R3
    s.add_label("n", p(6, 0)); // a label on its inside...
    resistor(&mut s, "R4", 20, 0);
    s.add_label("n", p(20, 0)); // ...naming R4's pin
    let before = groups(&s, &c);
    assert!(before.iter().any(|g| g.len() == 4), "{before:?}");
    for delta in [p(0, -2), p(3, -2), p(5, 0), p(-2, 0)] {
        let mut moved = s.clone();
        assert!(move_items(&mut moved, &c, &set(&[w]), delta));
        assert_eq!(
            groups(&moved, &c),
            before,
            "by {delta}: {:?}",
            wires(&moved)
        );
    }
}

#[test]
fn a_stretched_wire_keeps_what_lay_on_it() {
    let c = catalog();
    // Shrinking past a pin on its inside.
    let mut s = Schematic::new();
    resistor(&mut s, "R3", 0, -4); // lower pin at (0, 0)
    s.add_wire(p(0, 0), p(10, 0));
    let r1 = resistor(&mut s, "R1", 10, 0);
    resistor(&mut s, "R2", 5, 0); // on the inside
    let before = groups(&s, &c);
    for delta in [p(-7, 0), p(-7, 2), p(3, 0), p(0, -2), p(-12, 3)] {
        let mut moved = s.clone();
        assert!(move_items(&mut moved, &c, &set(&[r1]), delta));
        assert_eq!(
            groups(&moved, &c),
            before,
            "by {delta}: {:?}",
            wires(&moved)
        );
    }
    // Shrinking back over its own piece: one wire again, not two on top of each other.
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[r1]), p(-7, 0)));
    assert_eq!(wires(&moved), [(p(0, 0), p(5, 0))]);
    // A moved pin on the inside of a wire that gets a corner.
    let mut s = Schematic::new();
    s.add_wire(p(0, 4), p(10, 4));
    let a = resistor(&mut s, "R1", 0, 0); // lower pin at the wire's end
    let b = resistor(&mut s, "R2", 5, 0); // lower pin on its inside
    resistor(&mut s, "R3", 10, 4);
    let before = groups(&s, &c);
    for delta in [p(0, -2), p(0, 2), p(-3, -2), p(2, 0)] {
        let mut moved = s.clone();
        assert!(move_items(&mut moved, &c, &set(&[a, b]), delta));
        assert_eq!(
            groups(&moved, &c),
            before,
            "by {delta}: {:?}",
            wires(&moved)
        );
    }
    // A ground on the inside, a junction where another wire crosses: kept too.
    let mut s = Schematic::new();
    s.add_wire(p(0, 4), p(10, 4));
    let a = resistor(&mut s, "R1", 0, 0);
    s.add_ground(p(3, 4));
    s.add_wire(p(6, 2), p(6, 8));
    s.add_junction(p(6, 4));
    resistor(&mut s, "R2", 6, 8);
    let before = groups(&s, &c);
    for delta in [p(0, -2), p(4, 0), p(8, 0), p(-3, 5)] {
        let mut moved = s.clone();
        assert!(move_items(&mut moved, &c, &set(&[a]), delta));
        assert_eq!(
            groups(&moved, &c),
            before,
            "by {delta}: {:?}",
            wires(&moved)
        );
    }
    // The wire is cut at the ground and at the junction: the pieces between them stay
    // as they were, only the one at the pin moves.
    let mut moved = s.clone();
    assert!(move_items(&mut moved, &c, &set(&[a]), p(0, -2)));
    let after = wires(&moved);
    for piece in [(p(3, 4), p(6, 4)), (p(6, 4), p(10, 4))] {
        assert!(after.contains(&piece), "{piece:?} in {after:?}");
    }
}

#[test]
fn joining_wires_keeps_a_t_on_either() {
    let c = catalog();
    let mut s = Schematic::new();
    s.add_wire(p(4, -3), p(4, 3)); // the T's upright...
    s.add_wire(p(0, 0), p(4, 0)); // ...its end, on the upright's inside
    resistor(&mut s, "R1", 0, 0);
    resistor(&mut s, "R2", 4, 3);
    let before = groups(&s, &c);
    // Along the second wire, over its end: joining them would leave the upright only
    // crossing the joined wire.
    add_wire(&mut s, p(2, 0), p(8, 0));
    assert_eq!(groups(&s, &c), before, "{:?}", wires(&s));
    assert_eq!(s.wires.len(), 3);
    // Overlaps away from any T still join.
    add_wire(&mut s, p(6, 0), p(10, 0));
    assert_eq!(s.wires.len(), 3, "{:?}", wires(&s));
    assert!(wires(&s).contains(&(p(2, 0), p(10, 0))), "{:?}", wires(&s));
}

#[test]
fn moving_any_part_of_the_examples_keeps_every_connection() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics");
    for name in [
        "uno_pot_led",
        "pot_led",
        "divider_pot",
        "rc_filter",
        "symbols",
    ] {
        let s = Schematic::load(dir.join(format!("{name}.simf"))).unwrap();
        let c = Catalog::for_folder(&dir, &[]);
        let before = pin_groups(&s, &c);
        for part in &s.parts {
            // Small steps, and far: a wire stretched across the sheet may pass over
            // other things and join them, as drawn; but no connection is ever lost.
            for delta in [p(0, 3), p(-5, 0), p(2, 7), p(0, 40), p(-40, 0), p(-37, -45)] {
                let mut moved = s.clone();
                assert!(move_items(&mut moved, &c, &set(&[part.id]), delta));
                let after = pin_groups(&moved, &c);
                for group in &before {
                    assert!(
                        after.iter().any(|g| group.is_subset(g)),
                        "{name}: {} by {delta} split {group:?}
{}",
                        part.name,
                        moved.to_file_text()
                    );
                }
            }
        }
    }
}

/// Which pins are connected, whatever mistakes the sheet has: the pins of each net.
fn pin_groups(s: &Schematic, c: &Catalog) -> Vec<BTreeSet<(String, usize)>> {
    let pins: Vec<_> = s
        .parts
        .iter()
        .filter_map(|p| Some((p.id, c.pins(p).ok()?)))
        .collect();
    let names: HashMap<ItemId, String> = s.parts.iter().map(|p| (p.id, p.name.clone())).collect();
    connect(s, &pins)
        .connectivity
        .nets
        .iter()
        .map(|net| {
            net.pins
                .iter()
                .map(|(id, pin)| (names[id].clone(), *pin))
                .collect()
        })
        .collect()
}

#[test]
fn one_part_turns_and_mirrors_about_its_position() {
    let c = catalog();
    let mut s = Schematic::new();
    let q = s.add_part(Part::new("Q1", PartKind::Element(Element::Bjt), p(5, 5)).with_value("QN"));
    for _ in 0..8 {
        let before = c.pins(s.part(q).unwrap()).unwrap();
        let at = s.part(q).unwrap().at;
        // Mirroring swaps left and right on the sheet, about the part's position.
        assert!(mirror_items(&mut s, &c, &set(&[q])));
        let after = c.pins(s.part(q).unwrap()).unwrap();
        for (b, a) in before.iter().zip(&after) {
            assert_eq!(a.at, p(2 * at.x - b.at.x, b.at.y), "{:?}", s.part(q));
        }
        // Turning takes right to down, about the part's position.
        assert!(rotate_items(&mut s, &c, &set(&[q])));
        let turned = c.pins(s.part(q).unwrap()).unwrap();
        for (a, t) in after.iter().zip(&turned) {
            let d = a.at - at;
            assert_eq!(t.at, at + p(-d.y, d.x));
        }
        assert_eq!(s.part(q).unwrap().at, at);
    }
}

#[test]
fn several_items_turn_about_their_middle() {
    let c = catalog();
    let mut s = Schematic::new();
    let w = s.add_wire(p(0, 0), p(4, 0));
    let l = s.add_label("a", p(4, 0));
    let r = resistor(&mut s, "R1", 4, 0);
    let ids = set(&[w, l, r]);
    let start = s.clone();
    // Bounds (0,0)-(5,4) round the resistor's body: the middle (2.5, 2) would take
    // grid points off the grid, so the turn is about (2, 2).
    assert_eq!(bounds(&s, &c, Some(&ids)), Some((p(0, 0), p(5, 4))));
    let pivot = turn_pivot(&s, &c, &ids).unwrap();
    let middle = p(2, 2);
    assert!(rotate_items(&mut s, &c, &ids));
    let turn = |q: Point| middle + p(-(q.y - middle.y), q.x - middle.x);
    assert_eq!(wires(&s), [(turn(p(0, 0)), turn(p(4, 0)))]);
    assert_eq!(s.labels[0].at, turn(p(4, 0)));
    assert_eq!(s.part(r).unwrap().at, turn(p(4, 0)));
    assert_eq!(s.part(r).unwrap().rotation, Rotation::R90);
    // The connections hold: the resistor's pin is still on the wire's end.
    let pins = c.pins(s.part(r).unwrap()).unwrap();
    assert_eq!(pins[0].at, s.wires[0].to);
    // Four turns about the same pivot, or two mirrors, give the start back.
    for _ in 0..3 {
        assert!(rotate_items_about(&mut s, &c, &ids, pivot));
    }
    assert_eq!(s, start);
    // About its own middle each time, the group would wander: the pivot is kept.
    let mut wandering = start.clone();
    for _ in 0..4 {
        assert!(rotate_items(&mut wandering, &c, &ids));
    }
    assert_ne!(wandering, start);
    assert!(mirror_items(&mut s, &c, &ids));
    assert_ne!(s, start);
    let pins = c.pins(s.part(r).unwrap()).unwrap();
    assert_eq!(pins[0].at, s.wires[0].to);
    assert!(mirror_items(&mut s, &c, &ids));
    assert_eq!(s, start);

    // A middle half way between grid points that keeps them on the grid, (2.5, 1.5):
    // the turn is about it, and the group's middle stays there.
    let mut s = Schematic::new();
    let a = s.add_wire(p(0, 0), p(5, 0));
    let b = s.add_wire(p(0, 3), p(5, 3));
    let ids = set(&[a, b]);
    let start = s.clone();
    assert!(rotate_items(&mut s, &c, &ids));
    assert_eq!(
        wires(&s),
        [(p(4, -1), p(4, 4)), (p(1, -1), p(1, 4))],
        "{:?}",
        wires(&s)
    );
    for _ in 0..3 {
        assert!(rotate_items(&mut s, &c, &ids));
    }
    assert_eq!(s, start);
}

#[test]
fn deleting_a_part_leaves_its_wires() {
    let mut s = Schematic::new();
    let r = resistor(&mut s, "R1", 0, 0);
    s.add_wire(p(0, 4), p(6, 4));
    assert!(delete_items(&mut s, &set(&[r])));
    assert!(s.parts.is_empty());
    assert_eq!(s.wires.len(), 1);
    assert!(!delete_items(&mut s, &set(&[r])));
}

#[test]
fn copies_paste_at_the_pointer_with_free_names() {
    let mut s = Schematic::new();
    let r = resistor(&mut s, "R1", 2, 3);
    let x = s.add_part(
        Part::new("XPOT", PartKind::Component("potentiometer".into()), p(8, 3))
            .with_parameter("position", "0.2"),
    );
    let w = s.add_wire(p(2, 7), p(8, 7));
    let g = s.add_ground(p(8, 9));
    let text = copy_items(&s, &set(&[r, x, w, g])).unwrap();
    assert!(text.starts_with("format = 1"), "{text}");
    let added = paste(&mut s, &text, p(20, 30)).unwrap();
    assert_eq!(added.len(), 4);
    let names: Vec<&str> = s.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["R1", "XPOT", "R2", "XPOT1"]);
    // The top-left point (2, 3) lands at (20, 30): everything moves by (18, 27).
    assert_eq!(s.parts[2].at, p(20, 30));
    assert_eq!(s.parts[3].at, p(26, 30));
    assert_eq!(s.parts[3].parameters["position"], "0.2");
    assert_eq!(wires(&s)[1], (p(20, 34), p(26, 34)));
    assert_eq!(s.grounds[1].at, p(26, 36));
    // Into another sheet: names kept.
    let mut other = Schematic::new();
    paste(&mut other, &text, p(0, 0)).unwrap();
    assert_eq!(other.parts[0].name, "R1");
    // Not a schematic, or nothing chosen.
    assert!(paste(&mut s, "hello", p(0, 0)).is_err());
    assert_eq!(copy_items(&s, &set(&[])), None);
    assert_eq!(paste(&mut other, "format = 1\n", p(0, 0)), Ok(Vec::new()));
}

#[test]
fn a_pasted_part_whose_netlist_name_is_taken_gets_a_free_name() {
    // An old file's `XLED1` and a copied `LED1` would both be `XLED1` in the netlist.
    let led = || PartKind::Component("led".into());
    let mut s = Schematic::new();
    s.add_part(Part::new("XLED1", led(), p(0, 0)));
    let mut source = Schematic::new();
    let copied = source.add_part(Part::new("LED1", led(), p(0, 0)));
    let text = copy_items(&source, &set(&[copied])).unwrap();
    paste(&mut s, &text, p(10, 0)).unwrap();
    let names: Vec<&str> = s.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["XLED1", "LED2"]);
    assert_eq!(s.parts[1].netlist_name(), "XLED2");
}

#[test]
fn each_edit_is_one_undo_step() {
    let c = catalog();
    let mut d = Document::default();
    d.change("place", |s| {
        place_part(
            s,
            &catalog(),
            PartKind::Element(Element::Resistor),
            p(0, 0),
            Rotation::R0,
            false,
        );
    });
    d.change("wire", |s| {
        add_wire(s, p(0, 4), p(6, 4));
    });
    let r = d.schematic().parts[0].id;
    let before = d.schematic().clone();
    assert!(d.change("move", |s| {
        move_items(s, &c, &set(&[r]), p(1, 1));
    }));
    // The move made a corner: two wires now.
    assert_eq!(d.schematic().wires.len(), 2);
    assert!(d.undo());
    assert_eq!(d.schematic(), &before);
}

#[test]
fn wires_end_where_something_connects() {
    let c = catalog();
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, 0);
    s.add_wire(p(10, 0), p(14, 0));
    s.add_label("a", p(20, 0));
    s.add_ground(p(30, 0));
    s.add_junction(p(40, 0));
    for at in [
        p(0, 0),
        p(0, 4),
        p(10, 0),
        p(12, 0),
        p(14, 0),
        p(20, 0),
        p(30, 0),
        p(40, 0),
    ] {
        assert!(simf_schematic::is_connection_point(&s, &c, at), "{at}");
    }
    for at in [p(0, 2), p(15, 0), p(12, 1), p(41, 0)] {
        assert!(!simf_schematic::is_connection_point(&s, &c, at), "{at}");
    }
}
