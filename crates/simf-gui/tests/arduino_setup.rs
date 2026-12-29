//! Help › Set up Arduino boards…: what compiles sketches is offered when it is missing, and
//! downloaded and installed by the user's yes. A small server on this computer stands in for
//! Arduino's, and a stand-in runs in arduino-cli's place.
//!
//! On Windows: there SimF gets arduino-cli itself.
#![cfg(windows)]

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{Key, OutputCommand, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_gui::arduino_cli::CliSource;
use simf_netlist::arduino::{Lookup, PROGRAM, Ran, Runner, Settings};
use simf_schematic::Document;

/// arduino-cli's stand-in: it has the platforms of `here`, and installs others.
#[derive(Debug, Default)]
struct Stand {
    here: Mutex<Vec<String>>,
    calls: Mutex<Vec<String>>,
    /// An installation goes on until it is told to stop.
    long: AtomicBool,
    stopped: AtomicBool,
    /// What an installation fails with.
    fails: Mutex<Option<String>>,
}

impl Stand {
    fn calls(&self, begin: &str) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|c| c.starts_with(begin)).count()
    }
}

fn ran(success: bool, stdout: String, stderr: String) -> Ran {
    Ran {
        success,
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

impl Runner for Stand {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        assert!(program.is_file(), "{} is not there", program.display());
        let args: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        let args = args.join(" ");
        self.calls.lock().unwrap().push(args.clone());
        let mut here = self.here.lock().unwrap();
        if args.starts_with("core list") {
            let list: Vec<_> = here.iter().map(|p| format!(r#"{{"id": "{p}"}}"#)).collect();
            let list = format!(r#"{{"platforms": [{}]}}"#, list.join(","));
            return Ok(ran(true, list, String::new()));
        }
        if args.starts_with("core install") {
            if let Some(why) = self.fails.lock().unwrap().take() {
                return Ok(ran(false, String::new(), why));
            }
            here.push(args.rsplit(' ').next().unwrap().to_string());
        }
        if args.starts_with("compile") {
            let why = if here.iter().any(|p| args.contains(&format!("{p}:"))) {
                "Error during build: exit status 1"
            } else {
                // As arduino-cli 1.6.1 says it in Spanish.
                "Error durante la compilación: Platform 'arduino:avr' not found: plataforma no \
                 instalada\\nTry running `arduino-cli core install arduino:avr`"
            };
            let said = format!(
                r#"{{"compiler_out": "", "compiler_err": "", "builder_result": null,
                     "success": false, "error": "{why}"}}"#
            );
            return Ok(ran(false, said, String::new()));
        }
        Ok(ran(true, "{}".into(), String::new()))
    }

    fn run_told(
        &self,
        program: &Path,
        args: &[OsString],
        told: &mut dyn FnMut(&str),
        stop: &AtomicBool,
    ) -> std::io::Result<Ran> {
        if args.iter().any(|a| a == "install") {
            told("10% of avr-gcc\r55% of avr-gcc\r");
            while self.long.load(Ordering::Relaxed) {
                if stop.load(Ordering::Relaxed) {
                    self.stopped.store(true, Ordering::Relaxed);
                    return Err(std::io::Error::other("stopped"));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.run(program, args)
    }
}

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-setup-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("blink")).unwrap();
    std::fs::write(
        dir.join("blink/blink.ino"),
        "void setup() {}\nvoid loop() {}\n",
    )
    .unwrap();
    let sheet = r#"
format = 1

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

/// A ZIP file like Arduino's, served once per question at an address of this computer.
fn served(dir: &Path) -> CliSource {
    let files = dir.join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join(PROGRAM), "a program").unwrap();
    std::fs::write(files.join("LICENSE.txt"), "its licence").unwrap();
    let root = std::env::var_os("SystemRoot").unwrap();
    let packed = Command::new(Path::new(&root).join("System32/tar.exe"))
        .current_dir(&files)
        .args(["-a", "-cf", "../cli.zip", PROGRAM, "LICENSE.txt"])
        .status()
        .unwrap();
    assert!(packed.success());
    let zip = std::fs::read(dir.join("cli.zip")).unwrap();
    let (size, sha256) = (zip.len() as u64, simf_models::sha256(&zip));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut part = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                match stream.read(&mut part) {
                    Ok(n) if n > 0 => request.extend(&part[..n]),
                    _ => break,
                }
            }
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&zip);
        }
    });
    CliSource {
        version: "9.8.7".into(),
        url: format!("http://127.0.0.1:{port}/cli.zip"),
        size,
        sha256,
        protocols: "=http",
    }
}

/// The window on the Uno's circuit, where SimF's own arduino-cli goes to `dir/own`.
fn window(dir: &Path, stand: &Arc<Stand>) -> Harness<'static, SimfApp> {
    let mut app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
    app.set_arduino(Settings {
        cache: Some(dir.join("cache")),
        lookup: Some(Lookup {
            own: Some(dir.join("own").join(PROGRAM)),
            ..Lookup::default()
        }),
        runner: Some(stand.clone()),
        ..Settings::default()
    });
    app.set_arduino_source(served(dir));
    let mut h = Harness::builder()
        .with_size(Vec2::new(1366.0, 768.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run_steps(3);
    h
}

fn press(h: &mut Harness<'_, SimfApp>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

fn until(h: &mut Harness<'_, SimfApp>, words: &str) {
    let start = Instant::now();
    while h.query_by_label_contains(words).is_none() {
        assert!(start.elapsed() < Duration::from_secs(30), "never: {words}");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    h.run_steps(2);
}

const MISSING: &str = "Something is missing to compile";

/// Someone with neither: Play asks, one press gets both, and Play is offered again.
#[test]
fn play_offers_what_is_missing_and_goes_on_after_it() {
    // (In a folder with letters that are of no code page of the West, as a user's name may have.)
    let dir = scratch("Привет");
    let stand = Arc::new(Stand::default());
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    // It says what comes, from whom, and that it is not SimF's.
    h.get_by_label_contains("arduino-cli 9.8.7");
    h.get_by_label_contains("this circuit needs it; downloads about 65 MB");
    h.get_by_label_contains("each under its own licence");
    // Nothing before the user's yes, and Enter is not one: the window opened by itself.
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(!dir.join("own").exists() && stand.calls("").eq(&0));

    press(&mut h, "Download and install");
    until(&mut h, "Arduino boards are ready");
    let own = dir.join("own");
    assert_eq!(std::fs::read(own.join(PROGRAM)).unwrap(), b"a program");
    assert_eq!(
        std::fs::read(own.join("LICENSE.txt")).unwrap(),
        b"its licence"
    );
    // The Uno's platform, and not the ESP32's, which is large.
    assert_eq!(*stand.here.lock().unwrap(), ["arduino:avr"]);
    assert_eq!(stand.calls("core update-index"), 1);
    assert_eq!(stand.calls("compile"), 0);

    h.get_all_by_label("Play").last().unwrap().click();
    until(&mut h, "exit status 1");
    assert_eq!(stand.calls("compile"), 1, "the program is compiled now");
    // Another error does not open it.
    assert!(h.query_by_label_contains(MISSING).is_none());
}

/// Someone who has arduino-cli and no platform: the second question of the first one.
#[test]
fn a_missing_platform_alone_is_offered() {
    let dir = scratch("platform");
    let stand = Arc::new(Stand::default());
    std::fs::create_dir_all(dir.join("own")).unwrap();
    std::fs::write(dir.join("own").join(PROGRAM), "mine").unwrap();
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    h.get_by_label("arduino-cli is installed");
    assert!(h.query_by_label_contains("Get the Arduino IDE").is_none());
    press(&mut h, "Download and install");
    until(&mut h, "Arduino boards are ready");
    assert_eq!(
        std::fs::read(dir.join("own").join(PROGRAM)).unwrap(),
        b"mine"
    );
    assert_eq!(*stand.here.lock().unwrap(), ["arduino:avr"]);
}

/// From the Help menu: what is installed is told, not installed again; the rest is a choice.
#[test]
fn the_help_menu_shows_what_is_installed() {
    let dir = scratch("menu");
    let stand = Arc::new(Stand::default());
    stand.here.lock().unwrap().push("arduino:avr".into());
    std::fs::create_dir_all(dir.join("own")).unwrap();
    std::fs::write(dir.join("own").join(PROGRAM), "mine").unwrap();
    let mut h = window(&dir, &stand);
    press(&mut h, "Help");
    press(&mut h, "Set up Arduino boards…");
    until(
        &mut h,
        "Arduino Uno, Nano and Mega (arduino:avr): installed",
    );
    // Nothing is chosen: nothing to press.
    press(&mut h, "Download and install");
    h.get_by_label("Download and install");
    press(&mut h, "ESP32 DevKit (esp32:esp32)");
    press(&mut h, "Download and install");
    until(&mut h, "Arduino boards are ready");
    assert_eq!(*stand.here.lock().unwrap(), ["arduino:avr", "esp32:esp32"]);
    press(&mut h, "Close");
    assert!(
        h.query_by_label_contains("Arduino boards are ready")
            .is_none()
    );
}

/// Its progress is told; Esc does not lose it; Stop ends it.
#[test]
fn a_long_installation_is_told_and_stopped() {
    let dir = scratch("stop");
    let stand = Arc::new(Stand::default());
    stand.long.store(true, Ordering::Relaxed);
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    press(&mut h, "Download and install");
    until(&mut h, "Installing the platform arduino:avr");
    until(&mut h, "55% of avr-gcc");
    h.key_press(Key::Escape);
    h.run_steps(3);
    h.get_by_label_contains("Installing the platform arduino:avr");
    press(&mut h, "Stop");
    assert!(stand.stopped.load(Ordering::Relaxed));
    assert!(
        h.query_by_label_contains("Installing the platform")
            .is_none()
    );
    assert!(stand.here.lock().unwrap().is_empty());
}

/// What goes wrong is said, and can be tried again.
#[test]
fn a_failure_is_told_in_the_window() {
    let dir = scratch("fails");
    let stand = Arc::new(Stand::default());
    *stand.fails.lock().unwrap() = Some("Error: no space left".into());
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    press(&mut h, "Download and install");
    until(
        &mut h,
        "arduino:avr was not installed: Error: no space left",
    );
    press(&mut h, "Try again");
    until(&mut h, "arduino-cli is installed");
    press(&mut h, "Download and install");
    until(&mut h, "Arduino boards are ready");
}

/// A file that is not the one Arduino published is never unpacked.
#[test]
fn another_file_is_not_installed() {
    let dir = scratch("sum");
    let stand = Arc::new(Stand::default());
    let mut h = window(&dir, &stand);
    let mut source = served(&dir);
    source.sha256 = "0".repeat(64);
    h.state_mut().set_arduino_source(source);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    press(&mut h, "Download and install");
    until(&mut h, "is not the one that was published");
    assert!(!dir.join("own").exists() && !dir.join("own.new").exists());
}

/// Not now is an answer, and the IDE another way.
#[test]
fn the_user_may_do_it_another_way() {
    let dir = scratch("other");
    let stand = Arc::new(Stand::default());
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    press(&mut h, "Not now");
    assert!(h.query_by_label_contains(MISSING).is_none());
    press(&mut h, "Play");
    until(&mut h, MISSING);
    h.get_by_label("Get the Arduino IDE instead").click();
    h.step();
    let opened = h.output().platform_output.commands.iter().any(
        |c| matches!(c, OutputCommand::OpenUrl(o) if o.url == "https://www.arduino.cc/en/software"),
    );
    assert!(opened);
    assert!(!dir.join("own").exists());
}

/// Without arduino-cli what is installed cannot be told before: a platform that turns out to be
/// here keeps its version.
#[test]
fn a_platform_that_is_here_is_not_installed_again() {
    let dir = scratch("again");
    let stand = Arc::new(Stand::default());
    stand.here.lock().unwrap().push("arduino:avr".into());
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    press(&mut h, "Download and install");
    until(&mut h, "Arduino boards are ready");
    assert_eq!(stand.calls("core install"), 0);
}

/// The ESP32-C3's programs are Rust: its circuit needs no platform of Arduino's.
#[test]
fn a_circuit_of_the_esp32_c3_needs_no_platform() {
    let dir = scratch("c3");
    let stand = Arc::new(Stand::default());
    std::fs::create_dir_all(dir.join("c3_blink")).unwrap();
    std::fs::write(
        dir.join("c3_blink/Cargo.toml"),
        "[package]\nname = \"c3_blink\"\n",
    )
    .unwrap();
    let sheet = std::fs::read_to_string(dir.join("sheet.simf")).unwrap();
    let sheet = sheet
        .replace("arduino_uno", "esp32c3_devkit")
        .replace("blink/blink.ino", "c3_blink");
    std::fs::write(dir.join("sheet.simf"), sheet).unwrap();
    let mut h = window(&dir, &stand);
    h.state_mut().set_up_boards();
    until(&mut h, "Arduino Uno, Nano and Mega");
    assert!(h.query_by_label_contains("this circuit needs it").is_none());
}
