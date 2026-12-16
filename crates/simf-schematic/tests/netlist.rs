//! The netlist text a schematic gives, its line map, and errors traced back to parts.

use std::path::Path;

use simf_netlist::ParseOptions;
use simf_schematic::{
    Catalog, Element, LineSource, Part, PartKind, Point, Schematic, SchematicError, generate, parse,
};

/// A divider: a source, a resistor, the potentiometer's track to ground.
fn divider() -> Schematic {
    let mut s = Schematic::new();
    s.title = "Divider".into();
    s.command = ".op".into();
    s.directives = vec![".options numdgt=15".into()];
    s.add_part(
        Part::new(
            "V1",
            PartKind::Element(Element::VoltageSource),
            Point::new(0, 0),
        )
        .with_value("5"),
    );
    s.add_part(
        Part::new(
            "R1",
            PartKind::Element(Element::Resistor),
            Point::new(10, 0),
        )
        .with_value(" 1k "),
    );
    // Pins a (10, 4), wiper (12, 6), b (10, 8).
    s.add_part(
        Part::new(
            "X1",
            PartKind::Component("potentiometer".into()),
            Point::new(10, 4),
        )
        .with_parameter("position", "0.25")
        .with_parameter("r", "10k"),
    );
    s.add_wire(Point::new(0, 0), Point::new(10, 0));
    s.add_label("out", Point::new(12, 6));
    s.add_ground(Point::new(0, 4));
    s.add_wire(Point::new(0, 4), Point::new(0, 8));
    s.add_wire(Point::new(0, 8), Point::new(10, 8));
    s
}

#[test]
fn the_text_is_exactly_this() {
    let g = generate(&divider(), &Catalog::new(Vec::new()), "unused").unwrap();
    assert_eq!(
        g.text,
        "Divider\n\
         * Written by SimF from a schematic: change the schematic, not this file.\n\
         V1 n1 0 5\n\
         R1 n1 n2 1k\n\
         X1 n2 out 0 potentiometer position=0.25 r=10k\n\
         .options numdgt=15\n\
         .op\n\
         .end\n"
    );
    let ids: Vec<_> = divider().parts.iter().map(|p| p.id).collect();
    assert_eq!(
        g.lines,
        [
            LineSource::Title,
            LineSource::Comment,
            LineSource::Part(ids[0]),
            LineSource::Part(ids[1]),
            LineSource::Part(ids[2]),
            LineSource::Directive(0),
            LineSource::Command,
            LineSource::End,
        ]
    );
    assert_eq!(g.source(3), Some(LineSource::Part(ids[0])));
    assert_eq!(g.source(0), None);
    assert_eq!(g.source(9), None);
}

#[test]
fn without_a_title_the_file_name_is_the_title_line() {
    let mut s = divider();
    s.title.clear();
    s.command.clear();
    let g = generate(&s, &Catalog::new(Vec::new()), "divider.simf").unwrap();
    assert!(g.text.starts_with("divider.simf\n"), "{}", g.text);
    // No command, no line for it.
    assert!(!g.lines.contains(&LineSource::Command));
}

#[test]
fn text_parameters_are_quoted() {
    let mut s = Schematic::new();
    s.add_part(
        Part::new(
            "X1",
            PartKind::Component("atmega328p".into()),
            Point::new(0, 0),
        )
        .with_parameter("firmware", "my sketch/blink.hex")
        .with_parameter("lfuse", "0xC0"),
    );
    let g = generate(&s, &Catalog::new(Vec::new()), "t").unwrap();
    let line = g.text.lines().nth(2).unwrap();
    assert!(
        line.ends_with(" atmega328p firmware=\"my sketch/blink.hex\" lfuse=\"0xC0\""),
        "{line}"
    );
    s.parts[0]
        .parameters
        .insert("firmware".into(), "a\"b.hex".into());
    let errors = generate(&s, &Catalog::new(Vec::new()), "t").unwrap_err();
    assert!(
        errors[0]
            .message
            .contains("parameter `firmware` is one line without \"")
    );
}

#[test]
fn values_and_directives_are_one_line() {
    let mut s = divider();
    s.parts[1].value = "1k\nR9 a b 1".into();
    s.directives.push(".param a=1\n.param b=2".into());
    let messages: Vec<String> = generate(&s, &Catalog::new(Vec::new()), "t")
        .unwrap_err()
        .into_iter()
        .map(|p| p.message)
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m == "part `R1`: its value is one line"),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("directive 2 is more than one line")),
        "{messages:?}"
    );
}

#[test]
fn a_netlist_error_names_the_part_of_its_line() {
    let mut s = divider();
    s.parts[2].parameters.insert("position".into(), "2".into());
    let catalog = Catalog::new(Vec::new());
    let error = parse(&s, &catalog, Path::new("."), "t", &ParseOptions::default()).unwrap_err();
    let x1 = s.parts[2].id;
    assert_eq!(error.items(), [x1]);
    let text = error.to_string();
    assert!(text.starts_with("part `X1`: "), "{text}");
    assert!(text.contains("position"), "{text}");
    match error {
        SchematicError::Netlist { source, .. } => assert_eq!(source, Some(LineSource::Part(x1))),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_directive_error_names_the_directive() {
    let mut s = divider();
    s.directives.push(".model".into());
    let error = parse(
        &s,
        &Catalog::new(Vec::new()),
        Path::new("."),
        "t",
        &ParseOptions::default(),
    )
    .unwrap_err();
    let text = error.to_string();
    assert!(text.starts_with("directive 2 (`.model`): "), "{text}");
    assert!(error.items().is_empty());
}

#[test]
fn schematic_mistakes_come_before_the_netlist() {
    let mut s = divider();
    s.parts[1].name = "V1".into();
    let error = parse(
        &s,
        &Catalog::new(Vec::new()),
        Path::new("."),
        "t",
        &ParseOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(error, SchematicError::Schematic(_)), "{error:?}");
    assert_eq!(error.items().len(), 2, "{error}");
}

#[test]
fn a_component_next_to_the_schematic_is_found_first() {
    let dir = std::env::temp_dir().join(format!("simf-schematic-local-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // A local "potentiometer" with four pins replaces the shipped one.
    std::fs::write(
        dir.join("potentiometer.toml"),
        "format = 1\n[component]\nname = \"potentiometer\"\npins = [\"a\", \"b\", \"c\", \"d\"]\n\
         [[resistor]]\nname = \"r\"\nbetween = [\"a\", \"b\"]\nvalue = \"1k\"\n\
         [[resistor]]\nname = \"s\"\nbetween = [\"c\", \"d\"]\nvalue = \"1k\"\n",
    )
    .unwrap();
    let mut s = Schematic::new();
    s.add_part(Part::new(
        "X1",
        PartKind::Component("potentiometer".into()),
        Point::new(0, 0),
    ));
    let local = Catalog::for_folder(&dir, &[]);
    let g = generate(&s, &local, "t").unwrap();
    let line = g.text.lines().nth(2).unwrap();
    assert_eq!(line.split_whitespace().count(), 6, "{line}");
    let shipped = generate(&s, &Catalog::new(Vec::new()), "t").unwrap();
    let line = shipped.text.lines().nth(2).unwrap();
    assert_eq!(line.split_whitespace().count(), 5, "{line}");
}

#[test]
fn relative_paths_are_the_files_named_from_the_folder() {
    let dir = std::env::temp_dir().join(format!("simf-schematic-paths-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("blink.hex"), ":00000001FF\n").unwrap();
    let mut s = Schematic::new();
    s.add_part(
        Part::new(
            "X1",
            PartKind::Component("atmega328p".into()),
            Point::new(0, 0),
        )
        .with_parameter("firmware", "blink.hex")
        // Text, but no file of that name: not a path.
        .with_parameter("lfuse", "0xDF"),
    );
    s.add_part(
        Part::new(
            "X2",
            PartKind::Component("atmega328p".into()),
            Point::new(20, 0),
        )
        .with_parameter("firmware", "missing.hex"),
    );
    s.directives = vec![
        ".include models/opamp.lib".into(),
        ".LIB \"vendor.lib\"".into(),
        ".include C:/absolute/x.lib".into(),
        ".param r=1k".into(),
    ];
    let catalog = Catalog::new(Vec::new());
    let found = simf_schematic::relative_paths(&s, &catalog, &dir);
    let mut expected = vec!["blink.hex", "models/opamp.lib", "vendor.lib"];
    if !cfg!(windows) {
        // Elsewhere `C:/absolute/x.lib` is a relative path.
        expected.push("C:/absolute/x.lib");
    }
    assert_eq!(found, expected);
}
