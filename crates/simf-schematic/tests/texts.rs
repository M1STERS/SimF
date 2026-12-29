//! Texts on the sheet: titles and notes, which connect nothing.

use std::collections::BTreeSet;

use simf_schematic::{
    Catalog, Element, Item, ItemId, Part, PartKind, Point, Schematic, TextSize, all_items, bounds,
    copy_items, delete_items, generate, hit, is_connection_point, items_in, mirror_items,
    move_items, paste, rotate_items, rotate_items_about, turn_pivot,
};

fn catalog() -> Catalog {
    Catalog::new(Vec::new())
}

fn p(x: i32, y: i32) -> Point {
    Point::new(x, y)
}

fn set(ids: &[ItemId]) -> BTreeSet<ItemId> {
    ids.iter().copied().collect()
}

/// A resistor whose pins are at `(x, y)` and `(x, y + 4)`.
fn resistor(s: &mut Schematic, name: &str, x: i32, y: i32) -> ItemId {
    s.add_part(Part::new(name, PartKind::Element(Element::Resistor), p(x, y)).with_value("1k"))
}

const FILE: &str = "format = 1\n\n[[text]]\nat = [2, -3]\ntext = \"Sensor\\nof \\\"light\\\"\"\n\n[[text]]\nat = [2, -6]\ntext = \"Project II\"\nsize = \"title\"\n";

#[test]
fn a_file_keeps_its_texts() {
    let s = Schematic::parse(FILE).unwrap();
    assert_eq!(s.texts.len(), 2);
    assert_eq!(s.texts[0].text, "Sensor\nof \"light\"");
    assert_eq!(
        (s.texts[0].at, s.texts[0].size),
        (p(2, -3), TextSize::Normal)
    );
    assert_eq!(
        (s.texts[1].at, s.texts[1].size),
        (p(2, -6), TextSize::Title)
    );
    let again = Schematic::parse(&s.to_file_text()).unwrap();
    assert_eq!(again, s);
    assert_eq!(again.to_file_text(), s.to_file_text());
    // Each size has its word, and comes back from it.
    for size in TextSize::ALL {
        let mut s = Schematic::new();
        s.add_text("a", p(0, 0), size);
        assert_eq!(
            Schematic::parse(&s.to_file_text()).unwrap().texts[0].size,
            size
        );
    }
}

#[test]
fn a_file_without_texts_does_not_name_them() {
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, 0);
    assert!(!s.to_file_text().contains("text"));
}

#[test]
fn a_wrong_text_is_refused_at_its_line() {
    let e = Schematic::parse("format = 1\n[[text]]\nat = [0, 0]\ntext = \"a\"\nsize = \"huge\"\n")
        .unwrap_err();
    assert_eq!(e.line, 5);
    assert_eq!(
        e.message,
        "`size = \"huge\"` of a text must be normal, heading or title"
    );
    let e = Schematic::parse("format = 1\n[[text]]\nat = [0, 0]\ntext = \" \"\n").unwrap_err();
    assert_eq!((e.line, e.message.as_str()), (2, "a text has no words"));
    let e =
        Schematic::parse("format = 1\n[[text]]\nat = [0, 9999999]\ntext = \"a\"\n").unwrap_err();
    assert!(e.message.contains("too far out"), "{e}");
}

/// Two resistors in series from `in` to ground, and the same with texts over everything.
fn with_and_without() -> (Schematic, Schematic) {
    let mut bare = Schematic::new();
    resistor(&mut bare, "R1", 0, 0);
    resistor(&mut bare, "R2", 0, 4);
    bare.add_label("in", p(0, 0));
    bare.add_ground(p(0, 8));
    bare.add_wire(p(0, 4), p(6, 4));
    let mut noted = bare.clone();
    noted.add_text("in", p(0, 4), TextSize::Title);
    noted.add_text(".end\nR3 0 0 1", p(3, 4), TextSize::Normal);
    (bare, noted)
}

#[test]
fn a_text_is_not_in_the_circuit() {
    let (bare, noted) = with_and_without();
    let c = catalog();
    let text = |s: &Schematic| {
        generate(s, &c, "t")
            .unwrap_or_else(|e| panic!("{e:?}"))
            .text
    };
    assert_eq!(text(&noted), text(&bare));
    let mut alone = Schematic::new();
    alone.add_text("a", p(1, 1), TextSize::Normal);
    assert!(!is_connection_point(&alone, &c, p(1, 1)));
}

#[test]
fn a_moved_text_takes_nothing_with_it() {
    let (bare, mut noted) = with_and_without();
    let ids = set(&[noted.texts[0].id, noted.texts[1].id]);
    assert!(move_items(&mut noted, &catalog(), &ids, p(5, -2)));
    assert_eq!(noted.texts[0].at, p(5, 2));
    assert_eq!(noted.texts[1].at, p(8, 2));
    assert_eq!((&noted.parts, &noted.wires), (&bare.parts, &bare.wires));
    // Nor does it follow what is moved where it is.
    let part = set(&[noted.parts[0].id]);
    let mut other = noted.clone();
    other.texts[0].at = p(0, 0);
    assert!(move_items(&mut other, &catalog(), &part, p(3, 0)));
    assert_eq!(other.texts[0].at, p(0, 0));
    // It stays on the sheet.
    assert!(!move_items(&mut noted, &catalog(), &ids, p(10_000_000, 0)));
    assert_eq!(noted.texts[0].at, p(5, 2));
}

#[test]
fn a_click_on_a_text_finds_it_under_everything_else() {
    let (_, mut noted) = with_and_without();
    let c = catalog();
    let title = noted.texts[0].id;
    noted.remove(noted.texts[1].id);
    // The title's box starts at the wire: on the wire, the wire; below it, the title.
    assert_eq!(hit(&noted, &c, [1.5, 4.0], 0.3), Some(noted.wires[0].id));
    assert_eq!(hit(&noted, &c, [1.5, 5.5], 0.3), Some(title));
    assert_eq!(hit(&noted, &c, [1.5, 9.0], 0.3), None);
}

#[test]
fn a_box_holds_a_text_when_it_holds_all_of_it() {
    let mut s = Schematic::new();
    let id = s.add_text("four words are here", p(0, 0), TextSize::Normal);
    let c = catalog();
    assert_eq!(items_in(&s, &c, [-1.0, -1.0], [5.0, 3.0]), vec![]);
    assert_eq!(items_in(&s, &c, [-1.0, -1.0], [30.0, 3.0]), vec![id]);
    let (low, high) = bounds(&s, &c, None).unwrap();
    assert_eq!(low, p(0, 0));
    assert!(high.x >= 8 && high.y >= 1, "{high}");
    // A second line and a larger size take more room.
    s.texts[0].text.push_str("\nb");
    let two = bounds(&s, &c, None).unwrap().1;
    assert!(two.y > high.y && two.x == high.x);
    s.texts[0].size = TextSize::Title;
    let large = bounds(&s, &c, None).unwrap().1;
    assert!(large.x > two.x && large.y > two.y);
}

#[test]
fn a_text_is_copied_pasted_selected_and_deleted() {
    let mut s = Schematic::new();
    let id = s.add_text("note", p(4, 5), TextSize::Heading);
    assert_eq!(all_items(&s), vec![id]);
    assert!(matches!(s.item(id), Some(Item::Text(t)) if t.text == "note"));
    let clipboard = copy_items(&s, &set(&[id])).unwrap();
    let added = paste(&mut s, &clipboard, p(-1, 2)).unwrap();
    assert_eq!(added.len(), 1);
    assert_eq!((s.len(), s.texts[1].at), (2, p(-1, 2)));
    assert_eq!(s.texts[1].size, TextSize::Heading);
    assert!(delete_items(&mut s, &set(&[id])));
    assert_eq!((s.len(), s.texts[0].id), (1, added[0]));
}

#[test]
fn a_turned_text_stays_level_and_comes_back() {
    let c = catalog();
    let mut s = Schematic::new();
    let id = s.add_text("note", p(4, 5), TextSize::Normal);
    // Alone there is nothing to turn: it is always read from left to right.
    assert!(!rotate_items(&mut s, &c, &set(&[id])));
    assert!(!mirror_items(&mut s, &c, &set(&[id])));
    assert_eq!(s.texts[0].at, p(4, 5));
    // With a part it goes round with it; mirrored, its box stays inside theirs.
    let r = resistor(&mut s, "R1", 0, 0);
    let ids = set(&[id, r]);
    let before = bounds(&s, &c, None);
    let start = s.clone();
    assert!(mirror_items(&mut s, &c, &ids));
    assert_ne!(s.texts[0].at, p(4, 5));
    assert_eq!(bounds(&s, &c, None), before);
    assert!(mirror_items(&mut s, &c, &ids));
    assert_eq!(s, start);
    // Turned, right becomes down: from (4, 5) to (-5, 4) of the part.
    let pivot = turn_pivot(&s, &c, &ids).unwrap();
    assert!(rotate_items_about(&mut s, &c, &ids, pivot));
    let (text, part) = (s.texts[0].at, s.parts[0].at);
    assert_eq!((text.x - part.x, text.y - part.y), (-5, 4));
    for _ in 0..3 {
        assert!(rotate_items_about(&mut s, &c, &ids, pivot));
    }
    assert_eq!(s, start);
}
