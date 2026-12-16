//! A schematic drawn to match a test circuit simulates exactly as the circuit's netlist
//! does, bit for bit: the schematic's path into the engine is the netlist's.

use std::path::{Path, PathBuf};

use simf_core::Dataset;
use simf_netlist::{ParseOptions, Simulation, parse_file, parse_with, simulate};
use simf_schematic::{Catalog, Element, Part, PartKind, Point, Schematic, parse};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Adds `part` and puts a label (or a ground, for `0`) naming its net on each pin.
fn place(s: &mut Schematic, catalog: &Catalog, part: Part, nets: &[&str]) {
    let pins = catalog.pins(&part).unwrap();
    assert_eq!(pins.len(), nets.len(), "{}", part.name);
    for (pin, net) in pins.iter().zip(nets) {
        if *net == "0" {
            s.add_ground(pin.at);
        } else {
            s.add_label(*net, pin.at);
        }
    }
    s.add_part(part);
}

fn element(name: &str, element: Element, at: (i32, i32), value: &str) -> Part {
    Part::new(name, PartKind::Element(element), Point::new(at.0, at.1)).with_value(value)
}

fn bits(dataset: &Dataset) -> Vec<(String, Vec<u64>)> {
    dataset
        .axis
        .iter()
        .chain(&dataset.signals)
        .map(|s| {
            (
                s.name.clone(),
                s.values.iter().map(|v| v.to_bits()).collect(),
            )
        })
        .collect()
}

fn assert_same(case: &Simulation, drawn: &Simulation, what: &str) {
    assert_eq!(case.runs.len(), drawn.runs.len(), "{what}");
    for (a, b) in case.runs.iter().zip(&drawn.runs) {
        assert_eq!(a.datasets.len(), b.datasets.len(), "{what}");
        for (x, y) in a.datasets.iter().zip(&b.datasets) {
            assert!(x.len() > 10, "{what}: {} points", x.len());
            assert_eq!(bits(x), bits(y), "{what}");
            assert_eq!(x.events, y.events, "{what}");
        }
    }
}

fn run_schematic(s: &Schematic, catalog: &Catalog, dir: &Path) -> Simulation {
    let parsed =
        parse(s, catalog, dir, "drawn", &ParseOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        parsed.generated.warnings.is_empty(),
        "{:?}",
        parsed.generated.warnings
    );
    simulate(&parsed.netlist).unwrap()
}

/// `tran_rc_step`: the output net is wired, with its label on the wire.
#[test]
fn rc_step() {
    let dir = repository().join("tests/circuits/tran_rc_step");
    let catalog = Catalog::for_folder(&dir, &[]);
    let mut s = Schematic::new();
    s.command = ".tran 0 5m 0 2u".into();
    s.directives = vec![".options plotwinsize=0 numdgt=15".into()];
    place(
        &mut s,
        &catalog,
        element(
            "V1",
            Element::VoltageSource,
            (0, 0),
            "PULSE(0 1 1u 1n 1n 1 2)",
        ),
        &["in", "0"],
    );
    // R1 from (10, 0) to (10, 4), C1 from (20, 0) to (20, 4): R1.n wired to C1.p.
    s.add_part(element("R1", Element::Resistor, (10, 0), "1k"));
    s.add_label("in", Point::new(10, 0));
    s.add_part(element("C1", Element::Capacitor, (20, 0), "1u"));
    s.add_wire(Point::new(10, 4), Point::new(15, 4));
    s.add_wire(Point::new(15, 4), Point::new(15, 0));
    s.add_wire(Point::new(15, 0), Point::new(20, 0));
    s.add_label("out", Point::new(15, 2));
    s.add_ground(Point::new(20, 4));

    let case = simulate(&parse_file(dir.join("circuit.cir")).unwrap()).unwrap();
    assert_same(&case, &run_schematic(&s, &catalog, &dir), "tran_rc_step");
}

/// `bjt_ce_amplifier`: a transistor with its `.model` in the directives.
#[test]
fn bjt_amplifier() {
    let dir = repository().join("tests/circuits/bjt_ce_amplifier");
    let catalog = Catalog::for_folder(&dir, &[]);
    let case_text = std::fs::read_to_string(dir.join("circuit.cir")).unwrap();
    let model = case_text
        .lines()
        .find(|l| l.starts_with(".model"))
        .unwrap()
        .to_string();
    let mut s = Schematic::new();
    s.command = ".tran 0 3m 0 2u".into();
    s.directives = vec![model, ".options plotwinsize=0 numdgt=15 reltol=1e-5".into()];
    let parts: [(&str, Element, &str, &[&str]); 11] = [
        ("VCC", Element::VoltageSource, "12", &["cc", "0"]),
        (
            "VIN",
            Element::VoltageSource,
            "SIN(0 10m 1k 0 0 0)",
            &["in", "0"],
        ),
        ("C1", Element::Capacitor, "10u", &["in", "b"]),
        ("R1", Element::Resistor, "47k", &["cc", "b"]),
        ("R2", Element::Resistor, "10k", &["b", "0"]),
        ("RC", Element::Resistor, "3.9k", &["cc", "c"]),
        ("RE", Element::Resistor, "1k", &["e", "0"]),
        ("CE", Element::Capacitor, "100u", &["e", "0"]),
        ("C2", Element::Capacitor, "10u", &["c", "out"]),
        ("RL", Element::Resistor, "10k", &["out", "0"]),
        ("Q1", Element::Bjt, "QN", &["c", "b", "e"]),
    ];
    for (k, (name, kind, value, nets)) in parts.into_iter().enumerate() {
        place(
            &mut s,
            &catalog,
            element(name, kind, (10 * k as i32, 0), value),
            nets,
        );
    }
    let case = simulate(&parse_file(dir.join("circuit.cir")).unwrap()).unwrap();
    assert_same(
        &case,
        &run_schematic(&s, &catalog, &dir),
        "bjt_ce_amplifier",
    );
}

/// The sketch `fade` (shortened, and from its built `.hex`): the ATmega328P
/// with its firmware named relative to the schematic's folder.
#[test]
fn chip_with_firmware() {
    let dir = repository().join("tests/sketches/fade");
    let catalog = Catalog::for_folder(&dir, &[]);
    let case_text = std::fs::read_to_string(dir.join("circuit.cir"))
        .unwrap()
        .replace("firmware=fade.ino", "firmware=fade.hex")
        .replace(".tran 0 0.8", ".tran 0 30m");
    let case = simulate(&parse_with(&case_text, &dir, &ParseOptions::default()).unwrap()).unwrap();

    let mut s = Schematic::new();
    s.command = ".tran 0 30m".into();
    place(
        &mut s,
        &catalog,
        element("VCC", Element::VoltageSource, (0, 0), "5"),
        &["vcc", "0"],
    );
    let chip_nets = [
        "pc6", "pd0", "pd1", "pd2", "pd3", "pd4", "vcc", "0", "pb6", "pb7", "pd5", "pd6", "pd7",
        "pb0", "pb1", "pb2", "pb3", "pb4", "pb5", "vcc", "aref", "0", "pc0", "pc1", "pc2", "pc3",
        "pc4", "pc5",
    ];
    place(
        &mut s,
        &catalog,
        Part::new(
            "X1",
            PartKind::Component("atmega328p".into()),
            Point::new(10, 0),
        )
        .with_parameter("firmware", "fade.hex")
        .with_parameter("lfuse", "0xC0"),
        &chip_nets,
    );
    let rest: [(&str, Element, &str, &[&str]); 5] = [
        ("R6", Element::Resistor, "100k", &["pd6", "f6"]),
        ("C6", Element::Capacitor, "1u", &["f6", "0"]),
        ("R9", Element::Resistor, "100k", &["pb1", "f9"]),
        ("C9", Element::Capacitor, "1u", &["f9", "0"]),
        ("R5", Element::Resistor, "10k", &["pd5", "0"]),
    ];
    for (k, (name, kind, value, nets)) in rest.into_iter().enumerate() {
        place(
            &mut s,
            &catalog,
            element(name, kind, (30 + 10 * k as i32, 0), value),
            nets,
        );
    }
    // Pins left open in the case are open here too: their nets are named by labels,
    // so no "not connected" warnings.
    let drawn = run_schematic(&s, &catalog, &dir);
    assert_same(&case, &drawn, "fade");
    let pd6 = drawn.runs[0].datasets[0].signal("V(pd6)").unwrap();
    assert!(
        pd6.values.iter().any(|&v| v > 4.0),
        "the PWM never went high"
    );
}
