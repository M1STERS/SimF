//! The start page: shown when the window opens with no file, with New circuit, Open…,
//! the recent files and the built-in examples, each opened as a copy saved where the
//! user chooses; back to it with File › Start page.

mod common;

use std::path::{Path, PathBuf};

use eframe::egui::{Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_gui::examples::EXAMPLES;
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
    for example in EXAMPLES {
        h.get_by_label(example.name);
        h.get_by_label(example.description);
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
            "rc_filter.simf",
            "divider_pot.simf",
            "uno_pot_led.simf",
            "pot_led.simf",
            "c3_devkit_blink.simf",
            "c3_web.simf",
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
    assert!(error.contains("rc_filter.simf is already in"), "{error}");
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
