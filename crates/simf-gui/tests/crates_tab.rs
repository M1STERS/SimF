//! The Libraries tab under a Cargo project: its crates, listed from `Cargo.toml`, found,
//! added and removed with cargo, which is a stand-in here that edits the manifest as
//! cargo does.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::{Drawer, SimfApp};
use simf_netlist::arduino::{self, Ran, Runner};
use simf_netlist::cargo::Settings;
use simf_schematic::Document;

const MANIFEST: &str = "[package]\nname = \"fw\"\nversion = \"0.1.0\"\n\n[dependencies]\n# pinned\nesp-hal = { version = \"=1.2.3\", features = [\"esp32c3\"] }\nboard = { path = \"../board\" }\nshort = { package = \"long-name\", version = \"3\" }\n";

#[derive(Debug, Default)]
struct Stand {
    lines: Mutex<Vec<String>>,
    held: AtomicBool,
    refuses: AtomicBool,
}

impl Stand {
    /// The commands run, without what every one has.
    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    /// Those but the builds: the look once a second starts one whenever a slow test gives
    /// it the time.
    fn asked(&self) -> Vec<String> {
        let mut lines = self.lines();
        lines.retain(|l| !l.starts_with("build"));
        lines
    }

    fn builds(&self) -> usize {
        self.lines()
            .iter()
            .filter(|l| l.starts_with("build"))
            .count()
    }
}

impl Runner for Stand {
    fn run(&self, _: &Path, _: &[OsString]) -> std::io::Result<Ran> {
        panic!("cargo runs in a folder");
    }

    fn run_in(
        &self,
        folder: &Path,
        _: &[&str],
        _: &Path,
        args: &[OsString],
    ) -> std::io::Result<Ran> {
        let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        let line = words.join(" ").replace(" --color never", "");
        self.lines.lock().unwrap().push(line);
        while self.held.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        let ran = |success: bool, stdout: &str, stderr: &str| {
            Ok(Ran {
                success,
                stdout: stdout.into(),
                stderr: stderr.into(),
            })
        };
        let manifest = folder.join("Cargo.toml");
        let about = words.last().unwrap();
        match &*words[0] {
            "search" => ran(
                true,
                "heapless = \"0.9.4\"   # `static` friendly data…\nesp-hal = \"1.3.0\"\nboard = \"9.0.0\"\nlong-name = \"3.1.0\"\n",
                "",
            ),
            "info" => ran(
                true,
                "heapless\n`static` friendly data structures\nversion: 0.9.4\nfeatures:\n \
                 +default = [a]\n +a = []\n  serde = []\n",
                "",
            ),
            "add" if self.refuses.load(Ordering::SeqCst) => {
                ran(false, "", "    Updating index\nerror: no such version\n")
            }
            "add" => {
                let (name, version) = about.split_once('@').unwrap();
                let text = std::fs::read_to_string(&manifest)?;
                // In place of what it had, as cargo does.
                let mut lines: Vec<String> = text.lines().map(String::from).collect();
                lines.retain(|l| !l.starts_with(&format!("{name} =")));
                lines.push(format!("{name} = \"{version}\"\n"));
                std::fs::write(&manifest, lines.join("\n"))?;
                touch(&manifest);
                ran(true, "", "      Adding it\n")
            }
            "remove" => {
                let text = std::fs::read_to_string(&manifest)?;
                let kept = |l: &&str| !l.starts_with(&format!("{about} ="));
                let kept: Vec<&str> = text.lines().filter(kept).collect();
                std::fs::write(&manifest, kept.join("\n") + "\n")?;
                touch(&manifest);
                ran(true, "", "")
            }
            // It builds: a failure would open Messages in place of the tab.
            _ => {
                let built = serde_json::json!({"reason": "compiler-artifact",
                    "target": {"kind": ["bin"], "name": "fw"}, "executable": folder.join("fw")});
                ran(true, &built.to_string(), "")
            }
        }
    }
}

/// Gives `file` a time no write before it had.
fn touch(file: &Path) {
    static LATER: Mutex<u64> = Mutex::new(0);
    let mut later = LATER.lock().unwrap();
    *later += 10;
    let time = std::time::SystemTime::now() + Duration::from_secs(*later);
    let file = std::fs::File::options().write(true).open(file).unwrap();
    file.set_modified(time).unwrap();
}

type Window = Harness<'static, SimfApp>;

/// The window on the Libraries tab of an ESP32-C3's project `fw`, `Cargo.toml` shown.
fn crates(test: &str) -> (Window, Arc<Stand>, PathBuf) {
    let (mut h, stand, dir) = crates_of(test, MANIFEST.as_bytes());
    click(&mut h, "Cargo.toml");
    click(&mut h, "Libraries");
    (h, stand, dir)
}

/// The same with `manifest` as its `Cargo.toml`, on the Code tab; a second board is an
/// Uno, and there is no arduino-cli.
fn crates_of(test: &str, manifest: &[u8]) -> (Window, Arc<Stand>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("simf-gui-crates-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("fw/src")).unwrap();
    std::fs::write(dir.join("fw/src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join("fw/Cargo.toml"), manifest).unwrap();
    std::fs::write(dir.join("one.ino"), "void setup() {}\n").unwrap();
    std::fs::write(dir.join("cargo-here"), "").unwrap();
    let sheet = "format = 1\n\n[simulation]\ncommand = \".tran 0 1m\"\n\n[[part]]\nname = \"U1\"\ncomponent = \"esp32c3_devkit\"\nat = [0, 0]\nparameters = { firmware = \"fw\" }\n\n[[part]]\nname = \"Uno2\"\ncomponent = \"arduino_uno\"\nat = [40, 0]\nparameters = { firmware = \"one.ino\" }\n";
    std::fs::write(dir.join("sheet.simf"), sheet).unwrap();
    let stand = Arc::new(Stand::default());
    let mut app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
    app.set_arduino(arduino::Settings {
        lookup: Some(arduino::Lookup {
            given: Some(dir.join("no-arduino-cli")),
            ..Default::default()
        }),
        ..Default::default()
    });
    app.set_cargo(Settings {
        cargo: Some(dir.join("cargo-here")),
        lookup: None,
        runner: Some(stand.clone()),
        ..Default::default()
    });
    let mut h = Harness::builder()
        .with_size(Vec2::new(1366.0, 768.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.step();
    h.step();
    click(&mut h, "Code");
    (h, stand, dir)
}

fn click(h: &mut Window, label: &str) {
    h.get_by_label(label).click();
    h.step();
    h.step();
}

fn settled(h: &mut Window) {
    let start = Instant::now();
    while h.state().libraries_busy() {
        assert!(start.elapsed() < Duration::from_secs(30), "never ends");
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
    h.step();
    h.step();
}

fn search(h: &mut Window) {
    h.get_by_label("Search crates").focus();
    h.step();
    h.event(Event::Text("static".into()));
    h.step();
    h.key_press_modifiers(Modifiers::NONE, Key::Enter);
    h.step();
    settled(h);
}

fn manifest(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("fw/Cargo.toml")).unwrap()
}

fn text(h: &Window) -> String {
    h.state().code_text().unwrap().to_string()
}

#[test]
fn the_tab_lists_the_projects_crates() {
    let (mut h, stand, _) = crates("list");
    h.get_by_label("Crates of this project");
    h.get_by_label("esp-hal =1.2.3, with esp32c3");
    // One that cargo would replace, not edit, has no button.
    h.get_by_label("board from a folder");
    h.get_by_label("Remove esp-hal");
    assert!(h.query_by_label("Remove board").is_none());
    h.get_by_label_contains("must work without the standard library (no_std)");
    // It is read, not asked; nothing of Arduino's is there.
    assert!(stand.lines().is_empty());
    assert!(h.query_by_label("Installed").is_none());
    // As it is typed, saved or not; one that cannot be read says why.
    h.get_by_label("Code of Cargo.toml").focus();
    h.step();
    h.key_press_modifiers(Modifiers::CTRL | Modifiers::COMMAND, Key::End);
    h.step();
    h.event(Event::Text("log = \"0.4\"\n".into()));
    h.step();
    h.step();
    h.get_by_label("log 0.4");
    h.event(Event::Text("[[".into()));
    h.step();
    h.step();
    h.get_by_label_contains("Cargo.toml cannot be read: ");
}

#[test]
fn a_crate_is_found_added_with_its_features_and_removed() {
    let (mut h, stand, dir) = crates("add");
    search(&mut h);
    assert_eq!(stand.lines(), ["search --limit 50 -- static"]);
    click(&mut h, "heapless, 0.9.4");
    settled(&mut h);
    assert_eq!(stand.lines()[1], "info --verbose -- heapless@0.9.4");
    // Whole, where the search cut it short.
    h.get_by_label("`static` friendly data structures");
    click(&mut h, "serde");
    click(&mut h, "Default features");
    click(&mut h, "Add");
    settled(&mut h);
    assert_eq!(
        stand.lines()[2],
        "add --no-default-features --features serde -- heapless@0.9.4"
    );
    // The file shown is read again, and the list.
    let added = format!("{MANIFEST}heapless = \"0.9.4\"\n");
    assert_eq!(
        h.state().status(),
        Some("heapless 0.9.4 added to Cargo.toml")
    );
    assert_eq!(manifest(&dir), added);
    assert_eq!(text(&h), added);
    h.get_by_label("heapless 0.9.4");
    click(&mut h, "Remove heapless");
    settled(&mut h);
    let last = stand.asked().pop();
    assert_eq!(last.unwrap(), "remove -- heapless");
    assert_eq!(manifest(&dir), MANIFEST);
    assert_eq!(text(&h), MANIFEST);
    assert!(h.query_by_label("heapless 0.9.4").is_none());
}

#[test]
fn unsaved_changes_are_saved_before_cargo_edits_and_built_once() {
    let (mut h, stand, dir) = crates("unsaved");
    // What is there now is not a change.
    h.state_mut().check_firmware();
    search(&mut h);
    click(&mut h, "heapless, 0.9.4");
    settled(&mut h);
    h.get_by_label("Code of Cargo.toml").focus();
    h.step();
    h.event(Event::Text("# mine\n".into()));
    h.step();
    stand.held.store(true, Ordering::SeqCst);
    click(&mut h, "Add");
    assert_eq!(manifest(&dir), format!("# mine\n{MANIFEST}"));
    assert_eq!(h.state().status(), Some("Adding heapless 0.9.4…"));
    // The look at the files once a second waits for cargo.
    h.state_mut().check_firmware();
    assert!(!h.state().is_building());
    stand.held.store(false, Ordering::SeqCst);
    settled(&mut h);
    let both = format!("# mine\n{MANIFEST}heapless = \"0.9.4\"\n");
    assert_eq!(manifest(&dir), both);
    assert_eq!(text(&h), both);
    assert!(h.state().unsaved_code().is_empty());
    let start = Instant::now();
    while stand.builds() == 0 || h.state().is_building() {
        assert!(start.elapsed() < Duration::from_secs(30), "no build");
        h.state_mut().check_firmware();
        h.step();
    }
    h.state_mut().check_firmware();
    assert!(!h.state().is_building());
    assert_eq!(stand.builds(), 1);
}

#[test]
fn a_manifest_another_program_changed_is_not_written_over() {
    let (mut h, stand, dir) = crates("conflict");
    h.get_by_label("Code of Cargo.toml").focus();
    h.step();
    h.event(Event::Text("# mine\n".into()));
    h.step();
    std::fs::write(dir.join("fw/Cargo.toml"), "theirs = 1\n").unwrap();
    touch(&dir.join("fw/Cargo.toml"));
    click(&mut h, "Remove esp-hal");
    settled(&mut h);
    assert_eq!(stand.asked(), Vec::<String>::new());
    assert_eq!(manifest(&dir), "theirs = 1\n");
    assert!(text(&h).starts_with("# mine\n"));
    h.get_by_label("Keep mine");
}

#[test]
fn a_crate_that_is_there_already() {
    let (mut h, stand, _) = crates("there");
    search(&mut h);
    // cargo keeps the features a crate has: they are on, and stay so.
    click(&mut h, "esp-hal, 1.3.0");
    settled(&mut h);
    h.get_by_label("In Cargo.toml as =1.2.3. cargo keeps the features it has.");
    assert!(h.query_by_label("Add").is_none());
    click(&mut h, "Change");
    settled(&mut h);
    let changed = stand.lines().into_iter().find(|l| l.starts_with("add"));
    assert_eq!(changed.unwrap(), "add -- esp-hal@1.3.0");
    // As it is now, there is nothing to change.
    h.get_by_label("In Cargo.toml as 1.3.0. cargo keeps the features it has.");
    let asked = stand.asked().len();
    click(&mut h, "Change");
    settled(&mut h);
    assert_eq!(stand.asked().len(), asked);
    // With a feature it does not have, there is.
    click(&mut h, "serde");
    click(&mut h, "Change");
    settled(&mut h);
    let last = stand.asked().pop();
    assert_eq!(last.unwrap(), "add --features serde -- esp-hal@1.3.0");
    // By its own name, also where the project gives it another.
    click(&mut h, "long-name, 3.1.0");
    settled(&mut h);
    h.get_by_label("In Cargo.toml as short: change it there.");
    assert!(h.query_by_label("Add").is_none());
    // One from a folder would lose its folder.
    click(&mut h, "board, 9.0.0");
    settled(&mut h);
    h.get_by_label("In Cargo.toml from a folder: change it there.");
    assert!(h.query_by_label("Add").is_none());
    assert!(h.query_by_label("Change").is_none());
}

#[test]
fn a_refusal_is_shown_in_cargos_words() {
    let (mut h, stand, dir) = crates("refused");
    search(&mut h);
    click(&mut h, "heapless, 0.9.4");
    settled(&mut h);
    stand.refuses.store(true, Ordering::SeqCst);
    click(&mut h, "Add");
    settled(&mut h);
    h.get_by_label("no such version");
    assert_eq!(h.state().status(), Some("Error: no such version"));
    assert_eq!(manifest(&dir), MANIFEST);
    assert_eq!(h.state().drawer(), Drawer::Libraries);
}

#[test]
fn nothing_typed_or_saved_while_cargo_edits_is_lost() {
    let (mut h, stand, dir) = crates("meanwhile");
    search(&mut h);
    click(&mut h, "heapless, 0.9.4");
    settled(&mut h);
    stand.held.store(true, Ordering::SeqCst);
    click(&mut h, "Add");
    h.get_by_label("Code of Cargo.toml").focus();
    h.step();
    h.event(Event::Text("# mine\n".into()));
    h.step();
    // cargo writes what it read before this: neither may go over the other.
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.step();
    let waits = "cargo is editing Cargo.toml: save it when that is done";
    assert_eq!(h.state().status(), Some(waits));
    assert_eq!(manifest(&dir), MANIFEST);
    h.state_mut().play();
    assert!(!h.state().is_live());
    assert_eq!(h.state().status(), Some(waits));
    assert_eq!(manifest(&dir), MANIFEST);
    stand.held.store(false, Ordering::SeqCst);
    settled(&mut h);
    assert_eq!(manifest(&dir), format!("{MANIFEST}heapless = \"0.9.4\"\n"));
    assert_eq!(text(&h), format!("# mine\n{MANIFEST}"));
    click(&mut h, "Keep mine");
    // It is cargo's no more, also after a command that failed.
    stand.refuses.store(true, Ordering::SeqCst);
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.step();
    assert_eq!(manifest(&dir), format!("# mine\n{MANIFEST}"));
    // The build of what was saved.
    let start = Instant::now();
    while h.state().is_building() {
        assert!(start.elapsed() < Duration::from_secs(30), "builds on");
        h.step();
    }
    click(&mut h, "Add");
    settled(&mut h);
    h.get_by_label("Code of Cargo.toml").focus();
    h.step();
    h.event(Event::Text("# more\n".into()));
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.step();
    assert!(manifest(&dir).contains("# more\n"));
}

#[test]
fn a_sketchs_errors_are_not_the_projects() {
    let (mut h, stand, dir) = crates("errors");
    search(&mut h);
    click(&mut h, "heapless, 0.9.4");
    settled(&mut h);
    stand.refuses.store(true, Ordering::SeqCst);
    click(&mut h, "Add");
    settled(&mut h);
    h.get_by_label("no such version");
    h.get_by_value("U1 ESP32-C3 DevKit").click();
    h.step();
    h.step();
    click(&mut h, "Uno2 Arduino Uno");
    settled(&mut h);
    assert!(h.query_by_label("no such version").is_none());
    // In the tab, and in the status line, which tells of the last thing done.
    let said = |h: &Window| h.query_all_by_label_contains("no-arduino-cli").count();
    assert_eq!(said(&h), 2);
    h.get_by_value("Uno2 Arduino Uno").click();
    h.step();
    h.step();
    click(&mut h, "U1 ESP32-C3 DevKit");
    settled(&mut h);
    assert_eq!(said(&h), 1);
    // Nor another circuit's.
    h.state_mut().open(&dir.join("sheet.simf"));
    h.step();
    click(&mut h, "Code");
    click(&mut h, "Libraries");
    assert!(h.query_by_label("no such version").is_none());
}

#[test]
fn a_manifest_that_cannot_be_read_says_so() {
    let (mut h, _, _) = crates_of("unreadable", b"[dependencies]\n# \xff\n");
    click(&mut h, "Libraries");
    h.get_by_label_contains("Cargo.toml cannot be read: ");
    assert!(h.query_by_label("None.").is_none());
}
