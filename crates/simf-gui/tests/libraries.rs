//! The Libraries tab: a sketch's libraries found, installed, included and removed from
//! the window. arduino-cli is a stand-in: no test touches the network or a sketchbook.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::run::{ManualClock, State};
use simf_gui::{Drawer, SimfApp};
use simf_netlist::arduino::{Lookup, PROGRAM, Ran, Runner, Settings};
use simf_schematic::Document;

const SKETCH: &str = "// Turns a servo.\n#include <EEPROM.h>\n\nvoid setup() {}\nvoid loop() {}\n";

/// arduino-cli with a sketchbook in memory: Servo 1.2.0 and an AVR-less Pico library.
#[derive(Debug)]
struct Stand {
    installed: Mutex<Vec<(String, String)>>,
    lines: Mutex<Vec<String>>,
    /// What a compile answers, and whether commands wait.
    compile: Mutex<String>,
    held: AtomicBool,
    /// How many builds there were.
    builds: AtomicUsize,
    offline: AtomicBool,
    /// Whether it cannot list what is installed.
    broken: AtomicBool,
}

impl Stand {
    fn new() -> Arc<Self> {
        let have = [("PicoOnly", "0.2.0"), ("Servo", "1.2.0")];
        Arc::new(Self {
            installed: Mutex::new(have.map(|(n, v)| (n.into(), v.into())).to_vec()),
            lines: Mutex::default(),
            compile: Mutex::new(MISSING.into()),
            held: AtomicBool::new(false),
            builds: AtomicUsize::new(0),
            offline: AtomicBool::new(false),
            broken: AtomicBool::new(false),
        })
    }

    /// The commands run, without the options every one has; not the lists.
    fn lines(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap().clone();
        let quiet = |l: &String| !l.starts_with("lib list") && !l.starts_with("config");
        lines.into_iter().filter(quiet).collect()
    }

    fn list(&self, updatable: bool) -> String {
        let one = |(name, version): &(String, String)| {
            let made_for = if name == "PicoOnly" { "rp2040" } else { "avr" };
            let newer = if name == "Servo" && version != "1.3.0" {
                r#", "release": {"version": "1.3.0"}"#
            } else if updatable {
                return None;
            } else {
                ""
            };
            Some(format!(
                r#"{{"library": {{"name": "{name}", "version": "{version}", "location": "user",
                "install_dir": "/{name}", "architectures": ["{made_for}"],
                "provides_includes": ["{name}.h", "{name}Extra.h"]}}{newer}}}"#
            ))
        };
        let all = self.installed.lock().unwrap();
        let all: Vec<String> = all.iter().filter_map(one).collect();
        format!(r#"{{"installed_libraries": [{}]}}"#, all.join(","))
    }
}

const FOUND: &str = r#"{"libraries": [
  {"name": "Adafruit SSD1306", "latest": {"author": "Adafruit <info@example.org>",
    "sentence": "SSD1306 oled driver library", "architectures": ["*"]},
    "available_versions": ["2.5.16", "2.5.17"]},
  {"name": "PicoOled", "latest": {"author": "Ann", "sentence": "Oled for the Pico",
    "architectures": ["rp2040"]}, "available_versions": ["1.0.0"]}
], "status": "success"}"#;

const DEPS: &str = r#"{"dependencies": [
  {"name": "Adafruit BusIO", "version_required": "1.17.4", "version_installed": "1.16.0"},
  {"name": "Adafruit GFX Library", "version_required": "2.0.0"},
  {"name": "Same", "version_required": "1.0.0", "version_installed": "1.0.0"},
  {"name": "Adafruit SSD1306", "version_required": "2.5.17"}]}"#;

const SERVO_NEEDS: &str = r#"{"dependencies": [
  {"name": "Servo", "version_required": "1.3.0", "version_installed": "1.2.0"},
  {"name": "Timers", "version_required": "1.0.0"}]}"#;

const MISSING: &str = r#"{"success": false, "builder_result": {"diagnostics": [
  {"severity": "FATAL", "message": "Adafruit_SSD1306.h: No such file or directory\n #include <Adafruit_SSD1306.h>",
   "file": "INO", "line": 2, "column": 10}]}, "error": "Error during build: exit status 1"}"#;

const BUILT: &str = r#"{"success": true, "builder_result": {
  "used_libraries": [{"name": "EEPROM", "version": "2.0", "location": "platform"},
    {"name": "Servo", "version": "1.2.0", "location": "user"}],
  "build_properties": ["build.project_name=blink.ino", "build.mcu=atmega328p",
    "build.f_cpu=16000000L"]}}"#;

impl Runner for Stand {
    fn run(&self, _: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        let line = words.join(" ");
        if line.starts_with("lib") {
            self.lines
                .lock()
                .unwrap()
                .push(line.replace(" --format json", ""));
            while self.held.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let answer = |success: bool, stdout: String, stderr: &str| {
            Ok(Ran {
                success,
                stdout: stdout.into_bytes(),
                stderr: stderr.as_bytes().to_vec(),
            })
        };
        let about = words.last().unwrap().to_string();
        let (name, version) = about.split_once('@').unwrap_or((&about, ""));
        if words[0] == "version" {
            return answer(true, r#"{"VersionString": "1.5.1"}"#.into(), "");
        }
        if words[0] == "compile" {
            self.builds.fetch_add(1, Ordering::SeqCst);
            let sketch = Path::new(&about).join("blink.ino");
            let ino = format!("\"{}\"", sketch.display()).replace('\\', "\\\\");
            let said = self.compile.lock().unwrap().replace("\"INO\"", &ino);
            let build = words.iter().position(|w| w == "--build-path").unwrap();
            let build = PathBuf::from(&*words[build + 1]);
            std::fs::create_dir_all(&build)?;
            std::fs::write(
                build.join("blink.ino.hex"),
                ":02000000FFCF30\n:00000001FF\n",
            )?;
            return answer(!said.contains("false"), said, "");
        }
        let changes = ["install", "update-index"].contains(&&*words[1]);
        if words[1] == "list" && self.broken.load(Ordering::SeqCst) {
            return answer(false, String::new(), r#"{"error": "cannot list"}"#);
        }
        if changes && self.offline.load(Ordering::SeqCst) {
            // Some of what it needs may be there already.
            let half = ("Half".to_string(), "1.0.0".to_string());
            self.installed.lock().unwrap().push(half);
            return answer(false, String::new(), r#"{"error": "no network here"}"#);
        }
        let mut installed = self.installed.lock().unwrap();
        match &*words[1] {
            "search" if about == "nothing" => answer(true, r#"{"status": "success"}"#.into(), ""),
            "search" => answer(true, FOUND.into(), ""),
            "deps" if version == "2.5.16" => {
                answer(false, String::new(), r#"{"error": "not that one"}"#)
            }
            "deps" if name == "Servo" => answer(true, SERVO_NEEDS.into(), ""),
            "deps" => answer(true, DEPS.into(), ""),
            "list" => {
                drop(installed);
                answer(
                    true,
                    self.list(words.iter().any(|w| w == "--updatable")),
                    "",
                )
            }
            "install" => {
                installed.retain(|i| i.0 != name);
                installed.push((name.into(), version.into()));
                answer(true, String::new(), "")
            }
            "uninstall" => {
                installed.retain(|i| i.0 != name);
                answer(true, String::new(), "")
            }
            _ => answer(true, String::new(), ""),
        }
    }
}

/// An Uno on a sheet whose sketch is `blink/blink.ino`, in a folder of the test's own.
fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-libs-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("blink")).unwrap();
    std::fs::write(dir.join("blink/blink.ino"), SKETCH).unwrap();
    std::fs::write(dir.join("blink/start.s"), "nop\n").unwrap();
    std::fs::write(dir.join(PROGRAM), "").unwrap();
    let sheet = r#"format = 1

[simulation]
command = ".tran 0 1m"

[[part]]
name = "Uno1"
component = "arduino_uno"
at = [0, 0]
parameters = { firmware = "blink/blink.ino" }

[[ground]]
at = [10, 13]
"#;
    std::fs::write(dir.join("sheet.simf"), sheet).unwrap();
    dir
}

type Window = Harness<'static, SimfApp>;

/// The window on the Libraries tab, its lists read.
fn libraries(test: &str) -> (Window, Arc<Stand>, PathBuf) {
    libraries_of(test, Stand::new())
}

fn libraries_of(test: &str, stand: Arc<Stand>) -> (Window, Arc<Stand>, PathBuf) {
    let dir = folder(test);
    let mut app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
    app.set_arduino(Settings {
        cache: Some(dir.join("cache")),
        lookup: Some(Lookup {
            given: Some(dir.join(PROGRAM)),
            ..Lookup::default()
        }),
        runner: Some(stand.clone()),
        ..Settings::default()
    });
    app.set_live_clock(Arc::new(ManualClock::new()));
    let mut h = Harness::builder()
        .with_size(Vec2::new(1366.0, 768.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.step();
    h.step();
    click(&mut h, "Code");
    click(&mut h, "Libraries");
    settled(&mut h);
    (h, stand, dir)
}

fn click(h: &mut Window, label: &str) {
    h.get_by_label(label).click();
    h.step();
    h.step();
}

/// Waits for the tab's commands.
fn settled(h: &mut Window) {
    until(h, "the commands end", |app| !app.libraries_busy());
    h.step();
}

fn until(h: &mut Window, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(start.elapsed() < Duration::from_secs(30), "never: {what}");
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

fn search(h: &mut Window, text: &str) {
    h.get_by_label("Search libraries").focus();
    h.step();
    h.event(Event::Text(text.into()));
    h.step();
    h.key_press_modifiers(Modifiers::NONE, Key::Enter);
    h.step();
    settled(h);
}

fn text(h: &Window) -> String {
    h.state().code_text().unwrap().to_string()
}

#[test]
fn the_tab_lists_what_is_installed_under_the_code_of_a_sketch() {
    let (mut h, _, _) = libraries("list");
    h.get_by_label("Servo 1.2.0");
    h.get_by_label("Update Servo to 1.3.0");
    // One for another chip is marked, not hidden, and is up to date.
    h.get_by_label("PicoOnly 0.2.0, not made for this board");
    assert!(h.query_by_label_contains("Update PicoOnly").is_none());
    // Nothing was built yet.
    h.get_by_label("Known after a build.");
    // On the Circuit tab there is no file to include into.
    click(&mut h, "Circuit");
    assert!(h.query_by_label("Libraries").is_none());
}

#[test]
fn a_search_shows_who_made_each_library_and_what_it_brings() {
    let (mut h, stand, _) = libraries("search");
    search(&mut h, "oled");
    assert_eq!(
        stand.lines(),
        ["lib search --omit-releases-details -- oled"]
    );
    h.get_by_label("PicoOled, Ann, not made for this board");
    click(&mut h, "Adafruit SSD1306, Adafruit");
    settled(&mut h);
    h.get_by_label("By Adafruit. SSD1306 oled driver library");
    h.get_by_label(
        "Also installs Adafruit GFX Library, which it needs, and changes Adafruit BusIO from \
         1.16.0 to 1.17.4, for your other sketches too.",
    );
    assert_eq!(stand.lines()[1], "lib deps -- Adafruit SSD1306@2.5.17");
    click(&mut h, "Install");
    settled(&mut h);
    assert_eq!(stand.lines()[2], "lib install -- Adafruit SSD1306@2.5.17");
    assert_eq!(
        h.state().status(),
        Some("Installed Adafruit SSD1306 2.5.17")
    );
    h.get_by_label("Adafruit SSD1306 2.5.17");
}

#[test]
fn nothing_found_and_nothing_asked() {
    let (mut h, stand, _) = libraries("nothing");
    search(&mut h, "nothing");
    h.get_by_label("No library matches `nothing`.");
    assert_eq!(stand.lines().len(), 1);
    // An empty search would list all ten thousand.
    let (mut h, stand, _) = libraries("empty");
    search(&mut h, "  ");
    assert!(stand.lines().is_empty());
}

#[test]
fn removing_and_updating_say_that_other_sketches_change_and_ask() {
    let (mut h, stand, _) = libraries("remove");
    click(&mut h, "Remove Servo");
    h.get_by_label_contains("Your other sketches may use it");
    h.get_by_label_contains("stay installed");
    click(&mut h, "Cancel");
    assert!(stand.lines().is_empty());
    click(&mut h, "Update Servo to 1.3.0");
    settled(&mut h);
    h.get_by_label_contains("Your other sketches will use it too");
    h.get_by_label("Also installs Timers, which it needs.");
    click(&mut h, "Update");
    settled(&mut h);
    assert_eq!(
        stand.lines(),
        ["lib deps -- Servo@1.3.0", "lib install -- Servo@1.3.0"]
    );
    h.get_by_label("Servo 1.3.0");
    assert!(h.query_by_label("Update Servo to 1.3.0").is_none());
    click(&mut h, "Remove Servo");
    click(&mut h, "Remove");
    settled(&mut h);
    assert_eq!(stand.lines()[2], "lib uninstall -- Servo");
    assert!(h.query_by_label("Servo 1.3.0").is_none());
    assert_eq!(h.state().status(), Some("Removed Servo"));
}

#[test]
fn a_refusal_is_shown_in_arduino_clis_words() {
    let (mut h, stand, _) = libraries("offline");
    search(&mut h, "oled");
    click(&mut h, "Adafruit SSD1306, Adafruit");
    settled(&mut h);
    stand.offline.store(true, Ordering::SeqCst);
    click(&mut h, "Install");
    settled(&mut h);
    h.get_by_label("no network here");
    assert_eq!(h.state().status(), Some("Error: no network here"));
    // The next command that goes well takes it away.
    stand.offline.store(false, Ordering::SeqCst);
    click(&mut h, "Update the list");
    settled(&mut h);
    assert!(h.query_by_label("no network here").is_none());
    // What was found is looked for again in the new list.
    let lines = stand.lines();
    let search = "lib search --omit-releases-details -- oled";
    assert_eq!(lines[lines.len() - 2..], ["lib update-index", search]);
}

#[test]
fn include_adds_the_headers_once_above_the_code() {
    let (mut h, _, _) = libraries("include");
    click(&mut h, "Include Servo");
    let with = format!("#include <Servo.h>\n#include <ServoExtra.h>\n{SKETCH}");
    assert_eq!(text(&h), with);
    click(&mut h, "Include Servo");
    assert_eq!(text(&h), with);
    assert_eq!(h.state().status(), Some("blink.ino includes Servo already"));
    // One step to take back.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.step();
    h.step();
    assert_eq!(text(&h), SKETCH);
    // Not into a file that is not C or C++.
    click(&mut h, "start.s");
    click(&mut h, "Include Servo");
    assert_eq!(text(&h), "nop\n");
}

#[test]
fn a_missing_header_offers_to_find_its_library() {
    let (mut h, stand, dir) = libraries("missing");
    h.state_mut().play();
    until(&mut h, "the build fails", |app| !app.is_live());
    h.step();
    let said: Vec<String> = h
        .state()
        .messages()
        .iter()
        .map(|m| m.text.clone())
        .collect();
    assert!(
        said[1].starts_with("error: blink.ino:2:10: fatal error: Adafruit_SSD1306.h: No such file"),
        "{said:?} in {}",
        dir.display()
    );
    assert_eq!(h.query_all_by_label("Find a library").count(), 1);
    click(&mut h, "Circuit");
    click(&mut h, "Find a library");
    settled(&mut h);
    assert!(h.state().code_shown());
    assert_eq!(h.state().drawer(), Drawer::Libraries);
    assert_eq!(
        stand.lines(),
        ["lib search --omit-releases-details -- Adafruit_SSD1306"]
    );
    h.get_by_label("Adafruit SSD1306, Adafruit");
}

#[test]
fn a_build_says_which_libraries_the_sketch_used() {
    let (mut h, stand, dir) = libraries("used");
    *stand.compile.lock().unwrap() = BUILT.into();
    h.state_mut().play();
    until(&mut h, "it runs", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    h.state_mut().stop();
    h.state_mut().wait_for_live();
    h.state_mut().show_drawer(Drawer::Libraries);
    h.step();
    h.step();
    h.get_by_label("EEPROM 2.0, comes with the board");
    // Used, and installed.
    assert_eq!(h.query_all_by_label("Servo 1.2.0").count(), 2);
    // A background build says it too; one that fails leaves what was known.
    let one = BUILT.replace("\"EEPROM\"", "\"Wire\"");
    *stand.compile.lock().unwrap() = one;
    let ino = dir.join("blink/blink.ino");
    let save = |h: &mut Window, seconds: u64| {
        let later = std::time::SystemTime::now() + Duration::from_secs(seconds);
        let file = std::fs::File::options().write(true).open(&ino).unwrap();
        file.set_modified(later).unwrap();
        h.state_mut().check_firmware();
        until(h, "it builds", |app| !app.is_building());
        h.state_mut().show_drawer(Drawer::Libraries);
        h.step();
        h.step();
    };
    save(&mut h, 10);
    h.get_by_label("Wire 2.0, comes with the board");
    *stand.compile.lock().unwrap() = MISSING.into();
    save(&mut h, 20);
    h.get_by_label("Wire 2.0, comes with the board");
}

#[test]
fn an_answer_about_another_version_is_not_taken_for_this_one() {
    let (mut h, stand, _) = libraries("version");
    search(&mut h, "oled");
    stand.held.store(true, Ordering::SeqCst);
    click(&mut h, "Adafruit SSD1306, Adafruit");
    // Not before what it brings is known.
    click(&mut h, "Install");
    assert!(!h.state().status().unwrap_or("").contains("Installing"));
    h.get_by_value("2.5.17").click();
    h.step();
    h.step();
    click(&mut h, "2.5.16");
    stand.held.store(false, Ordering::SeqCst);
    settled(&mut h);
    h.get_by_label("not that one");
    assert!(h.query_by_label_contains("Also installs").is_none());
    click(&mut h, "Install");
    settled(&mut h);
    let deps = "lib deps -- Adafruit SSD1306@2.5.1";
    assert_eq!(stand.lines()[1..], [format!("{deps}7"), format!("{deps}6")]);
}

#[test]
fn of_the_questions_that_wait_only_the_last_is_asked() {
    let (mut h, stand, _) = libraries("last");
    search(&mut h, "oled");
    stand.held.store(true, Ordering::SeqCst);
    click(&mut h, "Adafruit SSD1306, Adafruit");
    click(&mut h, "PicoOled, Ann, not made for this board");
    click(&mut h, "Adafruit SSD1306, Adafruit");
    stand.held.store(false, Ordering::SeqCst);
    settled(&mut h);
    let deps = "lib deps -- Adafruit SSD1306@2.5.17";
    assert_eq!(stand.lines()[1..], [deps, deps]);
}

#[test]
fn installing_over_another_version_asks_first() {
    let (mut h, stand, _) = libraries("over");
    let have = ("Adafruit SSD1306".to_string(), "2.5.15".to_string());
    stand.installed.lock().unwrap().push(have);
    // The lists are read again after a change.
    click(&mut h, "Update the list");
    settled(&mut h);
    search(&mut h, "oled");
    click(&mut h, "Adafruit SSD1306, Adafruit");
    settled(&mut h);
    click(&mut h, "Install");
    h.get_by_label("Adafruit SSD1306 2.5.15 to 2.5.17?");
    let installs = |s: &Stand| s.lines().iter().filter(|l| l.contains("install")).count();
    settled(&mut h);
    assert_eq!(installs(&stand), 0);
    click(&mut h, "Update");
    settled(&mut h);
    assert_eq!(installs(&stand), 1);
    h.get_by_label("Adafruit SSD1306 2.5.17");
}

#[test]
fn the_window_goes_on_while_a_command_runs_and_one_change_at_a_time() {
    let (mut h, stand, _) = libraries("busy");
    stand.held.store(true, Ordering::SeqCst);
    click(&mut h, "Remove Servo");
    click(&mut h, "Remove");
    assert_eq!(h.state().status(), Some("Removing Servo…"));
    // Another change waits for this one: its button does nothing.
    click(&mut h, "Remove PicoOnly");
    assert!(h.query_by_label("Cancel").is_none());
    // The code can be typed.
    h.get_by_label("Code of blink.ino").focus();
    h.step();
    h.event(Event::Text("x".into()));
    h.step();
    h.step();
    assert!(text(&h).contains('x'));
    stand.held.store(false, Ordering::SeqCst);
    settled(&mut h);
    assert_eq!(stand.lines(), ["lib uninstall -- Servo"]);
}

#[test]
fn a_question_stays_when_the_drawer_shows_another_tab() {
    let (mut h, stand, _) = libraries("question");
    click(&mut h, "Remove Servo");
    // As a build that fails does: the keys are the question's as long as it is open.
    h.state_mut().show_drawer(Drawer::Messages);
    h.step();
    h.step();
    h.get_by_label_contains("Your other sketches may use it");
    click(&mut h, "Cancel");
    h.step();
    h.get_by_label("Code of blink.ino").focus();
    h.step();
    h.event(Event::Text("// x\n".into()));
    h.step();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.step();
    h.step();
    assert!(h.state().unsaved_code().is_empty());
    assert!(stand.lines().is_empty());
}

#[test]
fn why_the_list_was_not_updated_stays() {
    let (mut h, stand, _) = libraries("update");
    search(&mut h, "oled");
    stand.offline.store(true, Ordering::SeqCst);
    click(&mut h, "Update the list");
    settled(&mut h);
    h.get_by_label("no network here");
    // What a change that failed did all the same is shown.
    h.get_by_label("Half 1.0.0");
    // The next thing asked for takes it away.
    click(&mut h, "Search");
    settled(&mut h);
    assert!(h.query_by_label("no network here").is_none());
}

#[test]
fn what_is_installed_is_read_again_when_the_tab_is_opened() {
    let stand = Stand::new();
    stand.broken.store(true, Ordering::SeqCst);
    let (mut h, stand, _) = libraries_of("again", stand);
    h.get_by_label("cannot list");
    h.get_by_label("Not known.");
    // Asked once, not at every frame.
    let lists = |s: &Stand| {
        let lines = s.lines.lock().unwrap();
        lines.iter().filter(|l| l.starts_with("lib list")).count()
    };
    assert_eq!(lists(&stand), 1);
    stand.broken.store(false, Ordering::SeqCst);
    click(&mut h, "Circuit");
    click(&mut h, "Code");
    click(&mut h, "Libraries");
    settled(&mut h);
    h.get_by_label("Servo 1.2.0");
    assert!(h.query_by_label("cannot list").is_none());
    // As by the Arduino IDE, in another window.
    let new = ("Another".to_string(), "3.0.0".to_string());
    stand.installed.lock().unwrap().push(new);
    h.event(Event::WindowFocused(true));
    h.step();
    settled(&mut h);
    h.get_by_label("Another 3.0.0");
    assert_eq!(lists(&stand), 5);
}

#[test]
fn a_question_leaves_what_is_asked_of_the_one_chosen() {
    let (mut h, stand, _) = libraries("both");
    search(&mut h, "oled");
    stand.held.store(true, Ordering::SeqCst);
    click(&mut h, "Search");
    click(&mut h, "Adafruit SSD1306, Adafruit");
    click(&mut h, "Update Servo to 1.3.0");
    stand.held.store(false, Ordering::SeqCst);
    settled(&mut h);
    h.get_by_label("Also installs Timers, which it needs.");
    click(&mut h, "Cancel");
    click(&mut h, "Install");
    settled(&mut h);
    let last = stand.lines().pop().unwrap();
    assert_eq!(last, "lib deps -- Adafruit SSD1306@2.5.17");
    h.get_by_label("Adafruit SSD1306 2.5.17");
}

#[test]
fn a_save_says_that_its_build_waits_for_the_command() {
    let (mut h, stand, _) = libraries("waits");
    h.state_mut().check_firmware();
    let builds = || stand.builds.load(Ordering::SeqCst);
    let before = builds();
    stand.held.store(true, Ordering::SeqCst);
    click(&mut h, "Remove Servo");
    click(&mut h, "Remove");
    h.step();
    h.get_by_label("Code of blink.ino").focus();
    h.step();
    h.event(Event::Text("// x\n".into()));
    h.step();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.step();
    assert_eq!(
        h.state().status(),
        Some("Saved blink.ino: it is built when the Libraries tab's command ends")
    );
    assert!(!h.state().is_building());
    assert_eq!(builds(), before);
    stand.held.store(false, Ordering::SeqCst);
    settled(&mut h);
    // The window's own look, each second, may have come first: built once in any case.
    h.state_mut().check_firmware();
    until(&mut h, "it is built", |app| !app.is_building());
    assert_eq!(builds(), before + 1);
}

#[test]
fn what_ends_after_another_circuit_was_opened_says_nothing_there() {
    let (mut h, stand, dir) = libraries("late");
    search(&mut h, "oled");
    stand.held.store(true, Ordering::SeqCst);
    click(&mut h, "Remove Servo");
    click(&mut h, "Remove");
    h.state_mut().open(&dir.join("sheet.simf"));
    h.step();
    let said = h.state().status().map(str::to_string);
    click(&mut h, "Code");
    click(&mut h, "Libraries");
    assert!(h.query_by_label("Adafruit SSD1306, Adafruit").is_none());
    stand.held.store(false, Ordering::SeqCst);
    settled(&mut h);
    assert_eq!(h.state().status().map(str::to_string), said);
    // It was done, and the lists were read after it.
    h.get_by_label("PicoOnly 0.2.0, not made for this board");
    assert!(h.query_by_label("Servo 1.2.0").is_none());
}
