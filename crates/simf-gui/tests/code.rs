//! The Code tab: the circuit's programs edited in the window, beside the schematic and
//! never in its way.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{Event, Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_gui::run::{ManualClock, State};
use simf_schematic::{Document, Point};

const SKETCH: &str = "int led = 9;\nvoid setup() {\n  pinMode(led, OUTPUT);\n}\n\nvoid loop() {\n  int LED = led;\n}\n";

/// A folder of its own for a test, with an Uno on `sheet.simf` whose firmware is
/// `firmware`, for a board no compiler has: a build started here ends at once.
fn folder(test: &str, firmware: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-code-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("blink")).unwrap();
    std::fs::write(dir.join("blink/blink.ino"), SKETCH).unwrap();
    std::fs::write(dir.join("blink/pins.h"), "#define LED 9\n").unwrap();
    let sheet = format!(
        r#"format = 1

[simulation]
command = ".tran 0 10m"

[[part]]
name = "Uno1"
component = "arduino_uno"
at = [0, 0]
parameters = {{ firmware = "{firmware}", board = "none:none:none", lfuse = "0xDF" }}

[[ground]]
at = [10, 13]
"#
    );
    std::fs::write(dir.join("sheet.simf"), sheet).unwrap();
    dir
}

fn window(dir: &Path) -> Harness<'static, SimfApp> {
    let app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
    harness(app)
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1366.0, 768.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

/// The window on the Code tab, the sketch shown and the cursor at its start.
fn code(test: &str) -> (Harness<'static, SimfApp>, PathBuf) {
    let dir = folder(test, "blink/blink.ino");
    let mut h = window(&dir);
    click(&mut h, "Code");
    focus(&mut h, "Code of blink.ino");
    (h, dir)
}

fn click(h: &mut Harness<'_, SimfApp>, label: &str) {
    h.get_by_label(label).click();
    h.run();
}

fn focus(h: &mut Harness<'_, SimfApp>, label: &str) {
    h.get_by_label(label).focus();
    h.run();
}

fn text(h: &mut Harness<'_, SimfApp>, text: &str) {
    h.event(Event::Text(text.into()));
    h.run();
}

fn key(h: &mut Harness<'_, SimfApp>, modifiers: Modifiers, key: Key) {
    h.key_press_modifiers(modifiers, key);
    h.run();
}

fn pressed(modifiers: Modifiers, key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

const CTRL: Modifiers = Modifiers::COMMAND;
const NONE: Modifiers = Modifiers::NONE;

fn shown(h: &Harness<'_, SimfApp>) -> String {
    h.state().code_text().expect("a file is shown").to_string()
}

/// Another program writes `text` to `path`, `seconds` from now on its clock.
fn elsewhere(path: &Path, text: &[u8], seconds: u64) {
    std::fs::write(path, text).unwrap();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(seconds))
        .unwrap();
}

fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(start.elapsed() < Duration::from_secs(300), "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
}

#[test]
fn circuit_and_code_are_two_tabs() {
    let dir = folder("tabs", "blink/blink.ino");
    let mut h = window(&dir);
    assert!(!h.state().code_shown());
    click(&mut h, "Code");
    assert!(h.state().code_shown());
    assert_eq!(shown(&h), SKETCH);
    // The sketch's files, its main one first; nothing of the sheet's.
    h.get_by_label("blink.ino");
    h.get_by_label_contains("Uno1");
    assert!(h.query_by_label("Wire").is_none());
    assert!(h.query_by_label("Browse…").is_none());
    h.get_by_label("Play");
    click(&mut h, "pins.h");
    assert_eq!(shown(&h), "#define LED 9\n");
    click(&mut h, "Circuit");
    assert!(!h.state().code_shown());
    h.get_by_label("Wire");
    // Back to the file it was on.
    click(&mut h, "Code");
    assert_eq!(shown(&h), "#define LED 9\n");
}

#[test]
fn the_property_pane_opens_a_program_here_and_a_built_one_outside() {
    let dir = folder("pane", "blink/blink.ino");
    let mut h = window(&dir);
    let id = h.state().document().schematic().parts[0].id;
    h.state_mut().document_mut().select([id]);
    h.run();
    // `firmware` and `eeprom` open outside; only the program has code.
    assert_eq!(h.query_all_by_label("Open outside").count(), 2);
    click(&mut h, "Edit code");
    assert!(h.state().code_shown());
    assert_eq!(shown(&h), SKETCH);

    let dir = folder("pane-hex", "fw.hex");
    std::fs::write(dir.join("fw.hex"), ":00000001FF\n").unwrap();
    let mut h = window(&dir);
    let id = h.state().document().schematic().parts[0].id;
    h.state_mut().document_mut().select([id]);
    h.run();
    assert_eq!(h.query_all_by_label("Open outside").count(), 2);
    assert!(h.query_by_label("Edit code").is_none());
    click(&mut h, "Code");
    assert!(h.state().code_text().is_none());
    h.get_by_label_contains("no program to edit");
}

#[test]
fn a_file_is_typed_in_marked_and_saved() {
    let (mut h, dir) = code("typed");
    assert!(h.state().unsaved_code().is_empty());
    text(&mut h, "// ñ");
    key(&mut h, NONE, Key::Enter);
    assert_eq!(shown(&h), format!("// ñ\n{SKETCH}"));
    assert_eq!(h.state().unsaved_code(), ["blink.ino"]);
    h.get_by_label("blink.ino (not saved)");
    h.get_by_label("Line 2, column 1");
    let path = dir.join("blink/blink.ino");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SKETCH);
    // The schematic has nothing to save, and Ctrl+S here is not about it.
    key(&mut h, CTRL, Key::S);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("// ñ\n{SKETCH}")
    );
    assert!(h.state().unsaved_code().is_empty());
    h.get_by_label("blink.ino");
}

#[test]
fn undo_acts_on_the_tab_shown() {
    let (mut h, _) = code("undo");
    h.state_mut().document_mut().change("wire", |s| {
        s.add_wire(Point::new(30, 0), Point::new(31, 0));
    });
    h.run();
    text(&mut h, "x");
    key(&mut h, CTRL, Key::Z);
    assert_eq!(shown(&h), SKETCH);
    // Nothing left to undo here: still not the schematic's turn, with the cursor in the
    // code or out of it.
    key(&mut h, CTRL, Key::Z);
    key(&mut h, NONE, Key::Escape);
    key(&mut h, CTRL, Key::Z);
    assert_eq!(h.state().document().schematic().wires.len(), 1);
    key(&mut h, CTRL, Key::Y);
    assert_eq!(shown(&h), format!("x{SKETCH}"));

    click(&mut h, "Circuit");
    key(&mut h, CTRL, Key::Z);
    assert!(h.state().document().schematic().wires.is_empty());
    assert_eq!(shown(&h), format!("x{SKETCH}"));
    key(&mut h, CTRL, Key::Y);
    assert_eq!(h.state().document().schematic().wires.len(), 1);
    // Each file has its own.
    click(&mut h, "Code");
    click(&mut h, "pins.h");
    focus(&mut h, "Code of pins.h");
    key(&mut h, CTRL, Key::Z);
    click(&mut h, "blink.ino (not saved)");
    assert_eq!(shown(&h), format!("x{SKETCH}"));
    click(&mut h, "Undo");
    assert_eq!(shown(&h), SKETCH);
    click(&mut h, "Redo");
    assert_eq!(shown(&h), format!("x{SKETCH}"));
}

#[test]
fn the_cursor_stays_in_a_text_that_gets_shorter() {
    let (mut h, dir) = code("shorter");
    key(&mut h, Modifiers::CTRL | CTRL, Key::End);
    text(&mut h, "// ñ");
    h.get_by_label("Line 9, column 5");
    key(&mut h, CTRL, Key::Z);
    key(&mut h, CTRL, Key::Z);
    assert_eq!(shown(&h), SKETCH);
    h.get_by_label("Line 9, column 1");
    // Another program's shorter text, too.
    elsewhere(&dir.join("blink/blink.ino"), "ñ".as_bytes(), 10);
    h.state_mut().check_code();
    h.run();
    h.get_by_label("Line 1, column 2");
}

#[test]
fn moving_the_cursor_is_not_undone_and_loses_no_redo() {
    let (mut h, _) = code("cursor");
    text(&mut h, "x");
    key(&mut h, CTRL, Key::Z);
    for _ in 0..3 {
        key(&mut h, NONE, Key::ArrowRight);
        // Long enough for egui's own undo to take it for a change.
        h.step();
        h.run_steps(130);
    }
    key(&mut h, CTRL, Key::Y);
    assert_eq!(shown(&h), format!("x{SKETCH}"));
}

#[test]
fn the_keys_for_lines() {
    let (mut h, _) = code("keys");
    let line = |h: &Harness<'_, SimfApp>, n: usize| shown(h).lines().nth(n).unwrap().to_string();
    key(&mut h, NONE, Key::Tab);
    assert_eq!(line(&h, 0), "  int led = 9;");
    h.get_by_label("Line 1, column 3");
    key(&mut h, Modifiers::SHIFT, Key::Tab);
    assert_eq!(line(&h, 0), "int led = 9;");
    // Two lines selected: both, twice, so the selection stays.
    key(&mut h, Modifiers::SHIFT, Key::ArrowDown);
    key(&mut h, Modifiers::SHIFT, Key::ArrowDown);
    key(&mut h, NONE, Key::Tab);
    key(&mut h, NONE, Key::Tab);
    assert_eq!(line(&h, 0), "    int led = 9;");
    assert_eq!(line(&h, 1), "    void setup() {");
    assert_eq!(line(&h, 2), "  pinMode(led, OUTPUT);");
    key(&mut h, CTRL, Key::Slash);
    assert_eq!(line(&h, 1), "    // void setup() {");
    click(&mut h, "Comment");
    assert_eq!(line(&h, 1), "    void setup() {");
    for _ in 0..4 {
        key(&mut h, CTRL, Key::Z);
    }
    assert_eq!(shown(&h), SKETCH);
    // Enter keeps the indentation.
    key(&mut h, Modifiers::CTRL | CTRL, Key::Home);
    key(&mut h, NONE, Key::ArrowDown);
    key(&mut h, NONE, Key::ArrowDown);
    key(&mut h, NONE, Key::End);
    key(&mut h, NONE, Key::Enter);
    text(&mut h, "x");
    let typed = shown(&h);
    assert!(typed.contains("\n  x\n"), "{typed}");
    key(&mut h, Modifiers::CTRL | CTRL, Key::End);
    text(&mut h, "y");
    assert_eq!(shown(&h), format!("{typed}y"));
}

#[test]
fn keys_that_come_in_one_frame_act_in_their_order() {
    let (mut h, _) = code("order");
    let press = |key| pressed(NONE, key);
    // Into one frame: `Harness::event` gives each its own.
    h.input_mut().events.extend([
        press(Key::Tab),
        Event::Text("a".into()),
        press(Key::Enter),
        Event::Text("b".into()),
        press(Key::Enter),
        press(Key::Enter),
        Event::Text("c".into()),
    ]);
    h.run();
    let typed = shown(&h);
    assert!(typed.starts_with("  a\n  b\n  \n  cint led"), "{typed}");
}

#[test]
fn a_letter_and_a_window_key_in_one_frame_act_in_their_order() {
    for (test, event) in [
        ("save-order", pressed(CTRL, Key::S)),
        ("play-order", pressed(NONE, Key::F5)),
    ] {
        let (mut h, dir) = code(test);
        let events = [Event::Text("x".into()), event];
        h.input_mut().events.extend(events);
        h.run();
        let saved = std::fs::read_to_string(dir.join("blink/blink.ino")).unwrap();
        assert_eq!(saved, format!("x{SKETCH}"), "{test}");
    }
}

#[test]
fn typing_before_a_match_that_is_not_ascii() {
    let (mut h, _) = code("find-accents");
    key(&mut h, CTRL, Key::A);
    text(&mut h, "// año, añled\n");
    key(&mut h, CTRL, Key::F);
    text(&mut h, "ñ");
    focus(&mut h, "Code of blink.ino");
    key(&mut h, CTRL | Modifiers::CTRL, Key::Home);
    text(&mut h, "x");
    text(&mut h, "é");
    key(&mut h, NONE, Key::Backspace);
    key(&mut h, NONE, Key::Delete);
    assert_eq!(shown(&h), "x/ año, añled\n");
}

#[test]
fn letters_typed_while_a_question_is_open_stay_out_of_the_code() {
    let (mut h, dir) = code("question");
    text(&mut h, "x");
    key(&mut h, CTRL, Key::N);
    h.get_by_label("Cancel");
    text(&mut h, "q");
    click(&mut h, "Cancel");
    assert_eq!(shown(&h), format!("x{SKETCH}"));
    // Enter answers it (Save), and is no new line in what is saved.
    key(&mut h, CTRL, Key::N);
    text(&mut h, "q");
    key(&mut h, NONE, Key::Enter);
    assert!(h.query_by_label("Cancel").is_none());
    let saved = std::fs::read_to_string(dir.join("blink/blink.ino")).unwrap();
    assert_eq!(saved, format!("x{SKETCH}"));
}

#[test]
fn text_pasted_from_windows_adds_no_line_endings_of_its_own() {
    let (mut h, dir) = code("paste");
    let path = dir.join("blink/blink.ino");
    h.event(Event::Paste("a\r\nb\r\n".into()));
    h.run();
    assert_eq!(shown(&h), format!("a\nb\n{SKETCH}"));
    key(&mut h, CTRL, Key::S);
    assert!(!std::fs::read_to_string(path).unwrap().contains('\r'));
}

#[test]
fn find_and_replace() {
    let (mut h, _) = code("find");
    key(&mut h, CTRL, Key::F);
    // The field has the keys at once.
    text(&mut h, "led");
    // led ×3, LED ×1, without case.
    h.get_by_label("1 of 4");
    assert_eq!(h.state().code_selection(), Some(4..7));
    key(&mut h, NONE, Key::Enter);
    h.get_by_label("2 of 4");
    key(&mut h, Modifiers::SHIFT, Key::Enter);
    key(&mut h, Modifiers::SHIFT, Key::Enter);
    h.get_by_label("4 of 4");
    click(&mut h, "Aa");
    h.get_by_label("3 of 3");
    click(&mut h, "Next match");
    h.get_by_label("1 of 3");

    focus(&mut h, "Replacement");
    text(&mut h, "pin");
    click(&mut h, "Replace");
    assert!(shown(&h).starts_with("int pin = 9;"));
    h.get_by_label("1 of 2");
    click(&mut h, "Replace all");
    assert_eq!(shown(&h), SKETCH.replace("led", "pin"));
    h.get_by_label("No matches");
    // Replace all is one step, Replace another.
    click(&mut h, "Undo");
    assert!(shown(&h).starts_with("int pin = 9;") && shown(&h).contains("= led;"));
    click(&mut h, "Undo");
    assert_eq!(shown(&h), SKETCH);
    // Escape closes the bar and gives the keys back to the code.
    focus(&mut h, "Text to find");
    key(&mut h, NONE, Key::Escape);
    assert!(h.query_by_label("Replace all").is_none());
    text(&mut h, "#");
    assert!(shown(&h).contains('#'));
}

#[test]
fn page_down_and_up_move_by_what_is_seen() {
    let dir = folder("page", "blink/blink.ino");
    std::fs::write(dir.join("blink/blink.ino"), "int a;\n".repeat(200)).unwrap();
    let mut h = window(&dir);
    click(&mut h, "Code");
    let line = |h: &Harness<'_, SimfApp>| {
        let at = h.state().code_selection().unwrap().end;
        shown(h)[..at].matches('\n').count()
    };
    key(&mut h, NONE, Key::ArrowRight);
    key(&mut h, NONE, Key::PageDown);
    let page = line(&h);
    assert!((10..40).contains(&page), "{page}");
    key(&mut h, NONE, Key::PageDown);
    assert_eq!(line(&h), 2 * page);
    key(&mut h, NONE, Key::PageUp);
    // The column stays.
    assert_eq!(h.state().code_selection(), Some(7 * page + 1..7 * page + 1));
    for _ in 0..20 {
        key(&mut h, NONE, Key::PageUp);
    }
    assert_eq!(h.state().code_selection(), Some(1..1));
}

#[test]
fn the_drawer_leaves_room_for_the_code() {
    let (mut h, _) = code("room");
    h.state_mut().show_drawer(simf_gui::Drawer::Serial);
    h.run();
    let code = h.get_by_label("Code of blink.ino").rect().top();
    let drawer = h.get_by_label("Netlist").rect().top();
    assert!(drawer - code > 768.0 / 2.0, "{code} to {drawer}");
}

#[test]
fn go_to_a_line() {
    let (mut h, _) = code("goto");
    key(&mut h, CTRL, Key::G);
    text(&mut h, "6");
    key(&mut h, NONE, Key::Enter);
    h.get_by_label("Line 6, column 1");
    text(&mut h, "x");
    assert!(shown(&h).contains("\nxvoid loop"));
}

#[test]
fn leaving_asks_about_code_by_name() {
    let (mut h, dir) = code("leave");
    text(&mut h, "x");
    let ask = |h: &mut Harness<'_, SimfApp>, what: &str| {
        h.get_by_label_contains(what);
        click(h, "Cancel");
        assert!(h.query_by_label_contains("Save the changes").is_none());
        assert_eq!(h.state().unsaved_code(), ["blink.ino"]);
    };
    // Code alone; every way out; from either tab.
    key(&mut h, CTRL, Key::N);
    ask(&mut h, "Save the changes to blink.ino?");
    key(&mut h, CTRL, Key::O);
    ask(&mut h, "Save the changes to blink.ino?");
    click(&mut h, "Circuit");
    for item in ["New", "Quit"] {
        click(&mut h, "File");
        click(&mut h, item);
        ask(&mut h, "Save the changes to blink.ino?");
    }
    // With the schematic, and another file.
    h.state_mut().document_mut().change("wire", |s| {
        s.add_wire(Point::new(30, 0), Point::new(31, 0));
    });
    click(&mut h, "Code");
    click(&mut h, "pins.h");
    focus(&mut h, "Code of pins.h");
    text(&mut h, "y");
    key(&mut h, CTRL, Key::N);
    h.get_by_label_contains("Save the changes to sheet.simf, blink.ino and pins.h?");
    // Save saves them all and goes on.
    click(&mut h, "Save");
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
    assert!(read("blink/blink.ino").starts_with('x'));
    assert!(read("blink/pins.h").starts_with('y'));
    assert!(read("sheet.simf").contains("[[wire]]"));
    assert!(h.state().document().schematic().is_empty());
    assert!(!h.state().code_shown() && h.state().unsaved_code().is_empty());
}

#[test]
fn dont_save_drops_the_code() {
    let (mut h, dir) = code("drop");
    text(&mut h, "x");
    key(&mut h, CTRL, Key::N);
    click(&mut h, "Don't save");
    assert!(h.state().document().schematic().is_empty());
    assert!(h.state().unsaved_code().is_empty());
    let kept = std::fs::read_to_string(dir.join("blink/blink.ino")).unwrap();
    assert_eq!(kept, SKETCH);
}

#[test]
fn a_file_changed_by_another_program() {
    let (mut h, dir) = code("disk");
    let path = dir.join("blink/blink.ino");
    // Nothing to lose here: taken.
    elsewhere(&path, b"int a;\n", 10);
    h.state_mut().check_code();
    h.run();
    assert_eq!(shown(&h), "int a;\n");
    assert!(h.query_by_label("Keep mine").is_none());

    // Something to lose: asked.
    text(&mut h, "x");
    elsewhere(&path, b"int b;\n", 20);
    h.state_mut().check_code();
    h.run();
    h.get_by_label_contains("Another program changed blink.ino");
    // A save does not go over it.
    let mine = shown(&h);
    key(&mut h, CTRL, Key::S);
    assert_eq!(std::fs::read(&path).unwrap(), b"int b;\n");
    assert_eq!(shown(&h), mine);
    click(&mut h, "Keep mine");
    assert!(h.query_by_label("Keep mine").is_none());
    assert_eq!(shown(&h), mine);
    key(&mut h, CTRL, Key::S);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), mine);

    focus(&mut h, "Code of blink.ino");
    text(&mut h, "z");
    elsewhere(&path, b"int c;\n", 30);
    h.state_mut().check_code();
    h.run();
    click(&mut h, "Reload");
    assert_eq!(shown(&h), "int c;\n");
    assert!(h.state().unsaved_code().is_empty());
}

#[test]
fn leaving_does_not_write_over_another_programs_change() {
    let (mut h, dir) = code("leave-disk");
    let path = dir.join("blink/blink.ino");
    text(&mut h, "x");
    click(&mut h, "pins.h");
    click(&mut h, "Circuit");
    elsewhere(&path, b"int b;\n", 10);
    key(&mut h, CTRL, Key::N);
    click(&mut h, "Save");
    // Not left: the file is shown, with the question about it.
    assert_eq!(std::fs::read(&path).unwrap(), b"int b;\n");
    assert!(h.state().code_shown());
    assert_eq!(shown(&h), format!("x{SKETCH}"));
    h.get_by_label("Keep mine");
}

#[test]
fn a_file_deleted_with_changes_stays_until_answered() {
    let (mut h, dir) = code("deleted");
    click(&mut h, "pins.h");
    focus(&mut h, "Code of pins.h");
    text(&mut h, "x");
    std::fs::remove_file(dir.join("blink/pins.h")).unwrap();
    h.state_mut().check_code();
    h.run();
    h.get_by_label_contains("Another program deleted pins.h");
    assert!(shown(&h).starts_with('x'));
    click(&mut h, "Discard");
    assert_eq!(shown(&h), SKETCH);
    assert!(h.query_by_label_contains("pins.h").is_none());
}

#[test]
fn code_is_edited_during_a_live_run_and_a_save_restarts_it() {
    let dir = folder("live", "fw.hex");
    let hex = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/sketches/echo/echo.hex");
    std::fs::copy(hex, dir.join("fw.hex")).unwrap();
    let mut app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
    let clock = Arc::new(ManualClock::new());
    app.set_live_clock(clock);
    let mut h = harness(app);
    h.state_mut().play();
    until(&mut h, "running", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    // A run is going on with built firmware; the sheet then names the sketch, so that no
    // compiler is needed to have a run and a sketch.
    h.state_mut().document_mut().change("sketch", |s| {
        let part = &mut s.parts[0];
        part.parameters
            .insert("firmware".into(), "blink/blink.ino".into());
    });
    h.state_mut().check_firmware();
    h.step();
    h.get_by_label("Code").click();
    h.run_steps(2);
    h.get_by_label("Code of blink.ino").focus();
    h.run_steps(2);
    h.event(Event::Text("x".into()));
    h.run_steps(2);
    assert_eq!(shown(&h), format!("x{SKETCH}"));
    // Escape first leaves the code; the run goes on.
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(h.state().is_live());
    h.key_press_modifiers(CTRL, Key::S);
    h.run_steps(1);
    assert_eq!(
        h.state().status().unwrap(),
        "blink.ino changed: rebuilt, run restarted"
    );
    // The next Escape stops it.
    h.key_press(Key::Escape);
    h.run_steps(2);
    until(&mut h, "stopped", |app| !app.is_live());
}

#[test]
fn f5_plays_with_the_cursor_in_the_code() {
    let dir = folder("f5", "blink/blink.ino");
    let mut h = window(&dir);
    click(&mut h, "Code");
    focus(&mut h, "Code of blink.ino");
    h.key_press(Key::F5);
    h.step();
    assert!(h.state().is_live() || !h.state().problems().is_empty());
}

#[test]
fn the_sheets_keys_do_not_act_behind_the_code() {
    let dir = folder("sheet-keys", "blink/blink.ino");
    let mut h = window(&dir);
    let id = h.state().document().schematic().parts[0].id;
    h.state_mut().document_mut().select([id]);
    h.run();
    let revision = h.state().document().revision();
    click(&mut h, "Code");
    // Out of the code: nothing has the keys.
    key(&mut h, NONE, Key::Escape);
    for k in [Key::R, Key::M, Key::Delete, Key::Backspace] {
        key(&mut h, NONE, k);
    }
    key(&mut h, CTRL, Key::A);
    h.event(Event::Cut);
    h.run();
    assert_eq!(h.state().document().revision(), revision);
    assert_eq!(h.state().document().schematic().parts.len(), 1);
    assert_eq!(shown(&h), SKETCH);
}

#[test]
fn what_cannot_be_edited_here_says_why() {
    let dir = folder("latin", "blink/blink.ino");
    std::fs::write(dir.join("blink/blink.ino"), b"// caf\xE9\n").unwrap();
    let mut h = window(&dir);
    click(&mut h, "Code");
    h.get_by_label("`blink.ino` is not UTF-8 text: Open outside edits it");
    assert!(h.state().code_text().is_none());
    // The others still open.
    click(&mut h, "pins.h");
    assert_eq!(shown(&h), "#define LED 9\n");
}

#[test]
fn a_long_file_has_no_colours_and_says_so() {
    let dir = folder("long", "blink/blink.ino");
    std::fs::write(dir.join("blink/blink.ino"), "int a;\n".repeat(5_001)).unwrap();
    let mut h = window(&dir);
    click(&mut h, "Code");
    h.get_by_label_contains("more than 5,000 lines");
    click(&mut h, "pins.h");
    assert!(h.query_by_label_contains("more than 5,000 lines").is_none());
}

#[test]
fn a_file_is_added_to_the_program() {
    let (mut h, dir) = code("add");
    click(&mut h, "Add a file");
    text(&mut h, "pins.h");
    key(&mut h, NONE, Key::Enter);
    h.get_by_label("`pins.h` is already there");
    for bad in ["../x.h", "a/b.h", "x.txt", ""] {
        focus(&mut h, "Its name");
        key(&mut h, CTRL, Key::A);
        key(&mut h, NONE, Key::Delete);
        text(&mut h, bad);
        click(&mut h, "Add");
        assert!(h.query_by_label("Its name").is_some(), "{bad}");
    }
    focus(&mut h, "Its name");
    text(&mut h, "smooth.h");
    click(&mut h, "Add");
    assert!(dir.join("blink/smooth.h").is_file());
    assert!(!dir.join("x.h").exists());
    h.get_by_label("smooth.h");
    assert_eq!(shown(&h), "");
    // It has the keys.
    text(&mut h, "x");
    assert_eq!(shown(&h), "x");
}

#[test]
fn a_cargo_projects_files() {
    let dir = folder("cargo", "fw");
    let sheet = std::fs::read_to_string(dir.join("sheet.simf")).unwrap();
    std::fs::write(
        dir.join("sheet.simf"),
        sheet
            .replace("arduino_uno", "esp32c3_devkit")
            .replace(", board = \"none:none:none\", lfuse = \"0xDF\"", ""),
    )
    .unwrap();
    for (file, text) in [
        ("fw/Cargo.toml", "[package]\nname = \"fw\"\n"),
        ("fw/Cargo.lock", "version = 4\n"),
        ("fw/src/main.rs", "fn main() {}\n"),
        ("fw/src/bin/other.rs", "fn main() { }\n"),
        ("Cargo.toml", "[workspace]\nmembers = [\"fw\"]\n"),
    ] {
        std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        std::fs::write(dir.join(file), text).unwrap();
    }
    let mut h = window(&dir);
    click(&mut h, "Code");
    assert_eq!(shown(&h), "fn main() {}\n");
    click(&mut h, "src/bin/other.rs");
    assert_eq!(shown(&h), "fn main() { }\n");
    // Its own manifest, not the workspace's; the lock is cargo's to write.
    click(&mut h, "Cargo.toml");
    assert_eq!(shown(&h), "[package]\nname = \"fw\"\n");
    assert!(h.query_by_label("Cargo.lock").is_none());
}

#[test]
fn unsaved_code_stays_in_sight_when_the_sheet_no_longer_names_it() {
    let (mut h, _) = code("orphan");
    text(&mut h, "x");
    let id = h.state().document().schematic().parts[0].id;
    h.state_mut().document_mut().change("no part", |s| {
        s.parts.retain(|p| p.id != id);
    });
    h.run();
    assert_eq!(shown(&h), format!("x{SKETCH}"));
    assert_eq!(h.state().unsaved_code(), ["blink.ino"]);
}

#[test]
fn a_message_about_a_part_shows_the_sheet() {
    let dir = folder("message", "blink/blink.ino");
    let sheet = std::fs::read_to_string(dir.join("sheet.simf")).unwrap();
    std::fs::write(
        dir.join("sheet.simf"),
        sheet + "\n[[part]]\nname = \"R1\"\nelement = \"R\"\nat = [30, 0]\nvalue = \"abc\"\n",
    )
    .unwrap();
    let mut h = window(&dir);
    click(&mut h, "Code");
    let messages = h.state().messages();
    let k = messages.iter().position(|m| m.can_show()).unwrap();
    h.state_mut().show_message(k);
    h.run();
    assert!(!h.state().code_shown());
}

// ---------------------------------------------------------------------------------
// Errors at their lines
// ---------------------------------------------------------------------------------

const MAIN: &str = "mod sensor;\n\nfn main() {\n    sensor::read();\n}\n";

/// A DevKit on `sheet.simf` whose firmware is the Rust project `fw`, for this machine (no
/// crates to download), which uses the library `dep` beside it.
fn project(test: &str) -> PathBuf {
    let dir = folder(test, "fw");
    let sheet = std::fs::read_to_string(dir.join("sheet.simf"))
        .unwrap()
        .replace("\"arduino_uno\"", "\"esp32c3_devkit\"")
        .replace(", board = \"none:none:none\", lfuse = \"0xDF\"", "");
    std::fs::write(dir.join("sheet.simf"), sheet).unwrap();
    for (file, text) in [
        (
            "fw/Cargo.toml",
            "[package]\nname = \"fw\"\nedition = \"2024\"\n\n[workspace]\n\n\
             [dependencies]\ndep = { path = \"../dep\" }\n",
        ),
        ("fw/src/main.rs", MAIN),
        ("fw/src/sensor.rs", "pub fn read() {\n    dep::read();\n}\n"),
        (
            "dep/Cargo.toml",
            "[package]\nname = \"dep\"\nedition = \"2024\"\n",
        ),
        ("dep/src/lib.rs", "pub fn read() {}\n"),
    ] {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

/// [`project`] with a second board, `Second`, that runs the same program.
fn two_boards(test: &str) -> PathBuf {
    let dir = project(test);
    let sheet = std::fs::read_to_string(dir.join("sheet.simf")).unwrap();
    let part = sheet.split("[[part]]").nth(1).unwrap();
    let part = part.split("[[ground]]").next().unwrap();
    let second = part.replace("Uno1", "Second").replace("[0, 0]", "[40, 0]");
    std::fs::write(
        dir.join("sheet.simf"),
        sheet.replace("[[ground]]", &format!("[[part]]{second}[[ground]]")),
    )
    .unwrap();
    dir
}

/// Runs the circuit until its build has failed.
fn fails(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().play();
    until(h, "the build fails", |app| !app.is_live());
    h.run();
}

/// Clicks Show on the message that has `what`.
fn show(h: &mut Harness<'_, SimfApp>, what: &str) {
    let messages = h.state().messages();
    let found = |text: &str| text.contains(what);
    let k = messages.iter().position(|m| found(&m.text));
    let k = k.unwrap_or_else(|| panic!("no {what} in {messages:#?}"));
    h.state_mut().show_message(k);
    h.run();
}

#[test]
fn a_build_error_is_shown_at_its_line_and_moves_with_it() {
    let dir = project("error");
    let sensor = "pub fn read() {\n    dep::read();\n    let ñ = 1; missing();\n}\n";
    std::fs::write(dir.join("fw/src/sensor.rs"), sensor).unwrap();
    let mut h = window(&dir);
    fails(&mut h);
    // From the sheet: the file opens at the place, though it was never open.
    assert!(!h.state().code_shown());
    show(&mut h, "cannot find function `missing`");
    assert!(h.state().code_shown());
    assert_eq!(shown(&h), sensor);
    h.get_by_label("Line 3, column 16");
    let said = "cannot find function `missing` in this scope";
    assert_eq!(h.state().code_marks(), [(3, said.to_string())]);
    h.get_by_label(said);

    // A line typed above it: the mark goes down with its text, and Show too.
    key(&mut h, Modifiers::CTRL | CTRL, Key::Home);
    text(&mut h, "// x");
    key(&mut h, NONE, Key::Enter);
    assert_eq!(h.state().code_marks(), [(4, said.to_string())]);
    click(&mut h, "src/main.rs");
    assert!(h.state().code_marks().is_empty());
    show(&mut h, "cannot find function `missing`");
    h.get_by_label("Line 4, column 16");

    // The next build starts without marks, and says what is wrong now.
    key(&mut h, Modifiers::CTRL | CTRL, Key::Home);
    text(&mut h, "wrong!();\n");
    h.state_mut().play();
    h.step();
    assert!(h.state().is_live());
    assert!(h.state().code_marks().is_empty());
    until(&mut h, "the build fails", |app| !app.is_live());
    h.run();
    let marks = h.state().code_marks();
    assert_eq!(marks[0].0, 1, "{marks:?}");
    assert!(marks[0].1.contains("wrong"), "{marks:?}");
}

#[test]
fn an_error_in_a_library_opens_its_file_while_it_is_looked_at() {
    let dir = project("library");
    std::fs::write(dir.join("dep/src/lib.rs"), "\npub fn read() -> u8 {}\n").unwrap();
    let mut h = window(&dir);
    fails(&mut h);
    show(&mut h, "mismatched types");
    assert_eq!(shown(&h), "\npub fn read() -> u8 {}\n");
    assert_eq!(h.state().code_marks()[0].0, 2);
    h.get_by_label("lib.rs");
    // Put right here, it is saved by the run that builds it.
    key(&mut h, CTRL, Key::A);
    text(&mut h, "pub fn read() -> u8 { 1 }\n");
    fails(&mut h);
    let lib = std::fs::read_to_string(dir.join("dep/src/lib.rs")).unwrap();
    assert_eq!(lib, "pub fn read() -> u8 { 1 }\n");
    assert!(h.state().code_marks().is_empty());
    // Its tab goes when another is chosen.
    click(&mut h, "src/main.rs");
    assert_eq!(shown(&h), MAIN);
    assert!(h.query_by_label("lib.rs").is_none());
}

#[test]
fn a_library_put_right_is_saved_by_the_run_with_another_file_shown() {
    let dir = project("library-left");
    let lib = dir.join("dep/src/lib.rs");
    std::fs::write(&lib, "pub fn read() -> u8 {}\n").unwrap();
    let mut h = window(&dir);
    fails(&mut h);
    show(&mut h, "mismatched types");
    key(&mut h, CTRL, Key::A);
    text(&mut h, "pub fn read() -> u8 { 1 }\n");
    click(&mut h, "src/main.rs");
    fails(&mut h);
    let saved = std::fs::read_to_string(&lib).unwrap();
    assert_eq!(saved, "pub fn read() -> u8 { 1 }\n");
    assert!(h.state().code_marks().is_empty());
}

#[test]
fn an_error_is_marked_where_its_line_went_during_the_build() {
    // A build in the background, then a run's.
    for (test, play) in [("typed-on", false), ("typed-on-play", true)] {
        let dir = project(test);
        let mut h = window(&dir);
        click(&mut h, "Code");
        h.state_mut().check_firmware();
        focus(&mut h, "Code of main.rs");
        text(&mut h, "wrong!();\n");
        if play {
            h.state_mut().play();
            assert!(h.state().is_live());
        } else {
            key(&mut h, CTRL, Key::S);
            assert!(h.state().is_building());
        }
        // At two places, both above it or below it.
        key(&mut h, CTRL | Modifiers::CTRL, Key::End);
        text(&mut h, "// below\n");
        key(&mut h, CTRL | Modifiers::CTRL, Key::Home);
        text(&mut h, "// a\n// b\n");
        until(&mut h, "it is built", |app| {
            !app.is_building() && !app.is_live()
        });
        h.run();
        assert_eq!(h.state().code_marks()[0].0, 3);
        show(&mut h, "wrong");
        h.get_by_label("Line 3, column 1");
    }
}

#[test]
fn an_error_is_shown_in_the_program_of_its_own_board() {
    // Two boards with the same program: each has its build, and its errors.
    let dir = two_boards("two");
    let mut h = window(&dir);
    click(&mut h, "Code");
    h.get_by_value("Uno1 ESP32-C3 DevKit");
    h.state_mut().check_firmware();
    focus(&mut h, "Code of main.rs");
    text(&mut h, "wrong!();\n");
    key(&mut h, CTRL, Key::S);
    until(&mut h, "both are built", |app| !app.is_building());
    h.run();
    let messages = h.state().messages();
    let of = |name: &str| {
        let heading = |m: &str| m.contains(&format!("part `{name}`"));
        messages.iter().position(|m| heading(&m.text)).expect(name)
    };
    let (first, second) = (of("Uno1"), of("Second"));
    let wrong = (second..messages.len()).find(|&k| messages[k].text.contains("wrong"));
    assert!(first < second);
    h.state_mut().show_message(wrong.unwrap());
    h.run();
    h.get_by_value("Second ESP32-C3 DevKit");
    h.get_by_label("Line 1, column 1");
    // Said by both, it stands beside the line once.
    assert_eq!(h.state().code_marks().len(), 1);
}

#[test]
fn the_serial_monitor_below_the_code_has_room_for_its_text() {
    // Two boards side by side, each with a row for its ports: on a laptop's window (at
    // 125 %) and on a desktop's.
    let dir = two_boards("serial-room");
    for size in [Vec2::new(1092.0, 590.0), Vec2::new(1536.0, 820.0)] {
        let app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
        let mut h = Harness::builder()
            .with_size(size)
            .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
        h.run();
        click(&mut h, "Code");
        h.state_mut().show_drawer(simf_gui::Drawer::Serial);
        h.run();
        let rect = |label| h.get_all_by_label(label).next().unwrap().rect();
        // A button's height more in a run, whose line has Send.
        let room = rect("Press Play to type").top() - rect("Clear").bottom();
        assert!(room >= 66.0, "{room} points for the text at {size}");
        let code = h.get_by_label("Code of main.rs").rect();
        let left = rect("Serial monitor (2)").top() - code.top();
        assert!(
            left >= size.y * 0.25,
            "{left} points for the code at {size}"
        );
    }
}

#[test]
fn play_takes_over_a_build_in_the_background() {
    let dir = project("over");
    let mut h = window(&dir);
    click(&mut h, "Code");
    h.state_mut().check_firmware();
    focus(&mut h, "Code of main.rs");
    text(&mut h, " ");
    key(&mut h, CTRL, Key::S);
    assert!(h.state().is_building());
    h.state_mut().play();
    assert!(h.state().is_live());
    assert!(
        !h.state().is_building(),
        "the run says how its own build went"
    );
}

/// Whether arduino-cli is here; without it a test that needs it is skipped (it fails with
/// SIMF_REQUIRE_ARDUINO_CLI set).
fn arduino_cli() -> bool {
    let found = simf_netlist::arduino::Lookup::system(None).find().is_ok();
    if !found {
        assert!(
            std::env::var_os("SIMF_REQUIRE_ARDUINO_CLI").is_none(),
            "SIMF_REQUIRE_ARDUINO_CLI is set, but arduino-cli is not installed"
        );
        eprintln!("skipped: arduino-cli is not installed");
    }
    found
}

/// `folder`, its Uno built for the real board.
fn uno(test: &str) -> PathBuf {
    let dir = folder(test, "blink/blink.ino");
    let sheet = std::fs::read_to_string(dir.join("sheet.simf")).unwrap();
    let sheet = sheet.replace("none:none:none", "arduino:avr:uno");
    std::fs::write(dir.join("sheet.simf"), sheet).unwrap();
    dir
}

#[test]
fn an_error_in_a_sketch_and_in_its_header_is_marked() {
    if !arduino_cli() {
        return;
    }
    let dir = uno("sketch");
    let ino = "#include \"pins.h\"\nvoid setup() {\n  pinMode(LED, OUTPUT)\n}\nvoid loop() {}\n";
    std::fs::write(dir.join("blink/blink.ino"), ino).unwrap();
    std::fs::write(
        dir.join("blink/pins.h"),
        "#define LED 9\nint x = missing;\n",
    )
    .unwrap();
    let mut h = window(&dir);
    fails(&mut h);
    // The file's name is enough in Messages.
    show(&mut h, "error: blink.ino:4:1: error: expected ';'");
    assert_eq!(shown(&h), ino);
    h.get_by_label("Line 4, column 1");
    let marks = h.state().code_marks();
    assert_eq!(marks, [(4, "expected ';' before '}' token".to_string())]);
    // So it is where the compiler only says what it was in.
    let messages = h.state().messages();
    let context = messages.iter().find(|m| m.text.contains("In function"));
    assert_eq!(
        context.expect("in setup()").text,
        "error: blink.ino: In function 'void setup()':"
    );
    show(&mut h, "error: pins.h:2:9: error: 'missing'");
    assert_eq!(shown(&h), "#define LED 9\nint x = missing;\n");
    h.get_by_label("Line 2, column 9");
}

// ---------------------------------------------------------------------------------
// Play with unsaved code
// ---------------------------------------------------------------------------------

#[test]
fn every_way_of_starting_a_run_saves_the_code_and_builds_it_once() {
    type Start = fn(&mut Harness<'static, SimfApp>);
    let ways: [(&str, Start); 4] = [
        ("play", |h| key(h, NONE, Key::F5)),
        ("button", |h| click(h, "Play")),
        ("run", |h| h.state_mut().run()),
        ("for", |h| h.state_mut().run_for(1e-3)),
    ];
    for (way, start) in ways {
        let (mut h, dir) = code(&format!("start-{way}"));
        // The files have been looked at once: a change is a change from then on.
        h.state_mut().check_firmware();
        text(&mut h, "x");
        click(&mut h, "pins.h");
        focus(&mut h, "Code of pins.h");
        text(&mut h, "y");
        start(&mut h);
        let read = |file: &str| std::fs::read_to_string(dir.join("blink").join(file)).unwrap();
        assert_eq!(read("blink.ino"), format!("x{SKETCH}"), "{way}");
        assert_eq!(read("pins.h"), "y#define LED 9\n", "{way}");
        assert!(h.state().unsaved_code().is_empty(), "{way}");
        // The save starts no other build: neither a restart, nor one in the background.
        let quiet = |h: &mut Harness<'_, SimfApp>| {
            h.state_mut().check_firmware();
            let said = h.state().status().unwrap_or_default().to_string();
            assert!(!said.contains("changed"), "{way}: {said}");
            assert!(!h.state().is_building(), "{way}");
        };
        quiet(&mut h);
        until(&mut h, "the run ends", |app| {
            !app.is_live() && !app.is_running()
        });
        quiet(&mut h);
    }
}

#[test]
fn a_run_does_not_start_on_code_another_program_changed() {
    let (mut h, dir) = code("start-conflict");
    text(&mut h, "x");
    click(&mut h, "Circuit");
    elsewhere(&dir.join("blink/blink.ino"), b"theirs", 10);
    h.state_mut().play();
    // Read at once: the look at the files once a second has its own to say.
    let said = h.state().status().unwrap();
    assert!(said.contains("another program changed it"), "{said}");
    h.run();
    assert!(!h.state().is_live());
    assert!(h.state().code_shown());
    h.get_by_label("Keep mine");
}

#[test]
fn a_restart_leaves_what_is_being_typed() {
    if !arduino_cli() {
        return;
    }
    let dir = uno("restart");
    let mut app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
    app.set_live_clock(Arc::new(ManualClock::new()));
    let mut h = harness(app);
    click(&mut h, "Code");
    h.state_mut().play();
    until(&mut h, "running", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    focus(&mut h, "Code of blink.ino");
    text(&mut h, "half a wor");
    elsewhere(&dir.join("blink/pins.h"), b"#define LED 8\n", 10);
    h.state_mut().check_firmware();
    assert!(h.state().is_live());
    let said = h.state().status().unwrap();
    assert_eq!(said, "pins.h changed: rebuilt, run restarted");
    let saved = std::fs::read_to_string(dir.join("blink/blink.ino")).unwrap();
    assert_eq!(saved, SKETCH);
    assert_eq!(h.state().unsaved_code(), ["blink.ino"]);
}

// ---------------------------------------------------------------------------------
// New programs
// ---------------------------------------------------------------------------------

/// The window with the one part of `dir`'s sheet selected.
fn selected(dir: &Path) -> Harness<'static, SimfApp> {
    let mut h = window(dir);
    let id = h.state().document().schematic().parts[0].id;
    h.state_mut().document_mut().select([id]);
    h.run();
    h
}

fn firmware(h: &Harness<'_, SimfApp>) -> String {
    let part = &h.state().document().schematic().parts[0];
    part.parameters.get("firmware").cloned().unwrap_or_default()
}

#[test]
fn a_new_sketch_is_made_beside_the_schematic_and_opened() {
    // `blink` is there already.
    let dir = folder("new", "fw.hex");
    let mut h = selected(&dir);
    click(&mut h, "New…");
    h.get_by_label("New program for Uno1");
    // A name no folder has is ready, all selected: typing replaces it.
    let made = Path::new("blink2").join("blink2.ino");
    h.get_by_label_contains(&format!("Creates {} in", made.display()));
    text(&mut h, "blink");
    click(&mut h, "Create and edit");
    h.get_by_label("`blink` is already there: choose another name");
    let ino = dir.join("blink/blink.ino");
    assert_eq!(std::fs::read_to_string(&ino).unwrap(), SKETCH);
    assert_eq!(firmware(&h), "fw.hex");
    text(&mut h, "knob");
    // The sheet's keys do nothing behind the question.
    key(&mut h, CTRL, Key::N);
    h.get_by_label("New program for Uno1");
    key(&mut h, NONE, Key::Enter);
    let name = firmware(&h);
    assert_eq!(name, "knob/knob.ino");
    assert!(h.state().code_shown());
    assert_eq!(shown(&h), "void setup() {\n\n}\n\nvoid loop() {\n\n}\n");
    assert_eq!(std::fs::read_to_string(dir.join(&name)).unwrap(), shown(&h));
    // One step to take back; the files stay.
    click(&mut h, "Circuit");
    key(&mut h, CTRL, Key::Z);
    assert_eq!(firmware(&h), "fw.hex");
    assert!(dir.join(&name).is_file());
    // Cancel makes nothing.
    click(&mut h, "New…");
    click(&mut h, "Cancel");
    assert_eq!(firmware(&h), "fw.hex");
    assert!(!dir.join("blink2").exists());
}

#[test]
fn a_new_program_of_a_c3_is_a_rust_project() {
    let dir = project("new-c3");
    let mut h = selected(&dir);
    click(&mut h, "New…");
    text(&mut h, "radio");
    click(&mut h, "Create and edit");
    assert_eq!(firmware(&h), "radio");
    assert!(shown(&h).contains("async fn main"));
    h.get_by_label("Cargo.toml");
}

#[test]
fn a_new_program_of_a_c3_may_be_a_sketch() {
    let dir = project("new-c3-sketch");
    let mut h = selected(&dir);
    click(&mut h, "New…");
    click(&mut h, "Arduino sketch");
    text(&mut h, "radio");
    click(&mut h, "Create and edit");
    assert_eq!(firmware(&h), "radio/radio.ino");
    assert_eq!(shown(&h), "void setup() {\n\n}\n\nvoid loop() {\n\n}\n");
}
