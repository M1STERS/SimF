//! What is connected to what in a KiCad schematic. The nets expected here follow the rules at
//! the top of `src/nets.rs`: sheets like these were given to KiCad 10's own netlist exporter,
//! and it connected them so. And files that are damaged, hostile or not read.

mod common;

use common::{File, folder};
use simf_kicad::read_nets;

/// The nets with more than one pin, as `A.1 B.2`.
fn joined(file: &File, test: &str) -> Vec<String> {
    let path = file.write(&folder(test), "t.kicad_sch");
    nets_of(&path)
}

fn nets_of(path: &std::path::Path) -> Vec<String> {
    let mut nets: Vec<String> = read_nets(path)
        .unwrap()
        .iter()
        .filter(|n| n.pins.len() > 1)
        .map(|n| {
            let pins: Vec<String> = n.pins.iter().map(|(r, p)| format!("{r}.{p}")).collect();
            pins.join(" ")
        })
        .collect();
    nets.sort();
    nets
}

fn refusal(text: &[u8], test: &str) -> String {
    let path = folder(test).join("t.kicad_sch");
    std::fs::write(&path, text).unwrap();
    read_nets(&path).unwrap_err().to_string()
}

#[test]
fn wires_join_at_their_ends_at_junctions_and_at_labels() {
    let mut f = File::new();
    // Ends that meet, and a pin on a pin.
    f.wire(0, 0, 4, 0)
        .wire(4, 0, 4, 4)
        .p("A1", 0, 0)
        .p("A2", 4, 4);
    f.p("B1", 10, 0).p("B2", 10, 0);
    // The end of a wire on the middle of another: nothing.
    f.wire(20, 0, 28, 0)
        .wire(24, 0, 24, 4)
        .p("C1", 20, 0)
        .p("C2", 24, 4);
    // A crossing, without and with a junction.
    f.wire(30, 2, 38, 2)
        .wire(34, 0, 34, 4)
        .p("D1", 30, 2)
        .p("D2", 34, 4);
    f.wire(40, 2, 48, 2).wire(44, 0, 44, 4).junction(44, 2);
    f.p("E1", 40, 2).p("E2", 44, 4);
    // A label where two wires cross joins both.
    f.wire(50, 2, 58, 2)
        .wire(54, 0, 54, 4)
        .label("label", "X", 54, 2);
    f.p("F1", 50, 2).p("F2", 54, 4);
    // A pin on the middle of a wire: nothing, but with a junction it is joined.
    f.wire(0, 10, 8, 10).p("G1", 0, 10).p("G2", 4, 10);
    f.wire(10, 10, 18, 10)
        .p("H1", 10, 10)
        .p("H2", 14, 10)
        .junction(14, 10);
    assert_eq!(
        joined(&f, "wires"),
        [
            "A1.1 A2.1",
            "B1.1 B2.1",
            "E1.1 E2.1",
            "F1.1 F2.1",
            "H1.1 H2.1"
        ]
    );
}

#[test]
fn names_join_and_keep_their_case() {
    let mut f = File::new();
    let l = "label";
    f.wire(0, 0, 8, 0).label(l, "mid", 4, 0).p("A1", 0, 0);
    f.p("A2", 12, 0).label(l, "mid", 12, 0);
    f.p("A3", 16, 0).label(l, "MID", 16, 0);
    // A local and a global label of one name are one net on their sheet.
    f.p("B1", 0, 4).label(l, "G", 0, 4);
    f.p("B2", 4, 4).label("global_label", "G", 4, 4);
    // A label with the name of a supply.
    f.p("C1", 0, 8).label(l, "VCC", 0, 8);
    f.p("C2", 4, 8).power("VCC", 4, 8);
    // Two names on a wire join what either names, however far.
    f.wire(0, 12, 8, 12)
        .label(l, "P", 2, 12)
        .label(l, "Q", 4, 12);
    f.p("D1", 0, 12).p("D2", 12, 12).label(l, "P", 12, 12);
    f.p("D3", 16, 12).label(l, "Q", 16, 12);
    assert_eq!(
        joined(&f, "names"),
        ["A1.1 A2.1", "B1.1 B2.1", "C1.1 C2.1", "D1.1 D2.1 D3.1"]
    );
}

#[test]
fn a_hidden_supply_pin_is_on_the_net_of_its_name() {
    let mut f = File::new();
    f.part("T:HID", "U1", "a", 20, 20)
        .part("T:HID", "U2", "b", 40, 20);
    f.p("A1", 0, 0).power("VCC", 0, 0);
    // `VSS` is shown: its name joins nothing.
    f.p("A2", 4, 0).power("VSS", 4, 0);
    assert_eq!(joined(&f, "hidden"), ["A1.1 U1.2 U2.2"]);
}

#[test]
fn symbols_turn_and_mirror_as_kicad_draws_them() {
    // Where the pin drawn at the right (2 steps) and the one drawn at the top (4 steps) go,
    // y downward: KiCad turns counter-clockwise first and mirrors after.
    let expected = [
        ((0, ""), (2, 0), (0, -4)),
        ((90, ""), (0, -2), (-4, 0)),
        ((180, ""), (-2, 0), (0, 4)),
        ((270, ""), (0, 2), (4, 0)),
        ((0, "x"), (2, 0), (0, 4)),
        ((90, "x"), (0, 2), (-4, 0)),
        ((180, "x"), (-2, 0), (0, -4)),
        ((270, "x"), (0, -2), (4, 0)),
        ((0, "y"), (-2, 0), (0, -4)),
        ((90, "y"), (0, -2), (4, 0)),
        ((180, "y"), (2, 0), (0, 4)),
        ((270, "y"), (0, 2), (-4, 0)),
    ];
    let mut f = File::new();
    let mut nets = Vec::new();
    for (k, (turn, right, top)) in expected.into_iter().enumerate() {
        let x = 20 * k as i32;
        f.unit("T:TRI", &format!("U{k}"), "t", 1, ((x, 20), turn), "");
        f.p(&format!("R{k}"), x + right.0, 20 + right.1);
        f.p(&format!("T{k}"), x + top.0, 20 + top.1);
        nets.push(format!("R{k}.1 U{k}.1"));
        nets.push(format!("T{k}.1 U{k}.2"));
    }
    nets.sort();
    assert_eq!(joined(&f, "turns"), nets);
}

#[test]
fn a_sheet_used_twice_has_its_own_nets_in_each_place() {
    let dir = folder("twice");
    let mut inner = File::inner("inner", &["/root/one", "/root/two"]);
    inner
        .p("A1,B1", 0, 0)
        .label("hierarchical_label", "IN", 0, 0);
    // A local label joins the hierarchical one of its name; another stays in its place.
    inner.p("A2,B2", 4, 0).label("label", "IN", 4, 0);
    inner.p("A3,B3", 0, 4).label("label", "own", 0, 4);
    inner.p("A4,B4", 4, 4).label("label", "own", 4, 4);
    // A global label and a supply reach every sheet.
    inner.p("A5,B5", 0, 8).label("global_label", "ALL", 0, 8);
    inner.p("A6,B6", 0, 12).power("+5V", 0, 12);
    inner.write(&dir, "inner.kicad_sch");
    let mut f = File::new();
    f.sheet("one", "inner.kicad_sch", &[("IN", 10, 0)]);
    f.sheet("two", "inner.kicad_sch", &[("IN", 20, 0)]);
    f.p("R1", 10, 0).p("R2", 20, 0);
    f.p("R3", 0, 0).label("label", "own", 0, 0);
    f.p("R4", 4, 0).label("global_label", "ALL", 4, 0);
    f.p("R5", 8, 0).power("+5V", 8, 0);
    let path = f.write(&dir, "t.kicad_sch");
    assert_eq!(
        nets_of(&path),
        [
            "A1.1 A2.1 R1.1",
            "A3.1 A4.1",
            "A5.1 B5.1 R4.1",
            "A6.1 B6.1 R5.1",
            "B1.1 B2.1 R2.1",
            "B3.1 B4.1",
        ]
    );
}

#[test]
fn what_is_not_read_is_refused_and_says_why() {
    let mut old = File::new();
    old.version = 20_230_121;
    let said = refusal(old.text().as_bytes(), "old");
    assert!(said.contains("older than 8"), "{said}");

    let mut bus = File::new();
    bus.add("(bus (pts (xy 0 0) (xy 2.54 0)))");
    let said = refusal(bus.text().as_bytes(), "bus");
    assert!(said.contains("bus"), "{said}");

    let mut itself = File::new();
    itself.sheet("a", "t.kicad_sch", &[]);
    let said = refusal(itself.text().as_bytes(), "itself");
    assert!(said.contains("inside itself"), "{said}");

    let mut missing = File::new();
    missing.sheet("a", "nowhere.kicad_sch", &[]);
    let said = refusal(missing.text().as_bytes(), "missing");
    assert!(said.contains("nowhere.kicad_sch"), "{said}");

    // To read it, Windows would log in at that computer.
    for file in [
        "//server/share/a.kicad_sch",
        "\\\\\\\\server\\\\share\\\\a.kicad_sch",
    ] {
        let mut network = File::new();
        network.sheet("a", file, &[]);
        let said = refusal(network.text().as_bytes(), "network");
        assert!(said.contains("names no file on this computer"), "{said}");
    }

    let said = refusal(b"(kicad_pcb (version 20240108))", "board");
    assert!(said.contains("not a KiCad schematic"), "{said}");
    let said = refusal(b"\xFF\xFE\x00(", "binary");
    assert!(said.contains("not a text file"), "{said}");
}

/// Wherever a file was cut, the answer is an error with its name, never a panic, and never
/// half a drawing.
#[test]
fn a_file_cut_anywhere_is_an_error() {
    let mut f = File::new();
    f.wire(0, 0, 4, 0).p("A1", 0, 0).label("label", "x", 4, 0);
    let text = f.text();
    let text = text.trim_end();
    let path = folder("cut").join("t.kicad_sch");
    // The symbols are the same thing over and over: every seventh place there.
    let body = text.find("(wire").unwrap();
    for end in (0..text.len()).filter(|&k| k >= body || k % 7 == 0) {
        std::fs::write(&path, &text[..end]).unwrap();
        let error = read_nets(&path).unwrap_err().to_string();
        assert!(error.contains("t.kicad_sch"), "{end}: {error}");
    }
}

#[test]
fn hostile_files_are_errors() {
    let deep = "(".repeat(200_000);
    assert!(refusal(deep.as_bytes(), "deep").contains("t.kicad_sch"));
    for number in ["1e300", "nan", "inf", "-1e9", "abc", ""] {
        let text =
            format!("(kicad_sch (version 20231120) (uuid \"r\") (junction (at {number} 0)))");
        let said = refusal(text.as_bytes(), "number");
        assert!(said.contains("line 1"), "{number}: {said}");
    }
}
