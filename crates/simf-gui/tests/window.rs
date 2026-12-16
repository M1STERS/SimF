//! The window, driven headless with `egui_kittest` (no GPU): it opens a schematic,
//! lists the parts, and shows the netlist.

use std::path::{Path, PathBuf};

use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_schematic::{Document, Point};

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics")
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app)
}

#[test]
fn the_window_shows_the_parts_and_the_netlist() {
    let document = Document::open(examples().join("divider_pot.simf")).unwrap();
    let mut h = harness(SimfApp::new(document, Vec::new()));
    h.run();
    h.get_by_label("potentiometer");
    h.get_by_label("atmega328p");
    h.get_by_label_contains("R  Resistor");
    h.get_by_label_contains("X1 n2 out 0 potentiometer position=0.25 r=10k");
    assert!(!h.state().document().is_dirty());
}

#[test]
fn mistakes_replace_the_netlist() {
    let mut document = Document::open(examples().join("rc_filter.simf")).unwrap();
    // A second label, above `out` on the same wire: two names for one net.
    document.change("label", |s| {
        s.add_label("vout", Point::new(10, -3));
    });
    let mut h = harness(SimfApp::new(document, Vec::new()));
    h.run();
    h.get_by_label_contains("error: labels `vout` and `out` are on the same net");
    // The netlist is gone (the toolbar still shows the command).
    assert!(h.query_by_label_contains("PULSE(0 1 0").is_none());
    assert!(h.state().document().is_dirty());
    assert!(h.state_mut().netlist_text().is_err());
}

#[test]
fn unsaved_changes_are_asked_about() {
    use eframe::egui::{Key, Modifiers};
    let mut document = Document::open(examples().join("rc_filter.simf")).unwrap();
    document.change("wire", |s| {
        s.add_wire(Point::new(30, 0), Point::new(31, 0));
    });
    let wires = document.schematic().wires.len();
    let mut h = harness(SimfApp::new(document, Vec::new()));
    h.run();

    // Ctrl+N asks; while it asks, Ctrl+Z does nothing.
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run();
    h.get_by_label_contains("Save the changes to rc_filter.simf?");
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run();
    assert_eq!(h.state().document().schematic().wires.len(), wires);

    // Escape is Cancel.
    h.key_press(Key::Escape);
    h.run();
    assert!(h.query_by_label_contains("Save the changes").is_none());
    assert!(h.state().document().is_dirty());

    // "Don't save" goes on with the new sheet.
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run();
    h.get_by_label("Don't save").click();
    h.run();
    assert!(h.query_by_label_contains("Save the changes").is_none());
    assert!(h.state().document().schematic().is_empty());
    assert!(!h.state().document().is_dirty());

    // A clean document asks nothing.
    h.state_mut().open(&examples().join("rc_filter.simf"));
    h.run();
    assert!(!h.state().document().schematic().is_empty());
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run();
    assert!(h.query_by_label_contains("Save the changes").is_none());
    assert!(h.state().document().schematic().is_empty());
}

/// Every symbol SimF ships, drawn as is and in each of the eight turns: every part has
/// its symbol, and drawing them all panics nowhere.
#[test]
fn every_symbol_draws_in_every_turn() {
    use simf_schematic::{Catalog, Rotation};
    let mut document = Document::open(examples().join("symbols.simf")).unwrap();
    let originals = document.schematic().parts.clone();
    assert!(originals.len() >= 27);
    document.change("turned copies", |s| {
        let mut y = 80;
        for part in &originals {
            let mut x = 0;
            for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
                for mirror in [false, true] {
                    let mut copy = part.clone().turned(rotation, mirror);
                    copy.name = s.free_name(&part.name[..1]);
                    copy.at = Point::new(x, y);
                    s.add_part(copy);
                    x += 30;
                }
            }
            y += 30;
        }
    });
    let catalog = Catalog::for_folder(&examples(), &[]);
    let schematic = document.schematic();
    for part in &schematic.parts {
        catalog
            .drawing(part, schematic)
            .unwrap_or_else(|e| panic!("{}: {e}", part.name));
    }
    let mut h = harness(SimfApp::new(document, Vec::new()));
    h.run();
    // The netlist was written: no part was refused.
    assert!(h.state_mut().netlist_text().is_ok());
}

/// Export netlist writes what the netlist pane shows; outside the schematic's folder it
/// says which paths are relative to that folder; a schematic with mistakes exports
/// nothing.
#[test]
fn export_writes_the_netlist_the_pane_shows() {
    let dir = std::env::temp_dir().join(format!("simf-gui-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
    std::fs::create_dir_all(dir.join("pot_led")).unwrap();
    std::fs::copy(
        examples().join("pot_led/pot_led.ino"),
        dir.join("pot_led/pot_led.ino"),
    )
    .unwrap();
    let text = std::fs::read_to_string(examples().join("uno_pot_led.simf")).unwrap();
    std::fs::write(dir.join("uno.simf"), text).unwrap();
    let mut app = SimfApp::new(Document::open(dir.join("uno.simf")).unwrap(), Vec::new());
    let shown = app.netlist_text().unwrap();

    let said = app.export_netlist_to(&dir.join("uno.cir")).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("uno.cir")).unwrap(), shown);
    assert_eq!(said, format!("Exported {}", dir.join("uno.cir").display()));
    assert_eq!(app.status(), Some(said.as_str()));

    let said = app
        .export_netlist_to(&dir.join("elsewhere/uno.cir"))
        .unwrap();
    assert!(said.contains("`pot_led/pot_led.ino`"), "{said}");
    assert_eq!(
        std::fs::read_to_string(dir.join("elsewhere/uno.cir")).unwrap(),
        shown
    );

    app.document_mut().change("label", |s| {
        s.add_label("other", Point::new(12, 0));
    });
    let refused = app.export_netlist_to(&dir.join("bad.cir")).unwrap_err();
    assert!(refused.contains("nothing exported"), "{refused}");
    assert!(!dir.join("bad.cir").exists());
    assert_eq!(app.status(), Some(refused.as_str()));
}
