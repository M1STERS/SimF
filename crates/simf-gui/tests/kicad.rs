//! File → Import KiCad schematic…: the dialog asks what the file does not say, and the circuit
//! opens as a new one.

#[path = "../../simf-kicad/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{File, folder};
use eframe::egui::accesskit::Role;
use eframe::egui::{self, Key, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use simf_gui::SimfApp;
use simf_schematic::{Document, PartKind, Point};

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

fn window(document: Document) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1200.0, 900.0))
        .build_ui_state(
            |ui, app: &mut SimfApp| app.show(ui),
            SimfApp::new(document, Vec::new()),
        );
    h.run();
    h
}

fn press(h: &mut Harness<'_, SimfApp>, name: &str) {
    h.get_by_label(name).click();
    h.run();
}

/// The names of the parts of the open circuit.
fn parts(h: &Harness<'_, SimfApp>) -> Vec<String> {
    let schematic = h.state().document().schematic();
    let mut names: Vec<String> = schematic.parts.iter().map(|p| p.name.clone()).collect();
    names.sort();
    names
}

/// A chip that SimF does not know, on the supply `+5V`, with a resistor at its output.
fn board(test: &str) -> PathBuf {
    let mut f = File::new();
    f.part("T:CHIP", "U1", "FOO123", 20, 0);
    f.power("+5V", 16, 0).power("GND", 20, 4);
    f.label("label", "out", 24, 0);
    f.part("Device:R", "R2", "10k", 40, 0);
    f.label("label", "out", 40, -3).power("GND", 40, 3);
    f.write(&folder(test), "b.kicad_sch")
}

#[test]
fn a_part_is_chosen_with_its_pins_and_the_circuit_opens() {
    let mut h = window(Document::default());
    h.state_mut().import_kicad(&board("gui"));
    h.run();
    assert!(h.state().import_dialog_open());
    assert!(h.get_by_label("Import").accesskit_node().is_disabled());
    h.get_by_role_and_label(Role::ComboBox, "U1  FOO123")
        .click();
    h.run();
    h.event(egui::Event::Text("lm35".into()));
    h.run();
    // The first is in the parts list behind the dialog.
    h.get_all_by_label("LM35").last().unwrap().click();
    h.run();
    // `gnd` and `OUT` have the names of its pins; `FOO` does not.
    assert!(h.get_by_label("Import").accesskit_node().is_disabled());
    let value =
        |h: &Harness<'_, SimfApp>, pin: &str| h.get_by_role_and_label(Role::ComboBox, pin).value();
    assert_eq!(value(&h, "Pin 2 (gnd)").as_deref(), Some("gnd"));
    assert_eq!(value(&h, "Pin 3 (OUT)").as_deref(), Some("out"));
    h.get_by_role_and_label(Role::ComboBox, "Pin 1 (FOO)")
        .click();
    h.run();
    press(&mut h, "vs");
    // Now something is on the supply, which starts with the voltage of its name.
    let field = h.get_by_role_and_label(Role::TextInput, "+5V");
    assert_eq!(field.value().as_deref(), Some("5"));
    press(&mut h, "Import");
    assert!(!h.state().import_dialog_open());
    let schematic = h.state().document().schematic();
    let u1 = schematic.parts.iter().find(|p| p.name.ends_with("U1"));
    assert_eq!(u1.unwrap().kind, PartKind::Component("lm35".into()));
    // R2, U1, and the supply's source.
    assert_eq!(schematic.parts.len(), 3, "{:?}", parts(&h));
}

#[test]
fn leaving_out_the_rest_settles_it_and_the_report_says_what_went() {
    let mut h = window(Document::default());
    let path = board("gui-rest");
    h.input_mut()
        .dropped_files
        .push(Arc::new(Dropped(path.clone())));
    h.run();
    press(&mut h, "Leave out the rest");
    press(&mut h, "Import");
    assert_eq!(parts(&h).iter().filter(|n| *n == "R2").count(), 1);
    let schematic = h.state().document().schematic();
    assert!(!schematic.parts.iter().any(|p| p.name == "U1"));
    // Nothing was written, and closing would ask.
    assert!(h.state().document().is_dirty());
    assert!(h.state().document().path().is_none());
    assert!(!path.with_extension("simf").exists());

    assert!(h.query_by_label_contains("U1 (FOO123)").is_some());
    press(&mut h, "Close");
    assert!(!h.state().import_dialog_open());
}

#[test]
fn escape_leaves_the_circuit_as_it_was() {
    let mut document = Document::default();
    document.change("wire", |s| {
        s.add_wire(Point::new(0, 0), Point::new(4, 0));
    });
    let mut h = window(document);
    let path = board("gui-escape");
    h.input_mut().dropped_files.push(Arc::new(Dropped(path)));
    h.run();
    // The unsaved circuit comes first.
    press(&mut h, "Don't save");
    assert!(h.state().import_dialog_open());
    h.key_press(Key::Escape);
    h.run();
    assert!(!h.state().import_dialog_open());
    assert_eq!(h.state().document().schematic().wires.len(), 1);
}

#[test]
fn a_file_that_cannot_be_read_says_why() {
    let mut h = window(Document::default());
    let mut old = File::new();
    old.version = 20_211_123;
    let path = old.write(&folder("gui-old"), "old.kicad_sch");
    h.state_mut().open(&path);
    h.run();
    assert!(!h.state().import_dialog_open());
    assert!(h.query_by_label_contains("older than 8").is_some());
}

#[test]
fn a_circuit_that_needs_no_answer_opens_at_once() {
    let mut f = File::new();
    f.part("Device:R", "R1", "4k7", 0, 0).power("GND", 0, 3);
    f.label("label", "a", 0, -3);
    let path = f.write(&folder("gui-plain"), "p.kicad_sch");
    let mut h = window(Document::default());
    h.state_mut().open(&path);
    h.run();
    assert!(!h.state().import_dialog_open());
    assert_eq!(parts(&h), ["R1"]);
    let part = &h.state().document().schematic().parts[0];
    assert!(matches!(part.kind, PartKind::Element(_)));
    assert_eq!(part.value, "4.7k");
}

/// What the user answered so far is not lost to a file dropped by mistake.
#[test]
fn another_file_waits_until_the_import_is_done() {
    let mut h = window(Document::default());
    h.state_mut().import_kicad(&board("gui-first"));
    h.run();
    let mut f = File::new();
    f.part("Device:R", "R9", "1k", 0, 0).power("GND", 0, 3);
    let other = f.write(&folder("gui-second"), "other.kicad_sch");
    h.input_mut()
        .dropped_files
        .push(Arc::new(Dropped(other.clone())));
    h.run();
    assert!(h.state().import_dialog_open());
    assert!(
        h.query_by_label_contains("other.kicad_sch was not opened")
            .is_some()
    );
    press(&mut h, "Leave out the rest");
    press(&mut h, "Import");
    assert!(parts(&h).contains(&"R2".to_string()));
    // Only the report is open now: it makes room.
    assert!(h.state().import_dialog_open());
    h.input_mut().dropped_files.push(Arc::new(Dropped(other)));
    h.run();
    press(&mut h, "Don't save");
    assert_eq!(parts(&h), ["R9"]);
}

/// SimF knows most pins of an amplifier whose offset pin it does not have.
#[test]
fn the_pins_simf_knows_are_filled_in() {
    let mut f = File::new();
    let pins = [("1", "NULL"), ("3", "+"), ("6", "")];
    f.symbol("Amplifier_Operational:LM741", "", &pins);
    f.part("Amplifier_Operational:LM741", "U1", "LM741", 0, 0);
    for (k, net) in ["a", "b", "c"].into_iter().enumerate() {
        let k = k as i32;
        f.label("label", net, 0, 4 * k);
        f.part("Device:R", &format!("R{k}"), "1k", 40 + 20 * k, 0);
        f.label("label", net, 40 + 20 * k, -3)
            .power("GND", 40 + 20 * k, 3);
    }
    let path = f.write(&folder("gui-known"), "k.kicad_sch");
    let mut h = window(Document::default());
    h.state_mut().import_kicad(&path);
    h.run();
    h.get_by_role_and_label(Role::ComboBox, "U1  LM741").click();
    h.run();
    h.event(egui::Event::Text("ua741".into()));
    h.run();
    let title = "UA741 op amp";
    h.get_all_by_label_contains(title).last().unwrap().click();
    h.run();
    let value =
        |h: &Harness<'_, SimfApp>, pin: &str| h.get_by_role_and_label(Role::ComboBox, pin).value();
    assert_eq!(value(&h, "Pin 3 (+)").as_deref(), Some("inp"));
    assert_eq!(value(&h, "Pin 6").as_deref(), Some("out"));
    assert_eq!(value(&h, "Pin 1 (NULL)").as_deref(), Some("Choose…"));
}
