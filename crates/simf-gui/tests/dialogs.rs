//! What the window's dialogs share: one main button, in the lower right corner with
//! Cancel beside it, Enter for the main one and Esc for Cancel. And the messages, which
//! say their kind with an icon and write names as code.

use std::path::{Path, PathBuf};

use eframe::egui::{Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_schematic::{Document, Point};

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics")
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

/// A copy of an example, in a folder of its own for this test, with a change not saved.
fn changed(test: &str) -> (Harness<'static, SimfApp>, PathBuf) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("dialogs-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sheet.simf");
    std::fs::copy(examples().join("rc_filter.simf"), &path).unwrap();
    let mut document = Document::open(&path).unwrap();
    document.change("wire", |s| {
        s.add_wire(Point::new(30, 0), Point::new(31, 0));
    });
    (window(document), path)
}

/// `main` is at the right of `cancel`, and `other`, if any, at the left of both; all in
/// one row.
fn in_order(h: &Harness<'_, SimfApp>, main: &str, cancel: &str, other: Option<&str>) {
    let at = |name: &str| h.get_by_label(name).rect();
    let (main, cancel) = (at(main), at(cancel));
    assert!(cancel.right() < main.left(), "{cancel} {main}");
    assert!((cancel.center().y - main.center().y).abs() < 1.0);
    if let Some(other) = other.map(at) {
        assert!(other.right() < cancel.left(), "{other} {cancel}");
        assert!((other.center().y - main.center().y).abs() < 1.0);
    }
}

#[test]
fn enter_saves_and_escape_cancels_the_question_of_unsaved_changes() {
    let (mut h, path) = changed("save");
    let before = std::fs::read_to_string(&path).unwrap();
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run();
    in_order(&h, "Save", "Cancel", Some("Don't save"));
    h.key_press(Key::Escape);
    h.run();
    assert!(h.query_by_label("Don't save").is_none());
    assert!(h.state().document().is_dirty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(h.query_by_label("Don't save").is_none());
    assert!(h.state().document().schematic().is_empty(), "a new sheet");
    assert_ne!(std::fs::read_to_string(&path).unwrap(), before, "saved");
}

#[test]
fn enter_on_a_button_reached_with_tab_is_that_button_s() {
    let (mut h, path) = changed("tab");
    let before = std::fs::read_to_string(&path).unwrap();
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run();
    h.get_by_label("Cancel").focus();
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(h.query_by_label("Don't save").is_none());
    assert!(h.state().document().is_dirty(), "cancelled");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
}

/// The Enter that chose New in the menu is not an answer to the question New asks.
#[test]
fn the_enter_that_opens_a_question_does_not_answer_it() {
    let (mut h, path) = changed("opened");
    let before = std::fs::read_to_string(&path).unwrap();
    h.get_by_label("File").click();
    h.run();
    h.get_by_label("New").focus();
    h.run();
    h.key_press(Key::Enter);
    h.run();
    h.get_by_label("Don't save");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
}

#[test]
fn the_other_dialogs_have_the_same_order_and_keys() {
    let mut h = window(Document::open(examples().join("rc_filter.simf")).unwrap());
    // Advanced analysis: Enter in a field runs, and a field in error keeps it open.
    h.state_mut().edit_command();
    h.run();
    in_order(&h, "Run", "Cancel", Some("Clear"));
    h.state_mut().command_dialog_mut().unwrap().fields.stop = "soon".into();
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(h.state_mut().command_dialog_mut().is_some());
    h.key_press(Key::Escape);
    h.run();
    assert!(h.state_mut().command_dialog_mut().is_none());
    h.state_mut().edit_command();
    h.run();
    h.state_mut().command_dialog_mut().unwrap().fields.stop = "3m".into();
    h.run();
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(h.state_mut().command_dialog_mut().is_none());
    let command = &h.state().document().schematic().command;
    assert!(command.starts_with(".tran 0 3m"), "{command}");
    h.state_mut().stop();

    let mut h = window(Document::open(examples().join("rc_filter.simf")).unwrap());
    h.state_mut().open_run_for();
    h.run();
    in_order(&h, "Run", "Cancel", None);
    h.key_press(Key::Escape);
    h.run();
    assert!(h.state_mut().run_for_dialog_mut().is_none());

    // One with nothing to refuse: Enter and Esc both close it.
    for key in [Key::Enter, Key::Escape] {
        h.key_press(Key::F1);
        h.run();
        h.get_by_label("Close");
        h.key_press(key);
        h.run();
        assert!(h.query_by_label("Close").is_none(), "{key:?}");
    }
    // Enter in the directives is a line more, not the end.
    h.state_mut().open_circuit_properties();
    h.run();
    let directives = h.get_by_label("Directives, one per line");
    directives.focus();
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(h.state().circuit_properties_open());
}

/// The text written on the screen that holds `part`, and whether its names are in the
/// monospace font.
fn written(h: &Harness<'_, SimfApp>, part: &str) -> (String, Vec<String>) {
    use eframe::egui::{FontFamily, Shape};
    let found = h.output().shapes.iter().find_map(|s| match &s.shape {
        Shape::Text(t) if t.galley.text().contains(part) => Some(t.galley.job.clone()),
        _ => None,
    });
    let job = found.unwrap_or_else(|| panic!("no text with {part}"));
    let mono = job
        .sections
        .iter()
        .filter(|s| s.format.font_id.family == FontFamily::Monospace)
        .map(|s| job.text[s.byte_range.start.0..s.byte_range.end.0].to_owned());
    (job.text.clone(), mono.collect())
}

#[test]
fn messages_have_an_icon_for_their_kind_and_names_as_code() {
    let mut document = Document::open(examples().join("rc_filter.simf")).unwrap();
    document.change("label", |s| {
        s.add_label("vout", Point::new(10, -3));
    });
    let mut h = window(document);
    let (text, names) = written(&h, "are on connected wires");
    assert!(text.starts_with("labels vout and out are on"), "{text}");
    assert_eq!(&names[..2], ["vout", "out"]);
    // A screen reader is told the kind that the icon shows.
    h.get_by_label_contains("error: labels vout and out are on connected wires");

    let mut document = Document::open(examples().join("rc_filter.simf")).unwrap();
    document.change("wire", |s| {
        s.add_wire(Point::new(30, 0), Point::new(31, 0));
    });
    h = window(document);
    h.state_mut().show_drawer(simf_gui::Drawer::Messages);
    h.run();
    h.get_all_by_label_contains("warning: the wire end at (30, 0)")
        .next()
        .unwrap();
}
