//! Friendly names: a part is named as the window shows it (`LED1`, `Uno1`), and the
//! file stores that name. Its netlist line puts SPICE's letter in front (`XLED1`) only
//! when the name does not start with it already, so old files (`XUNO`) and elements
//! (`R1`) are written as before.

use std::path::Path;

use simf_schematic::{
    Catalog, Element, Part, PartKind, Point, Reading, Rotation, Schematic, generate, name_prefix,
    name_problem, pin_reading, place_part,
};

fn catalog() -> Catalog {
    Catalog::new(Vec::new())
}

fn component(name: &str) -> PartKind {
    PartKind::Component(name.into())
}

fn place(s: &mut Schematic, kind: PartKind, x: i32) -> simf_schematic::ItemId {
    place_part(s, &catalog(), kind, Point::new(x, 0), Rotation::R0, false)
}

fn name(s: &Schematic, id: simf_schematic::ItemId) -> &str {
    &s.part(id).unwrap().name
}

/// The netlist line of the part `id`, which `generate` must write.
fn line_of(s: &Schematic, id: simf_schematic::ItemId) -> String {
    let g = generate(s, &catalog(), "t").unwrap_or_else(|e| panic!("{e:?}"));
    let k = g
        .lines
        .iter()
        .position(|l| *l == simf_schematic::LineSource::Part(id))
        .expect("the part has a line");
    g.text.lines().nth(k).unwrap().to_string()
}

#[test]
fn new_parts_take_their_component_s_prefix() {
    let mut s = Schematic::new();
    let a = place(&mut s, component("led"), 0);
    let b = place(&mut s, component("led"), 10);
    let uno = place(&mut s, component("arduino_uno"), 20);
    let scope = place(&mut s, component("oscilloscope"), 40);
    let chip = place(&mut s, component("74hc00"), 60);
    let r = place(&mut s, PartKind::Element(Element::Resistor), 80);
    let names: Vec<&str> = [a, b, uno, scope, chip, r]
        .iter()
        .map(|&id| name(&s, id))
        .collect();
    assert_eq!(names, ["LED1", "LED2", "Uno1", "Scope1", "U1", "R1"]);
    assert_eq!(name_prefix(&component("led"), &catalog()), "LED");
    assert_eq!(
        name_prefix(&PartKind::Element(Element::Capacitor), &catalog()),
        "C"
    );
    // A component that cannot be read, or that gives no prefix, starts with X.
    assert_eq!(name_prefix(&component("no_such_part"), &catalog()), "X");
}

#[test]
fn the_netlist_name_puts_spice_s_letter_in_front_only_when_it_is_missing() {
    let at = Point::new(0, 0);
    let r = PartKind::Element(Element::Resistor);
    for (name, kind, netlist) in [
        ("LED1", component("led"), "XLED1"),
        ("Uno1", component("arduino_uno"), "XUno1"),
        ("XUNO", component("arduino_uno"), "XUNO"),
        ("xled", component("led"), "xled"),
        ("R1", r.clone(), "R1"),
        ("rload", r.clone(), "rload"),
        ("Load", r, "RLoad"),
        ("BAT", PartKind::Element(Element::VoltageSource), "VBAT"),
    ] {
        assert_eq!(Part::new(name, kind, at).netlist_name(), netlist, "{name}");
    }
}

#[test]
fn a_part_s_netlist_line_starts_with_its_netlist_name() {
    let mut s = Schematic::new();
    let led = place(&mut s, component("led"), 0);
    let r = place(&mut s, PartKind::Element(Element::Resistor), 10);
    assert_eq!(name(&s, led), "LED1", "the file keeps the friendly name");
    assert!(
        line_of(&s, led).starts_with("XLED1 "),
        "{}",
        line_of(&s, led)
    );
    assert!(line_of(&s, led).ends_with(" led"), "{}", line_of(&s, led));
    assert!(line_of(&s, r).starts_with("R1 "), "{}", line_of(&s, r));
    // Saved and read back, the name is the one shown.
    let back = Schematic::parse(&s.to_file_text()).unwrap();
    assert_eq!(back.part(led).map(|p| p.name.as_str()), Some("LED1"));
}

#[test]
fn an_old_file_keeps_its_names_and_its_netlist() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics/uno_pot_led.simf");
    let s = Schematic::load(&path).unwrap();
    let uno = s.part_named("XUNO").expect("the old name is kept");
    assert_eq!(uno.netlist_name(), "XUNO");
    let g = generate(&s, &catalog(), "t").unwrap_or_else(|e| panic!("{e:?}"));
    assert!(g.text.lines().any(|l| l.starts_with("XUNO ")), "{}", g.text);
    assert!(!g.text.contains("XXUNO"), "{}", g.text);
}

#[test]
fn a_name_need_not_start_with_its_letter() {
    let mut s = Schematic::new();
    let led = place(&mut s, component("led"), 0);
    let r = place(&mut s, PartKind::Element(Element::Resistor), 10);
    assert_eq!(name_problem(&s, led, "Status"), None);
    assert_eq!(name_problem(&s, r, "Load"), None);
    assert_eq!(name_problem(&s, r, "C9"), None, "it becomes RC9");
    assert_eq!(
        name_problem(&s, r, "R 1").as_deref(),
        Some("part `R 1`: a name is letters, digits and _, starting with a letter")
    );
    s.part_mut(r).unwrap().name = "Load".into();
    assert!(line_of(&s, r).starts_with("RLoad "), "{}", line_of(&s, r));
}

#[test]
fn a_component_named_like_an_element_does_not_clash_with_it() {
    let mut s = Schematic::new();
    let x = s.add_part(Part::new("R1", component("led"), Point::new(0, 0)));
    let r = s.add_part(Part::new(
        "R2",
        PartKind::Element(Element::Resistor),
        Point::new(10, 0),
    ));
    assert!(line_of(&s, x).starts_with("XR1 "), "{}", line_of(&s, x));
    assert!(line_of(&s, r).starts_with("R2 "), "{}", line_of(&s, r));
    assert_eq!(name_problem(&s, r, "R2"), None);
    // The same name is still refused, whatever the kinds: the window shows names.
    assert_eq!(
        name_problem(&s, r, "R1").as_deref(),
        Some("two parts are named `R1`: names differ in more than case")
    );
}

#[test]
fn two_names_that_give_one_netlist_name_are_refused() {
    let mut s = Schematic::new();
    s.add_part(Part::new("R1", component("led"), Point::new(0, 0)));
    let old = s.add_part(Part::new("XR1", component("led"), Point::new(10, 0)));
    let message = "parts `R1` and `XR1` would both be `XR1` in the netlist: rename one";
    let problems = generate(&s, &catalog(), "t").unwrap_err();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].message, message);
    assert_eq!(problems[0].item, Some(old));
    assert_eq!(name_problem(&s, old, "XR1").as_deref(), Some(message));
    assert_eq!(name_problem(&s, old, "LED7"), None);
}

#[test]
fn a_new_name_skips_one_whose_netlist_name_is_taken() {
    let mut s = Schematic::new();
    // An old file's LED, named for the netlist.
    s.add_part(Part::new("XLED1", component("led"), Point::new(0, 0)));
    let new = place(&mut s, component("led"), 10);
    assert_eq!(name(&s, new), "LED2", "LED1 would be XLED1 in the netlist");
    assert!(generate(&s, &catalog(), "t").is_ok());
}

#[test]
fn a_current_reading_names_the_part_as_the_netlist_does() {
    let at = Point::new(0, 0);
    let led = Part::new("LED1", component("led"), at);
    assert_eq!(
        pin_reading(&led, 0, "a"),
        Reading::Ammeter {
            request: "XLED1.a".into(),
            signal: "I(XLED1:a)".into(),
        }
    );
    let load = Part::new("Load", PartKind::Element(Element::Resistor), at);
    assert_eq!(
        pin_reading(&load, 0, "p"),
        Reading::Signal("I(RLoad)".into())
    );
    let q = Part::new("Amp", PartKind::Element(Element::Bjt), at);
    assert_eq!(pin_reading(&q, 1, "b"), Reading::Signal("Ib(QAmp)".into()));
}
