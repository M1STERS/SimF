//! Help › Set up Rust for the ESP32-C3…: Rust is offered when it is missing, and downloaded and
//! installed by the user's yes, into a folder of SimF's. A small server on this computer
//! stands in for Rust's, and a stand-in runs in the installer's and cargo's place.
//!
//! On Windows: there SimF gets Rust itself.
#![cfg(windows)]

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{Key, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_gui::rust_tools::RustSource;
use simf_netlist::arduino::{Ran, Runner};
use simf_netlist::cargo::{Lookup, PROGRAM, Settings, own_program};
use simf_schematic::Document;

type Install = (String, Vec<(String, OsString)>);

/// The installer's and cargo's stand-in.
#[derive(Debug, Default)]
struct Stand {
    /// What the installer was run with: its arguments and its variables.
    installs: Mutex<Vec<Install>>,
    /// The cargos that built.
    builds: Mutex<Vec<PathBuf>>,
    long: AtomicBool,
    stopped: AtomicBool,
    fails: Mutex<Option<String>>,
}

impl Runner for Stand {
    /// cargo: the user's lacks Microsoft's linker, SimF's own finds a mistake.
    fn run(&self, program: &Path, _: &[OsString]) -> std::io::Result<Ran> {
        assert!(program.is_file(), "{} is not there", program.display());
        self.builds.lock().unwrap().push(program.to_path_buf());
        let own = program.ancestors().any(|f| f.ends_with("own"));
        let said = if own {
            "error: expected `;`"
        } else {
            "error: linker `link.exe` not found\n"
        };
        Ok(Ran {
            success: false,
            stdout: Vec::new(),
            stderr: said.into(),
        })
    }

    /// The installer: cargo in the folder the variables name.
    fn run_with(
        &self,
        program: &Path,
        args: &[OsString],
        vars: &[(&str, OsString)],
        told: &mut dyn FnMut(&str),
        stop: &AtomicBool,
    ) -> std::io::Result<Ran> {
        assert_eq!(std::fs::read(program).unwrap(), b"an installer");
        let args: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        let vars: Vec<_> = vars
            .iter()
            .map(|(n, v)| (n.to_string(), v.clone()))
            .collect();
        let of = |name: &str| vars.iter().find(|(n, _)| n == name).unwrap().1.clone();
        let (cargo, rustup) = (
            PathBuf::from(of("CARGO_HOME")),
            PathBuf::from(of("RUSTUP_HOME")),
        );
        self.installs.lock().unwrap().push((args.join(" "), vars));
        std::fs::create_dir_all(cargo.join("bin")).unwrap();
        std::fs::create_dir_all(rustup).unwrap();
        told("info: downloading 5 components");
        while self.long.load(Ordering::Relaxed) {
            if stop.load(Ordering::Relaxed) {
                self.stopped.store(true, Ordering::Relaxed);
                return Err(std::io::Error::other("stopped"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let fails = self.fails.lock().unwrap().take();
        if fails.is_none() {
            std::fs::write(cargo.join("bin").join(PROGRAM), "cargo").unwrap();
        }
        Ok(Ran {
            success: fails.is_none(),
            stdout: Vec::new(),
            stderr: fails.unwrap_or_default().into(),
        })
    }
}

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-rust-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("blink")).unwrap();
    let manifest = "[package]\nname = \"blink\"\n";
    std::fs::write(dir.join("blink/Cargo.toml"), manifest).unwrap();
    let sheet = r#"
format = 1

[[part]]
name = "X1"
component = "esp32c3_devkit"
at = [0, 0]
parameters = { firmware = "blink" }

[[ground]]
at = [0, 8]
"#;
    std::fs::write(dir.join("sheet.simf"), sheet).unwrap();
    dir
}

/// The installer, served at an address of this computer.
fn served() -> RustSource {
    const FILE: &[u8] = b"an installer";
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
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", FILE.len());
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(FILE);
        }
    });
    RustSource {
        version: "9.8.7".into(),
        url: format!("http://127.0.0.1:{port}/rustup-init.exe"),
        size: FILE.len() as u64,
        sha256: simf_models::sha256(FILE),
        protocols: "=http",
    }
}

/// The window on the ESP32-C3's circuit. SimF's own Rust goes to `dir/own`; `dir/bin` is where
/// the user's would be.
fn window(dir: &Path, stand: &Arc<Stand>) -> Harness<'static, SimfApp> {
    let mut app = SimfApp::new(Document::open(dir.join("sheet.simf")).unwrap(), Vec::new());
    app.set_cargo(Settings {
        lookup: Some(Lookup {
            folders: vec![dir.join("bin")],
            own: Some(dir.join("own")),
            ..Lookup::default()
        }),
        runner: Some(stand.clone()),
        ..Settings::default()
    });
    app.set_rust_source(served());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1366.0, 768.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run_steps(3);
    h
}

fn users_rust(dir: &Path) -> PathBuf {
    let cargo = dir.join("bin").join(PROGRAM);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(&cargo, "mine").unwrap();
    cargo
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

/// Until the cargos in `want` built, and the window showed what came of it.
fn built(h: &mut Harness<'_, SimfApp>, stand: &Stand, want: &[PathBuf]) {
    let start = Instant::now();
    while stand.builds.lock().unwrap().len() < want.len() {
        assert!(start.elapsed() < Duration::from_secs(30), "never built");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    std::thread::sleep(Duration::from_millis(200));
    h.run_steps(5);
    assert_eq!(*stand.builds.lock().unwrap(), want);
}

const MISSING: &str = "Rust is missing to build";

/// Someone without Rust: Play asks, one press gets it, and Play is offered again.
#[test]
fn play_offers_rust_and_goes_on_after_it() {
    // (In a folder with letters that are of no code page of the West, as a user's name may have.)
    let dir = scratch("Привет");
    let stand = Arc::new(Stand::default());
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    h.get_by_label_contains("by rustup 9.8.7, Rust's own installer");
    h.get_by_label_contains("in a folder of SimF's");
    h.get_by_label_contains("each part under its own licence");
    // Nothing before the user's yes, and Enter is not one: the window opened by itself.
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(!dir.join("own").exists() && stand.installs.lock().unwrap().is_empty());

    press(&mut h, "Download and install");
    until(&mut h, "Rust is ready");
    assert!(own_program(&dir.join("own")).is_file());
    assert!(!dir.join("own.new").exists());
    let installs = stand.installs.lock().unwrap().clone();
    let [(args, vars)] = &installs[..] else {
        panic!("{installs:?}");
    };
    // (rustup-init's own help.) PATH stays as it is, and so does another Rust: the folders are
    // SimF's.
    assert_eq!(
        args,
        "-y --no-modify-path --profile minimal --default-host x86_64-pc-windows-gnullvm \
         --default-toolchain 1.99.1 --target riscv32imc-unknown-none-elf"
    );
    for name in ["RUSTUP_HOME", "CARGO_HOME"] {
        let (_, folder) = vars.iter().find(|(n, _)| n == name).unwrap();
        assert!(Path::new(folder).starts_with(dir.join("own.new")), "{name}");
    }

    assert!(stand.builds.lock().unwrap().is_empty());
    h.get_all_by_label("Play").last().unwrap().click();
    built(&mut h, &stand, &[own_program(&dir.join("own"))]);
    // A mistake in the program does not open it.
    assert!(h.query_by_label_contains(MISSING).is_none());
}

/// Someone whose Rust lacks Microsoft's linker: SimF's own copy builds what theirs cannot, and
/// theirs stays the first.
#[test]
fn a_rust_without_its_linker_is_helped() {
    let dir = scratch("linker");
    let mine = users_rust(&dir);
    let stand = Arc::new(Stand::default());
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    h.get_by_label_contains("lacks something that the program needs");
    press(&mut h, "Download and install");
    until(&mut h, "Rust is ready");
    h.get_all_by_label("Play").last().unwrap().click();
    let own = own_program(&dir.join("own"));
    built(&mut h, &stand, &[mine.clone(), mine, own]);
    assert!(h.query_by_label_contains(MISSING).is_none());
}

/// From the Help menu: a Rust that is here is told, and nothing is offered.
#[test]
fn the_help_menu_says_what_is_installed() {
    let dir = scratch("menu");
    users_rust(&dir);
    let stand = Arc::new(Stand::default());
    let mut h = window(&dir, &stand);
    press(&mut h, "Help");
    press(&mut h, "Set up Rust for the ESP32-C3…");
    h.get_by_label_contains("Rust is installed (");
    assert!(h.query_by_label("Download and install").is_none());
    press(&mut h, "Close");
    assert!(h.query_by_label_contains("Rust is installed (").is_none());

    std::fs::remove_dir_all(dir.join("bin")).unwrap();
    h.state_mut().set_up_rust();
    h.run_steps(3);
    press(&mut h, "Download and install");
    until(&mut h, "Rust is ready");
    press(&mut h, "Close");
    h.state_mut().set_up_rust();
    h.run_steps(3);
    h.get_by_label("SimF's own copy of Rust is installed.");
    assert!(h.query_by_label("Download and install").is_none());
}

/// Its progress is told; Esc does not lose it; Stop ends it and leaves nothing.
#[test]
fn a_long_installation_is_told_and_stopped() {
    let dir = scratch("stop");
    let stand = Arc::new(Stand::default());
    stand.long.store(true, Ordering::Relaxed);
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    press(&mut h, "Download and install");
    until(&mut h, "Installing Rust 1.99.1");
    until(&mut h, "downloading 5 components");
    h.key_press(Key::Escape);
    h.run_steps(3);
    h.get_by_label_contains("Installing Rust 1.99.1");
    assert!(dir.join("own.new").exists());
    press(&mut h, "Stop");
    assert!(stand.stopped.load(Ordering::Relaxed));
    assert!(h.query_by_label_contains("Installing Rust").is_none());
    assert!(!dir.join("own").exists() && !dir.join("own.new").exists());
}

/// What goes wrong is said, can be tried again, and leaves nothing half done.
#[test]
fn a_failure_is_told_in_the_window() {
    let dir = scratch("fails");
    let stand = Arc::new(Stand::default());
    *stand.fails.lock().unwrap() = Some("error: no space left".into());
    let mut h = window(&dir, &stand);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    press(&mut h, "Download and install");
    until(&mut h, "error: no space left");
    assert!(!dir.join("own").exists() && !dir.join("own.new").exists());
    press(&mut h, "Try again");
    press(&mut h, "Download and install");
    until(&mut h, "Rust is ready");
}

/// A file that is not the one Rust published is never run.
#[test]
fn another_file_is_not_run() {
    let dir = scratch("sum");
    let stand = Arc::new(Stand::default());
    let mut h = window(&dir, &stand);
    let mut source = served();
    source.sha256 = "0".repeat(64);
    h.state_mut().set_rust_source(source);
    press(&mut h, "Play");
    until(&mut h, MISSING);
    press(&mut h, "Download and install");
    until(&mut h, "is not the one that was published");
    assert!(stand.installs.lock().unwrap().is_empty());
    assert!(!dir.join("own").exists());
}
