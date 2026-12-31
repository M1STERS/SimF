//! Phase 16's exit check: the start page's web page example, copied, opened and played as
//! a user would, and its page used from the outside by the operating system's own TCP
//! ([`std::net::TcpStream`]), as a browser does. The tolerances were fixed in the phase's
//! plan, before the first run:
//!
//! | What | Against | Tolerance |
//! | --- | --- | --- |
//! | The page's button lights the LED | the current by the values the circuit is made of | 0.5 % |
//! | Three knob positions, as the page shows them | the inverse of Espressif's calibration | exact |
//! | 100 presses, one after another | the count on the page and the LED at the end | none lost |
//!
//! The Network tab's buttons are clicked by their names. The page's own script does not run
//! here: the requests are those it makes (`index.html`). No board was used. The test skips,
//! saying so, when the Rust target is not installed.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use eframe::egui::{OutputCommand, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::examples::EXAMPLES;
use simf_gui::run::{Clock, ManualClock, PageSettings, State};
use simf_gui::{Drawer, SimfApp};
use simf_schematic::{Document, Point};

const EXAMPLE: &str = "ESP32-C3 DevKit: a web page over Wi-Fi";
const PART: &str = "XDevKit1";

// The values the circuit is made of.

const SUPPLY: f64 = 3.3;
/// GPIO4 driving high. esp-hal writes FUN_DRV 2 (its default, which it names 20 mA); on
/// GPIO2 to 5 that code is 10 mA (TRM v1.4, the note of Table 5.12-1), which SimF takes as
/// four times the strongest drive's 16.5 Ω (microcontrollers.md, "The pins' electrical
/// values").
const PIN_HIGH: f64 = 4.0 * 16.5;
const R1: f64 = 330.0;
/// The LED's model (`led.toml`).
const IS: f64 = 6.66e-19;
const N: f64 = 1.747;
const RS: f64 = 9.06;
const IRATED: f64 = 20e-3;
/// The thermal voltage at 27 °C, the temperature SimF's devices run at.
const VT: f64 = 1.380649e-23 * 300.15 / 1.602176634e-19;

/// The LED's current: 3.3 V = I·(66 Ω + 330 Ω + RS) + N·Vt·ln(I/IS + 1).
fn i_on() -> f64 {
    let (mut lo, mut hi) = (0.0, SUPPLY / (PIN_HIGH + R1));
    for _ in 0..200 {
        let i = 0.5 * (lo + hi);
        let v = i * (PIN_HIGH + R1 + RS) + N * VT * (i / IS + 1.0).ln();
        if v < SUPPLY { lo = i } else { hi = i }
    }
    0.5 * (lo + hi)
}

/// The code of the wiper at `p`, with its fraction: where Espressif's calibration at 11 dB gives
/// the wiper's voltage (ESP-IDF v5.5.5, `components/esp_adc/esp32c3/curve_fitting_coefficients.c`:
/// the line v = 1370 mV · code / 2000 less a polynomial of v).
fn code(p: f64) -> f64 {
    let millivolts = |code: f64| {
        let v = code * 1370.0 / 2000.0;
        v + 1.4912262772850453 + 0.0228549975564099 * v - 3.56391935717e-5 * v.powi(2)
            + 1.79964582e-8 * v.powi(3)
            - 4.2046e-12 * v.powi(4)
    };
    let (mut lo, mut hi) = (0.0, 4095.0);
    for _ in 0..100 {
        let middle = 0.5 * (lo + hi);
        if millivolts(middle) < 1e3 * SUPPLY * p {
            lo = middle
        } else {
            hi = middle
        }
    }
    0.5 * (lo + hi)
}

type Window<'a> = Harness<'a, SimfApp>;

struct Bench<'a> {
    h: Window<'a>,
    clock: Arc<ManualClock>,
    /// What the frames so far opened in the browser and copied.
    opened: Vec<String>,
    copied: Vec<String>,
}

impl Bench<'_> {
    /// A frame.
    fn step(&mut self) {
        self.h.step();
        for command in &self.h.output().platform_output.commands {
            match command {
                OutputCommand::OpenUrl(url) => self.opened.push(url.url.clone()),
                OutputCommand::CopyText(text) => self.copied.push(text.clone()),
                _ => {}
            }
        }
    }

    /// Goes on, 5 ms of the run a frame, until `ok`.
    fn until<T>(&mut self, what: &str, mut ok: impl FnMut(&mut Self) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = ok(self) {
                return found;
            }
            let app = self.h.state();
            assert!(
                start.elapsed() < Duration::from_secs(600),
                "never {what}: {:?} {:?} {:?}",
                app.live_status(),
                app.status(),
                app.network_says(PART)
            );
            // (The run counts from the clock's time at its start.)
            if let Some(status) = app.live_status()
                && status.state == State::Running
                && status.time >= self.clock.seconds()
            {
                self.clock.advance(5e-3);
            }
            std::thread::sleep(Duration::from_millis(1));
            self.step();
        }
    }

    fn click(&mut self, name: &str) {
        self.h.get_by_role_and_label(Role::Button, name).click();
        self.step();
        self.step();
    }

    /// What the page's `request` gets.
    fn ask(&mut self, address: &str, request: &str) -> String {
        let port = address.rsplit(':').next().unwrap().trim_end_matches('/');
        let port: u16 = port.parse().unwrap();
        let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        browser.set_nonblocking(true).unwrap();
        let sent = format!("{request} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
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
        body.to_string()
    }

    /// The LED's average current over the last 20 ms, after 30 ms more.
    fn led(&mut self) -> f64 {
        let until = self.h.state().live_status().unwrap().time + 30e-3;
        self.until("30 ms", |b| {
            (b.h.state().live_status()?.time >= until).then_some(())
        });
        // The run is there; the window takes its points in its next frame. (In a quiet
        // circuit the last one it has may be 20 ms older, just after the change.)
        self.step();
        self.h.state().live_brightness("XLED").unwrap() * IRATED
    }
}

/// The folder of the copy, kept between runs with its cargo `target` folder; its other
/// files are removed, so that the copy is the shipped example as it is now.
fn folder() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("web_exit_check");
    for (name, _) in EXAMPLES.iter().find(|e| e.name == EXAMPLE).unwrap().files {
        let _ = std::fs::remove_file(dir.join(name));
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_examples_page_works_the_circuit() {
    let clock = Arc::new(ManualClock::new());
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.set_live_clock(clock.clone());
    app.show_start_page();
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    let k = EXAMPLES.iter().position(|e| e.name == EXAMPLE).unwrap();
    h.state_mut().open_example_in(k, &folder()).unwrap();
    h.run();
    let mut b = Bench {
        h,
        clock,
        opened: Vec::new(),
        copied: Vec::new(),
    };

    // Before Play the tab says what to do, and its buttons do nothing.
    b.click("Network");
    assert_eq!(b.h.state().drawer(), Drawer::Network);
    let says = |b: &Bench<'_>| b.h.state().network_says(PART).unwrap();
    assert_eq!(says(&b), "Press Play: the chip's Wi-Fi shows here");
    b.h.get_by_label("Press Play: the chip's Wi-Fi shows here");
    b.click("Open in browser");
    assert!(b.h.state_mut().open_page(PART).is_err());

    b.h.state_mut().play();
    let status = b.h.state().status().unwrap_or_default().to_string();
    if status.contains("is not installed") {
        eprintln!("skipped: {status}");
        return;
    }
    let started = b.until("the start", |b| match b.h.state().live_status() {
        Some(s) if s.state == State::Running => Some(true),
        None => Some(false),
        _ => None,
    });
    if !started {
        let app = b.h.state();
        let problems = format!("{:?}", app.problems());
        assert!(problems.contains("not installed"), "{problems}");
        eprintln!("skipped: {problems}");
        return;
    }
    let joined = "Access point \"SimF-C3\": SimF has joined it · The chip is at 192.168.4.1";
    b.until("the address", |b| (says(b) == joined).then_some(()));

    // Nothing is open until the click; then the browser gets the address, once.
    assert_eq!(b.h.state().page_address(PART), None);
    b.click("Network");
    b.click("Open in browser");
    let address = b.until("the port", |b| b.h.state().page_address(PART));
    b.step();
    b.step();
    assert_eq!(b.opened.join(" "), address);
    b.click("Copy address");
    b.step();
    assert_eq!(b.copied.join(" "), address);
    assert_eq!(b.opened.len(), 1);
    let page = b.ask(&address, "GET /");
    assert_eq!(
        page,
        include_str!("../../../examples/schematics/c3_web/src/index.html")
    );

    // In the window: the web view's place in a panel over the sheet, left free while a menu
    // is over it. (The view itself is not here: it was looked at by hand.)
    assert!(b.h.query_by_label("Show here").is_none(), "not offered");
    b.h.state_mut().offer_web_page();
    b.step();
    b.click("Show here");
    b.step();
    b.step();
    assert!(b.h.state().page_shown());
    let page = b.h.state().web_page().unwrap();
    assert_eq!(page.address, address);
    let place = page.place.expect("a place");
    // The circuit is worked beside it: the knob, the chip and the LED are clear of it.
    assert!(place.width() >= 200.0 && place.height() >= 140.0, "{place}");
    for (part, x, y) in [("XPOT", -6, 2), ("XDevKit1", 6, 6), ("XLED", 22, 7)] {
        let at = b.h.state().screen_point(Point::new(x, y)).unwrap();
        assert!(
            !place.expand(12.0).contains(at),
            "{part} at {at} is under {place}"
        );
    }
    // Moved by its header, and resized by its corner.
    let drag = |b: &mut Bench<'_>, from: Pos2, by: Vec2| {
        b.h.drag_at(from);
        b.step();
        b.h.hover_at(from + by);
        b.step();
        b.h.drop_at(from + by);
        b.step();
        b.step();
        b.h.state().web_page().unwrap().place.expect("a place")
    };
    let by = Vec2::new(80.0, -40.0);
    let moved = drag(&mut b, place.left_top() + Vec2::new(60.0, -18.0), by);
    assert!(
        (moved.min - place.min - by).length() < 2.0,
        "{place} {moved}"
    );
    assert!((moved.size() - place.size()).length() < 2.0);
    let by = Vec2::new(60.0, 30.0);
    let corner = moved.right_bottom() + Vec2::splat(8.0);
    let wider = drag(&mut b, corner, by);
    assert!((wider.min - moved.min).length() < 2.0, "{moved} {wider}");
    assert!(
        (wider.size() - moved.size() - by).length() < 3.0,
        "{moved} {wider}"
    );
    // A menu elsewhere leaves it; under one, it hides.
    b.click("Simulate");
    assert_eq!(b.h.state().web_page().unwrap().place, Some(wider));
    b.click("Simulate");
    // Nor does it leave the sheet below, for the drawer.
    let by = Vec2::new(0.0, 900.0);
    let low = drag(&mut b, wider.left_top() + Vec2::new(60.0, -18.0), by);
    let sheet = b.h.state().canvas_rect().unwrap();
    assert!(low.max.y < sheet.max.y, "{low} in {sheet}");
    assert!((low.size() - wider.size()).length() < 2.0);
    let wider = low;
    let by = Vec2::new(-150.0, -900.0);
    let place = drag(&mut b, wider.left_top() + Vec2::new(60.0, -18.0), by);
    assert!(place.min.y > 100.0, "not over the toolbar: {place}");
    b.click("Simulate");
    assert_eq!(b.h.state().web_page().unwrap().place, None);
    b.click("Simulate");
    b.step();
    b.step();
    assert_eq!(b.h.state().web_page().unwrap().place, Some(place));
    // An address outside is asked about, then given to the browser or not.
    for (answer, opened) in [("Open", 2), ("Do not open", 2)] {
        b.h.state_mut()
            .page_asks("https://elsewhere.example/".into());
        b.step();
        b.step();
        b.h.get_by_label("https://elsewhere.example/");
        assert_eq!(b.h.state().web_page().unwrap().place, None);
        // The page asked it: an Enter typed meanwhile does not answer it.
        b.h.key_press(eframe::egui::Key::Enter);
        b.step();
        b.step();
        b.h.get_by_label("https://elsewhere.example/");
        b.click(answer);
        assert_eq!(b.opened.len(), opened, "{answer}");
        assert!(b.h.query_by_label("https://elsewhere.example/").is_none());
    }
    assert_eq!(b.opened[1], "https://elsewhere.example/");
    // After a no the page cannot hold the window by asking again.
    b.h.state_mut()
        .page_asks("https://elsewhere.example/".into());
    b.step();
    b.step();
    assert!(b.h.query_by_label("https://elsewhere.example/").is_none());
    // Nor does a view that failed stay so: Show here tries again.
    b.h.state_mut().web_page_failed("no reason".into());
    b.step();
    b.step();
    assert_eq!(b.h.state().web_page().unwrap().place, None);
    b.click("Show here");
    b.step();
    assert_eq!(b.h.state().web_page().unwrap().place, Some(place));
    // Hidden on the Code tab, and by its ✕, not ended; it comes back where it was.
    b.click("Code");
    assert!(!b.h.state().page_shown());
    assert_eq!(b.h.state().web_page().unwrap().place, None);
    b.click("Circuit");
    assert_eq!(b.h.state().web_page().unwrap().place, Some(place));
    b.click("Open the page in the browser");
    assert_eq!(b.opened.len(), 3);
    assert_eq!(b.opened[2], address);
    b.click("Hide the page");
    assert!(!b.h.state().page_shown());
    assert_eq!(b.h.state().web_page().unwrap().place, None);
    assert_eq!(b.h.state().page_address(PART), Some(address.clone()));
    b.click("Show here");
    b.step();
    b.step();
    assert_eq!(b.h.state().web_page().unwrap().place, Some(place));

    // The button lights the LED.
    let dark = b.led();
    assert!(dark < 1e-6, "{dark}");
    let state = b.ask(&address, "POST /led");
    assert!(state.starts_with("{\"led\":true,\"presses\":1,"), "{state}");
    let (lit, want) = (b.led(), i_on());
    eprintln!("the LED: {lit:.6e} A, by its values {want:.6e} A");
    assert!((lit / want - 1.0).abs() < 5e-3, "{lit} A, not {want} A");

    // The knob on the page.
    for p in [0.1, 0.42, 0.73] {
        // Far from where the code changes, so that rounding is not what is tested.
        assert!((code(p).fract() - 0.5).abs() > 0.1, "{p}");
        b.h.state_mut()
            .set_live_value("XPOT", "position", p)
            .unwrap();
        b.led();
        let state = b.ask(&address, "GET /state");
        let want = format!("\"knob\":{}}}", code(p).round());
        assert!(state.ends_with(&want), "{p}: {state}, not {want}");
    }

    // 100 presses in all: none is lost.
    for n in 2..=100 {
        let state = b.ask(&address, "POST /led");
        let want = format!("{{\"led\":{},\"presses\":{n},", n % 2 == 1);
        assert!(state.starts_with(&want), "{state}, not {want}");
    }
    let dark = b.led();
    assert!(dark < 1e-6, "{dark}");

    // The port set in the tab is saved with the part, and used at once.
    let settings = PageSettings {
        port: 81,
        address: None,
    };
    assert!(b.h.state_mut().set_page_settings(PART, settings));
    let part = b.h.state().document().schematic().part_named(PART).unwrap();
    assert_eq!(part.settings["network.port"], "81");
    assert_eq!(b.h.state().page_address(PART), Some(address.clone()));
    // Messages: the registers SimF does not model, and the Wi-Fi power interrupt (source
    // 2), which the driver SimF answers for would use; nothing of the network.
    let problems = b.h.state().problems();
    let said: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said[0].contains("registers SimF does not model"),
        "{said:?}"
    );
    assert!(said[1].contains("routed interrupt source 2 "), "{said:?}");

    // Close, and after Stop nothing listens.
    let port: u16 = address
        .trim_end_matches('/')
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(b.h.state().page_shown());
    // A sheet too low for the panel has none, until it has the room again.
    for (height, shown) in [(330.0, false), (1000.0, true)] {
        b.h.set_size(Vec2::new(1400.0, height));
        b.step();
        b.step();
        let place = b.h.state().web_page().unwrap().place;
        let sheet = b.h.state().canvas_rect().unwrap();
        assert_eq!(place.is_some(), shown, "{place:?} in {sheet}");
    }
    b.click("Close");
    b.until("closed", |b| {
        b.h.state().page_address(PART).is_none().then_some(())
    });
    b.step();
    assert_eq!(b.h.state().web_page(), None);
    b.click("Open in browser");
    b.until("the port again", |b| {
        (b.h.state().page_address(PART) == Some(address.clone())).then_some(())
    });
    // In the browser, as asked: the window does not turn to the page by itself.
    b.step();
    b.step();
    assert!(!b.h.state().page_shown());
    assert!(b.h.state().is_live());
    b.h.state_mut().stop();
    b.until("stopped", |b| (!b.h.state().is_live()).then_some(()));
    let refused = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
    assert!(refused.is_err());
}
