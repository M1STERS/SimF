//! The start page: shown when the window opens with no file, with New circuit, Open…,
//! the recent files and the built-in examples, each opened as a copy saved where the
//! user chooses; back to it with File › Start page.

mod common;

use std::path::{Path, PathBuf};

use eframe::egui::{Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use simf_gui::SimfApp;
use simf_gui::examples::{EXAMPLES, ON_START_PAGE};
use simf_gui::recent::{KEPT, RecentFiles};
use simf_schematic::{Catalog, Document, Schematic, generate};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// An empty folder of its own for a test.
fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-start-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

/// The window as `simf-gui` opens it with no file: the start page, with the recent
/// list kept in `recent`.
fn start(recent: &Path) -> Harness<'static, SimfApp> {
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.use_recent_list(RecentFiles::load(recent));
    app.show_start_page();
    harness(app)
}

/// The netlist the command line writes for the schematic `path` (`simf netlist`), or
/// its problems.
fn command_line_netlist(path: &Path) -> Result<String, Vec<String>> {
    let schematic = Schematic::load(path).unwrap();
    let catalog = Catalog::for_folder(path.parent().unwrap(), &[]);
    let name = path.file_name().unwrap().to_string_lossy();
    generate(&schematic, &catalog, &name)
        .map(|g| g.text)
        .map_err(|problems| problems.iter().map(|p| p.message.clone()).collect())
}

#[test]
fn the_window_opened_with_no_file_shows_the_start_page() {
    let dir = folder("shown");
    let mut h = start(&dir.join("recent.toml"));
    assert!(h.state().start_page_shown());
    h.get_by_label("New circuit");
    h.get_by_label("Open…");
    h.get_by_label_contains("No recent files yet");
    for example in &EXAMPLES[..ON_START_PAGE] {
        let card = h.get_by_label(example.name);
        let said = card.accesskit_node().description();
        assert_eq!(said.as_deref(), Some(example.description));
    }
    // Nothing of the editor behind it: no parts list, no Play.
    assert!(h.query_by_label("Play").is_none());
    h.get_by_label("New circuit").click();
    h.run();
    assert!(!h.state().start_page_shown());
    assert!(h.state().document().path().is_none());
    assert!(h.query_by_label("Play").is_some());
}

#[test]
fn every_example_opens_as_a_copy_whose_netlist_is_the_command_line_s() {
    assert_eq!(
        EXAMPLES.iter().map(|e| e.file()).collect::<Vec<_>>(),
        [
            "night_light.simf",
            "level_meter.simf",
            "traffic_lights.simf",
            "weather_display.simf",
            "parking_sensor.simf",
            "bubble_level.simf",
            "c3_devkit_blink.simf",
            "smart_room.simf",
            "thermostat.simf",
            "robot_car.simf",
            "console.simf",
            "camera.simf",
            "light_ring.simf",
            "remote_lamp.simf",
            "motor_servo.simf",
            "joystick_stepper.simf",
            "c3_web.simf",
            "battery_monitor.simf",
            "rc_filter.simf",
            "divider_pot.simf",
            "uno_pot_led.simf",
            "keypad_display.simf",
            "pot_led.simf",
            "nano_knob.simf",
            "mega_uno.simf",
            "esp32_knob.simf",
            "symbols.simf"
        ]
    );
    for (k, example) in EXAMPLES.iter().enumerate() {
        let dir = folder(&format!("example-{k}"));
        let mut app = SimfApp::new(Document::default(), Vec::new());
        app.show_start_page();
        let path = app.open_example_in(k, &dir).unwrap();
        assert_eq!(path, dir.join(example.file()));
        assert!(!app.start_page_shown());
        assert_eq!(app.document().path(), Some(path.as_path()));
        // The copy is the repository's file, byte for byte, and so is the sketch.
        for (name, _) in example.files {
            let shipped = repository().join("examples/schematics").join(name);
            assert_eq!(
                std::fs::read(dir.join(name)).unwrap(),
                std::fs::read(&shipped).unwrap(),
                "{name}"
            );
        }
        // The window's netlist of the copy is the command line's of the repository's file.
        let shipped = repository()
            .join("examples/schematics")
            .join(example.file());
        assert_eq!(
            app.netlist_text(),
            command_line_netlist(&shipped),
            "{}",
            example.name
        );
        // Its picture is drawn from that schematic.
        assert_eq!(example.schematic(), Schematic::load(&shipped).unwrap());
    }
    // The microcontroller examples bring their sketch along.
    let uno = EXAMPLES
        .iter()
        .position(|e| e.file() == "uno_pot_led.simf")
        .unwrap();
    assert!(
        EXAMPLES[uno]
            .files
            .iter()
            .any(|(name, _)| *name == "pot_led/pot_led.ino")
    );
    // Each ESP32-C3's brings its whole Cargo project: what cargo reads to build it the
    // same way (the lock, the target, the toolchain), its program, and the .gitignore
    // that leaves the build out; never the build itself.
    let blink = ["src/main.rs"];
    let web = ["src/dhcp.rs", "src/index.html", "src/main.rs"];
    whole_project("c3_devkit_blink.simf", "c3_blink", &blink);
    whole_project("c3_web.simf", "c3_web", &web);
    whole_project("battery_monitor.simf", "battery_monitor", &blink);
}

/// Example `file` brings all that the repository's project `folder` holds: `sources`, and
/// what cargo reads.
fn whole_project(file: &str, folder: &str, sources: &[&str]) {
    let c3 = EXAMPLES.iter().find(|e| e.file() == file).unwrap();
    let mut shipped: Vec<&str> = c3.files[1..].iter().map(|(n, _)| *n).collect();
    shipped.sort();
    let cargo = [
        ".cargo/config.toml",
        ".gitignore",
        "Cargo.lock",
        "Cargo.toml",
        "rust-toolchain.toml",
    ];
    let expected = cargo.iter().chain(sources);
    let expected: Vec<String> = expected.map(|n| format!("{folder}/{n}")).collect();
    assert_eq!(shipped, expected);
    // Those are all the repository's project holds, its build left out.
    fn files(dir: &Path, under: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{under}/{}", entry.file_name().to_string_lossy());
            if entry.file_type().unwrap().is_dir() {
                if !name.ends_with("/target") {
                    files(&entry.path(), &name, out);
                }
            } else {
                out.push(name);
            }
        }
    }
    let mut there = Vec::new();
    files(
        &repository().join("examples/schematics").join(folder),
        folder,
        &mut there,
    );
    there.sort();
    assert_eq!(there, shipped);
    let schematic = c3.schematic();
    let board = schematic.part_named("XDevKit1").unwrap();
    assert_eq!(board.parameters["firmware"], folder);
}

#[test]
fn an_example_copy_never_writes_over_a_changed_file() {
    let dir = folder("again");
    let mut app = SimfApp::new(Document::default(), Vec::new());
    let path = app.open_example_in(0, &dir).unwrap();
    // The same copy again: it is opened as it is.
    assert_eq!(app.open_example_in(0, &dir).unwrap(), path);
    // Changed since: left alone, and the window says why.
    std::fs::write(&path, "changed").unwrap();
    let error = app.open_example_in(0, &dir).unwrap_err();
    assert!(error.contains("night_light.simf is already in"), "{error}");
    assert!(error.contains("pick another folder"), "{error}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed");
}

#[test]
fn the_recent_list_keeps_the_last_eight_and_drops_missing_files() {
    assert_eq!(KEPT, 8);
    let dir = folder("recent");
    let list = dir.join("config/recent.toml");
    let files: Vec<PathBuf> = (0..10)
        .map(|k| {
            let path = dir.join(format!("c{k}.simf"));
            std::fs::write(&path, "").unwrap();
            path
        })
        .collect();
    let mut recent = RecentFiles::load(&list);
    assert!(recent.files().is_empty());
    for file in &files {
        recent.add(file);
    }
    // Newest first, eight of them; written to its file (its folder made).
    let newest: Vec<PathBuf> = files.iter().rev().take(8).cloned().collect();
    assert_eq!(recent.files(), newest);
    assert_eq!(RecentFiles::load(&list).files(), newest);
    // Added again: to the front, not twice.
    recent.add(&files[5]);
    assert_eq!(recent.files()[0], files[5]);
    assert_eq!(recent.files().len(), 8);
    assert_eq!(recent.files().iter().filter(|f| **f == files[5]).count(), 1);
    // A file deleted since is not listed, read again or as it is.
    std::fs::remove_file(&files[9]).unwrap();
    assert!(!RecentFiles::load(&list).files().contains(&files[9]));
    assert!(!recent.files().contains(&files[9]));
    // A list that cannot be read is an empty one, and is written afresh.
    std::fs::write(&list, "not = [toml").unwrap();
    let mut broken = RecentFiles::load(&list);
    assert!(broken.files().is_empty());
    broken.add(&files[0]);
    assert_eq!(RecentFiles::load(&list).files(), [files[0].clone()]);
}

#[test]
fn opened_files_are_listed_and_a_click_opens_one() {
    let dir = folder("listed");
    let recent = dir.join("recent.toml");
    let rc = dir.join("rc_filter.simf");
    std::fs::copy(repository().join("examples/schematics/rc_filter.simf"), &rc).unwrap();
    let mut h = start(&recent);
    h.state_mut().open(&rc);
    h.run();
    assert_eq!(h.state().recent_files(), std::slice::from_ref(&rc));
    // Opened from the start page by a click on its name.
    h.state_mut()
        .open(&repository().join("examples/schematics/divider_pot.simf"));
    h.state_mut().show_start_page();
    h.run();
    assert!(h.query_by_label_contains("No recent files yet").is_none());
    h.get_by_label("rc_filter.simf").click();
    h.run();
    assert!(!h.state().start_page_shown());
    assert_eq!(h.state().document().path(), Some(rc.as_path()));
    assert_eq!(h.state().recent_files()[0], rc);
    // Kept for the next time the window opens.
    let again = start(&recent);
    assert_eq!(again.state().recent_files()[0], rc);
}

#[test]
fn a_saved_file_goes_first_on_the_recent_list() {
    let dir = folder("saved");
    let list = dir.join("recent.toml");
    let recent = || RecentFiles::load(&list).files();
    let schematic = Schematic::parse("format = 1\n\n[[wire]]\nfrom = [0, 0]\nto = [5, 0]\n");
    let mut app = SimfApp::new(Document::new(schematic.unwrap()), Vec::new());
    app.use_recent_list(RecentFiles::load(&list));
    // With no extension it gets the schematics' own.
    assert!(app.save_to(&dir.join("one")));
    assert_eq!(recent(), [dir.join("one.simf")]);
    assert!(app.save_to(&dir.join("two.simf")));
    assert_eq!(recent(), [dir.join("two.simf"), dir.join("one.simf")]);
    // A save that fails adds nothing and says why.
    assert!(!app.save_to(&dir.join("missing/three.simf")));
    assert_eq!(recent().len(), 2);
    let said = app.status().unwrap_or_default().to_string();
    assert!(
        said.starts_with("Cannot save ") && said.contains("three.simf"),
        "{said}"
    );
    // A netlist, open as text.
    std::fs::write(dir.join("a.cir"), "* a\nR1 a 0 1k\n.op\n.end\n").unwrap();
    app.open(&dir.join("a.cir"));
    assert!(app.save_to(&dir.join("b.cir")));
    assert_eq!(recent()[..2], [dir.join("b.cir"), dir.join("a.cir")]);
    assert!(app.save_to(&dir.join("c")));
    assert_eq!(recent()[0], dir.join("c.cir"));
    assert!(!app.save_to(&dir.join("missing/d.cir")));
    assert_eq!(recent()[0], dir.join("c.cir"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn file_start_page_shows_it_and_back_returns_to_the_circuit() {
    let path = repository().join("examples/schematics/rc_filter.simf");
    let mut h = harness(SimfApp::from_path(&path, Vec::new()).unwrap());
    assert!(!h.state().start_page_shown());
    h.get_by_label("File").click();
    h.run();
    h.get_by_label("Start page").click();
    h.run();
    assert!(h.state().start_page_shown());
    h.get_by_label("Back to rc_filter.simf").click();
    h.run();
    assert!(!h.state().start_page_shown());
    assert_eq!(h.state().document().path(), Some(path.as_path()));
}

/// A copy of the RC filter in a folder of its own, open in a window, with R1 selected,
/// behind the start page.
fn rc_behind_the_start_page(test: &str) -> (Harness<'static, SimfApp>, u64) {
    let dir = folder(test);
    let rc = dir.join("rc_filter.simf");
    std::fs::copy(repository().join("examples/schematics/rc_filter.simf"), &rc).unwrap();
    let mut h = harness(SimfApp::from_path(&rc, Vec::new()).unwrap());
    let r1 = h
        .state()
        .document()
        .schematic()
        .part_named("R1")
        .unwrap()
        .id;
    h.state_mut().document_mut().select([r1]);
    h.state_mut().show_start_page();
    h.run();
    let revision = h.state().document().revision();
    (h, revision)
}

#[test]
fn keys_on_the_start_page_leave_the_circuit_behind_it_alone() {
    let (mut h, revision) = rc_behind_the_start_page("keys");
    // F5 would play, Delete delete R1, Ctrl+Z undo: none reaches the hidden sheet.
    for (modifiers, key) in [
        (Modifiers::NONE, Key::F5),
        (Modifiers::NONE, Key::Delete),
        (Modifiers::COMMAND, Key::Z),
        (Modifiers::NONE, Key::W),
    ] {
        h.key_press_modifiers(modifiers, key);
        h.run();
    }
    assert!(h.state().start_page_shown());
    assert!(h.state().live_status().is_none());
    assert!(!h.state().is_running());
    assert_eq!(h.state().document().revision(), revision);
    assert!(h.state().document().schematic().part_named("R1").is_some());
    assert!(matches!(h.state().tool(), simf_gui::Tool::Select));
    // Ctrl+N works there: a new circuit (nothing was changed, so nothing is asked).
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run();
    assert!(!h.state().start_page_shown());
    assert!(h.state().document().path().is_none());
}

#[test]
fn the_start_page_has_only_the_file_menu_and_what_it_can_do_there() {
    let (mut h, _) = rc_behind_the_start_page("menus");
    for menu in ["Edit", "Simulate", "View"] {
        assert!(h.query_by_label(menu).is_none(), "{menu}");
    }
    h.get_by_label("File").click();
    h.run();
    // What would act on the circuit behind the page is off.
    h.get_by_label("Circuit properties…").click();
    h.run();
    assert!(!h.state().circuit_properties_open());
    // Waveforms opened from there are shown: the page gives way to the viewer.
    let raw = common::raw("ac_behavioral");
    h.state_mut().open_waves(&raw);
    h.run();
    assert!(!h.state().start_page_shown());
    assert!(h.state().waves().is_some());
}

#[test]
fn the_file_a_window_opens_with_goes_on_the_recent_list() {
    let dir = folder("launch");
    let rc = dir.join("rc_filter.simf");
    std::fs::copy(repository().join("examples/schematics/rc_filter.simf"), &rc).unwrap();
    let mut app = SimfApp::from_path(&rc, Vec::new()).unwrap();
    app.use_recent_list(RecentFiles::load(&dir.join("recent.toml")));
    assert_eq!(app.recent_files(), std::slice::from_ref(&rc));
}

#[cfg(windows)]
#[test]
fn a_file_is_listed_once_whatever_the_case_of_its_path() {
    let dir = folder("case");
    let file = dir.join("circuit.simf");
    std::fs::write(&file, "").unwrap();
    let mut recent = RecentFiles::load(&dir.join("recent.toml"));
    recent.add(&file);
    recent.add(&dir.join("CIRCUIT.SIMF"));
    assert_eq!(recent.files().len(), 1);
}

#[test]
fn an_example_whose_sketch_was_changed_writes_nothing() {
    let dir = folder("sketch");
    let uno = EXAMPLES
        .iter()
        .position(|e| e.file() == "uno_pot_led.simf")
        .unwrap();
    std::fs::create_dir_all(dir.join("pot_led")).unwrap();
    std::fs::write(dir.join("pot_led/pot_led.ino"), "// mine").unwrap();
    let mut app = SimfApp::new(Document::default(), Vec::new());
    let error = app.open_example_in(uno, &dir).unwrap_err();
    assert!(
        error.contains("pot_led/pot_led.ino is already in"),
        "{error}"
    );
    assert!(!dir.join("uno_pot_led.simf").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("pot_led/pot_led.ino")).unwrap(),
        "// mine"
    );
}

/// The start page in front of a sheet with a change not saved: what would open an example
/// asks first, and no dialog of the system's comes up.
fn over_a_change(size: Vec2, scale: f32) -> Harness<'static, SimfApp> {
    let mut document = Document::default();
    document.change("wire", |s| {
        s.add_wire(
            simf_schematic::Point::new(0, 0),
            simf_schematic::Point::new(5, 0),
        );
    });
    let mut app = SimfApp::new(document, Vec::new());
    app.show_start_page();
    let mut h = Harness::builder()
        .with_size(size / scale)
        .with_pixels_per_point(scale)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

#[test]
fn an_example_s_whole_card_opens_it_by_the_mouse_and_by_the_keyboard() {
    // By a click on its picture, on its words, and near its lower corner.
    for (x, y) in [(0.5, 0.3), (0.3, 0.75), (0.97, 0.97)] {
        let mut h = over_a_change(Vec2::new(1400.0, 1000.0), 1.0);
        let card = h.get_by_label(EXAMPLES[1].name).rect();
        let at = card.min + card.size() * Vec2::new(x, y);
        h.hover_at(at);
        h.drag_at(at);
        h.drop_at(at);
        h.run();
        h.get_by_label("Don't save");
    }
    let mut h = over_a_change(Vec2::new(1400.0, 600.0), 1.0);
    let last = EXAMPLES[ON_START_PAGE - 1].name;
    h.get_by_label(last).focus();
    h.run();
    // The page scrolls to what the keyboard reaches.
    let card = h.get_by_label(last).rect();
    assert!(card.bottom() <= 600.0, "{card}");
    h.key_press(Key::Enter);
    h.run();
    h.get_by_label("Don't save");
}

#[test]
fn the_cards_of_a_row_are_as_high_as_each_other_and_none_overlaps() {
    // (The high ones show every card.)
    let sizes = [
        (1400.0, 1000.0),
        (1400.0, 2400.0),
        (700.0, 3200.0),
        (1000.0, 700.0),
        (640.0, 480.0),
    ];
    for (size, scale) in sizes
        .iter()
        .flat_map(|s| [0.8, 1.0, 2.0].map(|scale| (Vec2::new(s.0, s.1), scale)))
    {
        let h = over_a_change(size, scale);
        let cards: Vec<_> = EXAMPLES[..ON_START_PAGE]
            .iter()
            .map(|e| h.get_by_label(e.name).rect())
            .collect();
        for (k, a) in cards.iter().enumerate() {
            assert!(a.left() >= 0.0 && a.right() <= size.x / scale, "{a}");
            for b in &cards[k + 1..] {
                assert!(!a.shrink(1.0).intersects(*b), "{a} {b}");
                if (a.top() - b.top()).abs() < 1.0 {
                    assert!((a.height() - b.height()).abs() < 0.1, "{a} {b}");
                }
            }
        }
        // The description is inside its card, whole.
        for example in &EXAMPLES[..ON_START_PAGE] {
            let text = h.output().shapes.iter().find_map(|s| match &s.shape {
                eframe::egui::Shape::Text(t) if t.galley.text() == example.description => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                _ => None,
            });
            // (Cards below the window's edge are not drawn.)
            if let Some(text) = text {
                let card = h.get_by_label(example.name).rect();
                assert!(card.shrink(8.0).contains_rect(text), "{card} {text}");
            }
        }
    }
}

/// The pictures have no texts, and are in the middle of their frames as drawn.
#[test]
fn an_example_s_picture_is_centred() {
    use eframe::egui::{Rect, Shape};
    let h = over_a_change(Vec2::new(1400.0, 1000.0), 1.0);
    let card = h.get_by_label(EXAMPLES[0].name).rect();
    let frame = Rect::from_min_size(card.min + Vec2::splat(11.0), Vec2::new(260.0, 150.0));
    let mut drawn = Rect::NOTHING;
    for s in &h.output().shapes {
        let at = s.shape.visual_bounding_rect();
        let text = matches!(s.shape, Shape::Text(_) | Shape::Rect(_));
        if !text && at.is_positive() && frame.contains_rect(at) {
            drawn = drawn.union(at);
        }
    }
    assert!(drawn.width() > 60.0, "{drawn}");
    let off = drawn.center() - frame.center();
    assert!(off.length() < 10.0, "{off} in {frame}: {drawn}");
}

/// A click on an example says that its files are saved in a folder, and which, before any
/// window of the system's; what is open stays until the answer.
#[test]
fn an_example_asks_for_its_folder_and_says_why() {
    let dir = folder("ask");
    let mut h = start(&dir.join("recent.toml"));
    h.get_by_label(EXAMPLES[2].name).click();
    h.run();
    h.get_by_label_contains("SimF saves its files in this folder");
    assert!(h.state().document().path().is_none());
    // Escape: nothing is opened.
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(h.state().example_folder(), None);
    assert!(h.state().start_page_shown());

    h.get_by_label(EXAMPLES[2].name).click();
    h.run();
    let chosen = dir.join("mine");
    h.state_mut().choose_example_folder(chosen.clone());
    h.run();
    h.get_by_label(&chosen.display().to_string());
    h.get_by_label("Save and open").click();
    h.run();
    let copy = chosen.join("traffic_lights.simf");
    assert_eq!(h.state().document().path(), Some(copy.as_path()));
    assert!(chosen.join("traffic_lights/traffic_lights.ino").is_file());
    assert_eq!(h.state().example_folder(), None);
    assert!(!h.state().start_page_shown());
}

/// A copy with changes is opened as it is, and never written over; other files of the same
/// name stop it, and the question says which.
#[test]
fn an_example_s_question_keeps_what_is_in_the_folder() {
    let dir = folder("there");
    let mut h = start(&dir.join("recent.toml"));
    let mine = EXAMPLES[2].files[0].1.replace("Arduino Uno: ", "Mine: ");
    std::fs::write(dir.join("traffic_lights.simf"), &mine).unwrap();
    std::fs::create_dir_all(dir.join("parking_sensor")).unwrap();
    std::fs::write(dir.join("parking_sensor/parking_sensor.ino"), "// mine").unwrap();

    h.get_by_label(EXAMPLES[4].name).click();
    h.run();
    h.state_mut().choose_example_folder(dir.clone());
    h.run();
    h.get_by_label("Save and open").click();
    h.run();
    h.get_by_label_contains("parking_sensor/parking_sensor.ino is already in");
    assert_eq!(h.state().example_folder(), Some(dir.as_path()));
    h.get_by_label("Cancel").click();
    h.run();

    h.get_by_label(EXAMPLES[2].name).click();
    h.run();
    h.state_mut().choose_example_folder(dir.clone());
    h.run();
    h.get_by_label("Open my copy").click();
    h.run();
    let copy = dir.join("traffic_lights.simf");
    assert_eq!(h.state().document().path(), Some(copy.as_path()));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), mine);
}

/// File › Examples opens each of them, those that the start page does not show too, and with
/// a circuit open.
#[test]
fn the_file_menu_has_every_example() {
    let (mut h, _) = rc_behind_the_start_page("examples-menu");
    h.get_by_label("Back to rc_filter.simf").click();
    h.run();
    for menu in ["File", "Examples"] {
        h.get_by_label(menu).click();
        h.run();
    }
    for example in &EXAMPLES[..ON_START_PAGE] {
        h.get_by_label(example.name);
    }
    h.get_by_label("More").click();
    h.run();
    for example in &EXAMPLES[ON_START_PAGE..] {
        h.get_by_label(example.name);
    }
    h.get_by_label("Voltage divider").click();
    h.run();
    h.get_by_label("Open \u{201c}Voltage divider\u{201d}");
}
