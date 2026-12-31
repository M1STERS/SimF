//! The radio examples in the window: each copied, opened and played as a user
//! would, then worked from outside, with its web page by the operating system's own TCP, with
//! SimF's phone in the Phone tab, or with the circuit's knobs and buttons. What it does is looked
//! at in the circuit: the lamps' current is compared with the one the circuit's values give, the
//! servos' angle with their pulse's, and the displays with letters drawn in this file.
//!
//! The tolerances: 0.5 % for the current of a pin's lamp, as `web_exit_check.rs`; 0.3 degrees for
//! a servo; 1 % for a tone; for a voltage, what its converter's calibration leaves.
//!
//! No board was used. A test skips, saying so, where arduino-cli or its `esp32:esp32` core is
//! not installed, unless SIMF_REQUIRE_ESP32 is set (the battery's, without the Rust target).

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use eframe::egui::{Key, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::examples::EXAMPLES;
use simf_gui::run::{Clock, ManualClock, State};
use simf_gui::{Drawer, SimfApp};
use simf_schematic::Document;

const SUPPLY: f64 = 3.3;
/// A pin driving high at the strength the chip starts with: the ESP32's 20 mA, half of its
/// strongest (16.5 Ω), and GPIO2 to 5 of the ESP32-C3 10 mA, a quarter (microcontrollers.md,
/// "The pins' electrical values").
const ESP32_HIGH: f64 = 2.0 * 16.5;
const C3_HIGH: f64 = 4.0 * 16.5;
/// The LED's model (`led.toml`).
const IS: f64 = 6.66e-19;
const N: f64 = 1.747;
const RS: f64 = 9.06;
const IRATED: f64 = 20e-3;
/// The thermal voltage at 27 °C, the temperature SimF's devices run at.
const VT: f64 = 1.380649e-23 * 300.15 / 1.602176634e-19;

/// The LED's current through `r` from a pin.
fn lit(r: f64) -> f64 {
    lit_from(SUPPLY, r)
}

/// The LED's current through `r` from `supply`: supply = I·(r + RS) + N·Vt·ln(I/IS + 1).
fn lit_from(supply: f64, r: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, supply / r);
    for _ in 0..200 {
        let i = 0.5 * (lo + hi);
        let v = i * (r + RS) + N * VT * (i / IS + 1.0).ln();
        if v < supply { lo = i } else { hi = i }
    }
    0.5 * (lo + hi)
}

struct Bench {
    h: Harness<'static, SimfApp>,
    clock: Arc<ManualClock>,
}

/// The example whose schematic is `file`, copied, opened and running; `None` (after a
/// message) where its program cannot be built.
fn play(file: &str) -> Option<Bench> {
    let k = EXAMPLES.iter().position(|e| e.file() == file).unwrap();
    // Kept between runs with cargo's `target` folder; its other files are written again.
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("radio")
        .join(file);
    for (name, _) in EXAMPLES[k].files {
        let _ = std::fs::remove_file(dir.join(name));
    }
    std::fs::create_dir_all(&dir).unwrap();
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.set_live_clock(clock.clone());
    app.show_start_page();
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h.state_mut().open_example_in(k, &dir).unwrap();
    h.run();
    // Nothing of the phone before a program uses Bluetooth.
    assert!(h.query_by_role_and_label(Role::Button, "Phone").is_none());
    h.state_mut().play();
    let mut b = Bench { h, clock };
    let missing = b.until("the start", |b| match b.h.state().live_status() {
        Some(s) if s.state == State::Running => Some(None),
        None => Some(Some(format!(
            "{:?} {:?}",
            b.h.state().status(),
            b.h.state().problems()
        ))),
        _ => None,
    });
    if let Some(why) = missing {
        assert!(why.contains("not installed"), "{why}");
        assert!(
            std::env::var_os("SIMF_REQUIRE_ESP32").is_none(),
            "{file}: SIMF_REQUIRE_ESP32 is set, but {why}"
        );
        eprintln!("skipped {file}: {why}");
        return None;
    }
    Some(b)
}

impl Bench {
    /// Goes on, 5 ms of the run a frame, until `ok`.
    fn until<T>(&mut self, what: &str, mut ok: impl FnMut(&mut Self) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = ok(self) {
                return found;
            }
            let app = self.h.state();
            assert!(
                start.elapsed() < Duration::from_secs(300),
                "never {what}: {:?} {:?} {:#?}",
                app.live_status(),
                app.problems(),
                app.phone()
            );
            // (The run counts from the clock's time at its start.)
            if let Some(status) = app.live_status()
                && status.state == State::Running
                && status.time >= self.clock.seconds()
            {
                self.clock.advance(5e-3);
            }
            std::thread::sleep(Duration::from_millis(1));
            self.h.step();
        }
    }

    fn wait(&mut self, seconds: f64) {
        let until = self.h.state().live_status().unwrap().time + seconds;
        self.until("the time", |b| {
            (b.h.state().live_status()?.time >= until).then_some(())
        });
        // The window takes the last points in its next frame.
        self.h.step();
    }

    /// Lets a scroll come to its end: it takes a part of a second of frames.
    fn scrolled(&mut self) {
        for _ in 0..40 {
            self.h.step();
        }
    }

    /// Clicks the button `name`, once it is there.
    fn click(&mut self, name: &str) {
        self.until(name, |b| {
            b.h.query_by_role_and_label(Role::Button, name)?
                .scroll_to_me();
            Some(())
        });
        self.scrolled();
        self.h.get_by_role_and_label(Role::Button, name).click();
        self.h.step();
        self.h.step();
    }

    /// Types `text` in the field `name`, in place of what is there, and Enter.
    fn type_in(&mut self, name: &str, text: &str) {
        self.h.get_by_label(name).scroll_to_me();
        self.scrolled();
        self.h.get_by_label(name).focus();
        self.h.step();
        self.h
            .key_press_modifiers(eframe::egui::Modifiers::COMMAND, Key::A);
        self.h.step();
        self.h.get_by_label(name).type_text(text);
        self.h.step();
        self.h.key_press(Key::Enter);
        self.h.step();
        self.h.step();
    }

    /// Waits for a text with `text` in the window.
    fn shows(&mut self, text: &str) {
        self.until(text, |b| {
            b.h.query_all_by_label_contains(text).next().map(|_| ())
        });
    }

    /// The LED's average current over the last 20 ms, after 30 ms more.
    fn led(&mut self) -> f64 {
        self.wait(30e-3);
        self.h.state().live_brightness("XLED").unwrap() * IRATED
    }

    fn is_lit(&mut self, r: f64) {
        let (i, want) = (self.led(), lit(r));
        assert!((i / want - 1.0).abs() < 5e-3, "{i} A, not {want} A");
    }

    fn is_dark(&mut self) {
        let i = self.led();
        assert!(i < 1e-6, "{i} A");
    }

    fn turn(&mut self, position: f64) {
        let app = self.h.state_mut();
        app.set_live_value("XPOT", "position", position).unwrap();
        self.wait(10e-3);
    }

    /// What the page's `request` gets.
    fn ask(&mut self, address: &str, request: &str) -> String {
        self.fetch(address, request).1
    }

    /// The head and the body of the answer to `request`.
    fn fetch(&mut self, address: &str, request: &str) -> (String, String) {
        let port = address.rsplit(':').next().unwrap().trim_end_matches('/');
        let port: u16 = port.parse().unwrap();
        let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        browser.set_nonblocking(true).unwrap();
        // (As a browser: a server that keeps the connection open is told not to.)
        let sent = format!(
            "{request} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
             Content-Length: 0\r\n\r\n"
        );
        browser.write_all(sent.as_bytes()).unwrap();
        let (mut got, mut buffer) = (Vec::new(), [0; 4096]);
        self.until("an answer", |_| match browser.read(&mut buffer) {
            Ok(0) => Some(()),
            Ok(n) => {
                got.extend(&buffer[..n]);
                None
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => None,
            Err(e) => panic!("{e}"),
        });
        let text = String::from_utf8(got).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        (head.to_string() + "\r\n", body.to_string())
    }

    /// What the program printed, whole lines.
    fn printed(&self, part: &str) -> String {
        self.h.state().serial_output(part)
    }
}

/// Starts the page of a sketch from the Network tab, and gives its address in the browser.
fn open_page(b: &mut Bench, part: &str, network: &str) -> String {
    let says =
        format!("Access point \"{network}\": SimF has joined it · The chip is at 192.168.4.1");
    b.until("the address", |b| {
        (b.h.state().network_says(part)? == says).then_some(())
    });
    b.click("Network");
    assert_eq!(b.h.state().drawer(), Drawer::Network);
    b.click("Open in browser");
    b.until("the port", |b| b.h.state().page_address(part))
}

/// The page, and the stylesheet and the script it asks for, each with the kind a browser needs
/// to use it.
fn a_whole_site(b: &mut Bench, address: &str) {
    let (head, page) = b.fetch(address, "GET /");
    assert!(head.contains("\r\nContent-Type: text/html; charset=utf-8\r\n"));
    assert!(page.starts_with("<!DOCTYPE html>") && page.trim_end().ends_with("</html>"));
    assert!(page.contains("<link rel=\"stylesheet\" href=\"style.css\">"));
    assert!(page.contains("<script src=\"script.js\" defer></script>"));
    let (head, style) = b.fetch(address, "GET /style.css");
    assert!(head.contains("\r\nContent-Type: text/css\r\n"), "{head}");
    assert!(style.contains("prefers-color-scheme"));
    let (head, script) = b.fetch(address, "GET /script.js");
    assert!(
        head.contains("\r\nContent-Type: text/javascript\r\n"),
        "{head}"
    );
    // Whole: its last words.
    assert!(script.trim_end().ends_with("follow();"));
}

/// The number of `name` in the JSON `text`.
fn number(text: &str, name: &str) -> f64 {
    let rest = text.split(&format!("\"{name}\":")).nth(1);
    let rest = rest.unwrap_or_else(|| panic!("no {name} in {text}"));
    let end = rest.find([',', '}']).unwrap();
    rest[..end]
        .parse()
        .unwrap_or_else(|_| panic!("{name} in {text}"))
}

/// The letters the examples' displays draw, as they look.
const LETTERS: &str = "\
0 ### #.# #.# #.# ###
1 .#. ##. .#. .#. ###
2 ### ..# ### #.. ###
3 ### ..# .## ..# ###
4 #.# #.# ### ..# ..#
5 ### #.. ### ..# ###
6 ### #.. ### #.# ###
7 ### ..# ..# .#. .#.
8 ### #.# ### #.# ###
9 ### #.# ### ..# ###
A .#. #.# ### #.# #.#
C .## #.. #.. #.. .##
E ### #.. ##. #.. ###
I ### .#. .#. .#. ###
L #.. #.. #.. #.. ###
M #.# ### ### #.# #.#
N ##. #.# #.# #.# #.#
O .#. #.# #.# #.# .#.
P ##. #.# ##. #.. #..
S .## #.. .#. ..# ##.
T ### .#. .#. .#. .#.";

impl Bench {
    /// Whether the display `part` shows `text` from `x`, `y`, each dot of a letter `size` wide.
    fn reads(&self, part: &str, (x, y): (usize, usize), size: usize, text: &str) -> bool {
        let mut row = [const { String::new() }; 5];
        for c in text.chars() {
            let rows: Vec<&str> = match c {
                ' ' => vec!["..."; 5],
                // (Narrow: a dot and the space after it.)
                '.' => vec![".", ".", ".", ".", "#"],
                c => {
                    let line = LETTERS.lines().find(|l| l.starts_with(c)).unwrap();
                    line[2..].split(' ').collect()
                }
            };
            for (all, one) in row.iter_mut().zip(rows) {
                *all += one;
                all.push('.');
            }
        }
        let screen = self.h.state().live_display(part).unwrap();
        let dots = screen.dots().unwrap();
        (0..5 * size).all(|j| {
            (x..x + row[0].len() * size).all(|i| {
                let want = row[j / size].as_bytes().get((i - x) / size) == Some(&b'#');
                dots.is_lit(i, y + j) == want
            })
        })
    }

    /// What the display `part` shows, a line for each row of dots.
    fn picture(&self, part: &str) -> String {
        let screen = self.h.state().live_display(part).unwrap();
        let dots = screen.dots().unwrap();
        let row = |y| (0..128).map(move |x| if dots.is_lit(x, y) { '#' } else { '.' });
        (0..64).map(|y| row(y).collect::<String>() + "\n").collect()
    }

    fn set(&mut self, part: &str, name: &str, value: f64) {
        let app = self.h.state_mut();
        app.set_live_value(part, name, value).unwrap();
    }

    /// Waits for the program of `part` to print `text`.
    fn prints(&mut self, part: &str, text: &str) {
        self.until(text, |b| b.printed(part).contains(text).then_some(()));
    }

    /// The angle (degrees) of a servo or the speed (rpm) of a motor, as the window writes it.
    fn shaft(&self, part: &str) -> f64 {
        let text = self.h.state().live_shaft(part).unwrap().text;
        let number = text.trim_end_matches(" rpm").trim_end_matches('\u{b0}');
        number.parse().unwrap_or_else(|_| panic!("{text}"))
    }

    fn sound(&self, part: &str) -> f64 {
        self.h.state().live_sound(part).unwrap()
    }

    /// The text of the phone's value `name`, as it has it now.
    fn value(&self, name: &str) -> Option<Vec<u8>> {
        let view = self.h.state().phone()?.connected?;
        let mut all = view.services.iter().flat_map(|s| &s.characteristics);
        let c = all.find(|c| c.description.as_deref() == Some(name))?;
        c.value.clone()
    }
}

#[test]
fn the_smart_room_obeys_its_page_and_looks_after_itself() {
    let Some(mut b) = play("smart_room.simf") else {
        return;
    };
    let address = open_page(&mut b, "XESP", "SimF room");
    a_whole_site(&mut b, &address);
    // Wi-Fi is not Bluetooth: no phone.
    assert!(b.h.state().phone().is_none());

    // What the sensors measure.
    b.set("XAIR", "temperature", 23.4);
    b.set("XAIR", "humidity", 61.0);
    b.set("XLDR", "lux", 150.0);
    b.wait(4.1);
    let state = b.ask(&address, "GET /state");
    assert_eq!(number(&state, "temperature"), 23.4);
    assert_eq!(number(&state, "humidity"), 61.0);
    // 40 mV of the converter near 2.6 V of 3.3 V are 7 % of the resistance, 12 % of the light.
    let lux = number(&state, "lux");
    assert!((lux / 150.0 - 1.0).abs() < 0.12, "{lux} lux");
    let history = b.ask(&address, "GET /history");
    assert!(history.starts_with("{\"every\":2,\"values\":[["));
    assert!(history.contains(&format!("[23.4,{lux:.1}]")), "{history}");

    let ring = |b: &Bench| {
        let screen = b.h.state().live_display("XRING").unwrap();
        screen.lights().unwrap().to_vec()
    };
    b.ask(&address, "POST /set?lamp=1&color=00ff00&level=100");
    b.wait(0.05);
    assert_eq!(ring(&b), [[0, 255, 0]; 16]);
    b.ask(&address, "POST /set?color=0000ff");
    b.wait(0.05);
    assert_eq!(ring(&b), [[0, 0, 255]; 16]);
    // The switch on the wall.
    b.set("SW1", "pressed", 1.0);
    b.prints("XESP", "Switch: lights off");
    b.wait(0.05);
    assert_eq!(ring(&b), [[0; 3]; 16]);
    b.set("SW1", "pressed", 0.0);

    // 0.5 to 2.4 ms are the servo's 0 to 180 degrees; a step of the 14 bits is 0.12 degrees.
    for (open, degrees) in [(0, 0.0), (50, 90.0), (100, 180.0)] {
        let state = b.ask(&address, &format!("POST /set?blind={open}"));
        assert_eq!(number(&state, "blind"), f64::from(open));
        b.wait(0.6);
        let arm = b.shaft("XBLIND");
        assert!((arm - degrees).abs() < 0.3, "{arm} at {open} %");
    }

    // By itself: dark and hot, then bright and cool.
    b.ask(&address, "POST /set?automatic=1");
    b.set("XLDR", "lux", 5.0);
    b.set("XAIR", "temperature", 31.0);
    b.prints("XESP", "It is dark: lights on");
    b.prints("XESP", "It is hot: blind closed");
    b.wait(0.6);
    assert_eq!(ring(&b), [[0, 0, 255]; 16]);
    assert!(b.shaft("XBLIND") < 0.3);
    b.set("XLDR", "lux", 200.0);
    b.set("XAIR", "temperature", 20.0);
    b.prints("XESP", "It is bright: lights off");
    b.prints("XESP", "It is cool: blind open");
    b.wait(0.05);
    assert_eq!(ring(&b), [[0; 3]; 16]);
}

#[test]
fn the_thermostat_heats_and_remembers() {
    let Some(mut b) = play("thermostat.simf") else {
        return;
    };
    let address = open_page(&mut b, "XDevKit1", "SimF thermostat");
    a_whole_site(&mut b, &address);
    let heater = |b: &mut Bench| {
        b.wait(0.1);
        b.h.state().live_brightness("XHEATER").unwrap() * IRATED
    };
    // The LM35 gives 10 mV for each degree.
    b.set("XROOM", "temp", 19.6);
    b.wait(1.5);
    let state = b.ask(&address, "GET /state");
    let room = number(&state, "temperature");
    assert!((room - 19.6).abs() < 0.15, "{state}");
    assert_eq!(number(&state, "target"), 21.0);
    assert!(state.contains("\"heating\":true"), "{state}");
    // The heater's lamp is on the 5 V of the USB, through the relay's contact.
    let (i, want) = (heater(&mut b), lit_from(5.0, 330.0));
    assert!((i / want - 1.0).abs() < 0.02, "{i} A, not {want} A");
    assert!(b.reads("XSCREEN", (4, 4), 6, &format!("{room:.1}")));
    assert!(b.reads("XSCREEN", (4, 48), 3, "SET 21.0"));
    assert!(b.reads("XSCREEN", (100, 48), 2, "ON"));

    // Warm enough: 0.3 degrees above the target.
    b.set("XROOM", "temp", 21.2);
    b.wait(0.6);
    assert!(heater(&mut b) > 1e-3);
    b.set("XROOM", "temp", 21.5);
    b.prints("XDevKit1", "heater off");
    assert!(heater(&mut b) < 1e-6);
    assert!(!b.reads("XSCREEN", (100, 48), 2, "ON"));

    // The page, then the buttons.
    let state = b.ask(&address, "POST /target?degrees=26.2");
    assert_eq!(number(&state, "target"), 26.0);
    assert!(state.contains("\"heating\":true"), "{state}");
    let press = |b: &mut Bench, button: &str| {
        for pressed in [1.0, 0.0] {
            b.set(button, "pressed", pressed);
            b.wait(0.05);
        }
    };
    press(&mut b, "SWWARM");
    press(&mut b, "SWWARM");
    press(&mut b, "SWCOLD");
    let state = b.ask(&address, "GET /state");
    assert_eq!(number(&state, "target"), 26.5);

    // No number is no target.
    let state = b.ask(&address, "POST /target?degrees=nan");
    assert_eq!(number(&state, "target"), 26.5);
    // The converter is at its finest range, 0 dB, which ends at 0.81 V.
    b.set("XROOM", "temp", 100.0);
    b.wait(0.6);
    let state = b.ask(&address, "GET /state");
    assert!(
        (number(&state, "temperature") - 81.2).abs() < 0.3,
        "{state}"
    );

    // It is in the flash: the RST button does not lose it.
    b.prints("XDevKit1", "Target kept");
    b.set("XDevKit1", "rst", 1.0);
    b.wait(0.01);
    b.set("XDevKit1", "rst", 0.0);
    b.prints("XDevKit1", "Target 26.5, from the flash");
}

#[test]
fn the_car_obeys_the_phone_and_stops_before_a_wall() {
    let Some(mut b) = play("robot_car.simf") else {
        return;
    };
    b.click("Phone");
    assert_eq!(b.h.state().drawer(), Drawer::Phone);
    b.click("Look for devices");
    b.click("Connect to SimF car");
    b.shows("Drive");
    let speeds = |b: &mut Bench| {
        b.wait(0.4);
        (b.shaft("XLEFT"), b.shaft("XRIGHT"))
    };
    assert_eq!(speeds(&mut b), (0.0, 0.0));
    b.type_in("Value for Drive", "forward");
    b.prints("XESP", "forward: motors 80 and 80");
    let (left, right) = speeds(&mut b);
    assert!(left > 50.0 && (left - right).abs() <= 2.0, "{left} {right}");
    b.type_in("Value for Drive", "left 50");
    b.prints("XESP", "left: motors -50 and 50");
    // (One slows down on its own, and the other turns round.)
    b.wait(1.5);
    let (left, right) = speeds(&mut b);
    assert!(
        right > 20.0 && (left + right).abs() <= 2.0,
        "{left} {right}"
    );
    b.type_in("Value for Drive", "dance");
    b.wait(0.3);
    b.click("Read Drive");
    b.shows("write forward, back, left, right or stop");

    b.type_in("Value for Lights", "on");
    b.prints("XESP", "lights on");
    b.is_lit(ESP32_HIGH + 220.0);
    b.type_in("Value for Horn", "x");
    b.prints("XESP", "horn");
    b.wait(0.1);
    let tone = b.sound("XHORN");
    assert!((tone - 1200.0).abs() < 12.0, "{tone} Hz");
    b.wait(0.5);
    assert_eq!(b.sound("XHORN"), 0.0);

    // What it sees, told to the phone without asking.
    b.h.get_by_label("Listen to Distance").scroll_to_me();
    b.scrolled();
    b.h.get_by_label("Listen to Distance").click();
    b.h.step();
    b.wait(0.3);
    b.set("XSONAR", "distance", 75.0);
    b.until("the distance", |b| {
        let text = String::from_utf8(b.value("Distance")?).unwrap();
        ["74 cm", "75 cm", "76 cm"].contains(&&*text).then_some(())
    });
    b.type_in("Value for Drive", "forward 100");
    b.prints("XESP", "forward: motors 100 and 100");
    assert!(speeds(&mut b).0 > 50.0);
    b.set("XSONAR", "distance", 12.0);
    b.prints("XESP", "a wall at 12 cm: stopped");
    let (left, right) = speeds(&mut b);
    assert!(left.abs() < 1.0 && right.abs() < 1.0, "{left} {right}");
    // It may go back, and stops when the phone leaves.
    b.type_in("Value for Drive", "back");
    b.prints("XESP", "back: motors -80 and -80");
    assert!(speeds(&mut b).0 < -50.0);
    b.click("Disconnect");
    b.prints("XESP", "the phone has left: stopped");
    assert!(speeds(&mut b).0.abs() < 1.0);
    // It can be found and used again.
    b.click("Look for devices");
    b.click("Connect to SimF car");
    b.shows("Drive");
}

#[test]
fn the_phone_reads_the_battery() {
    let Some(mut b) = play("battery_monitor.simf") else {
        return;
    };
    // The cell at the knob's `p`: 5 V over 5.6 kΩ, the knob's 10 kΩ and 27 kΩ, less what the
    // 200 kΩ of the divider take.
    let cell = |p: f64| {
        let (above, below) = (5.6 + 10.0 * (1.0 - p), 27.0 + 10.0 * p);
        5.0 * below / 42.6 / (1.0 + above * below / 42.6 / 200.0)
    };
    b.click("Phone");
    b.click("Look for devices");
    b.is_dark();
    b.click("Connect to SimF battery");
    b.shows("Battery Level");
    // The LED tells that somebody is connected.
    b.is_lit(C3_HIGH + 330.0);
    // Between the two nearest points of the program's curve: 3.612 V are 162/230 of the way from
    // 5 % at 3.45 V to 10 % at 3.68 V, and so on for 4.24, 3.984 and 3.372 V.
    for (p, level) in [(1.0, 100.0), (0.8, 80.0), (0.5, 8.0), (0.3, 4.0)] {
        b.turn(p);
        b.wait(0.6);
        b.click("Read Voltage");
        b.until("the voltage", |b| b.value("Voltage").map(|_| ()));
        b.wait(0.4);
        let text = String::from_utf8(b.value("Voltage").unwrap()).unwrap();
        let volts: f64 = text.strip_suffix(" V").unwrap().parse().unwrap();
        assert!((volts - cell(p)).abs() < 0.015, "{text} of {}", cell(p));
        b.click("Read Battery Level");
        b.wait(0.2);
        let view = b.h.state().phone().unwrap().connected.unwrap();
        let mut all = view.services.iter().flat_map(|s| &s.characteristics);
        let one = all.find(|c| c.value.as_ref().is_some_and(|v| v.len() == 1));
        // One byte (Bluetooth's Battery Service, 1.0): the number and the byte.
        let got = one.unwrap().value.clone().unwrap()[0];
        assert!((f64::from(got) - level).abs() <= 2.0, "{got} % at {text}");
        b.shows(&format!("{got}  ·  {got:02X}"));
    }
    // Almost empty: the other LED blinks, 0.2 s lit and 0.2 s dark.
    let mut seen = [false; 2];
    for _ in 0..20 {
        b.wait(0.05);
        let i = b.h.state().live_brightness("XLOW").unwrap() * IRATED;
        seen[usize::from(i > 1e-3)] = true;
    }
    assert_eq!(seen, [true; 2]);
}

#[test]
fn commands_typed_in_the_phones_terminal_work_the_console() {
    let Some(mut b) = play("console.simf") else {
        return;
    };
    b.click("Phone");
    b.click("Look for devices");
    b.click("Connect to SimF console");
    b.until("the line", |b| {
        b.h.state().phone()?.connected?.line.then_some(())
    });
    b.h.step();
    let light = |b: &mut Bench| {
        b.wait(0.05);
        b.h.state().live_light("XRGB", "light").unwrap()
    };
    assert!(light(&mut b).0 < 1e-6);
    b.type_in("Line to send", "help");
    b.shows("rings after some seconds: timer 10");
    b.type_in("Line to send", "blink 3");
    b.shows("give the LED a colour first: led red");
    for (name, color) in [
        ("red", [255, 0, 0]),
        ("green", [0, 255, 0]),
        ("blue", [0, 0, 255]),
    ] {
        b.type_in("Line to send", &format!("led {name}"));
        b.shows(&format!("the LED is {name}"));
        let (bright, got) = light(&mut b);
        assert!(bright > 0.1 && got == color, "{name}: {bright} {got:?}");
    }
    let before = light(&mut b).0;
    b.type_in("Line to send", "blink 2");
    b.shows("2 blinks");
    // Dark, lit, dark, lit: each a quarter of a second.
    let mut turns = vec![true];
    for _ in 0..60 {
        let lit = light(&mut b).0 > 0.1;
        if turns.last() != Some(&lit) {
            turns.push(lit);
        }
    }
    assert_eq!(turns, [true, false, true, false, true]);
    b.type_in("Line to send", "beep 440");
    b.shows("440 Hz");
    b.wait(0.1);
    let tone = b.sound("XBUZZER");
    assert!((tone - 440.0).abs() < 5.0, "{tone} Hz");
    b.wait(0.4);
    assert_eq!(b.sound("XBUZZER"), 0.0);
    // The buzzer's tone leaves the light as it was: each has its own timer.
    let (after, color) = light(&mut b);
    assert!((after / before - 1.0).abs() < 0.02, "{after} {before}");
    assert_eq!(color, [0, 0, 255]);
    b.turn(0.5);
    b.type_in("Line to send", "knob");
    b.shows("the knob is at");
    b.type_in("Line to send", "timer 1");
    b.shows("1 seconds from now");
    b.shows("the time is up");
    b.type_in("Line to send", "hello");
    b.shows("hello is no command: write help");
    let said = b.printed("XESP");
    assert!(
        said.contains("> beep 440\n> knob\n> timer 1\nthe time is up\n> hello\n"),
        "{said}"
    );
}

#[test]
fn the_remote_turns_the_camera_of_the_other_board() {
    let Some(mut b) = play("camera.simf") else {
        return;
    };
    b.prints("XREMOTE", "the camera answers");
    b.wait(0.6);
    // The remote's own lamp tells that they hear each other.
    let link = b.h.state().live_brightness("XLINK").unwrap() * IRATED;
    let want = lit(ESP32_HIGH + 220.0);
    assert!((link / want - 1.0).abs() < 5e-3, "{link} A, not {want} A");
    assert!(b.reads("XSCREEN", (0, 0), 3, "PAN 90"));
    assert!(b.reads("XSCREEN", (0, 22), 3, "TILT 90"));
    b.is_dark();

    // All the way to a side is 90 degrees a second; let go, it stays.
    b.set("XSTICK", "x", 1.0);
    b.wait(0.5);
    b.set("XSTICK", "x", 0.0);
    b.wait(0.4);
    let (pan, tilt) = (b.shaft("XPAN"), b.shaft("XTILT"));
    // An order takes up to 50 ms each time, 4.5 degrees.
    assert!((pan - 135.0).abs() < 6.0 && (tilt - 90.0).abs() < 0.3);
    b.set("XSTICK", "y", -1.0);
    b.wait(2.0);
    b.set("XSTICK", "y", 0.0);
    b.set("XSONAR", "distance", 137.0);
    b.wait(0.6);
    assert!((b.shaft("XPAN") - pan).abs() < 0.2 && b.shaft("XTILT") < 0.3);
    // What the camera told back is on the remote's display.
    let whole = format!("PAN {}", pan.round());
    assert!(b.reads("XSCREEN", (0, 0), 3, &whole), "{whole}");
    assert!(b.reads("XSCREEN", (0, 22), 3, "TILT 0"));
    let sees = ["SEES 136 CM", "SEES 137 CM", "SEES 138 CM"];
    assert!(
        sees.iter().any(|t| b.reads("XSCREEN", (0, 46), 2, t)),
        "{}",
        b.picture("XSCREEN")
    );

    for _ in 0..2 {
        for (pressed, lamp) in [(1.0, true), (0.0, true), (1.0, false), (0.0, false)] {
            b.set("XSTICK", "pressed", pressed);
            b.wait(0.15);
            if lamp {
                b.is_lit(ESP32_HIGH + 220.0)
            } else {
                b.is_dark()
            }
        }
    }
}
