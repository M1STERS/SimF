//! The serial lines of a live run: a board's USB-serial line and a bare chip's adapter in
//! the netlist that runs, typing into them, and what the chip sends back.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::run::{ManualClock, MonitorSettings, State, View, typed_settings};
use simf_gui::{Drawer, SimfApp};
use simf_schematic::Document;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A folder of its own for a test, with `sheet.simf` holding `text`.
fn sheet(test: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-serial-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sheet.simf");
    std::fs::write(&path, text).unwrap();
    path
}

fn window(path: &Path) -> (Harness<'static, SimfApp>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(Document::open(path).unwrap(), Vec::new());
    app.set_live_clock(clock.clone());
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    (h, clock)
}

fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "never: {what} ({:?}, {:?})",
            h.state().live_status(),
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

fn to(h: &mut Harness<'_, SimfApp>, clock: &ManualClock, t: f64) {
    clock.set(t);
    until(h, "the run reaches the clock", |app| {
        app.live_status().is_some_and(|s| s.time >= t)
    });
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
}

/// An Uno running `echo.hex` (it sends back each byte it receives, at 9600 Bd).
fn echo_board(tstop: &str) -> String {
    let hex = repository().join("tests/sketches/echo/echo.hex");
    let hex = hex
        .canonicalize()
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "/");
    let hex = hex.strip_prefix("//?/").unwrap_or(&hex).to_string();
    format!(
        r#"format = 1

[simulation]
command = ".tran 0 {tstop}"

[[part]]
name = "XUNO"
component = "arduino_uno"
at = [0, 0]
parameters = {{ firmware = "{hex}", lfuse = "0xDF" }}

[[ground]]
at = [10, 13]
"#
    )
}

#[test]
fn a_board_run_with_a_scope_opens_the_scope_s_panel_and_not_the_monitor() {
    // The board's D9 to the scope's A (D9 is the Uno's 10th pin on its left, at (0, 9)).
    let text = format!(
        "{}\n[[part]]\nname = \"X1\"\ncomponent = \"oscilloscope\"\nat = [-12, 8]\n\
         [[wire]]\nfrom = [-12, 9]\nto = [0, 9]\n",
        echo_board("8m")
    );
    let path = sheet("scope", &text);
    let (mut h, clock) = window(&path);
    // Even after the Serial monitor was in front.
    h.state_mut().show_drawer(Drawer::Serial);
    h.state_mut().play();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    to(&mut h, &clock, 1e-3);
    assert_eq!(h.state().drawer(), Drawer::Instruments);
    assert_ne!(h.state().scope_channels("X1").unwrap()[0], "not connected");
    h.state_mut().stop();
}

#[test]
fn a_live_run_gives_a_board_its_usb_serial_line() {
    let path = sheet("line", &echo_board("8m"));
    let (mut h, clock) = window(&path);
    assert!(h.state_mut().set_serial_baud("XUNO", 19200));
    h.state_mut().play();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    let text = h.state().live_netlist().unwrap().to_string();
    // The Serial monitor is in front, and stays there once the first points come.
    assert_eq!(h.state().drawer(), Drawer::Serial);
    to(&mut h, &clock, 1e-3);
    assert!(h.state().waves().is_some(), "the first points");
    assert_eq!(h.state().drawer(), Drawer::Serial);
    assert_eq!(h.state().drawer_open(), Some(true));
    // D0 is the Uno's first pin: its node is the first after the name.
    let d0 = text
        .lines()
        .find(|l| l.starts_with("XUNO "))
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap()
        .to_string();
    assert!(
        text.contains("VUSB_XUNO usb_xuno 0 uart(\"\" baud=19200)\n"),
        "{text}"
    );
    assert!(
        text.contains(&format!("RUSB_XUNO usb_xuno {d0} 1k\n")),
        "{text}"
    );
    assert!(text.ends_with(".end\n"), "{text}");
    // The schematic's own netlist has none of it.
    h.state_mut().stop();
    h.state_mut().wait_for_live();
    let ports = h.state().serial_ports();
    assert_eq!(ports.len(), 1, "{ports:?}");
    assert_eq!(ports[0].label, "XUNO");
    // The Serial monitor keeps its tab after the run, while another tab is shown.
    h.state_mut().show_drawer(Drawer::Messages);
    h.run();
    h.get_by_label("Serial monitor (1)");
    assert_eq!(ports[0].source.as_deref(), Some("VUSB_XUNO"));
}

#[test]
fn a_monitor_at_another_baud_does_not_read_the_chips_text() {
    // The Uno sends at 9600 Bd. The monitor's baud changed during the run holds from
    // then on, for what it reads and for what it types.
    let path = sheet("wrong-baud", &echo_board("40m"));
    let (mut h, clock) = window(&path);
    h.state_mut().play();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    to(&mut h, &clock, 2e-3);
    h.state_mut().send_serial("XUNO", "hi").unwrap();
    to(&mut h, &clock, 10e-3);
    assert_eq!(h.state().serial_output("XUNO"), "hi\n");
    for (baud, at) in [(115_200, 20e-3), (1200, 40e-3)] {
        assert!(h.state_mut().set_serial_baud("XUNO", baud));
        h.state_mut().send_serial("XUNO", "hello").unwrap();
        to(&mut h, &clock, at);
        let text = h.state().serial_output("XUNO");
        let read = text.strip_prefix("hi\n").unwrap();
        assert!(!read.is_empty(), "at {baud} Bd it reads something");
        assert!(
            !read.contains('h') && !read.contains("ell"),
            "{baud} Bd: {read:?}"
        );
    }
    // Back at the chip's own, both understand each other again, in the same run.
    assert!(h.state_mut().set_serial_baud("XUNO", 9600));
    // (The six bytes typed at 1200 Bd take 50 ms to go out.)
    to(&mut h, &clock, 80e-3);
    h.state_mut().send_serial("XUNO", "hello").unwrap();
    to(&mut h, &clock, 95e-3);
    let text = h.state().serial_output("XUNO");
    assert!(text.ends_with("hello\n"), "{text:?}");
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

#[test]
fn a_baud_changed_during_the_run_is_the_one_typed_at() {
    // Play with the monitor at a wrong baud, then set the right one: what is typed
    // reaches the chip, without another Play.
    let path = sheet("late-baud", &echo_board("40m"));
    let (mut h, clock) = window(&path);
    assert!(h.state_mut().set_serial_baud("XUNO", 115_200));
    h.state_mut().play();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    to(&mut h, &clock, 2e-3);
    assert!(h.state_mut().set_serial_baud("XUNO", 9600));
    h.state_mut().send_serial("XUNO", "hi").unwrap();
    to(&mut h, &clock, 10e-3);
    assert_eq!(h.state().serial_output("XUNO"), "hi\n");
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

#[test]
fn typed_bytes_reach_the_chip_as_a_uart_source_s_would() {
    let path = sheet("echo", &echo_board("8m"));
    let (mut h, clock) = window(&path);
    h.state_mut().play();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    to(&mut h, &clock, 2e-3);
    let typed_at = h.state().live_status().unwrap().time;
    h.state_mut().send_serial("XUNO", "hi").unwrap();
    to(&mut h, &clock, 8e-3);
    assert_eq!(h.state().serial_output("XUNO"), "hi\n");
    let text = h.state().live_netlist().unwrap().to_string();
    let live: Vec<(f64, String)> = h
        .state()
        .live_events()
        .iter()
        .filter(|e| e.what.contains("USART0") && e.time <= 8e-3)
        .map(|e| (e.time, e.what.clone()))
        .collect();
    h.state_mut().stop();
    h.state_mut().wait_for_live();
    // The output stays after the run.
    assert_eq!(h.state().serial_output("XUNO"), "hi\n");

    // The same netlist with the bytes in its source's text, from that time.
    let batch = text.replace(
        "uart(\"\" baud=9600)",
        &format!("uart(\"hi\\n\" baud=9600 delay={typed_at:?})"),
    );
    assert_ne!(batch, text);
    let dir = path.parent().unwrap();
    let netlist = simf_netlist::parse_with(&batch, dir, &Default::default())
        .unwrap_or_else(|e| panic!("{e}\n{batch}"));
    let simulation = simf_netlist::simulate(&netlist).unwrap();
    let batch: Vec<(f64, String)> = simulation.runs[0].datasets[0]
        .events
        .iter()
        .filter(|e| e.what.contains("USART0"))
        .map(|e| (e.time, e.what.clone()))
        .collect();
    // Three bytes received, how it sends, three sent.
    assert_eq!(live.len(), 7, "{live:?}");
    assert_eq!(
        live.iter().map(|(_, w)| w).collect::<Vec<_>>(),
        batch.iter().map(|(_, w)| w).collect::<Vec<_>>()
    );
    for ((a, what), (b, _)) in live.iter().zip(&batch) {
        assert_eq!(a, b, "{what}: live {a}, batch {b}");
    }
}

#[test]
fn the_usb_line_takes_names_the_schematic_leaves_free() {
    let mut text = echo_board("8m");
    text.push_str(
        "\n[[part]]\nname = \"RUSB_XUNO\"\nelement = \"R\"\nat = [-20, 0]\nvalue = \"1k\"\n\n\
         [[ground]]\nat = [-20, 0]\n\n[[ground]]\nat = [-20, 4]\n",
    );
    let path = sheet("names", &text);
    let document = Document::open(&path).unwrap();
    let catalog = simf_schematic::Catalog::for_folder(&document.folder(), &[]);
    let mut generated = simf_schematic::generate(document.schematic(), &catalog, "sheet").unwrap();
    let lines_before = generated.lines.len();
    let usb =
        simf_gui::run::add_usb_lines(document.schematic(), &catalog, &mut generated, |_| 9600)
            .lines;
    assert_eq!(usb.len(), 1);
    assert_eq!(usb[0].source, "VUSB_XUNO");
    assert!(
        generated.text.contains("\nRUSB_XUNO_1 usb_xuno "),
        "{}",
        generated.text
    );
    assert!(
        generated.text.contains("\nRUSB_XUNO 0 0 1k\n"),
        "{}",
        generated.text
    );
    // Each added line has its source: the comment, then the board's part twice.
    assert_eq!(generated.lines.len(), lines_before + 3);
    assert_eq!(generated.text.lines().count(), generated.lines.len());
    let text: Vec<&str> = generated.text.lines().collect();
    let board = text.iter().position(|l| l.starts_with("XUNO ")).unwrap();
    let board = generated.lines[board];
    assert!(
        matches!(board, simf_schematic::LineSource::Part(_)),
        "{board:?}"
    );
    let n = generated.lines.len();
    assert!(text[n - 4].starts_with('*'), "{}", text[n - 4]);
    assert!(text[n - 3].starts_with("VUSB_XUNO "), "{}", text[n - 3]);
    assert!(text[n - 2].starts_with("RUSB_XUNO_1 "), "{}", text[n - 2]);
    assert_eq!(
        generated.lines[n - 4..],
        [
            simf_schematic::LineSource::Comment,
            board,
            board,
            simf_schematic::LineSource::End
        ]
    );
}

#[test]
fn lines_sent_at_once_follow_each_other_on_the_line() {
    let path = sheet("queue", &echo_board("20m"));
    let (mut h, clock) = window(&path);
    h.state_mut().play();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    to(&mut h, &clock, 2e-3);
    // Both at the same run time: the second waits for the first's last stop bit.
    h.state_mut().send_serial("XUNO", "ab").unwrap();
    h.state_mut().send_serial("XUNO", "cd").unwrap();
    to(&mut h, &clock, 12e-3);
    assert_eq!(h.state().serial_output("XUNO"), "ab\ncd\n");
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

/// Two bare chips, XU1 and XU2, a scope X3 and a board XUNO, with `wiring` after them;
/// `at(part, pin)` gives where a pin of the first sheet is, for that wiring.
fn chips_sheet(test: &str, wiring: impl Fn(&dyn Fn(&str, &str) -> [i32; 2]) -> String) -> PathBuf {
    let parts = "format = 1\n\n[simulation]\ncommand = \".tran 0 1m\"\n\n\
         [[part]]\nname = \"XU1\"\ncomponent = \"atmega328p\"\nat = [0, 0]\n\
         parameters = { firmware = \"a.hex\" }\n\n\
         [[part]]\nname = \"XU2\"\ncomponent = \"atmega328p\"\nat = [40, 0]\n\
         parameters = { firmware = \"b.hex\" }\n\n\
         [[part]]\nname = \"X3\"\ncomponent = \"oscilloscope\"\nat = [80, 0]\n\n\
         [[part]]\nname = \"XUNO\"\ncomponent = \"arduino_uno\"\nat = [120, 0]\n\
         parameters = { firmware = \"c.hex\" }\n\n\
         [[part]]\nname = \"X4\"\ncomponent = \"dc_voltmeter\"\nat = [160, 0]\n"
        .to_string();
    let first = sheet(test, &parts);
    let document = Document::open(&first).unwrap();
    let catalog = simf_schematic::Catalog::for_folder(&document.folder(), &[]);
    let at = |part: &str, pin: &str| {
        let part = document
            .schematic()
            .parts
            .iter()
            .find(|p| p.name == part)
            .unwrap();
        let pins = catalog.pins(part).unwrap();
        let pin = pins.iter().find(|p| p.name == pin).unwrap();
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

/// The serial lines a live run of `path` adds, with XU2 at 115200 baud and the others
/// at 9600, and the netlist with them.
fn usb_lines(path: &Path) -> (simf_gui::run::UsbLines, String, String) {
    usb_lines_at(path, |p, _| if p.name == "XU2" { 115_200 } else { 9600 })
}

/// [`usb_lines`], each part's at `baud`.
fn usb_lines_at(
    path: &Path,
    baud: impl Fn(&simf_schematic::Part, &simf_schematic::Catalog) -> u32,
) -> (simf_gui::run::UsbLines, String, String) {
    let document = Document::open(path).unwrap();
    let catalog = simf_schematic::Catalog::for_folder(&document.folder(), &[]);
    let mut generated = simf_schematic::generate(document.schematic(), &catalog, "sheet").unwrap();
    let before = generated.text.clone();
    let lines = simf_gui::run::add_usb_lines(document.schematic(), &catalog, &mut generated, |p| {
        baud(p, &catalog)
    });
    (lines, before, generated.text)
}

#[test]
fn a_bare_chip_gets_a_line_on_its_free_rxd_at_its_own_baud() {
    // XU1's PD0 read by the scope only; XU2's PD0 by the voltmeter only; the Uno's D0
    // tied to ground.
    let path = chips_sheet("free", |at| {
        format!(
            "{}{}{}{}[[ground]]\nat = [{}, {}]\n",
            label("rx1", at("XU1", "pd0")),
            label("rx1", at("X3", "a")),
            label("rx2", at("XU2", "pd0")),
            label("rx2", at("X4", "p")),
            at("XUNO", "d0")[0],
            at("XUNO", "d0")[1],
        )
    });
    let (usb, before, text) = usb_lines(&path);
    let parts: Vec<&str> = usb.lines.iter().map(|l| l.part.as_str()).collect();
    assert_eq!(parts, ["XU1", "XU2", "XUNO"], "{text}");
    assert!(usb.listening.is_empty(), "{:?}", usb.listening);
    assert!(
        text.contains("\nVUSB_XU1 usb_xu1 0 uart(\"\" baud=9600)\n"),
        "{text}"
    );
    assert!(text.contains("\nRUSB_XU1 usb_xu1 rx1 1k\n"), "{text}");
    assert!(
        text.contains("\nVUSB_XU2 usb_xu2 0 uart(\"\" baud=115200)\n"),
        "{text}"
    );
    assert!(text.contains("\nRUSB_XU2 usb_xu2 rx2 1k\n"), "{text}");
    // A board's line is always there, as its USB chip is soldered to D0.
    assert!(text.contains("\nRUSB_XUNO usb_xuno 0 1k\n"), "{text}");
    // The schematic's own netlist has none of it.
    assert!(!before.contains("VUSB_"), "{before}");
}

#[test]
fn a_bare_chip_whose_rxd_is_wired_only_listens_and_says_to_what() {
    // XU1's PD0 to XU2's PD1 (TXD) and the Uno's D1; XU2's PD0 to ground.
    let path = chips_sheet("wired", |at| {
        format!(
            "{}{}{}[[ground]]\nat = [{}, {}]\n",
            label("link", at("XU1", "pd0")),
            label("link", at("XU2", "pd1")),
            label("link", at("XUNO", "d1")),
            at("XU2", "pd0")[0],
            at("XU2", "pd0")[1],
        )
    });
    let (usb, _, text) = usb_lines(&path);
    let parts: Vec<&str> = usb.lines.iter().map(|l| l.part.as_str()).collect();
    assert_eq!(parts, ["XUNO"], "{text}");
    assert!(
        !text.contains("VUSB_XU1") && !text.contains("VUSB_XU2"),
        "{text}"
    );
    let listening: Vec<(&str, &str, Vec<String>)> = usb
        .listening
        .iter()
        .map(|l| (l.part.as_str(), l.pin.as_str(), l.wired_to.clone()))
        .collect();
    assert_eq!(
        listening,
        [
            (
                "XU1",
                "pd0",
                vec!["XU2's pd1".to_string(), "XUNO's D1".to_string()]
            ),
            ("XU2", "pd0", vec!["ground".to_string()]),
        ]
    );
    assert_eq!(
        usb.listening[0].reason(),
        "RX (pd0) is wired to XU2's pd1 and XUNO's D1: this monitor only listens"
    );
    assert_eq!(
        usb.listening[1].reason(),
        "RX (pd0) is wired to ground: this monitor only listens"
    );
}

/// A part of two ATmega328Ps with `settings`: `helper`, declared first, prints four
/// readings of its supply (the analog sketch), and `main`, which the part's `[serial]`
/// types into, sends back what it receives (the echo sketch).
fn twin_sheet(test: &str, settings: &str) -> PathBuf {
    let echo = echo_board("40m");
    let echo = echo.split("firmware = \"").nth(1).unwrap();
    let echo = echo.split('"').next().unwrap();
    let analog = echo.replace("echo", "analog");
    let path = sheet(
        test,
        &format!(
            "format = 1\n\n[simulation]\ncommand = \".tran 0 40m\"\n\n\
             [[part]]\nname = \"XTWIN\"\ncomponent = \"twin\"\nat = [0, 0]\n\
             parameters = {{ echo = \"{echo}\", analog = \"{analog}\" }}\n\
             settings = {{ {settings} }}\n\n[[ground]]\nat = [10, 13]\n"
        ),
    );
    // A chip's pins, each on a node of its own but those named here.
    let chip = |name: &str, firmware: &str, named: &[(&str, &str)]| {
        let mut nodes = Vec::new();
        let mut connect = Vec::new();
        for port in ["pb", "pc", "pd"] {
            for k in 0..if port == "pc" { 7 } else { 8 } {
                let pin = format!("{port}{k}");
                let node = named.iter().find(|(p, _)| *p == pin).map_or_else(
                    || {
                        nodes.push(format!("\"{name}_{pin}\""));
                        format!("{name}_{pin}")
                    },
                    |(_, n)| n.to_string(),
                );
                connect.push(format!("{pin} = \"{node}\""));
            }
        }
        nodes.push(format!("\"{name}_aref\""));
        let part = format!(
            "[[subcomponent]]\nname = \"{name}\"\ncomponent = \"atmega328p\"\n\
             connect = {{ {}, aref = \"{name}_aref\", vcc = \"vcc\", avcc = \"vcc\", \
             gnd = \"0\", gnd2 = \"0\" }}\n\
             parameters = {{ firmware = \"{firmware}\", lfuse = \"lfuse\" }}\n\n",
            connect.join(", ")
        );
        (nodes, part)
    };
    let supply = ["pc0", "pc1", "pc2", "pc3"].map(|p| (p, "vcc"));
    let (mut nodes, helper) = chip("helper", "analog", &supply);
    let (more, main) = chip("main", "echo", &[("pd0", "d0")]);
    nodes.extend(more);
    std::fs::write(
        path.with_file_name("twin.toml"),
        format!(
            "format = 1\n\n[component]\nname = \"twin\"\n\
             description = \"Two ATmega328Ps\"\npins = [\"d0\"]\n\
             nodes = [\"vcc\", {}]\n\n[parameters]\n\
             echo = {{ type = \"text\", file = true }}\n\
             analog = {{ type = \"text\", file = true }}\n\
             lfuse = {{ type = \"text\", default = \"0xDF\" }}\n\n\
             [serial]\npin = \"d0\"\nr = \"1k\"\n\n\
             [[voltage_source]]\nname = \"supply\"\nbetween = [\"vcc\", \"0\"]\nvalue = 5\n\n\
             {helper}{main}",
            nodes.join(", ")
        ),
    )
    .unwrap();
    path
}

/// The tabs of the twin part's pane.
const TWIN: [&str; 2] = ["main:chip USART0", "helper:chip USART0"];

#[test]
fn two_chips_of_one_part_each_have_a_tab_and_their_own_bytes() {
    let path = twin_sheet("twin", "");
    let (mut h, clock) = window(&path);
    assert_eq!(h.state().serial_lines("XTWIN"), TWIN);
    h.state_mut().play();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    // The sketch's Serial.begin comes first: before it the chip misses bytes.
    to(&mut h, &clock, 5e-3);
    // Typing goes to the chip on the `[serial]`'s pin, though it is declared second; the
    // other's tab only listens.
    assert!(h.state_mut().select_serial_line("XTWIN", TWIN[1]));
    let e = h.state_mut().send_serial("XTWIN", "no").unwrap_err();
    assert!(e.contains("helper"), "{e}");
    assert!(h.state_mut().select_serial_line("XTWIN", TWIN[0]));
    h.state_mut().send_serial("XTWIN", "ab").unwrap();
    to(&mut h, &clock, 35e-3);
    assert_eq!(h.state().serial_output_on("XTWIN", TWIN[0]), "ab\n");
    let helper = h.state().serial_output_on("XTWIN", TWIN[1]);
    assert_eq!(helper, "1023\n1023\n1023\n1023\n");
    // The combined log names both.
    let log = h.state().serial_log();
    for (name, text) in [(TWIN[0], "ab"), (TWIN[1], "1023")] {
        assert!(
            log.lines()
                .any(|l| l.contains(&format!("XTWIN {name}")) && l.ends_with(&format!("› {text}"))),
            "{log}"
        );
    }
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

#[test]
fn settings_saved_for_a_part_of_two_chips_stay_the_typed_chip_s() {
    let path = twin_sheet(
        "twin-settings",
        "\"serial.view\" = \"hex\", \"serial.baud\" = \"19200\"",
    );
    let (mut h, _) = window(&path);
    let shown = |h: &Harness<'_, SimfApp>| h.state().serial_monitors()[0].settings;
    assert_eq!(h.state().monitor_warnings(), Vec::<String>::new());
    assert_eq!((shown(&h).view, shown(&h).baud), (View::Hex, 19200));
    // The baud is that of the line that is typed into.
    let (lines, _, netlist) = usb_lines_at(&path, |p, c| typed_settings(p, c).baud);
    assert_eq!(
        (lines.lines[0].baud, &*lines.lines[0].line),
        (19200, TWIN[0])
    );
    assert!(netlist.contains("uart(\"\" baud=19200)"), "{netlist}");
    // The other chip has its own, under keys with its name.
    assert!(h.state_mut().select_serial_line("XTWIN", TWIN[1]));
    assert_eq!((shown(&h).view, shown(&h).baud), (View::Text, 9600));
    let echo = MonitorSettings {
        echo: true,
        ..shown(&h)
    };
    assert!(h.state_mut().set_serial_settings("XTWIN", echo));
    let saved = &h.state().document().schematic().parts[0].settings;
    let saved: Vec<(&str, &str)> = saved.iter().map(|(k, v)| (&**k, &**v)).collect();
    assert_eq!(
        saved,
        [
            ("serial.baud", "19200"),
            ("serial.helper:chip:usart0.echo", "true"),
            ("serial.view", "hex"),
        ]
    );
    assert_eq!(h.state().monitor_warnings(), Vec::<String>::new());
    assert!(shown(&h).echo);
}

/// A Mega's Serial1 may send before its Serial (a byte at 38400 Bd takes a quarter of one
/// at 9600). Text begun in its pane is for the line it was begun on; the other line reads
/// right at its own baud.
#[test]
fn a_mega_s_pane_stays_on_the_line_typed_into_and_reads_another_at_its_baud() {
    if simf_netlist::arduino::Lookup::system(None).find().is_err() {
        eprintln!("skipped: arduino-cli is not installed");
        return;
    }
    let example = simf_gui::examples::EXAMPLES
        .iter()
        .find(|e| e.file() == "mega_uno.simf")
        .unwrap();
    let dir = std::env::temp_dir().join(format!("simf-gui-serial-mega-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut h, clock) = window(&example.copy_to(&dir).unwrap());
    h.state_mut().play();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    // Before any has sent, typed text is begun: the pane stays on its line, though USART1
    // is the first to send, 1.9 ms from power-up.
    to(&mut h, &clock, 1e-3);
    h.get_all_by_role(eframe::egui::accesskit::Role::TextInput)
        .min_by(|a, b| a.rect().min.x.total_cmp(&b.rect().min.x))
        .unwrap()
        .focus();
    h.step();
    h.event(eframe::egui::Event::Text("hi".into()));
    h.step();
    to(&mut h, &clock, 2.2e-3);
    assert_eq!(h.state().serial_output_on("XMEGA", "USART0"), "");
    assert_eq!(h.state().serial_line("XMEGA").as_deref(), Some("USART0"));
    for k in 1..=5 {
        to(&mut h, &clock, f64::from(k) * 20e-3);
    }
    assert!(h.state().serial_output("XMEGA").starts_with("knob 12"));
    // The knob's byte, once the line's baud is the sketch's.
    assert!(h.state_mut().select_serial_line("XMEGA", "USART1"));
    assert!(h.state_mut().set_serial_baud("XMEGA", 38400));
    let before = h.state().serial_output("XMEGA").len();
    for k in 6..=9 {
        to(&mut h, &clock, f64::from(k) * 20e-3);
    }
    let text = h.state().serial_output("XMEGA");
    assert!(
        ["\\x80", "\\x7F"].contains(&&text[text.len() - 4..]),
        "{text}"
    );
    assert!(text.len() > before);
    h.state_mut().stop();
    let _ = std::fs::remove_dir_all(&dir);
}
