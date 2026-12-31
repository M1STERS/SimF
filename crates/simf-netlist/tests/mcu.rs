//! Microcontrollers in netlists: the shipped ATmega328P on an `X` line, its firmware and
//! fuses, a microcontroller in a component file of one's own, and the circuits it runs
//! in. The programs are ours, in `tests/avr` (assembled with avr-gcc's binutils):
//! `blink` toggles PB5 every 16 000 cycles, `follow` copies port D to port B, and
//! `buttons` toggles PB0 on INT0 (PD2 falling) and PB1 on PD3's pin change interrupt,
//! `unmodeled` writes OSCCAL and a reserved address, and `eeprom` shows the EEPROM's
//! byte 0 on port D.
//!
//! The clock is 16 MHz, a tick (half its period) 31.25 ns. Most tests take
//! `lfuse=0xC0`, an external clock with the shortest start-up (20 CK): the program
//! starts at tick 40.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use simf_avr::electrical;
use simf_core::Dataset;
use simf_netlist::arduino::{self, Lookup, Ran, Runner};
use simf_netlist::{
    ElementKind, McuSpec, Netlist, ParseError, ParseOptions, RunSettings, Simulation,
    parse_file_with, simulate, simulate_with,
};

/// Half a period of the 16 MHz clock.
const TICK: f64 = 0.5 / 16e6;
const NS: f64 = 1e-9;
/// The tick the program starts at with `lfuse=0xC0`.
const T0: u64 = 40;

/// The ATmega328P's pins, in the order of its `X` line (DIP-28).
const PINS: [&str; 28] = [
    "pc6", "pd0", "pd1", "pd2", "pd3", "pd4", "vcc", "gnd", "pb6", "pb7", "pd5", "pd6", "pd7",
    "pb0", "pb1", "pb2", "pb3", "pb4", "pb5", "avcc", "aref", "gnd2", "pc0", "pc1", "pc2", "pc3",
    "pc4", "pc5",
];

fn programs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/avr")
}

/// The folder of a test's files (see [`folder`]).
fn folder_of(test: &str) -> PathBuf {
    std::env::temp_dir().join(format!("simf-netlist-mcu-{test}-{}", std::process::id()))
}

/// A fresh folder for a test's files, with the programs' `.hex` files in it.
fn folder(test: &str) -> PathBuf {
    let dir = folder_of(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for program in ["blink", "follow", "buttons", "unmodeled", "eeprom"] {
        let hex = format!("{program}.hex");
        std::fs::copy(programs().join(&hex), dir.join(&hex)).unwrap();
    }
    dir
}

/// Writes `files` (paths relative to the folder) and the netlist `main.cir` in a fresh
/// folder, and parses the netlist, with the folder `parts` as a library. No arduino-cli
/// is found: these tests never run the machine's.
fn parse_in(test: &str, files: &[(&str, &str)], main: &str) -> Result<Netlist, ParseError> {
    parse_with(test, files, main, None)
}

/// As [`parse_in`], with `runner` standing in for arduino-cli, found in PATH, if given.
fn parse_with(
    test: &str,
    files: &[(&str, &str)],
    main: &str,
    runner: Option<Arc<dyn Runner>>,
) -> Result<Netlist, ParseError> {
    let dir = folder(test);
    for (file, text) in files {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    std::fs::write(dir.join("main.cir"), main).unwrap();
    let lookup = match runner {
        Some(_) => {
            // A program file for the lookup to find; the runner runs instead of it.
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join(arduino::PROGRAM), "").unwrap();
            Lookup {
                path: vec![bin],
                ..Lookup::default()
            }
        }
        None => Lookup::default(),
    };
    let options = ParseOptions {
        libraries: vec![dir.join("parts")],
        firmware: arduino::Settings {
            cli: None,
            cache: Some(dir.join("cache")),
            lookup: Some(lookup),
            runner,
            ..Default::default()
        },
        live: Vec::new(),
        pin_currents: Vec::new(),
        ..ParseOptions::default()
    };
    parse_file_with(dir.join("main.cir"), &options)
}

fn netlist(test: &str, files: &[(&str, &str)], main: &str) -> Netlist {
    parse_in(test, files, main).unwrap_or_else(|e| panic!("{e}"))
}

fn parse_error(test: &str, files: &[(&str, &str)], main: &str) -> ParseError {
    match parse_in(test, files, main) {
        Ok(_) => panic!("{test}: the netlist parsed"),
        Err(e) => e,
    }
}

fn run(netlist: &Netlist) -> Simulation {
    simulate(netlist).unwrap_or_else(|e| panic!("{e}"))
}

/// An `X` line for an ATmega328P named `name`: each I/O pin on the node of its name
/// after `prefix` (`pb5`, or `a_pb5` with the prefix `a_`), VCC and AVCC on `vcc`, both
/// grounds on 0, unless `nodes` puts a pin elsewhere; then `parameters`.
fn chip(name: &str, prefix: &str, nodes: &[(&str, &str)], parameters: &str) -> String {
    let fields: Vec<String> = PINS
        .iter()
        .map(|&pin| {
            if let Some((_, node)) = nodes.iter().find(|(p, _)| *p == pin) {
                return node.to_string();
            }
            match pin {
                "vcc" | "avcc" => "vcc".to_string(),
                "gnd" | "gnd2" => "0".to_string(),
                _ => format!("{prefix}{pin}"),
            }
        })
        .collect();
    format!("{name} {} atmega328p {parameters}\n", fields.join(" "))
}

fn signal<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| {
            let names: Vec<_> = ds.signals.iter().map(|s| s.name.as_str()).collect();
            panic!("no {name} in {names:?}")
        })
        .values
}

fn times(ds: &Dataset) -> &[f64] {
    &ds.axis.as_ref().unwrap().values
}

/// The value of `name` at `time`, interpolated linearly.
fn at(ds: &Dataset, name: &str, time: f64) -> f64 {
    let (t, v) = (times(ds), signal(ds, name));
    let k = t.partition_point(|&x| x < time).clamp(1, t.len() - 1);
    v[k - 1] + (v[k] - v[k - 1]) * (time - t[k - 1]) / (t[k] - t[k - 1])
}

/// Every time `name` crosses `level`, interpolated linearly, and whether it rises there.
fn crossings(ds: &Dataset, name: &str, level: f64) -> Vec<(f64, bool)> {
    let (t, v) = (times(ds), signal(ds, name));
    (1..t.len())
        .filter_map(|k| {
            let (a, b) = (v[k - 1] - level, v[k] - level);
            (a < 0.0 && b >= 0.0 || a >= 0.0 && b < 0.0)
                .then(|| (t[k - 1] + (t[k] - t[k - 1]) * a / (a - b), b > a))
        })
        .collect()
}

/// Asserts that `name` crosses `level` exactly at `ticks`, alternately rising and
/// falling from `rising`, and nowhere else: a pin's change is a step, so the node
/// crosses within the solver's short step after it.
fn changes_at(ds: &Dataset, name: &str, level: f64, rising: bool, ticks: &[u64]) {
    let found = crossings(ds, name, level);
    let expected: Vec<(f64, bool)> = ticks
        .iter()
        .enumerate()
        .map(|(k, &t)| (t as f64 * TICK, rising == (k % 2 == 0)))
        .collect();
    let shown = |list: &[(f64, bool)]| -> Vec<String> {
        list.iter()
            .map(|&(t, up)| format!("{:.4} ticks {}", t / TICK, if up { "up" } else { "down" }))
            .collect()
    };
    assert_eq!(
        found.len(),
        expected.len(),
        "{name}: found {:?}, expected {:?}",
        shown(&found),
        shown(&expected)
    );
    for (&(t, up), &(want, want_up)) in found.iter().zip(&expected) {
        assert!(
            up == want_up && t >= want && t - want < NS,
            "{name}: found {:?}, expected {:?}",
            shown(&found),
            shown(&expected)
        );
    }
}

/// The tick at which an input crossing at `time` changes: the first at or after it (a
/// time within 1e-12 of a tick, relatively, is that tick).
fn tick_of(time: f64) -> u64 {
    let x = time / TICK;
    let nearest = x.round();
    if (x - nearest).abs() <= 1e-12 * x.max(1.0) {
        nearest as u64
    } else {
        x.ceil() as u64
    }
}

/// The tick at which `buttons` toggles its pin for an input that changes at `tick`
/// while it sleeps: latched at the falling edge of the clock at or after it (the odd
/// ticks), the flag 5 ticks later, 4 cycles to wake and 4 to enter the interrupt (as
/// in simf-avr's sleep tests), the vector's JMP (3 cycles) and the routine's SBI (2).
fn isr_change(tick: u64) -> u64 {
    (tick | 1) + 5 + 8 + 8 + 6 + 4
}

const FAST: &str = "lfuse=0xC0";

// -----------------------------------------------------------------------------------
// Parsing: text values, firmware, fuses
// -----------------------------------------------------------------------------------

#[test]
fn a_text_value_is_written_with_or_without_quotes() {
    // Quotes keep spaces and `=` in a file's name.
    let blink = std::fs::read_to_string(programs().join("blink.hex")).unwrap();
    for (test, value) in [
        ("bare", "blink.hex"),
        ("quoted", "\"blink.hex\""),
        ("spaces", "\"my blink=1.hex\""),
        // The extension in any case.
        ("upper", "PROGRAM.HEX"),
    ] {
        let main = format!(
            "t\nVCC vcc 0 5\n{}.tran 0 2u\n",
            chip("X1", "", &[], &format!("firmware={value} {FAST}"))
        );
        let files = [("my blink=1.hex", blink.as_str()), ("PROGRAM.HEX", &blink)];
        let netlist = netlist(test, &files, &main);
        let ds = &run(&netlist).runs[0].datasets[0];
        assert!(at(ds, "V(pb5)", 1.9e-6) > 4.9, "{test}");
    }
}

#[test]
fn the_firmware_is_found_next_to_the_file_of_its_x_line() {
    let blink = std::fs::read_to_string(programs().join("blink.hex")).unwrap();
    let included = chip("X1", "", &[], &format!("firmware=fw.hex {FAST}"));
    let main = "t\nVCC vcc 0 5\n.include sub/chip.cir\n.tran 0 2u\n";
    // Next to the included file that has the `X` line.
    let parsed = netlist(
        "included",
        &[("sub/chip.cir", &included), ("sub/fw.hex", &blink)],
        main,
    );
    assert!(at(&run(&parsed).runs[0].datasets[0], "V(pb5)", 1.9e-6) > 4.9);
    // Not next to the netlist.
    let e = parse_error(
        "not_included",
        &[("sub/chip.cir", &included), ("fw.hex", &blink)],
        main,
    );
    assert_eq!((e.line, e.file.as_deref()), (1, Some("sub/chip.cir")));
    assert!(
        e.message.contains("cannot read the firmware `fw.hex`")
            && e.message
                .contains(&format!("sub{}fw.hex", std::path::MAIN_SEPARATOR)),
        "{e}"
    );
}

/// A case of `firmware_errors`: its name, the netlist, the file and line of the error
/// (`None`: the netlist), and what its message says.
type FirmwareCase = (
    &'static str,
    String,
    Option<&'static str>,
    usize,
    &'static [&'static str],
);

#[test]
fn firmware_errors() {
    let x = |parameters: &str| {
        format!(
            "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
            chip("X1", "", &[], parameters)
        )
    };
    // A good record, a bad checksum on line 2, the end.
    let bad = ":02000000FFCF30\n:02000200FFCF00\n:00000001FF\n";
    const NOT_FOUND: &str = "arduino-cli was not found, and SimF compiles source code with it";
    let cases: [FirmwareCase; 14] = [
        (
            "missing",
            x(FAST),
            None,
            3,
            &[
                "`X1` needs `firmware=`",
                "the component `atmega328p` has no default for it",
            ],
        ),
        (
            "no_file",
            x(&format!("firmware=nope.hex {FAST}")),
            None,
            3,
            &["cannot read the firmware `nope.hex`"],
        ),
        (
            "bad_hex",
            x(&format!("firmware=bad.hex {FAST}")),
            Some("bad.hex"),
            2,
            &["checksum"],
        ),
        (
            "source",
            x(&format!("firmware=blink.ino {FAST}")),
            None,
            3,
            &["the firmware `blink.ino`: ", NOT_FOUND, "SIMF_ARDUINO_CLI"],
        ),
        (
            "other",
            x(&format!("firmware=blink.bin {FAST}")),
            None,
            3,
            &[
                "the firmware `blink.bin` must be source code (a sketch folder, a `.ino`, `.cpp` or `.c`) or an Intel HEX file (`.hex`)",
            ],
        ),
        (
            "c",
            x(&format!("firmware=main.c {FAST}")),
            None,
            3,
            &["the firmware `main.c`: ", NOT_FOUND],
        ),
        (
            "cpp",
            x(&format!("firmware=main.cpp {FAST}")),
            None,
            3,
            &["the firmware `main.cpp`: ", NOT_FOUND],
        ),
        (
            "folder",
            x(&format!("firmware=sketch {FAST}")),
            None,
            3,
            &["the firmware `sketch`: ", NOT_FOUND],
        ),
        (
            "no_source",
            x(&format!("firmware=nope.ino {FAST}")),
            None,
            3,
            &["cannot find the firmware `nope.ino`"],
        ),
        (
            // A sketch folder's name mistyped.
            "no_folder",
            x(&format!("firmware=sketsh {FAST}")),
            None,
            3,
            &["cannot find the firmware `sketsh`"],
        ),
        (
            "not_a_sketch",
            x(&format!("firmware=notes {FAST}")),
            None,
            3,
            &[
                "the firmware `notes`: the folder `",
                "is not an Arduino sketch: it has no `notes.ino`",
            ],
        ),
        (
            "empty_board",
            x(&format!("firmware=blink.ino board=\"\" {FAST}")),
            None,
            3,
            &["the board is empty: give its FQBN, such as arduino:avr:uno"],
        ),
        (
            "empty",
            x(&format!("firmware=\"\" {FAST}")),
            None,
            3,
            &[
                "the firmware's name is empty: give its source code (a sketch folder, a `.ino`, `.cpp` or `.c`) or its `.hex` file",
            ],
        ),
        (
            "unclosed",
            x(&format!("firmware=\"blink.hex {FAST}")),
            None,
            3,
            &["missing closing quote in `X1 "],
        ),
    ];
    for (test, main, file, line, needles) in cases {
        let e = parse_error(
            test,
            &[
                ("bad.hex", bad),
                ("blink.ino", ""),
                ("blink.bin", ""),
                ("main.c", ""),
                ("main.cpp", ""),
                ("sketch/sketch.ino", ""),
                ("notes/readme.txt", ""),
            ],
            &main,
        );
        assert_eq!(e.line, line, "{test}: {e}");
        match file {
            Some(file) => assert!(
                e.file.as_deref().is_some_and(|f| f.ends_with(file)),
                "{test}: {e}"
            ),
            None => assert_eq!(e.file, None, "{test}: {e}"),
        }
        for needle in needles {
            assert!(e.message.contains(needle), "{test}: `{e}` lacks `{needle}`");
        }
    }
}

/// An EEPROM image: byte 0 = 0xA5, then the end.
const EEP: &str = ":01000000A55A\n:00000001FF\n";

#[test]
fn an_eeprom_file_preloads_the_eeprom() {
    // eeprom.hex shows byte 0 on port D from tick T0 + 20: 0xA5 from the file, 0xFF
    // (erased) without one, or with an empty name.
    for (parameter, byte) in [
        ("eeprom=data.eep ", 0xa5u8),
        ("", 0xff),
        ("eeprom=\"\" ", 0xff),
    ] {
        let main = format!(
            "t\nVCC vcc 0 5\n{}.tran 0 3u\n",
            chip(
                "X1",
                "",
                &[],
                &format!("firmware=eeprom.hex {parameter}{FAST}")
            )
        );
        let ds = &run(&netlist("eeprom_file", &[("data.eep", EEP)], &main)).runs[0].datasets[0];
        for bit in 0..8 {
            let rises: &[u64] = if byte & 1 << bit != 0 {
                &[T0 + 20]
            } else {
                &[]
            };
            changes_at(ds, &format!("V(pd{bit})"), 2.5, true, rises);
        }
    }
}

#[test]
fn eeprom_file_errors() {
    let x = |parameters: &str| {
        format!(
            "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
            chip(
                "X1",
                "",
                &[],
                &format!("firmware=eeprom.hex {parameters} {FAST}")
            )
        )
    };
    // Line 2 writes byte 0x400, past the 1 KB EEPROM.
    let past = ":01000000A55A\n:0104000000FB\n:00000001FF\n";
    let bad = ":01000000A500\n:00000001FF\n";
    let cases: [FirmwareCase; 3] = [
        (
            "no_eeprom_file",
            x("eeprom=nope.eep"),
            None,
            3,
            &["cannot read the EEPROM's file `nope.eep`"],
        ),
        (
            "eeprom_past",
            x("eeprom=past.eep"),
            Some("past.eep"),
            2,
            &["the EEPROM: ", "past the end of the EEPROM"],
        ),
        (
            "eeprom_checksum",
            x("eeprom=bad.eep"),
            Some("bad.eep"),
            1,
            &["the EEPROM: ", "checksum"],
        ),
    ];
    for (test, main, file, line, needles) in cases {
        let e = parse_error(test, &[("past.eep", past), ("bad.eep", bad)], &main);
        assert_eq!(e.line, line, "{test}: {e}");
        match file {
            Some(file) => assert!(
                e.file.as_deref().is_some_and(|f| f.ends_with(file)),
                "{test}: {e}"
            ),
            None => assert_eq!(e.file, None, "{test}: {e}"),
        }
        for needle in needles {
            assert!(e.message.contains(needle), "{test}: `{e}` lacks `{needle}`");
        }
    }
}

#[test]
fn fuse_and_clock_errors() {
    let cases: [(&str, &str); 9] = [
        (
            "tosc=0",
            "the timer crystal (tosc) must be a positive frequency, got 0 Hz",
        ),
        (
            "lfuse=0xC0 tosc=\"32k\"",
            "`tosc` is a number: write it without quotes",
        ),
        (
            "lfuse=0xZZ",
            "`lfuse=0xZZ`: a fuse byte is written in hexadecimal (0xFF) or decimal (255)",
        ),
        ("lfuse=0x100", "`lfuse=0x100`: a fuse byte is at most 0xFF"),
        ("lfuse=0xC1", "CKSEL3:0 = 0001 is reserved in the datasheet"),
        (
            "lfuse=0xE2",
            "the fuses select the InternalRc oscillator, which runs at 8000000 Hz, but the clock is 16000000 Hz",
        ),
        (
            "lfuse=0x80",
            "CKOUT (lfuse bit 6) puts the clock on PB0, which SimF does not model",
        ),
        (
            "lfuse=0xC0 clock=\"16Meg\"",
            "`clock` is a number: write it without quotes",
        ),
        (
            "lfuse=0xC0 fuse=1",
            "the component `atmega328p` has no parameter `fuse`",
        ),
    ];
    for (k, (parameters, needle)) in cases.into_iter().enumerate() {
        let main = format!(
            "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
            chip("X1", "", &[], &format!("firmware=blink.hex {parameters}"))
        );
        let e = parse_error(&format!("fuses{k}"), &[], &main);
        assert_eq!((e.line, e.file.as_deref()), (3, None), "{parameters}: {e}");
        assert!(
            e.message.contains(needle),
            "{parameters}: `{e}` lacks `{needle}`"
        );
    }
}

/// A component of one's own with a microcontroller in it: VCC, ground and PB5 as pins,
/// the other pins of the model on internal nodes, `firmware` and `fuse` as text.
fn own_chip(mcu: &str) -> String {
    let inner: Vec<String> = PINS
        .iter()
        .filter(|p| !matches!(**p, "vcc" | "gnd" | "pb5" | "avcc" | "aref" | "gnd2"))
        .map(|p| format!("\"{p}\""))
        .collect();
    format!(
        "format = 1\n[component]\nname = \"mychip\"\ndescription = \"A chip\"\n\
         pins = [\"vcc\", \"gnd\", \"pb5\"]\nnodes = [{}]\n[parameters]\n\
         fw = {{ type = \"text\", default = \"fw.hex\", description = \"The program\" }}\n\
         fuse = {{ type = \"text\", default = \"0xC0\", description = \"The low fuse\" }}\n\
         clock = {{ default = \"8Meg\", description = \"The clock\" }}\n\
         {mcu}",
        inner.join(", ")
    )
}

#[test]
fn a_microcontroller_of_ones_own_is_checked_against_its_model() {
    // Line 11 of the file: the `[[mcu]]` table, after the 10 lines of `own_chip`.
    let good = "[[mcu]]\nname = \"u1\"\nmodel = \"atmega328p\"\nconnect = { avcc = \"vcc\" }\n\
                parameters = { firmware = \"fw\", lfuse = \"fuse\", clock = \"clock * 2\" }\n";
    let blink = std::fs::read_to_string(programs().join("blink.hex")).unwrap();
    let main = "t\nVCC vcc 0 5\nX1 vcc 0 out mychip\nR1 out 0 10k\n.tran 0 2u\n";
    let parsed = netlist(
        "own",
        &[
            ("parts/mychip.toml", &own_chip(good)),
            ("parts/fw.hex", &blink),
        ],
        main,
    );
    // Its default program is next to its file; its clock 16 MHz.
    let ds = &run(&parsed).runs[0].datasets[0];
    changes_at(ds, "V(out)", 2.5, true, &[T0 + 8]);

    let cases: [(&str, &str, &[&str]); 7] = [
        (
            "model = \"atmega328p\"",
            "model = \"atmega329\"",
            &[
                "there is no microcontroller model `atmega329`",
                "SimF has atmega328p",
            ],
        ),
        (
            "connect = { avcc = \"vcc\" }",
            "connect = { avcc = \"vcc\", pz9 = \"vcc\" }",
            &[
                "the model atmega328p has no pin `pz9`",
                "its pins are pc6, pd0",
            ],
        ),
        (
            "connect = { avcc = \"vcc\" }",
            "connect = { }",
            &[
                "the pin `avcc` of the model atmega328p is not connected: name it in `connect`, or give the component a pin or node `avcc`",
            ],
        ),
        (
            "clock = \"clock * 2\"",
            "clock = \"clock * 2\", flash = \"fw\"",
            &[
                "the model atmega328p has no parameter `flash`",
                "its parameters are firmware, board, clock, tosc, lfuse, hfuse, efuse, eeprom",
            ],
        ),
        (
            "firmware = \"fw\"",
            "firmware = \"clock\"",
            &[
                "the parameter `firmware` of [[mcu]] `u1` is text: give it the name of a text parameter of `mychip`",
            ],
        ),
        (
            "lfuse = \"fuse\", clock = \"clock * 2\"",
            "lfuse = \"fuse\", clock = \"fw\"",
            &["the parameter `clock` of [[mcu]] `u1` is a number, but `fw` is a text parameter"],
        ),
        (
            "firmware = \"fw\", ",
            "",
            &[
                "[[mcu]] `u1`: give the model's parameter `firmware` in `parameters`; it has no default",
            ],
        ),
    ];
    for (k, (old, new, needles)) in cases.into_iter().enumerate() {
        assert!(good.contains(old), "{old}");
        let file = own_chip(&good.replacen(old, new, 1));
        let e = parse_error(
            &format!("own{k}"),
            &[("parts/mychip.toml", &file), ("parts/fw.hex", &blink)],
            main,
        );
        assert!(
            e.file
                .as_deref()
                .is_some_and(|f| f.ends_with("mychip.toml")),
            "{new}: {e}"
        );
        assert!((11..=15).contains(&e.line), "{new}: {e}");
        for needle in needles {
            assert!(e.message.contains(needle), "{new}: `{e}` lacks `{needle}`");
        }
    }

    // A timer crystal that is not a frequency is the instance's, as a wrong clock is: at
    // the X line, not at the fuse whose default (line 9 of the file) is fine.
    let file = own_chip(&good.replacen(
        "clock = \"clock * 2\"",
        "clock = \"clock * 2\", tosc = \"0\"",
        1,
    ));
    let e = parse_error(
        "own_tosc",
        &[("parts/mychip.toml", &file), ("parts/fw.hex", &blink)],
        main,
    );
    assert_eq!((e.line, e.file.as_deref()), (3, None), "{e}");
    assert!(
        e.message
            .contains("the timer crystal (tosc) must be a positive frequency, got 0 Hz"),
        "{e}"
    );

    // An error in a text that a default gives is at the default's line: the program's
    // on line 8, the fuse's on line 9.
    for (k, (old, new, line, needle)) in [
        (
            "\"fw.hex\"",
            "\"nope.hex\"",
            8,
            "cannot read the firmware `nope.hex`",
        ),
        (
            "\"0xC0\"",
            "\"0xZZ\"",
            9,
            "`lfuse=0xZZ`: a fuse byte is written in hexadecimal",
        ),
        (
            "\"0xC0\"",
            "\"0xC1\"",
            9,
            "CKSEL3:0 = 0001 is reserved in the datasheet",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let file = own_chip(good).replacen(old, new, 1);
        let e = parse_error(
            &format!("own_default{k}"),
            &[("parts/mychip.toml", &file), ("parts/fw.hex", &blink)],
            main,
        );
        assert!(
            e.file
                .as_deref()
                .is_some_and(|f| f.ends_with("mychip.toml"))
                && e.line == line,
            "{new}: {e}"
        );
        assert!(e.message.contains(needle), "{new}: `{e}` lacks `{needle}`");
    }
}

#[test]
fn a_board_component_passes_its_firmware_on() {
    // A board: the shipped chip as a subcomponent, its other pins on internal nodes.
    let inner: Vec<&str> = PINS
        .iter()
        .copied()
        .filter(|p| !matches!(*p, "vcc" | "gnd" | "pb5" | "avcc" | "gnd2"))
        .collect();
    let mut connect: Vec<String> = inner.iter().map(|p| format!("{p} = \"{p}\"")).collect();
    connect.extend(
        [
            "vcc = \"vcc\"",
            "avcc = \"vcc\"",
            "gnd = \"0\"",
            "gnd2 = \"0\"",
            "pb5 = \"out\"",
        ]
        .map(String::from),
    );
    let quoted: Vec<String> = inner.iter().map(|p| format!("\"{p}\"")).collect();
    let board = format!(
        "format = 1\n[component]\nname = \"board\"\ndescription = \"A board\"\n\
         pins = [\"vcc\", \"out\"]\nnodes = [{}]\n[parameters]\n\
         firmware = {{ type = \"text\", default = \"fw.hex\", description = \"The program\" }}\n\
         fuse = {{ type = \"text\", default = \"0xC0\", description = \"The low fuse\" }}\n\
         [[subcomponent]]\nname = \"u1\"\ncomponent = \"atmega328p\"\nconnect = {{ {} }}\n\
         parameters = {{ firmware = \"firmware\", lfuse = \"fuse\" }}\n",
        quoted.join(", "),
        connect.join(", ")
    );
    let blink = std::fs::read_to_string(programs().join("blink.hex")).unwrap();
    // The default program is next to the board's file; one given on the `X` line, next
    // to the netlist.
    let main = "t\nVCC vcc 0 5\nX1 vcc out1 board\nX2 vcc out2 board firmware=\"blink.hex\"\n\
                R1 out1 0 10k\nR2 out2 0 10k\n.tran 0 2u\n";
    let parsed = netlist(
        "board",
        &[("parts/board.toml", &board), ("parts/fw.hex", &blink)],
        main,
    );
    let ds = &run(&parsed).runs[0].datasets[0];
    changes_at(ds, "V(out1)", 2.5, true, &[T0 + 8]);
    changes_at(ds, "V(out2)", 2.5, true, &[T0 + 8]);

    // A fuse that the X line gives through the board is wrong at the X line, not in the
    // board's file, whose `[[subcomponent]]` passes it on.
    let main = "t\nVCC vcc 0 5\nX1 vcc out board\nX3 vcc out3 board fuse=0xC1\n.tran 0 1u\n";
    let e = parse_error(
        "board_fuse",
        &[("parts/board.toml", &board), ("parts/fw.hex", &blink)],
        main,
    );
    assert_eq!((e.line, e.file.as_deref()), (4, None), "{e}");
    assert!(e.message.contains("CKSEL3:0 = 0001 is reserved"), "{e}");
}

#[test]
fn a_chip_in_a_subcircuit() {
    let main = format!(
        "t\n.subckt board vcc led\n{}R1 led 0 10k\n.ends\nVCC vcc 0 5\nXB vcc out board\n\
         .tran 0 2u\n",
        chip(
            "X1",
            "",
            &[("pb5", "led")],
            &format!("firmware=blink.hex {FAST}")
        )
    );
    let ds = &run(&netlist("subckt", &[], &main)).runs[0].datasets[0];
    changes_at(ds, "V(out)", 2.5, true, &[T0 + 8]);
    // Its other pins are the subcircuit's nodes, AREF's too.
    assert!(ds.signal("V(xb:pb4)").is_some());
    assert!(ds.signal("V(xb:aref)").is_some());
    assert!(ds.signal("V(aref)").is_none());
}

#[test]
fn the_shipped_defaults_are_the_uno_s() {
    let def = simf_components::Library::new(Vec::new())
        .load("atmega328p")
        .unwrap()
        .unwrap();
    let default = |name: &str| def.parameter(name).unwrap().default.clone().unwrap().text;
    let uno = simf_avr::Config::uno();
    assert_eq!(
        simf_netlist::parse_value(&default("clock")),
        Some(uno.clock)
    );
    // The timer crystal: a watch crystal, 32 768 Hz exactly.
    assert_eq!(simf_netlist::parse_value(&default("tosc")), Some(uno.tosc));
    assert_eq!(uno.tosc, 32768.0);
    let byte = |text: String| u8::from_str_radix(text.trim_start_matches("0x"), 16).unwrap();
    assert_eq!(byte(default("lfuse")), uno.fuses.low);
    assert_eq!(byte(default("hfuse")), uno.fuses.high);
    assert_eq!(byte(default("efuse")), uno.fuses.extended);
}

/// The configuration of the chip of `netlist`.
fn config_of(netlist: &Netlist) -> simf_avr::Config {
    netlist
        .elements
        .iter()
        .find_map(|e| match &e.kind {
            ElementKind::Mcu(spec) => match &**spec {
                McuSpec::Avr { config, .. } => Some(*config),
                McuSpec::Esp32c3 { .. } | McuSpec::Esp32 { .. } => None,
            },
            _ => None,
        })
        .expect("a chip")
}

#[test]
fn the_timer_crystal_is_a_parameter() {
    // `tosc` as given on the X line, or the watch crystal's 32 768 Hz by default.
    for (k, (given, hz)) in [("", 32768.0), ("tosc=40k", 40e3), ("tosc=32.768k", 32768.0)]
        .into_iter()
        .enumerate()
    {
        let main = format!(
            "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
            chip("X1", "", &[], &format!("firmware=blink.hex {FAST} {given}"))
        );
        let config = config_of(&netlist(&format!("tosc{k}"), &[], &main));
        assert_eq!(config.tosc, hz, "{given}");
    }
}

// -----------------------------------------------------------------------------------
// Circuits
// -----------------------------------------------------------------------------------

#[test]
fn an_led_blinks_at_the_programs_period() {
    // PB5 high 4 cycles after the start, then a toggle every 16 000 cycles (32 000
    // ticks): the period is 2 ms.
    let main = format!(
        "blink\nVCC vcc 0 5\n{}R1 pb5 anode 220\nD1 anode 0 red\n\
         .model red D(Is=1e-20 N=1.8 Rs=5 Cjo=20p)\n.tran 0 4.1m\n",
        chip("X1", "", &[], &format!("firmware=blink.hex {FAST}"))
    );
    let ds = &run(&netlist("led", &[], &main)).runs[0].datasets[0];
    let first = T0 + 8;
    let ticks: Vec<u64> = (0..5).map(|k| first + 32_000 * k).collect();
    changes_at(ds, "V(pb5)", 2.5, true, &ticks);
    // The LED is lit while PB5 is high.
    assert!(at(ds, "I(D1)", 0.5e-3) > 5e-3);
    assert!(at(ds, "I(D1)", 1.5e-3).abs() < 1e-9);
}

#[test]
fn fuses_are_written_in_hexadecimal_or_decimal() {
    // 192 is 0xC0.
    let main = format!(
        "t\nVCC vcc 0 5\n{}R5 pb5 0 10k\n.tran 0 2u\n",
        chip("X1", "", &[], "firmware=blink.hex lfuse=192 efuse=0XFD")
    );
    let ds = &run(&netlist("decimal", &[], &main)).runs[0].datasets[0];
    changes_at(ds, "V(pb5)", 2.5, true, &[T0 + 8]);
}

#[test]
fn a_pin_drives_a_74hc_gate() {
    // PB5 into an inverter of a 74HC04 (its other inputs on ground): the net is the
    // chip's node, which the digital engine watches.
    let main = format!(
        "t\nVCC vcc 0 5\n{}X2 led ny 0 y2 0 y3 0 y4 0 y5 0 y6 0 vcc 74hc04\nR1 ny 0 10k\n\
         .tran 0 1.1m\n",
        chip(
            "X1",
            "",
            &[("pb5", "led")],
            &format!("firmware=blink.hex {FAST}")
        )
    );
    let ds = &run(&netlist("gate", &[], &main)).runs[0].datasets[0];
    let found = crossings(ds, "V(ny)", 2.5);
    assert_eq!(found.len(), 2, "{found:?}");
    // The inverter's delay is about 8 ns at 5 V.
    for (&(t, up), (tick, rises)) in found.iter().zip([(T0 + 8, false), (T0 + 8 + 32_000, true)]) {
        let edge = tick as f64 * TICK;
        assert!(up == rises && t > edge && t < edge + 50.0 * NS, "{found:?}");
    }
}

#[test]
fn an_edge_into_int0_and_into_a_pin_change_interrupt() {
    // PD2 falls at 10 us and PD3 rises at 20 us, each in 10 ns; the chip sleeps between.
    let main = format!(
        "buttons\nVCC vcc 0 5\nV2 pd2 0 PWL(0 5 10u 5 10.01u 0)\nV3 pd3 0 PWL(0 0 20u 0 20.01u 5)\n\
         {}R0 pb0 0 10k\nR1 pb1 0 10k\n.tran 0 30u\n",
        chip("X1", "", &[], &format!("firmware=buttons.hex {FAST}"))
    );
    let ds = &run(&netlist("edges", &[], &main)).runs[0].datasets[0];
    let io = electrical::io_pins(5.0);
    // Where each input crosses its threshold, on its straight edge.
    let falls = 10e-6 + 10e-9 * (1.0 - io.falling);
    let rises = 20e-6 + 10e-9 * io.rising;
    changes_at(ds, "V(pb0)", 2.5, true, &[isr_change(tick_of(falls))]);
    changes_at(ds, "V(pb1)", 2.5, true, &[isr_change(tick_of(rises))]);
}

#[test]
fn an_rc_button_into_int0_fires_at_its_threshold() {
    // The button pulls the 100 nF down through 1 kOhm at 30 us: PD2 falls with a time
    // constant of 100 us and crosses VIL at 30 us + RC ln(VCC / VIL).
    let main = format!(
        "rc button\nVCC vcc 0 5\nVB b 0 PWL(0 5 30u 5 30.001u 0)\nRB b pd2 1k\nCB pd2 0 100n\n\
         {}R0 pb0 0 10k\n.tran 0 150u\n",
        chip("X1", "", &[], &format!("firmware=buttons.hex {FAST}"))
    );
    let ds = &run(&netlist("rc", &[], &main)).runs[0].datasets[0];
    let vil = electrical::io_pins(5.0).falling * 5.0;
    let crossing = 30.0005e-6 + 100e-6 * (5.0 / vil).ln();
    let expected = isr_change(tick_of(crossing)) as f64 * TICK;
    let found = crossings(ds, "V(pb0)", 2.5);
    assert_eq!(found.len(), 1, "{found:?}");
    // Within a cycle: the solver locates the RC crossing to its own accuracy.
    assert!(
        (found[0].0 - expected).abs() <= 2.0 * TICK + NS,
        "{} against {}",
        found[0].0 / TICK,
        expected / TICK
    );
}

#[test]
fn levels_under_load_follow_the_supply() {
    // PD0 and PD2 high, PD1 and PD3 low: PB0 and PB2 drive high into loads to ground,
    // PB1 and PB3 low against loads from VCC: 10 mA through 500 Ohm, 20 mA through 250.
    let main = format!(
        "levels\n.param vcc=5\nVCC vcc 0 {{vcc}}\n{}RL0 pb0 0 500\nRL1 vcc pb1 500\n\
         RL2 pb2 0 250\nRL3 vcc pb3 250\n.step param vcc list 3 5\n.tran 0 20u\n",
        chip(
            "X1",
            "",
            &[("pd0", "vcc"), ("pd1", "0"), ("pd2", "vcc"), ("pd3", "0")],
            &format!("firmware=follow.hex {FAST}")
        )
    );
    let simulation = run(&netlist("levels", &[], &main));
    for (run, vcc) in simulation.runs.iter().zip([3.0, 5.0]) {
        let ds = &run.datasets[0];
        let io = electrical::io_pins(vcc);
        let high = |load: f64| vcc * load / (load + io.rhigh);
        let low = |load: f64| vcc * io.rlow / (io.rlow + load);
        for (name, expected) in [
            ("V(pb0)", high(500.0)),
            ("V(pb1)", low(500.0)),
            ("V(pb2)", high(250.0)),
            ("V(pb3)", low(250.0)),
        ] {
            let v = at(ds, name, 15e-6);
            assert!(
                (v - expected).abs() < 1e-6,
                "{vcc} V: {name} {v} against {expected}"
            );
        }
    }
}

#[test]
fn inputs_switch_at_their_thresholds_with_hysteresis() {
    // A triangle on PD2, up in 1 ms and down in 1 ms; PB2 follows it within a few
    // cycles (under 0.5 us, a few mV of the triangle).
    let main = format!(
        "thresholds\n.param vcc=5\nVCC vcc 0 {{vcc}}\nV2 pd2 0 PWL(0 0 1m {{vcc}} 2m 0)\n{}\
         RL pb2 0 100k\n.step param vcc list 3 5\n.tran 0 2m\n",
        chip("X1", "", &[], &format!("firmware=follow.hex {FAST}"))
    );
    let simulation = run(&netlist("thresholds", &[], &main));
    for (run, vcc) in simulation.runs.iter().zip([3.0, 5.0]) {
        let ds = &run.datasets[0];
        let io = electrical::io_pins(vcc);
        let (vih, vil) = (io.rising * vcc, io.falling * vcc);
        let found = crossings(ds, "V(pb2)", vcc / 2.0);
        assert_eq!(found.len(), 2, "{vcc} V: {found:?}");
        let up = at(ds, "V(pd2)", found[0].0);
        let down = at(ds, "V(pd2)", found[1].0);
        assert!(
            (vih..vih + 0.01).contains(&up),
            "{vcc} V: up at {up}, VIH {vih}"
        );
        assert!(
            (vil - 0.01..=vil).contains(&down),
            "{vcc} V: down at {down}, VIL {vil}"
        );
    }
}

#[test]
fn a_ramping_supply_starts_it_after_the_bod_and_the_start_up() {
    // The Uno's fuses: the BOD at 2.7 V holds it until VCC rises through 2.760 V, then
    // 65 ms and 16K + 14 CK. The ramp puts that crossing inside a tick.
    let ramp = 1.00003e-3;
    let main = format!(
        "ramp\nVCC vcc 0 PWL(0 0 {ramp} 5)\n{}R1 pb5 anode 220\nD1 anode 0 red\n\
         .model red D(Is=1e-20 N=1.8 Rs=5 Cjo=20p)\n.tran 0 66.7m\n",
        chip("X1", "", &[], "firmware=blink.hex")
    );
    let ds = &run(&netlist("ramp", &[], &main)).runs[0].datasets[0];
    let release = tick_of(ramp * 2.760 / 5.0);
    let start = ((release + 2_080_000 + 1) & !1) + 2 * 16_398;
    changes_at(ds, "V(pb5)", 2.5, true, &[start + 8]);
}

#[test]
fn two_chips_one_blinking_into_the_others_int0() {
    // A's PB5 falls at ticks 32 048 and 96 048; B, asleep, toggles PB0 on each, 32
    // ticks later (a change at an even tick is latched at the next one).
    let main = format!(
        "two chips\nVCC vcc 0 5\n{}{}R0 b_pb0 0 10k\n.tran 0 3.1m\n",
        chip(
            "XA",
            "a_",
            &[("pb5", "link")],
            &format!("firmware=blink.hex {FAST}")
        ),
        chip(
            "XB",
            "b_",
            &[("pd2", "link")],
            &format!("firmware=buttons.hex {FAST}")
        )
    );
    let ds = &run(&netlist("two", &[], &main)).runs[0].datasets[0];
    changes_at(ds, "V(link)", 2.5, true, &[48, 32_048, 64_048, 96_048]);
    changes_at(
        ds,
        "V(b_pb0)",
        2.5,
        true,
        &[isr_change(32_048), isr_change(96_048)],
    );
}

#[test]
fn running_ahead_gives_what_running_in_step_gives() {
    let main = format!(
        "two chips\nVCC vcc 0 5\nVP b_pd3 0 PWL(0 0 50u 0 50.01u 5 1.2m 5 1.20001m 0)\n{}{}\
         R0 b_pb0 0 10k\nR1 b_pb1 0 10k\n.tran 0 2.1m\n",
        chip(
            "XA",
            "a_",
            &[("pb5", "link")],
            &format!("firmware=blink.hex {FAST}")
        ),
        chip(
            "XB",
            "b_",
            &[("pd2", "link")],
            &format!("firmware=buttons.hex {FAST}")
        )
    );
    let parsed = netlist("lockstep", &[], &main);
    let ahead = run(&parsed);
    let lockstep = simulate_with(
        &parsed,
        &RunSettings {
            mcu_lockstep: true,
            ..RunSettings::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    // In step, the solver also stops where the processor's next step is, so the time
    // points differ; the pins change at the same ticks, and the nodes agree.
    let (a, b) = (&ahead.runs[0].datasets[0], &lockstep.runs[0].datasets[0]);
    assert_ne!(times(a), times(b), "in step, the solver stops more often");
    for name in ["V(link)", "V(b_pb0)", "V(b_pb1)", "V(a_pb4)", "V(b_pd3)"] {
        let (ca, cb) = (crossings(a, name, 2.5), crossings(b, name, 2.5));
        assert_eq!(ca.len(), cb.len(), "{name}: {ca:?} {cb:?}");
        for (x, y) in ca.iter().zip(&cb) {
            assert!(
                x.1 == y.1 && (x.0 - y.0).abs() < 1e-12,
                "{name}: {ca:?} {cb:?}"
            );
        }
        for k in 1..=40 {
            let t = 2.1e-3 * f64::from(k) / 41.0;
            let (va, vb) = (at(a, name, t), at(b, name, t));
            assert!((va - vb).abs() < 1e-6, "{name} at {t}: {va} {vb}");
        }
    }
    // Something happened: A's PB5 rose, fell at 1 ms and rose at 2 ms; B toggled PB0
    // on the fall and PB1 on PD3's two changes.
    assert_eq!(crossings(a, "V(link)", 2.5).len(), 3);
    assert_eq!(crossings(a, "V(b_pb0)", 2.5).len(), 1);
    assert_eq!(crossings(a, "V(b_pb1)", 2.5).len(), 2);
}

#[test]
fn dc_and_ac_hold_it_in_reset() {
    // Held in reset, every I/O pin floats (PB0 follows its load to VCC) and RESET pulls
    // up through its pull-up against the load to ground.
    let main = format!(
        "reset\nVCC vcc 0 5 AC 1\n{}R0 vcc pb0 10k\nR6 pc6 0 10k\n.op\n.dc VCC 3 5 1\n\
         .ac lin 1 1k 1k\n",
        chip("X1", "", &[], &format!("firmware=blink.hex {FAST}"))
    );
    let simulation = run(&netlist("dc", &[], &main));
    let divider_at = |vcc: f64| 10e3 / (10e3 + electrical::reset_pin(vcc).pull_up);
    let divider = divider_at(5.0);
    let op = &simulation.runs[0].datasets[0];
    assert!((signal(op, "V(pb0)")[0] - 5.0).abs() < 1e-6);
    assert!((signal(op, "V(pc6)")[0] - 5.0 * divider).abs() < 1e-6);
    // Through a DC sweep too, the pull-up following VCC.
    let dc = &simulation.runs[0].datasets[1];
    for (k, vcc) in [3.0, 4.0, 5.0].into_iter().enumerate() {
        assert!((signal(dc, "V(pb0)")[k] - vcc).abs() < 1e-6);
        assert!((signal(dc, "V(pc6)")[k] - vcc * divider_at(vcc)).abs() < 1e-6);
    }
    let ac = &simulation.runs[0].datasets[2];
    let gain = |name: &str| ac.signal(name).unwrap().complex(0);
    assert!((gain("V(pb0)").re - 1.0).abs() < 1e-6);
    assert!((gain("V(pc6)").re - divider).abs() < 1e-6);
}

#[test]
fn from_uic_it_powers_up_through_the_power_on_reset() {
    // From 0 V, VCC ramps to 5 V in 1 us; with the BOD off (efuse=0xFF) the power-on
    // reset lets go at 1.4 V (0.28 us, tick 9), and the program starts 40 ticks after
    // the next even tick.
    let main = format!(
        "uic\nVCC vcc 0 PWL(0 0 1u 5)\n{}R5 pb5 0 10k\n.tran 0 3u uic\n",
        chip(
            "X1",
            "",
            &[],
            &format!("firmware=blink.hex {FAST} efuse=0xFF")
        )
    );
    let ds = &run(&netlist("uic", &[], &main)).runs[0].datasets[0];
    let start = ((tick_of(1e-6 * 1.4 / 5.0) + 1) & !1) + 40;
    changes_at(ds, "V(pb5)", 2.5, true, &[start + 8]);
}

#[test]
fn each_run_of_a_step_has_its_own_chip() {
    let main = format!(
        "step\nVCC vcc 0 5\n{}R0 pb0 0 {{rl}}\n.param rl=1k\n.step param rl list 470 1k\n\
         .tran 0 10u\n",
        chip(
            "X1",
            "",
            &[("pd0", "vcc")],
            &format!("firmware=follow.hex {FAST}")
        )
    );
    let simulation = run(&netlist("step", &[], &main));
    let rhigh = electrical::io_pins(5.0).rhigh;
    for (run, rl) in simulation.runs.iter().zip([470.0, 1e3]) {
        let v = at(&run.datasets[0], "V(pb0)", 8e-6);
        let expected = 5.0 * rl / (rl + rhigh);
        assert!((v - expected).abs() < 1e-6, "{rl}: {v} against {expected}");
    }
}

// -----------------------------------------------------------------------------------
// Firmware from source code, with a stand-in for arduino-cli
// -----------------------------------------------------------------------------------

/// What arduino-cli gave in `cargo xtask regen-arduino` (simf-mcu's tests).
fn recorded(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../simf-mcu/tests/arduino/{name}.json")),
    )
    .unwrap()
}

/// `text` written inside a JSON string.
fn json_escaped(text: &str) -> String {
    text.replace('\\', "\\\\")
}

/// Stands in for arduino-cli: answers a compile with `output`, writing our program
/// `program` where arduino-cli would write its `.hex` (the recorded project is
/// `blink.ino`); counts the compiles and keeps the last one's arguments.
#[derive(Debug)]
struct Stand {
    output: String,
    hex: String,
    compiles: AtomicUsize,
    last: std::sync::Mutex<Vec<String>>,
}

impl Stand {
    fn new(output: String, program: &str) -> Arc<Self> {
        Arc::new(Self {
            output,
            hex: std::fs::read_to_string(programs().join(format!("{program}.hex"))).unwrap(),
            compiles: AtomicUsize::new(0),
            last: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn compiles(&self) -> usize {
        self.compiles.load(Ordering::SeqCst)
    }
}

impl Runner for Stand {
    fn run(&self, _program: &Path, args: &[OsString]) -> std::io::Result<Ran> {
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        if args[0] == "version" {
            return Ok(Ran {
                success: true,
                stdout: recorded("version").into_bytes(),
                stderr: Vec::new(),
            });
        }
        self.compiles.fetch_add(1, Ordering::SeqCst);
        let k = args.iter().position(|a| a == "--build-path").unwrap();
        let build = PathBuf::from(&args[k + 1]);
        std::fs::create_dir_all(&build)?;
        std::fs::write(build.join("blink.ino.hex"), &self.hex)?;
        *self.last.lock().unwrap() = args;
        Ok(Ran {
            success: !self.output.contains("\"success\": false"),
            stdout: self.output.clone().into_bytes(),
            stderr: Vec::new(),
        })
    }
}

fn parse_standing(
    test: &str,
    files: &[(&str, &str)],
    main: &str,
    stand: &Arc<Stand>,
) -> Result<Netlist, ParseError> {
    let runner: Arc<dyn Runner> = stand.clone();
    parse_with(test, files, main, Some(runner))
}

/// The firmware of the chip of `netlist`.
fn firmware_of(netlist: &Netlist) -> &simf_netlist::Firmware {
    netlist
        .elements
        .iter()
        .find_map(|e| match &e.kind {
            ElementKind::Mcu(spec) => match &**spec {
                McuSpec::Avr { firmware, .. } => Some(firmware),
                McuSpec::Esp32c3 { .. } | McuSpec::Esp32 { .. } => None,
            },
            _ => None,
        })
        .expect("a chip")
}

const SKETCH: &str = "void setup() {}\nvoid loop() {}\n";

#[test]
fn a_sketch_on_an_x_line_is_compiled_and_runs() {
    let stand = Stand::new(recorded("compile-ok"), "blink");
    let main = format!(
        "blink\nVCC vcc 0 5\n{}R1 pb5 0 1k\n.tran 0 4.1m\n",
        chip("X1", "", &[], &format!("firmware=blink/blink.ino {FAST}"))
    );
    let n = parse_standing("sketch", &[("blink/blink.ino", SKETCH)], &main, &stand)
        .unwrap_or_else(|e| panic!("{e}"));
    let source = folder_of("sketch").join("blink/blink.ino");
    assert_eq!(
        n.notes(),
        [format!(
            "X1: compiled `{}` for arduino:avr:uno (Arduino UNO, atmega328p at 16 MHz) with \
             arduino-cli 1.5.1, arduino:avr 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7: 752 \
             bytes of flash, 9 of SRAM",
            source.display()
        )]
    );
    let firmware = firmware_of(&n);
    assert_eq!(firmware.path(), source);
    let build = firmware.build().expect("compiled");
    assert_eq!(build.board, "arduino:avr:uno");
    assert!(build.hex.is_file(), "{}", build.hex.display());
    assert!(build.hex.starts_with(folder_of("sketch").join("cache")));
    // It runs what the stand-in wrote: our blink.
    let ds = &run(&n).runs[0].datasets[0];
    let ticks: Vec<u64> = (0..5).map(|k| T0 + 8 + 32_000 * k).collect();
    changes_at(ds, "V(pb5)", 2.5, true, &ticks);
    assert_eq!(stand.compiles(), 1);
    // A `.hex` firmware was not compiled.
    let hex = netlist(
        "hex",
        &[],
        &format!(
            "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
            chip("X1", "", &[], &format!("firmware=blink.hex {FAST}"))
        ),
    );
    assert!(firmware_of(&hex).build().is_none());
    assert!(hex.notes().is_empty());
}

#[test]
fn a_step_compiles_once() {
    let stand = Stand::new(recorded("compile-ok"), "blink");
    let main = format!(
        "step\nVCC vcc 0 5\n{}R1 pb5 0 {{r}}\n.param r=1k\n.step param r list 1k 2k 3k\n\
         .tran 0 10u\n",
        chip("X1", "", &[], &format!("firmware=blink.ino {FAST}"))
    );
    let n = parse_standing("source_step", &[("blink.ino", SKETCH)], &main, &stand)
        .unwrap_or_else(|e| panic!("{e}"));
    let simulation = run(&n);
    assert_eq!(simulation.runs.len(), 3);
    assert_eq!(stand.compiles(), 1);
}

#[test]
fn the_board_is_passed_to_arduino_cli() {
    let stand = Stand::new(recorded("compile-ok"), "blink");
    let main = format!(
        "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
        chip(
            "X1",
            "",
            &[],
            &format!("firmware=blink.ino board=arduino:avr:nano {FAST}")
        )
    );
    let n = parse_standing("board", &[("blink.ino", SKETCH)], &main, &stand)
        .unwrap_or_else(|e| panic!("{e}"));
    let last = stand.last.lock().unwrap().clone();
    let k = last.iter().position(|a| a == "--fqbn").unwrap();
    assert_eq!(last[k + 1], "arduino:avr:nano");
    assert_eq!(firmware_of(&n).build().unwrap().board, "arduino:avr:nano");
}

#[test]
fn the_board_must_have_the_chip_and_its_clock() {
    let source = |test: &str| folder_of(test).join("blink.ino").display().to_string();
    // Compiled for 16 MHz, run at 8 MHz.
    let stand = Stand::new(recorded("compile-ok"), "blink");
    let main = format!(
        "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
        chip(
            "X1",
            "",
            &[],
            &format!("firmware=blink.ino clock=8Meg {FAST}")
        )
    );
    let e = parse_standing("clock", &[("blink.ino", SKETCH)], &main, &stand).unwrap_err();
    assert_eq!((e.line, e.file.as_deref()), (3, None), "{e}");
    assert_eq!(
        e.message,
        format!(
            "`{}` is compiled for F_CPU = 16 MHz (the board arduino:avr:uno), but the chip \
             runs at 8 MHz (clock=8 MHz): the program's delays would be wrong. Give the chip \
             the board's clock, or give `board` a board compiled for 8 MHz",
            source("clock")
        )
    );
    // With CKDIV8 programmed, 16 MHz runs the CPU at 2 MHz.
    let main = format!(
        "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
        chip("X1", "", &[], "firmware=blink.ino lfuse=0x40")
    );
    let e = parse_standing("ckdiv8", &[("blink.ino", SKETCH)], &main, &stand).unwrap_err();
    assert!(
        e.message.contains(
            "but the chip runs at 2 MHz (clock=16 MHz divided by 8, as CKDIV8 is programmed \
             in lfuse)"
        ),
        "{e}"
    );
    // A board with another microcontroller.
    let mega = recorded("compile-ok").replace("build.mcu=atmega328p", "build.mcu=atmega2560");
    let stand = Stand::new(mega, "blink");
    let main = format!(
        "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
        chip(
            "X1",
            "",
            &[],
            &format!("firmware=blink.ino board=arduino:avr:mega {FAST}")
        )
    );
    let e = parse_standing("mega", &[("blink.ino", SKETCH)], &main, &stand).unwrap_err();
    assert_eq!((e.line, e.file.as_deref()), (3, None), "{e}");
    assert_eq!(
        e.message,
        "the board arduino:avr:mega has the atmega2560, but this chip is an ATmega328P: give \
         `board` an ATmega328P board, such as arduino:avr:uno"
    );
}

#[test]
fn a_compile_error_is_at_the_x_line_with_the_compilers_files_and_lines() {
    let sketch = folder_of("broken").join("broken");
    let output = recorded("compile-error").replace(
        "/sketches/broken",
        &json_escaped(&sketch.display().to_string()),
    );
    let stand = Stand::new(output, "blink");
    let main = format!(
        "t\nVCC vcc 0 5\n{}.tran 0 1u\n",
        chip("X1", "", &[], &format!("firmware=broken {FAST}"))
    );
    let e = parse_standing("broken", &[("broken/broken.ino", "")], &main, &stand).unwrap_err();
    assert_eq!((e.line, e.file.as_deref()), (3, None), "{e}");
    let file = sketch.join("broken.ino");
    let expected = format!(
        "the firmware `broken`: arduino-cli could not compile `{}` for arduino:avr:uno \
         (arduino-cli 1.5.1, arduino:avr 1.8.8, avr-gcc 7.3.0-atmel3.6.1-arduino7):\n\
         {f}: In function 'void setup()':\n\
         {f}:7:1: error: expected ';' before '}}' token\n",
        sketch.display(),
        f = file.display()
    );
    assert!(
        e.message.starts_with(&expected),
        "{}\n---\n{expected}",
        e.message
    );
    assert!(
        e.message.contains(&format!(
            "{}:10:3: error: 'undefinedThing' was not declared in this scope",
            file.display()
        )),
        "{e}"
    );
}

#[test]
fn a_program_writing_an_unmodeled_peripheral_warns_once() {
    // unmodeled.hex writes OSCCAL at tick 42 (1.3125 µs) and 46, and the reserved
    // address 0x49 at 50 (1.5625 µs); each run of the .step warns the same.
    let main = format!(
        "unmodeled\nVCC vcc 0 5\n{}R1 pb5 0 {{r}}\n.param r=1k\n.step param r list 1k 2k\n\
         .tran 0 10u\n",
        chip("X1", "", &[], &format!("firmware=unmodeled.hex {FAST}"))
    );
    let simulation = run(&netlist("unmodeled", &[], &main));
    let warnings: Vec<&String> = simulation
        .warnings
        .iter()
        .filter(|w| w.contains("the program"))
        .collect();
    assert_eq!(
        warnings,
        [
            "X1:chip: at t = 1.3125e-6 s, the program set bits of OSCCAL (the oscillator's \
             calibration), which SimF does not model yet: the register keeps them and \
             nothing else happens",
            "X1:chip: at t = 1.5625e-6 s, the program wrote to 0x0049, a reserved address \
             that the datasheet says must never be written: SimF keeps the byte",
        ]
    );
}

#[test]
fn each_source_and_board_compiles_once_with_one_note() {
    // Two chips share a sketch and a board, a third takes another board: two compiles,
    // and a note for each, at the chip that compiled it.
    let stand = Stand::new(recorded("compile-ok"), "blink");
    let main = format!(
        "t\nVCC vcc 0 5\n{}{}{}.tran 0 1u\n",
        chip("X1", "a_", &[], &format!("firmware=blink.ino {FAST}")),
        chip("X2", "b_", &[], &format!("firmware=blink.ino {FAST}")),
        chip(
            "X3",
            "c_",
            &[],
            &format!("firmware=blink.ino board=arduino:avr:nano {FAST}")
        ),
    );
    let n = parse_standing("boards", &[("blink.ino", SKETCH)], &main, &stand)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(stand.compiles(), 2);
    let noted: Vec<&str> = n
        .notes()
        .iter()
        .map(|s| s.split(':').next().unwrap())
        .collect();
    assert_eq!(noted, ["X1", "X3"], "{:?}", n.notes());
}

#[test]
fn a_board_given_in_a_component_file_is_wrong_there() {
    // A board component passes its `board`, whose default names a Mega: the error is at
    // that default's line, line 10 of its file.
    let stand = Stand::new(
        recorded("compile-ok").replace("build.mcu=atmega328p", "build.mcu=atmega2560"),
        "blink",
    );
    let inner: Vec<&str> = PINS
        .iter()
        .copied()
        .filter(|p| !matches!(*p, "vcc" | "gnd" | "avcc" | "gnd2"))
        .collect();
    let mut connect: Vec<String> = inner.iter().map(|p| format!("{p} = \"{p}\"")).collect();
    connect.extend(
        [
            "vcc = \"vcc\"",
            "avcc = \"vcc\"",
            "gnd = \"0\"",
            "gnd2 = \"0\"",
        ]
        .map(String::from),
    );
    let quoted: Vec<String> = inner.iter().map(|p| format!("\"{p}\"")).collect();
    let board = format!(
        "format = 1\n[component]\nname = \"board\"\ndescription = \"A board\"\n\
         pins = [\"vcc\"]\nnodes = [{}]\n[parameters]\n\
         firmware = {{ type = \"text\", default = \"fw.ino\", description = \"The program\" }}\n\
         fuse = {{ type = \"text\", default = \"0xC0\", description = \"The low fuse\" }}\n\
         board = {{ type = \"text\", default = \"arduino:avr:mega\", description = \"The board\" }}\n\
         [[subcomponent]]\nname = \"u1\"\ncomponent = \"atmega328p\"\nconnect = {{ {} }}\n\
         parameters = {{ firmware = \"firmware\", lfuse = \"fuse\", board = \"board\" }}\n",
        quoted.join(", "),
        connect.join(", ")
    );
    let main = "t\nVCC vcc 0 5\nX1 vcc board\n.tran 0 1u\n";
    let e = parse_standing(
        "board_mega",
        &[("parts/board.toml", &board), ("parts/fw.ino", SKETCH)],
        main,
        &stand,
    )
    .unwrap_err();
    assert!(
        e.file.as_deref().is_some_and(|f| f.ends_with("board.toml")),
        "{e}"
    );
    assert_eq!(e.line, 10, "{e}");
    assert!(
        e.message
            .starts_with("the board arduino:avr:mega has the atmega2560"),
        "{e}"
    );
}

#[test]
fn a_chip_of_ones_own_without_a_board_compiles_for_an_uno() {
    // Its `[[mcu]]` passes no `board`: the model's default, an Uno.
    let good = "[[mcu]]\nname = \"u1\"\nmodel = \"atmega328p\"\nconnect = { avcc = \"vcc\" }\n\
                parameters = { firmware = \"fw\", lfuse = \"fuse\", clock = \"clock * 2\" }\n";
    let stand = Stand::new(recorded("compile-ok"), "blink");
    let main = "t\nVCC vcc 0 5\nX1 vcc 0 out mychip fw=fw.ino\nR1 out 0 10k\n.tran 0 1u\n";
    parse_standing(
        "own_board",
        &[("parts/mychip.toml", &own_chip(good)), ("fw.ino", SKETCH)],
        main,
        &stand,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let last = stand.last.lock().unwrap().clone();
    let k = last.iter().position(|a| a == "--fqbn").unwrap();
    assert_eq!(last[k + 1], "arduino:avr:uno");
}
