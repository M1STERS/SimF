//! The serial terminal of a live run: a board's USB-serial line in the netlist that
//! runs, typing into it, and what the chip sends back.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::Vec2;
use egui_kittest::Harness;
use simf_gui::SimfApp;
use simf_gui::run::{Ending, ManualClock, State};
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
fn a_live_run_gives_a_board_its_usb_serial_line() {
    let path = sheet("line", &echo_board("8m"));
    let (mut h, _clock) = window(&path);
    h.state_mut().set_serial_baud(19200);
    h.state_mut().run_live();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    let text = h.state().live_netlist().unwrap().to_string();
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
    assert_eq!(ports[0].source.as_deref(), Some("VUSB_XUNO"));
}

#[test]
fn typed_bytes_reach_the_chip_as_a_uart_source_s_would() {
    let path = sheet("echo", &echo_board("8m"));
    let (mut h, clock) = window(&path);
    h.state_mut().run_live();
    h.step();
    until(&mut h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
    to(&mut h, &clock, 2e-3);
    let typed_at = h.state().live_status().unwrap().time;
    h.state_mut().set_serial_ending(Ending::Newline);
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
    assert_eq!(live.len(), 6, "{live:?}");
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
    let usb = simf_gui::run::add_usb_lines(document.schematic(), &catalog, &mut generated, 9600);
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
    h.state_mut().run_live();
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
