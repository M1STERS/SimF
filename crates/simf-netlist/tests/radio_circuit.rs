//! Boards with a radio in a circuit, as a netlist gives them, in batch runs: a remote
//! button, whose two ESP32 talk by ESP-NOW with nothing but the engine between them,
//! and an Arduino sketch on an ESP32-C3 DevKit with the parameters of its X line.
//!
//! Each test says it was skipped where arduino-cli or its `esp32:esp32` core is not
//! installed, unless the variable SIMF_REQUIRE_ESP32 is set, where it fails instead.

use std::path::{Path, PathBuf};

use simf_core::Dataset;
use simf_netlist::arduino::Settings;
use simf_netlist::{Netlist, ParseError, ParseOptions, parse_file_with, simulate};

fn parse(name: &str, netlist: &str) -> Result<Netlist, ParseError> {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("radio_circuit");
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join(format!("{name}.cir"));
    std::fs::write(&file, netlist).unwrap();
    let options = ParseOptions {
        firmware: Settings {
            cache: Some(root.join("cache")),
            ..Settings::default()
        },
        ..ParseOptions::default()
    };
    parse_file_with(file, &options)
}

/// `None` (after a message) where a sketch cannot be compiled here.
fn circuit(name: &str, netlist: &str) -> Option<Netlist> {
    let why = match parse(name, netlist) {
        Ok(netlist) => return Some(netlist),
        Err(e) => e.to_string(),
    };
    let missing = why.contains("`esp32:esp32` is not installed") || why.contains("was not found");
    assert!(missing, "{why}");
    assert!(
        std::env::var_os("SIMF_REQUIRE_ESP32").is_none(),
        "{name}: SIMF_REQUIRE_ESP32 is set, but {why}"
    );
    eprintln!("skipped {name}: {why}");
    None
}

/// The folder `name` with its sketch, `code`.
fn sketch(name: &str, code: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("radio_circuit")
        .join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let ino = dir.join(format!("{name}.ino"));
    if !std::fs::read_to_string(&ino).is_ok_and(|t| t == code) {
        std::fs::write(&ino, code).unwrap();
    }
    dir
}

/// What `chip` sent on UART0, with the time of each byte's start.
fn sent(data: &Dataset, chip: &str) -> Vec<(f64, char)> {
    let events = data.events.iter();
    let bytes = events.filter_map(|e| {
        let (who, byte) = e.what.split_once("UART0 sent 0x")?;
        let byte = u8::from_str_radix(byte.get(..2)?, 16).unwrap();
        who.to_ascii_uppercase()
            .contains(chip)
            .then_some((e.time, byte as char))
    });
    bytes.collect()
}

fn text(sent: &[(f64, char)]) -> String {
    sent.iter().map(|(_, c)| *c).collect()
}

fn at(data: &Dataset, name: &str, time: f64) -> f64 {
    let t = &data.axis.as_ref().unwrap().values;
    let k = t.partition_point(|&x| x <= time).clamp(1, t.len()) - 1;
    data.signal(name).unwrap().values[k]
}

const REMOTE_BUTTON: &str = r#"// The button of a remote control, on D27: it tells every board near it, by ESP-NOW, whether it
// is pressed.
#include <WiFi.h>
#include <esp_now.h>

const int BUTTON = 27;
const uint8_t EVERYONE[6] = {0xff, 0xff, 0xff, 0xff, 0xff, 0xff};

void setup() {
  Serial.begin(115200);
  pinMode(BUTTON, INPUT_PULLUP);
  WiFi.mode(WIFI_STA);
  esp_now_peer_info_t peer = {};
  memcpy(peer.peer_addr, EVERYONE, 6);
  if (esp_now_init() != ESP_OK || esp_now_add_peer(&peer) != ESP_OK) {
    Serial.println("ESP-NOW did not start");
    return;
  }
  Serial.println("ready: press the button");
}

void loop() {
  static uint8_t last = 2;  // neither: the first loop tells how the button is
  uint8_t pressed = digitalRead(BUTTON) == LOW;
  if (pressed != last) {
    last = pressed;
    esp_now_send(EVERYONE, &pressed, 1);
    Serial.println(pressed ? "pressed" : "released");
  }
  delay(20);  // also what a contact needs to stop bouncing
}
"#;

const REMOTE_LIGHT: &str = r#"// The lamp of a remote control, on D26: it is lit while the button of remote_button, on another
// board, is pressed.
#include <WiFi.h>
#include <esp_now.h>

const int LAMP = 26;

void heard(const esp_now_recv_info_t *from, const uint8_t *data, int length) {
  if (length != 1) {
    return;
  }
  digitalWrite(LAMP, data[0] == 1);
  Serial.printf("%s, from " MACSTR "\n", data[0] == 1 ? "pressed" : "released",
                MAC2STR(from->src_addr));
}

void setup() {
  Serial.begin(115200);
  pinMode(LAMP, OUTPUT);
  WiFi.mode(WIFI_STA);
  if (esp_now_init() != ESP_OK || esp_now_register_recv_cb(heard) != ESP_OK) {
    Serial.println("ESP-NOW did not start");
    return;
  }
  Serial.println("ready: waiting for the button");
}

void loop() {
  delay(1000);
}
"#;

#[test]
fn a_button_lights_a_lamp_with_no_wire_between_the_boards() {
    let folder = |name: &str, code: &str| {
        let folder = sketch(name, code);
        folder.display().to_string().replace('\\', "/")
    };
    let button = folder("remote_button", REMOTE_BUTTON);
    let light = folder("remote_light", REMOTE_LIGHT);
    let pins = |p: &str| {
        let own = |n: &str| {
            if n == "0" {
                n.into()
            } else {
                format!("{p}{n}")
            }
        };
        let all = "en vp vn d34 d35 d32 d33 d25 d26 d27 d14 d12 d13 0 vin d23 d22 tx0 rx0 d21 \
                   d19 d18 d5 tx2 rx2 d4 d2 d15 v33";
        all.split_whitespace()
            .map(own)
            .collect::<Vec<_>>()
            .join(" ")
    };
    // The button's contact is a source with the pull-up's 45 kΩ far above its 100 Ω: pressed
    // (0 V) from 1.2 s to 1.4 s. The boards share the ground alone.
    let netlist = format!(
        "remote\nX1 {} esp32_devkit_v1 firmware=\"{button}\"\n\
         X2 {} esp32_devkit_v1 firmware=\"{light}\"\n\
         Rlamp ld26 0 1k\nRb rd27 b 100\nVb b 0 PWL(0 3.3 1.2 3.3 1.20001 0 1.4 0 1.40001 3.3)\n\
         .tran 0 1.6\n",
        pins("r"),
        pins("l")
    );
    let Some(netlist) = circuit("remote", &netlist) else {
        return;
    };
    let mut simulation = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    let data = simulation.runs.remove(0).datasets.remove(0);
    let [button, light] = ["X1", "X2"].map(|chip| sent(&data, chip));
    let (button, said) = (text(&button), text(&light));
    assert!(
        button.contains("ready: press the button") && said.contains("ready: waiting"),
        "{button} {said}"
    );
    // The sketch looks every 20 ms; the pin's 33 Ω (20 mA, the default) before the 1 kΩ.
    for (time, lit) in [(1.19, false), (1.23, true), (1.39, true), (1.43, false)] {
        let v = at(&data, "V(ld26)", time);
        let want = if lit { 3.3 * 1000.0 / 1033.0 } else { 0.0 };
        assert!((v - want).abs() < 5e-3, "{v} V at {time} s, not {want} V");
    }
    // It came from the first board, whose address is SimF's first (`esp32.toml`).
    assert!(
        said.contains("pressed, from 02:53:69:6d:32:00\r\n")
            || said.contains("pressed, from 02:53:69:6d:32:00\n"),
        "{said}"
    );
}

/// The nodes of an ESP32-C3 DevKit's line, each of its pin's name.
const C3: &str = "v3v3 io2 io3 rst io0 io1 io10 v5 0 tx rx io9 io8 io7 io6 io5 io4 io18 io19";

#[test]
fn a_sketch_runs_on_the_c3_devkit() {
    let code = r#"
#include <WiFi.h>
void setup() {
  Serial.begin(115200);
  pinMode(4, OUTPUT);
  digitalWrite(4, HIGH);
  WiFi.mode(WIFI_STA);
  Serial.printf("mac %s\n", WiFi.macAddress().c_str());
  Serial.printf("knob %d %lu\n", analogRead(3), (unsigned long)analogReadMilliVolts(3));
}
void loop() { delay(1000); }
"#;
    let folder = sketch("c3_sketch", code);
    let folder = folder.display().to_string().replace('\\', "/");
    let line = |more: &str| {
        format!(
            "c3\nX1 {C3} esp32c3_devkit firmware=\"{folder}\" {more}\nR1 io4 0 330\n\
             V1 io3 0 1.1\n.tran 0 400m\n"
        )
    };
    let Some(netlist) = circuit("c3", &line("mac=\"02:00:00:00:AB:CD\"")) else {
        return;
    };
    let mut simulation = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    let data = simulation.runs.remove(0).datasets.remove(0);
    let said = text(&sent(&data, "X1"));
    assert!(said.contains("mac 02:00:00:00:AB:CD"), "{said}");
    // 1.1 V at 11 dB, as the program's own calibration gives it back.
    let knob = said.split("knob ").nth(1).expect("the knob");
    let read: Vec<f64> = knob
        .split_whitespace()
        .take(2)
        .map(|n| n.parse().unwrap())
        .collect();
    assert!((read[1] - 1100.0).abs() <= 3.0, "{said}");
    // The straight line through 1370 mV at code 2000 is within 1 % of it.
    assert!((read[0] * 0.685 - 1100.0).abs() < 11.0, "{said}");
    assert!(simulation.warnings.is_empty(), "{:?}", simulation.warnings);
    // GPIO4 at its 10 mA strength, 66 Ω, into 330 Ω.
    let v = at(&data, "V(io4)", 390e-3);
    assert!((v - 3.3 * 330.0 / 396.0).abs() < 2e-3, "{v}");

    // `bin` is for Rust projects.
    let error = parse("c3_bin", &line("bin=\"main\""))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("`bin` names a program of a Cargo project")
            && error.contains("Arduino sketch"),
        "{error}"
    );
}
