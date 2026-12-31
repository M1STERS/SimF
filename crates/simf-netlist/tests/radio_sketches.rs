//! Arduino sketches that use the radio, on the ESP32 and on the ESP32-C3: compiled by
//! arduino-cli with Espressif's core, whose Wi-Fi and Bluetooth code runs whole down to the
//! drivers SimF models, each chip alone or two of them near each other, with SimF's network
//! and its phone. Bluetooth's are in `radio/bluetooth.rs`.
//!
//! What must come out is from Arduino's documentation of the core, the standards named at
//! each test, or the sketch itself. The layouts are the compiler's own.
//!
//! Each test says it was skipped where arduino-cli or its `esp32:esp32` core is not
//! installed, unless the variable SIMF_REQUIRE_ESP32 is set, where it fails instead.

#[path = "radio/bluetooth.rs"]
mod bluetooth;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use simf_core::{NetworkInput, NetworkOutput};
use simf_mcu::arduino::{CompileError, Compiler, Settings as Arduino};
use simf_mcu::{Mcu, Ticks};
use simf_net::{Joining, Network, Settings, State};
use simf_radio::phone::Phone;

/// Both chips count the same ticks, 480 MHz.
const MS: Ticks = simf_esp32::TICK_HZ / 1000;
const _: () = assert!(simf_esp32::TICK_HZ == simf_esp32c3::TICK_HZ);

/// The chips, each with the board its sketches are compiled for.
const CHIPS: [(&str, &str); 2] = [
    ("esp32", simf_netlist::DEFAULT_ESP32_BOARD),
    ("esp32c3", simf_netlist::DEFAULT_ESP32C3_BOARD),
];

/// The folder with the build of `sketch` for `board`: its flash image and its ELF. `None`
/// (after a message) where it cannot be compiled here.
fn compile(chip: &str, board: &str, name: &str, sketch: &str) -> Option<(PathBuf, PathBuf)> {
    // One at a time: arduino-cli uses every core by itself.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("radio");
    let folder = root.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let ino = folder.join(format!("{name}.ino"));
    if !std::fs::read_to_string(&ino).is_ok_and(|t| t == sketch) {
        std::fs::write(&ino, sketch).unwrap();
    }
    let settings = Arduino {
        cache: Some(root.join("cache")),
        ..Arduino::default()
    };
    let built = Compiler::new(&settings).and_then(|c| c.compile(&folder, board));
    let why = match built {
        Ok(build) => {
            assert_eq!(build.mcu.as_deref(), Some(chip));
            return Some((build.flash_image(), build.elf()));
        }
        Err(e @ CompileError::NotFound { .. }) => e.to_string(),
        Err(e) if e.to_string().contains("`esp32:esp32` is not installed") => {
            "arduino-cli has no `esp32:esp32` core".into()
        }
        Err(e) => panic!("{name}: {e}"),
    };
    assert!(
        std::env::var_os("SIMF_REQUIRE_ESP32").is_none(),
        "{name}: SIMF_REQUIRE_ESP32 is set, but {why}"
    );
    eprintln!("skipped {name}: {why}");
    None
}

enum Chip {
    Esp32(Box<simf_esp32::Esp32>),
    Esp32c3(Box<simf_esp32c3::Esp32c3>),
}

/// `$what` of the chip `$c`, whichever it is.
macro_rules! each {
    ($chip:expr, $c:ident => $what:expr) => {
        match &mut $chip {
            Chip::Esp32($c) => $what,
            Chip::Esp32c3($c) => $what,
        }
    };
}

/// A chip that runs `flash`, with the address `mac`.
fn chip(name: &str, flash: &Path, elf: &Path, mac: [u8; 6]) -> Chip {
    if name == "esp32" {
        let firmware = simf_esp32::Firmware::read(flash, Some(elf)).unwrap();
        let mut chip = simf_esp32::Esp32::new(&firmware).unwrap();
        chip.set_mac(mac);
        chip.set_analog_source(|_| [0.0; 18]);
        Chip::Esp32(Box::new(chip))
    } else {
        let firmware = simf_esp32c3::Firmware::read_flash(flash, elf).unwrap();
        let options = simf_esp32c3::Options {
            mac,
            ..Default::default()
        };
        let boot = simf_esp32c3::Boot::Bootloader;
        let chip = simf_esp32c3::Esp32c3::with_options(&firmware, boot, options);
        Chip::Esp32c3(Box::new(chip.unwrap()))
    }
}

struct Board {
    chip: Chip,
    /// What it sent on UART0.
    printed: String,
}

/// Boards near each other, SimF's network and its phone, brought on together a millisecond
/// at a time.
struct Bench {
    boards: Vec<Board>,
    network: Network,
    phone: Phone,
}

impl Bench {
    fn of(boards: Vec<Board>) -> Bench {
        Bench {
            boards,
            network: Network::new(Settings::default()),
            phone: Phone::new(),
        }
    }

    /// A board of `chip` for each of `sketches`, a name and its code; the k-th has the MAC
    /// address 02:00:00:00:10:k0.
    fn new(chip_name: &str, sketches: &[(&str, &str)]) -> Option<Bench> {
        let board = CHIPS.iter().find(|(c, _)| *c == chip_name).unwrap().1;
        let mut boards = Vec::new();
        for (k, (name, code)) in sketches.iter().enumerate() {
            let (flash, elf) = compile(chip_name, board, name, code)?;
            boards.push(Board {
                chip: chip(chip_name, &flash, &elf, [2, 0, 0, 0, 0x10, 16 * k as u8]),
                printed: String::new(),
            });
        }
        Some(Bench::of(boards))
    }

    fn now(&mut self) -> Ticks {
        each!(self.boards[0].chip, c => c.now())
    }

    fn step(&mut self) {
        let until = self.now() + MS;
        let mut said: Vec<(usize, NetworkOutput)> = Vec::new();
        for (k, board) in self.boards.iter_mut().enumerate() {
            let mut changes = Vec::new();
            while each!(board.chip, c => c.now()) < until {
                let ran = each!(board.chip, c => c.run(until).map_err(|e| e.to_string()));
                ran.unwrap_or_else(|e| panic!("having printed {:?}: {e}", board.printed));
                each!(board.chip, c => c.take_changes(&mut changes));
            }
            let mut events = Vec::new();
            each!(board.chip, c => c.take_events(&mut events));
            let bytes: Vec<u8> = events
                .iter()
                .filter_map(|(_, e)| e.strip_prefix("UART0 sent 0x")?.get(..2))
                .map(|b| u8::from_str_radix(b, 16).unwrap())
                .collect();
            board.printed.push_str(&String::from_utf8_lossy(&bytes));
            let mut did = Vec::new();
            each!(board.chip, c => c.take_network(&mut did));
            said.extend(did.into_iter().map(|(_, what)| (k, what)));
        }
        let now = until as f64 / (1000 * MS) as f64;
        for (from, what) in said {
            self.phone.hear(now, &what);
            if let NetworkOutput::Air(air) = &what {
                for (k, other) in self.boards.iter_mut().enumerate() {
                    if k != from {
                        each!(other.chip, c => c.send_network(&NetworkInput::Air(air.clone()), until));
                    }
                }
            }
            // (SimF's network is told of the first board alone here.)
            if from == 0 {
                self.network.hear(what);
            }
        }
        for input in self.phone.poll(now) {
            for board in &mut self.boards {
                each!(board.chip, c => c.send_network(&input, until));
            }
        }
        for input in self.network.poll(now) {
            each!(self.boards[0].chip, c => c.send_network(&input, until));
        }
    }

    /// Goes on until `ok`, at most `ms` milliseconds.
    fn until(&mut self, what: &str, ms: u64, mut ok: impl FnMut(&mut Bench) -> bool) {
        let end = self.now() + ms * MS;
        while !ok(self) {
            if self.now() >= end {
                let printed: Vec<_> = self.boards.iter().map(|b| &b.printed).collect();
                let (network, phone) = (self.network.status(), self.phone.view());
                panic!("never {what}: {network:?} {phone:?} {printed:#?}");
            }
            self.step();
        }
    }

    /// Goes on until board `k` has printed `text`.
    fn printed(&mut self, k: usize, text: &str, ms: u64) {
        self.until(text, ms, |b| b.boards[k].printed.contains(text));
    }

    /// The answer to a request for `path` from SimF's phone or router.
    fn fetch(&mut self, path: &str) -> String {
        let connection = self.network.connect(80).unwrap();
        self.until("open", 5000, |b| b.network.state(connection) == State::Open);
        let request = format!("GET {path} HTTP/1.1\r\nHost: chip\r\nConnection: close\r\n\r\n");
        self.network.send(connection, request.as_bytes());
        let mut got = Vec::new();
        self.until("answered", 5000, |b| {
            got.extend(b.network.receive(connection, usize::MAX));
            b.network.state(connection) == State::Finished
        });
        self.network.close(connection);
        String::from_utf8(got).unwrap()
    }

    /// What the boards' models warned of.
    fn warnings(&mut self) -> Vec<String> {
        let mut all = Vec::new();
        for board in &mut self.boards {
            each!(board.chip, c => c.take_warnings(&mut all));
        }
        all.into_iter().map(|(_, w)| w).collect()
    }
}

/// The offsets, sizes and numbers SimF's drivers use are the ones Espressif's headers give
/// the compiler, on both chips.
#[test]
fn the_layouts_are_those_of_espressifs_headers() {
    let sketch = include_str!("esp32/layouts/layouts.ino");
    for (chip, expected) in [
        (
            "esp32",
            include_str!("../../simf-radio/tests/idf_layouts_esp32.txt"),
        ),
        (
            "esp32c3",
            include_str!("../../simf-radio/tests/idf_layouts_esp32c3.txt"),
        ),
    ] {
        let Some(mut b) = Bench::new(chip, &[("layouts", sketch)]) else {
            return;
        };
        let last = expected.trim_end().lines().last().unwrap();
        b.printed(0, &format!("\n{last}\r\n"), 3000);
        let printed = b.boards[0].printed.replace('\r', "");
        assert!(
            printed.contains(expected.replace('\r', "").trim_end()),
            "{chip}: {printed}"
        );
    }
}

/// An access point of the sketch's own with the core's WebServer: SimF's phone joins it,
/// gets an address of 192.168.4.x (the core's `softAPIP`) and reads its page.
#[test]
fn a_phone_joins_the_sketchs_access_point_and_reads_its_page() {
    let sketch = r#"
#include <WiFi.h>
#include <WebServer.h>
WebServer server(80);
int shown = -1;
void setup() {
  Serial.begin(115200);
  WiFi.softAP("lamp", "12345678");
  Serial.println(WiFi.softAPIP());
  Serial.println(WiFi.softAPmacAddress());
  server.on("/", [] { server.send(200, "text/html", "<h1>hello " + server.arg("who") + "</h1>"); });
  server.begin();
}
void loop() {
  server.handleClient();
  int n = WiFi.softAPgetStationNum();
  if (n != shown) { Serial.printf("stations %d\n", n); shown = n; }
  delay(2);
}
"#;
    for (chip, _) in CHIPS {
        let Some(mut b) = Bench::new(chip, &[("own_network", sketch)]) else {
            return;
        };
        b.until("a network", 5000, |b| {
            b.network.status().access_point == Some(("lamp".into(), Joining::NeedsPassword))
        });
        b.network.set(Settings {
            password: Some("87654321".into()),
            ..Settings::default()
        });
        b.until("a wrong password", 5000, |b| {
            let status = b.network.status().access_point;
            matches!(status, Some((_, Joining::Refused(_))))
        });
        b.network.set(Settings {
            password: Some("12345678".into()),
            ..Settings::default()
        });
        b.until("an address", 5000, |b| b.network.status().address.is_some());
        let status = b.network.status();
        assert_eq!(status.access_point, Some(("lamp".into(), Joining::Joined)));
        assert_eq!(status.address.unwrap().octets(), [192, 168, 4, 1]);
        b.printed(0, "stations 1", 100);
        // The access point's address is the station's and one (Espressif's "MAC Address
        // Allocation").
        let printed = &b.boards[0].printed;
        assert!(
            printed.contains("192.168.4.1\r\n02:00:00:00:10:01\r\n"),
            "{printed}"
        );
        let page = b.fetch("/?who=you");
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.ends_with("\r\n\r\n<h1>hello you</h1>"), "{page}");
        assert_eq!(b.warnings(), [""; 0], "{chip}");
    }
}

/// A station with the core's events: it joins SimF's router, leaves it and joins again,
/// finds it by looking around, and remembers it over a restart, as `WiFi.begin()` does
/// without a name.
#[test]
fn a_station_joins_leaves_looks_around_and_remembers() {
    let sketch = r#"
#include <WiFi.h>
void join() { Serial.printf("status %d\n", WiFi.waitForConnectResult()); }
void setup() {
  Serial.begin(115200);
  if (esp_reset_reason() == ESP_RST_SW) {
    WiFi.begin(); join(); Serial.printf("again %s\n", WiFi.SSID().c_str());
    return;
  }
  WiFi.onEvent([](WiFiEvent_t e, WiFiEventInfo_t i) {
    Serial.printf("left %d\n", i.wifi_sta_disconnected.reason);
  }, ARDUINO_EVENT_WIFI_STA_DISCONNECTED);
  WiFi.persistent(true);
  WiFi.begin("house", "secret-1");
  join();
  Serial.printf("at %s from %s\n", WiFi.localIP().toString().c_str(), WiFi.gatewayIP().toString().c_str());
  Serial.printf("as %s on %s\n", WiFi.macAddress().c_str(), WiFi.SSID().c_str());
  WiFi.disconnect(); delay(200);
  Serial.printf("away %d\n", WiFi.status() == WL_CONNECTED);
  WiFi.reconnect(); join();
  int n = WiFi.scanNetworks();
  for (int i = 0; i < n; i++) Serial.printf("found %s %d\n", WiFi.SSID(i).c_str(), WiFi.encryptionType(i));
  WiFi.mode(WIFI_OFF); Serial.println("off");
  WiFi.mode(WIFI_STA); delay(10);
  ESP.restart();
}
void loop() { delay(100); }
"#;
    for (chip, _) in CHIPS {
        let Some(mut b) = Bench::new(chip, &[("station", sketch)]) else {
            return;
        };
        b.printed(0, "again house", 20_000);
        let printed = b.boards[0].printed.replace('\r', "");
        // WL_CONNECTED is 3 (Arduino's WiFi library); the reason a station gives when it
        // leaves is 8 (IEEE 802.11-2020, Table 9-49).
        for line in [
            "status 3\nat 10.83.70.2 from 10.83.70.1\nas 02:00:00:00:10:00 on house\n",
            "left 8\naway 0\nstatus 3\n",
            "found house ",
            "off\n",
            "status 3\nagain house",
        ] {
            assert!(printed.contains(line), "{chip}: {line:?} not in {printed}");
        }
    }
}

/// A wrong password: the station is not let in and says why, and the right one lets it in.
#[test]
fn a_wrong_password_is_refused_and_the_right_one_works() {
    let sketch = r#"
#include <WiFi.h>
void setup() {
  Serial.begin(115200);
  WiFi.onEvent([](WiFiEvent_t e, WiFiEventInfo_t i) {
    Serial.printf("reason %d\n", i.wifi_sta_disconnected.reason);
  }, ARDUINO_EVENT_WIFI_STA_DISCONNECTED);
  WiFi.begin("house", "secret-2");
  Serial.printf("in %d\n", WiFi.waitForConnectResult(8000) == WL_CONNECTED);
  WiFi.disconnect(); delay(100);
  WiFi.begin("elsewhere", "secret-1");
  Serial.printf("in %d\n", WiFi.waitForConnectResult(8000) == WL_CONNECTED);
  WiFi.disconnect(); delay(100);
  WiFi.begin("house", "secret-1");
  Serial.printf("in %d\n", WiFi.waitForConnectResult(8000) == WL_CONNECTED);
}
void loop() { delay(100); }
"#;
    for (chip, _) in CHIPS {
        let Some(mut b) = Bench::new(chip, &[("password", sketch)]) else {
            return;
        };
        b.network.set(Settings {
            around: Some(("house".into(), Some("secret-1".into()))),
            ..Settings::default()
        });
        b.printed(0, "in 1", 40_000);
        let printed = b.boards[0].printed.replace('\r', "");
        let mut parts = printed.split("in 0\n");
        // ESP-IDF's Wi-Fi guide, "Wi-Fi Reason Code": 204, the four-way handshake failed (code
        // 15 "is replaced with" it), as with a wrong password; 201, no access point of that name.
        let reasons = [
            ("reason 204\n", "a wrong password"),
            ("reason 201\n", "no such network"),
        ];
        for (reason, why) in reasons {
            let part = parts.next().unwrap();
            assert!(part.contains(reason), "{chip}, {why}: {printed}");
        }
    }
}

/// Two boards with ESP-NOW: one broadcasts and sends to the other's address, and each gets
/// what was sent to it with its sender's address; sent to an address nobody has, the sender
/// is told that it failed (ESP-IDF's guide, "ESP-NOW", "Send ESP-NOW Data": the sending
/// callback gets ESP_NOW_SEND_SUCCESS "if data is received successfully on the MAC layer").
#[test]
fn two_boards_talk_with_esp_now() {
    let code = |other: &str, first: bool| {
        format!(
            r#"
#include <WiFi.h>
#include <esp_now.h>
uint8_t other[6] = {other}, nobody[6] = {{2, 9, 9, 9, 9, 9}}, all[6] = {{255, 255, 255, 255, 255, 255}};
void got(const esp_now_recv_info_t *info, const uint8_t *data, int n) {{
  Serial.printf("got %.*s from %02x:%02x to %02x\n", n, data, info->src_addr[4], info->src_addr[5], info->des_addr[0]);
  if (data[0] == 'p') esp_now_send(info->src_addr, (const uint8_t *)"back", 4);
}}
void sent(const esp_now_send_info_t *info, esp_now_send_status_t s) {{
  Serial.printf("sent to %02x: %s\n", info->des_addr[0], s == ESP_NOW_SEND_SUCCESS ? "ok" : "failed");
}}
void peer(const uint8_t *mac) {{
  esp_now_peer_info_t p = {{}};
  memcpy(p.peer_addr, mac, 6);
  Serial.printf("peer %d\n", esp_now_add_peer(&p));
}}
void setup() {{
  Serial.begin(115200);
  WiFi.mode(WIFI_STA);
  Serial.printf("init %d\n", esp_now_init());
  esp_now_register_recv_cb(got); esp_now_register_send_cb(sent);
  peer(other); peer(nobody); peer(all);
  if (!{first}) return;
  delay(300);
  esp_now_send(all, (const uint8_t *)"hello", 5); delay(50);
  esp_now_send(other, (const uint8_t *)"ping", 4); delay(50);
  esp_now_send(nobody, (const uint8_t *)"psst", 4); delay(200);
  Serial.println("done");
}}
void loop() {{ delay(100); }}
"#
        )
    };
    let first = code("{2, 0, 0, 0, 0x10, 0x10}", true);
    let second = code("{2, 0, 0, 0, 0x10, 0x00}", false);
    for (chip, _) in CHIPS {
        let boards = [("now_first", &first[..]), ("now_second", &second[..])];
        let Some(mut b) = Bench::new(chip, &boards) else {
            return;
        };
        b.printed(0, "done", 5000);
        let printed = |k: usize| b.boards[k].printed.replace('\r', "");
        for (k, line) in [
            (1, "got hello from 10:00 to ff\n"),
            (0, "sent to ff: ok\n"),
            (1, "got ping from 10:00 to 02\n"),
            (0, "sent to 02: ok\n"),
            (0, "got back from 10:10 to 02\n"),
            (0, "sent to 02: failed\n"),
        ] {
            assert!(
                printed(k).contains(line),
                "{chip}: {line:?} not in {}",
                printed(k)
            );
        }
        assert!(!printed(1).contains("psst"), "{}", printed(1));
    }
}

/// One board's access point and page, read by the other: with a wrong password it is not
/// let in, with the right one it is, and it gets the page over TCP.
#[test]
fn a_board_reads_another_boards_page() {
    let server = r#"
#include <WiFi.h>
#include <WebServer.h>
WebServer server(80);
void setup() {
  Serial.begin(115200);
  WiFi.softAP("lamp", "12345678");
  server.on("/on", [] { server.send(200, "text/plain", "lamp on, " + server.client().remoteIP().toString()); });
  server.begin();
  Serial.println("ready");
}
void loop() { server.handleClient(); delay(2); }
"#;
    let client = r#"
#include <WiFi.h>
#include <HTTPClient.h>
void setup() {
  Serial.begin(115200);
  delay(200);
  int n = WiFi.scanNetworks();
  for (int i = 0; i < n; i++) Serial.printf("found %s %s\n", WiFi.SSID(i).c_str(), WiFi.BSSIDstr(i).c_str());
  WiFi.begin("lamp", "87654321");
  Serial.printf("in %d\n", WiFi.waitForConnectResult(5000) == WL_CONNECTED);
  WiFi.disconnect(); delay(100);
  WiFi.begin("lamp", "12345678");
  Serial.printf("in %d\n", WiFi.waitForConnectResult(8000) == WL_CONNECTED);
  HTTPClient http;
  http.begin("http://192.168.4.1/on");
  Serial.printf("code %d\n", http.GET());
  Serial.println(http.getString());
  Serial.println("me " + WiFi.localIP().toString());
}
void loop() { delay(100); }
"#;
    for (chip, _) in CHIPS {
        let boards = [("page_server", server), ("page_client", client)];
        let Some(mut b) = Bench::new(chip, &boards) else {
            return;
        };
        b.printed(1, "me ", 20_000);
        b.until("a line", 100, |b| b.boards[1].printed.ends_with('\n'));
        let printed = b.boards[1].printed.replace('\r', "");
        let me = printed.trim_end().rsplit("me ").next().unwrap();
        assert!(me.starts_with("192.168.4."), "{chip}: {printed}");
        for line in [
            "found lamp 02:00:00:00:10:01\n".to_string(),
            "in 0\nin 1\n".into(),
            format!("code 200\nlamp on, {me}\n"),
        ] {
            assert!(printed.contains(&line), "{chip}: {line:?} not in {printed}");
        }
    }
}
