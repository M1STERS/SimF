//! The Arduino sketches of `tests/sketches`, each in its circuit, against the arithmetic
//! of the ATmega328P's datasheet: `delay()`, PWM and its filtered average, the ADC's
//! codes, an interrupt from a button, a Serial echo, Power-down with the watchdog and the
//! EEPROM, and two chips over TWI.
//!
//! They are compiled by arduino-cli: each test says it was skipped when it is not
//! installed, unless SIMF_REQUIRE_ARDUINO_CLI is set, where it fails instead.

use std::path::Path;

use simf_core::Dataset;
use simf_netlist::arduino::Lookup;

/// Runs `tests/sketches/<case>/circuit.cir`, or says that arduino-cli is missing.
fn run(case: &str) -> Option<Dataset> {
    if let Err(e) = Lookup::system(None).find() {
        assert!(
            std::env::var_os("SIMF_REQUIRE_ARDUINO_CLI").is_none(),
            "{case}: SIMF_REQUIRE_ARDUINO_CLI is set, but {e}"
        );
        eprintln!("skipped {case}: arduino-cli is not installed");
        return None;
    }
    let circuit = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/sketches")
        .join(case)
        .join("circuit.cir");
    let netlist = simf_netlist::parse_file(circuit).unwrap_or_else(|e| panic!("{case}: {e}"));
    let mut simulation = simf_netlist::simulate(&netlist).unwrap_or_else(|e| panic!("{case}: {e}"));
    Some(simulation.runs.remove(0).datasets.remove(0))
}

/// The times at which `node` crosses 2.5 V upwards (`true`) or downwards, interpolated.
fn edges(ds: &Dataset, node: &str, up: bool) -> Vec<f64> {
    let t = &ds.axis.as_ref().unwrap().values;
    let v = &ds.signal(&format!("V({node})")).unwrap().values;
    (1..t.len())
        .filter(|&k| (v[k - 1] < 2.5) == up && (v[k] >= 2.5) == up)
        .map(|k| t[k - 1] + (t[k] - t[k - 1]) * (2.5 - v[k - 1]) / (v[k] - v[k - 1]))
        .collect()
}

/// The mean period of `node` and its high time over it, from the first rising edge to the
/// last one between `from` and `to`.
fn period_and_duty(ds: &Dataset, node: &str, from: f64, to: f64) -> (f64, f64) {
    let up: Vec<f64> = edges(ds, node, true)
        .into_iter()
        .filter(|t| (from..=to).contains(t))
        .collect();
    let (first, last) = (up[0], *up.last().unwrap());
    assert!(up.len() >= 3, "{node}: {} rising edges", up.len());
    let down = edges(ds, node, false);
    let high: f64 = up[..up.len() - 1]
        .iter()
        .map(|&t| down.iter().find(|&&d| d > t).unwrap() - t)
        .sum();
    (
        (last - first) / (up.len() - 1) as f64,
        high / (last - first),
    )
}

/// The average of `node` between `from` and `to`, by the trapezoidal rule.
fn average(ds: &Dataset, node: &str, from: f64, to: f64) -> f64 {
    let t = &ds.axis.as_ref().unwrap().values;
    let v = &ds.signal(&format!("V({node})")).unwrap().values;
    let (mut area, mut time) = (0.0, 0.0);
    for k in 1..t.len() {
        if t[k - 1] >= from && t[k] <= to {
            area += (v[k] + v[k - 1]) / 2.0 * (t[k] - t[k - 1]);
            time += t[k] - t[k - 1];
        }
    }
    area / time
}

/// What `chip` sent on USART0.
fn text(ds: &Dataset, chip: &str) -> String {
    let sent = format!("{chip}:chip USART0 sent 0x");
    ds.events
        .iter()
        .filter_map(|e| e.what.strip_prefix(&sent))
        .map(|w| char::from(u8::from_str_radix(&w[..2], 16).unwrap()))
        .collect()
}

fn numbers(text: &str) -> Vec<u32> {
    text.split_whitespace()
        .map(|w| w.parse().unwrap_or_else(|_| panic!("{w:?} in {text:?}")))
        .collect()
}

fn near(what: &str, value: f64, expected: f64, tolerance: f64) {
    assert!(
        (value - expected).abs() <= tolerance,
        "{what}: {value}, expected {expected} within {tolerance}"
    );
}

#[test]
fn blink_toggles_pb5_every_50_ms() {
    let Some(ds) = run("blink") else { return };
    let (period, duty) = period_and_duty(&ds, "pb5", 0.2, 0.62);
    // delay() ends within 4 µs (micros()'s step) and digitalWrite() takes a few µs more.
    near("period", period, 0.1, 50e-6);
    near("duty", duty, 0.5, 5e-4);
}

#[test]
fn fade_drives_pins_6_and_9_with_pwm() {
    let Some(ds) = run("fade") else { return };
    // Pin 6 is Timer0's fast PWM, 16 MHz/64/256, high for OCR0A + 1 = 65 counts of 256.
    let (period, duty) = period_and_duty(&ds, "pd6", 0.1, 0.2);
    near("PD6 frequency", 1.0 / period, 976.5625, 1e-3);
    near("PD6 duty", duty, 65.0 / 256.0, 1e-4);
    // Pin 9 is Timer1's phase-correct PWM, 16 MHz/64/510, high for 2 · 191 of 510 counts.
    let (period, duty) = period_and_duty(&ds, "pb1", 0.1, 0.2);
    near("PB1 frequency", 1.0 / period, 16e6 / 64.0 / 510.0, 1e-3);
    near("PB1 duty", duty, 382.0 / 510.0, 1e-4);
    // The filters' outputs are the averages, less the pins' small drops.
    near("F6", average(&ds, "f6", 0.6, 0.8), 1.2695, 0.01);
    near("F9", average(&ds, "f9", 0.6, 0.8), 3.7451, 0.01);
}

#[test]
fn analog_reads_the_four_dividers_codes() {
    let Some(ds) = run("analog") else { return };
    // 1024 · V/AVCC of 4.7k/14.7k, 1k/5.7k, 10k/11k and 4.7k/8k.
    assert_eq!(numbers(&text(&ds, "X1")), [327, 180, 931, 602]);
}

#[test]
fn button_toggles_pb5_about_6_us_after_each_press() {
    let Some(ds) = run("button") else { return };
    let presses = edges(&ds, "pd2", false);
    assert_eq!(presses.len(), 3);
    let mut toggles = edges(&ds, "pb5", true);
    toggles.extend(edges(&ds, "pb5", false));
    toggles.sort_by(f64::total_cmp);
    assert_eq!(toggles.len(), 3, "{toggles:?}");
    for (press, toggle) in presses.iter().zip(&toggles) {
        // The synchronizer, the interrupt's 4 cycles and its jump, attachInterrupt()'s
        // dispatcher and digitalWrite(): about a hundred cycles of 62.5 ns.
        let cycles = (toggle - press) * 16e6;
        assert!((80.0..120.0).contains(&cycles), "{cycles} cycles");
    }
}

#[test]
fn echo_sends_back_what_the_terminal_types() {
    let Some(ds) = run("echo") else { return };
    assert_eq!(text(&ds, "X1"), "hello, simf");
}

#[test]
fn sleep_wakes_every_16_ms_and_counts_in_the_eeprom() {
    let Some(ds) = run("sleep") else { return };
    // The watchdog's shortest period, 2048 cycles of its 128 kHz oscillator, twice.
    let (period, _) = period_and_duty(&ds, "pb5", 0.0, 0.16);
    near("period", period, 32e-3, 1e-6);
    // Each wake prints the count it wrote to the EEPROM and read back.
    assert_eq!(
        text(&ds, "X1"),
        "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\ndone\r\n"
    );
}

#[test]
fn twi_writes_to_the_slave_and_reads_it_back_at_100_khz() {
    let Some(ds) = run("twi") else { return };
    // endTransmission() returned 0, and the slave sent the text back in capitals.
    assert_eq!(text(&ds, "X1"), "0 SIMF");
    // Within a byte: 16 MHz/(16 + 2 · 72).
    let (period, _) = period_and_duty(&ds, "scl", 5.235e-3, 5.32e-3);
    near("SCL", 1.0 / period, 100e3, 10.0);
}
