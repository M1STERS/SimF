//! Firmware from source code, compiled by arduino-cli itself: a sketch, a sketch folder
//! with a tab, a lone `.cpp`, one with its own `main()`, a `.ino` beside the netlist, a
//! compile error, a board whose F_CPU is not the chip's clock, paths with spaces, and a
//! sketch timed by delay() and driving analogWrite() on the three timers; then sketches
//! of each peripheral: the serial interfaces, the ADC and the comparator, the EEPROM
//! (with an `eeprom` file) and the watchdog.
//!
//! Each test says it was skipped when arduino-cli is not installed, unless the variable
//! SIMF_REQUIRE_ARDUINO_CLI is set (as `cargo xtask test-arduino` sets it), where it
//! fails instead. The sketches are ours, written into a fresh folder by each test.

use std::path::{Path, PathBuf};

use simf_core::Dataset;
use simf_netlist::arduino::{Lookup, Settings};
use simf_netlist::{Netlist, ParseError, ParseOptions, parse_file_with, simulate};

/// Whether arduino-cli is installed; if not, the test says it was skipped (or, with
/// SIMF_REQUIRE_ARDUINO_CLI set, fails).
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

/// A fresh folder for test `name`, whose name has a space in it.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf arduino {name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes `files` (relative to `dir`) and `main.cir`, and parses it, compiling into a
/// cache in `dir`.
fn parse(dir: &Path, files: &[(&str, &str)], main: &str) -> Result<Netlist, ParseError> {
    for (file, text) in files {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    std::fs::write(dir.join("main.cir"), main).unwrap();
    let options = ParseOptions {
        firmware: Settings {
            cache: Some(dir.join("cache")),
            ..Settings::default()
        },
        ..ParseOptions::default()
    };
    parse_file_with(dir.join("main.cir"), &options)
}

/// A netlist with an ATmega328P (its I/O pins on nodes of their names, 5 V) running
/// `parameters`, a 10 kΩ load on PB4 and PB5, and a transient to `tstop`. The external
/// clock's start-up (`lfuse=0xC0`) is 20 cycles, so the program starts at once.
fn chip_netlist(parameters: &str, tstop: &str) -> String {
    const PINS: [&str; 28] = [
        "pc6", "pd0", "pd1", "pd2", "pd3", "pd4", "vcc", "0", "pb6", "pb7", "pd5", "pd6", "pd7",
        "pb0", "pb1", "pb2", "pb3", "pb4", "pb5", "vcc", "aref", "0", "pc0", "pc1", "pc2", "pc3",
        "pc4", "pc5",
    ];
    format!(
        "arduino\nVCC vcc 0 5\nX1 {} atmega328p {parameters}\nR4 pb4 0 10k\nR5 pb5 0 10k\n\
         .tran 0 {tstop}\n",
        PINS.join(" ")
    )
}

fn run(netlist: &Netlist) -> (Dataset, Vec<String>) {
    let mut simulation = simulate(netlist).unwrap_or_else(|e| panic!("{e}"));
    let dataset = simulation.runs.remove(0).datasets.remove(0);
    (dataset, simulation.warnings)
}

/// The times at which `name` rises through 2.5 V.
fn rising(ds: &Dataset, name: &str) -> Vec<f64> {
    let t = &ds.axis.as_ref().unwrap().values;
    let v = &ds.signal(name).unwrap().values;
    (1..t.len())
        .filter(|&k| v[k - 1] < 2.5 && v[k] >= 2.5)
        .map(|k| t[k])
        .collect()
}

/// Asserts that `name` toggles with a steady period between `low` and `high` seconds, at
/// least `count` times. The program's loop takes the same cycles every time, but the
/// core's init() turns on Timer0's overflow interrupt (for millis()), every 1024
/// cycles: a period holds one handler more than the shortest, or none (each within a
/// nanosecond).
fn steady(ds: &Dataset, name: &str, low: f64, high: f64, count: usize) {
    let edges = rising(ds, name);
    assert!(edges.len() > count, "{name}: {edges:?}");
    let periods: Vec<f64> = edges.windows(2).map(|w| w[1] - w[0]).collect();
    let shortest = periods.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(
        (low..high).contains(&shortest),
        "{name}: period {shortest} s"
    );
    let longer: Vec<f64> = periods
        .iter()
        .copied()
        .filter(|p| p - shortest > 1e-9)
        .collect();
    for p in &longer {
        // TIMER0_OVF's handler in the core (wiring.c) takes a few microseconds.
        assert!(
            (p - longer[0]).abs() < 1e-9 && p - shortest < 10e-6,
            "{name}: periods {periods:?}"
        );
    }
}

const BLINK: &str = "\
// Blinks the Uno's LED (pin 13, PB5) every 500 us, timed by a cycle-counted delay.
void setup() {
  pinMode(13, OUTPUT);
}

void loop() {
  digitalWrite(13, HIGH);
  delayMicroseconds(500);
  digitalWrite(13, LOW);
  delayMicroseconds(500);
}
";

#[test]
fn a_blink_sketch_toggles_pb5_with_no_warning() {
    if !installed("a_blink_sketch_toggles_pb5_with_no_warning") {
        return;
    }
    let dir = folder("blink");
    let n = parse(
        &dir,
        &[("blink/blink.ino", BLINK)],
        &chip_netlist("firmware=blink lfuse=0xC0", "6m"),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let [note] = n.notes() else {
        panic!("{:?}", n.notes());
    };
    assert!(
        note.starts_with("X1: compiled `")
            && note.contains(
                "for arduino:avr:uno (Arduino UNO, atmega328p at 16 MHz) with arduino-cli "
            ),
        "{note}"
    );
    let (ds, warnings) = run(&n);
    // 500 µs twice, and digitalWrite's few microseconds.
    steady(&ds, "V(pb5)", 1.0e-3, 1.03e-3, 4);
    // The core's init() sets up the three timers and the ADC, before setup(): SimF
    // models them all (the ADC since 7g1), so nothing is warned of.
    assert_eq!(warnings, Vec::<String>::new());
}

/// The times at which `name` falls through 2.5 V.
fn falling(ds: &Dataset, name: &str) -> Vec<f64> {
    let t = &ds.axis.as_ref().unwrap().values;
    let v = &ds.signal(name).unwrap().values;
    (1..t.len())
        .filter(|&k| v[k - 1] >= 2.5 && v[k] < 2.5)
        .map(|k| t[k])
        .collect()
}

const TIMED: &str = "\
// delay() counts Timer0's overflows; analogWrite() drives OC0A (pin 6, PD6), OC2B
// (pin 3, PD3), OC1A (pin 9, PB1) and OC1B (pin 10, PB2).
void setup() {
  pinMode(13, OUTPUT);
  analogWrite(6, 64);
  analogWrite(3, 64);
  analogWrite(9, 64);
  analogWrite(10, 191);
}

void loop() {
  digitalWrite(13, HIGH);
  delay(1);
  digitalWrite(13, LOW);
  delay(1);
}
";

#[test]
fn delay_and_analog_write_run_on_the_three_timers() {
    if !installed("delay_and_analog_write_run_on_the_three_timers") {
        return;
    }
    let dir = folder("timed");
    let n = parse(
        &dir,
        &[("timed/timed.ino", TIMED)],
        &chip_netlist("firmware=timed lfuse=0xC0", "9m"),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    // delay(1) waits until micros(), counted from TOV0 every 1024 cycles, has moved by
    // 1000 µs: a period of two delays and two digitalWrites. Each delay ends at the first
    // pass of its loop after that, and micros() moves in steps of 4 µs, so how late
    // depends on where the loop stands against Timer0 (the setup() before it moves that).
    let blinks = rising(&ds, "V(pb5)");
    assert!(blinks.len() >= 3, "{blinks:?}");
    for w in blinks.windows(2) {
        assert!((2.0e-3..2.03e-3).contains(&(w[1] - w[0])), "{blinks:?}");
    }
    // PD6: Timer0's fast PWM at N = 64 (the core's init()), f = 16 MHz / (64·256) =
    // 976.5625 Hz, high for (OCR0A + 1)·64 cycles = 260 µs.
    let (up, down) = (rising(&ds, "V(pd6)"), falling(&ds, "V(pd6)"));
    assert!(up.len() >= 5, "{up:?}");
    for w in up.windows(2) {
        assert!((w[1] - w[0] - 1.024e-3).abs() < 1e-9, "{up:?}");
    }
    let high = down.iter().find(|&&t| t > up[0]).unwrap() - up[0];
    assert!((high - 260e-6).abs() < 1e-9, "{high}");
    // PD3: Timer2's phase-correct PWM at N = 64, f = 16 MHz / (64·510) = 490.196 Hz,
    // high for 2·OCR2B·64 cycles = 512 µs.
    let (up, down) = (rising(&ds, "V(pd3)"), falling(&ds, "V(pd3)"));
    assert!(up.len() >= 3, "{up:?}");
    for w in up.windows(2) {
        assert!((w[1] - w[0] - 2.04e-3).abs() < 1e-9, "{up:?}");
    }
    let high = down.iter().find(|&&t| t > up[0]).unwrap() - up[0];
    assert!((high - 512e-6).abs() < 1e-9, "{high}");
    // PB1 and PB2: Timer1's 8-bit phase-correct PWM (mode 1) at N = 64, the same
    // 490.196 Hz (f = 16 MHz / (2·64·255)), high for 2·OCR1x·64 cycles: 512 µs for 64,
    // 1528 µs for 191.
    for (node, wanted) in [("V(pb1)", 512e-6), ("V(pb2)", 1528e-6)] {
        let (up, down) = (rising(&ds, node), falling(&ds, node));
        assert!(up.len() >= 3, "{node}: {up:?}");
        for w in up.windows(2) {
            assert!((w[1] - w[0] - 2.04e-3).abs() < 1e-9, "{node}: {up:?}");
        }
        let high = down.iter().find(|&&t| t > up[0]).unwrap() - up[0];
        assert!((high - wanted).abs() < 1e-9, "{node}: {high}");
    }
    // No warning for the timers SimF models.
    assert!(
        !warnings.iter().any(|w| w.contains("Timer/Counter")),
        "{warnings:#?}"
    );
}

/// The average of `name` over [a, b], the samples joined by straight lines.
fn average(ds: &Dataset, name: &str, a: f64, b: f64) -> f64 {
    let t = &ds.axis.as_ref().unwrap().values;
    let v = &ds.signal(name).unwrap().values;
    let at = |x: f64| {
        let k = t.partition_point(|&s| s <= x).clamp(1, t.len() - 1);
        v[k - 1] + (x - t[k - 1]) * (v[k] - v[k - 1]) / (t[k] - t[k - 1])
    };
    let mut points = vec![(a, at(a))];
    points.extend(
        (0..t.len())
            .filter(|&k| t[k] > a && t[k] < b)
            .map(|k| (t[k], v[k])),
    );
    points.push((b, at(b)));
    let area: f64 = points
        .windows(2)
        .map(|w| (w[1].0 - w[0].0) * (w[0].1 + w[1].1) / 2.0)
        .sum();
    area / (b - a)
}

const SIX: &str = "\
// analogWrite() on the six PWM pins: OC0A and OC0B (pins 6 and 5) in Timer0's fast PWM,
// OC1A and OC1B (9, 10) and OC2A and OC2B (11, 3) in phase-correct PWM.
void setup() {
  analogWrite(3, 30);
  analogWrite(5, 50);
  analogWrite(6, 200);
  analogWrite(9, 100);
  analogWrite(10, 150);
  analogWrite(11, 220);
}

void loop() {}
";

#[test]
fn analog_write_on_the_six_pwm_pins_averages_to_its_duty_through_rc_filters() {
    if !installed("analog_write_on_the_six_pwm_pins_averages_to_its_duty_through_rc_filters") {
        return;
    }
    // Pin, its node, the value written, whether its timer is in fast PWM (Timer0) or
    // phase-correct PWM (Timer1 and Timer2, the core's init()), and its period.
    let pins = [
        ("pd3", 30, false, 2.04e-3_f64),
        ("pd5", 50, true, 1.024e-3),
        ("pd6", 200, true, 1.024e-3),
        ("pb1", 100, false, 2.04e-3),
        ("pb2", 150, false, 2.04e-3),
        ("pb3", 220, false, 2.04e-3),
    ];
    let filters: String = pins
        .iter()
        .map(|(pin, ..)| format!("R{pin} {pin} f{pin} 1k\nC{pin} f{pin} 0 1u\n"))
        .collect();
    let main =
        chip_netlist("firmware=six lfuse=0xC0", "21m").replace(".tran", &format!("{filters}.tran"));
    let dir = folder("six");
    let n = parse(&dir, &[("six/six.ino", SIX)], &main).unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    // Each pin drives its filter from VCC through 1 kΩ + rhigh while high, and from
    // ground through 1 kΩ + rlow while low. In steady state no average current flows
    // into the capacitor: D·(V − a)/Rh = (1 − D)·b/Rl, with a and b the capacitor's
    // averages in the high and low parts of a period, so its average m = D·a + (1 − D)·b
    // is D·V − ε·(1 − D)·b with ε = Rh/Rl − 1: m = D·V/(1 + ε·(1 − D)), taking b ≈ m.
    // The 1 kΩ·1 µF filters (τ ≈ 1.03 ms) settle in 12 ms to within e^-11 of it. The
    // tolerance: what b ≈ m leaves (ε·the ripple, under 0.1 mV) and the solver's error
    // on a whole period's average, within 1 mV.
    let vcc = 5.0;
    let pin = simf_avr::electrical::io_pins(vcc);
    let epsilon = (1e3 + pin.rhigh) / (1e3 + pin.rlow) - 1.0;
    for (node, value, fast, period) in pins {
        let duty = if fast {
            (value as f64 + 1.0) / 256.0
        } else {
            value as f64 / 255.0
        };
        let wanted = duty * vcc / (1.0 + epsilon * (1.0 - duty));
        let start = 12e-3;
        let periods = (8e-3 / period).floor();
        let got = average(&ds, &format!("V(f{node})"), start, start + periods * period);
        assert!(
            (got - wanted).abs() < 1e-3,
            "{node}: average {got} V, wanted {wanted} V (duty {duty})"
        );
    }
}

const MILLIS: &str = "\
// Toggles pin 12 (PB4) each time millis() passes a multiple of 100, and pin 13 (PB5)
// each time micros() passes a multiple of 100 000.
unsigned long nextMillis = 100;
unsigned long nextMicros = 100000;
bool a = false;
bool b = false;

void setup() {
  pinMode(12, OUTPUT);
  pinMode(13, OUTPUT);
}

void loop() {
  if (millis() >= nextMillis) {
    nextMillis += 100;
    a = !a;
    digitalWrite(12, a);
  }
  if (micros() >= nextMicros) {
    nextMicros += 100000;
    b = !b;
    digitalWrite(13, b);
  }
}
";

/// The times at which `name` crosses 2.5 V either way.
fn toggles(ds: &Dataset, name: &str) -> Vec<f64> {
    let mut all = [rising(ds, name), falling(ds, name)].concat();
    all.sort_by(f64::total_cmp);
    all
}

#[test]
fn millis_and_micros_follow_timer0s_overflows_for_a_second() {
    if !installed("millis_and_micros_follow_timer0s_overflows_for_a_second") {
        return;
    }
    let dir = folder("millis");
    let n = parse(
        &dir,
        &[("millis/millis.ino", MILLIS)],
        &chip_netlist("firmware=millis lfuse=0xC0", "1.01"),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    let (by_millis, by_micros) = (toggles(&ds, "V(pb4)"), toggles(&ds, "V(pb5)"));
    assert_eq!((by_millis.len(), by_micros.len()), (10, 10));
    // micros() is (overflows·256 + TCNT0)·4 µs: it reaches 100 000·k when Timer0, at
    // 4 µs a count, has counted 25 000·k from where init() started it, at `zero`. The
    // loop sees it within its own latency (a pass, a digitalWrite: `late`).
    let late = 25e-6;
    let zero = by_micros[0] - 0.1;
    for (k, t) in by_micros.iter().enumerate() {
        let from = t - 0.1 * (k + 1) as f64 - zero;
        assert!(
            (0.0..late).contains(&from.abs()),
            "micros {k}: {by_micros:?}"
        );
    }
    // millis() moves only in TIMER0_OVF, every 1024 µs: by MILLIS_INC (1) and, when the
    // fraction (FRACT_INC = 3 a time) reaches FRACT_MAX (125), by one more (wiring.c,
    // 16 MHz). After n overflows it is n + floor(3n/125); the toggle k comes at the first
    // overflow where that reaches 100·k, plus the handler and the loop.
    for (k, t) in by_millis.iter().enumerate() {
        let n = (1u64..)
            .find(|n| n + 3 * n / 125 >= 100 * (k as u64 + 1))
            .unwrap();
        let overflow = zero + n as f64 * 1.024e-3;
        let after = t - overflow;
        assert!(
            (-late..2.0 * late).contains(&after),
            "millis {k}: {after} s after overflow {n}: {by_millis:?}"
        );
    }
}

const ASYNC: &str = "\
// Timer2 clocked by the 32.768 kHz crystal on TOSC1/TOSC2 (the datasheet's procedure,
// §18.9), its overflow interrupt toggling pin 13 (PB5) every 256 crystal periods. The
// main loop sleeps in Idle; Timer0's millis interrupt is off, so only Timer2 wakes it.
#include <avr/sleep.h>

ISR(TIMER2_OVF_vect) {
  PINB = _BV(PINB5);
}

void setup() {
  pinMode(13, OUTPUT);
  TIMSK0 = 0;
  TIMSK2 = 0;
  TCCR2B = 0;
  ASSR = _BV(AS2);
  TCNT2 = 0;
  TCCR2A = 0;
  TCCR2B = _BV(CS20);
  while (ASSR & (_BV(TCN2UB) | _BV(TCR2AUB) | _BV(TCR2BUB))) {}
  TIFR2 = 0xff;
  TIMSK2 = _BV(TOIE2);
  set_sleep_mode(SLEEP_MODE_IDLE);
}

void loop() {
  sleep_mode();
}
";

#[test]
fn timer2_runs_from_its_watch_crystal_in_a_sketch() {
    if !installed("timer2_runs_from_its_watch_crystal_in_a_sketch") {
        return;
    }
    // An 8 MHz Pro: the calibrated RC oscillator (lfuse 0xC2, the shortest start-up),
    // without which Timer2 has no crystal.
    let dir = folder("async");
    let n = parse(
        &dir,
        &[("async/async.ino", ASYNC)],
        &chip_netlist(
            "firmware=async board=\"arduino:avr:pro:cpu=8MHzatmega328\" clock=8Meg lfuse=0xC2",
            "50m",
        ),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    // 256 periods of 32 768 Hz: 7.8125 ms, 125 000 ticks of 62.5 ns. Each toggle comes a
    // fixed time after its overflow (synchronized flag, Idle wake, the handler).
    let pb5 = toggles(&ds, "V(pb5)");
    assert!(pb5.len() >= 5, "{pb5:?}");
    for w in pb5.windows(2) {
        assert!((w[1] - w[0] - 7.8125e-3).abs() < 1e-9, "{pb5:?}");
    }
    // The datasheet's procedure changes AS2 with Timer2 stopped and no write pending:
    // no warning (the ADC the core's init() sets up is modeled since 7g1).
    assert_eq!(warnings, Vec::<String>::new());
}

#[test]
fn a_sketch_folder_compiles_with_its_tabs() {
    if !installed("a_sketch_folder_compiles_with_its_tabs") {
        return;
    }
    let dir = folder("tabs");
    let n = parse(
        &dir,
        &[
            (
                "blinker/blinker.ino",
                "#include \"toggle.h\"\nvoid setup() { pinMode(12, OUTPUT); }\nvoid loop() { toggle(12); delayMicroseconds(200); }\n",
            ),
            ("blinker/toggle.h", "void toggle(int pin);\n"),
            (
                "blinker/toggle.cpp",
                "#include <Arduino.h>\n#include \"toggle.h\"\nvoid toggle(int pin) { digitalWrite(pin, !digitalRead(pin)); }\n",
            ),
        ],
        &chip_netlist("firmware=blinker/blinker.ino lfuse=0xC0", "3m"),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    // Twice 200 µs, and the reads and writes.
    steady(&ds, "V(pb4)", 0.4e-3, 0.44e-3, 4);
}

#[test]
fn a_lone_cpp_is_compiled_with_the_core() {
    if !installed("a_lone_cpp_is_compiled_with_the_core") {
        return;
    }
    let dir = folder("lone cpp");
    let n = parse(
        &dir,
        &[(
            "motor.cpp",
            "#include <Arduino.h>\nvoid setup() { pinMode(13, OUTPUT); }\nvoid loop() {\n  digitalWrite(13, HIGH);\n  delayMicroseconds(100);\n  digitalWrite(13, LOW);\n  delayMicroseconds(100);\n}\n",
        )],
        &chip_netlist("firmware=motor.cpp lfuse=0xC0", "2m"),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    steady(&ds, "V(pb5)", 0.2e-3, 0.22e-3, 4);
}

#[test]
fn a_cpp_with_its_own_main_replaces_the_cores() {
    if !installed("a_cpp_with_its_own_main_replaces_the_cores") {
        return;
    }
    let dir = folder("bare");
    let n = parse(
        &dir,
        &[(
            "bare.cpp",
            "#include <avr/io.h>\n#include <util/delay.h>\nint main() {\n  DDRB |= 1 << 5;\n  for (;;) {\n    PINB = 1 << 5;\n    _delay_us(100);\n  }\n}\n",
        )],
        &chip_netlist("firmware=bare.cpp lfuse=0xC0", "2m"),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    // _delay_us(100) twice a period, and the loop's few cycles.
    steady(&ds, "V(pb5)", 0.2e-3, 0.201e-3, 4);
    // No init(): no timer is set up.
    assert!(
        !warnings.iter().any(|w| w.contains("the program")),
        "{warnings:#?}"
    );
}

#[test]
fn a_ino_beside_the_netlist_compiles_alone_with_the_headers_beside_it() {
    if !installed("a_ino_beside_the_netlist_compiles_alone_with_the_headers_beside_it") {
        return;
    }
    let dir = folder("loose ino");
    let n = parse(
        &dir,
        &[
            ("my pins.h", "#define LED 13\n"),
            (
                "led blink.ino",
                "#include \"my pins.h\"\nvoid setup() { pinMode(LED, OUTPUT); }\nvoid loop() { digitalWrite(LED, HIGH); delayMicroseconds(100); digitalWrite(LED, LOW); delayMicroseconds(100); }\n",
            ),
        ],
        &chip_netlist("firmware=\"led blink.ino\" lfuse=0xC0", "2m"),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    steady(&ds, "V(pb5)", 0.2e-3, 0.22e-3, 4);
}

#[test]
fn a_compile_error_names_our_file_and_its_line() {
    if !installed("a_compile_error_names_our_file_and_its_line") {
        return;
    }
    let dir = folder("error");
    let e = parse(
        &dir,
        &[(
            "broken.ino",
            "void setup() {\n  pinMode(13, OUTPUT)\n}\nvoid loop() {}\n",
        )],
        &chip_netlist("firmware=broken.ino lfuse=0xC0", "1m"),
    )
    .unwrap_err();
    assert_eq!((e.line, e.file.as_deref()), (3, None), "{e}");
    let line = format!(
        "{}:3:1: error: expected ';' before '}}' token",
        dir.join("broken.ino").display()
    );
    assert!(e.message.contains(&line), "{line}\nnot in\n{e}");
    assert!(
        e.message.contains("for arduino:avr:uno (arduino-cli "),
        "{e}"
    );
}

#[test]
fn a_board_compiled_for_another_clock_is_an_error() {
    if !installed("a_board_compiled_for_another_clock_is_an_error") {
        return;
    }
    let dir = folder("clock");
    let e = parse(
        &dir,
        &[("blink/blink.ino", BLINK)],
        &chip_netlist("firmware=blink clock=8Meg lfuse=0xC0", "1m"),
    )
    .unwrap_err();
    assert_eq!(e.line, 3, "{e}");
    assert!(
        e.message.contains(
            "is compiled for F_CPU = 16 MHz (the board arduino:avr:uno), but the chip runs at 8 MHz"
        ),
        "{e}"
    );
}

// --- The serial interfaces (7f) ---

/// The words of the events of `ds`, with their times.
fn events(ds: &Dataset) -> Vec<(f64, String)> {
    ds.events.iter().map(|e| (e.time, e.what.clone())).collect()
}

/// The words of `events` that contain `part`.
fn with<'a>(events: &'a [(f64, String)], part: &str) -> Vec<&'a str> {
    events
        .iter()
        .filter(|(_, w)| w.contains(part))
        .map(|(_, w)| w.as_str())
        .collect()
}

/// A netlist with an ATmega328P for each (prefix, parameters): its I/O pins on nodes
/// named prefix + pin, at 5 V; then `extra` and a transient to `tstop`.
fn chips_netlist(chips: &[(&str, &str)], extra: &str, tstop: &str) -> String {
    const PINS: [&str; 28] = [
        "pc6", "pd0", "pd1", "pd2", "pd3", "pd4", "vcc", "0", "pb6", "pb7", "pd5", "pd6", "pd7",
        "pb0", "pb1", "pb2", "pb3", "pb4", "pb5", "vcc", "aref", "0", "pc0", "pc1", "pc2", "pc3",
        "pc4", "pc5",
    ];
    let mut text = "arduino\nVCC vcc 0 5\n".to_string();
    for (k, (prefix, parameters)) in chips.iter().enumerate() {
        let nodes: Vec<String> = PINS
            .iter()
            .map(|&p| match p {
                "vcc" | "0" => p.to_string(),
                _ => format!("{prefix}{p}"),
            })
            .collect();
        text += &format!("X{} {} atmega328p {parameters}\n", k + 1, nodes.join(" "));
    }
    format!("{text}{extra}.tran 0 {tstop}\n")
}

const HELLO: &str = "\
// Prints hello at 115200 Bd.
void setup() {
  Serial.begin(115200);
  Serial.print(\"hello\");
}

void loop() {}
";

#[test]
fn a_sketch_prints_hello_on_usart0() {
    if !installed("a_sketch_prints_hello_on_usart0") {
        return;
    }
    let dir = folder("hello");
    let n = parse(
        &dir,
        &[("hello/hello.ino", HELLO)],
        &chip_netlist("firmware=hello lfuse=0xC0", "1m"),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    let all = events(&ds);
    assert_eq!(
        with(&all, "USART0"),
        [
            // 16 MHz / (8·17).
            "X1:chip USART0 sends at 117647 baud, 8N1",
            "X1:chip USART0 sent 0x68 'h'",
            "X1:chip USART0 sent 0x65 'e'",
            "X1:chip USART0 sent 0x6c 'l'",
            "X1:chip USART0 sent 0x6c 'l'",
            "X1:chip USART0 sent 0x6f 'o'",
        ]
    );
    // HardwareSerial at 115200 Bd: U2X0 and UBRR0 = 16, a bit of 8·17 cycles (8.5 µs).
    // From the first start bit (after TXD's rise at TXEN0), TXD's edges come a whole
    // number of bits apart, the frames one after the other.
    let t = &ds.axis.as_ref().unwrap().values;
    let v = &ds.signal("V(pd1)").unwrap().values;
    let edges: Vec<f64> = (1..t.len())
        .filter(|&k| (v[k - 1] - 2.5) * (v[k] - 2.5) < 0.0)
        .map(|k| t[k - 1] + (2.5 - v[k - 1]) * (t[k] - t[k - 1]) / (v[k] - v[k - 1]))
        .skip(1)
        .collect();
    assert!(edges.len() > 10, "{edges:?}");
    let bit = 8.5e-6;
    for w in edges.windows(2) {
        let bits = (w[1] - w[0]) / bit;
        assert!((bits - bits.round()).abs() < 0.02, "{} bits", bits);
    }
}

const ECHO: &str = "\
// Sends back every byte it receives, at 9600 Bd.
void setup() {
  Serial.begin(9600);
}

void loop() {
  if (Serial.available()) {
    Serial.write(Serial.read());
  }
}
";

#[test]
fn a_sketch_echoes_what_a_uart_source_types() {
    if !installed("a_sketch_echoes_what_a_uart_source_types") {
        return;
    }
    let dir = folder("echo");
    let mut main = chip_netlist("firmware=echo lfuse=0xC0", "5m");
    main = main.replace(
        ".tran",
        "VRX pd0 0 uart(\"hi\\n\" baud=9600 delay=200u)\n.tran",
    );
    let n = parse(&dir, &[("echo/echo.ino", ECHO)], &main).unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    let all = events(&ds);
    assert_eq!(
        with(&all, "received"),
        [
            "X1:chip USART0 received 0x68 'h'",
            "X1:chip USART0 received 0x69 'i'",
            "X1:chip USART0 received 0x0a '\\n'",
        ]
    );
    assert_eq!(
        with(&all, "sent"),
        [
            "X1:chip USART0 sent 0x68 'h'",
            "X1:chip USART0 sent 0x69 'i'",
            "X1:chip USART0 sent 0x0a '\\n'",
        ]
    );
}

const SPI_MASTER: &str = "\
// Selects the slave and sends it 0x3C, then 0x11, at 1 MHz (fosc/16).
#include <SPI.h>

void setup() {
  pinMode(SS, OUTPUT);
  digitalWrite(SS, HIGH);
  SPI.begin();
  SPI.beginTransaction(SPISettings(1000000, MSBFIRST, SPI_MODE0));
  digitalWrite(SS, LOW);
  SPI.transfer(0x3C);
  delayMicroseconds(20);
  SPI.transfer(0x11);
  digitalWrite(SS, HIGH);
  SPI.endTransaction();
}

void loop() {}
";

const SPI_SLAVE: &str = "\
// An SPI slave whose interrupt answers each byte with the byte plus one.
volatile byte last;

ISR(SPI_STC_vect) {
  last = SPDR;
  SPDR = last + 1;
}

void setup() {
  pinMode(MISO, OUTPUT);
  SPDR = 0xA5;
  SPCR = _BV(SPE) | _BV(SPIE);
}

void loop() {}
";

#[test]
fn an_spi_master_sketch_talks_to_a_slave_sketch() {
    if !installed("an_spi_master_sketch_talks_to_a_slave_sketch") {
        return;
    }
    let dir = folder("spi");
    let wires = "RMOSI a_pb3 b_pb3 100\nRMISO a_pb4 b_pb4 100\nRSCK a_pb5 b_pb5 100\n\
                 RSS a_pb2 b_pb2 100\n";
    let main = chips_netlist(
        &[
            ("a_", "firmware=master lfuse=0xC0"),
            ("b_", "firmware=slave lfuse=0xC0"),
        ],
        wires,
        "1m",
    );
    let n = parse(
        &dir,
        &[
            ("master/master.ino", SPI_MASTER),
            ("slave/slave.ino", SPI_SLAVE),
        ],
        &main,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    let all = events(&ds);
    assert_eq!(
        with(&all, "SPI"),
        [
            "X2:chip SPI slave sent 0xa5, received 0x3c",
            "X1:chip SPI master sent 0x3c, received 0xa5",
            "X2:chip SPI slave sent 0x3d, received 0x11",
            "X1:chip SPI master sent 0x11, received 0x3d",
        ]
    );
}

const WIRE_MASTER: &str = "\
// Writes 'x' to the slave at 0x08, then asks it for a byte.
#include <Wire.h>

void setup() {
  Wire.begin();
  Wire.beginTransmission(8);
  Wire.write('x');
  Wire.endTransmission();
  Wire.requestFrom(8, 1);
  while (Wire.available()) {
    Wire.read();
  }
}

void loop() {}
";

const WIRE_SLAVE: &str = "\
// A slave at 0x08: takes what it is written, answers a request with 'y'.
#include <Wire.h>

void receiveEvent(int count) {
  while (Wire.available()) {
    Wire.read();
  }
}

void requestEvent() {
  Wire.write('y');
}

void setup() {
  Wire.begin(8);
  Wire.onReceive(receiveEvent);
  Wire.onRequest(requestEvent);
}

void loop() {}
";

#[test]
fn a_wire_master_sketch_writes_to_and_reads_from_a_slave_sketch() {
    if !installed("a_wire_master_sketch_writes_to_and_reads_from_a_slave_sketch") {
        return;
    }
    let dir = folder("wire");
    // The bus: SDA and SCL joined, 4.7 kΩ pull-ups and 50 pF each.
    let bus = "RSDA a_pc4 b_pc4 1\nRSCL a_pc5 b_pc5 1\nRPSDA a_pc4 vcc 4.7k\n\
               RPSCL a_pc5 vcc 4.7k\nCSDA a_pc4 0 50p\nCSCL a_pc5 0 50p\n";
    let main = chips_netlist(
        &[
            ("a_", "firmware=master lfuse=0xC0"),
            ("b_", "firmware=slave lfuse=0xC0"),
        ],
        bus,
        "2m",
    );
    let n = parse(
        &dir,
        &[
            ("master/master.ino", WIRE_MASTER),
            ("slave/slave.ino", WIRE_SLAVE),
        ],
        &main,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    let all = events(&ds);
    let codes = |chip: &str| -> Vec<String> {
        with(&all, chip)
            .iter()
            .filter_map(|w| w.split("TWI ").nth(1))
            .map(|w| w[..4].to_string())
            .collect()
    };
    assert_eq!(
        codes("X1:chip"),
        ["0x08", "0x18", "0x28", "0x08", "0x40", "0x58"],
        "{all:#?}"
    );
    assert_eq!(
        codes("X2:chip"),
        ["0x60", "0x80", "0xa0", "0xa8", "0xc0"],
        "{all:#?}"
    );
    assert!(with(&all, "(data 0x78)").len() >= 2, "{all:#?}");
    assert!(with(&all, "(data 0x79)").len() >= 2, "{all:#?}");
}

const WIRE_TO_C3: &str = "\
// Writes 1 and 32 bytes to 0x55, reads 13, 5 and 20, and asks 0x50, where nobody is;
// prints each result.
#include <Wire.h>

void send(int address, int count) {
  Wire.beginTransmission(address);
  for (int k = 1; k <= count; k++) {
    Wire.write(k);
  }
  Serial.print(\"w\");
  Serial.println(Wire.endTransmission());
}

void ask(int count) {
  Serial.print(Wire.requestFrom(0x55, count));
  Serial.print(\":\");
  while (Wire.available()) {
    int c = Wire.read();
    Serial.print(c == 255 ? '?' : (char)c);
  }
  Serial.println();
}

void setup() {
  Serial.begin(115200);
  Wire.begin();
  delay(30);
  send(0x55, 1);
  delay(10);
  send(0x55, 32);
  delay(20);
  ask(13);
  delay(10);
  ask(5);
  delay(10);
  ask(20);
  delay(10);
  send(0x50, 1);
  send(0x55, 2);
}

void loop() {}
";

/// An Uno's ATmega328P (at 3.3 V, as the C3) with the Wire library as the master of an
/// ESP32-C3 whose async driver answers 3 ms late with 13 bytes.
#[test]
fn a_wire_master_sketch_talks_to_an_esp32c3_slave() {
    let name = "a_wire_master_sketch_talks_to_an_esp32c3_slave";
    if !installed(name) {
        return;
    }
    let firmware = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/firmware/esp32c3");
    let c3: Vec<String> = (0..22)
        .map(|k| match k {
            2 => "a_pc4".to_string(),
            3 => "a_pc5".to_string(),
            k => format!("g{k}"),
        })
        .collect();
    let extra = format!(
        "RPSDA a_pc4 vcc 4.7k\nRPSCL a_pc5 vcc 4.7k\n\
         XC3 {} vcc vcc 0 esp32c3 firmware=\"{}\" bin=i2c_slave_async\n",
        c3.join(" "),
        firmware.display()
    );
    let main = chips_netlist(&[("a_", "firmware=master lfuse=0xC0")], &extra, "150m")
        .replace("VCC vcc 0 5\n", "VCC vcc 0 3.3\n");
    let n = match parse(
        &folder("wire_c3"),
        &[("master/master.ino", WIRE_TO_C3)],
        &main,
    ) {
        Err(e) if e.to_string().contains("rustup target add") => {
            eprintln!("skipped {name}: {e}");
            return;
        }
        n => n.unwrap_or_else(|e| panic!("{e}")),
    };
    let (ds, _) = run(&n);
    assert_eq!(
        String::from_utf8(sent(&ds)).unwrap(),
        "w0\r\nw0\r\n13:Hello from C3\r\n5:Hello\r\n20:Hello from C3???????\r\nw2\r\nw0\r\n"
    );
    let got: Vec<u8> = events(&ds)
        .iter()
        .filter_map(|(_, w)| w.split("I2C slave received 0x").nth(1))
        .map(|w| u8::from_str_radix(&w[..2], 16).unwrap())
        .collect();
    let expected: Vec<u8> = (1..=1).chain(1..=32).chain(1..=2).collect();
    assert_eq!(got, expected);
}

// --- The ADC and the analog comparator (7g1) ---

/// The bytes USART0 sent, in order, from the events of `ds`.
fn sent(ds: &Dataset) -> Vec<u8> {
    events(ds)
        .iter()
        .filter_map(|(_, w)| w.split("USART0 sent 0x").nth(1))
        .map(|w| u8::from_str_radix(&w[..2], 16).unwrap())
        .collect()
}

/// The 10-bit results sent as high byte then low byte.
fn words(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks(2)
        .map(|p| u16::from(p[0]) << 8 | u16::from(p[1]))
        .collect()
}

const ANALOG_READ: &str = "\
// Sends analogRead of A0 to A5, each as its high byte then its low byte.
void setup() {
  Serial.begin(115200);
  for (int pin = A0; pin <= A5; pin++) {
    int v = analogRead(pin);
    Serial.write(highByte(v));
    Serial.write(lowByte(v));
  }
}

void loop() {}
";

#[test]
fn analog_read_converts_a0_to_a5_against_avcc() {
    if !installed("analog_read_converts_a0_to_a5_against_avcc") {
        return;
    }
    // Sources on A0 to A5 (PC0 to PC5), AVCC = 5 V: V·1024/5 to the nearest code each
    // (the inputs away from a code's edge).
    let volts: [f64; 6] = [0.5001, 1.2503, 2.0001, 2.5001, 3.3001, 4.9201];
    let dir = folder("analog_read");
    let sources: String = volts
        .iter()
        .enumerate()
        .map(|(k, v)| format!("VA{k} pc{k} 0 {v}\n"))
        .collect();
    let main = chip_netlist("firmware=analog_read lfuse=0xC0", "3m")
        .replace(".tran", &format!("{sources}.tran"));
    let n = parse(&dir, &[("analog_read/analog_read.ino", ANALOG_READ)], &main)
        .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    let expected: Vec<u16> = volts
        .iter()
        .map(|v| (v * 1024.0 / 5.0).round() as u16)
        .collect();
    assert_eq!(words(&sent(&ds)), expected);
    assert_eq!(warnings, Vec::<String>::new());
}

const REFERENCES: &str = "\
// Sends analogRead(A0) against AVCC, the internal 1.1 V and AREF, each as its high
// byte then its low byte.
void send(int v) {
  Serial.write(highByte(v));
  Serial.write(lowByte(v));
}

void setup() {
  Serial.begin(115200);
  analogReference(DEFAULT);
  send(analogRead(A0));
  analogReference(INTERNAL);
  send(analogRead(A0));
  analogReference(EXTERNAL);
  send(analogRead(A0));
}

void loop() {}
";

#[test]
fn analog_reference_selects_avcc_the_bandgap_or_aref() {
    if !installed("analog_reference_selects_avcc_the_bandgap_or_aref") {
        return;
    }
    // A0 at 0.5501 V, AREF at 2 V, to the nearest code: 112.66 → 113 against 5 V,
    // 512.09 → 512 against 1.1 V, 281.65 → 282 against 2 V.
    let dir = folder("references");
    let main = chip_netlist("firmware=references lfuse=0xC0", "2m")
        .replace(".tran", "VA0 pc0 0 0.5501\nVREF aref 0 2\n.tran");
    let n = parse(&dir, &[("references/references.ino", REFERENCES)], &main)
        .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    assert_eq!(words(&sent(&ds)), [113, 512, 282]);
}

const COMPARATOR: &str = "\
// The analog comparator's interrupt on rising edges toggles the LED (PB5).
void setup() {
  pinMode(LED_BUILTIN, OUTPUT);
  ACSR = _BV(ACIE) | _BV(ACIS1) | _BV(ACIS0);
}

ISR(ANALOG_COMP_vect) {
  PINB = _BV(PB5);
}

void loop() {}
";

#[test]
fn a_comparator_interrupt_toggles_the_led_as_ain0_rises_past_ain1() {
    if !installed("a_comparator_interrupt_toggles_the_led_as_ain0_rises_past_ain1") {
        return;
    }
    // AIN0 (PD6) ramps from 0 V at 0.5 ms to 5 V at 1.5 ms, past AIN1 (PD7, 2.5 V) at
    // 1 ms. The comparison changes tACID (500 ns at 5 V) later; ACI 1.5 to 2.5 cycles
    // after; the interrupt then waits for the instruction under way (or for Timer0's
    // overflow handler, a few µs) and its entry. PB5 toggles once, within 10 µs.
    let dir = folder("comparator");
    let main = chip_netlist("firmware=comparator lfuse=0xC0", "2m").replace(
        ".tran",
        "VAIN0 pd6 0 pwl(0 0 0.5m 0 1.5m 5)\nVAIN1 pd7 0 2.5\n.tran",
    );
    let n = parse(&dir, &[("comparator/comparator.ino", COMPARATOR)], &main)
        .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    let led = rising(&ds, "V(pb5)");
    assert_eq!(led.len(), 1, "{led:?}");
    let after = led[0] - 1e-3 - 500e-9;
    assert!((0.0..10e-6).contains(&after), "{after} s after");
    assert_eq!(warnings, Vec::<String>::new());
}

const READ_TIMING: &str = "\
// PB5 high during each of two analogRead(A0).
void setup() {
  pinMode(LED_BUILTIN, OUTPUT);
  for (int k = 0; k < 2; k++) {
    digitalWrite(LED_BUILTIN, HIGH);
    analogRead(A0);
    digitalWrite(LED_BUILTIN, LOW);
    delayMicroseconds(50);
  }
}

void loop() {}
";

#[test]
fn the_first_analog_read_takes_25_adc_clocks_the_next_13() {
    if !installed("the_first_analog_read_takes_25_adc_clocks_the_next_13") {
        return;
    }
    // init() sets the ADC's prescaler to 128: 125 kHz, 8 µs a clock. The first
    // conversion after ADEN takes 25 clocks (200 µs), the next 13 (104 µs), each from
    // the ADC clock edge after ADSC (up to 8 µs later) and with digitalWrite's few µs.
    let dir = folder("read_timing");
    let main = chip_netlist("firmware=read_timing lfuse=0xC0", "1m");
    let n = parse(&dir, &[("read_timing/read_timing.ino", READ_TIMING)], &main)
        .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    let up = rising(&ds, "V(pb5)");
    let down = falling(&ds, "V(pb5)");
    assert_eq!((up.len(), down.len()), (2, 2), "{up:?} {down:?}");
    let first = down[0] - up[0];
    let second = down[1] - up[1];
    assert!((200e-6..215e-6).contains(&first), "{first}");
    assert!((104e-6..119e-6).contains(&second), "{second}");
}

// --- The EEPROM and the watchdog (7g2a) ---

const EEPROM_ROUND_TRIP: &str = "\
// Writes two EEPROM bytes with PB5 high until both are written, then sends them read
// back.
#include <EEPROM.h>

void setup() {
  pinMode(LED_BUILTIN, OUTPUT);
  Serial.begin(115200);
  digitalWrite(LED_BUILTIN, HIGH);
  EEPROM.write(10, 0x5A);
  EEPROM.write(11, 0xA5);
  eeprom_busy_wait();
  digitalWrite(LED_BUILTIN, LOW);
  Serial.write(EEPROM.read(10));
  Serial.write(EEPROM.read(11));
}

void loop() {}
";

#[test]
fn eeprom_write_and_read_round_trip_at_3_4_ms_a_byte() {
    if !installed("eeprom_write_and_read_round_trip_at_3_4_ms_a_byte") {
        return;
    }
    // The first write starts at once; the second waits for it (3.4 ms, atomic), then
    // eeprom_busy_wait() for the second: PB5 is high 6.8 ms and a few µs of code.
    let dir = folder("eeprom_round_trip");
    let main = chip_netlist("firmware=round_trip lfuse=0xC0", "8m");
    let n = parse(
        &dir,
        &[("round_trip/round_trip.ino", EEPROM_ROUND_TRIP)],
        &main,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    assert_eq!(sent(&ds), [0x5a, 0xa5]);
    let (up, down) = (rising(&ds, "V(pb5)"), falling(&ds, "V(pb5)"));
    assert_eq!((up.len(), down.len()), (1, 1), "{up:?} {down:?}");
    let high = down[0] - up[0];
    assert!((6.8e-3..6.8e-3 + 20e-6).contains(&high), "{high}");
    assert_eq!(warnings, Vec::<String>::new());
}

const EEPROM_PRELOAD: &str = "\
// Sends the EEPROM's bytes 0 to 4.
#include <EEPROM.h>

void setup() {
  Serial.begin(115200);
  for (int k = 0; k < 5; k++) {
    Serial.write(EEPROM.read(k));
  }
}

void loop() {}
";

#[test]
fn a_sketch_reads_the_eeprom_its_eeprom_file_loads() {
    if !installed("a_sketch_reads_the_eeprom_its_eeprom_file_loads") {
        return;
    }
    // Bytes 0 to 3 from the file; byte 4 erased.
    let dir = folder("eeprom_preload");
    let main = chip_netlist(
        "firmware=preload eeprom=\"data folder/preload.eep\" lfuse=0xC0",
        "2m",
    );
    let n = parse(
        &dir,
        &[
            ("preload/preload.ino", EEPROM_PRELOAD),
            (
                "data folder/preload.eep",
                ":040000001122334452\n:00000001FF\n",
            ),
        ],
        &main,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    assert_eq!(sent(&ds), [0x11, 0x22, 0x33, 0x44, 0xff]);
}

const WATCHDOG_RESETS: &str = "\
// At each start: PB5 high, MCUSR sent and cleared, then the watchdog in reset mode at
// 15 ms (WDTO_15MS: 2K cycles of its 128 kHz oscillator, 16 ms) and a wait for it.
#include <avr/wdt.h>

void setup() {
  pinMode(LED_BUILTIN, OUTPUT);
  digitalWrite(LED_BUILTIN, HIGH);
  uint8_t flags = MCUSR;
  MCUSR = 0;
  Serial.begin(115200);
  Serial.write(flags);
  Serial.flush();
  wdt_enable(WDTO_15MS);
  for (;;) {}
}

void loop() {}
";

#[test]
fn wdt_enable_resets_the_sketch_every_16_ms_with_wdrf() {
    if !installed("wdt_enable_resets_the_sketch_every_16_ms_with_wdrf") {
        return;
    }
    // The first start shows PORF, the next WDRF. Each start comes 16 ms after the
    // watchdog's count restarted in the previous wdt_enable(), plus the reset pulse, the
    // start-up (20 CK) and the code up to the next one. After a watchdog reset WDRF keeps
    // the watchdog on, so wdt_enable()'s WDR restarts the count; at the first start it is
    // off, and the count starts at the end of the STS that turns it on, 2 cycles later:
    // the first period is 125 ns longer than the others.
    let dir = folder("watchdog_resets");
    let main = chip_netlist("firmware=resets lfuse=0xC0", "55m");
    let n = parse(&dir, &[("resets/resets.ino", WATCHDOG_RESETS)], &main)
        .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    assert_eq!(sent(&ds), [0x01, 0x08, 0x08, 0x08]);
    let starts = rising(&ds, "V(pb5)");
    assert_eq!(starts.len(), 4, "{starts:?}");
    let periods: Vec<f64> = starts.windows(2).map(|w| w[1] - w[0]).collect();
    for p in &periods {
        assert!((16e-3..16.5e-3).contains(p), "{periods:?}");
    }
    for p in &periods[2..] {
        assert!((p - periods[1]).abs() < 1e-9, "{periods:?}");
    }
    assert!(
        (periods[0] - periods[1] - 125e-9).abs() < 1e-9,
        "{periods:?}"
    );
    assert_eq!(warnings, Vec::<String>::new());
}

const WATCHDOG_INTERRUPT: &str = "\
// The watchdog's interrupt every 16 ms (2K cycles of its 128 kHz oscillator) toggles
// the LED; between them the CPU sleeps in Idle.
#include <avr/wdt.h>
#include <avr/sleep.h>

ISR(WDT_vect) {
  PINB = _BV(PB5);
}

void setup() {
  pinMode(LED_BUILTIN, OUTPUT);
  cli();
  wdt_reset();
  WDTCSR = _BV(WDCE) | _BV(WDE);
  WDTCSR = _BV(WDIE);
  sei();
  set_sleep_mode(SLEEP_MODE_IDLE);
}

void loop() {
  sleep_mode();
}
";

#[test]
fn the_watchdogs_interrupt_wakes_idle_every_16_ms() {
    if !installed("the_watchdogs_interrupt_wakes_idle_every_16_ms") {
        return;
    }
    // 2048 / 128 kHz = 16 ms = 256 000 CPU cycles, 250 of Timer0's overflows (millis()):
    // each time-out finds the CPU in the same state, so the toggles are 16 ms apart to
    // the nanosecond.
    let dir = folder("watchdog_interrupt");
    let main = chip_netlist("firmware=wdt_idle lfuse=0xC0", "90m");
    let n = parse(
        &dir,
        &[("wdt_idle/wdt_idle.ino", WATCHDOG_INTERRUPT)],
        &main,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    let edges = toggles(&ds, "V(pb5)");
    assert_eq!(edges.len(), 5, "{edges:?}");
    for w in edges.windows(2) {
        assert!((w[1] - w[0] - 16e-3).abs() < 1e-9, "{edges:?}");
    }
    assert_eq!(warnings, Vec::<String>::new());
}

const POWER_DOWN_WDT: &str = "\
// The watchdog's interrupt every 16 ms toggles the LED; between them the CPU sleeps in
// Power-down, with the BOD turned off by sleep_bod_disable() (BODS).
#include <avr/wdt.h>
#include <avr/sleep.h>

ISR(WDT_vect) {
  PINB = _BV(PB5);
}

void setup() {
  pinMode(LED_BUILTIN, OUTPUT);
  cli();
  wdt_reset();
  WDTCSR = _BV(WDCE) | _BV(WDE);
  WDTCSR = _BV(WDIE);
  sei();
  set_sleep_mode(SLEEP_MODE_PWR_DOWN);
}

void loop() {
  cli();
  sleep_enable();
  sleep_bod_disable();
  sei();
  sleep_cpu();
  sleep_disable();
}
";

#[test]
fn the_watchdog_wakes_power_down_with_the_bod_off_60_us_later() {
    if !installed("the_watchdog_wakes_power_down_with_the_bod_off_60_us_later") {
        return;
    }
    // The time-outs come every 16 ms, and each wake-up takes as long: the toggles are
    // 16 ms apart to the nanosecond. With BODS the wake-up takes 60 µs (§10.2) instead
    // of the external clock's 6 CK: each toggle 59.625 µs later than without
    // sleep_bod_disable() (whose instructions come before the SLEEP, not in the wake).
    let toggled = |name: &str, sketch: &str| {
        let dir = folder(name);
        let main = chip_netlist(&format!("firmware={name} lfuse=0xC0"), "60m");
        let n = parse(&dir, &[(&format!("{name}/{name}.ino"), sketch)], &main)
            .unwrap_or_else(|e| panic!("{e}"));
        let (ds, warnings) = run(&n);
        assert_eq!(warnings, Vec::<String>::new());
        toggles(&ds, "V(pb5)")
    };
    let off = toggled("pd_bods", POWER_DOWN_WDT);
    let on = toggled(
        "pd_bod",
        &POWER_DOWN_WDT.replace("  sleep_bod_disable();\n", ""),
    );
    assert_eq!(off.len(), 3, "{off:?}");
    assert_eq!(on.len(), 3, "{on:?}");
    for w in off.windows(2) {
        assert!((w[1] - w[0] - 16e-3).abs() < 1e-9, "{off:?}");
    }
    for (a, b) in off.iter().zip(&on) {
        assert!((a - b - 59.625e-6).abs() < 1e-9, "{off:?} {on:?}");
    }
}

const POWER_DOWN_INT0: &str = "\
// Sleeps in Power-down until INT0's falling edge (pin 2), then toggles the LED.
#include <avr/sleep.h>

void woken() {}

void setup() {
  pinMode(LED_BUILTIN, OUTPUT);
  pinMode(2, INPUT_PULLUP);
  attachInterrupt(digitalPinToInterrupt(2), woken, FALLING);
  set_sleep_mode(SLEEP_MODE_PWR_DOWN);
}

void loop() {
  sleep_mode();
  PINB = _BV(PB5);
}
";

#[test]
fn an_int0_falling_edge_wakes_a_sketch_from_power_down() {
    if !installed("an_int0_falling_edge_wakes_a_sketch_from_power_down") {
        return;
    }
    // PD2 falls at 1, 4 and 7 ms and rises between: each fall wakes the chip, at once
    // (no clock runs to latch it), and the LED toggles some microseconds later; the
    // rises wake nothing (Timer0's millis interrupt is stopped in Power-down).
    let dir = folder("pd_int0");
    let main = chip_netlist("firmware=pd_int0 lfuse=0xC0", "9m")
        .replace(".tran", "VIN pd2 0 PULSE(5 0 1m 1u 1u 1m 3m)\n.tran");
    let n = parse(&dir, &[("pd_int0/pd_int0.ino", POWER_DOWN_INT0)], &main)
        .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    let edges = toggles(&ds, "V(pb5)");
    assert_eq!(edges.len(), 3, "{edges:?}");
    for (edge, fall) in edges.iter().zip([1e-3, 4e-3, 7e-3]) {
        assert!((fall..fall + 20e-6).contains(edge), "{edges:?}");
    }
    assert_eq!(warnings, Vec::<String>::new());
}

const ADC_NOISE_REDUCTION: &str = "\
// One conversion of A0 against AVCC in ADC Noise Reduction mode: the SLEEP starts it,
// and its interrupt wakes the CPU; the result is sent as its high byte then its low.
#include <avr/sleep.h>

ISR(ADC_vect) {}

void setup() {
  Serial.begin(115200);
  ADMUX = _BV(REFS0);
  ADCSRA = _BV(ADEN) | _BV(ADIE) | _BV(ADPS2) | _BV(ADPS1) | _BV(ADPS0);
  set_sleep_mode(SLEEP_MODE_ADC);
  sei();
  do {
    sleep_mode();
  } while (ADCSRA & _BV(ADSC));
  int v = ADC;
  Serial.write(highByte(v));
  Serial.write(lowByte(v));
}

void loop() {}
";

#[test]
fn a_sketch_reads_a0_in_adc_noise_reduction_mode() {
    if !installed("a_sketch_reads_a0_in_adc_noise_reduction_mode") {
        return;
    }
    let dir = folder("adc_nr");
    let main = chip_netlist("firmware=adc_nr lfuse=0xC0", "3m")
        .replace(".tran", "VA0 pc0 0 2.5001\n.tran");
    let n = parse(&dir, &[("adc_nr/adc_nr.ino", ADC_NOISE_REDUCTION)], &main)
        .unwrap_or_else(|e| panic!("{e}"));
    let (ds, warnings) = run(&n);
    assert_eq!(words(&sent(&ds)), [512]);
    assert_eq!(warnings, Vec::<String>::new());
}

#[test]
fn timer2_wakes_a_sketch_from_power_save() {
    if !installed("timer2_wakes_a_sketch_from_power_save") {
        return;
    }
    // The Timer2 sketch above, asleep in Power-save instead of Idle: the toggles are as
    // far apart (7.8125 ms), and each comes about a crystal period later (30.5 µs: the
    // wake-up starts at the timer clock's next edge, §18.9), plus the RC oscillator's
    // 6 CK, less the flag's three-cycle synchronizer.
    let toggled = |name: &str, sketch: &str| {
        let dir = folder(name);
        let main = chip_netlist(
            &format!(
                "firmware={name} board=\"arduino:avr:pro:cpu=8MHzatmega328\" clock=8Meg \
                 lfuse=0xC2"
            ),
            "40m",
        );
        let n = parse(&dir, &[(&format!("{name}/{name}.ino"), sketch)], &main)
            .unwrap_or_else(|e| panic!("{e}"));
        let (ds, warnings) = run(&n);
        assert_eq!(warnings, Vec::<String>::new());
        toggles(&ds, "V(pb5)")
    };
    let idle = toggled("ps_idle", ASYNC);
    let save = toggled(
        "ps_save",
        &ASYNC.replace("SLEEP_MODE_IDLE", "SLEEP_MODE_PWR_SAVE"),
    );
    assert!(save.len() >= 4, "{save:?}");
    for w in save.windows(2) {
        assert!((w[1] - w[0] - 7.8125e-3).abs() < 1e-9, "{save:?}");
    }
    let later = save[0] - idle[0];
    assert!((30e-6..32e-6).contains(&later), "{later}");
}

// --- The Arduino Nano and the Mega 2560 (phase 19) ---

/// The nodes of an Arduino Mega in its pins' order, each after `prefix` (GND is 0).
fn mega_nodes(prefix: &str) -> String {
    let digital = (0..54).map(|k| format!("{prefix}d{k}"));
    let analog = (0..16).map(|k| format!("{prefix}a{k}"));
    let mut nodes: Vec<String> = digital.chain(analog).collect();
    for name in ["v5", "v33", "0", "aref", "reset"] {
        nodes.push(if name == "0" {
            name.into()
        } else {
            format!("{prefix}{name}")
        });
    }
    nodes.join(" ")
}

/// A source on each of `count` analog inputs, at the middle of a code of its own, and
/// the codes: 5 V / 1024 a code, whose first transition is at half a code (the chips'
/// datasheets, ADC Accuracy Definitions).
fn analog_sources(count: u32) -> (String, Vec<u16>) {
    let codes: Vec<u16> = (0..count).map(|k| 30 + 61 * k as u16).collect();
    let text = codes
        .iter()
        .enumerate()
        .map(|(k, &c)| format!("VA{k} a{k} 0 {}\n", f64::from(c) * 5.0 / 1024.0))
        .collect();
    (text, codes)
}

/// The bytes that `line` (`XM:mcu:chip USART1`) says it sent.
fn sent_on(ds: &Dataset, line: &str) -> String {
    let start = format!("{line} sent 0x");
    let bytes = ds.events.iter().filter_map(|e| {
        let hex = e.what.strip_prefix(&start)?;
        u8::from_str_radix(hex.get(..2)?, 16).ok()
    });
    bytes.map(char::from).collect()
}

const ALL_ANALOG: &str = "\
// Sends analogRead of every analog input, each as its high byte then its low byte.
void setup() {
  Serial.begin(1000000);
  for (byte k = 0; k < NUM_ANALOG_INPUTS; k++) {
    int v = analogRead(A0 + k);
    Serial.write(highByte(v));
    Serial.write(lowByte(v));
  }
}

void loop() {}
";

#[test]
fn a_nano_reads_its_eight_analog_inputs() {
    if !installed("a_nano_reads_its_eight_analog_inputs") {
        return;
    }
    // A6 and A7 are on the 32-pin chip's own ADC6 and ADC7 pins, which the Uno's 28-pin
    // chip has not.
    let dir = folder("nano");
    let (sources, codes) = analog_sources(8);
    let digital: Vec<String> = (0..14).map(|k| format!("d{k}")).collect();
    let main = format!(
        "nano\nXN {} a0 a1 a2 a3 a4 a5 a6 a7 v5 v33 0 aref reset arduino_nano \
         firmware=all lfuse=0xC0\n{sources}.tran 0 3m\n",
        digital.join(" ")
    );
    let n = parse(&dir, &[("all/all.ino", ALL_ANALOG)], &main).unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    assert_eq!(words(&sent(&ds)), codes);
}

#[test]
fn a_mega_reads_its_sixteen_analog_inputs() {
    if !installed("a_mega_reads_its_sixteen_analog_inputs") {
        return;
    }
    let dir = folder("mega_analog");
    let (sources, codes) = analog_sources(16);
    let main = format!(
        "mega\nXM {} arduino_mega firmware=all lfuse=0xC0\n{sources}.tran 0 4m\n",
        mega_nodes("")
    );
    let n = parse(&dir, &[("all/all.ino", ALL_ANALOG)], &main).unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    assert_eq!(words(&sent(&ds)), codes);
}

const BIG: &str = "\
// More than 128 KB of tables, which the linker puts before the program: the program's
// functions are past the first 64 K words, where a call needs three bytes of return
// address and a function pointer a trampoline.
#include <avr/pgmspace.h>
#define TABLE(name, last) const byte name[32000] PROGMEM = {last}
extern \"C\" {
TABLE(t1, 11); TABLE(t2, 22); TABLE(t3, 33); TABLE(t4, 44); TABLE(t5, 55);
}

int twice(int x) { return 2 * x; }
int (*volatile pointer)(int) = twice;

void setup() {
  Serial.begin(1000000);
  uint32_t tables[] = {pgm_get_far_address(t1), pgm_get_far_address(t2), pgm_get_far_address(t3),
                     pgm_get_far_address(t4), pgm_get_far_address(t5)};
  for (uint32_t t : tables) {
    Serial.print(pgm_read_byte_far(t));
    Serial.print(' ');
  }
  Serial.print(pointer(21));
  // The top byte of the program counter (a word address), as a call leaves it on the stack.
  byte top;
  asm volatile(\"rcall 1f \\n 1: pop %0 \\n pop __tmp_reg__ \\n pop __tmp_reg__\" : \"=r\"(top));
  Serial.print(top == 1 ? \" far\" : \" near\");
}

void loop() {}
";

#[test]
fn a_mega_runs_a_program_past_its_first_128_kbytes() {
    if !installed("a_mega_runs_a_program_past_its_first_128_kbytes") {
        return;
    }
    let dir = folder("mega_big");
    let main = format!(
        "mega\nXM {} arduino_mega firmware=big lfuse=0xC0\n.tran 0 2m\n",
        mega_nodes("")
    );
    let n = parse(&dir, &[("big/big.ino", BIG)], &main).unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    assert_eq!(sent_on(&ds, "XM:mcu:chip USART0"), "11 22 33 44 55 42 far");
}

const ASKS: &str = "\
// Asks on Serial1 and tells what comes back on Serial; Serial2 and Serial3 send too.
void setup() {
  Serial.begin(1000000);
  Serial1.begin(38400);
  Serial2.begin(1000000);
  Serial3.begin(1000000);
  Serial1.print(\"mega\");
  Serial2.print(\"two\");
  Serial3.print(\"three\");
}

void loop() {
  if (Serial1.available()) Serial.write(Serial1.read());
}
";

const ANSWERS: &str = "\
// Answers each letter in upper case.
void setup() { Serial.begin(38400); }

void loop() {
  if (Serial.available()) Serial.write(Serial.read() - 32);
}
";

#[test]
fn a_mega_talks_to_an_uno_on_its_second_serial_port() {
    if !installed("a_mega_talks_to_an_uno_on_its_second_serial_port") {
        return;
    }
    // D18 is TX1 and D19 RX1 (the board's schematic); the Uno's D0 receives, its D1
    // sends.
    let dir = folder("mega_uno");
    let uno: Vec<String> = (0..14).map(|k| format!("u{k}")).collect();
    let mega = mega_nodes("").replace("d18 d19 ", "u0 u1 ");
    let main = format!(
        "two boards\nXM {mega} arduino_mega firmware=asks lfuse=0xC0\n\
         XU {} b0 b1 b2 b3 b4 b5 w5 0 waref wreset arduino_uno firmware=answers \
         lfuse=0xC0\n.tran 0 4m\n",
        uno.join(" ")
    );
    let n = parse(
        &dir,
        &[("asks/asks.ino", ASKS), ("answers/answers.ino", ANSWERS)],
        &main,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (ds, _) = run(&n);
    assert_eq!(sent_on(&ds, "XU:mcu:chip USART0"), "MEGA");
    assert_eq!(sent_on(&ds, "XM:mcu:chip USART0"), "MEGA");
    assert_eq!(sent_on(&ds, "XM:mcu:chip USART1"), "mega");
    assert_eq!(sent_on(&ds, "XM:mcu:chip USART2"), "two");
    assert_eq!(sent_on(&ds, "XM:mcu:chip USART3"), "three");
}
