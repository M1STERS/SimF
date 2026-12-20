//! What wires, junctions, labels and grounds connect, and the names nets get.

use simf_schematic::{
    Catalog, Element, Generated, Part, PartKind, Point, Problem, Rotation, Schematic, generate,
};

fn catalog() -> Catalog {
    Catalog::new(Vec::new())
}

/// A resistor whose pins are at `(x, y)` and `(x, y + 4)`.
fn resistor(s: &mut Schematic, name: &str, x: i32, y: i32) -> simf_schematic::ItemId {
    s.add_part(
        Part::new(name, PartKind::Element(Element::Resistor), Point::new(x, y)).with_value("1k"),
    )
}

fn netlist(s: &Schematic) -> Generated {
    generate(s, &catalog(), "test").unwrap_or_else(|e| panic!("{e:?}"))
}

fn errors(s: &Schematic) -> Vec<Problem> {
    generate(s, &catalog(), "test").expect_err("the schematic has mistakes")
}

/// The nodes of the part `name`'s line.
fn nodes(generated: &Generated, name: &str) -> Vec<String> {
    let line = generated
        .text
        .lines()
        .find(|l| l.split_whitespace().next() == Some(name))
        .unwrap_or_else(|| panic!("no line for {name} in\n{}", generated.text));
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let count = match name.chars().next().unwrap().to_ascii_uppercase() {
        'X' => tokens.len() - 1 - tokens.iter().skip(1).filter(|t| t.contains('=')).count() - 1,
        _ => 2,
    };
    tokens[1..=count].iter().map(|t| t.to_string()).collect()
}

#[test]
fn a_chain_of_wires_is_one_net() {
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, 0);
    resistor(&mut s, "R2", 10, 0);
    s.add_wire(Point::new(0, 0), Point::new(5, 0));
    s.add_wire(Point::new(5, 0), Point::new(10, 0));
    s.add_wire(Point::new(0, 4), Point::new(10, 4));
    // A ground on the bottom wire's inside.
    s.add_ground(Point::new(5, 4));
    let g = netlist(&s);
    assert_eq!(nodes(&g, "R1"), ["n1", "0"]);
    assert_eq!(nodes(&g, "R2"), ["n1", "0"]);
    assert!(g.warnings.is_empty(), "{:?}", g.warnings);
}

#[test]
fn a_wire_ending_on_another_connects_and_gets_a_dot() {
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, -4); // n at (0, 0)
    resistor(&mut s, "R2", 5, 5); // p at (5, 5)
    s.add_wire(Point::new(0, 0), Point::new(10, 0));
    s.add_wire(Point::new(5, 0), Point::new(5, 5));
    let g = netlist(&s);
    assert_eq!(nodes(&g, "R1")[1], nodes(&g, "R2")[0]);
    assert_eq!(g.connectivity.dots, [Point::new(5, 0)]);
}

#[test]
fn crossing_wires_connect_only_at_a_junction() {
    let build = |junction: bool| {
        let mut s = Schematic::new();
        resistor(&mut s, "R1", 0, -4); // n at (0, 0)
        resistor(&mut s, "R2", 5, 5); // p at (5, 5)
        s.add_wire(Point::new(0, 0), Point::new(10, 0));
        s.add_wire(Point::new(5, -5), Point::new(5, 5));
        if junction {
            s.add_junction(Point::new(5, 0));
        }
        s
    };
    let apart = netlist(&build(false));
    assert_ne!(nodes(&apart, "R1")[1], nodes(&apart, "R2")[0]);
    assert!(apart.connectivity.dots.is_empty());
    let joined = netlist(&build(true));
    assert_eq!(nodes(&joined, "R1")[1], nodes(&joined, "R2")[0]);
}

#[test]
fn a_pin_on_a_wire_connects() {
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, -4); // n at (0, 0), the wire's end
    resistor(&mut s, "R2", 5, -4); // n at (5, 0), on the wire
    resistor(&mut s, "R3", 10, 1); // p at (10, 1), off it
    s.add_wire(Point::new(0, 0), Point::new(10, 0));
    let g = netlist(&s);
    assert_eq!(nodes(&g, "R1")[1], nodes(&g, "R2")[1]);
    assert_ne!(nodes(&g, "R3")[0], nodes(&g, "R1")[1]);
}

#[test]
fn labels_of_one_name_join_nets_anywhere() {
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, 0);
    resistor(&mut s, "R2", 20, 20);
    s.add_label("VCC", Point::new(0, 0));
    s.add_label("vcc", Point::new(20, 20));
    s.add_label("0", Point::new(0, 4));
    s.add_ground(Point::new(20, 24));
    let g = netlist(&s);
    // The topmost-leftmost label spells the name.
    assert_eq!(nodes(&g, "R1"), ["VCC", "0"]);
    assert_eq!(nodes(&g, "R2"), ["VCC", "0"]);
}

#[test]
fn turned_and_mirrored_parts_have_their_pins_where_expected() {
    // The potentiometer's symbol: a at (0, 0), wiper at (2, 2), b at (0, 4).
    let cases = [
        (Rotation::R0, false, [(10, 10), (12, 12), (10, 14)]),
        (Rotation::R90, false, [(10, 10), (8, 12), (6, 10)]),
        (Rotation::R180, false, [(10, 10), (8, 8), (10, 6)]),
        (Rotation::R270, false, [(10, 10), (12, 8), (14, 10)]),
        (Rotation::R0, true, [(10, 10), (8, 12), (10, 14)]),
        (Rotation::R90, true, [(10, 10), (8, 8), (6, 10)]),
        (Rotation::R180, true, [(10, 10), (12, 8), (10, 6)]),
        (Rotation::R270, true, [(10, 10), (12, 12), (14, 10)]),
    ];
    for (rotation, mirror, expected) in cases {
        let mut s = Schematic::new();
        s.add_part(
            Part::new(
                "X1",
                PartKind::Component("potentiometer".into()),
                Point::new(10, 10),
            )
            .turned(rotation, mirror),
        );
        for ((x, y), name) in expected.into_iter().zip(["pa", "pw", "pb"]) {
            s.add_label(name, Point::new(x, y));
        }
        let g = netlist(&s);
        assert_eq!(
            nodes(&g, "X1"),
            ["pa", "pw", "pb"],
            "{rotation:?} mirror {mirror}"
        );
    }
}

#[test]
fn automatic_names_follow_the_sheet_not_the_file() {
    let build = |reversed: bool| {
        let mut s = Schematic::new();
        resistor(&mut s, "R1", 0, 0);
        resistor(&mut s, "R2", 10, 0);
        resistor(&mut s, "R3", 20, 0);
        let mut wires = vec![
            // R1.p to R2.p over the top (y = -2).
            (Point::new(0, 0), Point::new(0, -2)),
            (Point::new(0, -2), Point::new(10, -2)),
            (Point::new(10, -2), Point::new(10, 0)),
            // R2.n up to R3.p (reaches y = 0).
            (Point::new(10, 4), Point::new(15, 4)),
            (Point::new(15, 4), Point::new(15, 0)),
            (Point::new(15, 0), Point::new(20, 0)),
            // R3.n under to R1.n (its top is y = 4).
            (Point::new(20, 4), Point::new(20, 6)),
            (Point::new(20, 6), Point::new(0, 6)),
            (Point::new(0, 6), Point::new(0, 4)),
        ];
        if reversed {
            wires.reverse();
        }
        for (a, b) in wires {
            s.add_wire(b, a);
        }
        s
    };
    let forward = netlist(&build(false));
    let backward = netlist(&build(true));
    assert_eq!(forward.text, backward.text);
    // Topmost first: R1.p and R2.p (y = -2), R2.n and R3.p (y = 0), then the rest.
    assert_eq!(nodes(&forward, "R1"), ["n1", "n3"]);
    assert_eq!(nodes(&forward, "R2"), ["n1", "n2"]);
    assert_eq!(nodes(&forward, "R3"), ["n2", "n3"]);
}

#[test]
fn automatic_names_skip_label_names() {
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, 0);
    s.add_label("N1", Point::new(0, 4));
    resistor(&mut s, "R2", 10, 0);
    s.add_wire(Point::new(0, 0), Point::new(10, 0));
    s.add_wire(Point::new(10, 4), Point::new(20, 4));
    s.add_label("n2", Point::new(20, 4));
    let g = netlist(&s);
    assert_eq!(nodes(&g, "R1"), ["n3", "N1"]);
    assert_eq!(nodes(&g, "R2"), ["n3", "n2"]);
}

#[test]
fn unconnected_pins_get_their_own_net_and_a_warning() {
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, 0);
    s.add_ground(Point::new(0, 4));
    // A label that would take the pin's name: the pin's net takes another.
    resistor(&mut s, "R2", 10, 0);
    s.add_label("nc_r1_p", Point::new(10, 0));
    s.add_wire(Point::new(10, 4), Point::new(10, 8));
    s.add_label("nc_r1_p", Point::new(10, 8));
    let g = netlist(&s);
    assert_eq!(nodes(&g, "R1"), ["nc_r1_p_2", "0"]);
    let messages: Vec<&str> = g.warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(messages, ["pin `p` of R1 is not connected"]);
}

#[test]
fn loose_wire_ends_and_labels_are_warned_about() {
    let mut s = Schematic::new();
    let r1 = resistor(&mut s, "R1", 0, 0);
    let w = s.add_wire(Point::new(0, 0), Point::new(5, 0));
    s.add_ground(Point::new(0, 4));
    let l = s.add_label("far", Point::new(40, 40));
    let g = netlist(&s);
    let warnings: Vec<(Option<simf_schematic::ItemId>, &str)> = g
        .warnings
        .iter()
        .map(|w| (w.item, w.message.as_str()))
        .collect();
    assert_eq!(
        warnings,
        [
            // R1's p: only the loose wire.
            (Some(r1), "pin `p` of R1 is not connected"),
            (
                Some(w),
                "the wire end at (5, 0) is not connected to anything"
            ),
            (Some(l), "label `far` at (40, 40) is not on a wire or a pin"),
        ]
    );
}

#[test]
fn mistakes_are_reported_with_their_items() {
    let mut s = Schematic::new();
    let r1 = resistor(&mut s, "R1", 0, 0);
    let dup = resistor(&mut s, "r1", 10, 0);
    let wrong = s.add_part(
        Part::new(
            "C1",
            PartKind::Element(Element::Resistor),
            Point::new(20, 0),
        )
        .with_value("1k"),
    );
    // C1 is RC1 in the netlist, which clashes with a resistor of that name.
    let clash = resistor(&mut s, "RC1", 20, 10);
    let bad_name = resistor(&mut s, "R 9", 30, 0);
    let x = s.add_part(Part::new(
        "U1",
        PartKind::Component("potentiometer".into()),
        Point::new(40, 0),
    ));
    let missing = s.add_part(Part::new(
        "X2",
        PartKind::Component("no_such_component".into()),
        Point::new(50, 0),
    ));
    s.add_label("a", Point::new(0, 0));
    let second = s.add_label("b", Point::new(0, 0));
    s.add_ground(Point::new(0, 4));
    let on_ground = s.add_label("vss", Point::new(0, 4));
    let spaced = s.add_label("my net", Point::new(10, 4));
    let found: Vec<(Option<simf_schematic::ItemId>, String)> = errors(&s)
        .into_iter()
        .map(|p| (p.item, p.message))
        .collect();
    let expect = |item, text: &str| {
        assert!(
            found
                .iter()
                .any(|(i, m)| *i == Some(item) && m.contains(text)),
            "no error for {item} containing {text:?} in {found:#?}"
        );
    };
    expect(dup, "two parts are named `r1` and `R1`");
    expect(
        clash,
        "parts `C1` and `RC1` would both be `RC1` in the netlist",
    );
    expect(bad_name, "a name is letters, digits and _");
    expect(missing, "no component `no_such_component`");
    expect(second, "labels `a` and `b` are on connected wires");
    expect(on_ground, "label `vss` is on a ground wire");
    expect(spaced, "label `my net`: a label has no spaces");
    // A name need not start with its letter: the netlist puts it in front.
    for fine in [r1, wrong, x] {
        assert!(
            !found.iter().any(|(i, _)| *i == Some(fine)),
            "{fine}: {found:#?}"
        );
    }
}

#[test]
fn ties_are_broken_by_the_sheet_not_the_file() {
    // Two labels at one point, in either file order: the same spelling.
    for first in ["vcc", "VCC"] {
        let mut s = Schematic::new();
        resistor(&mut s, "R1", 0, 0);
        s.add_ground(Point::new(0, 4));
        let second = if first == "vcc" { "VCC" } else { "vcc" };
        s.add_label(first, Point::new(0, 0));
        s.add_label(second, Point::new(0, 0));
        assert_eq!(nodes(&netlist(&s), "R1"), ["VCC", "0"], "{first} first");
    }
    // Two lone pins that want one name (`nc_x1_a_b`): the upper one keeps it, whichever
    // part comes first in the file.
    let local = std::env::temp_dir().join(format!("simf-ties-{}", std::process::id()));
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(
        local.join("one.toml"),
        "format = 1\n[component]\nname = \"one\"\npins = [\"a_b\"]\n[[resistor]]\nname = \"r\"\nbetween = [\"a_b\", \"a_b\"]\nvalue = \"1\"\n",
    )
    .unwrap();
    std::fs::write(
        local.join("other.toml"),
        "format = 1\n[component]\nname = \"other\"\npins = [\"b\"]\n[[resistor]]\nname = \"r\"\nbetween = [\"b\", \"b\"]\nvalue = \"1\"\n",
    )
    .unwrap();
    let catalog = Catalog::new(vec![local]);
    let upper = Part::new("X1", PartKind::Component("one".into()), Point::new(0, 0));
    let lower = Part::new(
        "X1_A",
        PartKind::Component("other".into()),
        Point::new(0, 10),
    );
    for flipped in [false, true] {
        let mut s = Schematic::new();
        if flipped {
            s.add_part(lower.clone());
            s.add_part(upper.clone());
        } else {
            s.add_part(upper.clone());
            s.add_part(lower.clone());
        }
        let g = generate(&s, &catalog, "t").unwrap();
        assert!(g.text.contains("\nX1 nc_x1_a_b one\n"), "{}", g.text);
        assert!(g.text.contains("\nX1_A nc_x1_a_b_2 other\n"), "{}", g.text);
    }
}

#[test]
fn a_directive_cannot_continue_a_part_line() {
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, 0);
    s.add_ground(Point::new(0, 4));
    s.add_label("a", Point::new(0, 0));
    s.directives = vec!["  + tc=1".into()];
    s.command = "+.op".into();
    let messages: Vec<String> = errors(&s).into_iter().map(|p| p.message).collect();
    assert_eq!(
        messages,
        [
            "the simulation command starts with +, which would continue the line before it",
            "directive 1 starts with +, which would continue the line before it: write the whole line",
        ]
    );
}

#[test]
fn the_label_0_is_the_ground_net_itself() {
    // A label `x` on the net of a `0` label is on ground, though no ground symbol is
    // on that net: the `0` label joins the ground symbols' net.
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, 0);
    s.add_label("0", Point::new(0, 4));
    let x = s.add_label("x", Point::new(0, 4));
    resistor(&mut s, "R2", 10, 0);
    s.add_ground(Point::new(10, 4));
    s.add_label("a", Point::new(0, 0));
    s.add_label("a", Point::new(10, 0));
    let found = errors(&s);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].item, Some(x));
    assert_eq!(
        found[0].message,
        "label `x` is on a ground wire, which is always named 0: remove the label"
    );
    // Without the `x`: one ground net, holding both resistors' lower pins.
    s.labels.retain(|l| l.id != x);
    let g = netlist(&s);
    let grounds: Vec<_> = g
        .connectivity
        .nets
        .iter()
        .filter(|n| n.name == "0")
        .collect();
    assert_eq!(grounds.len(), 1, "{:?}", g.connectivity.nets);
    assert_eq!(grounds[0].pins.len(), 2);
}

#[test]
fn a_net_is_ordered_by_its_topmost_point_not_its_lowest() {
    // Net A runs from y = 0 down to y = 10; net B lies between y = 5 and 6. A starts
    // higher, so it is n1, though it also reaches lower.
    let mut s = Schematic::new();
    resistor(&mut s, "R1", 0, 0); // p (0, 0): net A; n (0, 4)
    s.add_wire(Point::new(0, 0), Point::new(-5, 0));
    s.add_wire(Point::new(-5, 0), Point::new(-5, 10));
    resistor(&mut s, "R2", 10, 5); // p (10, 5): net B; n (10, 9)
    s.add_wire(Point::new(10, 5), Point::new(12, 6));
    resistor(&mut s, "R3", 20, 6); // p (20, 6): its own; n (20, 10)
    s.add_wire(Point::new(20, 6), Point::new(-5, 10));
    s.add_ground(Point::new(0, 4));
    s.add_ground(Point::new(10, 9));
    s.add_ground(Point::new(20, 10));
    // R4's p is on net B's wire end: two pins, so B is named as an ordinary net.
    resistor(&mut s, "R4", 12, 6);
    s.add_ground(Point::new(12, 10));
    let g = netlist(&s);
    assert_eq!(nodes(&g, "R1")[0], "n1");
    assert_eq!(nodes(&g, "R3")[0], "n1");
    assert_eq!(nodes(&g, "R2")[0], "n2");
    assert_eq!(nodes(&g, "R4")[0], "n2");
}

#[test]
fn names_in_lower_case_are_fine() {
    let mut s = Schematic::new();
    resistor(&mut s, "r1", 0, 0);
    s.add_part(Part::new(
        "x7",
        PartKind::Component("potentiometer".into()),
        Point::new(10, 0),
    ));
    s.add_ground(Point::new(0, 4));
    s.add_label("a", Point::new(0, 0));
    s.add_label("a", Point::new(10, 0));
    s.add_label("a", Point::new(12, 2));
    s.add_label("a", Point::new(10, 4));
    let g = netlist(&s);
    assert_eq!(nodes(&g, "r1"), ["a", "0"]);
    assert_eq!(nodes(&g, "x7"), ["a", "a", "a"]);
}

/// The warnings of `s`, each with its item.
fn warnings(s: &Schematic) -> Vec<(Option<simf_schematic::ItemId>, String)> {
    netlist(s)
        .warnings
        .into_iter()
        .map(|w| (w.item, w.message))
        .collect()
}

#[test]
fn a_part_s_unconnected_pins_are_one_warning_naming_a_few_of_them() {
    // The Uno example leaves 20 of its board's pins free: one line, in the pins' order,
    // with the names written on the board.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/schematics/uno_pot_led.simf");
    let s = Schematic::load(&path).unwrap();
    let uno = s.part_named("XUNO").unwrap().id;
    assert_eq!(
        warnings(&s),
        [(
            Some(uno),
            "20 pins of XUNO are not connected: `D0`, `D1`, `D2` and 17 more".to_string()
        )]
    );
}

#[test]
fn two_to_four_unconnected_pins_are_all_named_and_one_keeps_its_line() {
    let mut s = Schematic::new();
    // R1 free at both ends; R2 with one end on ground.
    let r1 = resistor(&mut s, "R1", 0, 0);
    let r2 = resistor(&mut s, "R2", 10, 0);
    s.add_ground(Point::new(10, 4));
    // A transistor with nothing on its three pins; a MOSFET with nothing on its four.
    let q = s.add_part(Part::new(
        "Q1",
        PartKind::Element(Element::Bjt),
        Point::new(20, 0),
    ));
    let m = s.add_part(Part::new(
        "M1",
        PartKind::Element(Element::Mosfet),
        Point::new(30, 0),
    ));
    s.directives = vec![".model QN NPN".into()];
    let found = warnings(&s);
    let of = |id| {
        found
            .iter()
            .filter(|(item, _)| *item == Some(id))
            .map(|(_, m)| m.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(of(r1), ["2 pins of R1 are not connected: `p` and `n`"]);
    assert_eq!(of(r2), ["pin `p` of R2 is not connected"]);
    assert_eq!(of(q), ["3 pins of Q1 are not connected: `c`, `b` and `e`"]);
    assert_eq!(
        of(m),
        ["4 pins of M1 are not connected: `d`, `g`, `s` and `b`"]
    );
    // One line per part, in reading order of their first free pin.
    let parts: Vec<_> = found.iter().map(|(item, _)| item.unwrap()).collect();
    assert_eq!(parts, [r1, r2, q, m]);
}
