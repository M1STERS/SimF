//! Arduino sketches on an ESP32 DevKit in a circuit, compiled by arduino-cli with
//! Espressif's core: what the pins, the ADC, the PWM, the serial line, the interrupts, both
//! cores, the flash and the buttons do, against values from the datasheet, from Espressif's
//! published formulas or from the circuit's own sources.
//!
//! Each test says it was skipped where arduino-cli or its `esp32:esp32` core is not
//! installed, unless the variable SIMF_REQUIRE_ESP32 is set, where it fails instead. The
//! sketches are ours. Their builds are kept in the target folder: the first takes a minute
//! or two, the next ones seconds.

use std::path::{Path, PathBuf};

use simf_core::Dataset;
use simf_netlist::arduino::{Lookup, Settings};
use simf_netlist::{Netlist, ParseError, ParseOptions, parse_file_with, simulate};

/// The board's pins, in its component's order, each on a node of its name.
const PINS: &str = "en vp vn d34 d35 d32 d33 d25 d26 d27 d14 d12 d13 0 vin d23 d22 tx0 rx0 d21 \
                    d19 d18 d5 tx2 rx2 d4 d2 d15 v33";

/// The netlist of a DevKit running `sketch`, with `lines` around it, or `None` where it
/// cannot be compiled here.
fn board(name: &str, sketch: &str, parameters: &str, lines: &str) -> Option<Netlist> {
    let required = std::env::var_os("SIMF_REQUIRE_ESP32").is_some();
    let skip = |why: String| {
        assert!(!required, "{name}: SIMF_REQUIRE_ESP32 is set, but {why}");
        eprintln!("skipped {name}: {why}");
    };
    if let Err(e) = Lookup::system(None).find() {
        skip(e.to_string());
        return None;
    }
    let text =
        format!("esp32\nX1 {PINS} esp32_devkit_v1 firmware=\"{name}\" {parameters}\n{lines}\n");
    match parse(name, sketch, &text) {
        Ok(netlist) => Some(netlist),
        Err(e)
            if e.to_string()
                .contains("platform `esp32:esp32` is not installed") =>
        {
            skip("arduino-cli has no `esp32:esp32` core".into());
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn parse(name: &str, sketch: &str, netlist: &str) -> Result<Netlist, ParseError> {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("esp32");
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join(name)).unwrap();
    write(&dir.join(name).join(format!("{name}.ino")), sketch);
    write(&dir.join("main.cir"), netlist);
    let options = ParseOptions {
        firmware: Settings {
            cache: Some(root.join("cache")),
            ..Settings::default()
        },
        ..ParseOptions::default()
    };
    parse_file_with(dir.join("main.cir"), &options)
}

/// Writes `text` unless it is there: an unchanged sketch need not be compiled again.
fn write(path: &Path, text: &str) {
    if std::fs::read_to_string(path).is_ok_and(|t| t == text) {
        return;
    }
    std::fs::write(path, text).unwrap();
}

struct Ran {
    data: Dataset,
    warnings: Vec<String>,
}

fn run(netlist: &Netlist) -> Ran {
    let mut simulation = simulate(netlist).unwrap_or_else(|e| panic!("{e}"));
    let data = simulation.runs.remove(0).datasets.remove(0);
    Ran {
        data,
        warnings: simulation.warnings,
    }
}

impl Ran {
    /// What the program sent on `line`.
    fn text(&self, line: &str) -> String {
        let sent = format!("{line} sent 0x");
        let events = self.data.events.iter();
        let bytes = events.filter_map(|e| Some(e.what.split_once(&sent)?.1.get(..2)?.to_string()));
        bytes
            .map(|b| u8::from_str_radix(&b, 16).unwrap() as char)
            .collect()
    }

    fn at(&self, name: &str, time: f64) -> f64 {
        let t = &self.data.axis.as_ref().unwrap().values;
        let k = t.partition_point(|&x| x <= time).clamp(1, t.len() - 1);
        let v = &self.data.signal(name).unwrap().values;
        let x = (time - t[k - 1]) / (t[k] - t[k - 1]);
        v[k - 1] + (v[k] - v[k - 1]) * x
    }

    /// The times from `from` on at which `name` crosses 1.65 V, and whether it rises.
    fn edges(&self, name: &str, from: f64) -> Vec<(f64, bool)> {
        let t = &self.data.axis.as_ref().unwrap().values;
        let v = &self.data.signal(name).unwrap().values;
        let high = |k: usize| v[k] >= 1.65;
        (1..t.len())
            .filter(|&k| t[k] >= from && high(k) != high(k - 1))
            .map(|k| {
                let x = (1.65 - v[k - 1]) / (v[k] - v[k - 1]);
                (t[k - 1] + (t[k] - t[k - 1]) * x, high(k))
            })
            .collect()
    }
}

/// The digital pins: an output's level under a load, the pulls, a pin read, a pin's
/// interrupt, and `millis()` against the run's own time.
#[test]
fn digital_pins_and_time() {
    let sketch = r#"
volatile int edges = 0;
void IRAM_ATTR count() { edges++; }
void setup() {
  Serial.begin(115200);
  pinMode(18, OUTPUT); digitalWrite(18, HIGH);
  pinMode(19, OUTPUT); digitalWrite(19, LOW);
  pinMode(32, INPUT_PULLUP);
  pinMode(33, INPUT_PULLDOWN);
  pinMode(21, INPUT);
  attachInterrupt(digitalPinToInterrupt(21), count, RISING);
  delay(30);
  Serial.printf("up %d down %d in %d\n", digitalRead(32), digitalRead(33), digitalRead(5));
  digitalWrite(23, LOW); pinMode(23, OUTPUT);
  unsigned long from = millis();
  digitalWrite(23, HIGH); delay(25); digitalWrite(23, LOW); delayMicroseconds(300); digitalWrite(23, HIGH);
  Serial.printf("edges %d ms %lu\n", edges, millis() - from);
}
void loop() { delay(1000); }
"#;
    // Ten pulses on D21 from 20 ms on, all before the count is printed.
    let lines = "R1 d18 0 330\nR2 d19 v33 330\nR3 d32 0 45k\nV1 d5 0 3.3\n\
                 V2 d21 0 PULSE(0 3.3 20m 1u 1u 0.5m 1m 10)\n.tran 0 80m";
    let Some(netlist) = board("digital", sketch, "", lines) else {
        return;
    };
    let ran = run(&netlist);
    let text = ran.text("UART0");
    // 45 kΩ to ground against the pull-up's 45 kΩ is VDD/2: only the voltage is checked.
    assert!(text.contains("down 0 in 1\n"), "{text}");
    assert!(text.contains("edges 10 ms 25\n"), "{text}");
    // The pads' default strength, 20 mA: 33 Ω to the supply, 35.4 Ω to ground (twice the
    // values that Table 5-3 of the datasheet makes at 40 mA).
    let near = |name: &str, expected: f64, within: f64| {
        let v = ran.at(name, 40e-3);
        assert!((v - expected).abs() < within, "{name}: {v}, not {expected}");
    };
    near("V(d18)", 3.3 * 330.0 / (330.0 + 33.0), 2e-3);
    near("V(d19)", 3.3 * 35.357 / (330.0 + 35.357), 2e-3);
    near("V(d32)", 1.65, 5e-3);
    let edges = ran.edges("V(d23)", 32e-3);
    assert_eq!(edges.len(), 3, "{edges:?}");
    let low = edges[2].0 - edges[1].0;
    assert!((low - 300e-6).abs() < 5e-6, "delayMicroseconds(300): {low}");
}

/// `analogRead` against Espressif's line for the ESP32's ADC1 at 11 dB (ESP-IDF v5.5.5,
/// esp_adc's line fitting: V = code · 1100 mV · 196602 / 4096 / 65536 + 142 mV), and
/// `analogReadMilliVolts` back to the voltage.
#[test]
fn analog_inputs_read_the_circuit_s_voltages() {
    let sketch = r#"
void setup() {
  Serial.begin(115200);
  for (int pin : {34, 35, 36, 32, 27, 33}) Serial.printf("%d %d\n", analogRead(pin), (int)analogReadMilliVolts(pin));
}
void loop() { delay(1000); }
"#;
    let lines = "V1 d34 0 1.65\nV2 d35 0 0.5\nV3 vp 0 0\nV4 d32 0 3.3\nV5 d27 0 1.65\n\
                 V6 d33 0 2.678\n.tran 0 20m";
    let Some(netlist) = board("analog", sketch, "", lines) else {
        return;
    };
    let ran = run(&netlist);
    let text = ran.text("UART0");
    let read: Vec<Vec<i64>> = text
        .lines()
        .map(|l| l.split(' ').map(|n| n.trim().parse().unwrap()).collect())
        .collect();
    assert_eq!(read.len(), 6, "{text}");
    for (pin, volts) in [(0, 1.65), (1, 0.5)] {
        let line = (volts * 1000.0 - 142.0) * 4096.0 * 65536.0 / (1100.0 * 196_602.0);
        assert!((read[pin][0] as f64 - line).abs() <= 1.0, "{line}: {text}");
        assert!(
            (read[pin][1] as f64 - volts * 1000.0).abs() <= 1.5,
            "{text}"
        );
    }
    assert_eq!((read[2][0], read[3][0]), (0, 4095));
    // ADC2's own line: 197170 and 128 mV.
    let line = (1650.0 - 128.0) * 4096.0 * 65536.0 / (1100.0 * 197_170.0);
    assert!((read[4][0] as f64 - line).abs() <= 1.0, "{line}: {text}");
    // Above code 2880 a table, a point each 64 codes: at 3200 half of 2512 + 2844 mV.
    assert!((read[5][0] - 3200).abs() <= 1, "{text}");
}

/// `analogWrite` (1 kHz, 8 bits by default), `ledcAttach` with another frequency and
/// resolution, `tone`, and `ledcFade`, whose duty rises evenly.
#[test]
fn pwm_has_the_period_and_duty_asked_for() {
    let sketch = r#"
void setup() {
  analogWrite(26, 64);
  ledcAttach(27, 5000, 10); ledcWrite(27, 768);
  tone(14, 440);
  ledcAttach(25, 5000, 10); ledcFade(25, 24, 824, 40);
}
void loop() { delay(1000); }
"#;
    let Some(netlist) = board("pwm", sketch, "", ".tran 0 70m") else {
        return;
    };
    let ran = run(&netlist);
    for (name, period, duty) in [
        ("V(d26)", 1e-3, 64.0 / 256.0),
        ("V(d27)", 0.2e-3, 768.0 / 1024.0),
        // (`tone` writes 0x1ff of 10 bits; its clock is REF_TICK, 1 MHz.)
        ("V(d14)", 1.0 / 440.0, 511.0 / 1024.0),
    ] {
        let edges = ran.edges(name, 25e-3);
        let k = edges.iter().position(|e| e.1).unwrap();
        let (up, down, again) = (edges[k].0, edges[k + 1].0, edges[k + 2].0);
        let is = ((again - up) / period, (down - up) / (again - up));
        assert!((is.0 - 1.0).abs() < 2e-3, "{name}: period {}", again - up);
        // Less than half a count of the finest, 1/1024, and `tone`'s cycle of 1 us.
        assert!((is.1 - duty).abs() < 4.4e-4, "{name}: duty {}", is.1);
    }
    // The fade's duty, in counts, in the period of 5 kHz that begins after a time.
    let count = |from: f64| {
        let edges = ran.edges("V(d25)", from);
        let k = edges.iter().position(|e| e.1).unwrap();
        ((edges[k + 1].0 - edges[k].0) * 5000.0 * 1024.0, edges[k].0)
    };
    let (first, second) = (count(20e-3), count(40e-3));
    let slope = (second.0 - first.0) / (second.1 - first.1);
    // 800 counts in 40 ms, in steps of 4 a period.
    assert!((slope - 20e3).abs() < 250.0, "{slope} counts a second");
    assert!((count(65e-3).0 - 824.0).abs() < 0.5, "{}", count(65e-3).0);
}

/// What is typed into RX0 comes back, both from UART0 and through UART2, whose TX2 is
/// wired to its RX2.
#[test]
fn serial_lines_go_through_the_pins() {
    let sketch = r#"
void setup() { Serial.begin(115200); Serial2.begin(9600, SERIAL_8E1, 16, 17); }
void loop() {
  if (Serial.available()) Serial2.write(Serial.read());
  if (Serial2.available()) Serial.write(Serial2.read() + 1);
}
"#;
    let lines = "R1 tx2 rx2 1k\nV1 in 0 uart(\"HAL\" baud=115200 delay=30m v=3.3)\nR2 in rx0 100\n\
                 .tran 0 45m";
    let Some(netlist) = board("serial", sketch, "", lines) else {
        return;
    };
    let ran = run(&netlist);
    assert_eq!(ran.text("UART2"), "HAL");
    assert_eq!(ran.text("UART0"), "IBM");
    let framing = ran
        .data
        .events
        .iter()
        .any(|e| e.what.contains("UART2 sends at 9604 baud, 8E1"));
    assert!(framing);
}

/// `Wire` and `SPI` against an Arduino Uno as the slave: the ATmega328P's own TWI and SPI,
/// which are checked against its datasheet.
#[test]
fn i2c_and_spi_talk_with_an_arduino_uno() {
    let slave = r#"
#include <Wire.h>
volatile byte got[3], n = 0;
void receive(int count) { while (Wire.available()) got[n++ % 3] = Wire.read(); }
void request() { byte answer[2] = {(byte)(got[0] + 1), (byte)(got[1] + 1)}; Wire.write(answer, 2); }
void setup() {
  Wire.begin(0x42); digitalWrite(A4, LOW); digitalWrite(A5, LOW); Wire.onReceive(receive); Wire.onRequest(request);
  pinMode(12, OUTPUT); SPCR = _BV(SPE) | _BV(SPIE); SPDR = 0x5a;
}
ISR(SPI_STC_vect) { SPDR = SPDR ^ 0xff; }
void loop() {}
"#;
    let master = r#"
#include <Wire.h>
#include <SPI.h>
void setup() {
  Serial.begin(115200); Wire.begin(); SPI.begin(18, 19, 23, 5); pinMode(5, OUTPUT); digitalWrite(5, HIGH); delay(100);
  Wire.beginTransmission(0x42); Wire.write(0x20); Wire.write(0x7e); int sent = Wire.endTransmission();
  int count = Wire.requestFrom(0x42, 2); int a = Wire.read(), b = Wire.read();
  Wire.beginTransmission(0x43); int nobody = Wire.endTransmission();
  Serial.printf("sent %d got %d: %02x %02x nobody %d\n", sent, count, a, b, nobody);
  SPI.beginTransaction(SPISettings(500000, MSBFIRST, SPI_MODE0)); digitalWrite(5, LOW);
  int x = SPI.transfer(0x0f); delayMicroseconds(20); int y = SPI.transfer(0xa5); delayMicroseconds(20); int z = SPI.transfer(0);
  digitalWrite(5, HIGH); SPI.endTransaction();
  Serial.printf("spi %02x %02x %02x\n", x, y, z);
}
void loop() { delay(1000); }
"#;
    // The bus is pulled up to 3.3 V, above the Uno's 3 V threshold; its MISO comes down to
    // 3.3 V through a divider.
    let lines = "\
        X2 u0 u1 u2 u3 u4 u5 u6 u7 u8 u9 d5 d23 miso d18 a0 a1 a2 a3 d21 d22 v5 0 aref rst \
        arduino_uno firmware=\"slave\"\n\
        R1 v33 d21 2.2k\nR2 v33 d22 2.2k\nR3 miso d19 1k\nR4 d19 0 2k\n.tran 0 140m";
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("esp32/bus/slave");
    std::fs::create_dir_all(&folder).unwrap();
    write(&folder.join("slave.ino"), slave);
    let Some(netlist) = board("bus", master, "", lines) else {
        return;
    };
    let ran = run(&netlist);
    // Wire: 0 is success and 2 "received NACK on transmit of address".
    let expected = "sent 0 got 2: 21 7f nobody 2\nspi 5a f0 5a\n";
    assert_eq!(ran.text("UART0").replace('\r', ""), expected);
}

/// Both cores with FreeRTOS, a queue between them, and what a restart keeps: the flash
/// (`Preferences`) and no variable.
#[test]
fn tasks_run_on_both_cores_and_preferences_outlive_a_restart() {
    let sketch = r#"
#include <Preferences.h>
QueueHandle_t q; int plain = 0;
void other(void *) { for (int k = 0;; k++) { int v = k * 10 + xPortGetCoreID(); xQueueSend(q, &v, portMAX_DELAY); delay(2); } }
void setup() {
  Serial.begin(115200);
  Preferences p; p.begin("simf", false); int runs = p.getInt("runs", 0) + 1; p.putInt("runs", runs); p.end();
  Serial.printf("run %d plain %d why %d\n", runs, ++plain, (int)esp_reset_reason());
  if (runs == 1) { Serial.flush(); ESP.restart(); }
  q = xQueueCreate(4, sizeof(int)); xTaskCreatePinnedToCore(other, "o", 4096, NULL, 1, NULL, 0);
  for (int k = 0; k < 3; k++) { int v; xQueueReceive(q, &v, portMAX_DELAY); Serial.printf("got %d on %d\n", v, xPortGetCoreID()); }
}
void loop() { delay(1000); }
"#;
    let Some(netlist) = board("tasks", sketch, "", ".tran 0 150m") else {
        return;
    };
    let ran = run(&netlist);
    // esp_reset_reason: ESP_RST_POWERON is 1, ESP_RST_SW 3 (ESP-IDF's esp_system.h).
    let expected = "run 1 plain 1 why 1\nrun 2 plain 1 why 3\n\
                    got 0 on 1\ngot 10 on 1\ngot 20 on 1\n";
    assert_eq!(ran.text("UART0").replace('\r', ""), expected);
}

/// What `ESP.restart()` and a panic keep of the memories and say, with GPIO0 held low through
/// the last: a real DevKit's text, line by line (nothing was wired to it), without what its
/// ROM prints, the addresses of the panic and GPIO0's own level at the end, which the RTC
/// pads' hold kept low. And a function in the RTC's memory.
#[test]
fn restarts_and_panics_keep_what_a_real_board_does() {
    let sketch = r#"
#include "driver/rtc_io.h"
RTC_DATA_ATTR int data = 5;
RTC_NOINIT_ATTR uint32_t step, sum;
__NOINIT_ATTR uint32_t ram;
int RTC_IRAM_ATTR __attribute__((noinline)) twice(int x) { return 2 * x; }
void setup() {
  Serial.begin(115200);
  rtc_gpio_hold_dis(GPIO_NUM_0);
  if (sum != (step ^ 0x5a5a1234)) step = 0, ram = 0x1111;
  Serial.printf("step %u reason %d data %d ram %x\n", (unsigned)step, (int)esp_reset_reason(), data, (unsigned)ram);
  data++; ram++; step++; sum = step ^ 0x5a5a1234;
  Serial.flush();
  if (step == 1) ESP.restart();
  if (step == 2) abort();
  if (step == 3) {
    rtc_gpio_init(GPIO_NUM_0); rtc_gpio_set_direction(GPIO_NUM_0, RTC_GPIO_MODE_INPUT_OUTPUT);
    rtc_gpio_set_level(GPIO_NUM_0, 0); rtc_gpio_hold_en(GPIO_NUM_0);
    ESP.restart();
  }
  Serial.printf("end %d\n", twice(step));
}
void loop() { delay(1000); }
"#;
    let Some(netlist) = board("restarts", sketch, "", ".tran 0 130m") else {
        return;
    };
    let text = run(&netlist).text("UART0").replace('\r', "");
    let kept = |l: &&str| {
        ["step", "end", "abort", "Rebooting"]
            .iter()
            .any(|w| l.starts_with(w))
    };
    let lines: Vec<&str> = text.lines().filter(kept).collect();
    let abort = lines.get(2).copied().unwrap_or_default();
    assert!(
        abort.starts_with("abort() was called at PC 0x400"),
        "{text}"
    );
    // Reasons 1, 3 and 4: power on, software, panic (ESP-IDF's esp_system.h).
    let expected = [
        "step 0 reason 1 data 5 ram 1111",
        "step 1 reason 3 data 5 ram 1112",
        abort,
        "Rebooting...",
        "step 2 reason 4 data 5 ram 1113",
        "step 3 reason 3 data 5 ram 1114",
        "end 8",
    ];
    assert_eq!(lines, expected);
}

/// From an empty EN capacitor (10 kΩ and 1 µF), the chip starts when EN reaches 0.75 VDD,
/// 10 ms · ln 4 later than from a charged one; with BOOT held it then waits for an upload
/// and says so.
#[test]
fn the_board_s_buttons_do_what_they_do() {
    let sketch = r#"
void setup() { pinMode(18, OUTPUT); digitalWrite(18, HIGH); }
void loop() { delay(1000); }
"#;
    let mut starts = Vec::new();
    for tran in [".tran 0 40m", ".tran 0 40m uic"] {
        let Some(netlist) = board("buttons", sketch, "", tran) else {
            return;
        };
        let up = run(&netlist).edges("V(d18)", 0.0);
        assert_eq!(up.len(), 1, "{up:?}");
        starts.push(up[0].0);
    }
    let later = starts[1] - starts[0];
    assert!((later - 10e-3 * 4f64.ln()).abs() < 50e-6, "{starts:?}");
    let netlist = board("buttons", sketch, "boot=1", ".tran 0 40m").unwrap();
    let ran = run(&netlist);
    assert!(ran.edges("V(d18)", 0.0).is_empty());
    let said = ran
        .warnings
        .iter()
        .any(|w| w.contains("GPIO0 was low at the reset's end"));
    assert!(said, "{:?}", ran.warnings);
}

/// A board of another chip, and files that are not a program.
#[test]
fn a_wrong_firmware_is_refused_at_its_line() {
    let line = |firmware: &str| {
        format!("esp32\nX1 {PINS} esp32_devkit_v1 firmware=\"{firmware}\"\n.tran 0 1m\n")
    };
    let e = parse("none", "", &line("missing.ino")).unwrap_err();
    assert_eq!(e.line, 2);
    assert!(
        e.message
            .starts_with("cannot find the firmware `missing.ino`"),
        "{e}"
    );
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("esp32/none");
    std::fs::write(dir.join("short.bin"), [0; 64]).unwrap();
    let e = parse("none", "", &line("short.bin")).unwrap_err();
    assert!(
        e.message.contains("no application in its partition table"),
        "{e}"
    );
    std::fs::write(dir.join("a.hex"), "").unwrap();
    let e = parse("none", "", &line("a.hex")).unwrap_err();
    assert!(e.message.contains("must be an Arduino sketch"), "{e}");
}
