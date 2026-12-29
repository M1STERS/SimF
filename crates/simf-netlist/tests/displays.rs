//! The character displays and the I2C expander in circuits, worked by sources as a program
//! would work them.

use simf_core::{Characters, Dataset};
use simf_netlist::{ParseOptions, RunSettings, Simulation, parse, parse_with, prepare, simulate};

fn run(netlist: &str) -> Simulation {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"))
}

/// What a display of characters showed from `time` on.
struct Told {
    time: f64,
    screen: Characters,
}

/// What the window would be told of the displays of a run in pieces of 10 ms, as it takes it.
fn screens(netlist: &str) -> Vec<Told> {
    let netlist = parse(netlist).unwrap();
    let mut sim = prepare(&netlist, &RunSettings::default()).unwrap();
    let spec = netlist.transient().unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut told = Vec::new();
    for piece in 1.. {
        sim.advance(&mut run, f64::from(piece) * 10e-3).unwrap();
        told.extend(run.take_screens().into_iter().map(|event| Told {
            time: event.time,
            screen: event.screen.characters().unwrap().clone(),
        }));
        if run.is_finished() {
            break;
        }
    }
    told
}

/// What the displays said they show, in time order.
fn shown(data: &Dataset) -> Vec<&str> {
    let events = data.events.iter().map(|e| e.what.as_str());
    events.filter(|w| w.contains(" shows ")).collect()
}

/// The value of `name` at `time`.
fn at(data: &Dataset, name: &str, time: f64) -> f64 {
    let t = &data.axis.as_ref().unwrap().values;
    let v = &data
        .signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values;
    let k = t.partition_point(|&t| t < time).clamp(1, t.len() - 1);
    v[k - 1] + (v[k] - v[k - 1]) * (time - t[k - 1]) / (t[k] - t[k - 1])
}

/// Sources that step between levels at given times.
struct Lines {
    names: Vec<&'static str>,
    points: Vec<String>,
    levels: Vec<f64>,
    now: f64,
}

impl Lines {
    fn new(names: &[&'static str], levels: &[f64]) -> Self {
        Self {
            names: names.to_vec(),
            points: levels.iter().map(|v| format!("0 {v}")).collect(),
            levels: levels.to_vec(),
            now: 0.0,
        }
    }
    fn wait(&mut self, seconds: f64) {
        self.now += seconds;
    }
    fn set(&mut self, name: &str, volts: f64) {
        let k = self.names.iter().position(|n| *n == name).unwrap();
        if self.levels[k] != volts {
            let (t, from) = (self.now, self.levels[k]);
            self.points[k] += &format!(" {t:.9} {from} {:.9} {volts}", t + 10e-9);
            self.levels[k] = volts;
        }
    }
    /// Each source, through `ohms`.
    fn netlist(&self, ohms: &str) -> String {
        let line =
            |(n, p): (&&str, &String)| format!("V{n} s{n} 0 PWL({p})\nR{n} s{n} {n} {ohms}\n");
        self.names.iter().zip(&self.points).map(line).collect()
    }
}

const PINS: [&str; 10] = ["rs", "e", "d0", "d1", "d2", "d3", "d4", "d5", "d6", "d7"];

/// Writes a byte on eight pins with the sheet's shortest times at 5 V: 40 ns before E, 230 ns
/// of E (and its edges), 10 ns after.
fn write(lines: &mut Lines, data: bool, byte: u8, then: f64) {
    lines.set("rs", if data { 5.0 } else { 0.0 });
    for (k, name) in PINS[2..].iter().enumerate() {
        lines.set(name, f64::from(byte >> k & 1) * 5.0);
    }
    lines.wait(60e-9);
    lines.set("e", 5.0);
    lines.wait(240e-9);
    lines.set("e", 0.0);
    lines.wait(20e-9);
    lines.wait(then);
}

/// The sheet's Table 13, faster than it asks for or not, on a display of 16 by 2.
fn table_13(wait: f64) -> Simulation {
    let mut lines = Lines::new(&PINS, &[0.0; 10]);
    lines.wait(1e-3);
    for byte in [0x38, 0x0E, 0x06] {
        write(&mut lines, false, byte, wait);
    }
    for byte in *b"HITACHI" {
        write(&mut lines, true, byte, wait);
    }
    write(&mut lines, false, 0xC0, wait);
    for byte in *b"MICROCO" {
        write(&mut lines, true, byte, wait);
    }
    run(&format!(
        "t\nVCC vcc 0 5\n{}X1 0 vcc 0 rs 0 e d0 d1 d2 d3 d4 d5 d6 d7 0 0 lcd_16x2\n.tran 0 {}\n",
        lines.netlist("100"),
        lines.now + 10e-3
    ))
}

#[test]
fn a_display_on_eight_pins_shows_the_sheet_s_example() {
    let out = table_13(40e-6);
    let data = &out.runs[0].datasets[0];
    assert_eq!(shown(data), ["X1:lcd shows \"HITACHI\" / \"MICROCO\""]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

/// 30 µs between characters, of the 37 the controller needs: some are lost, and it says so.
#[test]
fn what_comes_too_soon_is_lost_with_a_warning() {
    let out = table_13(30e-6);
    let data = &out.runs[0].datasets[0];
    assert!(
        !shown(data).concat().contains("HITACHI"),
        "{:?}",
        shown(data)
    );
    let warned = |w: &&String| w.contains("X1:lcd") && w.contains("while the display was busy");
    assert_eq!(
        out.warnings.iter().filter(warned).count(),
        1,
        "{:?}",
        out.warnings
    );
}

/// p. 23: busy for 10 ms after its supply comes up. Read by a pulse of E with RW high: the
/// busy flag on D7, and the address, 0, on the others.
#[test]
fn its_busy_flag_can_be_read() {
    let out = run(
        "t\nVCC vcc 0 PWL(0 0 1m 5)\nVE e 0 PULSE(0 5 5m 10n 10n 1u 8m)\n\
         X1 0 vcc 0 0 vcc e d0 d1 d2 d3 d4 d5 d6 d7 0 0 lcd_16x2\n.tran 0 14m uic\n",
    );
    let data = &out.runs[0].datasets[0];
    // Its outputs come 160 ns after E at most, and leave the pull-ups alone after it.
    assert!(at(data, "V(d7)", 5e-3 + 0.2e-6) > 2.4);
    assert!(at(data, "V(d6)", 5e-3 + 0.2e-6) < 0.4);
    assert!(at(data, "V(d6)", 5e-3 + 20e-6) > 4.5);
    assert!(at(data, "V(d7)", 13e-3 + 0.2e-6) < 0.4);
}

/// With 4 bits a read is on D7 to D4 alone, and D3 to D0 are let go: the address, 0, against
/// the pull-ups.
#[test]
fn a_read_by_4_bits_leaves_the_other_pins_alone() {
    let out = run(
        "t\nVCC vcc 0 5\nVE e 0 PULSE(0 5 15m 10n 10n 1u 5m)\nVW rw 0 PWL(0 0 17m 0 17.001m 5)\n\
         R7 d7 0 5k\nR6 d6 0 5k\nR4 d4 0 5k\n\
         X1 0 vcc 0 0 rw e d0 d1 d2 d3 d4 d5 d6 d7 0 0 lcd_16x2\n.tran 0 21m\n",
    );
    let data = &out.runs[0].datasets[0];
    // The first pulse is function set, 2FH: 4 bits. The second reads.
    let read = 20e-3 + 0.5e-6;
    assert!(at(data, "V(d5)", read) < 0.4);
    assert!(at(data, "V(d0)", read) > 4.5);
}

/// With `uic` everything is switched on at time 0: an instruction at 5 ms is lost, one at 11 ms
/// is not. A run from its operating point finds a supply that has been on for long.
#[test]
fn it_starts_busy_when_the_run_switches_it_on() {
    for (time, uic, lost) in [
        ("5m", " uic", 1),
        ("5m", " uic\n.ic V(vcc)=5", 1),
        ("11m", " uic\n.ic V(vcc)=5", 0),
        ("5m", "", 0),
    ] {
        let out = run(&format!(
            "t\nVCC vcc 0 5\nVE e 0 PULSE(0 5 {time} 10n 10n 1u 1)\n\
             X1 0 vcc 0 0 0 e vcc vcc vcc vcc 0 0 0 0 0 0 lcd_16x2\n.tran 0 20m{uic}\n"
        ));
        assert_eq!(out.warnings.len(), lost, "{time}: {:?}", out.warnings);
    }
}

/// With no supply nothing is seen from the instant it is lost, whatever the glass still has.
#[test]
fn a_display_without_its_supply_shows_nothing() {
    let told = screens(
        "t\nVCC vcc 0 PWL(0 5 50m 5 50.1m 0)\n\
         X1 0 vcc 0 0 0 0 0 0 0 0 0 0 0 0 0 0 lcd_16x2\n.tran 0 60m\n",
    );
    assert_eq!(told[0].screen.contrast, 1.0);
    let last = told.last().unwrap();
    assert_eq!(last.screen.contrast, 0.0);
    assert!((50e-3..50.1e-3).contains(&last.time), "{}", last.time);
}

/// A master at 100 kHz that sends `bytes` after each start.
fn i2c(lines: &mut Lines, bytes: &[u8]) {
    let quarter = 2.5e-6;
    lines.set("sda", 5.0);
    lines.wait(quarter);
    lines.set("scl", 5.0);
    lines.wait(2.0 * quarter);
    lines.set("sda", 0.0);
    lines.wait(2.0 * quarter);
    lines.set("scl", 0.0);
    for byte in bytes {
        // The ninth is the acknowledge's: the line is let go.
        for k in 0..9 {
            lines.wait(quarter);
            let one = k == 8 || byte >> (7 - k) & 1 == 1;
            lines.set("sda", if one { 5.0 } else { 0.0 });
            lines.wait(quarter);
            lines.set("scl", 5.0);
            lines.wait(2.0 * quarter);
            lines.set("scl", 0.0);
        }
    }
    lines.wait(quarter);
    lines.set("sda", 0.0);
    lines.wait(quarter);
    lines.set("scl", 5.0);
    lines.wait(2.0 * quarter);
    lines.set("sda", 5.0);
    lines.wait(2.0 * quarter);
}

/// SCPS068K: 0100 and A2 to A0 is its address; the port follows the acknowledge's clock by
/// 4 µs at most; a pin written high is a source of 100 µA or so, one written low sinks 10 mA
/// with 1 V at most.
#[test]
fn an_expander_is_worked_by_its_address() {
    let mut lines = Lines::new(&["sda", "scl"], &[5.0, 5.0]);
    lines.wait(20e-6);
    i2c(&mut lines, &[0x23 << 1, 0b0101_0110]);
    let other = lines.now;
    i2c(&mut lines, &[0x24 << 1, 0xFF]);
    let parts = lines.netlist("4.7k");
    let out = run(&format!(
        "t\nVCC vcc 0 5\n{parts}RL vcc p0 430\nRH p1 0 1k\n\
         X1 vcc vcc 0 p0 p1 p2 p3 0 p4 p5 p6 p7 int scl sda vcc pcf8574\n.tran 0 {}\n",
        lines.now
    ));
    let data = &out.runs[0].datasets[0];
    // The start is 7.5 µs after 20 µs, SCL falls 5 µs later, and the ninth clock rises
    // 85 µs after that; the second byte's 90 µs later still.
    let acknowledged = 20e-6 + 12.5e-6 + 85e-6;
    assert!(at(data, "V(sda)", acknowledged + 2e-6) < 0.4);
    let written = acknowledged + 90e-6;
    assert!(at(data, "V(p3)", written - 1e-6) > 4.0);
    assert!(at(data, "V(p3)", written + 4e-6) < 0.4);
    let end = other - 5e-6;
    let port = |time: f64| -> Vec<bool> {
        let pin = |k: usize| at(data, &format!("V(p{k})"), time) > 2.5;
        (2..8).map(pin).collect()
    };
    assert_eq!(port(end), [true, false, true, false, true, false]);
    // 10 mA into P0 (5 V through 430 Ω, less what it keeps), and P1 into 1 kΩ.
    assert!(at(data, "V(p0)", end) < 1.0);
    let source = at(data, "V(p1)", end) / 1e3;
    assert!((30e-6..310e-6).contains(&source), "{source}");
    // Another address: no acknowledge, and nothing changes.
    let its = other + 12.5e-6 + 85e-6;
    assert!(at(data, "V(sda)", its + 2e-6) > 4.5);
    assert_eq!(port(lines.now - 1e-6), port(end));
}

/// The board on a display's back, by the start of the sheet's Figure 24 in half bytes.
#[test]
fn a_display_on_i2c_shows_what_its_board_is_sent() {
    let mut lines = Lines::new(&["sda", "scl"], &[5.0, 5.0]);
    lines.wait(20e-6);
    let half = |lines: &mut Lines, data: u8, high: u8| {
        let out = high & 0xF0 | 0x08 | data;
        i2c(lines, &[0x3E << 1, out | 4, out]);
    };
    for (high, wait) in [(0x30, 4.2e-3), (0x30, 0.1e-3), (0x30, 0.0), (0x20, 0.0)] {
        half(&mut lines, 0, high);
        lines.wait(wait);
    }
    for (byte, wait) in [
        (0x28, 0.0),
        (0x08, 0.0),
        (0x01, 1.6e-3),
        (0x06, 0.0),
        (0x0C, 0.0),
    ] {
        half(&mut lines, 0, byte);
        half(&mut lines, 0, byte << 4);
        lines.wait(wait);
    }
    for byte in *b"I2C" {
        half(&mut lines, 1, byte);
        half(&mut lines, 1, byte << 4);
    }
    let out = run(&format!(
        "t\nVCC vcc 0 5\n{}X1 0 vcc sda scl lcd_20x4_i2c address=x3E\n\
         X2 0 vcc sda scl lcd_16x2_i2c address=x3E\n.tran 0 {}\n",
        lines.netlist("100"),
        lines.now + 10e-3
    ));
    let data = &out.runs[0].datasets[0];
    let mut told = shown(data);
    told.sort_unstable();
    assert_eq!(
        told,
        [
            "X1:lcd shows \"I2C\" / \"\" / \"\" / \"\"",
            "X2:lcd shows \"I2C\" / \"\""
        ]
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    // The backlights are on: some 20 mA.
    for part in ["x1", "x2"] {
        let light = at(data, &format!("I({part}:backlight)"), lines.now);
        assert!((10e-3..25e-3).contains(&light), "{part}: {light}");
    }
}

/// The port is an input too: what its pins read goes to the bus, the pin P7 first.
#[test]
fn an_expander_reads_its_pins() {
    let mut lines = Lines::new(&["sda", "scl"], &[5.0, 5.0]);
    lines.wait(20e-6);
    i2c(&mut lines, &[0x23 << 1 | 1, 0xFF]);
    // P1, P3, P6 and P7 are held low: 35H.
    let data = run(&format!(
        "t\nVCC vcc 0 5\n{}R1 p1 0 100\nR3 p3 0 100\nR6 p6 0 100\nR7 p7 0 100\n\
         X1 vcc vcc 0 p0 p1 p2 p3 0 p4 p5 p6 p7 int scl sda vcc pcf8574\n.tran 0 {}\n",
        lines.netlist("4.7k"),
        lines.now
    ));
    let data = &data.runs[0].datasets[0];
    // SCL falls after the start at 32.5 µs, rises 5 µs later, and every 10 µs from there.
    let byte = (9..17).fold(0, |byte, k| {
        let high = at(
            data,
            "V(sda)",
            32.5e-6 + 5e-6 + 10e-6 * f64::from(k) + 2.5e-6,
        ) > 2.5;
        byte << 1 | u32::from(high)
    });
    assert_eq!(byte, 0x35, "{byte:02X}");
}

/// Without its supply a chip forgets: the port is high again (its power-on reset), and the
/// display blank, off, and busy for 10 ms once the supply is back.
#[test]
fn a_chip_that_loses_its_supply_starts_again() {
    let mut lines = Lines::new(&["sda", "scl"], &[5.0, 5.0]);
    lines.wait(20e-6);
    i2c(&mut lines, &[0x23 << 1, 0x00]);
    let data = run(&format!(
        "t\nVCC vcc 0 PWL(0 5 1m 5 1.1m 0 2m 0 2.1m 5)\n{}\
         X1 vcc vcc 0 p0 p1 p2 p3 0 p4 p5 p6 p7 int scl sda vcc pcf8574\n.tran 0 3m\n",
        lines.netlist("4.7k")
    ));
    let data = &data.runs[0].datasets[0];
    for k in 0..8 {
        let pin = format!("V(p{k})");
        assert!(at(data, &pin, 0.9e-3) < 0.1, "written low");
        assert!(at(data, &pin, 2.9e-3) > 4.5, "high after its reset");
    }

    // From 20 ms to 22 ms there is no supply. An A sent 5 ms later is lost; a B after 15 ms is
    // taken, in the first place, and shows alone once the display is turned on again.
    let mut lines = Lines::new(&PINS, &[0.0; 10]);
    lines.wait(11e-3);
    for (data, byte) in [(false, 0x0C), (true, b'H'), (true, b'I')] {
        write(&mut lines, data, byte, 40e-6);
    }
    lines.wait(27e-3 - lines.now);
    write(&mut lines, true, b'A', 0.0);
    lines.wait(37e-3 - lines.now);
    write(&mut lines, true, b'B', 7e-3);
    write(&mut lines, false, 0x0C, 0.0);
    let out = run(&format!(
        "t\nVCC vcc 0 PWL(0 5 20m 5 20.1m 0 22m 0 22.1m 5)\n{}\
         X1 0 vcc 0 rs 0 e d0 d1 d2 d3 d4 d5 d6 d7 0 0 lcd_16x2\n.tran 0 60m\n",
        lines.netlist("10k")
    ));
    assert_eq!(
        shown(&out.runs[0].datasets[0]),
        [
            "X1:lcd shows \"HI\" / \"\"",
            "X1:lcd shows \"\" / \"\"",
            "X1:lcd shows \"B\" / \"\""
        ]
    );
    let blank = |e: &&simf_core::Event| e.what.contains("shows \"\"");
    let blank = out.runs[0].datasets[0].events.iter().find(blank).unwrap();
    assert!((20e-3..20.1e-3).contains(&blank.time), "{}", blank.time);
    let lost = |w: &&String| w.contains("10 ms after its supply comes up");
    assert_eq!(out.warnings.iter().filter(lost).count(), 1);
}

/// 0FH turns on the display, its cursor and its blinking: the first character is all dots
/// for 409.6 ms · 250/270 (p. 27, at the 270 kHz of the times), then only its cursor; and
/// each change comes at its time although nothing else happens in the circuit.
#[test]
fn a_blinking_cursor_blinks_at_its_times() {
    let told = screens(
        "t\nVCC vcc 0 5\nVE e 0 PWL(0 0 20m 0 20.001m 5 20.011m 5 20.012m 0)\n\
         X1 0 vcc 0 0 0 e vcc vcc vcc vcc 0 0 0 0 0 0 lcd_16x2\n.tran 0 20\n",
    );
    let half = 0.4096 * 250.0 / 270.0;
    let line = [0, 0, 0, 0, 0, 0, 0, 0x1F];
    let on: Vec<_> = told.iter().filter(|e| e.time > 20e-3).collect();
    assert_eq!(on.len(), 1 + (20.0 / half) as usize, "{}", on.len());
    assert_eq!(on[0].screen.cells[0], line);
    for (k, event) in on.iter().enumerate().skip(1) {
        let wanted = k as f64 * half;
        assert!((event.time - wanted).abs() < 1e-6, "{k}: {}", event.time);
        let cell = if k % 2 == 1 { [0x1F; 8] } else { line };
        assert_eq!(event.screen.cells[0], cell, "{k}");
        assert!(event.screen.cells[1..].iter().all(|c| *c == [0; 8]));
    }
}

/// A PWM on VO is seen as its mean: at a quarter of the time high, 5 V − 1.25 V, which is
/// 3.75 V on the glass, five sixths of the contrast; and it does not flicker.
#[test]
fn a_pwm_on_the_contrast_dims_it() {
    let told = screens(
        "t\nVCC vcc 0 5\nVO vo 0 PULSE(0 5 0 1u 1u 0.51m 2.04m)\n\
         X1 0 vcc vo 0 0 0 0 0 0 0 0 0 0 0 0 0 lcd_16x2\n.tran 0 0.8\n",
    );
    let last = told.last().unwrap();
    assert!((last.screen.contrast - 5.0 / 6.0).abs() < 1.0 / 16.0);
    assert!(last.time < 0.4, "it goes on changing at {}", last.time);
}

/// What is wrong in a `[[chip]]` is told at its line, when a circuit uses it.
#[test]
fn a_wrong_chip_is_refused_with_what_to_change() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("chips");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, chip, needle) in [
        ("model", "model = \"z80\"", "there is no chip `z80`"),
        (
            "pin",
            "model = \"pcf8574\"\nconnect = { p8 = \"a\" }",
            "no pin `p8`",
        ),
        (
            "open",
            "model = \"pcf8574\"",
            "the pin `vdd` is not connected",
        ),
        (
            "missing",
            "model = \"pcf8574\"\nconnect = { ALL }",
            "give its parameter `base`",
        ),
        (
            "base",
            "model = \"pcf8574\"\nconnect = { ALL }\nparameters = { base = 33 }",
            "`base` is 32 (0x20) or 56 (0x38), not 33",
        ),
        (
            "other",
            "model = \"pcf8574\"\nconnect = { ALL }\nparameters = { base = 32, rows = 2 }",
            "no parameter `rows`",
        ),
        (
            "rows",
            "model = \"hd44780\"\nconnect = { LCD }\nparameters = { columns = 16, rows = 3 }",
            "`rows` is 1, 2 or 4, not 3",
        ),
    ] {
        let pins = "vdd gnd scl sda a0 a1 a2 p0 p1 p2 p3 p4 p5 p6 p7";
        let all: Vec<String> = pins.split(' ').map(|p| format!("{p} = \"a\"")).collect();
        let pins = "vdd gnd vo e rs rw db0 db1 db2 db3 db4 db5 db6 db7";
        let lcd: Vec<String> = pins.split(' ').map(|p| format!("{p} = \"a\"")).collect();
        let text = format!(
            "format = 1\n[component]\nname = \"c_{name}\"\npins = [\"a\"]\n[[chip]]\nname = \"chip\"\n{}\n",
            chip.replace("ALL", &all.join(", "))
                .replace("LCD", &lcd.join(", "))
        );
        std::fs::write(dir.join(format!("c_{name}.toml")), text).unwrap();
        let netlist = format!("t\nX1 a c_{name}\nR1 a 0 1k\n.op\n");
        let error = parse_with(&netlist, &dir, &ParseOptions::default())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(needle) && error.contains("[[chip]] `chip`"),
            "{error}"
        );
    }
}

/// A `[screen]` is of a chip with a display, its own or a subcomponent's.
#[test]
fn a_screen_of_no_display_is_refused() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("screens");
    std::fs::create_dir_all(&dir).unwrap();
    let pins = "vdd gnd scl sda a0 a1 a2 p0 p1 p2 p3 p4 p5 p6 p7";
    let all: Vec<String> = pins.split(' ').map(|p| format!("{p} = \"a\"")).collect();
    let own = format!(
        "[[chip]]\nname = \"io\"\nmodel = \"pcf8574\"\nconnect = {{ {} }}\nparameters = {{ base = 32 }}\n",
        all.join(", ")
    );
    let pins = "gnd vcc sda scl";
    let all: Vec<String> = pins.split(' ').map(|p| format!("{p} = \"a\"")).collect();
    let nested = format!(
        "[[subcomponent]]\nname = \"sub\"\ncomponent = \"lcd_16x2_i2c\"\nconnect = {{ {} }}\n",
        all.join(", ")
    );
    for (name, part, chip, needle) in [
        ("own", &own, "io", Some("`io` is a pcf8574")),
        ("other", &nested, "sub:expander", Some("is a pcf8574")),
        ("none", &nested, "sub:nothing", Some("is not a [[chip]]")),
        ("right", &nested, "sub:lcd", None),
    ] {
        let text = format!(
            "format = 1\n[component]\nname = \"s_{name}\"\npins = [\"a\"]\n{part}\
             [symbol]\npins = [{{ name = \"a\", at = [0, 0] }}]\n\
             [screen]\nchip = \"{chip}\"\narea = [[1, 1], [5, 2]]\ncolor = \"#102030\"\n"
        );
        std::fs::write(dir.join(format!("s_{name}.toml")), text).unwrap();
        let netlist = format!("t\nX1 a s_{name}\nR1 a 0 1k\n.op\n");
        let found = parse_with(&netlist, &dir, &ParseOptions::default());
        match needle {
            None => assert!(found.is_ok(), "{}", found.unwrap_err()),
            Some(needle) => {
                let error = found.unwrap_err().to_string();
                assert!(error.contains(needle), "{error}");
            }
        }
    }
}
