//! The ESP32-C3 in the window (10f), driven headless with `egui_kittest` and paced by a
//! manual clock: the DevKit board's RST and BOOT buttons pressed on its symbol. The
//! program is the start page's example (`examples/schematics/c3_blink`), which cargo
//! builds; the tests skip, saying so, when the Rust target is not installed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use simf_gui::SimfApp;
use simf_gui::run::{Clock, ManualClock, State};
use simf_netlist::cargo::{self, BuildError, Builder};
use simf_schematic::{Document, Point};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The example's Cargo project, as a path a schematic can name.
fn example() -> String {
    let path = repository()
        .join("examples/schematics/c3_blink")
        .canonicalize()
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "/");
    path.strip_prefix("//?/").unwrap_or(&path).to_string()
}

/// Whether the example builds here: false (after a message) when the Rust target is
/// missing.
fn built(test: &str) -> bool {
    static BUILT: OnceLock<bool> = OnceLock::new();
    let ok = *BUILT.get_or_init(|| {
        let program = cargo::find(None, |v| std::env::var_os(v)).expect("cargo");
        match Builder::new(program).build(&repository().join("examples/schematics/c3_blink")) {
            Ok(_) => true,
            Err(BuildError::MissingTarget { .. }) => false,
            Err(e) => panic!("{e}"),
        }
    });
    if !ok {
        eprintln!("skipped {test}: the Rust target riscv32imc-unknown-none-elf is not installed");
    }
    ok
}

/// A folder of its own for a test, with `sheet.simf` holding `text`.
fn sheet(test: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-c3-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sheet.simf");
    std::fs::write(&path, text).unwrap();
    path
}

/// The window on `path`, its live runs paced by the clock it gives.
fn window(path: &Path) -> (Harness<'static, SimfApp>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::from_path(path, Vec::new()).unwrap();
    app.set_live_clock(clock.clone());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    (h, clock)
}

/// Draws frames (as the window does) until `ok` holds.
fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(300),
            "never: {what} ({:?}, {:?})",
            h.state().live_status(),
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

/// Lets the clock reach `t` and the run follow it: in steps of 20 ms, as a real clock
/// moves, since a run behind its clock by more than `MAX_LEAD` (50 ms) goes on from
/// where it is and never catches up.
fn to(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, t: f64) {
    loop {
        let next = (clock.seconds() + 20e-3).min(t);
        clock.set(next);
        until(h, "the run reaches the clock", |app| {
            app.live_status().is_some_and(|s| s.time >= next)
        });
        if next >= t {
            break;
        }
    }
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
}

fn start(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().play();
    h.step();
    until(h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
}

/// Where the sheet's point `p` (grid units) is on the screen.
fn screen(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1])
}

/// The primary button pressed or released at `pos`, the pointer there first.
fn press(h: &mut Harness<'_, SimfApp>, pos: Pos2, pressed: bool) {
    h.hover_at(pos);
    h.step();
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    h.step();
}

/// The value of the live control `name` of the run.
fn control(h: &Harness<'_, SimfApp>, name: &str) -> f64 {
    h.state()
        .live_controls()
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no control `{name}`"))
        .value
}

/// The DevKit at the origin running the example, with an LED on IO4.
fn devkit_sheet() -> String {
    format!(
        r#"format = 1

[simulation]
command = ".tran 0 1"

[[part]]
name = "XDevKit1"
component = "esp32c3_devkit"
at = [0, 0]
parameters = {{ firmware = "{}" }}

[[part]]
name = "R1"
element = "R"
at = [16, 7]
rotation = 270
value = "330"

[[part]]
name = "XLED"
component = "led"
at = [20, 7]
rotation = 270

[[wire]]
from = [12, 7]
to = [16, 7]

[[ground]]
at = [24, 7]

[[ground]]
at = [0, 8]
"#,
        example()
    )
}

#[test]
fn the_devkits_rst_and_boot_are_pressed_on_their_own_buttons() {
    if !built("the_devkits_rst_and_boot_are_pressed_on_their_own_buttons") {
        return;
    }
    let (mut h, clock) = window(&sheet("buttons", &devkit_sheet()));
    start(&mut h);
    to(&mut h, &clock, 20e-3);
    assert_eq!((control(&h, "rst"), control(&h, "boot")), (0.0, 0.0));
    // The board's title, away from both buttons: nothing is pressed.
    let title = screen(&h, [6.0, 4.2]);
    press(&mut h, title, true);
    assert_eq!((control(&h, "rst"), control(&h, "boot")), (0.0, 0.0));
    press(&mut h, title, false);
    // RST, held, then let go.
    let rst = screen(&h, [4.2, 10.7]);
    press(&mut h, rst, true);
    assert_eq!((control(&h, "rst"), control(&h, "boot")), (1.0, 0.0));
    to(&mut h, &clock, 25e-3);
    press(&mut h, rst, false);
    assert_eq!(control(&h, "rst"), 0.0);
    to(&mut h, &clock, 30e-3);
    // BOOT.
    let boot = screen(&h, [7.8, 10.7]);
    press(&mut h, boot, true);
    assert_eq!((control(&h, "rst"), control(&h, "boot")), (0.0, 1.0));
    to(&mut h, &clock, 35e-3);
    press(&mut h, boot, false);
    assert_eq!(control(&h, "boot"), 0.0);
    to(&mut h, &clock, 40e-3);
    let presses: Vec<&str> = h
        .state()
        .live_events()
        .iter()
        .map(|e| e.what.as_str())
        .filter(|w| w.contains(" = 1"))
        .collect();
    assert_eq!(
        presses,
        ["XDevKit1:rst = 1", "XDevKit1:boot = 1"],
        "{presses:?}"
    );
}

#[test]
fn the_devkits_power_lamp_is_lit_while_it_runs_and_its_rgb_lamp_stays_dark() {
    if !built("the_devkits_power_lamp_is_lit_while_it_runs_and_its_rgb_lamp_stays_dark") {
        return;
    }
    let (mut h, clock) = window(&sheet("lamps", &devkit_sheet()));
    assert_eq!(
        h.state().live_lamp("XDevKit1", "power"),
        None,
        "before Play"
    );
    start(&mut h);
    to(&mut h, &clock, 20e-3);
    // Its 5 V pin is wired to nothing outside: the lamp reads the board's own supply.
    assert_eq!(
        h.state().live_lamp("XDevKit1", "power"),
        Some([0xe8, 0x23, 0x1e])
    );
    // The example sends the RGB LED nothing: GPIO8 stays high on its pull-up.
    assert_eq!(h.state().live_lamp("XDevKit1", "rgb"), None);
    assert_eq!(h.state().live_lamp("XDevKit1", "nothing"), None);
    // `esp_hal::init` uses some 35 registers SimF does not model: one line in Messages.
    let unmodeled: Vec<&str> = h
        .state()
        .problems()
        .iter()
        .map(|p| p.message.as_str())
        .filter(|m| m.contains("SimF does not model"))
        .collect();
    assert_eq!(unmodeled.len(), 1, "{unmodeled:#?}");
    assert!(
        unmodeled[0].starts_with("XDevKit1:c3:chip: the program used "),
        "{}",
        unmodeled[0]
    );
}

/// The test firmware's Cargo project (`tests/firmware/esp32c3`), as a path a
/// schematic can name, once it builds here (`None`, after a message, when the Rust
/// target is missing).
fn test_firmware(test: &str) -> Option<String> {
    static BUILT: OnceLock<bool> = OnceLock::new();
    let folder = repository().join("tests/firmware/esp32c3");
    let ok = *BUILT.get_or_init(|| {
        let program = cargo::find(None, |v| std::env::var_os(v)).expect("cargo");
        match Builder::new(program).build(&folder) {
            Ok(_) => true,
            Err(BuildError::MissingTarget { .. }) => false,
            Err(e) => panic!("{e}"),
        }
    });
    if !ok {
        eprintln!("skipped {test}: the Rust target riscv32imc-unknown-none-elf is not installed");
        return None;
    }
    let path = folder
        .canonicalize()
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "/");
    Some(path.strip_prefix("//?/").unwrap_or(&path).to_string())
}

/// `parts` with the wiring `wiring` writes from the pins' places (`at(part, pin)`).
fn wired(
    test: &str,
    parts: &str,
    wiring: impl Fn(&dyn Fn(&str, &str) -> [i32; 2]) -> String,
) -> PathBuf {
    let first = sheet(test, parts);
    let document = Document::open(&first).unwrap();
    let catalog = simf_schematic::Catalog::for_folder(&document.folder(), &[]);
    let at = |part: &str, pin: &str| -> [i32; 2] {
        let part = document.schematic().part_named(part).unwrap();
        let pins = catalog.pins(part).unwrap();
        let pin = match pin.parse::<usize>() {
            Ok(k) => &pins[k],
            Err(_) => pins.iter().find(|p| p.name == pin).unwrap(),
        };
        [pin.at.x, pin.at.y]
    };
    sheet(test, &format!("{parts}\n{}", wiring(&at)))
}

fn label(name: &str, at: [i32; 2]) -> String {
    format!(
        "[[label]]\nname = \"{name}\"\nat = [{}, {}]\n\n",
        at[0], at[1]
    )
}

fn ground(at: [i32; 2]) -> String {
    format!("[[ground]]\nat = [{}, {}]\n\n", at[0], at[1])
}

/// A bare ESP32-C3 running the test firmware's echo program, on 3.3 V, with a
/// uart() source sending "hi" into GPIO5 at 20 ms (`None` when the target is missing).
fn bare_c3(test: &str) -> Option<PathBuf> {
    let firmware = test_firmware(test)?;
    // The echo program prints "Init!" and "Ready" (esp-println: to the USB-Serial-JTAG,
    // a host being plugged in) and sends back on UART1 (GPIO4) what comes in on GPIO5,
    // in upper case: "hi" from a uart() source at 20 ms.
    let parts = format!(
        "format = 1\n\n[simulation]\ncommand = \".tran 0 1\"\n\n\
         [[part]]\nname = \"U1\"\ncomponent = \"esp32c3\"\nat = [40, 0]\n\
         parameters = {{ firmware = \"{firmware}\", bin = \"echo\" }}\n\n\
         [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [20, 0]\nvalue = \"3.3\"\n\n\
         [[part]]\nname = \"V2\"\nelement = \"V\"\nat = [20, 20]\n\
         value = 'uart(\"hi\\n\" baud=115200 delay=20m)'\n\n"
    );
    let path = wired(test, &parts, |at| {
        let mut text = String::new();
        for (part, pin) in [("U1", "vdd"), ("U1", "en"), ("V1", "0")] {
            text.push_str(&label("v33", at(part, pin)));
        }
        for (part, pin) in [("U1", "gpio5"), ("V2", "0")] {
            text.push_str(&label("rx1", at(part, pin)));
        }
        for (part, pin) in [("U1", "gnd"), ("V1", "1"), ("V2", "1")] {
            text.push_str(&ground(at(part, pin)));
        }
        text
    });
    Some(path)
}

#[test]
fn a_bare_c3_has_a_tab_for_each_line_and_says_why_two_only_listen() {
    let test = "a_bare_c3_has_a_tab_for_each_line_and_says_why_two_only_listen";
    let Some(path) = bare_c3(test) else {
        return;
    };
    let (mut h, clock) = window(&path);
    assert_eq!(
        h.state().serial_lines("U1"),
        ["USB Serial/JTAG", "UART0", "UART1"]
    );
    // Before a run, the pane shows the line its [serial] types into.
    assert_eq!(h.state().serial_line("U1").as_deref(), Some("UART0"));
    start(&mut h);
    to(&mut h, &clock, 30e-3);
    // The pane opens on the first line that sent.
    assert_eq!(
        h.state().serial_line("U1").as_deref(),
        Some("USB Serial/JTAG")
    );
    assert_eq!(h.state().serial_output("U1"), "Init!\nReady\n");
    assert_eq!(h.state().serial_output_on("U1", "UART1"), "HI\n");
    assert_eq!(h.state().serial_output_on("U1", "UART0"), "");
    let why = h.state().serial_typing("U1").unwrap_err();
    assert!(why.contains("USB Serial/JTAG yet"), "{why}");
    // UART1's tab: its own screen and settings, and why it only listens.
    assert!(h.state_mut().select_serial_line("U1", "uart1"));
    assert_eq!(h.state().serial_screen("U1"), "HI");
    let why = h.state().serial_typing("U1").unwrap_err();
    assert!(why.contains("picks UART1's pins"), "{why}");
    let mut hex = h.state().serial_monitors()[0].settings;
    hex.view = simf_gui::run::View::Hex;
    assert!(h.state_mut().set_serial_settings("U1", hex));
    assert_eq!(h.state().serial_screen("U1"), "48 49 0A");
    assert!(h.state_mut().select_serial_line("U1", "USB Serial/JTAG"));
    assert_eq!(h.state().serial_screen("U1"), "Init!\nReady");
    // UART0 is typed into through GPIO20 (free here), at the chip's 115200 Bd.
    assert!(h.state_mut().select_serial_line("U1", "UART0"));
    assert!(h.state().serial_typing("U1").is_ok());
    assert!(
        h.state()
            .live_netlist()
            .unwrap()
            .contains("uart(\"\" baud=115200)"),
        "{}",
        h.state().live_netlist().unwrap()
    );
    // The combined log names each line.
    h.state_mut().set_serial_merged(true);
    let log = h.state().serial_log();
    assert!(log.contains("U1 USB Serial/JTAG › Init!"), "{log}");
    assert!(log.contains("U1 UART1           › 48 49 0A"), "{log}");
    assert!(!h.state_mut().select_serial_line("U1", "UART2"));
}

#[test]
fn typing_into_the_devkits_uart0_reaches_its_program() {
    let test = "typing_into_the_devkits_uart0_reaches_its_program";
    let Some(firmware) = test_firmware(test) else {
        return;
    };
    let text = devkit_sheet().replace(
        &format!("parameters = {{ firmware = \"{}\" }}", example()),
        &format!("parameters = {{ firmware = \"{firmware}\", bin = \"echo0\" }}"),
    );
    let (mut h, clock) = window(&sheet("typing", &text));
    start(&mut h);
    to(&mut h, &clock, 30e-3);
    assert_eq!(h.state().serial_line("XDevKit1").as_deref(), Some("UART0"));
    assert_eq!(h.state().serial_output("XDevKit1"), "Ready\n");
    let mut echo = h.state().serial_monitors()[0].settings;
    assert_eq!(echo.baud, 115_200, "the board's [serial] baud");
    echo.echo = true;
    assert!(h.state_mut().set_serial_settings("XDevKit1", echo));
    h.state_mut().send_serial("XDevKit1", "hi").unwrap();
    // The bytes go out from the run's time when the run takes them, which may be a
    // solver step past the clock: 50 ms is room enough.
    let typed = h.state().live_status().unwrap().time;
    to(&mut h, &clock, typed + 50e-3);
    assert_eq!(h.state().serial_output("XDevKit1"), "Ready\nHI\n");
    assert_eq!(h.state().serial_screen("XDevKit1"), "Ready\n> hi\nHI");
}

/// Sets `file`'s modification time `seconds` from now, as a save would change it.
fn touch(file: &Path, seconds: u64) {
    std::fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn a_cargo_projects_errors_are_listed_at_its_part_after_a_save() {
    if cargo::find(None, |v| std::env::var_os(v)).is_err() {
        eprintln!("skipped a_cargo_projects_errors_are_listed_at_its_part_after_a_save: no cargo");
        return;
    }
    // A project that cannot build (its manifest is not TOML), beside the sheet.
    let text = devkit_sheet().replace(
        &format!("parameters = {{ firmware = \"{}\" }}", example()),
        "parameters = { firmware = \"broken\" }",
    );
    let path = sheet("broken", &text);
    let project = path.parent().unwrap().join("broken");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("Cargo.toml"), "[package\nname = \"broken\"\n").unwrap();
    std::fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
    let (mut h, _) = window(&path);
    let id = h.state().serial_monitors()[0].id;
    h.state_mut().check_firmware();
    assert!(!h.state().is_building(), "a first look changes nothing");
    std::fs::write(project.join("src/main.rs"), "fn main() { }\n").unwrap();
    touch(&project.join("src/main.rs"), 10);
    h.state_mut().check_firmware();
    assert!(h.state().is_building());
    assert_eq!(
        h.state().status(),
        Some("main.rs changed: building XDevKit1's firmware with cargo…")
    );
    until(&mut h, "the build ends", |app| !app.is_building());
    let problems = h.state().problems();
    assert!(
        problems[0]
            .message
            .starts_with("part `XDevKit1`: cargo could not build `"),
        "{problems:#?}"
    );
    assert!(problems.len() >= 2, "cargo's own lines: {problems:#?}");
    assert!(problems.iter().all(|p| p.items.contains(&id)));
    // Play builds it again first: the status line says so, and that the first build
    // takes long (nothing was built yet).
    h.state_mut().play();
    let status = h.state().status().unwrap().to_string();
    assert!(
        status.starts_with("Building XDevKit1's firmware with cargo…")
            && status.contains("first build"),
        "{status}"
    );
    until(&mut h, "the run ends", |app| !app.is_live());
    assert!(
        h.state().problems()[0]
            .message
            .contains("cargo could not build"),
        "{:#?}",
        h.state().problems()
    );
}

/// A Cargo project of its own in `dir`: the test firmware's manifest, lock and
/// settings with only its `echo0` program, named `restart`, built into the test
/// firmware's own target folder (so that only it is compiled, the crates being built
/// there already). Other tests' windows watch the test firmware: a change to this
/// project restarts none of them.
fn restart_project(dir: &Path) -> PathBuf {
    let from = repository().join("tests/firmware/esp32c3");
    let project = dir.join("restart");
    std::fs::create_dir_all(project.join("src/bin")).unwrap();
    std::fs::create_dir_all(project.join(".cargo")).unwrap();
    let rename = |file: &str| {
        let text = std::fs::read_to_string(from.join(file)).unwrap();
        std::fs::write(
            project.join(file),
            text.replace("name = \"simf-c3-firmware\"", "name = \"simf-c3-restart\""),
        )
        .unwrap();
    };
    rename("Cargo.toml");
    rename("Cargo.lock");
    std::fs::copy(
        from.join("rust-toolchain.toml"),
        project.join("rust-toolchain.toml"),
    )
    .unwrap();
    let target = from.join("target").display().to_string().replace('\\', "/");
    let config = std::fs::read_to_string(from.join(".cargo/config.toml"))
        .unwrap()
        .replace(
            "[build]\n",
            &format!("[build]\ntarget-dir = \"{target}\"\n"),
        );
    std::fs::write(project.join(".cargo/config.toml"), config).unwrap();
    std::fs::copy(
        from.join("src/bin/echo0.rs"),
        project.join("src/bin/restart.rs"),
    )
    .unwrap();
    project
}

#[test]
fn a_saved_rust_file_restarts_the_live_run_built_anew() {
    let test = "a_saved_rust_file_restarts_the_live_run_built_anew";
    if test_firmware(test).is_none() {
        return;
    }
    let text = devkit_sheet().replace(
        &format!("parameters = {{ firmware = \"{}\" }}", example()),
        "parameters = { firmware = \"restart\", bin = \"restart\" }",
    );
    let path = sheet("restart", &text);
    let project = restart_project(path.parent().unwrap());
    let (mut h, clock) = window(&path);
    h.state_mut().check_firmware();
    h.state_mut().play();
    assert_eq!(
        h.state().status(),
        Some("Building XDevKit1's firmware with cargo…"),
        "built before, into its config's target-dir: no word of a first build"
    );
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    to(&mut h, &clock, 30e-3);
    // Running, the status line no longer says it builds.
    let status = h.state().status().unwrap_or_default();
    assert!(status.starts_with("Live run started"), "{status}");
    assert_eq!(h.state().serial_output("XDevKit1"), "Ready\n");
    touch(&project.join("src/bin/restart.rs"), 10);
    h.state_mut().check_firmware();
    assert_eq!(
        h.state().status(),
        Some("restart.rs changed: rebuilt, run restarted")
    );
    assert_eq!(h.state().serial_output("XDevKit1"), "", "a new run");
    until(&mut h, "the new run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    // The new run is paced from where the clock stood when it began.
    clock.advance(30e-3);
    until(&mut h, "the new run reaches 30 ms", |app| {
        app.live_status().is_some_and(|s| s.time >= 30e-3)
    });
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    assert_eq!(h.state().serial_output("XDevKit1"), "Ready\n");
}

/// Where `v` crosses `level` going up (`rising`) or down, by linear interpolation.
fn crossings(t: &[f64], v: &[f64], level: f64, rising: bool) -> Vec<f64> {
    (1..t.len())
        .filter(|&k| {
            if rising {
                v[k - 1] < level && v[k] >= level
            } else {
                v[k - 1] >= level && v[k] < level
            }
        })
        .map(|k| t[k - 1] + (level - v[k - 1]) / (v[k] - v[k - 1]) * (t[k] - t[k - 1]))
        .collect()
}

#[test]
fn the_start_pages_c3_example_blinks_counts_and_hears_boot() {
    if !built("the_start_pages_c3_example_blinks_counts_and_hears_boot") {
        return;
    }
    // The example where it is shipped: its program is the c3_blink project beside it.
    let (mut h, clock) = window(&repository().join("examples/schematics/c3_devkit_blink.simf"));
    start(&mut h);
    // The LED changes every 500 ms, from the first 500 ms after the boot: dark, lit,
    // dark (its glow is its last 20 ms).
    to(&mut h, &clock, 0.25);
    let dark = h.state().live_brightness("XLED").unwrap();
    assert!(dark < 1e-3, "{dark}");
    to(&mut h, &clock, 0.75);
    let lit = h.state().live_brightness("XLED").unwrap();
    assert!(lit > 0.05, "{lit}");
    to(&mut h, &clock, 1.2);
    let dark = h.state().live_brightness("XLED").unwrap();
    assert!(dark < 1e-3, "{dark}");
    // The board has no USB host: esp-println prints on UART0, the pane's line.
    assert_eq!(h.state().serial_line("XDevKit1").as_deref(), Some("UART0"));
    assert_eq!(
        h.state().serial_output("XDevKit1"),
        "Hello from the ESP32-C3\nblink 1\nblink 2\n"
    );
    // BOOT pressed on the board, between two blinks, and held 20 ms of the run (which
    // may be a solver step past the clock): "button".
    let boot = screen(&h, [7.8, 10.7]);
    press(&mut h, boot, true);
    assert_eq!(control(&h, "boot"), 1.0, "BOOT is held");
    let pressed = h.state().live_status().unwrap().time;
    to(&mut h, &clock, pressed + 20e-3);
    press(&mut h, boot, false);
    assert_eq!(control(&h, "boot"), 0.0);
    to(&mut h, &clock, 1.3);
    assert_eq!(
        h.state().serial_output("XDevKit1"),
        "Hello from the ESP32-C3\nblink 1\nblink 2\nbutton\n"
    );
    // A probe on IO4 plots it from the start: lit for 500 ms (the timer's 500 ms
    // within 0.2 ms: the tick and the wake from WFI).
    h.state_mut().probe_at([14.0, 7.0]);
    let plot = h.state().waves().unwrap().plot();
    let s = plot.signal("V(io4)").unwrap_or_else(|| {
        panic!(
            "{:?}",
            plot.signals.iter().map(|s| &s.name).collect::<Vec<_>>()
        )
    });
    let table = &plot.runs[0].table;
    let (t, v) = (table.x(), table.y(plot.columns(s).0));
    let rises = crossings(t, v, 1.65, true);
    let falls = crossings(t, v, 1.65, false);
    assert_eq!((rises.len(), falls.len()), (1, 1), "{rises:?} {falls:?}");
    let on = falls[0] - rises[0];
    assert!((0.5..0.5002).contains(&on), "{on}");
    // Messages: the registers esp-hal set up that SimF does not model, in one line.
    let unmodeled: Vec<&str> = h
        .state()
        .problems()
        .iter()
        .map(|p| p.message.as_str())
        .filter(|m| m.contains("SimF does not model"))
        .collect();
    assert_eq!(unmodeled.len(), 1, "{unmodeled:#?}");
    assert!(unmodeled[0].starts_with("XDevKit1:c3:chip: the program used "));
}

#[test]
fn a_netlist_open_as_text_picks_each_line_of_a_c3() {
    let test = "a_netlist_open_as_text_picks_each_line_of_a_c3";
    let Some(path) = bare_c3(test) else {
        return;
    };
    // The bare C3's netlist, opened as text.
    let text = SimfApp::from_path(&path, Vec::new())
        .unwrap()
        .netlist_text()
        .unwrap();
    let cir = path.with_file_name("main.cir");
    std::fs::write(&cir, &text).unwrap();
    let (mut h, clock) = window(&cir);
    start(&mut h);
    to(&mut h, &clock, 30e-3);
    let ports: Vec<String> = h
        .state()
        .serial_ports()
        .into_iter()
        .map(|p| p.label)
        .collect();
    assert_eq!(ports, ["XU1 USB Serial/JTAG", "XU1 UART1", "V2"], "{text}");
    assert_eq!(h.state().serial_output_on("XU1", "UART1"), "HI\n");
}

#[test]
fn a_baud_picked_on_the_devkits_uart0_is_the_one_the_run_types_at() {
    if !built("a_baud_picked_on_the_devkits_uart0_is_the_one_the_run_types_at") {
        return;
    }
    let (mut h, clock) = window(&sheet("baud", &devkit_sheet()));
    assert_eq!(h.state().serial_monitors()[0].settings.baud, 115_200);
    assert!(h.state_mut().set_serial_baud("XDevKit1", 9600));
    // Kept as UART0's, not as a setting of the whole part.
    let settings = &h
        .state()
        .document()
        .schematic()
        .part_named("XDevKit1")
        .unwrap()
        .settings;
    assert_eq!(
        settings.get("serial.uart0.baud").map(String::as_str),
        Some("9600")
    );
    assert!(!settings.contains_key("serial.baud"), "{settings:?}");
    start(&mut h);
    to(&mut h, &clock, 30e-3);
    let text = h.state().live_netlist().unwrap().to_string();
    assert!(text.contains("uart(\"\" baud=9600)"), "{text}");
    // The program greets at 115200 Bd: at 9600 the monitor reads something else.
    let read = h.state().serial_output("XDevKit1");
    assert!(!read.is_empty() && !read.contains("Hello"), "{read:?}");
    assert!(!read.contains("ESP32"), "{read:?}");
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}
