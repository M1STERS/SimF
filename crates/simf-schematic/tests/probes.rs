//! Probes: saved in `.simf` files, edited as items, and what each reads.

use std::collections::BTreeSet;
use std::path::Path;

use simf_schematic::{
    Catalog, Document, Element, ItemId, Part, PartKind, Point, ProbeKind, Reading, Rotation,
    Schematic, bounds, copy_items, generate, hit, items_in, mirror_items, move_items, paste,
    probe_fallback, probe_place, probe_reading, rotate_items,
};

fn catalog() -> Catalog {
    Catalog::new(Vec::new())
}

/// A catalog with the shipped component files.
fn library() -> Catalog {
    Catalog::new(vec![
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/components"),
    ])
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

const FILE: &str = r#"format = 1

[[part]]
name = "R1"
element = "R"
at = [0, 0]
value = "1k"

[[wire]]
from = [0, 4]
to = [6, 4]

[[probe]]
at = [3, 4]

[[probe]]
at = [6, 4]
rotation = 270

[[probe]]
part = "R1"
pin = "n"
"#;

#[test]
fn probes_are_saved_and_read_back_to_the_same_bytes() {
    let s = Schematic::parse(FILE).unwrap();
    assert_eq!(s.probes.len(), 3);
    assert_eq!(
        s.probes[0].kind,
        ProbeKind::Voltage {
            at: p(3, 4),
            rotation: Rotation::R0
        }
    );
    assert_eq!(
        s.probes[1].kind,
        ProbeKind::Voltage {
            at: p(6, 4),
            rotation: Rotation::R270
        }
    );
    assert_eq!(
        s.probes[2].kind,
        ProbeKind::Current {
            part: s.parts[0].id,
            pin: "n".into()
        }
    );
    assert_eq!(s.to_file_text(), FILE);
    // A file without probes has none, and writes none.
    let plain = "format = 1\n\n[[ground]]\nat = [0, 0]\n";
    let s = Schematic::parse(plain).unwrap();
    assert!(s.probes.is_empty());
    assert_eq!(s.to_file_text(), plain);
}

#[test]
fn probe_mistakes_are_refused_with_their_line() {
    let r1 = "format = 1\n[[part]]\nname = \"R1\"\nelement = \"R\"\nat = [0, 0]\n";
    let cases: &[(String, usize, &str)] = &[
        (
            format!("{r1}[[probe]]\nat = [0, 0]\npart = \"R1\"\npin = \"1\"\n"),
            6,
            "not both",
        ),
        (format!("{r1}[[probe]]\nrotation = 90\n"), 6, "needs `at`"),
        (
            format!("{r1}[[probe]]\npart = \"R1\"\n"),
            6,
            "needs both `part` and `pin`",
        ),
        (
            format!("{r1}[[probe]]\npin = \"1\"\n"),
            6,
            "needs both `part` and `pin`",
        ),
        (
            format!("{r1}[[probe]]\npart = \"R1\"\npin = \"1\"\nrotation = 90\n"),
            9,
            "turns with its part",
        ),
        (
            format!("{r1}[[probe]]\npart = \"R9\"\npin = \"1\"\n"),
            6,
            "part `R9`, which the file does not have",
        ),
        (
            format!("{r1}[[probe]]\nat = [0, 0]\nrotation = 45\n"),
            8,
            "must be 0, 90, 180 or 270",
        ),
        (
            format!("{r1}[[probe]]\nat = [0, 0]\ncolour = \"red\"\n"),
            8,
            "unknown field `colour`",
        ),
        (
            format!("{r1}[[probe]]\nat = [1000001, 0]\n"),
            6,
            "too far out",
        ),
    ];
    for (text, line, message) in cases {
        let error = Schematic::parse(text).unwrap_err();
        assert!(
            error.message.contains(message) && error.line == *line,
            "{text:?}: expected line {line} with {message:?}, got {error}"
        );
    }
    // A part's name is found in any case, as the netlist does.
    assert!(Schematic::parse(&format!("{r1}[[probe]]\npart = \"r1\"\npin = \"1\"\n")).is_ok());
}

#[test]
fn a_part_takes_its_current_probes_with_it() {
    let mut d = Document::new(Schematic::parse(FILE).unwrap());
    let r1 = d.schematic().parts[0].id;
    // Renamed: the probe stays on it, and the file names it anew.
    d.change("rename", |s| s.part_mut(r1).unwrap().name = "R7".into());
    assert!(
        d.schematic()
            .to_file_text()
            .contains("part = \"R7\"\npin = \"n\"")
    );
    // Deleted: its probe goes in the same step; the voltage probes stay.
    assert!(d.change("delete", |s| {
        s.remove(r1);
    }));
    assert_eq!(d.schematic().probes.len(), 2);
    assert!(
        d.schematic()
            .probes
            .iter()
            .all(|p| matches!(p.kind, ProbeKind::Voltage { .. }))
    );
    d.undo();
    assert_eq!(d.schematic().probes.len(), 3);
}

#[test]
fn a_click_on_a_tag_takes_the_probe_before_the_wire_under_it() {
    let c = catalog();
    let mut s = Schematic::new();
    let w = s.add_wire(p(0, 0), p(10, 0));
    let v = s.add_voltage_probe(p(4, 0), Rotation::R0);
    // The tag is above the tip: 1 up for the stem, 1 tall, 3 wide.
    assert_eq!(hit(&s, &c, [4.0, -1.5], 0.1), Some(v));
    assert_eq!(hit(&s, &c, [5.4, -1.5], 0.1), Some(v));
    // The stem.
    assert_eq!(hit(&s, &c, [4.0, -0.5], 0.1), Some(v));
    // The wire away from it.
    assert_eq!(hit(&s, &c, [8.0, 0.0], 0.1), Some(w));
    assert_eq!(hit(&s, &c, [4.0, -3.0], 0.1), None);
    // A box takes it when it holds its tag and tip.
    assert_eq!(items_in(&s, &c, [2.0, -3.0], [6.0, 0.5]), vec![v]);
    assert_eq!(
        items_in(&s, &c, [3.0, -3.0], [6.0, 0.5]),
        Vec::<ItemId>::new()
    );
    // Its tip counts in the bounds.
    assert_eq!(bounds(&s, &c, Some(&set(&[v]))), Some((p(4, 0), p(4, 0))));
}

#[test]
fn a_voltage_probe_moves_alone_or_with_its_point() {
    let c = catalog();
    let mut s = Schematic::new();
    let r = resistor(&mut s, "R1", 0, 0);
    s.add_wire(p(0, 4), p(6, 4));
    let on_end = s.add_voltage_probe(p(6, 4), Rotation::R0);
    let on_pin = s.add_voltage_probe(p(0, 0), Rotation::R0);
    let alone = s.add_voltage_probe(p(3, 4), Rotation::R0);
    // Moved alone, it takes nothing with it.
    assert!(move_items(&mut s, &c, &set(&[alone]), p(0, -2)));
    assert_eq!(s.wires.len(), 1);
    assert_eq!((s.wires[0].from, s.wires[0].to), (p(0, 4), p(6, 4)));
    let at = |s: &Schematic, id: ItemId| match s.probe(id).unwrap().kind {
        ProbeKind::Voltage { at, .. } => at,
        ProbeKind::Current { .. } => unreachable!(),
    };
    assert_eq!(at(&s, alone), p(3, 2));
    // The part moves: the probe on its pin goes with the pin, the one on the far wire
    // end stays.
    assert!(move_items(&mut s, &c, &set(&[r]), p(-2, 0)));
    assert_eq!(at(&s, on_pin), p(-2, 0));
    assert_eq!(at(&s, on_end), p(6, 4));
    // A probe that would leave the sheet stops the move.
    let far = s.add_voltage_probe(p(1_000_000, 0), Rotation::R0);
    assert!(!move_items(&mut s, &c, &set(&[far]), p(1, 0)));
}

#[test]
fn a_wire_that_stretches_is_cut_at_a_voltage_probe_on_it() {
    let c = catalog();
    let mut s = Schematic::new();
    // A wire from (0,0) to R1's pin at (10,0), and a probe halfway along it.
    let r = resistor(&mut s, "R1", 10, 0);
    s.add_wire(p(0, 0), p(10, 0));
    let v = s.add_voltage_probe(p(5, 0), Rotation::R0);
    assert!(matches!(readings(&s, &c)[0], Reading::Signal(_)));
    // R1 moves down: the wire stretches with a corner, and stays under the probe.
    assert!(move_items(&mut s, &c, &set(&[r]), p(0, 3)));
    assert_eq!(
        s.probe(v).unwrap().kind,
        ProbeKind::Voltage {
            at: p(5, 0),
            rotation: Rotation::R0
        }
    );
    assert!(
        matches!(readings(&s, &c)[0], Reading::Signal(_)),
        "{:?} {:?}",
        readings(&s, &c),
        s.wires
    );
}

#[test]
fn a_voltage_probe_turns_and_mirrors_its_tag() {
    let c = catalog();
    let mut s = Schematic::new();
    let v = s.add_voltage_probe(p(4, 0), Rotation::R0);
    let rotation = |s: &Schematic| match s.probe(v).unwrap().kind {
        ProbeKind::Voltage { rotation, at } => (at, rotation),
        ProbeKind::Current { .. } => unreachable!(),
    };
    // Alone, about its tip.
    assert!(rotate_items(&mut s, &c, &set(&[v])));
    assert_eq!(rotation(&s), (p(4, 0), Rotation::R90));
    assert!(mirror_items(&mut s, &c, &set(&[v])));
    assert_eq!(rotation(&s), (p(4, 0), Rotation::R270));
    // With other items, about their middle: its point turns too.
    let w = s.add_wire(p(0, 0), p(2, 0));
    assert!(rotate_items(&mut s, &c, &set(&[v, w])));
    assert_eq!(rotation(&s), (p(2, 2), Rotation::R0));
    assert!(mirror_items(&mut s, &c, &set(&[v, w])));
    assert_eq!(rotation(&s), (p(2, 2), Rotation::R0));
    // A current probe alone does not move.
    let r = resistor(&mut s, "R1", 20, 0);
    let i = s.add_current_probe(r, "p");
    move_items(&mut s, &c, &set(&[i]), p(1, 0));
    assert_eq!(s.part(r).unwrap().at, p(20, 0));
    assert_eq!(
        s.probe(i).unwrap().kind,
        ProbeKind::Current {
            part: r,
            pin: "p".into()
        }
    );
    assert!(!rotate_items(&mut s, &c, &set(&[i])));
}

#[test]
fn copies_take_current_probes_only_with_their_part() {
    let mut s = Schematic::new();
    let r = resistor(&mut s, "R1", 0, 0);
    let i = s.add_current_probe(r, "n");
    let v = s.add_voltage_probe(p(5, 5), Rotation::R180);
    let text = copy_items(&s, &set(&[r, i, v])).unwrap();
    let added = paste(&mut s, &text, p(10, 0)).unwrap();
    assert_eq!(added.len(), 3);
    let r2 = s.part_named("R2").unwrap().id;
    assert_eq!(
        s.probes[3].kind,
        ProbeKind::Voltage {
            at: p(15, 5),
            rotation: Rotation::R180
        }
    );
    assert_eq!(
        s.probes[2].kind,
        ProbeKind::Current {
            part: r2,
            pin: "n".into()
        }
    );
    // Without its part, a current probe is not copied.
    assert_eq!(copy_items(&s, &set(&[i])), None);
    let text = copy_items(&s, &set(&[i, v])).unwrap();
    assert!(!text.contains("part ="), "{text}");
    // A part copied alone (a click selects only it) takes its current probes, as
    // deleting it would.
    let text = copy_items(&s, &set(&[r])).unwrap();
    assert!(
        text.contains("[[probe]]\npart = \"R1\"\npin = \"n\"\n"),
        "{text}"
    );
    let added = paste(&mut s, &text, p(30, 0)).unwrap();
    assert_eq!(added.len(), 2);
}

/// What the probes of `s` read.
fn readings(s: &Schematic, c: &Catalog) -> Vec<Reading> {
    let generated = generate(s, c, "t").ok();
    let connectivity = generated.as_ref().map(|g| &g.connectivity);
    s.probes
        .iter()
        .map(|p| probe_reading(s, c, connectivity, p))
        .collect()
}

#[test]
fn a_voltage_probe_reads_the_net_at_its_point() {
    let c = catalog();
    let mut s = Schematic::new();
    // R1 from (0,0) to (0,4); R2 from (6,4) to (6,8); a wire joins (0,4)-(6,4).
    resistor(&mut s, "R1", 0, 0);
    resistor(&mut s, "R2", 6, 4);
    s.add_wire(p(0, 4), p(6, 4));
    s.add_label("out", p(6, 4));
    s.add_ground(p(6, 8));
    // A crossing wire, not joined: n-something on its own.
    resistor(&mut s, "R3", 3, -4);
    s.add_wire(p(3, 0), p(3, 8));
    s.add_ground(p(3, 8));
    s.add_voltage_probe(p(2, 4), Rotation::R0); // inside the wire
    s.add_voltage_probe(p(6, 4), Rotation::R0); // on the label and the pin
    s.add_voltage_probe(p(6, 8), Rotation::R0); // ground
    s.add_voltage_probe(p(20, 20), Rotation::R0); // nothing
    s.add_voltage_probe(p(3, 4), Rotation::R0); // where two nets cross
    s.add_voltage_probe(p(0, 0), Rotation::R0); // a pin end with no wire
    s.add_ground(p(20, 0));
    s.add_voltage_probe(p(20, 0), Rotation::R0); // a ground on nothing else: still 0
    let r = readings(&s, &c);
    assert_eq!(r[0], Reading::Signal("V(out)".into()));
    assert_eq!(r[1], Reading::Signal("V(out)".into()));
    assert_eq!(r[2], Reading::Ground);
    assert!(
        matches!(&r[3], Reading::Nothing(why) if why.contains("no wire")),
        "{r:?}"
    );
    assert!(
        matches!(&r[4], Reading::Nothing(why) if why.contains("0 and out")),
        "{r:?}"
    );
    assert!(
        matches!(&r[5], Reading::Signal(s) if s.starts_with("V(nc_r1_")),
        "{r:?}"
    );
    assert_eq!(r[6], Reading::Ground);
    // A schematic with mistakes: no net is known.
    s.add_label("out", p(3, 8));
    assert!(
        readings(&s, &c)
            .iter()
            .all(|r| matches!(r, Reading::Nothing(why) if why.contains("mistakes")))
    );
}

#[test]
fn a_current_probe_reads_its_pin_and_points_the_way_a_positive_reading_flows() {
    let c = catalog();
    let mut s = Schematic::new();
    let r = resistor(&mut s, "R1", 0, 0);
    let i1 = s.add_current_probe(r, "p");
    let i2 = s.add_current_probe(r, "n");
    let gone = s.add_current_probe(r, "9");
    let r_ = readings(&s, &c);
    assert_eq!(r_[0], Reading::Signal("I(R1)".into()));
    assert_eq!(r_[1], Reading::Signal("I(R1)".into()));
    assert!(matches!(&r_[2], Reading::Nothing(why) if why.contains("no pin `9`")));
    // The resistor stands upright, pin 1 on top: I(R1) flows down through it, into
    // pin 1 and out of pin 2. The tags stand to the left of upright pins.
    let place1 = probe_place(&s, &c, s.probe(i1).unwrap()).unwrap();
    assert_eq!(place1.tip, [0.0, 0.0]);
    assert_eq!(place1.arrow, Some([0.0, 1.0]));
    assert_eq!(place1.out, [-1.0, 0.0]);
    let place2 = probe_place(&s, &c, s.probe(i2).unwrap()).unwrap();
    assert_eq!(place2.tip, [0.0, 4.0]);
    assert_eq!(place2.arrow, Some([0.0, 1.0]));
    // Turned a quarter: across, the tags stand above, and the arrows turn with it.
    s.part_mut(r).unwrap().rotation = Rotation::R90;
    let place1 = probe_place(&s, &c, s.probe(i1).unwrap()).unwrap();
    assert_eq!(place1.out, [0.0, -1.0]);
    assert_eq!(place1.arrow, Some([-1.0, 0.0]));
    // A pin that is gone: drawn at the part, without an arrow.
    assert_eq!(probe_place(&s, &c, s.probe(gone).unwrap()), None);
    let fallback = probe_fallback(&s, s.probe(gone).unwrap()).unwrap();
    assert_eq!((fallback.tip, fallback.arrow), ([0.0, 0.0], None));
    // A component's pin: its ammeter, into the pin.
    let lib = library();
    let mut s = Schematic::new();
    let x = s.add_part(Part::new(
        "XPOT",
        PartKind::Component("potentiometer".into()),
        p(0, 0),
    ));
    let i = s.add_current_probe(x, "Wiper");
    assert_eq!(
        readings(&s, &lib)[0],
        Reading::Ammeter {
            request: "XPOT.wiper".into(),
            signal: "I(XPOT:wiper)".into()
        }
    );
    let place = probe_place(&s, &lib, s.probe(i).unwrap()).unwrap();
    let pins = lib.pins(s.part(x).unwrap()).unwrap();
    let wiper = pins[1].at;
    assert_eq!(place.tip, [wiper.x as f32, wiper.y as f32]);
    let d = place.arrow.unwrap();
    // Into the part: the wiper's pin is on the right of the track, so leftwards.
    assert_eq!(d, [-1.0, 0.0]);
}

#[test]
fn a_click_takes_a_tag_by_the_box_it_was_drawn_in() {
    // Zoomed out, a tag's text takes more of the sheet than the 3 units a click on a
    // tag counts without a drawing: the box drawn is the one that counts.
    let c = catalog();
    let mut s = Schematic::new();
    let w = s.add_wire(p(0, 0), p(20, 0));
    let v = s.add_voltage_probe(p(4, 0), Rotation::R0);
    let mut drawn = simf_schematic::TagBoxes::new();
    drawn.insert(v, ([-1.0, -3.0], [9.0, -1.0]));
    // Far out on the drawn tag: the probe, not nothing.
    assert_eq!(hit(&s, &c, [8.5, -2.0], 0.1), None);
    assert_eq!(
        simf_schematic::hit_drawn(&s, &c, [8.5, -2.0], 0.1, &drawn),
        Some(v)
    );
    // A drawn tag smaller than 3 units (zoomed in): just past it is the wire's.
    drawn.insert(v, ([3.5, -1.6], [4.5, -1.0]));
    assert_eq!(hit(&s, &c, [5.2, -1.2], 0.1), Some(v));
    assert_eq!(
        simf_schematic::hit_drawn(&s, &c, [5.2, -1.2], 0.1, &drawn),
        None
    );
    // The stem counts either way; a probe not drawn has the 3-unit tag.
    assert_eq!(
        simf_schematic::hit_drawn(&s, &c, [4.0, -0.5], 0.1, &drawn),
        Some(v)
    );
    let none = simf_schematic::TagBoxes::new();
    assert_eq!(
        simf_schematic::hit_drawn(&s, &c, [5.4, -1.5], 0.1, &none),
        Some(v)
    );
    assert_eq!(
        simf_schematic::hit_drawn(&s, &c, [12.0, 0.0], 0.1, &drawn),
        Some(w)
    );
}
