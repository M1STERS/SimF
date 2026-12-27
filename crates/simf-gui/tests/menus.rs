//! The menu bar, driven headless: what each menu offers, what its items do, and Help's
//! pages.

use std::path::{Path, PathBuf};

use eframe::egui::{Event, Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use simf_gui::recent::RecentFiles;
use simf_gui::{Drawer, KEYS, SimfApp};
use simf_schematic::{Document, Point};

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/schematics")
        .join(name)
}

fn window() -> Harness<'static, SimfApp> {
    harness(SimfApp::from_path(&example("rc_filter.simf"), Vec::new()).unwrap())
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1280.0, 860.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

/// Clicks through the menus: `["View", "Panels", "Parts list"]`.
fn choose(h: &mut Harness<'_, SimfApp>, path: &[&str]) {
    for name in path {
        // The item that shows a key, if the window behind the menu calls something the same.
        let all: Vec<_> = h.get_all_by_label(name).collect();
        let keyed =
            |n: &&egui_kittest::Node<'_>| n.accesskit_node().data().keyboard_shortcut().is_some();
        all.iter()
            .find(keyed)
            .unwrap_or(all.last().unwrap())
            .click();
        h.run();
    }
}

#[test]
fn place_has_every_tool_and_finds_a_part() {
    let mut h = window();
    for tool in ["Wire", "Label", "Ground", "Junction", "Probe"] {
        choose(&mut h, &["Place", tool]);
        assert_eq!(h.state().tool().name(), tool);
    }
    // Part… goes to the search box, and brings the list back if it was hidden.
    choose(&mut h, &["View", "Panels", "Parts list"]);
    h.key_press(Key::Escape);
    h.run();
    assert!(h.query_by_label("Capacitor").is_none());
    choose(&mut h, &["Place", "Part…"]);
    h.run();
    h.event(Event::Text("595".into()));
    h.run();
    assert!(h.query_by_label("Resistor").is_none());
    assert!(h.query_by_label_contains("74HC595").is_some());
}

#[test]
fn hiding_a_panel_leaves_the_circuit_where_it_is() {
    let mut h = window();
    let at = |h: &Harness<'_, SimfApp>| h.state().screen_point(Point::new(0, 0)).unwrap();
    let width = |h: &Harness<'_, SimfApp>| h.state().canvas_rect().unwrap().width();
    let (place, before) = (at(&h), width(&h));
    choose(&mut h, &["View", "Panels", "Parts list"]);
    assert!(h.query_by_label("Resistor").is_none());
    let without_parts = width(&h);
    assert!(without_parts > before + 200.0);
    assert!((at(&h) - place).length() < 0.5);
    h.key_press(Key::Escape);
    h.run();
    choose(&mut h, &["View", "Panels", "Property pane"]);
    assert!(width(&h) > without_parts + 200.0);
    assert!((at(&h) - place).length() < 0.5);
    h.key_press(Key::Escape);
    h.run();
    for panel in ["Parts list", "Property pane"] {
        choose(&mut h, &["View", "Panels", panel]);
        h.key_press(Key::Escape);
        h.run();
    }
    assert_eq!(width(&h), before);
    assert!((at(&h) - place).length() < 0.5);
}

#[test]
fn view_opens_the_drawer_and_the_code_and_folds_the_drawer() {
    let mut h = window();
    choose(&mut h, &["View", "Panels", "Netlist"]);
    assert_eq!(h.state().drawer(), Drawer::Netlist);
    assert_eq!(h.state().drawer_open(), Some(true));
    choose(&mut h, &["View", "Panels", "Nothing"]);
    assert_eq!(h.state().drawer_open(), Some(false));
    choose(&mut h, &["View", "Code"]);
    assert!(h.state().code_shown());
    choose(&mut h, &["View", "Circuit"]);
    assert!(!h.state().code_shown());
}

#[test]
fn zoom_keeps_the_middle_of_the_sheet_and_the_size_is_the_interface_s() {
    let mut h = window();
    let unit = |h: &Harness<'_, SimfApp>| {
        let at = |x| h.state().screen_point(Point::new(x, 0)).unwrap();
        at(1).x - at(0).x
    };
    let middle = |h: &Harness<'_, SimfApp>| {
        let at = h.state().screen_point(Point::new(0, 0)).unwrap();
        (h.state().canvas_rect().unwrap().center() - at) / unit(h)
    };
    let (before, there) = (unit(&h), middle(&h));
    choose(&mut h, &["View", "Zoom in"]);
    assert!((unit(&h) / before - 1.25).abs() < 1e-3);
    assert!((middle(&h) - there).length() < 1e-2);
    choose(&mut h, &["View", "Zoom out"]);
    assert!((unit(&h) / before - 1.0).abs() < 1e-3);
    choose(&mut h, &["View", "Interface size", "Larger"]);
    assert_eq!(h.state().appearance().settings().size, 1.1);
}

#[test]
fn a_recent_file_opens_from_the_menu() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("menus-recent");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut recent = RecentFiles::load(&dir.join("recent.toml"));
    recent.add(&example("divider_pot.simf"));
    let mut app = SimfApp::from_path(&example("rc_filter.simf"), Vec::new()).unwrap();
    app.use_recent_list(recent);
    let mut h = harness(app);
    choose(&mut h, &["File", "Open recent", "divider_pot.simf"]);
    let path = h.state().document().path().unwrap();
    assert!(path.ends_with("divider_pot.simf"), "{}", path.display());
}

#[test]
fn help_has_the_keys_and_what_simf_is() {
    let mut h = window();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    let parts = h.state().document().schematic().parts.len();
    h.key_press(Key::F1);
    h.run();
    for group in KEYS {
        assert!(h.query_by_label(group.place).is_some(), "{}", group.place);
    }
    // Its keys do not reach the sheet behind it; Escape closes it.
    h.key_press(Key::Delete);
    h.run();
    assert_eq!(h.state().document().schematic().parts.len(), parts);
    h.key_press(Key::Escape);
    h.run();
    assert!(h.query_by_label("Keyboard shortcuts").is_none());
    assert!(!h.state().document().selection().is_empty());
    choose(&mut h, &["Help", "About SimF"]);
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    assert!(h.query_by_label(&version).is_some());
    choose(&mut h, &["Close"]);
    assert!(h.query_by_label(&version).is_none());
    choose(&mut h, &["Help", "Examples"]);
    assert!(h.state().start_page_shown());
    // There, Help is still at hand, and F1.
    assert!(h.query_by_label("Place").is_none());
    choose(&mut h, &["Help", "Keyboard shortcuts"]);
    assert!(h.query_by_label("Running").is_some());
    choose(&mut h, &["Close"]);
    h.key_press(Key::F1);
    h.run();
    assert!(h.query_by_label("Running").is_some());
}

#[test]
fn the_tools_keys_in_the_list_are_the_tools_keys() {
    let mut h = window();
    let over = h.state().canvas_rect().unwrap().center();
    h.hover_at(over);
    let tools = KEYS.iter().find(|g| g.place == "The sheet: tools").unwrap();
    for (name, what) in tools.keys.iter().filter(|(k, _)| *k != "Esc") {
        h.key_press(Key::from_name(name).unwrap());
        h.run();
        assert_eq!(h.state().tool().name(), *what, "{name}");
    }
}

#[test]
fn the_menus_of_a_netlist_leave_the_empty_sheet_alone() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("menus-netlist");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.cir");
    std::fs::write(&path, "a\nV1 a 0 1\nR1 a 0 1k\n.op\n").unwrap();
    let mut h = harness(SimfApp::from_path(&path, Vec::new()).unwrap());
    choose(&mut h, &["Edit"]);
    assert!(h.query_by_label("Select all").is_none());
    assert!(h.query_by_label_contains("with the keyboard").is_some());
    h.key_press(Key::Escape);
    h.run();
    choose(&mut h, &["Place", "Wire"]);
    assert_eq!(h.state().tool().name(), "Select");
    assert_eq!(
        h.state().document().schematic(),
        Document::default().schematic()
    );
}

#[test]
fn f1_in_the_code_gives_the_cursor_back() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("menus-code");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("blink.ino"), "void loop() {}\n").unwrap();
    std::fs::write(
        dir.join("sheet.simf"),
        "format = 1\n[[part]]\nname = \"Uno1\"\ncomponent = \"arduino_uno\"\n\
         at = [0, 0]\nparameters = { firmware = \"blink.ino\" }\n",
    )
    .unwrap();
    let mut h = harness(SimfApp::from_path(&dir.join("sheet.simf"), Vec::new()).unwrap());
    choose(&mut h, &["View", "Code"]);
    assert!(h.get_by_label("Code of blink.ino").is_focused());
    h.key_press(Key::F1);
    h.run();
    assert!(h.query_by_label("Running").is_some());
    h.key_press(Key::Escape);
    h.run();
    h.run();
    assert!(h.query_by_label("Running").is_none());
    assert!(h.get_by_label("Code of blink.ino").is_focused());
}

/// A pane hidden with a name in it that cannot be used would refuse Play for a reason
/// nobody can see.
#[test]
fn the_property_pane_stays_while_what_is_typed_there_cannot_be_used() {
    let mut h = window();
    let id = h
        .state()
        .document()
        .schematic()
        .part_named("R1")
        .unwrap()
        .id;
    h.state_mut().document_mut().select([id]);
    h.run();
    let name = h.query_all_by_value("R1").next().unwrap();
    name.focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text("C1".into()));
    h.run();
    choose(&mut h, &["View", "Panels", "Property pane"]);
    h.run();
    let field = h.query_all_by_value("C1").next().expect("still there");
    field.focus();
    h.run();
    // Escape gives the name up, and the pane goes.
    let before = h.state().canvas_rect().unwrap().width();
    h.key_press(Key::Escape);
    h.run();
    h.run();
    assert!(h.state().canvas_rect().unwrap().width() > before + 200.0);
}

#[test]
fn the_start_page_does_not_offer_to_save() {
    let mut h = window();
    choose(&mut h, &["Help", "Examples"]);
    choose(&mut h, &["File"]);
    for item in ["Save", "Save as…"] {
        assert!(
            h.get_by_label(item).accesskit_node().is_disabled(),
            "{item}"
        );
    }
}

#[test]
fn file_exports_the_sheet_as_a_picture() {
    let mut h = window();
    choose(&mut h, &["File", "Export image"]);
    assert!(h.query_by_label("On white…").is_some());
    assert!(h.query_by_label("In this theme's colours…").is_some());
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("menus-image");
    std::fs::create_dir_all(&dir).unwrap();
    let ctx = h.ctx.clone();
    let mut export = |name: &str, white: bool| {
        let path = dir.join(name);
        let _ = std::fs::remove_file(&path);
        let app = h.state_mut();
        app.export_image_to(&ctx, &path, white).unwrap();
        std::fs::read(&path).unwrap()
    };
    let (white, dark) = (export("a.png", true), export("b.png", false));
    assert!(white.starts_with(b"\x89PNG") && dark.starts_with(b"\x89PNG"));
    assert_ne!(white, dark, "the window's theme is dark");
    assert!(export("a.svg", true).starts_with(b"<svg "));
}
