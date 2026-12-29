//! Help › Keyboard shortcuts tells the truth: the keys in the list do what it says (a few
//! are tried in other files, named where they are left out here), and every key the
//! window's code takes is in the list, in a group of the place the code is for.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, OutputCommand, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::run::{ManualClock, State};
use simf_gui::{Drawer, KEYS, SimfApp};
use simf_schematic::{Document, Point};

/// The keys of the group `place`, one by one, each with what the list says of it.
fn listed(place: &str) -> Vec<(&'static str, &'static str)> {
    let group = KEYS.iter().find(|g| g.place == place);
    let group = group.unwrap_or_else(|| panic!("no group {place}"));
    group
        .keys
        .iter()
        .flat_map(|(keys, what)| keys.split(", ").map(move |key| (key, *what)))
        .collect()
}

/// `Ctrl+Shift+Z`, pressed.
fn press(h: &mut Harness<'_, SimfApp>, key: &str) {
    let (modifiers, name) = match key.rsplit_once('+') {
        // `Ctrl++` ends in the key +.
        Some((_, "")) => (key.trim_end_matches("++"), "+"),
        Some((modifiers, name)) => (modifiers, name),
        None => ("", key),
    };
    let mut held = Modifiers::NONE;
    for modifier in modifiers.split('+').filter(|m| !m.is_empty()) {
        held |= match modifier {
            "Ctrl" => Modifiers::COMMAND | Modifiers::CTRL,
            "Shift" => Modifiers::SHIFT,
            other => panic!("what is {other}?"),
        };
    }
    let name = match name {
        "Esc" => "Escape",
        "Del" => "Delete",
        "Page Up" => "PageUp",
        "Page Down" => "PageDown",
        name => name,
    };
    let key = Key::from_name(name).unwrap_or_else(|| panic!("no key {name}"));
    h.key_press_modifiers(held, key);
    h.run_steps(6);
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1366.0, 860.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("keys-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SHEET: &str = "format = 1\n[simulation]\ncommand = \".tran 0 1m\"\n\
    [[part]]\nname = \"R1\"\nelement = \"R\"\nat = [4, 0]\nvalue = \"1k\"\n\
    [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [-6, 0]\nvalue = \"5\"\n";

/// A window on a small circuit in the folder `name`, the pointer on its sheet.
fn sheet(name: &str) -> Harness<'static, SimfApp> {
    on_sheet(name, SHEET)
}

/// The same on a circuit that runs.
fn runs(name: &str) -> Harness<'static, SimfApp> {
    on_sheet(
        name,
        include_str!("../../../examples/schematics/rc_filter.simf"),
    )
}

fn on_sheet(name: &str, text: &str) -> Harness<'static, SimfApp> {
    let path = folder(name).join("sheet.simf");
    std::fs::write(&path, text).unwrap();
    let mut h = harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()));
    let middle = h.state().canvas_rect().unwrap().center();
    h.hover_at(middle);
    h.run();
    h
}

fn click_at(h: &mut Harness<'_, SimfApp>, pos: Pos2) {
    h.hover_at(pos);
    h.run();
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    h.run();
}

/// Draws frames until `ok` holds.
fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
}

fn parts(h: &Harness<'_, SimfApp>) -> usize {
    h.state().document().schematic().parts.len()
}

#[test]
fn the_keys_that_work_anywhere() {
    for (key, what) in listed("Anywhere") {
        let mut h = runs("anywhere");
        // Changed, so that New and Open ask before they go on (Open… itself is the
        // system's window, which no test may open).
        h.state_mut().document_mut().change("wire", |s| {
            s.add_wire(Point::new(30, 0), Point::new(31, 0));
        });
        h.run();
        let size = |h: &Harness<'_, SimfApp>| h.state().appearance().settings().size;
        match (key, what) {
            ("Ctrl+N" | "Ctrl+O", "New circuit" | "Open a file") => {
                press(&mut h, key);
                assert!(h.query_by_label("Don't save").is_some(), "{key}");
                if key == "Ctrl+N" {
                    h.get_by_label("Don't save").click();
                    h.run();
                    assert_eq!(parts(&h), 0);
                }
            }
            ("Ctrl+,", "Appearance") => {
                press(&mut h, key);
                assert!(h.state().appearance_open());
            }
            ("Ctrl++", "Interface size") => {
                press(&mut h, key);
                assert!(size(&h) > 1.0);
            }
            ("Ctrl+-", "Interface size") => {
                press(&mut h, key);
                assert!(size(&h) < 1.0);
            }
            ("Ctrl+0", "Interface size") => {
                h.state_mut().appearance_mut().set_size(1.5);
                h.run();
                press(&mut h, key);
                assert_eq!(size(&h), 1.0);
            }
            ("F1", "This list") => {
                press(&mut h, key);
                assert!(h.query_by_label("Keyboard shortcuts").is_some());
            }
            ("Enter" | "Esc", "In a dialog: its main button, Cancel") => {
                h.state_mut().open_run_for();
                h.run();
                h.state_mut().run_for_dialog_mut().unwrap().text = "2m".into();
                press(&mut h, key);
                assert!(h.state_mut().run_for_dialog_mut().is_none(), "{key}");
                h.state_mut().wait_for_run();
                let ran = h.state().waves().is_some();
                assert_eq!(ran, key == "Enter", "{key}: {:?}", h.state().status());
            }
            ("Enter" | "Esc", "In a field: enter what is typed, drop it") => {
                let at = h.state().screen_point(Point::new(6, -4)).unwrap();
                click_at(&mut h, at);
                let field = h.query_all_by_value("1k").next().unwrap().rect().center();
                click_at(&mut h, field);
                press(&mut h, "Ctrl+A");
                h.event(Event::Text("2k".into()));
                h.run();
                press(&mut h, key);
                let r1 = &h.state().document().schematic().parts;
                let r1 = r1.iter().find(|p| p.name == "R1").unwrap();
                let value = if key == "Enter" { "2k" } else { "1k" };
                assert_eq!(r1.value, value, "{key}");
            }
            other => panic!("nothing here tries {other:?}"),
        }
    }
}

#[test]
fn the_keys_of_a_file() {
    for (key, what) in listed("With a file open") {
        match (key, what) {
            ("Ctrl+S", "Save") => {
                let mut h = sheet("save");
                h.state_mut().document_mut().change("wire", |s| {
                    s.add_wire(Point::new(30, 0), Point::new(31, 0));
                });
                h.run();
                press(&mut h, key);
                let path = h.state().document().path().unwrap();
                assert!(std::fs::read_to_string(path).unwrap().contains("[[wire]]"));
            }
            // The system's window, which no test may open: the menu's Save as… calls the
            // same function.
            ("Ctrl+Shift+S", "Save as") => {}
            other => panic!("nothing here tries {other:?}"),
        }
    }
}

#[test]
fn the_keys_of_a_run() {
    let mut h = runs("run");
    h.state_mut().set_live_clock(Arc::new(ManualClock::new()));
    // In the order of the list: Play, Pause and resume, Stop.
    for (key, what) in listed("Running") {
        match (key, what) {
            ("F5", "Play") => {
                press(&mut h, key);
                assert!(h.state().is_live());
                // Pause has something to stop once the run has started.
                until(&mut h, "it starts", |app| {
                    app.live_status().unwrap().state == State::Running
                });
            }
            ("F6", "Pause and resume") => {
                // (The run hears of it on its own thread.)
                let paused = |app: &SimfApp| app.live_status().unwrap().state == State::Paused;
                press(&mut h, key);
                until(&mut h, "it pauses", paused);
                h.step();
                assert!(h.query_by_label("Resume").is_some());
                press(&mut h, key);
                until(&mut h, "it goes on", |app| !paused(app));
                h.step();
                assert!(h.query_by_label("Resume").is_none());
            }
            ("Esc", "Stop") => {
                press(&mut h, key);
                until(&mut h, "it stops", |app| !app.is_live());
            }
            ("Shift+F5", "Run for a set time") => {
                press(&mut h, key);
                assert!(h.state_mut().run_for_dialog_mut().is_some());
            }
            other => panic!("nothing here tries {other:?}"),
        }
    }
}

#[test]
fn the_keys_of_the_tools() {
    let mut h = sheet("tools");
    for (key, what) in listed("The sheet: tools") {
        // (So that S has something to do.)
        press(&mut h, if key == "W" { "G" } else { "W" });
        press(&mut h, key);
        let tool = if key == "Esc" { "Select" } else { what };
        assert_eq!(h.state().tool().name(), tool, "{key}");
    }
}

#[test]
fn the_keys_that_edit_the_sheet() {
    for (key, what) in listed("The sheet: editing") {
        let mut h = sheet("editing");
        let first = |h: &Harness<'_, SimfApp>| h.state().document().schematic().parts[0].clone();
        // R1 alone is selected.
        let at = h.state().screen_point(Point::new(4, 0)).unwrap();
        click_at(&mut h, at);
        assert_eq!(h.state().document().selection().len(), 1);
        let (before, unit) = (first(&h), {
            let x = |x| h.state().screen_point(Point::new(x, 0)).unwrap().x;
            x(1) - x(0)
        });
        match (key, what) {
            ("Ctrl+Z", "Undo") | ("Ctrl+Y" | "Ctrl+Shift+Z", "Redo") => {
                press(&mut h, "Del");
                press(&mut h, "Ctrl+Z");
                assert_eq!(parts(&h), 2);
                if what == "Redo" {
                    press(&mut h, key);
                    assert_eq!(parts(&h), 1, "{key}");
                }
            }
            // (The system turns these keys into the events the window reads.)
            ("Ctrl+X", "Cut, copy, paste") => {
                h.event(Event::Cut);
                h.run();
                assert_eq!(parts(&h), 1);
            }
            ("Ctrl+C" | "Ctrl+V", "Cut, copy, paste") => {
                h.event(Event::Copy);
                h.step();
                let commands = &h.output().platform_output.commands;
                let copied = commands.iter().find_map(|c| match c {
                    OutputCommand::CopyText(text) => Some(text.clone()),
                    _ => None,
                });
                h.event(Event::Paste(copied.expect("R1 is copied")));
                h.run();
                assert_eq!(parts(&h), 3);
            }
            ("Ctrl+A", "Select all") => {
                press(&mut h, key);
                assert_eq!(h.state().document().selection().len(), 2);
            }
            ("Del" | "Backspace", "Delete") => {
                press(&mut h, key);
                assert_eq!(parts(&h), 1, "{key}");
            }
            ("R", "Rotate") => {
                press(&mut h, key);
                assert_ne!(first(&h).rotation, before.rotation);
            }
            ("M", "Mirror") => {
                press(&mut h, key);
                assert_ne!(first(&h).mirror, before.mirror);
            }
            ("Space", "Turn the wire's corner") => {
                let corner = |turned: bool| {
                    let mut h = sheet("corner");
                    press(&mut h, "W");
                    let at = |h: &Harness<'_, SimfApp>, x, y| {
                        h.state().screen_point(Point::new(x, y)).unwrap()
                    };
                    let (from, to) = (at(&h, -3, 5), at(&h, 1, 8));
                    click_at(&mut h, from);
                    if turned {
                        press(&mut h, key);
                    }
                    click_at(&mut h, to);
                    let wires = &h.state().document().schematic().wires;
                    let ends: BTreeSet<_> = wires
                        .iter()
                        .flat_map(|w| [w.from, w.to])
                        .map(|p| (p.x, p.y))
                        .collect();
                    ends.contains(&(-3, 8))
                };
                assert_eq!((corner(false), corner(true)), (false, true));
            }
            ("Space and drag", "Move the sheet") => {
                let from = h.state().screen_point(Point::new(0, 6)).unwrap();
                let place = h.state().screen_point(Point::new(0, 0)).unwrap();
                h.hover_at(from);
                h.run();
                h.key_down(Key::Space);
                h.drag_at(from);
                h.run();
                h.hover_at(from + Vec2::new(60.0, 20.0));
                h.run();
                let now = h.state().screen_point(Point::new(0, 0)).unwrap();
                assert!((now - place).length() > 30.0, "{place} to {now}");
            }
            ("F", "Fit the circuit in the window") => {
                press(&mut h, key);
                let x = |x| h.state().screen_point(Point::new(x, 0)).unwrap().x;
                let fitted = x(1) - x(0);
                h.get_by_label("View").click();
                h.run();
                h.get_by_label("Zoom in").click();
                h.run();
                h.hover_at(h.state().canvas_rect().unwrap().center());
                press(&mut h, key);
                let x = |x| h.state().screen_point(Point::new(x, 0)).unwrap().x;
                assert!((x(1) - x(0) - fitted).abs() < 0.01, "{unit}");
            }
            other => panic!("nothing here tries {other:?}"),
        }
    }
}

const SKETCH: &str = "int led = 9;\nvoid setup() {\n  pinMode(led, OUTPUT);\n}\n\nvoid loop() {\n  int LED = led;\n}\n";

/// The Code tab on a sketch, the cursor at its start.
fn code() -> Harness<'static, SimfApp> {
    let dir = folder("code");
    std::fs::create_dir_all(dir.join("blink")).unwrap();
    std::fs::write(
        dir.join("blink/blink.ino"),
        SKETCH.to_string() + &"\n".repeat(100),
    )
    .unwrap();
    std::fs::write(
        dir.join("sheet.simf"),
        "format = 1\n[[part]]\nname = \"Uno1\"\ncomponent = \"arduino_uno\"\nat = [0, 0]\n\
         parameters = { firmware = \"blink/blink.ino\", board = \"none:none:none\" }\n",
    )
    .unwrap();
    let document = Document::open(dir.join("sheet.simf")).unwrap();
    let mut h = harness(SimfApp::new(document, Vec::new()));
    h.get_by_label("Code").click();
    h.run();
    h.get_by_label("Code of blink.ino").focus();
    h.run();
    h
}

#[test]
fn the_keys_of_the_code() {
    let text = |h: &Harness<'_, SimfApp>| h.state().code_text().unwrap().to_string();
    let cursor = |h: &Harness<'_, SimfApp>| h.state().code_selection().unwrap();
    let find_led = |h: &mut Harness<'_, SimfApp>| {
        press(h, "Ctrl+F");
        h.event(Event::Text("led".into()));
        h.run();
        h.get_by_label("1 of 4");
    };
    for (key, what) in listed("The code") {
        let mut h = code();
        let before = text(&h);
        match (key, what) {
            ("Ctrl+Z", "Undo") | ("Ctrl+Y" | "Ctrl+Shift+Z", "Redo") => {
                h.event(Event::Text("x".into()));
                h.run();
                let typed = text(&h);
                assert_ne!(typed, before);
                press(&mut h, "Ctrl+Z");
                assert_eq!(text(&h), before);
                if what == "Redo" {
                    press(&mut h, key);
                    assert_eq!(text(&h), typed, "{key}");
                }
            }
            ("Tab" | "Shift+Tab", "Indent, and back") => {
                press(&mut h, "Tab");
                assert!(text(&h).starts_with("  int"));
                if key == "Shift+Tab" {
                    press(&mut h, key);
                    assert_eq!(text(&h), before);
                }
            }
            ("Page Down" | "Page Up", "A page down or up") => {
                press(&mut h, "Page Down");
                assert!(cursor(&h).end > 0);
                if key == "Page Up" {
                    press(&mut h, key);
                    assert_eq!(cursor(&h), 0..0);
                }
            }
            ("Ctrl+/", "Comment, or code again") => {
                press(&mut h, key);
                assert!(text(&h).starts_with("// int"));
                press(&mut h, key);
                assert_eq!(text(&h), before);
            }
            // The names come from a program no test may count on; tests/completion.rs has
            // one of its own for these.
            ("Ctrl+Space", "Names that may come next")
            | ("Up" | "Down", "In the names: choose one")
            | ("Enter" | "Tab", "In the names: take it") => {}
            ("Esc", "Close the names, or Find") => {
                find_led(&mut h);
                press(&mut h, key);
                assert!(h.query_by_label("Text to find").is_none());
            }
            ("Enter" | "Shift+Enter", "In Find: next match, the one before") => {
                find_led(&mut h);
                press(&mut h, "Enter");
                h.get_by_label("2 of 4");
                if key == "Shift+Enter" {
                    press(&mut h, key);
                    h.get_by_label("1 of 4");
                }
            }
            ("Enter", "In Replace with: replace") => {
                find_led(&mut h);
                press(&mut h, "Ctrl+H");
                h.event(Event::Text("pin".into()));
                h.run();
                press(&mut h, key);
                assert!(text(&h).starts_with("int pin"), "{}", text(&h));
            }
            ("Ctrl+F", "Find") => find_led(&mut h),
            ("F3" | "Shift+F3", "Next match, the one before") => {
                find_led(&mut h);
                press(&mut h, "F3");
                h.get_by_label("2 of 4");
                if key == "Shift+F3" {
                    press(&mut h, key);
                    h.get_by_label("1 of 4");
                }
            }
            ("Ctrl+H", "Replace") => {
                press(&mut h, key);
                assert!(h.query_by_label("Replace all").is_some());
            }
            ("Ctrl+G", "Go to a line") => {
                press(&mut h, key);
                h.event(Event::Text("6".into()));
                h.run();
                press(&mut h, "Enter");
                h.get_by_label("Line 6, column 1");
            }
            other => panic!("nothing here tries {other:?}"),
        }
    }
}

#[test]
fn the_keys_of_the_graphs() {
    for (key, what) in listed("The graphs, with the pointer over them") {
        let path = common::raw("tran_rc_step");
        let mut h = harness(SimfApp::from_path(&path, Vec::new()).unwrap());
        h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
        h.run();
        let full = h.state().waves().unwrap().x_scale();
        let rect = h.state().waves().unwrap().plot_rect(0).unwrap();
        h.hover_at(Pos2::new(
            rect.left() + rect.width() * 0.25,
            rect.center().y,
        ));
        h.run_steps(8);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6 * (full.hi - full.lo);
        match (key, what) {
            ("F", "Fit") | ("Backspace", "Back to the view before") => {
                let viewer = h.state_mut().waves_mut().unwrap();
                viewer.set_x(full.value(0.2), full.value(0.4));
                h.run_steps(8);
                assert!(!near(h.state().waves().unwrap().x_scale().hi, full.hi));
                press(&mut h, key);
                let now = h.state().waves().unwrap().x_scale();
                assert!(near(now.lo, full.lo) && near(now.hi, full.hi), "{key}");
            }
            ("1" | "2", "Put a cursor at the pointer") => {
                press(&mut h, key);
                let k = if key == "1" { 0 } else { 1 };
                let x = h.state().waves().unwrap().cursor_x(k).unwrap();
                // Within a pixel or so of the pointer.
                assert!((x - full.value(0.25)).abs() < 0.01 * (full.hi - full.lo));
            }
            ("Del", "Remove the selected trace") => {
                h.state_mut().waves_mut().unwrap().select_trace(0, 0);
                press(&mut h, key);
                assert!(h.state().waves().unwrap().trace_names(0).is_empty());
            }
            other => panic!("nothing here tries {other:?}"),
        }
    }
}

/// These two groups are tried where the knobs, the sliders and the generator have their
/// tests (`tests/knob.rs`, `tests/live.rs`, `tests/generator.rs`): here, that the list says
/// no more than those try.
#[test]
fn the_keys_of_what_has_been_clicked() {
    assert_eq!(
        listed("A knob or a slider, once clicked"),
        [
            ("Up", "Turn it up"),
            ("Right", "Turn it up"),
            ("Down", "Turn it down"),
            ("Left", "Turn it down"),
            ("Home", "A slider to its ends"),
            ("End", "A slider to its ends"),
        ]
    );
    assert_eq!(
        listed("A generator's panel, once clicked"),
        [
            ("0 to 9", "Type a value"),
            (".", "Type a value"),
            ("-", "Type a value"),
            ("Enter", "Set it"),
            ("Backspace", "Take back what was typed last"),
            ("Esc", "Drop what is typed"),
        ]
    );
}

/// The keys a line of the window's code takes, as the list would write them.
fn taken(line: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for (at, _) in line.match_indices("Key::") {
        // Not the end of another name (`LineKey::Undo`, `Event::Key`).
        let before = line[..at].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric()) {
            continue;
        }
        let name: String = line[at + 5..]
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        let Some(key) = Key::from_name(name.trim_start_matches("Num")) else {
            continue;
        };
        let name = match key {
            Key::ArrowUp => "Up",
            Key::ArrowDown => "Down",
            Key::ArrowLeft => "Left",
            Key::ArrowRight => "Right",
            Key::Escape => "Esc",
            Key::Delete => "Del",
            Key::PageUp => "Page Up",
            Key::PageDown => "Page Down",
            Key::Comma => ",",
            Key::Slash => "/",
            key => key.name(),
        };
        // What the key is given with: `pressed(Modifiers::COMMAND, ` or `(true, `.
        let before = &line[line[..at].rfind('(').unwrap_or(0)..at];
        let ctrl = ["COMMAND", "(true, ", "(shift", "(shift_command"];
        let ctrl = ctrl.iter().any(|c| before.contains(c));
        // `(false, Key::Tab) if modifiers.shift`: after the key, and not `!modifiers.shift`.
        let shift = before.contains("SHIFT")
            || before.contains("(shift")
            || (line.contains("modifiers.shift") && !line.contains("!modifiers.shift"));
        keys.push(format!(
            "{}{}{name}",
            if ctrl { "Ctrl+" } else { "" },
            if shift { "Shift+" } else { "" },
        ));
    }
    keys
}

/// The groups of the list that a file's keys are to be in.
fn groups_of(file: &str) -> &'static [&'static str] {
    const SHEET: &[&str] = &["The sheet: tools", "The sheet: editing", "Anywhere"];
    match file {
        "app.rs" => &[
            "Anywhere",
            "With a file open",
            "Running",
            "The sheet: editing",
        ],
        "editor.rs" => SHEET,
        "code_pane.rs" | "assist.rs" => &["The code"],
        "generator_panel.rs" => &["A generator's panel, once clicked"],
        "knob.rs" | "slider.rs" => &["A knob or a slider, once clicked"],
        "view.rs" => &["The graphs, with the pointer over them", "Anywhere"],
        // Fields and dialogs.
        _ => &["Anywhere"],
    }
}

#[test]
fn every_key_the_window_takes_is_in_the_list() {
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut found = BTreeSet::new();
    let mut missing = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let file = path.file_name().unwrap().to_str().unwrap();
            let all: BTreeSet<_> = groups_of(file)
                .iter()
                .flat_map(|place| listed(place))
                .map(|(key, _)| key.to_string())
                .collect();
            // (Not the tests at the end of a file.)
            let code = text.split("#[cfg(test)]\nmod ").next().unwrap();
            let code = code.split("#[cfg(test)]\r\nmod ").next().unwrap();
            for (n, line) in code.lines().enumerate() {
                // Which keys are the window's own rather than a letter typed, not a key taken.
                if line.contains("matches!(key, Key::A") || line.contains("(Key::F1..=") {
                    continue;
                }
                for key in taken(line) {
                    if !all.contains(&key) {
                        missing.push(format!("{}:{}: {key}", path.display(), n + 1));
                    }
                    found.insert(key);
                }
            }
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
    // It has read them: one of each kind.
    for key in [
        "Ctrl+Shift+Z",
        "Ctrl+,",
        "F6",
        "Shift+Tab",
        "Shift+F5",
        "W",
        "1",
    ] {
        assert!(found.contains(key), "{key} not in {found:?}");
    }
}

#[test]
fn the_list_is_read_whole_with_the_drawer_and_a_small_window() {
    let mut h = sheet("page");
    h.set_size(Vec2::new(800.0, 500.0));
    h.state_mut().show_drawer(Drawer::Netlist);
    h.run();
    press(&mut h, "F1");
    let right = h.get_by_label("The sheet: editing").rect().left();
    for group in KEYS {
        let place = h.get_by_label(group.place);
        let left = place.rect().left() < right - 1.0;
        assert!(place.rect().right() <= 790.0, "{}", group.place);
        for (key, what) in group.keys {
            // Neither column runs into the other or out of the window.
            let ends = if left { right - 4.0 } else { 780.0 };
            let whole = h
                .get_all_by_label(what)
                .any(|n| n.rect().left() >= 20.0 && n.rect().right() <= ends);
            assert!(whole, "{key}: {what}");
            // Nor a key into what it does.
            let apart = h.get_all_by_label(key).any(|k| {
                h.get_all_by_label(what).any(|w| {
                    let (k, w) = (k.rect(), w.rect());
                    (k.top() - w.top()).abs() < 6.0 && w.left() - k.right() > 6.0
                })
            });
            assert!(apart, "{key} runs into {what}");
        }
    }
}
