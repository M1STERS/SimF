//! The Serial monitor: a pane for each part with a microcontroller, side by side, the
//! combined log, a bare chip typed into through its adapter, a chip that only listens,
//! the settings saved with each part, pop out and Dock, Run for, and a netlist open as
//! text with its port picker.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::run::{Ending, ManualClock, MonitorSettings, State, View};
use simf_gui::{Drawer, SimfApp};
use simf_schematic::Document;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The absolute path of the sketch `case`'s program, as a sheet writes it.
fn firmware(case: &str) -> String {
    let hex = repository().join(format!("tests/sketches/{case}/{case}.hex"));
    let hex = hex
        .canonicalize()
        .unwrap()
        .display()
        .to_string()
        .replace('\\', "/");
    hex.strip_prefix("//?/").unwrap_or(&hex).to_string()
}

/// A folder of its own for a test, with `name` holding `text`.
fn file(test: &str, name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-monitor-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// Where a pin is on a sheet: a part's name and its pin's name (or index).
type At<'a> = &'a dyn Fn(&str, &str) -> [i32; 2];

/// A sheet with `parts`, and `wiring(at)` after them, `at` giving where a pin of the
/// parts is.
fn sheet(test: &str, parts: &str, wiring: impl Fn(At<'_>) -> String) -> PathBuf {
    let first = file(test, "sheet.simf", parts);
    let document = Document::open(&first).unwrap();
    let catalog = simf_schematic::Catalog::for_folder(&document.folder(), &[]);
    let at = |part: &str, pin: &str| {
        let part = document
            .schematic()
            .parts
            .iter()
            .find(|p| p.name == part)
            .unwrap_or_else(|| panic!("no part {part}"));
        let pins = catalog.pins(part).unwrap();
        let pin = match pin.parse::<usize>() {
            Ok(k) => &pins[k],
            Err(_) => pins.iter().find(|p| p.name == pin).unwrap(),
        };
        [pin.at.x, pin.at.y]
    };
    file(test, "sheet.simf", &format!("{parts}\n{}", wiring(&at)))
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

/// A bare ATmega328P XU1 running `echo.hex` (it sends back each byte it receives, at
/// 9600 Bd), on 5 V from V1, its clock external (lfuse 0xC0).
fn chip_parts() -> String {
    format!(
        "[[part]]\nname = \"XU1\"\ncomponent = \"atmega328p\"\nat = [40, 0]\n\
         parameters = {{ firmware = \"{}\", lfuse = \"0xC0\" }}\n\n\
         [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [30, 0]\nvalue = \"5\"\n\n",
        firmware("echo")
    )
}

/// XU1's supply and grounds.
fn chip_power(at: At<'_>) -> String {
    let mut text = String::new();
    for (part, pin) in [("XU1", "vcc"), ("XU1", "avcc"), ("V1", "0")] {
        text.push_str(&label("v5", at(part, pin)));
    }
    for (part, pin) in [("XU1", "gnd"), ("XU1", "gnd2"), ("V1", "1")] {
        text.push_str(&ground(at(part, pin)));
    }
    text
}

/// An Uno XUNO running `analog.hex` (it prints A0 to A3 once, a line each, at boot),
/// then the bare chip XU1; with `command`, and `wiring` after the power.
fn two_chips(test: &str, command: &str, wiring: impl Fn(At<'_>) -> String) -> PathBuf {
    let parts = format!(
        "format = 1\n\n[simulation]\ncommand = \"{command}\"\n\n\
         [[part]]\nname = \"XUNO\"\ncomponent = \"arduino_uno\"\nat = [0, 0]\n\
         parameters = {{ firmware = \"{}\", lfuse = \"0xC0\" }}\n\n{}",
        firmware("analog"),
        chip_parts()
    );
    sheet(test, &parts, |at| {
        format!(
            "{}{}{}",
            ground(at("XUNO", "gnd")),
            chip_power(at),
            wiring(at)
        )
    })
}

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

fn until(h: &mut Harness<'_, SimfApp>, what: &str, ok: impl Fn(&SimfApp) -> bool) {
    let start = Instant::now();
    while !ok(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(180),
            "never: {what} ({:?}, {:?})",
            h.state().live_status(),
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
}

fn play(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().play();
    h.step();
    until(h, "the run starts", |app| {
        app.live_status().is_some_and(|s| s.state == State::Running)
    });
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

/// The four lines `analog.hex` prints: numbers from 0 to 1023.
fn four_readings(screen: &str) {
    let lines: Vec<&str> = screen.lines().collect();
    assert_eq!(lines.len(), 4, "{screen:?}");
    for line in lines {
        let code: u32 = line.parse().unwrap_or_else(|_| panic!("{screen:?}"));
        assert!(code <= 1023, "{screen:?}");
    }
}

#[test]
fn two_chips_show_their_own_text_side_by_side_and_in_one_log() {
    let path = two_chips("two", ".tran 0 1", |_| String::new());
    let (mut h, clock) = window(&path);
    let parts: Vec<String> = h
        .state()
        .serial_monitors()
        .into_iter()
        .map(|m| format!("{} · {}", m.part, m.title))
        .collect();
    assert_eq!(parts, ["XUNO · Arduino Uno", "XU1 · ATmega328P"]);
    h.state_mut().show_drawer(Drawer::Serial);
    h.run();
    h.get_by_label("Serial monitor (2)");
    h.get_by_label("XU1 · ATmega328P");
    h.get_by_label("Press Play: what XU1 sends shows here");
    assert_eq!(
        h.state().serial_typing("XU1"),
        Err("Press Play to type".into())
    );
    assert_eq!(h.get_all_by_label("Press Play to type").count(), 2);

    play(&mut h);
    // The monitor comes to the front, with no scope to watch.
    assert_eq!(h.state().drawer(), Drawer::Serial);
    to(&mut h, &clock, 30e-3);
    four_readings(&h.state().serial_screen("XUNO"));
    assert_eq!(h.state().serial_screen("XU1"), "");
    assert_eq!(h.state().serial_typing("XU1"), Ok("VUSB_XU1".into()));
    assert_eq!(h.state().serial_typing("XUNO"), Ok("VUSB_XUNO".into()));
    // Typed through the bare chip's adapter on its free RXD, with XU1's own ending.
    let xu1 = h.state().serial_monitors()[1].settings;
    h.state_mut().set_serial_settings(
        "XU1",
        MonitorSettings {
            ending: Ending::Both,
            ..xu1
        },
    );
    h.state_mut().send_serial("XU1", "hi").unwrap();
    to(&mut h, &clock, 40e-3);
    assert_eq!(h.state().serial_screen("XU1"), "hi");
    assert_eq!(h.state().serial_output("XU1"), "hi\n");
    four_readings(&h.state().serial_screen("XUNO"));
    // The lamps, 0.1 s after a byte: XU1 received and sent; the Uno only sent.
    assert_eq!(h.state().serial_lamps("XU1"), (true, true));
    assert_eq!(h.state().serial_lamps("XUNO"), (false, true));
    // With Echo, what was typed comes first, after `> `.
    let xu1 = h.state().serial_monitors()[1].settings;
    assert!(!xu1.echo, "Echo is off by default");
    h.state_mut()
        .set_serial_settings("XU1", MonitorSettings { echo: true, ..xu1 });
    assert_eq!(h.state().serial_screen("XU1"), "> hi\nhi");
    // In Hex, every byte, the `\r` the chip sent back too.
    h.state_mut().set_serial_settings(
        "XU1",
        MonitorSettings {
            echo: true,
            view: View::Hex,
            ..xu1
        },
    );
    assert_eq!(h.state().serial_screen("XU1"), "> 68 69 0D 0A\n68 69 0D 0A");

    // One log: the Uno's lines at boot, then what XU1 was typed and sent back.
    h.state_mut().set_serial_merged(true);
    h.run();
    let log = h.state().serial_log();
    let rows: Vec<(f64, &str, &str)> = log
        .lines()
        .map(|row| {
            let (time, rest) = row.split_once(" ms  ").unwrap_or_else(|| panic!("{row}"));
            let (part, text) = rest.split_once(" › ").unwrap_or_else(|| panic!("{row}"));
            (time.trim().parse().unwrap(), part.trim_end(), text)
        })
        .collect();
    let parts: Vec<&str> = rows.iter().map(|r| r.1).collect();
    assert_eq!(
        parts,
        ["XUNO", "XUNO", "XUNO", "XUNO", "XU1", "XU1"],
        "{log}"
    );
    assert_eq!(
        (rows[4].2, rows[5].2),
        ("> 68 69 0D 0A", "68 69 0D 0A"),
        "{log}"
    );
    assert!(rows.windows(2).all(|w| w[0].0 <= w[1].0), "{log}");
    assert!(rows[4].0 >= 30.0, "typed after 30 ms: {log}");
    // In columns: the times to the right, the parts to the left.
    let columns: Vec<usize> = log.lines().map(|r| r.find('›').unwrap()).collect();
    assert!(columns.iter().all(|&c| c == columns[0]), "{log}");
    let units: Vec<usize> = log.lines().map(|r| r.find(" ms ").unwrap()).collect();
    assert!(units.iter().all(|&c| c == units[0]), "{log}");
    // A pane hidden under Show leaves the log too.
    let uno = h.state().serial_monitors()[0].settings;
    h.state_mut().set_serial_settings(
        "XUNO",
        MonitorSettings {
            shown: false,
            ..uno
        },
    );
    let only: Vec<String> = h.state().serial_log().lines().map(String::from).collect();
    assert_eq!(only.len(), 2, "{only:?}");
    assert!(only.iter().all(|r| r.contains(" XU1 › ")), "{only:?}");
    h.state_mut().set_serial_settings("XUNO", uno);
    assert_eq!(h.state().serial_log(), log);
    // Typing goes through each pane's own line, hidden with the log.
    assert_eq!(h.query_all_by_label("Send").count(), 0);
    h.state_mut().set_serial_merged(false);
    h.run();
    assert_eq!(h.get_all_by_label("Send").count(), 2);
    h.state_mut().stop();
    h.state_mut().wait_for_live();
    // What was received stays after the run; typing and the lamps do not.
    assert_eq!(h.state().serial_screen("XU1"), "> 68 69 0D 0A\n68 69 0D 0A");
    assert_eq!(
        h.state().serial_typing("XU1"),
        Err("Press Play to type".into())
    );
    assert_eq!(h.state().serial_lamps("XU1"), (false, false));
    // XU1's Clear empties its pane only. (A frame first: the parts list is back, and the panes
    // have moved.)
    h.run();
    h.get_all_by_label("Clear").nth(1).unwrap().click();
    h.run();
    assert_eq!(h.state().serial_screen("XU1"), "");
    four_readings(&h.state().serial_screen("XUNO"));
}

#[test]
fn a_chip_whose_rx_is_wired_to_another_s_tx_only_listens_and_says_why() {
    // The Uno's TX (D1) to XU1's RXD (PD0): XU1 sends back what the Uno prints.
    let path = two_chips("listen", ".tran 0 1", |at| {
        format!(
            "{}{}",
            label("link", at("XUNO", "d1")),
            label("link", at("XU1", "pd0"))
        )
    });
    let (mut h, clock) = window(&path);
    play(&mut h);
    let netlist = h.state().live_netlist().unwrap().to_string();
    assert!(!netlist.contains("VUSB_XU1"), "{netlist}");
    assert!(netlist.contains("VUSB_XUNO"), "{netlist}");
    let why = "RX (pd0) is wired to XUNO's D1: this monitor only listens";
    assert_eq!(h.state().serial_typing("XU1"), Err(why.into()));
    assert!(h.state_mut().send_serial("XU1", "x").is_err());
    to(&mut h, &clock, 40e-3);
    h.get_by_label(why);
    four_readings(&h.state().serial_screen("XU1"));
    assert_eq!(
        h.state().serial_screen("XU1"),
        h.state().serial_screen("XUNO")
    );
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

#[test]
fn a_part_s_monitor_settings_are_saved_with_it_and_are_no_undo_step() {
    let path = two_chips("settings", ".tran 0 1", |_| String::new());
    let (mut h, _clock) = window(&path);
    h.state_mut().show_drawer(Drawer::Serial);
    h.run();
    // Hide the Uno's pane: XU1's is the only one left, so its keys are the only ones.
    h.get_by_label("XUNO").click();
    h.run();
    assert_eq!(h.get_all_by_label("Hex").count(), 1);
    h.get_by_label("Hex").click();
    h.run();
    h.get_by_label("Echo").click();
    h.run();
    assert!(h.state_mut().set_serial_baud("XU1", 115_200));
    let xu1 = h.state().serial_monitors()[1].settings;
    h.state_mut().set_serial_settings(
        "XU1",
        MonitorSettings {
            ending: Ending::Both,
            ..xu1
        },
    );
    let want = MonitorSettings {
        view: View::Hex,
        echo: true,
        ending: Ending::Both,
        baud: 115_200,
        shown: true,
        rx: None,
    };
    assert_eq!(h.state().serial_monitors()[1].settings, want);
    assert!(!h.state().serial_monitors()[0].settings.shown);
    assert_eq!(h.state().document().undo_label(), None);
    h.state_mut().document_mut().save().unwrap();

    let document = Document::open(&path).unwrap();
    let part = |name: &str| {
        document
            .schematic()
            .parts
            .iter()
            .find(|p| p.name == name)
            .unwrap()
            .settings
            .clone()
    };
    assert_eq!(MonitorSettings::from_map(&part("XU1")), (want, vec![]));
    let uno: Vec<(String, String)> = part("XUNO").into_iter().collect();
    assert_eq!(uno, [("serial.shown".to_string(), "false".to_string())]);

    // The next Play types into XU1 at its baud.
    play(&mut h);
    let netlist = h.state().live_netlist().unwrap().to_string();
    assert!(
        netlist.contains("VUSB_XU1 usb_xu1 0 uart(\"\" baud=115200)\n"),
        "{netlist}"
    );
    assert!(
        netlist.contains("VUSB_XUNO usb_xuno 0 uart(\"\" baud=9600)\n"),
        "{netlist}"
    );
    // A baud changed during the run holds both ways at once: nothing to say about it.
    assert!(h.state_mut().set_serial_baud("XU1", 9600));
    h.run();
    assert_eq!(h.query_all_by_label_contains("next Play").count(), 0);
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

#[test]
fn a_pane_pops_out_into_its_own_window_and_docks_back() {
    let path = two_chips("pop", ".tran 0 1", |_| String::new());
    let (mut h, _clock) = window(&path);
    h.state_mut().show_drawer(Drawer::Serial);
    h.run();
    assert_eq!(h.get_all_by_label("Pop out").count(), 2);
    h.get_all_by_label("Pop out").nth(1).unwrap().click();
    h.run();
    assert!(h.state().serial_popped("XU1"));
    assert!(!h.state().serial_popped("XUNO"));
    h.get_by_label("XU1's monitor is in its own window.");
    // The drawer's note and the window's own key.
    assert_eq!(h.get_all_by_label("Dock").count(), 2);
    // Hidden under Show, a popped pane's window goes too; shown again, it is back.
    h.get_by_label("XU1").click();
    h.run();
    assert_eq!(h.query_all_by_label("Dock").count(), 0);
    h.get_by_label("XU1").click();
    h.run();
    assert_eq!(h.get_all_by_label("Dock").count(), 2);
    h.get_all_by_label("Dock").next().unwrap().click();
    h.run();
    assert!(!h.state().serial_popped("XU1"));
    assert_eq!(h.get_all_by_label("Pop out").count(), 2);
}

#[test]
fn opening_another_file_starts_the_monitor_afresh() {
    let first = two_chips("afresh1", ".tran 0 1", |_| String::new());
    let second = two_chips("afresh2", ".tran 0 1", |_| String::new());
    let (mut h, clock) = window(&first);
    h.state_mut().set_serial_popped("XU1", true);
    play(&mut h);
    to(&mut h, &clock, 30e-3);
    four_readings(&h.state().serial_screen("XUNO"));
    h.state_mut().stop();
    h.state_mut().wait_for_live();
    h.state_mut().set_serial_merged(true);
    // The other file's parts have the same ids and names.
    h.state_mut().open(&second);
    h.state_mut().show_drawer(Drawer::Serial);
    h.run();
    assert!(!h.state().serial_popped("XU1"));
    assert_eq!(h.state().serial_screen("XUNO"), "");
    assert!(h.state().serial_merged(), "a setting of the window");
    h.state_mut().set_serial_merged(false);
    h.run();
    h.get_by_label("Press Play: what XUNO sends shows here");
    assert_eq!(h.query_all_by_label("Dock").count(), 0);
}

#[test]
fn settings_that_cannot_be_read_are_listed_in_messages() {
    let path = two_chips("unread", ".tran 0 1", |_| String::new());
    let text = std::fs::read_to_string(&path).unwrap().replace(
        "component = \"atmega328p\"\nat = [40, 0]\n",
        "component = \"atmega328p\"\nat = [40, 0]\nsettings = { \"serial.baud\" = \"250001\" }\n",
    );
    std::fs::write(&path, text).unwrap();
    let (mut h, _clock) = window(&path);
    let warnings = h.state().monitor_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("XU1: `serial.baud` is `250001`: it is one of 300,"),
        "{}",
        warnings[0]
    );
    // The baud it keeps is the default.
    assert_eq!(h.state().serial_monitors()[1].settings.baud, 9600);
    h.state_mut().show_drawer(Drawer::Messages);
    h.run();
    h.get_by_label(&format!("warning: {}", warnings[0].replace('`', "")));
}

#[test]
fn run_for_shows_what_the_chips_sent_and_a_run_not_in_time_shows_nothing() {
    let path = two_chips("runfor", ".tran 0 1", |_| String::new());
    let (mut h, _clock) = window(&path);
    h.state_mut().run_for(0.03);
    h.state_mut().wait_for_run();
    four_readings(&h.state().serial_screen("XUNO"));
    assert_eq!(h.state().serial_screen("XU1"), "");
    h.state_mut().show_drawer(Drawer::Serial);
    h.run();
    h.get_by_label("Nothing received yet");
    assert_eq!(h.get_all_by_label("Press Play to type").count(), 2);

    let path = two_chips("op", ".op", |_| String::new());
    let (mut h, _clock) = window(&path);
    h.state_mut().run();
    h.state_mut().wait_for_run();
    assert!(h.state().simulation().is_some(), "{:?}", h.state().status());
    h.state_mut().show_drawer(Drawer::Serial);
    h.run();
    assert_eq!(h.get_all_by_label(simf_gui::SERIAL_NOT_IN_TIME).count(), 2);
}

#[test]
fn a_netlist_open_as_text_keeps_its_port_picker() {
    let text = format!(
        "picker\n\
         VCC vcc 0 5\n\
         X1 pc6 pd0 pd1 pd2 pd3 pd4 vcc 0 pb6 pb7 pd5 pd6 pd7 pb0 pb1 pb2 pb3 pb4 pb5 vcc aref 0 \
         pc0 pc1 pc2 pc3 pc4 pc5 atmega328p firmware=\"{}\" lfuse=0xC0\n\
         VRX pd0 0 uart(\"\" baud=9600)\n\
         .tran 0 1\n.end\n",
        firmware("echo")
    );
    let path = file("picker", "main.cir", &text);
    let (mut h, clock) = window(&path);
    assert!(h.state().serial_monitors().is_empty());
    play(&mut h);
    to(&mut h, &clock, 2e-3);
    h.state_mut().set_serial_ending(Ending::Newline);
    h.state_mut().send_serial("VRX", "ab").unwrap();
    to(&mut h, &clock, 8e-3);
    assert_eq!(h.state().serial_output("X1"), "ab\n");
    let ports: Vec<String> = h
        .state()
        .serial_ports()
        .into_iter()
        .map(|p| p.label)
        .collect();
    assert_eq!(ports, ["X1", "VRX"]);
    h.state_mut().show_drawer(Drawer::Serial);
    h.run();
    h.get_by_label("Serial monitor");
    h.get_by_label("Port");
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

#[test]
fn a_bare_chip_s_live_netlist_runs_as_the_command_line_runs_it() {
    let parts = format!(
        "format = 1\n\n[simulation]\ncommand = \".tran 0 1\"\n\n{}",
        chip_parts()
    );
    let path = sheet("batch", &parts, chip_power);
    let (mut h, clock) = window(&path);
    play(&mut h);
    to(&mut h, &clock, 2e-3);
    let typed_at = h.state().live_status().unwrap().time;
    h.state_mut().send_serial("XU1", "ok").unwrap();
    to(&mut h, &clock, 8e-3);
    assert_eq!(h.state().serial_output("XU1"), "ok\n");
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

    // The same netlist with the bytes in the adapter's text, from that time.
    let batch = text.replace(
        "uart(\"\" baud=9600)",
        &format!("uart(\"ok\\n\" baud=9600 delay={typed_at:?})"),
    );
    assert_ne!(batch, text);
    let netlist = simf_netlist::parse_with(&batch, path.parent().unwrap(), &Default::default())
        .unwrap_or_else(|e| panic!("{e}\n{batch}"));
    let simulation = simf_netlist::simulate(&netlist).unwrap();
    let batch: Vec<(f64, String)> = simulation.runs[0].datasets[0]
        .events
        .iter()
        .filter(|e| e.what.contains("USART0") && e.time <= 8e-3)
        .map(|e| (e.time, e.what.clone()))
        .collect();
    // Three bytes received and sent back, and how the chip sends.
    assert_eq!(live.len(), 7, "{live:?}");
    assert_eq!(live, batch);
}

#[test]
fn parts_with_friendly_names_keep_them_in_the_monitor_live_and_after_run_for() {
    let path = two_chips("friendly", ".tran 0 1", |_| String::new());
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("name = \"XUNO\"", "name = \"Uno1\"")
        .replace("name = \"XU1\"", "name = \"U1\"");
    std::fs::write(&path, text).unwrap();
    let (mut h, clock) = window(&path);
    let parts: Vec<String> = h
        .state()
        .serial_monitors()
        .into_iter()
        .map(|m| m.part)
        .collect();
    assert_eq!(parts, ["Uno1", "U1"]);

    play(&mut h);
    // The netlist puts SPICE's letter in front; the monitor keeps the names shown.
    let netlist = h.state().live_netlist().unwrap().to_string();
    assert!(netlist.contains("\nXUno1 "), "{netlist}");
    assert!(netlist.contains("\nXU1 "), "{netlist}");
    to(&mut h, &clock, 30e-3);
    four_readings(&h.state().serial_screen("Uno1"));
    assert_eq!(h.state().serial_typing("U1"), Ok("VUSB_U1".into()));
    h.state_mut().send_serial("U1", "hi").unwrap();
    to(&mut h, &clock, 40e-3);
    assert_eq!(h.state().serial_screen("U1"), "hi");
    assert_eq!(h.state().serial_lamps("U1"), (true, true));
    assert_eq!(h.state().serial_lamps("Uno1"), (false, true));
    h.state_mut().stop();
    h.state_mut().wait_for_live();

    h.state_mut().run_for(0.03);
    h.state_mut().wait_for_run();
    four_readings(&h.state().serial_screen("Uno1"));
    assert_eq!(h.state().serial_screen("U1"), "");
}
