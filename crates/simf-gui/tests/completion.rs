//! Completion and explanations in the Code tab. The language servers, arduino-cli and
//! rustup are stand-ins; the tests with the real ones are ignored.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, PipeWriter, Write, pipe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};
use simf_gui::run::{ManualClock, State};
use simf_gui::{Link, Reads, Servers, Setup, SimfApp};
use simf_netlist::arduino::{Lookup, PROGRAM, Ran, Runner, Settings};
use simf_schematic::Document;

const SKETCH: &str = "// Prints.\nvoid setup() {\n  Serial\n}\nvoid loop() {}\n";

/// A language server of the test's own.
#[derive(Clone)]
struct Stand {
    heard: Arc<Mutex<Vec<Value>>>,
    items: Arc<Mutex<Value>>,
    /// Whether it has read the project (rust-analyzer).
    ready: Arc<AtomicBool>,
    /// Whether it keeps its answers.
    held: Arc<AtomicBool>,
}

/// How clangd says it: a space before a name that needs no `#include`, and `$0` where the
/// cursor goes.
fn items() -> Value {
    let item = |label: &str, name: &str, detail: &str, sort: &str| json!({"label": label, "kind": 2, "insertText": format!("{name}($0)"), "insertTextFormat": 2, "detail": detail, "sortText": sort});
    json!([
        item(" write(uint8_t c)", "write", "size_t", "1"),
        item(" print(int n)", "print", "size_t", "2"),
        item(" println(int n)", "println", "size_t", "3"),
        item(" begin(unsigned long baud)", "begin", "void", "4"),
    ])
}

fn send(to: &mut PipeWriter, mut message: Value) {
    message["jsonrpc"] = "2.0".into();
    let body = message.to_string();
    let _ = write!(to, "Content-Length: {}\r\n\r\n{body}", body.len());
}

fn receive(from: &mut impl BufRead) -> Option<Value> {
    let mut head = String::new();
    from.read_line(&mut head).ok()?;
    let length: usize = head.trim().strip_prefix("Content-Length: ")?.parse().ok()?;
    from.read_line(&mut head).ok()?;
    let mut body = vec![0; length];
    from.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

impl Stand {
    fn new() -> Self {
        Self {
            heard: Arc::default(),
            items: Arc::new(Mutex::new(items())),
            ready: Arc::new(AtomicBool::new(true)),
            held: Arc::default(),
        }
    }

    fn setup(&self, name: &str, reads: Reads) -> Setup {
        let stand = self.clone();
        Setup {
            name: name.into(),
            start: Arc::new(move || Ok(stand.link(reads))),
            root: None,
            options: Value::Null,
            reads,
        }
    }

    fn link(&self, reads: Reads) -> Link {
        let (theirs, to_them) = pipe().unwrap();
        let (from_them, mut says) = pipe().unwrap();
        let stand = self.clone();
        std::thread::spawn(move || {
            let mut from = BufReader::new(theirs);
            while let Some(m) = receive(&mut from) {
                stand.heard.lock().unwrap().push(m.clone());
                let id = m["id"].clone();
                let doc = &m["params"]["textDocument"]["uri"];
                match m["method"].as_str().unwrap_or("") {
                    "initialize" => {
                        send(&mut says, json!({"id": id, "result": {}}));
                        if reads == Reads::TheProject {
                            while !stand.ready.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(1));
                            }
                            send(
                                &mut says,
                                json!({"method": "experimental/serverStatus",
                                    "params": {"quiescent": true}}),
                            );
                        }
                    }
                    "textDocument/didOpen" | "textDocument/didChange" => send(
                        &mut says,
                        json!({"method": "textDocument/publishDiagnostics",
                            "params": {"uri": doc, "diagnostics": [{"message": "no such thing"}]}}),
                    ),
                    "textDocument/completion" => {
                        while stand.held.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        let mut items = stand.items.lock().unwrap().clone();
                        // An `after` is a range up to so far after the cursor.
                        for i in items.as_array_mut().unwrap() {
                            if let Some(after) = i["after"].as_u64() {
                                let at = &m["params"]["position"];
                                let mut end = at.clone();
                                end["character"] =
                                    (at["character"].as_u64().unwrap() + after).into();
                                i["textEdit"] = json!({"newText": i["insertText"],
                                    "range": {"start": at, "end": end}});
                            }
                        }
                        send(&mut says, json!({"id": id, "result": {"items": items}}));
                    }
                    "textDocument/hover" => send(
                        &mut says,
                        json!({"id": id, "result": {"contents": {"value": "instance Serial\n\nThe port."}}}),
                    ),
                    _ => {}
                }
            }
        });
        Link {
            reader: Box::new(from_them),
            writer: Box::new(to_them),
            child: None,
        }
    }

    fn heard(&self, method: &str) -> Vec<Value> {
        let heard = self.heard.lock().unwrap();
        let of = heard.iter().filter(|m| m["method"] == method);
        of.map(|m| m["params"].clone()).collect()
    }

    /// The text of the file whose URI ends in `name`, as last told, and the line asked
    /// about last of the kind `method` up to the place asked.
    fn asked(&self, method: &str) -> String {
        let last = self.heard(method).pop().expect("a question");
        let uri = &last["textDocument"]["uri"];
        let text = self.text(uri.as_str().unwrap());
        let line = last["position"]["line"].as_u64().unwrap() as usize;
        let character = last["position"]["character"].as_u64().unwrap() as usize;
        text.lines()
            .nth(line)
            .unwrap()
            .chars()
            .take(character)
            .collect()
    }

    fn text(&self, uri: &str) -> String {
        let heard = self.heard.lock().unwrap();
        let of = |m: &Value| {
            let doc = &m["params"]["textDocument"];
            doc["uri"]
                .as_str()
                .is_some_and(|u| u.ends_with(uri))
                .then(|| {
                    let changed = m["params"]["contentChanges"][0]["text"].as_str();
                    changed.or(doc["text"].as_str()).map(String::from)
                })?
        };
        heard.iter().filter_map(of).next_back().unwrap_or_default()
    }
}

/// arduino-cli and the compiler: the boards whose flags were asked for.
#[derive(Debug, Default)]
struct Cli {
    asked: Mutex<Vec<String>>,
    fails: AtomicBool,
}

impl Runner for Cli {
    fn run(&self, _: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        let answer = |success: bool, stdout: &str| {
            Ok(Ran {
                success,
                stdout: stdout.into(),
                stderr: Vec::new(),
            })
        };
        match &*words[0] {
            "version" => answer(true, r#"{"VersionString": "1.5.1"}"#),
            "compile" => {
                assert!(words.iter().any(|w| w == "--only-compilation-database"));
                let after = |name: &str| {
                    let at = words.iter().position(|w| w == name).unwrap();
                    words[at + 1].to_string()
                };
                let board = after("--fqbn");
                self.asked.lock().unwrap().push(board.clone());
                if self.fails.load(Ordering::SeqCst) {
                    return answer(false, r#"{"success": false, "error": "no core"}"#);
                }
                let build = PathBuf::from(after("--build-path"));
                std::fs::create_dir_all(&build)?;
                let entry = json!([{"file": "/b/a.ino.cpp", "arguments":
                    ["/avr/bin/avr-g++", "-c", format!("-DFOR={board}"), "/b/a.ino.cpp"]}]);
                std::fs::write(build.join("compile_commands.json"), entry.to_string())?;
                answer(true, r#"{"success": true}"#)
            }
            _ => answer(true, ""),
        }
    }
}

type Window = Harness<'static, SimfApp>;

struct Test {
    h: Window,
    clangd: Stand,
    rust: Stand,
    cli: Arc<Cli>,
    dir: PathBuf,
}

const RUST_MISSING: &str = "not here: run `rustup component add rust-analyzer`";

/// A window with an Uno running `blink` and an ESP32-C3 running the project `fw`, on the
/// Code tab with the Uno's sketch shown. `with` says whether there is a clangd.
fn test_with(name: &str, with: bool) -> Test {
    let dir = std::env::temp_dir().join(format!("simf-gui-lsp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("blink")).unwrap();
    std::fs::create_dir_all(dir.join("fw/src")).unwrap();
    let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    write("blink/blink.ino", SKETCH);
    write("blink/more.ino", "int helper(int a) {\n  return a;\n}\n");
    write("blink/pins.h", "#define LED 9\n");
    write("fw/Cargo.toml", "[package]\nname = \"fw\"\n");
    write("fw/src/main.rs", "fn main() {\n    led\n}\n");
    write(PROGRAM, "");
    let sheet = "format = 1\n\n[simulation]\ncommand = \".tran 0 1m\"\n\n[[part]]\nname = \"Uno1\"\ncomponent = \"arduino_uno\"\nat = [0, 0]\nparameters = { firmware = \"blink\", board = \"none:none:none\" }\n\n[[part]]\nname = \"U2\"\ncomponent = \"esp32c3_devkit\"\nat = [40, 0]\nparameters = { firmware = \"fw\" }\n\n[[ground]]\nat = [10, 13]\n";
    write("sheet.simf", sheet);
    let (clangd, rust) = (Stand::new(), Stand::new());
    let cli = Arc::new(Cli::default());
    let mut app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
    app.set_arduino(Settings {
        cache: Some(dir.join("cache")),
        lookup: Some(Lookup {
            given: Some(dir.join(PROGRAM)),
            ..Lookup::default()
        }),
        runner: Some(cli.clone()),
        ..Settings::default()
    });
    let (rusts, there) = (rust.clone(), dir.join("rust-analyzer"));
    app.set_servers(Servers {
        clangd: with.then(|| clangd.setup("clangd", Reads::AFile)),
        rust: Arc::new(move |folder| {
            assert!(folder.ends_with("fw"));
            if there.exists() {
                Ok(rusts.setup("rust-analyzer", Reads::TheProject))
            } else {
                Err(RUST_MISSING.into())
            }
        }),
    });
    app.set_live_clock(Arc::new(ManualClock::new()));
    let mut h = Harness::builder()
        .with_size(Vec2::new(1366.0, 768.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.step();
    h.step();
    click(&mut h, "Code");
    Test {
        h,
        clangd,
        rust,
        cli,
        dir,
    }
}

/// The same with clangd, which has read the sketch, and the cursor after `Serial`.
fn test(name: &str) -> Test {
    let mut t = test_with(name, true);
    let clangd = t.clangd.clone();
    until(&mut t.h, "the sketch is told", |_| {
        !clangd.heard("textDocument/didOpen").is_empty()
    });
    t.after_serial();
    t
}

impl Test {
    fn after_serial(&mut self) {
        for (modifiers, k) in [
            (Modifiers::COMMAND | Modifiers::CTRL, Key::Home),
            (Modifiers::NONE, Key::ArrowDown),
            (Modifiers::NONE, Key::ArrowDown),
            (Modifiers::NONE, Key::End),
        ] {
            key(&mut self.h, modifiers, k);
        }
    }

    fn names(&self) -> Vec<String> {
        self.h.state().completions().0
    }

    fn offered(&mut self) {
        until(&mut self.h, "names are offered", |a| {
            !a.completions().0.is_empty()
        });
    }

    fn code(&self) -> String {
        self.h.state().code_text().unwrap().to_string()
    }

    /// The centre of the letter `column` of the line `line`, counted from 0.
    fn letter(&self, file: &str, line: usize, column: usize) -> Pos2 {
        let field = self.h.get_by_label(&format!("Code of {file}")).rect();
        let width = 14.5 * 0.6;
        field.min
            + Vec2::new(
                10.0 + (column as f32 + 0.5) * width,
                8.0 + line as f32 * 22.0 + 11.0,
            )
    }
}

const NONE: Modifiers = Modifiers::NONE;

fn click(h: &mut Window, label: &str) {
    h.get_by_label(label).click();
    h.step();
    h.step();
    h.step();
}

fn key(h: &mut Window, modifiers: Modifiers, key: Key) {
    h.key_press_modifiers(modifiers, key);
    h.step();
    h.step();
}

fn text(h: &mut Window, text: &str) {
    h.event(Event::Text(text.into()));
    h.step();
}

fn until(h: &mut Window, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    until_in(10, h, what, ok);
}

fn until_in(seconds: u64, h: &mut Window, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        let taken = start.elapsed().as_secs();
        assert!(
            taken < seconds,
            "never: {what}: {:?}",
            h.state().completions()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// Lets what may come come.
fn wait(h: &mut Window) {
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(3));
        h.step();
    }
}

const ALL: [&str; 4] = [
    "write(uint8_t c)",
    "print(int n)",
    "println(int n)",
    "begin(unsigned long baud)",
];

#[test]
fn names_are_offered_after_a_point_and_as_they_are_typed() {
    let mut t = test("typed");
    text(&mut t.h, ".");
    t.offered();
    assert_eq!(t.names(), ALL);
    // clangd has the text as it is typed, in the one C++ file the sketch makes.
    assert_eq!(t.clangd.asked("textDocument/completion"), "  Serial.");
    let told = t.clangd.text("/blink/blink.ino.cpp");
    assert!(told.contains("int helper(int a);\n"), "{told}");
    assert!(told.contains("  return a;\n"), "{told}");
    text(&mut t.h, "p");
    assert_eq!(t.names(), ["print(int n)", "println(int n)"]);
    text(&mut t.h, "rintl");
    assert_eq!(t.names(), ["println(int n)"]);
    key(&mut t.h, NONE, Key::Tab);
    assert_eq!(t.code(), SKETCH.replace("Serial", "Serial.println()"));
    assert!(t.names().is_empty());
    // One step, taken back at once; the text has the keys still.
    key(&mut t.h, Modifiers::COMMAND, Key::Z);
    assert_eq!(t.code(), SKETCH.replace("Serial", "Serial.printl"));
    // A name of the text's own, from its first letter.
    text(&mut t.h, " w");
    t.offered();
    assert_eq!(t.names(), ["write(uint8_t c)"]);
    // What is said wrong of the sketch is clangd's view, and is not shown.
    assert!(t.h.state().code_marks().iter().all(|m| m.1.is_empty()));
}

#[test]
fn the_keys_choose_accept_and_close() {
    let mut t = test("keys");
    text(&mut t.h, ".");
    t.offered();
    let chosen = |t: &Test| t.h.state().completions().1;
    let at = |t: &Test| t.h.state().code_selection();
    let cursor = at(&t);
    key(&mut t.h, NONE, Key::ArrowUp);
    assert_eq!(chosen(&t), 3);
    key(&mut t.h, NONE, Key::ArrowDown);
    assert_eq!(chosen(&t), 0);
    key(&mut t.h, NONE, Key::ArrowDown);
    assert_eq!(chosen(&t), 1);
    assert_eq!(at(&t), cursor);
    // Another letter: the best one again.
    t.clangd.held.store(true, Ordering::SeqCst);
    text(&mut t.h, "p");
    assert_eq!((t.names()[0].as_str(), chosen(&t)), ("print(int n)", 0));
    key(&mut t.h, NONE, Key::ArrowDown);
    // What was chosen stays when the answer about the letter comes.
    t.clangd.held.store(false, Ordering::SeqCst);
    wait(&mut t.h);
    assert_eq!(chosen(&t), 1);
    key(&mut t.h, NONE, Key::Enter);
    assert_eq!(t.code(), SKETCH.replace("Serial", "Serial.println()"));

    // Esc closes it, and the code keeps the keys; it stays closed for that name.
    text(&mut t.h, " p");
    t.offered();
    key(&mut t.h, NONE, Key::Escape);
    assert!(t.names().is_empty());
    text(&mut t.h, "r");
    wait(&mut t.h);
    assert!(t.names().is_empty());
    assert_eq!(t.code(), SKETCH.replace("Serial", "Serial.println( pr)"));
    text(&mut t.h, " p");
    t.offered();
}

#[test]
fn a_key_in_the_frame_of_a_letter_acts_after_it() {
    let mut t = test("frame");
    text(&mut t.h, ".");
    t.offered();
    let tab = Event::Key {
        key: Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: NONE,
    };
    let events = [Event::Text("b".into()), tab, Event::Text("9".into())];
    t.h.input_mut().events.extend(events);
    for _ in 0..4 {
        t.h.step();
    }
    assert_eq!(t.code(), SKETCH.replace("Serial", "Serial.begin(9)"));
}

#[test]
fn esc_closes_the_popup_and_not_the_run() {
    let mut t = test_with("live", true);
    let hex = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/sketches/echo/echo.hex");
    std::fs::copy(hex, t.dir.join("fw.hex")).unwrap();
    let firmware = |t: &mut Test, file: &str| {
        t.h.state_mut().document_mut().change("firmware", |s| {
            s.parts.truncate(1);
            let parameters = &mut s.parts[0].parameters;
            parameters.insert("firmware".into(), file.into());
        });
    };
    // A run of built firmware; the sheet then names the sketch: no compiler is needed.
    firmware(&mut t, "fw.hex");
    t.h.state_mut().play();
    until(&mut t.h, "running", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    firmware(&mut t, "blink");
    t.h.state_mut().check_firmware();
    // A frame with the sketch: clangd may know it from before the run, and then nothing waits.
    t.h.step();
    let clangd = t.clangd.clone();
    until(&mut t.h, "the sketch is told", |_| {
        !clangd.heard("textDocument/didOpen").is_empty()
    });
    click(&mut t.h, "blink.ino");
    t.after_serial();
    text(&mut t.h, ".");
    t.offered();
    key(&mut t.h, NONE, Key::Escape);
    assert!(t.names().is_empty());
    // Not the code's Escape either: the next letter is typed.
    text(&mut t.h, "x");
    assert!(t.code().contains("Serial.x"));
    assert!(t.h.state().is_live());
}

#[test]
fn ctrl_space_asks_for_them_and_text_that_is_not_code_does_not() {
    let mut t = test("asked");
    for typed in [" ", "4", "2", "/", "/", "w", "."] {
        text(&mut t.h, typed);
    }
    wait(&mut t.h);
    assert!(t.names().is_empty());
    assert!(t.clangd.heard("textDocument/completion").is_empty());
    key(&mut t.h, NONE, Key::Enter);
    let code = t.code();
    key(&mut t.h, Modifiers::COMMAND | Modifiers::CTRL, Key::Space);
    t.offered();
    assert_eq!(t.names(), ALL);
    assert_eq!(t.code(), code);
    // Erasing goes on with it, and erasing alone does not open it.
    text(&mut t.h, "w");
    assert_eq!(t.names().len(), 1);
    key(&mut t.h, NONE, Key::Backspace);
    assert_eq!(t.names(), ALL);
    key(&mut t.h, NONE, Key::Escape);
    text(&mut t.h, " wr");
    key(&mut t.h, NONE, Key::Escape);
    key(&mut t.h, NONE, Key::Escape);
    t.h.get_by_label("Code of blink.ino").focus();
    t.h.step();
    let asked = t.clangd.heard("textDocument/completion").len();
    key(&mut t.h, NONE, Key::Backspace);
    wait(&mut t.h);
    assert!(t.names().is_empty());
    assert_eq!(t.clangd.heard("textDocument/completion").len(), asked);
}

#[test]
fn it_closes_when_the_cursor_goes_elsewhere_and_a_click_accepts() {
    let mut t = test("elsewhere");
    let open = |t: &mut Test| {
        text(&mut t.h, ".");
        t.offered();
    };
    open(&mut t);
    key(&mut t.h, NONE, Key::ArrowLeft);
    assert!(t.names().is_empty());
    key(&mut t.h, NONE, Key::ArrowRight);
    assert!(t.names().is_empty());
    text(&mut t.h, ";pr");
    t.offered();
    key(&mut t.h, NONE, Key::ArrowLeft);
    assert!(t.names().is_empty(), "inside the name");
    key(&mut t.h, NONE, Key::ArrowRight);
    text(&mut t.h, ";x");
    open(&mut t);
    key(&mut t.h, NONE, Key::Backspace);
    assert!(t.names().is_empty());
    open(&mut t);
    text(&mut t.h, ";");
    assert!(t.names().is_empty());
    open(&mut t);
    click(&mut t.h, "pins.h");
    assert!(t.names().is_empty());
    click(&mut t.h, "blink.ino (not saved)");
    assert!(t.names().is_empty());
    text(&mut t.h, ";y");
    let code = t.code();
    open(&mut t);
    click(&mut t.h, "println(int n)");
    assert_eq!(t.code(), code.replace(";y", ";y.println()"));
    // The keys are the text's again.
    text(&mut t.h, "1");
    assert_eq!(t.code(), code.replace(";y", ";y.println(1)"));
}

#[test]
fn it_stays_inside_the_window() {
    let mut t = test("edges");
    let line = "x".repeat(100);
    text(&mut t.h, &format!(";\n{}//{line}\nw", "\n".repeat(24)));
    t.offered();
    let rect = |t: &Test| t.h.state().completions_rect().unwrap();
    let screen = t.h.ctx.content_rect();
    assert!(screen.contains_rect(rect(&t)), "{:?}", rect(&t));
    text(&mut t.h, &format!(" {} w", "1".repeat(120)));
    t.offered();
    t.h.step();
    assert!(screen.contains_rect(rect(&t)), "{:?}", rect(&t));
    // It covers nothing of the line it is about.
    let y = |line: usize| t.letter("blink.ino", line, 0).y;
    let at = t.code().lines().position(|l| l.contains("111")).unwrap();
    let covers = rect(&t).y_range().contains(y(at));
    assert!(!covers, "{:?} {}", rect(&t), y(at));
}

#[test]
fn what_a_name_is_shows_when_the_pointer_rests_on_it() {
    let mut t = test("rest");
    let over = |t: &mut Test, line, column| {
        let at = t.letter("blink.ino", line, column);
        t.h.event(Event::PointerMoved(at));
        t.h.step();
    };
    const SAID: &str = "instance Serial\n\nThe port.";
    over(&mut t, 2, 5);
    assert!(t.clangd.heard("textDocument/hover").is_empty(), "at once");
    let clangd = t.clangd.clone();
    until(&mut t.h, "it is asked", |_| {
        !clangd.heard("textDocument/hover").is_empty()
    });
    assert_eq!(t.clangd.asked("textDocument/hover"), "  ");
    wait(&mut t.h);
    t.h.get_by_label(SAID);
    // Off the name; on none; in a comment.
    over(&mut t, 2, 20);
    assert!(t.h.query_by_label(SAID).is_none());
    for (line, column) in [(2, 0), (0, 5), (30, 2)] {
        over(&mut t, line, column);
        wait(&mut t.h);
    }
    assert_eq!(t.clangd.heard("textDocument/hover").len(), 1);
    // Typing takes it away.
    over(&mut t, 2, 5);
    wait(&mut t.h);
    t.h.get_by_label(SAID);
    text(&mut t.h, ";");
    assert!(t.h.query_by_label(SAID).is_none());
}

#[test]
fn a_sketchs_flags_are_asked_again_when_its_libraries_may_be_others() {
    let mut t = test("flags");
    let asked = |t: &Test| t.cli.asked.lock().unwrap().clone();
    assert_eq!(asked(&t), ["none:none:none"]);
    let settings = |t: &Test| {
        let all = t.clangd.heard("workspace/didChangeConfiguration");
        let last = all.last().unwrap()["settings"]["compilationDatabaseChanges"].clone();
        last.as_object().unwrap().clone()
    };
    let files: Vec<String> = settings(&t).keys().map(|k| k.replace('\\', "/")).collect();
    assert_eq!(files.len(), 2);
    assert!(files[0].ends_with("/blink/blink.ino.cpp"), "{files:?}");
    assert!(files[1].ends_with("/blink/pins.h"), "{files:?}");
    let saved = |t: &mut Test, typed: &str| {
        text(&mut t.h, typed);
        let file = t.dir.join("blink/blink.ino");
        key(&mut t.h, Modifiers::COMMAND, Key::S);
        let later = std::time::SystemTime::now() + Duration::from_secs(typed.len() as u64 * 10);
        let file = std::fs::File::options().write(true).open(file).unwrap();
        file.set_modified(later).unwrap();
        // It looks once a second.
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1300) {
            std::thread::sleep(Duration::from_millis(20));
            t.h.step();
        }
    };
    saved(&mut t, ";");
    assert_eq!(asked(&t).len(), 1, "no other library");
    t.cli.fails.store(true, Ordering::SeqCst);
    saved(&mut t, "\n#include <Servo.h>\n");
    assert_eq!(asked(&t).len(), 2);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1300) {
        std::thread::sleep(Duration::from_millis(20));
        t.h.step();
    }
    assert_eq!(asked(&t).len(), 2, "nothing was saved since");
    // The flags there were stay, and it is asked again at the next save.
    text(&mut t.h, "w");
    t.offered();
    t.cli.fails.store(false, Ordering::SeqCst);
    saved(&mut t, ";;;");
    assert_eq!(asked(&t).len(), 3);
    // Another board, and the first again: arduino-cli said it already.
    let id = t.h.state().document().schematic().parts[0].id;
    t.h.state_mut().document_mut().change("board", |s| {
        let part = s.part_mut(id).unwrap();
        part.parameters.insert("board".into(), "a:b:c".into());
    });
    let clangd = t.clangd.clone();
    until(&mut t.h, "the other board's are there", |_| {
        let all = clangd.heard("workspace/didChangeConfiguration");
        all.last().unwrap().to_string().contains("-DFOR=a:b:c")
    });
    let before = asked(&t).len();
    t.h.state_mut().document_mut().undo();
    wait(&mut t.h);
    assert_eq!(asked(&t).len(), before);
}

#[test]
fn a_header_is_read_on_its_own() {
    let mut t = test("header");
    click(&mut t.h, "pins.h");
    text(&mut t.h, "w");
    t.offered();
    assert_eq!(t.clangd.asked("textDocument/completion"), "w");
    assert_eq!(t.clangd.text("/blink/pins.h"), "w#define LED 9\n");
}

#[test]
fn without_clangd_nothing_is_offered_and_nothing_said() {
    let mut t = test_with("without", false);
    t.after_serial();
    let status = t.h.state().status().map(String::from);
    text(&mut t.h, ".");
    key(&mut t.h, Modifiers::COMMAND | Modifiers::CTRL, Key::Space);
    wait(&mut t.h);
    assert!(t.names().is_empty());
    assert_eq!(t.h.state().status().map(String::from), status);
    assert!(t.cli.asked.lock().unwrap().is_empty());
    key(&mut t.h, NONE, Key::Tab);
    assert_eq!(t.code(), SKETCH.replace("Serial", "Serial. "));
}

/// The C3's project shown, the cursor after `led`.
fn rust(name: &str) -> Test {
    let mut t = test(name);
    let id = t.h.state().document().schematic().parts[1].id;
    click(&mut t.h, "Circuit");
    t.h.state_mut().document_mut().select([id]);
    t.h.step();
    click(&mut t.h, "Code");
    assert!(t.code().starts_with("fn main"));
    key(&mut t.h, Modifiers::COMMAND | Modifiers::CTRL, Key::Home);
    key(&mut t.h, NONE, Key::ArrowDown);
    key(&mut t.h, NONE, Key::End);
    t
}

const COST: &str = "Rust completion uses about 2 GB of memory and starts slowly.";

#[test]
fn rusts_starts_with_its_button_which_says_what_it_costs() {
    let mut t = rust("rust");
    std::fs::write(t.dir.join("rust-analyzer"), "").unwrap();
    t.rust.ready.store(false, Ordering::SeqCst);
    t.h.get_by_label(COST);
    text(&mut t.h, ".");
    wait(&mut t.h);
    assert!(t.names().is_empty());
    assert!(t.rust.heard("initialize").is_empty());
    click(&mut t.h, "Start completion");
    const READING: &str = "rust-analyzer is reading the project…";
    t.h.get_by_label(READING);
    assert!(t.h.query_by_label("Start completion").is_none());
    wait(&mut t.h);
    text(&mut t.h, "p");
    wait(&mut t.h);
    assert!(t.names().is_empty());
    // What was typed meanwhile is offered once it is ready.
    t.rust.ready.store(true, Ordering::SeqCst);
    t.offered();
    assert_eq!(t.names(), ["print(int n)", "println(int n)"]);
    assert_eq!(t.rust.asked("textDocument/completion"), "    led.p");
    assert!(t.h.query_by_label(READING).is_none());
    assert!(t.h.query_by_label(COST).is_none());
    // The sketch has clangd's, not these; back here it goes on.
    let sketch = t.clangd.heard("textDocument/completion").len();
    assert_eq!(sketch, 0);
    // The program goes with the circuit.
    let sheet = t.dir.join("sheet.simf");
    t.h.state_mut().open(&sheet);
    let rust = t.rust.clone();
    let clangd = t.clangd.clone();
    until(&mut t.h, "both end", |_| {
        !rust.heard("exit").is_empty() && !clangd.heard("exit").is_empty()
    });
}

#[test]
fn a_missing_rust_analyzer_says_how_to_install_it() {
    let mut t = rust("rust-missing");
    click(&mut t.h, "Start completion");
    wait(&mut t.h);
    t.h.get_by_label(RUST_MISSING);
    std::fs::write(t.dir.join("rust-analyzer"), "").unwrap();
    click(&mut t.h, "Start completion");
    wait(&mut t.h);
    assert!(t.h.query_by_label(RUST_MISSING).is_none());
    text(&mut t.h, ".");
    t.offered();
}

#[test]
fn clicking_in_the_text_puts_the_popup_away() {
    let mut t = test("away");
    text(&mut t.h, ".");
    t.offered();
    let at = t.letter("blink.ino", 0, 3);
    for pressed in [true, false] {
        t.h.event(Event::PointerMoved(at));
        t.h.event(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: NONE,
        });
        t.h.step();
    }
    t.h.step();
    assert!(t.names().is_empty());
}

/// The window with this computer's own servers.
fn real(name: &str) -> Test {
    let mut t = test_with(name, true);
    t.h.state_mut().set_arduino(Settings {
        cache: Some(t.dir.join("cache")),
        ..Settings::default()
    });
    t.h.state_mut().set_servers(Servers::system());
    t
}

fn offers(app: &SimfApp, name: &str) -> bool {
    app.completions().0.iter().any(|n| n.starts_with(name))
}

#[test]
#[ignore = "needs arduino-cli with arduino:avr, and clangd"]
fn the_real_clangd_knows_the_arduino_library() {
    let mut t = real("real-clangd");
    let id = t.h.state().document().schematic().parts[0].id;
    t.h.state_mut().document_mut().change("board", |s| {
        let part = s.part_mut(id).unwrap();
        part.parameters
            .insert("board".into(), "arduino:avr:uno".into());
    });
    t.after_serial();
    let asked = |t: &mut Test, typed: &str, name: &str| {
        let start = Instant::now();
        // Until arduino-cli gave the flags there is no server to ask.
        while !offers(t.h.state(), name) {
            assert!(start.elapsed() < Duration::from_secs(40), "never {name}");
            text(&mut t.h, typed);
            for _ in 0..200 {
                std::thread::sleep(Duration::from_millis(5));
                t.h.step();
                if offers(t.h.state(), name) {
                    break;
                }
            }
            println!("{name}: {:?}, {:?}", start.elapsed(), t.names().first());
            if !offers(t.h.state(), name) {
                for _ in 0..typed.len() {
                    key(&mut t.h, NONE, Key::Backspace);
                }
            }
        }
        key(&mut t.h, NONE, Key::Escape);
    };
    asked(&mut t, ".", "println(");
    // A function of the other file, which comes after this one.
    asked(&mut t, "println(1); hel", "helper(");
    // A library included since: its flags come after the save.
    text(
        &mut t.h,
        "per(1);\n}\n#include <EEPROM.h>\nvoid more() {\n  ",
    );
    key(&mut t.h, Modifiers::COMMAND, Key::S);
    asked(&mut t, "EEPROM.", "write(");
    // A function comes with its parentheses.
    text(&mut t.h, "x;EEPROM.wri");
    until(&mut t.h, "write", |app| offers(app, "write("));
    key(&mut t.h, NONE, Key::Tab);
    text(&mut t.h, "0, 1);");
    assert!(t.code().contains("EEPROM.write(0, 1);)"), "{}", t.code());
    key(&mut t.h, NONE, Key::End);
    // A header's name is completed whole, or not at all.
    let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
    text(&mut t.h, "x;\n}\n#include <EEP");
    key(&mut t.h, ctrl, Key::Space);
    until(&mut t.h, "the header", |app| offers(app, "EEPROM.h"));
    key(&mut t.h, NONE, Key::Tab);
    assert!(t.code().contains("\n#include <EEPROM.h>"), "{}", t.code());
    assert!(!t.code().contains("EEPROM.h>>"), "{}", t.code());
    text(&mut t.h, "\n#include <EEPROM.");
    key(&mut t.h, ctrl, Key::Space);
    wait(&mut t.h);
    wait(&mut t.h);
    assert!(!offers(t.h.state(), "EEPROM.h"), "{:?}", t.names());
}

#[test]
#[ignore = "needs rust-analyzer (SIMF_RUST_ANALYZER, or rustup's), and a minute"]
fn the_real_rust_analyzer_knows_the_projects_types() {
    let mut t = real("real-rust");
    let main = "struct Led;\nimpl Led {\n    /// Turns it over.\n    fn toggle(&mut self) {}\n}\nfn main() {\n    let mut led = Led;\n    led\n}\n";
    std::fs::write(t.dir.join("fw/src/main.rs"), main).unwrap();
    let manifest =
        "[package]\nname = \"fw\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n";
    std::fs::write(t.dir.join("fw/Cargo.toml"), manifest).unwrap();
    let id = t.h.state().document().schematic().parts[1].id;
    click(&mut t.h, "Circuit");
    t.h.state_mut().document_mut().select([id]);
    t.h.step();
    click(&mut t.h, "Code");
    assert_eq!(t.code(), main);
    click(&mut t.h, "Start completion");
    for _ in 0..7 {
        key(&mut t.h, NONE, Key::ArrowDown);
    }
    key(&mut t.h, NONE, Key::End);
    text(&mut t.h, ".");
    let start = Instant::now();
    until_in(170, &mut t.h, "led.toggle", |app| offers(app, "toggle"));
    println!("led.: {:?}", start.elapsed());
    text(&mut t.h, "tog");
    until_in(10, &mut t.h, "one name", |app| {
        app.completions().0.len() == 1
    });
    key(&mut t.h, NONE, Key::Tab);
    assert_eq!(t.code(), main.replace("    led\n", "    led.toggle()\n"));
}

#[test]
fn a_function_comes_with_its_parentheses() {
    let mut t = test("parentheses");
    let said = |name: &str, writes: &str| json!({"label": name, "kind": 2, "insertText": writes, "insertTextFormat": 2});
    *t.clangd.items.lock().unwrap() = json!([
        said("available()", "available()"),
        said("println(int n)", "println($0)"),
    ]);
    let accept = |t: &mut Test, typed: &str| {
        text(&mut t.h, typed);
        t.offered();
        key(&mut t.h, NONE, Key::Tab);
    };
    let line = |t: &Test| t.code().lines().nth(2).unwrap().trim().to_string();
    // The cursor goes between them, and after them when nothing goes there.
    accept(&mut t, ".pr");
    accept(&mut t, "Serial.av");
    text(&mut t.h, "+1");
    assert_eq!(line(&t), "Serial.println(Serial.available()+1)");
    // The one typed goes over the one that is there, also right after a letter.
    let typed = ["2", ")", ";"].map(|s| Event::Text(s.into()));
    t.h.input_mut().events.extend(typed);
    for _ in 0..4 {
        t.h.step();
    }
    assert_eq!(line(&t), "Serial.println(Serial.available()+12);");
    // Only that one, and only once.
    accept(&mut t, "x.pr");
    text(&mut t.h, "f(");
    text(&mut t.h, ")");
    assert!(line(&t).ends_with(";x.println(f())"), "{}", line(&t));
    text(&mut t.h, ")");
    assert!(line(&t).ends_with(";x.println(f())"), "{}", line(&t));
    text(&mut t.h, ")");
    assert!(line(&t).ends_with(";x.println(f()))"), "{}", line(&t));
    // Not once the cursor was elsewhere.
    accept(&mut t, ";y.pr");
    key(&mut t.h, NONE, Key::ArrowUp);
    key(&mut t.h, NONE, Key::ArrowDown);
    key(&mut t.h, NONE, Key::End);
    key(&mut t.h, NONE, Key::ArrowLeft);
    text(&mut t.h, ")");
    assert!(line(&t).ends_with(";y.println())"), "{}", line(&t));
    // Those there already are enough.
    key(&mut t.h, NONE, Key::End);
    text(&mut t.h, ";z.pr(3)");
    for _ in 0..3 {
        key(&mut t.h, NONE, Key::ArrowLeft);
    }
    key(&mut t.h, Modifiers::COMMAND | Modifiers::CTRL, Key::Space);
    t.offered();
    key(&mut t.h, NONE, Key::Tab);
    assert!(line(&t).ends_with(";z.println(3)"), "{}", line(&t));
}

#[test]
fn what_follows_the_cursor_goes_as_the_server_says() {
    let mut t = test("after");
    *t.clangd.items.lock().unwrap() =
        json!([{"label": "Servo.h>", "insertText": "Servo.h>", "after": 2}]);
    text(&mut t.h, ".\u{e9};x>");
    for _ in 0..2 {
        key(&mut t.h, NONE, Key::ArrowLeft);
    }
    key(&mut t.h, Modifiers::COMMAND | Modifiers::CTRL, Key::Space);
    t.offered();
    let asked = t.clangd.asked("textDocument/completion");
    assert_eq!(asked, "  Serial.\u{e9};");
    key(&mut t.h, NONE, Key::Tab);
    assert_eq!(t.code(), SKETCH.replace("Serial", "Serial.\u{e9};Servo.h>"));
}

/// The pointer put on the popup, `up` from its bottom edge.
fn on_popup(t: &mut Test, up: f32) -> Pos2 {
    let rect = t.h.state().completions_rect().unwrap();
    let at = Pos2::new(rect.center().x, rect.bottom() - up);
    t.h.event(Event::PointerMoved(at));
    t.h.step();
    at
}

fn button(t: &mut Test, pos: Pos2, pressed: bool) {
    t.h.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: NONE,
    });
    t.h.step();
}

#[test]
fn the_popup_goes_with_the_keys_wherever_the_pointer_is() {
    let mut t = test("pointer");
    text(&mut t.h, ".");
    t.offered();
    on_popup(&mut t, 60.0);
    key(&mut t.h, Modifiers::COMMAND, Key::F);
    t.h.step();
    assert!(t.names().is_empty(), "Find has the keys");
    key(&mut t.h, NONE, Key::Escape);
    assert!(t.h.query_by_label("Text to find").is_none());

    // A press on its foot does not take the keys from the text.
    t.after_serial();
    text(&mut t.h, ";l.");
    t.offered();
    let at = on_popup(&mut t, 10.0);
    button(&mut t, at, true);
    assert_eq!(t.names().len(), 4);
    button(&mut t, at, false);
    for _ in 0..3 {
        t.h.step();
    }
    assert_eq!(t.names().len(), 4);
    key(&mut t.h, NONE, Key::ArrowDown);
    key(&mut t.h, NONE, Key::Enter);
    assert!(t.code().contains(";l.print"), "{}", t.code());

    // Esc right after it, before the text has them back: only the popup's.
    text(&mut t.h, ";l.");
    t.offered();
    let at = on_popup(&mut t, 10.0);
    button(&mut t, at, true);
    button(&mut t, at, false);
    let escape = Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: NONE,
    };
    t.h.input_mut().events.push(escape);
    t.h.step();
    assert!(t.names().is_empty());
    t.h.step();
    text(&mut t.h, "q");
    assert!(t.code().contains(";l.q"), "{}", t.code());
}

#[test]
fn a_clangd_that_does_not_start_says_so_once() {
    let mut t = test_with("no-start", true);
    let setup = Setup {
        start: Arc::new(|| Err(std::io::Error::other("no such program"))),
        ..t.clangd.setup("clangd", Reads::AFile)
    };
    t.h.state_mut().set_servers(Servers {
        clangd: Some(setup),
        rust: Arc::new(|_| Err(String::new())),
    });
    until(&mut t.h, "it is said", |a| {
        a.status() == Some("No completion in sketches: clangd does not start: no such program")
    });
    t.after_serial();
    text(&mut t.h, ".");
    key(&mut t.h, Modifiers::COMMAND, Key::S);
    wait(&mut t.h);
    assert!(!t.h.state().status().unwrap().contains("clangd"));
}
