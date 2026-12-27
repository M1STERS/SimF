//! `simf build` and `simf run` with arduino-cli itself: the `.hex` written beside each
//! source (or where `-o` says), and the note and warnings of a run. Each test says it
//! was skipped when arduino-cli is not installed, unless SIMF_REQUIRE_ARDUINO_CLI is set
//! (as `cargo xtask test-arduino` sets it), where it fails instead.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;

use simf_netlist::arduino::Lookup;

/// One `simf` that compiles at a time: arduino-cli fails now and then when several
/// compile at once.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn installed(test: &str) -> bool {
    match Lookup::system(None).find() {
        Ok(_) => true,
        Err(e) if std::env::var_os("SIMF_REQUIRE_ARDUINO_CLI").is_some() => {
            panic!("{test}: SIMF_REQUIRE_ARDUINO_CLI is set, but {e}")
        }
        Err(_) => {
            eprintln!("skipped {test}: arduino-cli is not installed");
            false
        }
    }
}

fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-cli-arduino-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// `simf` with `args`, in `dir`, with its cache there.
fn simf(dir: &Path, args: &[&str]) -> Output {
    simf_in(dir, &dir.join("cache"), args)
}

/// `simf` with `args`, in `dir`, with its cache in `cache`.
fn simf_in(dir: &Path, cache: &Path, args: &[&str]) -> Output {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    Command::new(env!("CARGO_BIN_EXE_simf"))
        // Never the models of whoever runs the tests.
        .env(
            "SIMF_MODELS_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/no-models"),
        )
        .args(args)
        .current_dir(dir)
        .env("SIMF_CACHE_DIR", cache)
        .output()
        .expect("simf runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The `.hex` files arduino-cli wrote in the cache of `dir`.
fn cached_hexes(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir.join("cache/arduino")).unwrap() {
        let build = entry.unwrap().path().join("build");
        for file in std::fs::read_dir(&build).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.ends_with(".hex") && !name.contains("with_bootloader") {
                found.push(path);
            }
        }
    }
    found
}

const BLINK: &str = "void setup() { pinMode(13, OUTPUT); }\nvoid loop() { digitalWrite(13, HIGH); delayMicroseconds(100); digitalWrite(13, LOW); delayMicroseconds(100); }\n";

/// An ATmega328P's `X` line, its I/O pins on nodes of their names after `prefix`.
fn x_line(name: &str, prefix: &str, parameters: &str) -> String {
    const PINS: [&str; 28] = [
        "pc6", "pd0", "pd1", "pd2", "pd3", "pd4", "vcc", "0", "pb6", "pb7", "pd5", "pd6", "pd7",
        "pb0", "pb1", "pb2", "pb3", "pb4", "pb5", "vcc", "aref", "0", "pc0", "pc1", "pc2", "pc3",
        "pc4", "pc5",
    ];
    let nodes: Vec<String> = PINS
        .iter()
        .map(|p| match *p {
            "vcc" | "0" => p.to_string(),
            _ => format!("{prefix}{p}"),
        })
        .collect();
    format!("{name} {} atmega328p {parameters}\n", nodes.join(" "))
}

fn chip_netlist(parameters: &str) -> String {
    format!(
        "t\nVCC vcc 0 5\n{}R5 pb5 0 10k\n.tran 0 100u\n",
        x_line("X1", "", parameters)
    )
}

#[test]
fn build_writes_each_firmwares_hex_beside_its_source() {
    if !installed("build_writes_each_firmwares_hex_beside_its_source") {
        return;
    }
    let dir = folder("build-netlist");
    write(&dir, "blink/blink.ino", BLINK);
    write(&dir, "main.cir", &chip_netlist("firmware=blink lfuse=0xC0"));
    let out = simf(&dir, &["build", "main.cir"]);
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(out.status.success(), "{stderr}");
    // The firmware as the netlist names it.
    assert!(
        stderr.contains("note: X1: compiled `blink` for arduino:avr:uno"),
        "{stderr}"
    );
    let written = dir.join("blink").join("blink.hex");
    assert!(stdout.contains("wrote "), "{stdout}");
    assert!(stdout.trim_end().ends_with("blink.hex"), "{stdout}");
    // The very program the run loads: arduino-cli's, copied.
    let cached = cached_hexes(&dir);
    assert_eq!(cached.len(), 1, "{cached:?}");
    assert_eq!(
        std::fs::read(&written).unwrap(),
        std::fs::read(&cached[0]).unwrap()
    );
    // -o, with one firmware.
    let out = simf(&dir, &["build", "main.cir", "-o", "uno.hex"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        std::fs::read(dir.join("uno.hex")).unwrap(),
        std::fs::read(&written).unwrap()
    );
}

#[test]
fn build_writes_a_firmware_two_chips_share_once_and_o_takes_one_firmware() {
    if !installed("build_writes_a_firmware_two_chips_share_once_and_o_takes_one_firmware") {
        return;
    }
    let dir = folder("build-two");
    write(&dir, "blink/blink.ino", BLINK);
    write(&dir, "motor.cpp", &format!("#include <Arduino.h>\n{BLINK}"));
    let shared = format!(
        "t\nVCC vcc 0 5\n{}{}.tran 0 1u\n",
        x_line("X1", "a_", "firmware=blink lfuse=0xC0"),
        x_line("X2", "b_", "firmware=blink lfuse=0xC0")
    );
    write(&dir, "shared.cir", &shared);
    let out = simf(&dir, &["build", "shared.cir", "-o", "one.hex"]);
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(stdout.matches("wrote ").count(), 1, "{stdout}");
    let two = format!(
        "t\nVCC vcc 0 5\n{}{}.tran 0 1u\n",
        x_line("X1", "a_", "firmware=blink lfuse=0xC0"),
        x_line("X2", "b_", "firmware=motor.cpp lfuse=0xC0")
    );
    write(&dir, "two.cir", &two);
    let out = simf(&dir, &["build", "two.cir", "-o", "both.hex"]);
    let stderr = text(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("-o names one file, but the netlist has 2 firmwares to build"),
        "{stderr}"
    );
    let out = simf(&dir, &["build", "two.cir"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(dir.join("blink/blink.hex").is_file() && dir.join("motor.hex").is_file());
}

#[test]
fn build_tells_firmwares_apart_by_their_build_not_their_name() {
    if !installed("build_tells_firmwares_apart_by_their_build_not_their_name") {
        return;
    }
    let dir = folder("build-boards");
    write(&dir, "blink/blink.ino", BLINK);
    // One sketch named two ways is one firmware: written once, and -o takes it.
    let same = format!(
        "t\nVCC vcc 0 5\n{}{}.tran 0 1u\n",
        x_line("X1", "a_", "firmware=blink lfuse=0xC0"),
        x_line("X2", "b_", "firmware=blink/blink.ino lfuse=0xC0")
    );
    write(&dir, "same.cir", &same);
    let out = simf(&dir, &["build", "same.cir", "-o", "one.hex"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout).matches("wrote ").count(), 1);
    // One sketch for two boards gives two programs, which cannot both be blink.hex.
    let boards = format!(
        "t\nVCC vcc 0 5\n{}{}.tran 0 1u\n",
        x_line("X1", "a_", "firmware=blink lfuse=0xC0"),
        x_line(
            "X2",
            "b_",
            "firmware=blink board=\"arduino:avr:pro:cpu=8MHzatmega328\" clock=8Meg lfuse=0xC0"
        )
    );
    write(&dir, "boards.cir", &boards);
    let out = simf(&dir, &["build", "boards.cir"]);
    let stderr = text(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(
        stderr.contains(
            "is compiled for two boards (arduino:avr:uno and arduino:avr:pro:cpu=8MHzatmega328)"
        ),
        "{stderr}"
    );
    let out = simf(&dir, &["build", "boards.cir", "-o", "both.hex"]);
    assert!(
        text(&out.stderr).contains("-o names one file, but the netlist has 2 firmwares"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn build_in_a_sketch_folder_writes_its_hex_there() {
    if !installed("build_in_a_sketch_folder_writes_its_hex_there") {
        return;
    }
    let dir = folder("build-dot");
    write(&dir, "blink/blink.ino", BLINK);
    let out = simf_in(&dir.join("blink"), &dir.join("cache"), &["build", "."]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        dir.join("blink/blink.hex").is_file(),
        "{}",
        text(&out.stdout)
    );
    assert!(!dir.join("blink/.hex").exists());
}

#[test]
fn build_compiles_a_source_given_directly() {
    if !installed("build_compiles_a_source_given_directly") {
        return;
    }
    let dir = folder("build-source");
    write(&dir, "motor.cpp", &format!("#include <Arduino.h>\n{BLINK}"));
    let out = simf(&dir, &["build", "motor.cpp"]);
    let stderr = text(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains("note: compiled `motor.cpp` for arduino:avr:uno (Arduino UNO, atmega328p at 16 MHz) with arduino-cli "),
        "{stderr}"
    );
    let hex = std::fs::read_to_string(dir.join("motor.hex")).unwrap();
    assert!(hex.trim_end().ends_with(":00000001FF"), "{hex}");
    let out = simf(&dir, &["build", "motor.cpp", "-o", "other.hex"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(dir.join("other.hex").is_file());
}

#[test]
fn run_prints_what_compiled_the_firmware_and_no_warning_for_a_blink() {
    if !installed("run_prints_what_compiled_the_firmware_and_no_warning_for_a_blink") {
        return;
    }
    let dir = folder("run");
    write(&dir, "blink/blink.ino", BLINK);
    write(&dir, "main.cir", &chip_netlist("firmware=blink lfuse=0xC0"));
    let out = simf(&dir, &["run", "-q", "main.cir"]);
    let stderr = text(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("note: X1: compiled `"), "{stderr}");
    // The core's init() sets up the three timers and the ADC, which SimF models (the
    // ADC since 7g1): no warning.
    assert!(!stderr.contains("warning:"), "{stderr}");
}

/// A sketch turns a motor through the L298N board, its speed by a PWM on ENA, and points an
/// SG90 with Timer 1's pulses: the parts obey a real program's pins.
#[test]
fn a_sketch_drives_a_motor_and_a_servo() {
    if !installed("a_sketch_drives_a_motor_and_a_servo") {
        return;
    }
    let dir = folder("motors");
    // Timer 1 counts 0.5 µs up to 20 ms, and pin 9 is high for the first OCR1A of them.
    write(
        &dir,
        "drive/drive.ino",
        "void setup() {\n  pinMode(7, OUTPUT); pinMode(8, OUTPUT); pinMode(9, OUTPUT);\n  \
         digitalWrite(8, HIGH);\n  analogWrite(5, 191);\n  \
         TCCR1A = _BV(COM1A1) | _BV(WGM11);\n  TCCR1B = _BV(WGM13) | _BV(WGM12) | _BV(CS11);\n  \
         ICR1 = 39999;\n  OCR1A = 4000;\n}\nvoid loop() {}\n",
    );
    write(
        &dir,
        "drive.cir",
        "drive\nVB vs 0 7.4\n\
         XU d0 d1 d2 d3 d4 ena d6 in1 in2 pulse d10 d11 d12 d13 a0 a1 a2 a3 a4 a5 v5 0 aref reset arduino_uno firmware=drive/drive.ino\n\
         XD vs 0 b5 ena in1 in2 0 0 enb o1 o2 o3 o4 l298n_module\n\
         XM o1 o2 dc_motor\nXS pulse v5 0 sg90\n.save V(xm:speed) V(xs:angle)\n.tran 0 0.45\n",
    );
    let out = simf(&dir, &["run", "-q", "drive.cir", "--csv", "out.csv"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let csv = std::fs::read_to_string(dir.join("out.csv")).unwrap();
    let names: Vec<String> = csv
        .lines()
        .next()
        .unwrap()
        .split(',')
        .map(str::to_lowercase)
        .collect();
    let last: Vec<f64> = csv
        .lines()
        .last()
        .unwrap()
        .split(',')
        .map(|v| v.parse().unwrap())
        .collect();
    let value = |name: &str| last[names.iter().position(|n| n == name).expect(name)];
    // 2000 µs of 500 to 2400.
    let angle = 180.0 * 1500.0 / 1900.0;
    assert!((value("v(xs:angle)") - angle).abs() < 0.2, "{last:?}");
    // IN2 is the high one, so it turns back. ENA is high 0.766 ms of each 1.02 ms. Then the
    // current rises to (5.69 V − E) / 3.75 Ω (7.4 V less the bridge's drops at 0.2 A) with
    // L/R = 0.4 ms; after it, it falls in some 40 µs through the diodes. Its mean must be
    // what the friction takes, 0.156 A, so E = 4.34 V: 205 turns a minute.
    let rpm = value("v(xm:speed)");
    assert!((rpm + 205.0).abs() < 0.03 * 205.0, "{rpm}");
}

/// A sketch measures the distance as every HC-SR04 sketch does, with `pulseIn`, and steps a
/// 28BYJ-48 through its board by as many half steps as centimetres.
#[test]
fn a_sketch_measures_a_distance_and_steps_a_motor() {
    if !installed("a_sketch_measures_a_distance_and_steps_a_motor") {
        return;
    }
    let dir = folder("distance");
    write(
        &dir,
        "far/far.ino",
        "const byte PHASES[8] = {1, 3, 2, 6, 4, 12, 8, 9};\nvoid setup() {\n  \
         for (byte p = 8; p < 12; p++) pinMode(p, OUTPUT);\n  pinMode(2, OUTPUT);\n  \
         digitalWrite(8, HIGH);\n  digitalWrite(2, HIGH);\n  delayMicroseconds(10);\n  \
         digitalWrite(2, LOW);\n  int cm = (pulseIn(3, HIGH) + 29) / 58;\n  \
         for (int k = 1; k <= cm; k++) {\n    \
         for (byte p = 0; p < 4; p++) digitalWrite(8 + p, bitRead(PHASES[k % 8], p));\n    \
         delay(3);\n  }\n}\nvoid loop() {}\n",
    );
    write(
        &dir,
        "far.cir",
        "far\n\
         XU d0 d1 trig echo d4 d5 d6 d7 in1 in2 in3 in4 d12 d13 a0 a1 a2 a3 a4 a5 v5 0 aref reset arduino_uno firmware=far/far.ino\n\
         XE v5 trig echo 0 hc_sr04 distance=40\n\
         XD in1 in2 in3 in4 v5 0 a b c d com uln2003_module\nXM a b c d com stepper_28byj48\n\
         .save V(xm:angle)\n.tran 0 0.25\n",
    );
    let out = simf(&dir, &["run", "-q", "far.cir", "--csv", "out.csv"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let csv = std::fs::read_to_string(dir.join("out.csv")).unwrap();
    let angle: f64 = csv
        .lines()
        .last()
        .unwrap()
        .split(',')
        .next_back()
        .unwrap()
        .parse()
        .unwrap();
    // 40 cm are 2 332 µs at 343 m/s: 40 of the 58 µs the sketch counts.
    let steps = angle / (5.625 / 64.0);
    assert!((steps - 40.0).abs() < 0.7, "{steps} half steps");
}

/// A sketch writes on a display by I2C with Arduino's own Wire library, and finds it by its
/// acknowledge.
#[test]
fn a_sketch_writes_on_a_display_by_i2c() {
    if !installed("a_sketch_writes_on_a_display_by_i2c") {
        return;
    }
    let dir = folder("display");
    write(
        &dir,
        "say/say.ino",
        "#include <Wire.h>\nbyte found = 0;\nvoid half(byte rs, byte b) {\n  \
         byte out = (b & 0xF0) | 8 | rs;\n  Wire.beginTransmission(found);\n  \
         Wire.write(out | 4);\n  Wire.write(out);\n  Wire.endTransmission();\n}\n\
         void send(byte rs, byte b) { half(rs, b); half(rs, b << 4); delayMicroseconds(40); }\n\
         void setup() {\n  Wire.begin();\n  \
         for (byte a = 0x20; a < 0x28; a++) {\n    Wire.beginTransmission(a);\n    \
         if (Wire.endTransmission() == 0) found = a;\n  }\n  \
         for (byte k = 0; k < 3; k++) { half(0, 0x30); delay(5); }\n  half(0, 0x20);\n  \
         send(0, 0x28); send(0, 0x0C); send(0, 0x01); delay(2); send(0, 0x06);\n  \
         send(1, 'A' + (found & 7));\n  send(0, 0xC0);\n  \
         for (const char *t = \"by I2C\"; *t; t++) send(1, *t);\n}\nvoid loop() {}\n",
    );
    write(
        &dir,
        "say.cir",
        "say\n\
         XU d0 d1 d2 d3 d4 d5 d6 d7 d8 d9 d10 d11 d12 d13 a0 a1 a2 a3 sda scl v5 0 aref reset arduino_uno firmware=say/say.ino\n\
         XD 0 v5 sda scl lcd_16x2_i2c address=x25\n.save V(sda)\n.tran 0 0.15\n",
    );
    let out = simf(&dir, &["run", "-q", "--events", "say.cir"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    // Found at 0x25: an F.
    let told = text(&out.stdout);
    assert!(told.contains("shows \"F\" / \"by I2C\""), "{told}");
    assert!(!text(&out.stderr).contains("busy"), "{}", text(&out.stderr));
}
