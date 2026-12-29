//! A KiCad schematic becomes one of SimF's: with the same nets, which are written here by hand,
//! and with nothing left out in silence. Two small circuits are run against their formulas.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{File, UP, folder};
use simf_kicad::{Choice, Choices, Import, ImportError, KicadSchematic, Questions};
use simf_netlist::{ParseOptions, simulate};
use simf_schematic::{Catalog, Schematic, generate, parse};

fn catalog() -> Catalog {
    Catalog::new(Vec::new())
}

fn read(file: &File, test: &str) -> KicadSchematic {
    KicadSchematic::read(file.write(&folder(test), "t.kicad_sch")).unwrap()
}

fn accepted() -> Choices {
    Choices {
        accept_supplies: true,
        ..Choices::default()
    }
}

fn import(file: &File, choices: &Choices, test: &str) -> Import {
    let import = read(file, test).import(&catalog(), choices);
    import.unwrap_or_else(|e| panic!("{e:?}"))
}

fn questions(file: &File, choices: &Choices, test: &str) -> Questions {
    match read(file, test).import(&catalog(), choices) {
        Err(ImportError::Questions(q)) => q,
        other => panic!("no question: {other:?}"),
    }
}

/// The words of each part's line in the netlist, by its name.
fn lines(schematic: &Schematic) -> BTreeMap<String, Vec<String>> {
    let text = generate(schematic, &catalog(), "t").unwrap().text;
    text.lines()
        .skip(1)
        .filter(|l| l.starts_with(|c: char| c.is_ascii_alphabetic()))
        .map(|l| {
            let mut words = l.split_whitespace().map(str::to_string);
            (words.next().unwrap(), words.collect())
        })
        .collect()
}

fn component(name: &str, pins: &[(&str, Option<&str>)]) -> Choice {
    Choice::Component {
        name: name.into(),
        pins: pins
            .iter()
            .map(|(n, p)| (n.to_string(), p.map(str::to_string)))
            .collect(),
    }
}

/// `V1` at the left of `R1` over the part `lower`, whose middle is `out`; the ground below.
fn two_in_series(value: &str, lower: (&str, &str, &str), fields: &[(&str, &str)]) -> File {
    let mut f = File::new();
    f.source("V1", 0, 10, fields);
    f.part("Device:R", "R1", value, 20, 7);
    f.part(lower.0, lower.1, lower.2, 20, 17);
    f.wire(0, 7, 0, 4).wire(0, 4, 20, 4);
    f.wire(20, 10, 20, 14).label("label", "out", 20, 12);
    f.wire(0, 13, 0, 20).wire(0, 20, 20, 20).power("GND", 0, 20);
    f
}

fn run(schematic: &Schematic) -> simf_netlist::Simulation {
    let options = ParseOptions::default();
    let parsed = parse(schematic, &catalog(), Path::new("."), "t", &options).unwrap();
    simulate(&parsed.netlist).unwrap()
}

#[test]
fn a_divider_gives_the_formula_s_voltage() {
    let fields = [
        ("Sim.Device", "V"),
        ("Sim.Type", "DC"),
        ("Sim.Params", "dc=9"),
    ];
    let f = two_in_series("4k7", ("Device:R", "R2", "10K 1%"), &fields);
    let done = import(&f, &accepted(), "divider");
    assert!(
        done.left_out.is_empty() && done.notes.is_empty(),
        "{done:?}"
    );
    let mut schematic = done.schematic;
    schematic.command = ".op".into();
    let result = run(&schematic);
    let v = result.runs[0].datasets[0].signal("V(out)").unwrap().values[0];
    let expected = 9.0 * 10_000.0 / 14_700.0;
    assert!((v - expected).abs() < 1e-6, "{v} {expected}");
}

#[test]
fn an_rc_filter_charges_as_the_formula_says() {
    // 1 k and 1 uF: a time constant of 1 ms. KiCad's `M` would be mega, `u` is micro.
    let fields = [
        ("Sim.Device", "V"),
        ("Sim.Type", "PULSE"),
        ("Sim.Params", "y1=0 y2=5 td=0 tr=1n tf=1n tw=1 per=2"),
    ];
    let mut f = two_in_series("1K", ("Device:C", "C1", "1uF"), &fields);
    f.add("(text \".tran 1u 2m\" (at 0 0 0))");
    let result = run(&import(&f, &accepted(), "rc").schematic);
    let data = &result.runs[0].datasets[0];
    let out = data.signal("V(out)").unwrap();
    let last = *out.values.last().unwrap();
    let expected = 5.0 * (1.0 - (-2.0_f64).exp());
    assert!((last - expected).abs() < 5e-3, "{last} {expected}");
}

#[test]
fn a_part_s_own_turn_keeps_its_pins_on_their_nets() {
    // Pin 1 of each resistor to the label `in` and pin 2 to ground, however it is turned.
    let turns = [
        ((0, ""), (0, -3)),
        ((90, ""), (-3, 0)),
        ((180, ""), (0, 3)),
        ((270, ""), (3, 0)),
        ((0, "x"), (0, 3)),
        ((90, "x"), (-3, 0)),
        ((180, "x"), (0, -3)),
        ((270, "y"), (-3, 0)),
    ];
    let mut f = File::new();
    for (k, (turn, first)) in turns.into_iter().enumerate() {
        let (x, y) = (20 * (k as i32 % 4), 20 * (k as i32 / 4));
        f.unit(
            "Device:R",
            &format!("R{}", k + 1),
            "1k",
            1,
            ((x, y), turn),
            "",
        );
        f.label("label", "in", x + first.0, y + first.1);
        f.power("GND", x - first.0, y - first.1);
    }
    let lines = lines(&import(&f, &accepted(), "turned").schematic);
    assert_eq!(lines.len(), 8);
    for (name, words) in &lines {
        assert_eq!(words[..3], ["in", "0", "1k"], "{name}");
    }
}

#[test]
fn a_supply_is_a_source_and_its_voltage_is_asked() {
    let mut f = File::new();
    f.part("Device:R", "R1", "1k", 0, 0)
        .power("+3V3", 0, -3)
        .power("GND", 0, 3);
    f.part("Device:R", "R2", "1k", 20, 0)
        .power("VCC", 20, -3)
        .power("GND", 20, 3);
    f.part("Device:R", "R3", "1k", 40, 0)
        .power("-12V", 40, -3)
        .power("AGND", 40, 3);
    // Nobody accepted anything yet: every supply is asked, with what its name says.
    let asked = questions(&f, &Choices::default(), "supplies");
    assert!(asked.unknown.is_empty());
    let mut proposals: Vec<(&str, Option<f64>, bool)> = asked
        .supplies
        .iter()
        .map(|s| (s.name.as_str(), s.proposal, s.settled))
        .collect();
    proposals.sort_by(|a, b| a.0.cmp(b.0));
    assert_eq!(
        proposals,
        [
            ("+3V3", Some(3.3), false),
            ("-12V", Some(-12.0), false),
            ("AGND", Some(0.0), false),
            ("VCC", None, false),
        ]
    );
    // Accepted, only the one without a number is left.
    let asked = questions(&f, &accepted(), "supplies-2");
    let open: Vec<&str> = asked
        .supplies
        .iter()
        .filter(|s| !s.settled)
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(open, ["VCC"]);

    let mut choices = accepted();
    choices.supplies.insert("VCC".into(), Some(5.0));
    let mut schematic = import(&f, &choices, "supplies-3").schematic;
    schematic.command = ".op".into();
    let result = run(&schematic);
    let lines = lines(&schematic);
    for (part, volts) in [("R1", 3.3), ("R2", 5.0), ("R3", -12.0)] {
        let node = format!("V({})", lines[part][0]);
        let v = result.runs[0].datasets[0].signal(&node).unwrap().values[0];
        assert!((v - volts).abs() < 1e-9, "{part}: {v}");
    }

    // A supply that the circuit makes gets no source.
    choices.supplies.insert("VCC".into(), None);
    let schematic = import(&f, &choices, "supplies-4").schematic;
    let sources = |s: &Schematic| {
        s.parts
            .iter()
            .filter(|p| {
                p.kind == simf_schematic::PartKind::Element(simf_schematic::Element::VoltageSource)
            })
            .count()
    };
    assert_eq!(sources(&schematic), 3);
}

#[test]
fn an_unknown_part_is_asked_and_never_dropped_in_silence() {
    let mut f = File::new();
    f.part("T:CHIP", "U1", "FOO123", 20, 20)
        .part("T:CHIP", "U2", "FOO123", 60, 20);
    for x in [20, 60] {
        f.label("label", "in", x - 4, 20).power("GND", x, 24);
        f.label("label", "out", x + 4, 20);
    }
    f.part("Device:R", "R1", "1k", 0, 0)
        .label("label", "in", 0, -3)
        .power("GND", 0, 3);
    f.part("Device:R", "R2", "1k", 8, 0)
        .label("label", "out", 8, -3)
        .power("GND", 8, 3);
    let asked = questions(&f, &accepted(), "unknown");
    // Two of a kind are one question.
    assert_eq!(asked.unknown.len(), 1);
    let unknown = &asked.unknown[0];
    assert_eq!(unknown.references, ["U1", "U2"]);
    assert_eq!(
        (unknown.symbol.as_str(), unknown.value.as_str()),
        ("T:CHIP", "FOO123")
    );
    let pins: Vec<(&str, &str, bool)> = unknown
        .pins
        .iter()
        .map(|p| (p.number.as_str(), p.name.as_str(), p.connected))
        .collect();
    assert_eq!(
        pins,
        [("1", "FOO", true), ("2", "gnd", true), ("3", "OUT", true)]
    );

    // `gnd` and `out` match by name (lm35: vs, out, gnd); `FOO` must be said.
    let mut choices = accepted();
    choices.parts.insert("U1".into(), component("lm35", &[]));
    choices.parts.insert("U2".into(), Choice::LeaveOut);
    let asked = questions(&f, &choices, "unknown-2");
    assert_eq!(asked.unknown.len(), 1);
    assert_eq!(asked.unknown[0].references, ["U1"]);
    assert!(
        asked.unknown[0].hint.contains("1 (`FOO`)"),
        "{}",
        asked.unknown[0].hint
    );

    choices
        .parts
        .insert("U1".into(), component("lm35", &[("1", Some("vs"))]));
    let done = import(&f, &choices, "unknown-3");
    assert_eq!(done.left_out.len(), 1);
    assert!(
        done.left_out[0].starts_with("U2 (FOO123)"),
        "{:?}",
        done.left_out
    );
    let lines = lines(&done.schematic);
    let nodes = &lines["XU1"];
    let def = catalog().component("lm35").unwrap();
    for (pin, node) in [("vs", "in"), ("out", "out"), ("gnd", "0")] {
        let k = def.pins.iter().position(|p| p == pin).unwrap();
        assert_eq!(nodes[k], node, "{pin}: {nodes:?}");
    }

    // A component that is not there is no answer.
    choices
        .parts
        .insert("U1".into(), component("nothing_like_it", &[]));
    let asked = questions(&f, &choices, "unknown-4");
    assert!(asked.unknown[0].hint.contains("nothing_like_it"));
}

#[test]
fn an_led_may_have_a_pad_that_is_not_wired() {
    let mut f = File::new();
    let pins = [("1", "K"), ("2", "A"), ("3", "PAD")];
    f.symbol("LED:Mine", "LED with a pad", &pins);
    f.unit("LED:Mine", "D1", "GREEN", 1, ((0, 0), UP), "");
    for (k, net) in ["k", "a"].into_iter().enumerate() {
        let k = k as i32;
        f.label("label", net, 0, 4 * k);
        f.part("Device:R", &format!("R{k}"), "1k", 40, 12 * k);
        f.label("label", net, 40, 12 * k - 3)
            .power("GND", 40, 12 * k + 3);
    }
    let lines = lines(&import(&f, &accepted(), "pad").schematic);
    assert_eq!(lines["XD1"], ["a", "k", "led", "color=green"]);
}

#[test]
fn a_photoresistors_value_is_said_to_be_left_out() {
    let pins = [("1", ""), ("2", "")];
    let done = import(
        &alone("Device:R_Photo", "", "5k", &pins, &[]),
        &accepted(),
        "photo",
    );
    let said = done.notes.join("\n");
    assert!(said.contains("`5k` does not say in what light"), "{said}");
}

#[test]
fn two_nets_never_meet_in_one_pin() {
    let mut f = File::new();
    f.part("T:CHIP", "U1", "x", 20, 20);
    f.label("label", "a", 16, 20)
        .label("label", "b", 24, 20)
        .power("GND", 20, 24);
    for (r, x, net) in [("R1", 0, "a"), ("R2", 8, "b")] {
        f.part("Device:R", r, "1k", x, 0)
            .label("label", net, x, -3)
            .power("GND", x, 3);
    }
    let mut choices = accepted();
    let both = [("1", Some("vs")), ("3", Some("vs"))];
    choices.parts.insert("U1".into(), component("lm35", &both));
    let asked = questions(&f, &choices, "torn");
    let hint = &asked.unknown[0].hint;
    assert!(hint.contains("1 and 3") && hint.contains("`vs`"), "{hint}");
}

#[test]
fn each_comparator_of_a_package_is_a_part() {
    // KiCad's LM339: unit k's output, - and +, and the supplies in the fifth.
    let id = "Comparator:LM339";
    let pins: &[(&str, &str)] = &[("2", ""), ("4", "-"), ("5", "+"), ("3", "V+"), ("12", "V-")];
    let done = import(&alone(id, "", "LM339", pins, &[]), &accepted(), "four");
    let lines = lines(&done.schematic);
    let (name, words) = lines.iter().find(|(n, _)| n.starts_with('X')).unwrap();
    assert_eq!(words.join(" "), "n5 n4 n3 n12 n2 lm339");
    assert!(name.ends_with('A'), "one of four: {name}");
    let pins: &[(&str, &str)] = &[("7", ""), ("6", "-"), ("5", "+"), ("8", "V+"), ("4", "V-")];
    let done = import(
        &alone("Comparator:LM393", "", "x", pins, &[]),
        &accepted(),
        "two",
    );
    let lines = self::lines(&done.schematic);
    let (_, words) = lines.iter().find(|(n, _)| n.starts_with('X')).unwrap();
    assert_eq!(words.join(" "), "n5 n6 n8 n4 n7 lm393");
}

#[test]
fn each_half_of_an_lm358_is_an_amplifier_with_the_shared_supply() {
    let id = "Amplifier_Operational:LM358";
    let mut f = File::new();
    // Two followers, and the unit with the supply pins apart from both.
    for (unit, y, input, output) in [(1, 20, "a", "p"), (2, 60, "b", "q")] {
        f.unit(id, "U1", "LM358", unit, ((20, y), UP), "");
        f.label("label", input, 14, y - 2);
        f.label("label", output, 26, y)
            .label("label", output, 14, y + 2);
    }
    f.unit(id, "U1", "LM358", 3, ((60, 20), UP), "");
    f.power("+9V", 60, 14).power("GND", 60, 26);
    for (k, net) in ["a", "b", "p", "q"].into_iter().enumerate() {
        let x = 10 * k as i32;
        f.part("Device:R", &format!("R{k}"), "1k", x, 90);
        f.label("label", net, x, 87).power("GND", x, 93);
    }
    let schematic = import(&f, &accepted(), "lm358").schematic;
    let lines = lines(&schematic);
    // Its pins: inp, inn, vcc, vee, out.
    let a = &lines["XU1A"];
    let b = &lines["XU1B"];
    assert_eq!([&a[0], &a[1], &a[3], &a[4]], ["a", "p", "0", "p"]);
    assert_eq!([&b[0], &b[1], &b[3], &b[4]], ["b", "q", "0", "q"]);
    assert_eq!(a[2], b[2]);
}

#[test]
fn what_kicad_leaves_out_is_left_out_and_said() {
    let mut f = File::new();
    let mut r = |name: &str, x: i32, more: &str| {
        f.unit("Device:R", name, "1k", 1, ((x, 0), UP), more);
        f.label("label", "a", x, -3).power("GND", x, 3);
    };
    r("R1", 0, "");
    r("R2", 8, "(dnp yes)");
    r("R3", 16, "(exclude_from_sim yes)");
    r("R4", 24, "(property \"Sim.Enable\" \"0\")");
    f.part("Device:Crystal", "Y1", "16MHz", 40, 0);
    let asked = questions(&f, &accepted(), "fitted");
    assert_eq!(asked.unknown[0].references, ["Y1"]);
    assert!(asked.unknown[0].hint.contains("no crystal"));
    let mut choices = accepted();
    choices.parts.insert("Y1".into(), Choice::LeaveOut);
    let done = import(&f, &choices, "fitted-2");
    assert_eq!(lines(&done.schematic).keys().collect::<Vec<_>>(), ["R1"]);
    let said = done.left_out.join("\n");
    for name in ["R2", "R3", "R4", "Y1"] {
        assert!(said.contains(name), "{name}: {said}");
    }
}

#[test]
fn a_symbol_missing_from_the_file_can_only_be_left_out() {
    let mut f = File::new();
    f.part("Gone:Away", "U9", "x", 0, 0);
    f.part("Device:R", "R1", "1k", 20, 0)
        .power("GND", 20, 3)
        .label("label", "a", 20, -3);
    let asked = questions(&f, &accepted(), "gone");
    assert!(asked.unknown[0].hint.contains("does not have its symbol"));
    let mut choices = accepted();
    choices.parts.insert("U9".into(), component("lm35", &[]));
    assert_eq!(questions(&f, &choices, "gone-2").unknown.len(), 1);
    choices.parts.insert("U9".into(), Choice::LeaveOut);
    assert_eq!(import(&f, &choices, "gone-3").left_out.len(), 1);
}

#[test]
fn a_value_that_is_no_number_stops_the_run_and_is_said() {
    let mut f = File::new();
    f.part("Device:R", "R1", "TBD", 0, 0)
        .power("GND", 0, 3)
        .label("label", "a", 0, -3);
    let done = import(&f, &accepted(), "value");
    assert!(
        done.notes
            .iter()
            .any(|n| n.contains("R1") && n.contains("TBD")),
        "{:?}",
        done.notes
    );
    let options = ParseOptions::default();
    assert!(parse(&done.schematic, &catalog(), Path::new("."), "t", &options).is_err());
}

#[test]
fn sheets_inside_are_drawn_beside_each_other_with_their_nets() {
    let dir = folder("sheets");
    let mut inner = File::inner("inner", &["/root/one", "/root/two"]);
    inner.part("Device:R", "R1,R2", "1k", 10, 10);
    inner
        .label("hierarchical_label", "IN", 10, 7)
        .label("label", "mid", 10, 13);
    inner.part("Device:R", "R3,R4", "2k", 20, 10);
    inner.label("label", "mid", 20, 7).power("GND", 20, 13);
    inner.write(&dir, "inner.kicad_sch");
    let mut f = File::new();
    f.sheet("one", "inner.kicad_sch", &[("IN", 0, 0)]);
    f.sheet("two", "inner.kicad_sch", &[("IN", 30, 0)]);
    f.label("label", "a", 0, 0).label("label", "b", 30, 0);
    let path = f.write(&dir, "t.kicad_sch");
    let kicad = KicadSchematic::read(path).unwrap();
    let schematic = kicad.import(&catalog(), &accepted()).unwrap().schematic;
    let lines = lines(&schematic);
    assert_eq!(lines["R1"][0], "a");
    assert_eq!(lines["R2"][0], "b");
    // The two sheets' `mid` are two nets.
    assert_eq!(lines["R1"][1], lines["R3"][0]);
    assert_eq!(lines["R2"][1], lines["R4"][0]);
    assert_ne!(lines["R1"][1], lines["R2"][1]);
    assert_eq!(
        (lines["R3"][1].as_str(), lines["R4"][1].as_str()),
        ("0", "0")
    );
}

/// What is imported is a file that SimF reads back the same.
#[test]
fn an_imported_schematic_is_saved_and_read_back() {
    let f = two_in_series(
        "4k7",
        ("Device:R", "R2", "10k"),
        &[("Sim.Device", "V"), ("Sim.Params", "dc=9")],
    );
    let schematic = import(&f, &accepted(), "saved").schematic;
    let again = Schematic::parse(&schematic.to_file_text()).unwrap();
    assert_eq!(lines(&again), lines(&schematic));
    assert_eq!(lines(&schematic).len(), 3);
}

/// One symbol, with each pin on a net of its own: `n1` is that of pin 1.
fn alone(
    id: &str,
    about: &str,
    value: &str,
    pins: &[(&str, &str)],
    fields: &[(&str, &str)],
) -> File {
    let mut f = File::new();
    let more: String = fields
        .iter()
        .map(|(n, v)| format!("(property \"{n}\" \"{v}\")"))
        .collect();
    f.symbol(id, about, pins);
    f.unit(id, "Z1", value, 1, ((0, 0), UP), &more);
    for (k, (number, _)) in pins.iter().enumerate() {
        let (net, y) = (format!("n{number}"), 4 * k as i32);
        f.label("label", &net, 0, y);
        // Something else on the net.
        f.part("Device:R", &format!("R{number}"), "1k", 40, 12 * k as i32);
        f.label("label", &net, 40, 12 * k as i32 - 3);
        f.power("GND", 40, 12 * k as i32 + 3);
    }
    f
}

/// The names and the pins are those of KiCad 10's own symbols; which pin is which is the
/// makers' (a diode's pin 1 is its cathode) and SPICE's order: `D a k`, `Q c b e`, `M d g s b`.
#[test]
fn diodes_and_transistors_keep_their_pins() {
    let diode: &[(&str, &str)] = &[("1", "K"), ("2", "A")];
    let ebc: &[(&str, &str)] = &[("1", "E"), ("2", "B"), ("3", "C")];
    let cbe: &[(&str, &str)] = &[("1", "C"), ("2", "B"), ("3", "E")];
    let gds: &[(&str, &str)] = &[("1", "G"), ("2", "D"), ("3", "S")];
    for (id, about, value, pins, want) in [
        (
            "Diode:1N4148",
            "100V 0.15A standard switching diode",
            "1N4148",
            diode,
            "X? n2 n1 1n4148",
        ),
        (
            "Device:D_Zener",
            "Zener diode",
            "5V1",
            diode,
            "X? n2 n1 zener voltage=5.1",
        ),
        (
            "Transistor_BJT:2N3904",
            "0.2A Ic, 40V Vce, Small Signal NPN Transistor",
            "2N3904",
            ebc,
            "X? n3 n2 n1 2n3904",
        ),
        (
            "Transistor_BJT:BC557",
            "0.1A Ic, 45V Vce, PNP Small Signal Transistor",
            "BC557",
            cbe,
            "X? n1 n2 n3 bc557",
        ),
        (
            "Transistor_FET:IRF540N",
            "33A Id, 100V Vds, HEXFET N-Channel MOSFET",
            "IRF540N",
            gds,
            "X? n2 n1 n3 irf540n",
        ),
        // Those that SimF does not have, as SPICE's defaults; a value is only that part's name.
        (
            "Diode:BAT85",
            "30V 0.2A Schottky barrier diode",
            "BAT85",
            diode,
            "D? n2 n1 D_default",
        ),
        (
            "Device:D_Zener",
            "Zener diode",
            "2V7",
            diode,
            "D? n2 n1 DZ_2_7",
        ),
        (
            "Diode:1N47xxA",
            "1300mW Silicon planar power Zener diodes, DO-41",
            "1N4742A",
            diode,
            "X? n2 n1 zener voltage=12",
        ),
        (
            "Transistor_BJT:BC847",
            "0.1A Ic, 45V Vce, NPN Transistor, SOT-23",
            "BC847",
            &[("1", "B"), ("2", "E"), ("3", "C")],
            "Q? n3 n1 n2 NPN_default",
        ),
        (
            "Transistor_FET:IRLZ34N",
            "30A Id, 55V Vds, N-Channel HEXFET Power MOSFET, TO-220AB",
            "IRLZ34N",
            gds,
            "M? n2 n1 n3 n3 IRLZ34N",
        ),
        (
            "Transistor_BJT:TIP120",
            "5A Ic, 60V Vce, Silicon Darlington Power NPN Transistor, TO-220",
            "TIP120",
            &[("1", "B"), ("2", "C"), ("3", "E")],
            "X? n2 n1 n3 tip120",
        ),
        // Another number that only begins like one of SimF's.
        (
            "Transistor_BJT:TIP1200",
            "NPN Transistor, TO-220",
            "TIP1200",
            &[("1", "B"), ("2", "C"), ("3", "E")],
            "Q? n2 n1 n3 NPN_default",
        ),
        (
            "Transistor_FET:2N7000",
            "0.2A Id, 200V Vds, N-Channel MOSFET, 2.6V Logic Level, TO-92",
            "2N7000",
            &[("1", "S"), ("2", "G"), ("3", "D")],
            "X? n3 n2 n1 2n7000",
        ),
        (
            "Device:LED",
            "Light emitting diode",
            "GREEN",
            diode,
            "X? n2 n1 led color=green",
        ),
        (
            "Transistor_BJT:2N2219",
            "800mA Ic, 50V Vce, NPN Transistor",
            "2N2222",
            ebc,
            "X? n3 n2 n1 2n2222",
        ),
    ] {
        let done = import(&alone(id, about, value, pins, &[]), &accepted(), "polarity");
        let lines = lines(&done.schematic);
        let line = lines.iter().find(|(n, _)| !n.starts_with('R')).unwrap();
        let want: Vec<&str> = want.split(' ').skip(1).collect();
        assert_eq!(line.1[..want.len()], want, "{id}: {line:?}");
    }
    // A model with resistors inside, or another kind of transistor, is no plain one.
    let bec: &[(&str, &str)] = &[("1", "B"), ("2", "E"), ("3", "C")];
    let dgs: &[(&str, &str)] = &[("1", "D"), ("2", "G"), ("3", "S")];
    for (id, about, pins) in [
        (
            "Transistor_BJT:DTA114E",
            "Digital PNP Transistor, 10k/10k, SOT-23",
            bec,
        ),
        (
            "Transistor_FET:2N3819",
            "20mA Id, 25V Vgs, N-Channel FET Transistor, TO-92",
            dgs,
        ),
        ("Transistor_FET:J111", "20mA min, 35V, N-Channel JFET", dgs),
    ] {
        let f = alone(id, about, "x", pins, &[]);
        assert_eq!(questions(&f, &accepted(), "other").unknown.len(), 1, "{id}");
    }
}

/// KiCad's pin numbers and names, and the pin of SimF's part that does the same.
#[test]
fn each_known_part_keeps_its_pins() {
    type Case<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str, &'a str)]);
    let cases: &[Case] = &[
        (
            "Motor:Motor_DC",
            "dc_motor",
            &[("1", "+", "a"), ("2", "-", "b")],
        ),
        (
            "Motor:Motor_Servo",
            "servo",
            &[("1", "PWM", "sig"), ("2", "+", "vcc"), ("3", "-", "gnd")],
        ),
        (
            "Motor:Stepper_Motor_bipolar",
            "stepper_bipolar",
            &[
                ("1", "", "a1"),
                ("2", "-", "a2"),
                ("3", "", "b1"),
                ("4", "", "b2"),
            ],
        ),
        (
            "Motor:Stepper_Motor_unipolar_6pin",
            "stepper_unipolar",
            &[
                ("1", "", "a"),
                ("2", "", "com1"),
                ("3", "-", "c"),
                ("4", "", "b"),
                ("5", "", "com2"),
                ("6", "", "d"),
            ],
        ),
        (
            "Relay:Relay_SPDT",
            "relay",
            &[
                ("11", "", "com"),
                ("12", "", "nc"),
                ("14", "", "no"),
                ("A1", "", "coil1"),
                ("A2", "", "coil2"),
            ],
        ),
        (
            "Switch:SW_Push",
            "push_button",
            &[("1", "1", "a"), ("2", "2", "b")],
        ),
        (
            "Switch:SW_SPDT",
            "slide_switch",
            &[("1", "A", "a"), ("2", "B", "com"), ("3", "C", "b")],
        ),
        (
            "Device:R_Potentiometer",
            "potentiometer",
            &[("1", "1", "a"), ("2", "2", "wiper"), ("3", "3", "b")],
        ),
        (
            "Device:Thermistor_NTC",
            "ntc",
            &[("1", "", "a"), ("2", "", "b")],
        ),
        (
            "Sensor_Temperature:LM35-LP",
            "lm35",
            &[
                ("1", "+V_{S}", "vs"),
                ("2", "V_{OUT}", "out"),
                ("3", "GND", "gnd"),
            ],
        ),
        (
            "Amplifier_Operational:LM741",
            "ua741",
            &[
                ("2", "-", "inn"),
                ("3", "+", "inp"),
                ("4", "V-", "vee"),
                ("6", "", "out"),
                ("7", "V+", "vcc"),
            ],
        ),
        (
            "Timer:NE555P",
            "timer555",
            &[
                ("1", "GND", "gnd"),
                ("2", "TRIG", "trig"),
                ("3", "OUT", "out"),
                ("4", "~{RST}", "reset"),
                ("5", "CONT", "ctrl"),
                ("6", "THRES", "thr"),
                ("7", "DISCH", "dis"),
                ("8", "VCC", "vcc"),
            ],
        ),
        (
            "Transistor_Array:ULN2003A",
            "uln2003a",
            &[
                ("1", "I1", "in1"),
                ("7", "I7", "in7"),
                ("8", "GND", "gnd"),
                ("9", "COM", "com"),
                ("10", "O7", "out7"),
                ("16", "O1", "out1"),
            ],
        ),
        (
            "Display_Character:HDSP-7801",
            "seven_segment",
            &[
                ("1", "CA", "com"),
                ("2", "F", "f"),
                ("3", "G", "g"),
                ("4", "E", "e"),
                ("5", "D", "d"),
                ("7", "DP", "dp"),
                ("8", "C", "c"),
                ("9", "B", "b"),
                ("10", "A", "a"),
            ],
        ),
        (
            "Display_Character:CC56-12GWA",
            "seven_segment_4",
            &[
                ("1", "e", "e"),
                ("2", "d", "d"),
                ("3", "DPX", "dp"),
                ("4", "c", "c"),
                ("5", "g", "g"),
                ("6", "CC4", "com4"),
                ("7", "b", "b"),
                ("8", "CC3", "com3"),
                ("9", "CC2", "com2"),
                ("10", "f", "f"),
                ("11", "a", "a"),
                ("12", "CC1", "com1"),
            ],
        ),
        (
            "Display_Character:WC1602A",
            "lcd_16x2",
            &[
                ("1", "VSS", "vss"),
                ("2", "VDD", "vdd"),
                ("3", "VO", "vo"),
                ("4", "RS", "rs"),
                ("5", "R/W", "rw"),
                ("6", "E", "e"),
                ("7", "D0", "d0"),
                ("11", "D4", "d4"),
                ("14", "D7", "d7"),
                ("15", "LED(+)", "a"),
                ("16", "LED(-)", "k"),
            ],
        ),
        ("Device:R_Photo", "ldr", &[("1", "", "a"), ("2", "", "b")]),
        (
            "Device:LED_ABGR",
            "rgb_led",
            &[
                ("1", "A", "com"),
                ("2", "BK", "b"),
                ("3", "GK", "g"),
                ("4", "RK", "r"),
            ],
        ),
        (
            "Device:LED_RGBK",
            "rgb_led",
            &[
                ("1", "RA", "r"),
                ("2", "GA", "g"),
                ("3", "BA", "b"),
                ("4", "K", "com"),
            ],
        ),
        (
            "LED:HDSP-4830",
            "led_bar_10",
            &[
                ("1", "A", "a1"),
                ("20", "K", "k1"),
                ("2", "A", "a2"),
                ("19", "K", "k2"),
                ("10", "A", "a10"),
                ("11", "K", "k10"),
            ],
        ),
        (
            "LED:WS2812B",
            "ws2812",
            &[
                ("1", "VDD", "vdd"),
                ("2", "DOUT", "dout"),
                ("3", "VSS", "gnd"),
                ("4", "DIN", "din"),
            ],
        ),
        (
            "Device:Buzzer",
            "buzzer_active",
            &[("1", "+", "p"), ("2", "-", "n")],
        ),
        (
            "Sensor:DHT11",
            "dht11",
            &[
                ("1", "VDD", "vcc"),
                ("2", "DATA", "data"),
                ("4", "GND", "gnd"),
            ],
        ),
        (
            "Sensor_Temperature:DS18B20",
            "ds18b20",
            &[
                ("1", "GND", "gnd"),
                ("2", "DQ", "dq"),
                ("3", "V_{DD}", "vdd"),
            ],
        ),
        (
            "Interface_Optical:TSOP38238",
            "ir_receiver",
            &[("1", "OUT", "out"), ("2", "GND", "gnd"), ("3", "Vs", "vcc")],
        ),
        (
            "Driver_Motor:L293D",
            "l293d",
            &[
                ("1", "EN1,2", "en12"),
                ("2", "1A", "in1"),
                ("3", "1Y", "out1"),
                ("4", "GND", "gnd"),
                ("6", "2Y", "out2"),
                ("7", "2A", "in2"),
                ("8", "VCC2", "vcc2"),
                ("9", "EN3,4", "en34"),
                ("10", "3A", "in3"),
                ("11", "3Y", "out3"),
                ("14", "4Y", "out4"),
                ("15", "4A", "in4"),
                ("16", "VCC1", "vcc1"),
            ],
        ),
        (
            "Driver_Motor:Pololu_Breakout_A4988",
            "a4988",
            &[
                ("2", "VDD", "vdd"),
                ("3", "1B", "a2"),
                ("4", "1A", "a1"),
                ("5", "2A", "b1"),
                ("6", "2B", "b2"),
                ("7", "GND", "gnd"),
                ("8", "VMOT", "vmot"),
                ("9", "~{ENABLE}", "enable"),
                ("10", "MS1", "ms1"),
                ("11", "MS2", "ms2"),
                ("12", "MS3", "ms3"),
                ("13", "~{RESET}", "reset"),
                ("14", "~{SLEEP}", "sleep"),
                ("15", "STEP", "step"),
                ("16", "DIR", "dir"),
            ],
        ),
        (
            "Switch:SW_DIP_x08",
            "dip_switch_8",
            &[
                ("1", "", "a1"),
                ("8", "", "a8"),
                ("9", "", "b8"),
                ("16", "", "b1"),
            ],
        ),
        (
            "Timer_RTC:DS1307+",
            "ds1307",
            &[
                ("4", "GND", "gnd"),
                ("5", "SDA", "sda"),
                ("6", "SCL", "scl"),
                ("7", "SQW/OUT", "sqw"),
                ("8", "VCC", "vcc"),
            ],
        ),
        (
            "Timer_RTC:DS3231M",
            "ds3231",
            &[
                ("2", "VCC", "vcc"),
                ("3", "~{INT}/SQW", "sqw"),
                ("5", "GND", "gnd"),
                ("15", "SDA", "sda"),
                ("16", "SCL", "scl"),
            ],
        ),
        (
            "Sensor_Motion:MPU-6050",
            "mpu6050",
            &[
                ("9", "AD0", "ad0"),
                ("12", "INT", "int"),
                ("13", "VDD", "vcc"),
                ("18", "GND", "gnd"),
                ("23", "SCL", "scl"),
                ("24", "SDA", "sda"),
            ],
        ),
        (
            "Sensor:BME280",
            "bme280",
            &[
                ("1", "GND", "gnd"),
                ("3", "SDI", "sda"),
                ("4", "SCK", "scl"),
                ("5", "SDO", "sdo"),
                ("8", "VDD", "vcc"),
            ],
        ),
        (
            "Isolator:PC817",
            "pc817",
            &[
                ("1", "", "a"),
                ("2", "", "k"),
                ("3", "", "e"),
                ("4", "", "c"),
            ],
        ),
        (
            "Regulator_Linear:L7805",
            "lm7805",
            &[("1", "IN", "in"), ("2", "GND", "gnd"), ("3", "OUT", "out")],
        ),
        (
            "Regulator_Linear:LM7805_TO220",
            "lm7805",
            &[("1", "VI", "in"), ("2", "GND", "gnd"), ("3", "VO", "out")],
        ),
        (
            "Regulator_Linear:AMS1117-3.3",
            "ams1117_33",
            &[("1", "GND", "gnd"), ("2", "VO", "out"), ("3", "VI", "in")],
        ),
        (
            "Regulator_Linear:LM317_TO3",
            "lm317",
            &[("1", "ADJ", "adj"), ("2", "VI", "in"), ("3", "VO", "out")],
        ),
        // Texas Instruments' and others' pinout of the 74HC00: 1A 1B 1Y ... GND at 7, VCC at 14.
        (
            "74xx:74HC00",
            "74hc00",
            &[
                ("1", "", "a1"),
                ("2", "", "b1"),
                ("3", "", "y1"),
                ("7", "GND", "gnd"),
                ("8", "", "y3"),
                ("14", "VCC", "vcc"),
            ],
        ),
    ];
    for (id, component, pins) in cases {
        let own: Vec<(&str, &str)> = pins.iter().map(|(n, name, _)| (*n, *name)).collect();
        let done = import(&alone(id, "", "10k", &own, &[]), &accepted(), "known");
        let line = lines(&done.schematic)
            .into_iter()
            .find(|(n, _)| n.starts_with('X'));
        let (_, words) = line.unwrap_or_else(|| panic!("{id}: {done:?}"));
        let def = catalog().component(component).unwrap();
        assert_eq!(words[def.pins.len()], *component, "{id}");
        for (number, _, pin) in *pins {
            let k = def.pins.iter().position(|p| p == pin).unwrap();
            assert_eq!(words[k], format!("n{number}"), "{id}: {pin}");
        }
    }
}

/// A module's part has what its chip needs beside it, and says so. What the chip alone chooses
/// with a pin (its bus) must be what the module chose.
#[test]
fn a_chip_becomes_its_module() {
    let pins: &[(&str, &str)] = &[("1", "X1"), ("4", "GND"), ("5", "SDA"), ("8", "VCC")];
    let f = alone("Timer_RTC:DS1307+", "", "DS1307+", pins, &[]);
    let notes = import(&f, &accepted(), "module").notes.join("\n");
    assert!(notes.contains("is the module"), "{notes}");
    assert!(
        notes.contains("1 (`X1`), which stays unconnected"),
        "{notes}"
    );

    // CSB on another net than the supply: the chip is on SPI, which the module does not have.
    let pins: &[(&str, &str)] = &[("1", "GND"), ("2", "CSB"), ("8", "VDD")];
    let f = alone("Sensor:BME280", "", "BME280", pins, &[]);
    assert_eq!(questions(&f, &accepted(), "spi").unknown.len(), 1);
}

/// What a light's symbol says of it is in its parameters.
#[test]
fn a_light_keeps_what_its_leds_share_and_its_colour() {
    let of = |id: &str, about: &str, pins: &[(&str, &str)]| {
        let done = import(&alone(id, about, "x", pins, &[]), &accepted(), "lights");
        let lines = lines(&done.schematic);
        let light = lines.values().find(|w| w.len() > 4);
        light.unwrap_or_else(|| panic!("{id}: {done:?}")).join(" ")
    };
    let anode = &[("1", "RK"), ("2", "A"), ("3", "GK"), ("4", "BK")];
    let line = of("Device:LED_RAGB", "", anode);
    assert!(line.contains("common=anode"), "{line}");
    let bar = &[("1", "A"), ("20", "K"), ("2", "A"), ("19", "K")];
    for id in ["LED:HDSP-4840", "LED:HDSP-4840_2"] {
        let line = of(id, "BAR GRAPH 10 segment, yellow", bar);
        assert!(line.contains("led_bar_10 color=yellow"), "{line}");
    }
}

/// `Sim.Pins` changes the order: a photodiode's or a maker's symbol.
#[test]
fn the_simulator_s_pins_come_before_the_symbol_s() {
    let ab: &[(&str, &str)] = &[("1", "K"), ("2", "A")];
    let two: &[(&str, &str)] = &[("1", "~"), ("2", "~")];
    let three: &[(&str, &str)] = &[("1", "x"), ("2", "y"), ("3", "z")];
    type Case<'a> = (
        &'a [(&'a str, &'a str)],
        &'a str,
        &'a str,
        &'a str,
        [&'a str; 2],
    );
    let cases: &[Case] = &[
        (two, "V", "dc=5", "2=+ 1=-", ["n2", "n1"]),
        (two, "V", "dc=5", "1=2 2=1", ["n2", "n1"]),
        (two, "R", "r=1k", "1=+ 2=-", ["n1", "n2"]),
        (ab, "D", "is=1n", "1=A 2=K", ["n1", "n2"]),
        (ab, "D", "is=1n", "1=2 2=1", ["n2", "n1"]),
        (three, "NPN", "bf=200", "1=B 2=C 3=E", ["n2", "n1"]),
        (three, "NMOS", "vto=2", "1=S 2=G 3=D", ["n3", "n2"]),
    ];
    for (pins, device, params, order, want) in cases {
        let fields = [
            ("Sim.Device", *device),
            ("Sim.Params", *params),
            ("Sim.Pins", *order),
        ];
        let done = import(
            &alone("T:X", "", "", pins, &fields),
            &accepted(),
            "sim-pins",
        );
        let found = lines(&done.schematic);
        let of_resistor = |l: &&(String, Vec<String>)| !l.1.contains(&"0".to_string());
        let found: Vec<_> = found.into_iter().collect();
        let line = found.iter().find(of_resistor).unwrap();
        assert_eq!(line.1[..2], *want, "{device} {order}");
    }
    // A model's card without a device: the pins are still the simulator's.
    let dir = folder("sim-pins-card");
    std::fs::write(dir.join("d.lib"), ".model MINE D\n").unwrap();
    let fields = [
        ("Sim.Library", "d.lib"),
        ("Sim.Name", "MINE"),
        ("Sim.Pins", "1=A 2=K"),
    ];
    let path = alone("T:X", "", "", ab, &fields).write(&dir, "t.kicad_sch");
    let kicad = KicadSchematic::read(path).unwrap();
    let done = kicad.import(&catalog(), &accepted()).unwrap();
    assert_eq!(lines(&done.schematic)["DZ1"][..3], ["n1", "n2", "MINE"]);
    // A model with other pins than the element's is asked.
    let fields = [
        ("Sim.Device", "V"),
        ("Sim.Params", "dc=5"),
        ("Sim.Pins", "1=in 2=out"),
    ];
    let f = alone("T:X", "", "", two, &fields);
    assert_eq!(questions(&f, &accepted(), "sim-pins-2").unknown.len(), 1);
}

#[test]
fn a_pin_simf_s_part_does_not_have_is_asked() {
    let pins = [
        ("1", "NULL"),
        ("2", "-"),
        ("3", "+"),
        ("4", "V-"),
        ("6", ""),
        ("7", "V+"),
    ];
    let f = alone("Amplifier_Operational:LM741", "", "LM741", &pins, &[]);
    let asked = questions(&f, &accepted(), "null");
    let hint = &asked.unknown[0].hint;
    assert!(hint.contains("1 (`NULL`)"), "{hint}");
    // The pins SimF does know need no answer.
    let known = asked.unknown[0]
        .pins
        .iter()
        .find(|p| p.number == "6")
        .unwrap();
    assert_eq!(known.known, Some(("ua741".into(), "out".into())));
    let mut choices = accepted();
    choices
        .parts
        .insert("Z1".into(), component("ua741", &[("1", None)]));
    let lines = lines(&import(&f, &choices, "null-2").schematic);
    assert_eq!(lines["XZ1"][..5], ["n3", "n2", "n7", "n4", "n6"]);
    // Without the unit of its supply pins, that is said.
    let pins = [("2", "-"), ("3", "+"), ("6", "")];
    let f = alone("Amplifier_Operational:LM741", "", "LM741", &pins, &[]);
    let notes = import(&f, &accepted(), "null-3").notes;
    assert!(
        notes.iter().any(|n| n.contains("`vcc`, `vee`")),
        "{notes:?}"
    );
    // An LM358 in a maker's own symbol.
    let pins = [("1", "OUTA"), ("2", "-"), ("3", "+")];
    let f = alone("Mine:LM358", "", "LM358", &pins, &[]);
    assert_eq!(questions(&f, &accepted(), "null-4").unknown.len(), 1);
}

#[test]
fn a_label_with_gnd_in_it_is_a_signal() {
    let mut f = File::new();
    for (k, name) in ["GND_SENSE", "AGND"].into_iter().enumerate() {
        let x = 20 * k as i32;
        f.part("Device:R", &format!("R{}", k + 1), "1k", x, 0);
        f.label("label", name, x, -3).power("GND", x, 3);
    }
    f.part("Device:R", "R3", "1k", 60, 0)
        .label("label", "GND_SENSE", 60, -3);
    f.power("+5V", 60, 3);
    let done = import(&f, &accepted(), "sense");
    let mut sources = done.sources.clone();
    sources.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        sources,
        [("+5V".to_string(), 5.0), ("AGND".to_string(), 0.0)]
    );
    let lines = lines(&done.schematic);
    assert_eq!(lines["R1"][..2], ["GND_SENSE", "0"]);
    assert_eq!(lines["R3"][0], "GND_SENSE");
}

/// A power symbol that is its sheet's only: two sheets, two nets, one question.
#[test]
fn a_sheet_s_own_supply_is_asked_once_and_fed_on_each() {
    let dir = folder("own-supply");
    let mut inner = File::inner("inner", &["/root/one", "/root/two"]);
    inner
        .part("Device:R", "R1,R2", "1k", 10, 10)
        .power("GND", 10, 13);
    inner.part("T:MINE", "#PWR8,#PWR9", "VMOT", 10, 7);
    inner.write(&dir, "inner.kicad_sch");
    let mut f = File::new();
    f.sheet("one", "inner.kicad_sch", &[])
        .sheet("two", "inner.kicad_sch", &[]);
    let kicad = KicadSchematic::read(f.write(&dir, "t.kicad_sch")).unwrap();
    let asked = kicad.questions(&catalog(), &accepted());
    assert_eq!(asked.supplies.len(), 1);
    assert!(!asked.settled());
    let mut choices = accepted();
    choices.supplies.insert("VMOT".into(), Some(12.0));
    let done = kicad.import(&catalog(), &choices).unwrap();
    assert_eq!(
        done.sources,
        [("VMOT".to_string(), 12.0), ("VMOT".to_string(), 12.0)]
    );
    let lines = lines(&done.schematic);
    assert_ne!(lines["R1"][0], lines["R2"][0]);
}

#[test]
fn a_source_without_a_number_is_kept_for_the_user() {
    let f = two_in_series(
        "1k",
        ("Device:R", "R2", "1k"),
        &[("Sim.Device", "V"), ("Value", "")],
    );
    // (The helper's value is `1`: this one has a word.)
    let text = f.text().replace("\"Value\" \"1\"", "\"Value\" \"Vin\"");
    let path = folder("no-number").join("t.kicad_sch");
    std::fs::write(&path, text).unwrap();
    let done = KicadSchematic::read(&path)
        .unwrap()
        .import(&catalog(), &accepted())
        .unwrap();
    assert!(
        done.notes
            .iter()
            .any(|n| n.starts_with("V1") && n.contains("Vin")),
        "{:?}",
        done.notes
    );
    assert_eq!(lines(&done.schematic)["V1"][2], "?");
}

#[test]
fn a_piecewise_source_has_its_points() {
    let fields = [
        ("Sim.Device", "V"),
        ("Sim.Type", "PWL"),
        ("Sim.Params", "pwl='0 0 1m 5 1M 5'"),
    ];
    let f = two_in_series("1k", ("Device:R", "R2", "1k"), &fields);
    let words = lines(&import(&f, &accepted(), "pwl").schematic)["V1"][2..].join(" ");
    // (KiCad's `M` is mega.)
    assert_eq!(words, "PWL(0 0 1m 5 1Meg 5)");
}

#[test]
fn parts_with_one_reference_stay_apart() {
    let mut f = File::new();
    for (k, r) in ["R1", "R1", "R?", "R?"].into_iter().enumerate() {
        let x = 20 * k as i32;
        f.part("Device:R", r, "1k", x, 0);
        f.label("label", &format!("n{k}"), x, -3).power("GND", x, 3);
    }
    f.part("T:CHIP", "U?", "a", 100, 0)
        .part("T:CHIP", "U?", "b", 140, 0);
    let asked = questions(&f, &accepted(), "twice");
    let names: Vec<&str> = asked
        .unknown
        .iter()
        .map(|u| u.references[0].as_str())
        .collect();
    assert_eq!(names, ["U?1", "U?2"]);
    let mut choices = accepted();
    for name in names {
        choices.parts.insert(name.into(), Choice::LeaveOut);
    }
    let done = import(&f, &choices, "twice-2");
    let lines = lines(&done.schematic);
    let mut nodes: Vec<&str> = lines.values().map(|w| w[0].as_str()).collect();
    nodes.sort_unstable();
    assert_eq!(nodes, ["n0", "n1", "n2", "n3"]);
    assert!(
        done.notes
            .iter()
            .any(|n| n.contains("two parts are called R1")),
        "{:?}",
        done.notes
    );
}

/// A pin that only the second of two parts uses is asked too.
#[test]
fn a_question_has_the_pins_any_of_its_parts_uses() {
    let mut f = File::new();
    f.part("T:CHIP", "U1", "c", 0, 0)
        .part("T:CHIP", "U2", "c", 40, 0);
    f.label("label", "a", 36, 0)
        .part("Device:R", "R1", "1k", 80, 0);
    f.label("label", "a", 80, -3).power("GND", 80, 3);
    let asked = questions(&f, &accepted(), "any");
    let connected: Vec<bool> = asked.unknown[0].pins.iter().map(|p| p.connected).collect();
    assert_eq!(connected, [true, false, false]);
}

#[test]
fn what_is_inside_a_sheet_that_is_not_fitted_is_left_out() {
    let dir = folder("sheet-dnp");
    let mut inner = File::inner("inner", &["/root/one/two"]);
    inner.part("Device:R", "R1", "1k", 0, 0).power("GND", 0, 3);
    inner.write(&dir, "inner.kicad_sch");
    let mut middle = File::inner("middle", &["/root/one"]);
    middle.sheet("two", "inner.kicad_sch", &[]);
    middle.write(&dir, "middle.kicad_sch");
    let mut f = File::new();
    f.add("(sheet (at 0 0) (size 9 9) (dnp yes) (uuid \"one\") (property \"Sheetname\" \"one\") (property \"Sheetfile\" \"middle.kicad_sch\"))");
    let path = f.write(&dir, "t.kicad_sch");
    let done = KicadSchematic::read(path)
        .unwrap()
        .import(&catalog(), &accepted())
        .unwrap();
    assert!(done.schematic.parts.is_empty());
    assert!(
        done.left_out[0].contains("not fitted"),
        "{:?}",
        done.left_out
    );
}

#[test]
fn commands_come_from_the_texts_and_models_from_their_file() {
    let dir = folder("texts");
    std::fs::write(
        dir.join("m.lib"),
        "* .model OTHER NPN\n.model MINE NPN(BF=300 ; gain\n* a comment\n+ IS=1e-15)\n.subckt S a b\n.ends\n",
    )
    .unwrap();
    let mut f = File::new();
    f.symbol("T:Q", "", &[("1", "C"), ("2", "B"), ("3", "E")]);
    let of = |name: &str| {
        format!("(property \"Sim.Library\" \"m.lib\") (property \"Sim.Name\" \"{name}\")")
    };
    f.unit("T:Q", "Q1", "x", 1, ((0, 0), UP), &of("MINE"));
    f.label("label", "c", 0, 0)
        .label("label", "b", 0, 4)
        .power("GND", 0, 8);
    f.add("(text \".model D1N D(IS=1n\n+ N=2)\\nK1 L1 L2 0.9\\nKeep L1 L2 apart\" (at 0 0 0))");
    f.add("(text \".param old=1\" (exclude_from_sim yes) (at 0 0 0))");
    f.add("(text_box \".tran 1u 1m\" (at 0 0 0) (size 9 9))");
    let kicad = KicadSchematic::read(f.write(&dir, "t.kicad_sch")).unwrap();
    let done = kicad.import(&catalog(), &accepted()).unwrap();
    assert_eq!(
        done.schematic.directives,
        [
            ".model MINE NPN(BF=300 IS=1e-15)",
            ".model D1N D(IS=1n N=2)",
            "K1 L1 L2 0.9"
        ]
    );
    assert_eq!(done.schematic.command, ".tran 1u 1m");
    assert_eq!(lines(&done.schematic)["Q1"][..4], ["c", "b", "0", "MINE"]);
    // A subcircuit is not a part yet, and a name that is not there is said.
    for (name, word) in [("S", "subcircuit"), ("OTHER", "not found")] {
        let mut f = File::new();
        f.symbol("T:Q", "", &[("1", "C"), ("2", "B"), ("3", "E")]);
        f.unit("T:Q", "Q1", "x", 1, ((0, 0), UP), &of(name));
        let kicad = KicadSchematic::read(f.write(&dir, "t.kicad_sch")).unwrap();
        let hint = &kicad.questions(&catalog(), &accepted()).unknown[0].hint;
        assert!(hint.contains(word), "{hint}");
    }
}

/// The voltage of a net that a source or a board already gives gets no second source.
#[test]
fn a_supply_that_a_part_feeds_gets_no_source() {
    let fields = [("Sim.Device", "V"), ("Sim.Params", "dc=5")];
    let mut f = two_in_series("1k", ("Device:R", "R2", "1k"), &fields);
    f.power("+5V", 0, 4);
    let done = import(&f, &accepted(), "fed");
    assert!(done.sources.is_empty(), "{:?}", done.sources);
    let q = read(&f, "fed-2").questions(&catalog(), &accepted());
    assert_eq!(q.supplies[0].fed_by.as_deref(), Some("V1"));
}

#[test]
fn a_display_has_the_colour_of_its_words() {
    let pins: Vec<(&str, &str)> = "A B C D E F G DP CC"
        .split(' ')
        .zip("a b c d e f g dp cc".split(' '))
        .collect();
    for (about, want) in [
        ("7 segment display, green, common cathode", "green"),
        ("infrared", "red"),
    ] {
        let done = import(
            &alone("Display_Character:X", about, "X", &pins, &[]),
            &accepted(),
            "colour",
        );
        let part = done
            .schematic
            .parts
            .iter()
            .find(|p| p.name == "Z1")
            .unwrap();
        let colour = part.parameters.iter().find(|(n, _)| *n == "color").unwrap();
        assert_eq!(colour.1, want);
        assert_eq!(
            done.notes.iter().any(|n| n.contains("colour")),
            about == "infrared"
        );
    }
}

/// A file made to be slow is refused, and a crowded one still ends.
#[test]
fn a_huge_schematic_is_refused_and_a_crowded_one_ends() {
    let mut f = File::new();
    for k in 0..50_001 {
        f.add(&format!("(label \"a\" (at 0 {k} 0))"));
    }
    let path = f.write(&folder("huge"), "t.kicad_sch");
    let error = KicadSchematic::read(path).unwrap_err();
    assert!(error.message.contains("more than 50000"), "{error}");

    // One symbol of many pins, placed often.
    let pins: Vec<String> = (0..2000).map(|k| k.to_string()).collect();
    let pins: Vec<(&str, &str)> = pins.iter().map(|k| (k.as_str(), "")).collect();
    let mut f = File::new();
    f.symbol("T:BIG", "", &pins);
    for _ in 0..101 {
        f.part("T:BIG", "U?", "", 0, 0);
    }
    let path = f.write(&folder("huge-pins"), "t.kicad_sch");
    let error = KicadSchematic::read(path).unwrap_err();
    assert!(error.message.contains("more than 200000 pins"), "{error}");

    // Many parts at one place, whose pins never line up with SimF's.
    let mut f = File::new();
    f.symbol("Device:Thermistor_NTC", "", &[("1", ""), ("2", "")]);
    for k in 0..400 {
        f.part("Device:Thermistor_NTC", &format!("TH{k}"), "10k", 0, 0);
    }
    f.power("GND", 0, 0);
    let done = import(&f, &accepted(), "crowded");
    assert_eq!(done.schematic.parts.len(), 400);
}

/// A source without KiCad's fields, as older drawings have it.
#[test]
fn a_source_may_have_its_function_as_its_value() {
    let two = [("1", "~"), ("2", "~")];
    let mut f = File::new();
    f.symbol("project:VSOURCE", "", &two);
    for (k, value) in ["SINE(0 1.5 1k)", "12V", "AC 230V"].into_iter().enumerate() {
        let x = 40 * k as i32;
        f.part("project:VSOURCE", &format!("V{}", k + 1), value, x, 0);
        f.label("label", &format!("n{k}"), x, 0).power("GND", x, 4);
        f.part("Device:R", &format!("R{k}"), "1k", x + 20, 0);
        f.label("label", &format!("n{k}"), x + 20, -3)
            .power("GND", x + 20, 3);
    }
    let asked = questions(&f, &accepted(), "function");
    assert_eq!(asked.unknown.len(), 1);
    assert_eq!(asked.unknown[0].references, ["V3"]);
    let mut choices = accepted();
    choices.parts.insert("V3".into(), Choice::LeaveOut);
    let mut schematic = import(&f, &choices, "function-2").schematic;
    let lines = lines(&schematic);
    assert_eq!(lines["V1"].join(" "), "n0 0 SIN(0 1.5 1k)");
    // A quarter of a period: the sine's top.
    schematic.command = ".tran 1u 0.25m".into();
    let result = run(&schematic);
    let data = result.runs[0].datasets[0].signal("V(n0)").unwrap();
    assert!((data.values.last().unwrap() - 1.5).abs() < 1e-3);
    assert_eq!(lines["V2"].join(" "), "n1 0 12");
}

/// The TLC555 also comes with 14 pins: none of its numbers is the 8-pin chip's, also once the
/// user says that it is a 555.
#[test]
fn another_package_is_matched_by_names_only() {
    let pins = [
        ("1", "GND"),
        ("3", "TRIG"),
        ("5", "OUT"),
        ("7", "~{RST}"),
        ("14", "VDD"),
    ];
    let f = alone("Timer:TLC555xPW", "", "TLC555", &pins, &[]);
    let mut choices = accepted();
    choices
        .parts
        .insert("Z1".into(), component("timer555", &[]));
    let asked = questions(&f, &choices, "package");
    let unknown = &asked.unknown[0];
    assert!(
        unknown.pins.iter().all(|p| p.known.is_none()),
        "{unknown:?}"
    );
    assert!(
        unknown.hint.contains("7 (`~{RST}`), 14 (`VDD`)"),
        "{}",
        unknown.hint
    );
    let rest = [("7", Some("reset")), ("14", Some("vcc"))];
    choices
        .parts
        .insert("Z1".into(), component("timer555", &rest));
    let lines = lines(&import(&f, &choices, "package-2").schematic);
    // Its pins: gnd, trig, out, reset, ctrl, thr, dis, vcc.
    let nodes = &lines["XZ1"];
    assert_eq!(
        [&nodes[0], &nodes[1], &nodes[2], &nodes[3], &nodes[7]],
        ["n1", "n3", "n5", "n7", "n14"]
    );
}

/// A 0 V source that measures a current makes no voltage: its supplies need one.
#[test]
fn a_source_between_two_supplies_feeds_only_one() {
    let mut f = File::new();
    f.source("V1", 0, 0, &[("Sim.Device", "V"), ("Sim.Params", "dc=0")]);
    f.power("+5V", 0, -3).power("VCC_M", 0, 3);
    f.part("Device:R", "R1", "1k", 40, 0);
    f.power("VCC_M", 40, -3).power("GND", 40, 3);
    let done = import(&f, &accepted(), "sense-source");
    assert_eq!(done.sources, [("+5V".to_string(), 5.0)]);
    let mut schematic = done.schematic;
    schematic.command = ".op".into();
    let v = run(&schematic).runs[0].datasets[0]
        .signal("V(VCC_M)")
        .unwrap()
        .values[0];
    assert!((v - 5.0).abs() < 1e-9, "{v}");
}

#[test]
fn a_capacitor_of_whole_farads_is_said() {
    let mut f = File::new();
    for (k, value) in ["104", "100n", "1F"].into_iter().enumerate() {
        f.part("Device:C", &format!("C{}", k + 1), value, 20 * k as i32, 0);
    }
    let notes = import(&f, &accepted(), "farads").notes.join("\n");
    assert!(
        notes.contains("C1: its value `104` is 104 farads"),
        "{notes}"
    );
    assert!(!notes.contains("C2") && !notes.contains("C3"), "{notes}");
}
