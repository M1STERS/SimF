//! How net labels are drawn: which way they go, what they take on the sheet, and how
//! they are turned.

use std::collections::BTreeSet;
use std::path::Path;

use simf_schematic::{
    Catalog, Element, ItemId, LABEL_LEAD, LABEL_MARK, LabelPlace, LabelText, Part, PartKind, Point,
    Rotation, Schematic, caption_boxes, copy_items, generate, hit, items_in, label_places,
    mirror_items, paste, rotate_items,
};

const RIGHT: Rotation = Rotation::R0;
const DOWN: Rotation = Rotation::R90;
const LEFT: Rotation = Rotation::R180;
const UP: Rotation = Rotation::R270;

fn catalog() -> Catalog {
    Catalog::new(Vec::new())
}

fn p(x: i32, y: i32) -> Point {
    Point::new(x, y)
}

fn place(s: &Schematic, id: ItemId) -> LabelPlace {
    label_places(s, &catalog())[&id]
}

/// A label `out` at (10, 10) with wires from there to `ends`.
fn with_wires(ends: &[Point]) -> (Schematic, ItemId) {
    let mut s = Schematic::new();
    for &end in ends {
        s.add_wire(p(10, 10), end);
    }
    let id = s.add_label("out", p(10, 10));
    (s, id)
}

#[test]
fn a_label_reaches_the_next_grid_point_and_its_name_is_past_its_mark() {
    let (s, id) = with_wires(&[]);
    let at = place(&s, id);
    assert_eq!(at.facing, RIGHT);
    assert_eq!(LABEL_LEAD, 1.0);
    assert_eq!(at.along(LABEL_LEAD), [11.0, 10.0]);
    assert!(at.text_from()[0] > 11.0 + LABEL_MARK);
    // The box holds the point, the mark and three letters.
    let (low, high) = at.area();
    assert_eq!(low[0], 10.0);
    assert!(high[0] > at.text_from()[0] + 1.0);
    assert!(low[1] < 10.0 && high[1] > 10.0);
}

#[test]
fn a_label_goes_where_nothing_leaves_its_point() {
    for (ends, facing) in [
        // Straight on from the wire that ends there.
        (vec![p(0, 10)], RIGHT),
        (vec![p(20, 10)], LEFT),
        (vec![p(10, 20)], UP),
        (vec![p(10, 0)], DOWN),
        // On a corner, and in the middle of a line.
        (vec![p(20, 10), p(10, 0)], LEFT),
        (vec![p(0, 10), p(20, 10)], UP),
        (vec![p(10, 0), p(10, 20)], RIGHT),
        (vec![p(0, 10), p(20, 10), p(10, 0)], DOWN),
    ] {
        let (s, id) = with_wires(&ends);
        assert_eq!(place(&s, id).facing, facing, "{ends:?}");
    }
    // Inside a wire as at the ends of two.
    let mut s = Schematic::new();
    s.add_wire(p(0, 10), p(20, 10));
    let id = s.add_label("out", p(10, 10));
    assert_eq!(place(&s, id).facing, UP);
    // Away from a ground, and from another label.
    let mut s = Schematic::new();
    s.add_ground(p(0, 0));
    let id = s.add_label("a", p(0, 0));
    assert_eq!(place(&s, id).facing, UP);
    let second = s.add_label("a", p(0, 0));
    assert_eq!(place(&s, id).facing, UP);
    assert_ne!(place(&s, second).facing, UP);
}

#[test]
fn a_label_on_a_pin_goes_away_from_its_part() {
    let mut s = Schematic::new();
    // Its pins at (0, 0) and (0, 4); turned, at (20, 0) and (16, 0).
    let resistor = |name| Part::new(name, PartKind::Element(Element::Resistor), p(0, 0));
    s.add_part(resistor("R1").with_value("1k"));
    let mut lying = resistor("R2").with_value("1k").turned(Rotation::R90, false);
    lying.at = p(20, 0);
    s.add_part(lying);
    let labels = [
        (p(0, 0), UP),
        (p(0, 4), DOWN),
        (p(20, 0), RIGHT),
        (p(16, 0), LEFT),
    ]
    .map(|(at, facing)| (s.add_label("n", at), facing));
    for (id, facing) in labels {
        let at = place(&s, id);
        assert_eq!(at.facing, facing, "{:?}", at.at);
    }
}

#[test]
fn a_label_keeps_off_what_is_drawn() {
    // Free at a wire's end but for a resistor just past it.
    let mut s = Schematic::new();
    s.add_wire(p(0, 2), p(6, 2));
    let id = s.add_label("out", p(6, 2));
    assert_eq!(place(&s, id).facing, RIGHT);
    s.add_part(Part::new(
        "R1",
        PartKind::Element(Element::Resistor),
        p(9, 0),
    ));
    assert_eq!(place(&s, id).facing, UP);
}

#[test]
fn the_names_of_parts_take_room() {
    let c = catalog();
    // A resistor's name and value are beside it; turned, above it, one over the other.
    let mut part = Part::new("Rlong", PartKind::Element(Element::Resistor), p(0, 0));
    part.value = "4k7".into();
    let symbol = c.symbol(&part.kind).unwrap();
    let boxes = caption_boxes(&c, &part, &symbol);
    assert_eq!(boxes.len(), 2);
    let ((name, name_end), (value, _)) = (boxes[0], boxes[1]);
    assert!(name[0] > 0.0 && name_end[0] > name[0] + 2.0, "{boxes:?}");
    assert!(value[1] >= name_end[1] - 0.1, "{boxes:?}");
    let turned = part.clone().turned(Rotation::R90, false);
    let boxes = caption_boxes(&c, &turned, &symbol);
    assert!((boxes[0].1[1] - boxes[1].0[1]).abs() < 1e-3, "{boxes:?}");
    assert!((boxes[0].0[1] - boxes[1].0[1]).abs() > 0.9, "{boxes:?}");
    part.value.clear();
    assert_eq!(caption_boxes(&c, &part, &symbol).len(), 1);

    // A label above a wire, its name level: until a part's name is there.
    let mut s = Schematic::new();
    s.add_wire(p(-20, 6), p(20, 6));
    let id = s.add_label("clock", p(3, 6));
    assert_eq!(place(&s, id).text, LabelText::Level);
    let (low, high) = place(&s, id).area();
    part.at = p(0, 2);
    s.add_part(part);
    let taken = caption_boxes(&c, &s.parts[0], &symbol)[0];
    assert!(taken.1[0] > low[0] && taken.1[1] > low[1] && taken.0[0] < high[0]);
    let at = place(&s, id);
    assert!(at.facing == DOWN || at.text == LabelText::Upwards, "{at:?}");
}

#[test]
fn a_component_is_captioned_by_its_title() {
    let c = Catalog::new(Vec::new());
    let part = |name: &str| Part::new("X1", PartKind::Component(name.into()), p(0, 0));
    assert_eq!(c.caption(&part("dc_voltmeter")), "DC voltmeter");
    assert_eq!(c.caption(&part("not_there")), "not_there");
    let r = Part::new("R1", PartKind::Element(Element::Resistor), p(0, 0)).with_value("4k7");
    assert_eq!(c.caption(&r), "4k7");
    // Of what SimF draws as a box: the whole title where it fits, else its first word.
    assert_eq!(c.caption(&part("74hc595")), "74HC595");
    assert_eq!(c.caption(&part("timer555")), "555 timer");
    assert_eq!(c.caption(&part("ntc")), "NTC");
}

#[test]
fn the_captions_of_the_shipped_components_run_over_no_pin() {
    let c = Catalog::new(Vec::new());
    let mut seen = 0;
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/components");
    for file in std::fs::read_dir(folder).unwrap() {
        let file = file.unwrap().path();
        if file.extension().is_none_or(|e| e != "toml") {
            continue;
        }
        let listed = file.file_stem().unwrap().to_str().unwrap();
        let kind = PartKind::Component(listed.into());
        let part = Part::new("XPART10", kind, p(0, 0));
        let symbol = c.symbol(&part.kind).unwrap();
        for (low, high) in caption_boxes(&c, &part, &symbol) {
            for pin in &symbol.pins {
                let [x, y] = [pin.at.x as f32, pin.at.y as f32];
                let over = low[0] < x && x < high[0] && low[1] < y && y < high[1];
                assert!(!over, "{}: {} {low:?} {high:?}", listed, pin.name);
            }
            seen += 1;
        }
    }
    assert!(seen > 80, "{seen}");
    // The room taken is the title's, not the file name's.
    let ntc = Part::new("X1", PartKind::Component("ntc".into()), p(0, 0));
    let symbol = c
        .symbol(&PartKind::Component("dc_voltmeter".into()))
        .unwrap();
    let width = |part: &Part| {
        let (low, high) = caption_boxes(&c, part, &symbol)[1];
        high[0] - low[0]
    };
    let timer = Part::new("X1", PartKind::Component("timer555".into()), p(0, 0));
    assert!((width(&timer) / width(&ntc) - 9.0 / 3.0).abs() < 1e-3);
}

#[test]
fn a_chip_s_name_is_above_it_and_its_title_below_clear_of_its_pins() {
    let c = Catalog::new(Vec::new());
    for chip in ["74hc595", "timer555", "atmega328p", "relay"] {
        let kind = PartKind::Component(chip.into());
        let symbol = c.symbol(&kind).unwrap();
        let count = symbol.pins.len();
        let rows = count.div_ceil(2) as f32;
        for (turn, mirror) in [
            (Rotation::R0, false),
            (Rotation::R0, true),
            (Rotation::R180, false),
            (Rotation::R180, true),
            (Rotation::R90, false),
            (Rotation::R270, true),
        ] {
            let part = Part::new("U1", kind.clone(), p(0, 0)).turned(turn, mirror);
            let boxes = caption_boxes(&c, &part, &symbol);
            let [(name, name_end), (title, _)] = boxes[..] else {
                panic!("{chip}: {boxes:?}");
            };
            assert!(name_end[1] <= title[1] + 1e-3, "{chip} {turn:?}: {boxes:?}");
            let ends: Vec<_> = c.pins(&part).unwrap().iter().map(|p| p.at.y).collect();
            let (top, bottom) = (*ends.iter().min().unwrap(), *ends.iter().max().unwrap());
            let (top, bottom) = (top as f32, bottom as f32);
            if matches!(turn, Rotation::R0 | Rotation::R180) {
                // Out of the box, whose sides are a step beyond the last pins.
                assert_eq!(bottom - top, rows - 1.0);
                let gaps = [top - 1.0 - name_end[1], title[1] - (bottom + 1.0)];
                for gap in gaps {
                    assert!((0.0..0.5).contains(&gap), "{chip} {turn:?}: {boxes:?}");
                }
                // In the middle of the box, which is as far from both rows of pins.
                let x = c.pins(&part).unwrap().iter().map(|p| p.at.x).sum::<i32>();
                let x = if count.is_multiple_of(2) {
                    x as f32 / count as f32
                } else {
                    continue;
                };
                for (low, high) in &boxes {
                    assert!(((low[0] + high[0]) / 2.0 - x).abs() < 1e-3, "{boxes:?}");
                }
            } else {
                // Turned, its pins are above and below: both at its right, a side a step
                // beyond the last pins, one over the other at half its height.
                let right = c.pins(&part).unwrap().iter().map(|p| p.at.x).max().unwrap();
                for (low, _) in &boxes {
                    let gap = low[0] - (right as f32 + 1.0);
                    assert!((0.0..1.0).contains(&gap), "{chip} {turn:?}: {boxes:?}");
                }
                let middle = (name[1] + boxes[1].1[1]) / 2.0;
                assert!((middle - (top + bottom) / 2.0).abs() < 1e-3, "{boxes:?}");
            }
        }
    }
}

#[test]
fn a_name_above_a_wire_is_level_unless_it_would_run_over_its_neighbour() {
    let mut s = Schematic::new();
    s.add_wire(p(0, 0), p(20, 0));
    let one = s.add_label("clock", p(5, 0));
    assert_eq!(
        (place(&s, one).facing, place(&s, one).text),
        (UP, LabelText::Level)
    );
    let level = place(&s, one).area();
    assert!(level.0[0] < 4.0 && level.1[0] > 6.0, "{level:?}");
    // Two pins side by side, as on a board: names along the labels keep apart.
    let mut s = Schematic::new();
    for x in [0, 1] {
        s.add_wire(p(x, 0), p(x, 9));
    }
    let one = s.add_label("clock", p(0, 0));
    let two = s.add_label("reset", p(1, 0));
    let (one, two) = (place(&s, one), place(&s, two));
    assert_eq!((one.facing, two.facing), (UP, UP));
    assert_eq!(
        (one.text, two.text),
        (LabelText::Upwards, LabelText::Upwards)
    );
    assert!(one.area().1[0] <= two.area().0[0], "{one:?} {two:?}");
}

#[test]
fn a_label_is_found_on_its_lead_its_mark_and_its_name() {
    let (s, id) = with_wires(&[p(0, 10)]);
    let c = catalog();
    let found = |x, y| hit(&s, &c, [x, y], 0.1);
    for x in [10.5, 11.3, 12.2, 13.0] {
        assert_eq!(found(x, 10.0), Some(id), "at {x}");
    }
    assert_eq!(found(10.5, 9.0), None);
    assert_eq!(found(15.0, 10.0), None);
    // A box round the point alone does not take it; one round all of it does.
    assert!(items_in(&s, &c, [9.5, 9.0], [11.5, 11.0]).is_empty());
    assert_eq!(items_in(&s, &c, [9.5, 9.0], [14.0, 11.0]), [id]);
}

#[test]
fn a_label_is_turned_and_mirrored_about_its_point() {
    let c = catalog();
    let (mut s, id) = with_wires(&[p(0, 10)]);
    let ids = BTreeSet::from([id]);
    // From the way it is drawn, clockwise.
    for facing in [DOWN, LEFT, UP, RIGHT] {
        assert!(rotate_items(&mut s, &c, &ids));
        assert_eq!(place(&s, id).facing, facing);
        assert_eq!(s.labels[0].at, p(10, 10));
    }
    assert!(mirror_items(&mut s, &c, &ids));
    assert_eq!(place(&s, id).facing, LEFT);
    assert!(mirror_items(&mut s, &c, &ids));
    assert_eq!(place(&s, id).facing, RIGHT);
    s.labels[0].facing = Some(UP);
    assert!(mirror_items(&mut s, &c, &ids));
    assert_eq!(place(&s, id).facing, UP);
    // With its wire, a way that is set turns along; one that is not stays free.
    let all = BTreeSet::from([id, s.wires[0].id]);
    assert!(rotate_items(&mut s, &c, &all));
    assert_eq!(s.labels[0].facing, Some(RIGHT));
    assert!(mirror_items(&mut s, &c, &all));
    assert_eq!(s.labels[0].facing, Some(LEFT));
    s.labels[0].facing = None;
    assert!(rotate_items(&mut s, &c, &all));
    assert_eq!(s.labels[0].facing, None);
}

#[test]
fn the_way_a_label_goes_is_kept_in_the_file_when_it_is_set() {
    let text = "format = 1\n\n[[label]]\nname = \"a\"\nat = [1, 2]\n";
    let free = Schematic::parse(text).unwrap();
    assert_eq!(free.labels[0].facing, None);
    assert_eq!(free.to_file_text(), text);
    for (degrees, facing) in [(0, RIGHT), (90, DOWN), (180, LEFT), (270, UP)] {
        let set = format!("{text}rotation = {degrees}\n");
        let s = Schematic::parse(&set).unwrap();
        assert_eq!(s.labels[0].facing, Some(facing));
        assert_eq!(s.to_file_text(), set);
        // Copied and pasted too.
        let copied = copy_items(&s, &BTreeSet::from([s.labels[0].id])).unwrap();
        let mut other = Schematic::new();
        paste(&mut other, &copied, p(5, 5)).unwrap();
        assert_eq!(other.labels[0].facing, Some(facing));
    }
    let error = Schematic::parse(&format!("{text}rotation = 45\n")).unwrap_err();
    assert_eq!(
        (error.line, error.message.as_str()),
        (6, "label `a`: `rotation = 45` must be 0, 90, 180 or 270")
    );
}

#[test]
fn the_way_labels_go_does_not_change_a_netlist() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics");
    let c = Catalog::new(vec![
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library"),
    ]);
    let mut labels = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if !simf_schematic::is_schematic(&path) {
            continue;
        }
        let mut s = Schematic::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let before = generate(&s, &c, "t").map(|g| g.text).ok();
        for l in &mut s.labels {
            l.facing = Some(DOWN);
            labels += 1;
        }
        assert_eq!(generate(&s, &c, "t").map(|g| g.text).ok(), before);
    }
    assert!(labels > 5);
}
