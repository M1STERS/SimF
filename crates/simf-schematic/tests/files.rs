//! `.simf` files: what they hold, what is refused, and the round trip.

use simf_schematic::{Element, PartKind, Point, Rotation, Schematic};

const FILE: &str = r#"format = 1
title = "LED on D9"

[simulation]
command = ".tran 0 2"
directives = [
    ".model red D(Is=1e-19 N=1.8)",
    ".options numdgt=15",
]

[[part]]
name = "R1"
element = "R"
at = [12, 4]
rotation = 90
mirror = true
value = "220"

[[part]]
name = "XU1"
component = "atmega328p"
at = [0, 0]
parameters = { firmware = "sketch/sketch.ino", "odd key" = "1", lfuse = "0xDF" }

[[part]]
name = "D1"
element = "D"
at = [20, 4]
value = "red"

[[wire]]
from = [12, 4]
to = [12, 10]

[[junction]]
at = [12, 6]

[[label]]
name = "vcc"
at = [3, 3]

[[ground]]
at = [12, 10]
"#;

#[test]
fn a_file_reads_into_its_items() {
    let s = Schematic::parse(FILE).unwrap();
    assert_eq!(s.title, "LED on D9");
    assert_eq!(s.command, ".tran 0 2");
    assert_eq!(s.directives.len(), 2);
    assert_eq!(s.parts.len(), 3);
    let r1 = &s.parts[0];
    assert_eq!(r1.kind, PartKind::Element(Element::Resistor));
    assert_eq!(
        (r1.at, r1.rotation, r1.mirror),
        (Point::new(12, 4), Rotation::R90, true)
    );
    assert_eq!(r1.value, "220");
    let u1 = &s.parts[1];
    assert_eq!(u1.kind, PartKind::Component("atmega328p".into()));
    assert_eq!(u1.parameters["firmware"], "sketch/sketch.ino");
    assert_eq!(u1.parameters["odd key"], "1");
    assert_eq!(s.wires[0].to, Point::new(12, 10));
    assert_eq!(s.junctions[0].at, Point::new(12, 6));
    assert_eq!(s.labels[0].name, "vcc");
    assert_eq!(s.grounds[0].at, Point::new(12, 10));
    // Ids in file order, all different.
    let mut ids: Vec<u64> = s.parts.iter().map(|p| p.id.0).collect();
    ids.extend(s.wires.iter().map(|w| w.id.0));
    ids.extend(s.junctions.iter().map(|j| j.id.0));
    ids.extend(s.labels.iter().map(|l| l.id.0));
    ids.extend(s.grounds.iter().map(|g| g.id.0));
    assert_eq!(ids, (1..=7).collect::<Vec<_>>());
}

#[test]
fn what_simf_writes_reads_back_to_the_same_bytes() {
    let s = Schematic::parse(FILE).unwrap();
    let written = s.to_file_text();
    let again = Schematic::parse(&written).unwrap();
    assert_eq!(again, s);
    assert_eq!(again.to_file_text(), written);
    // The keys of a canonical file are in the order SimF writes them: this one is.
    let canonical = FILE.replace(
        r#"parameters = { firmware = "sketch/sketch.ino", "odd key" = "1", lfuse = "0xDF" }"#,
        r#"parameters = { firmware = "sketch/sketch.ino", lfuse = "0xDF", "odd key" = "1" }"#,
    );
    assert_eq!(written, canonical);
}

#[test]
fn an_empty_schematic_is_just_the_format() {
    assert_eq!(Schematic::new().to_file_text(), "format = 1\n");
    assert_eq!(Schematic::parse("format = 1\n").unwrap(), Schematic::new());
}

#[test]
fn numbers_in_parameters_are_read_as_written_text() {
    let s = Schematic::parse(
        "format = 1\n[[part]]\nname = \"X1\"\ncomponent = \"potentiometer\"\nat = [0, 0]\n\
         parameters = { position = 0.25, r = 10000 }\n",
    )
    .unwrap();
    assert_eq!(s.parts[0].parameters["position"], "0.25");
    assert_eq!(s.parts[0].parameters["r"], "10000");
}

#[test]
fn mistakes_are_refused_with_their_line() {
    let cases: &[(&str, usize, &str)] = &[
        ("title = \"x\"\n", 1, "it has no `format = 1`"),
        (
            "format = 2\n[[gadget]]\n",
            1,
            "`format = 2`: this version of SimF reads schematics of format 1",
        ),
        (
            "format = 1\n\n[[part]]\nname = \"R1\"\nelement = \"R\"\nat = [0, 0]\ncolour = \"red\"\n",
            7,
            "unknown field `colour`",
        ),
        (
            "format = 1\n[[part]]\nname = \"R1\"\nelement = \"R\"\nat = [0, 0]\nrotation = 45\n",
            6,
            "must be 0, 90, 180 or 270",
        ),
        (
            "format = 1\n[[part]]\nname = \"R1\"\nelement = \"Z\"\nat = [0, 0]\n",
            4,
            "`element = \"Z\"` is not one of R, C, L",
        ),
        (
            "format = 1\n[[part]]\nname = \"R1\"\nelement = \"R\"\ncomponent = \"ntc\"\nat = [0, 0]\n",
            2,
            "both `element` and `component`",
        ),
        (
            "format = 1\n[[part]]\nname = \"R1\"\nat = [0, 0]\n",
            2,
            "needs `element`",
        ),
        (
            "format = 1\n[[part]]\nname = \"X1\"\ncomponent = \"ntc\"\nat = [0, 0]\nvalue = \"1\"\n",
            6,
            "it takes `parameters`, not `value`",
        ),
        (
            "format = 1\n[[part]]\nname = \"R1\"\nelement = \"R\"\nat = [0, 0]\nparameters = { a = \"1\" }\n",
            6,
            "it takes `value`, not `parameters`",
        ),
        (
            "format = 1\n[[wire]]\nfrom = [0, 0]\nto = [0.5, 1]\n",
            4,
            "invalid type",
        ),
        (
            "format = 1\n[[wire]]\nfrom = [0, 0]\n",
            2,
            "missing field `to`",
        ),
        ("format = 1\nformat = 1\n", 2, "duplicate key"),
    ];
    for (text, line, message) in cases {
        let error = Schematic::parse(text).unwrap_err();
        assert!(
            error.message.contains(message) && error.line == *line,
            "{text:?}: expected line {line} with {message:?}, got {error}"
        );
    }
}

#[test]
fn coordinates_far_out_are_refused() {
    let at = |x: i64| {
        format!(
            "format = 1\n\n[[wire]]\nfrom = [0, 0]\nto = [{x}, 0]\n\n[[label]]\nname = \"a\"\nat = [0, 0]\n"
        )
    };
    assert!(Schematic::parse(&at(1_000_000)).is_ok());
    let error = Schematic::parse(&at(1_000_001)).unwrap_err();
    assert_eq!(error.line, 3, "{error}");
    assert!(error.message.contains("too far out"), "{error}");
    let error = Schematic::parse(
        "format = 1\n[[part]]\nname = \"R1\"\nelement = \"R\"\nat = [0, -2000000000]\n",
    )
    .unwrap_err();
    assert_eq!(error.line, 2, "{error}");
    let error = Schematic::parse("format = 1\n[[ground]]\nat = [-1000001, 0]\n").unwrap_err();
    assert_eq!(error.line, 2, "{error}");
}
