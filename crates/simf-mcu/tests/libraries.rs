//! Arduino libraries through arduino-cli: its command lines, and its answers, recorded
//! from arduino-cli 1.5.1 with a scratch sketchbook (`tests/arduino/lib-*.json`, cut to a
//! few libraries).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use simf_mcu::arduino::{ArduinoCli, CompileError, Compiler, Libraries, Origin, Ran, Runner};
use simf_mcu::arduino::{Need, Used, runs_on};

fn recorded(name: &str) -> String {
    let file = format!("tests/arduino/{name}.json");
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap()
}

/// Answers each command that has `words` in its line with `(success, stdout, stderr)`,
/// and keeps the lines.
#[derive(Debug, Default)]
struct Stand {
    answers: Vec<(&'static str, bool, String, String)>,
    lines: Mutex<Vec<String>>,
}

impl Stand {
    fn says(mut self, words: &'static str, stdout: &str) -> Self {
        self.answers
            .push((words, true, stdout.into(), String::new()));
        self
    }

    fn fails(mut self, words: &'static str, stderr: &str) -> Self {
        self.answers
            .push((words, false, String::new(), stderr.into()));
        self
    }

    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }
}

impl Runner for Stand {
    fn run(&self, _: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        let line = words.join(" ");
        self.lines.lock().unwrap().push(line.clone());
        let found = self.answers.iter().find(|a| line.contains(a.0));
        let (_, success, stdout, stderr) = found.unwrap_or_else(|| panic!("no answer to `{line}`"));
        Ok(Ran {
            success: *success,
            stdout: stdout.clone().into_bytes(),
            stderr: stderr.clone().into_bytes(),
        })
    }
}

fn cli(config: Option<&str>) -> ArduinoCli {
    ArduinoCli {
        program: PathBuf::from("arduino-cli-here"),
        origin: Origin::Path,
        config: config.map(PathBuf::from),
    }
}

fn libraries(stand: Stand) -> (Libraries, Arc<Stand>) {
    let stand = Arc::new(stand);
    (Libraries::with(cli(None), stand.clone()), stand)
}

#[test]
fn a_search_gives_each_library_with_its_versions_the_newest_first() {
    let (l, stand) = libraries(Stand::default().says("search", &recorded("lib-search")));
    let found = l.search("--servo").unwrap();
    // What is looked for is never read as an option.
    assert_eq!(
        stand.lines(),
        ["lib search --omit-releases-details --format json -- --servo"]
    );
    assert_eq!(found.len(), 2);
    let servo = &found[0];
    assert_eq!(servo.name, "Servo");
    assert_eq!(servo.author, "Michael Margolis, Arduino");
    assert_eq!(
        servo.sentence,
        "Allows Arduino boards to control a variety of servo motors."
    );
    assert_eq!(servo.versions.len(), 17);
    assert_eq!(servo.versions[..2], ["1.3.0", "1.2.2"]);
    assert!(runs_on(&servo.architectures, "arduino:avr:uno"));
    // An address is not part of an author's name.
    assert_eq!(found[1].author, "Alexander Entinger");
    assert_eq!(found[1].architectures, ["rp2040"]);
    assert!(!runs_on(&found[1].architectures, "arduino:avr:uno"));
}

#[test]
fn a_search_that_finds_nothing_is_an_empty_list() {
    let (l, _) = libraries(Stand::default().says("search", &recorded("lib-search-none")));
    assert_eq!(l.search("zzqqxxyy"), Ok(Vec::new()));
}

#[test]
fn a_library_runs_on_the_architectures_it_names_or_on_all() {
    let on = |a: &[&str], board: &str| {
        let a: Vec<String> = a.iter().map(|a| a.to_string()).collect();
        runs_on(&a, board)
    };
    assert!(on(&["sam", "AVR"], "arduino:avr:uno"));
    assert!(on(&["*"], "arduino:avr:uno"));
    assert!(on(&[], "arduino:avr:uno"));
    assert!(on(&["avr"], "arduino:avr:nano:cpu=atmega328old"));
    assert!(!on(&["megaavr"], "arduino:avr:uno"));
}

#[test]
fn the_installed_libraries_have_their_headers_and_the_newer_version() {
    let stand = Stand::default()
        .says("--updatable", &recorded("lib-list-updatable"))
        .says("list", &recorded("lib-list"));
    let (l, _) = libraries(stand);
    let installed = l.installed().unwrap();
    let names: Vec<&str> = installed.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Adafruit BusIO",
            "Adafruit GFX Library",
            "Adafruit SSD1306",
            "Servo"
        ]
    );
    let servo = &installed[3];
    assert_eq!(servo.version, "1.2.0");
    assert_eq!(servo.newer.as_deref(), Some("1.3.0"));
    assert_eq!(servo.includes, ["Servo.h"]);
    assert!(servo.can_remove);
    assert_eq!(installed[0].newer, None);
    assert_eq!(installed[2].includes, ["Adafruit_SSD1306.h", "splash.h"]);

    // One of the IDE's own is not the user's to remove.
    let ide = recorded("lib-list").replace("\"location\": \"user\"", "\"location\": \"ide\"");
    let stand = Stand::default()
        .says("--updatable", "{\"installed_libraries\": []}")
        .says("list", &ide);
    let installed = libraries(stand).0.installed().unwrap();
    assert!(installed.iter().all(|i| !i.can_remove && i.newer.is_none()));
}

#[test]
fn what_a_library_needs_is_known_before_it_is_installed() {
    let (l, stand) = libraries(Stand::default().says("deps", &recorded("lib-deps")));
    let need = |name: &str, version: &str| Need {
        name: name.into(),
        version: version.into(),
        installed: None,
    };
    // Itself is not among them.
    assert_eq!(
        l.needs("Adafruit SSD1306", "2.5.17").unwrap(),
        [
            need("Adafruit BusIO", "1.17.4"),
            need("Adafruit GFX Library", "2.0.0")
        ]
    );
    assert_eq!(
        stand.lines(),
        ["lib deps --format json -- Adafruit SSD1306@2.5.17"]
    );
    let answer = r#"{"dependencies": [{"name": "Adafruit BusIO",
        "version_required": "1.17.4", "version_installed": "1.16.0"}]}"#;
    let (l, _) = libraries(Stand::default().says("deps", answer));
    let needs = l.needs("Adafruit GFX Library", "2.0.0").unwrap();
    assert_eq!(needs[0].installed.as_deref(), Some("1.16.0"));
}

#[test]
fn installing_removing_and_the_index_are_a_command_each() {
    // arduino-cli says nothing when they go well.
    let stand = Stand::default().says("", "");
    let l = Libraries::with(cli(Some("ide.yaml")), Arc::new(stand));
    l.install("Servo", "1.2.0").unwrap();
    let (l, stand) = libraries(Stand::default().says("", ""));
    l.install("Adafruit SSD1306", "2.5.17").unwrap();
    l.uninstall("Servo").unwrap();
    l.update_index().unwrap();
    assert_eq!(
        stand.lines(),
        [
            "lib install --format json -- Adafruit SSD1306@2.5.17",
            "lib uninstall --format json -- Servo",
            "lib update-index --format json",
        ]
    );
}

#[test]
fn the_ides_settings_are_read_by_library_commands_too() {
    let stand = Arc::new(Stand::default().says("", ""));
    let l = Libraries::with(cli(Some("ide.yaml")), stand.clone());
    l.uninstall("Servo").unwrap();
    assert_eq!(
        stand.lines(),
        ["lib uninstall --format json --config-file ide.yaml -- Servo"]
    );
}

#[test]
fn a_refusal_is_said_in_arduino_clis_words() {
    let unknown = recorded("lib-unknown");
    let (l, _) = libraries(Stand::default().fails("install", &unknown));
    let said = l.install("Nope_nope_zz", "1.0.0").unwrap_err().to_string();
    assert_eq!(
        said,
        "Error installing Nope_nope_zz: Library 'Nope_nope_zz@latest' not found"
    );
    // No network; a line of progress before the answer is not part of it.
    let offline = format!("Downloading…\n{}", recorded("lib-offline"));
    let (l, _) = libraries(Stand::default().fails("install", &offline));
    let said = l.install("Servo", "1.3.0").unwrap_err().to_string();
    assert!(
        said.starts_with("Error installing Servo: Can't download library: "),
        "{said}"
    );
    // Words that are not JSON are said as they are.
    let (l, _) = libraries(Stand::default().fails("search", "no such config\n"));
    assert_eq!(l.search("x").unwrap_err().to_string(), "no such config");
}

#[test]
fn an_answer_that_is_not_json_is_an_error() {
    let (l, _) = libraries(Stand::default().says("", "Name  Installed\n"));
    for refused in [
        l.search("x").err(),
        l.installed().err(),
        l.needs("x", "1").err(),
    ] {
        assert!(
            matches!(&refused, Some(CompileError::Unreadable { output, .. })
                if output == "Name  Installed"),
            "{refused:?}"
        );
    }
}

#[test]
fn the_indexs_date_is_its_files() {
    let dir = std::env::temp_dir().join(format!("simf-index-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let answer = serde_json::to_string(&dir.to_string_lossy()).unwrap();
    let (l, _) = libraries(Stand::default().says("config get directories.data", &answer));
    let _ = std::fs::remove_file(dir.join("library_index.json"));
    assert_eq!(l.index_date(), None);
    std::fs::write(dir.join("library_index.json"), "{}").unwrap();
    let date = std::fs::metadata(dir.join("library_index.json"))
        .and_then(|m| m.modified())
        .unwrap();
    assert_eq!(l.index_date(), Some(date));
}

#[test]
fn a_build_names_the_libraries_it_used() {
    let dir = std::env::temp_dir().join(format!("simf-used-{}", std::process::id()));
    let sketch = dir.join("srv");
    std::fs::create_dir_all(&sketch).unwrap();
    std::fs::write(sketch.join("srv.ino"), "").unwrap();
    let compile = |answer: String| {
        let stand = Stand::default()
            .says("compile", &answer)
            .says("version", &recorded("version"));
        Compiler::with(cli(None), dir.join("cache"), Arc::new(stand))
            .compile(&sketch, "arduino:avr:uno")
            .unwrap()
            .libraries
    };
    let used = |with_board| Used {
        name: "Servo".into(),
        version: "1.2.0".into(),
        with_board,
    };
    let answer = recorded("compile-with-library");
    assert_eq!(compile(answer.clone()), [used(false)]);
    let board = answer.replace("\"location\": \"user\"", "\"location\": \"platform\"");
    assert_eq!(compile(board), [used(true)]);
    assert!(compile(recorded("compile-ok")).is_empty());
}

/// Says when two commands run at once.
#[derive(Debug, Default)]
struct Alone {
    busy: AtomicBool,
    overlapped: AtomicBool,
}

impl Runner for Alone {
    fn run(&self, _: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        // It reads no library: it may run beside anything.
        if args[0] == "version" {
            return Ok(Ran {
                success: true,
                stdout: recorded("version").into_bytes(),
                stderr: Vec::new(),
            });
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            self.overlapped.store(true, Ordering::SeqCst);
        }
        std::thread::sleep(Duration::from_millis(30));
        self.busy.store(false, Ordering::SeqCst);
        let stdout = match args[0].to_str() {
            Some("compile") => recorded("compile-ok"),
            _ => String::new(),
        };
        Ok(Ran {
            success: true,
            stdout: stdout.into_bytes(),
            stderr: Vec::new(),
        })
    }
}

#[test]
fn no_library_command_runs_during_a_build() {
    let dir = std::env::temp_dir().join(format!("simf-alone-{}", std::process::id()));
    let sketch = dir.join("blink");
    std::fs::create_dir_all(&sketch).unwrap();
    std::fs::write(sketch.join("blink.ino"), "").unwrap();
    let runner = Arc::new(Alone::default());
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                Compiler::with(cli(None), dir.join("cache"), runner.clone())
                    .compile(&sketch, "arduino:avr:uno")
                    .unwrap()
            });
            s.spawn(|| {
                let l = Libraries::with(cli(None), runner.clone());
                l.install("Servo", "1.3.0").unwrap();
                l.uninstall("Servo").unwrap();
            });
        }
    });
    assert!(!runner.overlapped.load(Ordering::SeqCst));
}
