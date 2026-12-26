//! The window, driven headless with `egui_kittest` (no GPU): it opens a schematic,
//! lists the parts, and shows the netlist.

use std::path::{Path, PathBuf};

use eframe::egui::{Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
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
    // The parts list, by the names a person reads.
    h.get_by_label("Potentiometer");
    h.get_by_label("ATmega328P");
    h.get_by_label("Resistor");
    h.get_by_label("Lights and switches");
    // The netlist, in its tab of the drawer.
    h.get_by_label("Netlist").click();
    h.run();
    h.get_by_label_contains("X1 n2 out 0 potentiometer position=0.25 r=10k");
    assert!(!h.state().document().is_dirty());
}

/// Drags the sheet by `by` with the middle button.
fn pan(h: &mut Harness<'_, SimfApp>, by: Vec2) {
    use eframe::egui::{Event, PointerButton};
    let from = h.state().canvas_rect().unwrap().center();
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Middle,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.hover_at(from);
    h.run();
    h.event(button(from, true));
    h.run();
    h.hover_at(from + by);
    h.run();
    h.event(button(from + by, false));
    h.run();
}

#[test]
fn a_panel_that_would_hide_the_whole_circuit_has_it_fitted_in_what_is_left() {
    let document = Document::open(examples().join("rc_filter.simf")).unwrap();
    let mut h = harness(SimfApp::new(document, Vec::new()));
    h.run();
    let ends = |h: &Harness<'_, SimfApp>| {
        let (low, high) = simf_schematic::bounds(
            h.state().document().schematic(),
            &simf_schematic::Catalog::new(Vec::new()),
            None,
        )
        .unwrap();
        [low, high].map(|p| h.state().screen_point(p).unwrap())
    };
    let canvas = |h: &Harness<'_, SimfApp>| h.state().canvas_rect().unwrap();
    h.state_mut().show_drawer(simf_gui::Drawer::Netlist);
    h.run();
    let (small, tab) = (canvas(&h), h.get_by_label("Netlist").rect().center());
    let toggle = |h: &mut Harness<'_, SimfApp>| {
        h.hover_at(tab);
        h.get_by_label("Netlist").click();
        h.run();
    };
    toggle(&mut h);
    let large = canvas(&h);
    assert!(
        large.height() > small.height() + 50.0,
        "{small:?} {large:?}"
    );
    // A part of the circuit stays in sight: it stays as it was, zoom and place.
    h.key_press(Key::F);
    h.run();
    let by = small.bottom() - ends(&h)[1].y + 30.0;
    pan(&mut h, Vec2::new(0.0, by));
    let was = ends(&h);
    assert!(was[1].y > small.bottom() && was[0].y < small.bottom() - 60.0);
    toggle(&mut h);
    assert_eq!(canvas(&h), small);
    assert_eq!(ends(&h), was);
    // None of it would: it is fitted, whole, and stays so when the panel goes.
    toggle(&mut h);
    let by = small.bottom() - was[0].y + 110.0; // Its names, too.
    pan(&mut h, Vec2::new(0.0, by));
    assert!(ends(&h)[0].y > small.bottom());
    toggle(&mut h);
    let fitted = ends(&h);
    assert!(
        fitted.iter().all(|&p| small.contains(p)),
        "{fitted:?} {small:?}"
    );
    toggle(&mut h);
    assert_eq!(ends(&h), fitted);
    // One already out of sight was put there by hand: it is left there.
    pan(&mut h, Vec2::new(0.0, 0.9 * large.height()));
    pan(&mut h, Vec2::new(0.0, 0.9 * large.height()));
    let away = ends(&h);
    assert!(away[0].y > large.bottom());
    toggle(&mut h);
    assert_eq!(ends(&h), away);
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
    h.get_by_label_contains("error: labels vout and out are on connected wires");
    // The netlist is gone (the toolbar still shows the command).
    assert!(h.query_by_label_contains("PULSE(0 1 0").is_none());
    assert!(h.state().document().is_dirty());
    assert!(h.state_mut().netlist_text().is_err());
    // Run says so, in front: Messages, whatever tab was shown.
    h.state_mut().show_drawer(simf_gui::Drawer::Netlist);
    h.state_mut().run();
    h.run();
    assert_eq!(h.state().drawer(), simf_gui::Drawer::Messages);
}

#[test]
fn the_window_asks_for_the_focus_on_its_first_frame_only() {
    use eframe::egui::{Context, RawInput, ViewportCommand, ViewportId};
    // Windows sends no keys to a window without it: Shift+F5 before the first click.
    let mut app = SimfApp::new(Document::default(), Vec::new());
    let ctx = Context::default();
    let mut asked = || {
        let mut out = ctx.run_ui(RawInput::default(), |ui| app.show(ui));
        out.textures_delta.clear();
        out.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .filter(|c| **c == ViewportCommand::Focus)
            .count()
    };
    assert_eq!([asked(), asked(), asked()], [1, 0, 0]);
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
                    copy.name = s.free_name(&part.name[..1], &part.kind);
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

/// Export netlist writes what the Netlist tab shows; outside the schematic's folder it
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

#[test]
fn a_search_narrows_the_parts_list_and_closed_categories_open_on_a_click() {
    let mut h = harness(SimfApp::new(Document::default(), Vec::new()));
    h.run();
    // Logic ICs and the SPICE elements a beginner does not need start closed.
    assert!(h.query_by_label("74HC00 2-input NAND").is_none());
    assert!(h.query_by_label("Voltage-controlled switch").is_none());
    // Scrolled to it first, as a person would: the list is long.
    h.get_by_label("Logic ICs").scroll_to_me();
    h.run();
    h.get_by_label("Logic ICs").click();
    h.run();
    h.get_by_label("74HC00 2-input NAND");
    // A search shows what it finds, in every category, closed ones too.
    search(&h).focus();
    h.run();
    search(&h).type_text("switch");
    h.run();
    h.get_by_label("Toggle switch");
    h.get_by_label("Voltage-controlled switch");
    assert!(h.query_by_label("Resistor").is_none());
    assert!(h.query_by_label("74HC00 2-input NAND").is_none());
    // A part found is placed as one from the full list.
    h.get_by_label("Toggle switch").click();
    h.run();
    assert!(matches!(h.state().tool(), simf_gui::Tool::Place { .. }));
}

#[test]
fn the_window_wears_simf_s_colours_and_says_what_a_click_on_a_part_does() {
    let mut h = harness(SimfApp::new(Document::default(), Vec::new()));
    h.run();
    let visuals = h.ctx.global_style().visuals.clone();
    assert!(visuals.dark_mode);
    // The sheet's navy, and the icon's orange for what is selected.
    assert_eq!(
        visuals.extreme_bg_color,
        eframe::egui::Color32::from_rgb(0x0C, 0x10, 0x17)
    );
    assert_eq!(
        visuals.selection.stroke.color,
        eframe::egui::Color32::from_rgb(0xFD, 0x92, 0x22)
    );
    // Nothing selected: the property pane is about the circuit, and says what to do.
    h.get_by_label("Circuit properties…");
    h.get_by_label_contains("Click a part on the sheet");
}

/// The parts list's search box.
fn search<'h>(h: &'h Harness<'_, SimfApp>) -> egui_kittest::Node<'h> {
    h.get_by(|n| {
        n.role() == eframe::egui::accesskit::Role::TextInput
            && n.placeholder() == Some("Search parts")
    })
}

#[test]
fn circuit_properties_has_the_keys_and_escape_closes_it() {
    let document = Document::open(examples().join("rc_filter.simf")).unwrap();
    let mut h = harness(SimfApp::new(document, Vec::new()));
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    let parts = h.state().document().schematic().parts.len();
    assert!(!h.state().document().selection().is_empty());
    h.get_by_label("File").click();
    h.run();
    h.get_by_label("Circuit properties…").click();
    h.run();
    assert!(h.state().circuit_properties_open());
    // Its title and directives; the command is in Simulate › Advanced analysis….
    assert!(h.query_by_label("Title").is_some());
    assert!(h.query_by_label("Directives, one per line").is_some());
    assert!(h.query_by_label("Simulation command").is_none());
    // Keys do not reach the sheet behind it.
    h.key_press(Key::Delete);
    h.run();
    assert_eq!(h.state().document().schematic().parts.len(), parts);
    // Escape closes it, and leaves the selection alone.
    h.key_press(Key::Escape);
    h.run();
    assert!(!h.state().circuit_properties_open());
    assert!(!h.state().document().selection().is_empty());
}

#[test]
fn circuit_properties_does_not_open_in_a_window_of_waveforms_only() {
    let mut app = SimfApp::new_waves_only(Vec::new());
    app.open_circuit_properties();
    let mut h = harness(app);
    h.run();
    assert!(!h.state().circuit_properties_open());
}

#[test]
fn the_ground_tool_is_marked_in_the_toolbar_and_in_the_parts_list() {
    let mut h = harness(SimfApp::new(Document::default(), Vec::new()));
    h.run();
    h.key_press(Key::G);
    h.run();
    assert!(matches!(h.state().tool(), simf_gui::Tool::Ground));
    let chosen = h
        .get_all_by_label("Ground")
        .filter(|n| {
            use egui_kittest::kittest::NodeT;
            n.accesskit_node().toggled() == Some(eframe::egui::accesskit::Toggled::True)
        })
        .count();
    assert_eq!(chosen, 2, "the toolbar's button and the list's row");
}

#[test]
fn with_nothing_selected_the_right_pane_is_the_circuit_s() {
    let mut h =
        harness(SimfApp::from_path(&examples().join("rc_filter.simf"), Vec::new()).unwrap());
    let schematic = h.state().document().schematic().clone();
    assert!(!schematic.title.is_empty() && !schematic.command.is_empty());
    h.get_by_label(schematic.title.as_str());
    h.get_by_label("rc_filter.simf");
    h.get_by_label("3 parts");
    h.get_by_label(schematic.command.as_str());
    h.get_by_label("Circuit properties…").click();
    h.run();
    assert!(h.state().circuit_properties_open());
    h.key_press(eframe::egui::Key::Escape);
    h.run();
    h.get_by_label("Advanced analysis…").click();
    h.run();
    assert!(h.state_mut().command_dialog_mut().is_some());
    h.key_press(eframe::egui::Key::Escape);
    h.run();
    // Not during a run, which reads the circuit as it was.
    h.state_mut().document_mut().change("longer", |s| {
        s.command = ".tran 0 1000".into();
    });
    h.state_mut().run();
    h.run_steps(2);
    assert!(h.state().is_running());
    for name in ["Circuit properties…", "Advanced analysis…"] {
        assert!(
            h.get_by_label(name).accesskit_node().is_disabled(),
            "{name}"
        );
    }
    h.state_mut().stop();
    // (It ends in its own thread, a moment later.)
    let start = std::time::Instant::now();
    while h.state().is_running() {
        assert!(start.elapsed().as_secs() < 30, "the run does not end");
        std::thread::sleep(std::time::Duration::from_millis(2));
        h.step();
    }
    // A part selected: its own values, and these buttons are gone.
    let r1 = schematic.part_named("R1").unwrap().id;
    h.state_mut().document_mut().select([r1]);
    h.run();
    assert!(h.query_by_label("Circuit properties…").is_none());

    // An empty one, with no name and nothing in it.
    let mut h = harness(SimfApp::new(
        simf_schematic::Document::default(),
        Vec::new(),
    ));
    h.run();
    h.get_by_label("New circuit");
    h.get_by_label("No parts yet");
    h.get_by_label_contains("Play (F5) needs none");
}
