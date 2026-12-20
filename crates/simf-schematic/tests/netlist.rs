//! The netlist text a schematic gives, its line map, and errors traced back to parts.

use std::path::Path;

use simf_netlist::ParseOptions;
use simf_schematic::{
    Catalog, DEFAULT_TRANSIENT, Element, LineSource, Part, PartKind, Point, Schematic,
    SchematicError, generate, generate_with_command, has_analysis, is_analysis, parse,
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
}

/// The line before `.end`, and what it comes from.
fn last_line(g: &simf_schematic::Generated) -> (&str, LineSource) {
    let lines: Vec<&str> = g.text.lines().collect();
    let n = lines.len();
    assert_eq!(lines[n - 1], ".end");
    (lines[n - 2], g.lines[n - 2])
}

#[test]
fn the_default_transient_is_written_only_when_nothing_says_what_to_run() {
    assert_eq!(DEFAULT_TRANSIENT, ".tran 0 1");
    let catalog = Catalog::new(Vec::new());
    // No command, and the directives are not analyses (`.step` is not one).
    let mut s = divider();
    s.command = "   ".into();
    s.directives.push(".step param r 1k 2k 1k".into());
    assert!(!has_analysis(&s));
    let g = generate(&s, &catalog, "t").unwrap();
    assert_eq!(last_line(&g), (DEFAULT_TRANSIENT, LineSource::Command));
    assert_eq!(g.text.matches(".tran").count(), 1, "{}", g.text);
    // An analysis among the directives, in any case: nothing added.
    s.directives.push("  .AC dec 10 1 1k".into());
    assert!(has_analysis(&s));
    let g = generate(&s, &catalog, "t").unwrap();
    assert_eq!(last_line(&g).1, LineSource::Directive(2));
    assert!(!g.text.contains(DEFAULT_TRANSIENT), "{}", g.text);
    // The schematic's own command.
    let g = generate(&divider(), &catalog, "t").unwrap();
    assert_eq!(last_line(&g), (".op", LineSource::Command));
}

#[test]
fn analyses_are_the_four_commands_in_any_case() {
    for line in [
        ".op",
        ".OP",
        "  .tran 0 1m",
        ".Dc V1 0 5 1",
        ".ac lin 3 1 10",
    ] {
        assert!(is_analysis(line), "{line}");
    }
    for line in [
        "",
        ".options gmin=1e-12",
        ".tranx",
        ".step param a 1 2 1",
        "* .tran 1",
    ] {
        assert!(!is_analysis(line), "{line}");
    }
}

#[test]
fn a_given_command_replaces_the_command_line_for_one_run() {
    let catalog = Catalog::new(Vec::new());
    let s = divider();
    let own = generate(&s, &catalog, "t").unwrap();
    let given = generate_with_command(&s, &catalog, "t", Some(".tran 0 2m")).unwrap();
    assert_eq!(last_line(&given), (".tran 0 2m", LineSource::Command));
    assert_eq!(given.text.replace(".tran 0 2m", ".op"), own.text);
    assert_eq!(given.lines, own.lines);
    // The schematic keeps its command.
    assert_eq!(s.command, ".op");
    // A schematic without one: the given line, not the default as well.
    let mut bare = divider();
    bare.command.clear();
    let given = generate_with_command(&bare, &catalog, "t", Some(".tran 0 5m")).unwrap();
    assert_eq!(last_line(&given).0, ".tran 0 5m");
    assert!(!given.text.contains(DEFAULT_TRANSIENT), "{}", given.text);
}

#[test]
fn an_error_on_the_command_line_quotes_the_analysis() {
    let mut s = divider();
    s.command = ".tran 0 x".into();
    let catalog = Catalog::new(Vec::new());
    let error = parse(&s, &catalog, Path::new("."), "t", &ParseOptions::default()).unwrap_err();
    let text = error.to_string();
    assert!(text.starts_with("the analysis `.tran 0 x`: "), "{text}");
    // A part's error, with a given command, still names the part.
    s.command = ".op".into();
    s.parts[2].parameters.insert("position".into(), "2".into());
    let g = generate_with_command(&s, &catalog, "t", Some(".tran 0 1m")).unwrap();
    let e =
        simf_netlist::parse_with(&g.text, Path::new("."), &ParseOptions::default()).unwrap_err();
    assert_eq!(g.source(e.line), Some(LineSource::Part(s.parts[2].id)));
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
    s.parts[2].name = "X 1".into();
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

#[test]
fn the_circuit_text_is_the_netlist_without_its_analysis() {
    let catalog = Catalog::new(Vec::new());
    let s = divider();
    let op = generate(&s, &catalog, "t").unwrap();
    let tran = generate_with_command(&s, &catalog, "t", Some(".tran 0 1m")).unwrap();
    assert_ne!(op.text, tran.text);
    assert_eq!(op.circuit_text(), tran.circuit_text());
    assert!(!op.circuit_text().lines().any(|l| l == ".op"));
    assert!(op.circuit_text().contains(".options numdgt=15"));
    assert!(
        op.circuit_text().ends_with(".end\n"),
        "{}",
        op.circuit_text()
    );
    // Every line of the circuit is kept, in order: not the title (a file name before
    // the first save) or SimF's comments.
    let mut untitled = s.clone();
    untitled.title.clear();
    let before = generate(&untitled, &catalog, "untitled schematic").unwrap();
    let saved = generate(&untitled, &catalog, "x").unwrap();
    assert_ne!(before.text, saved.text);
    assert_eq!(before.circuit_text(), saved.circuit_text());
    assert_eq!(saved.circuit_text(), op.circuit_text());
    let kept: Vec<&str> = op
        .text
        .lines()
        .enumerate()
        .filter(|&(i, _)| {
            matches!(
                op.source(i + 1),
                Some(LineSource::Part(_) | LineSource::Directive(_) | LineSource::End)
            )
        })
        .map(|(_, l)| l)
        .collect();
    assert_eq!(op.circuit_text().lines().collect::<Vec<_>>(), kept);
    // A changed value changes it; a probe does not.
    let mut changed = s.clone();
    changed.parts[1].value = "2k".into();
    let changed = generate(&changed, &catalog, "t").unwrap();
    assert_ne!(changed.circuit_text(), op.circuit_text());
    let mut probed = s.clone();
    probed.add_voltage_probe(Point::new(0, 0), simf_schematic::Rotation::R0);
    let probed = generate(&probed, &catalog, "t").unwrap();
    assert_eq!(probed.text, op.text);
}

#[test]
fn an_oscilloscope_s_channels_may_be_left_unconnected_without_a_warning() {
    let mut s = Schematic::new();
    // Channel A (at (0, 1)) on the net `out` with R1's first pin; B, C and D alone.
    s.add_part(Part::new(
        "X1",
        PartKind::Component("oscilloscope".into()),
        Point::new(0, 0),
    ));
    s.add_part(
        Part::new(
            "R1",
            PartKind::Element(Element::Resistor),
            Point::new(10, 0),
        )
        .with_value("1k"),
    );
    s.add_label("out", Point::new(0, 1));
    s.add_label("out", Point::new(10, 0));
    let generated =
        generate(&s, &Catalog::new(Vec::new()), "t").unwrap_or_else(|e| panic!("{e:?}"));
    let warnings: Vec<&str> = generated
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    // R1's lone pin still warns; none of the scope's channels does.
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("of R1 is not connected")),
        "{warnings:?}"
    );
    assert!(!warnings.iter().any(|w| w.contains("X1")), "{warnings:?}");
    // The lone channels still get nets of their own in the netlist.
    assert!(
        generated
            .text
            .contains("X1 out nc_x1_b nc_x1_c nc_x1_d oscilloscope"),
        "{}",
        generated.text
    );
}
