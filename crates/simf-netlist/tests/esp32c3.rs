//! The ESP32-C3 in netlists (10d2): the shipped `esp32c3` component on an `X` line, its
//! firmware an ELF or a Cargo project's program (`bin=`), its parameters `usb` and
//! `mac`, and the errors, named at their lines. The programs are the test
//! firmware's (`tests/firmware/esp32c3`), which cargo builds; the tests that need
//! them skip, saying so, when the Rust target is not installed.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use simf_mcu::cargo::{self, BuildError, Builder};
use simf_netlist::{
    ElementKind, McuSpec, Netlist, ParseError, ParseOptions, parse_file_with, simulate,
};

/// The C3's pins, in the order of its `X` line.
fn pins() -> Vec<String> {
    (0..22)
        .map(|k| format!("gpio{k}"))
        .chain(["en", "vdd", "gnd"].map(String::from))
        .collect()
}

fn project() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/firmware/esp32c3")
}

/// The test firmware's programs, built once; `None` (after a message) when the
/// Rust target is missing.
fn built() -> Option<&'static [cargo::Program]> {
    static BUILT: OnceLock<Option<Vec<cargo::Program>>> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let program = cargo::find(None, |v| std::env::var_os(v)).expect("cargo");
            match Builder::new(program).build(&project()) {
                Ok(programs) => Some(programs),
                Err(BuildError::MissingTarget { target }) => {
                    eprintln!("skipped: the Rust target {target} is not installed");
                    None
                }
                Err(e) => panic!("{e}"),
            }
        })
        .as_deref()
}

/// The ELF of the program `name`.
fn elf(name: &str) -> Option<PathBuf> {
    let programs = built()?;
    Some(
        programs
            .iter()
            .find(|p| p.name == name)
            .unwrap()
            .elf
            .clone(),
    )
}

/// A fresh folder for a test's files.
fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-netlist-c3-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes `files` and the netlist `main.cir` in a fresh folder and parses it.
fn parse_in(test: &str, files: &[(&str, &[u8])], main: &str) -> Result<Netlist, ParseError> {
    let dir = folder(test);
    for (file, bytes) in files {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    std::fs::write(dir.join("main.cir"), main).unwrap();
    parse_file_with(dir.join("main.cir"), &ParseOptions::default())
}

fn parse_error(test: &str, files: &[(&str, &[u8])], main: &str) -> ParseError {
    match parse_in(test, files, main) {
        Ok(_) => panic!("{test}: the netlist parsed"),
        Err(e) => e,
    }
}

/// An `X` line for a C3 named `name`: each GPIO on the node of its name, EN and VDD on
/// `vdd`, GND on 0; then `parameters`.
fn chip(name: &str, parameters: &str) -> String {
    let fields: Vec<String> = pins()
        .iter()
        .map(|pin| match pin.as_str() {
            "en" | "vdd" => "vdd".to_string(),
            "gnd" => "0".to_string(),
            p => p.to_string(),
        })
        .collect();
    format!("{name} {} esp32c3 {parameters}\n", fields.join(" "))
}

/// The netlist's one C3: its options and the firmware's file.
fn c3(netlist: &Netlist) -> (simf_esp32c3::Options, PathBuf) {
    let spec = netlist
        .elements
        .iter()
        .find_map(|e| match &e.kind {
            ElementKind::Mcu(spec) => Some(spec),
            _ => None,
        })
        .expect("a chip");
    match &**spec {
        McuSpec::Esp32c3 {
            firmware,
            options,
            mac,
            ..
        } => {
            let mac = mac.unwrap_or(options.mac);
            let options = simf_esp32c3::Options { mac, ..*options };
            (options, firmware.elf().to_path_buf())
        }
        other => panic!("not a C3: {other:?}"),
    }
}

#[test]
fn a_cargo_projects_program_runs_and_drives_its_pin() {
    if built().is_none() {
        return;
    }
    let project = project().display().to_string();
    let main = format!(
        "* blinky\n{}V1 vdd 0 3.3\nR4 gpio4 0 1k\n.tran 0 3m\n.end\n",
        chip("X1", &format!("firmware=\"{project}\" bin=blinky"))
    );
    let netlist = parse_in("cargo", &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let (options, file) = c3(&netlist);
    assert_eq!(options, simf_esp32c3::Options::default());
    assert_eq!(file, elf("blinky").unwrap());
    assert!(
        netlist
            .notes()
            .iter()
            .any(|n| n.contains("X1") && n.contains("blinky")),
        "{:?}",
        netlist.notes()
    );
    let sim = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    let ds = &sim.runs[0].datasets[0];
    let times = &ds.axis.as_ref().unwrap().values;
    let v = &ds.signal("V(gpio4)").unwrap().values;
    let at = |t: f64| v[times.partition_point(|&x| x <= t) - 1];
    // Driven high 2.43 ms after the start (esp-hal's), through its 10 mA drive.
    assert!(at(2.0e-3).abs() < 1e-3, "{} V", at(2.0e-3));
    let r = simf_esp32c3::electrical::pads(3.3).strengths[1].0;
    let want = 3.3 * 1e3 / (1e3 + r);
    assert!(
        (at(2.9e-3) - want).abs() < 1e-3,
        "{} V, want {want}",
        at(2.9e-3)
    );
}

#[test]
fn an_elf_runs_with_usb_and_mac_as_given() {
    let Some(hello) = elf("hello") else { return };
    let bytes = std::fs::read(hello).unwrap();
    let main = format!(
        "* hello\n{}V1 vdd 0 3.3\n.tran 0 1m\n.end\n",
        chip("X1", "firmware=hello.elf usb=0 mac=\"02:00:00:00:00:42\"")
    );
    let netlist =
        parse_in("elf", &[("hello.elf", &bytes)], &main).unwrap_or_else(|e| panic!("{e}"));
    let (options, file) = c3(&netlist);
    assert!(!options.usb);
    assert_eq!(options.mac, [2, 0, 0, 0, 0, 0x42]);
    assert!(file.ends_with("hello.elf"));
    assert!(
        netlist.notes().is_empty(),
        "nothing built: {:?}",
        netlist.notes()
    );
}

#[test]
fn firmware_errors_are_named_at_their_line() {
    let at_line = |e: &ParseError, line: usize, words: &str| {
        assert_eq!(e.line, line, "{e}");
        assert!(e.message.contains(words), "{e}");
    };
    let x = |parameters: &str| format!("* c3\n{}.end\n", chip("X1", parameters));
    // No firmware.
    let e = parse_error("none", &[], &x(""));
    at_line(&e, 2, "firmware");
    // Missing.
    let e = parse_error("missing", &[], &x("firmware=gone.elf"));
    at_line(&e, 2, "cannot find the firmware `gone.elf`");
    // Not an ELF.
    let e = parse_error("not_elf", &[("x.elf", b"hello")], &x("firmware=x.elf"));
    at_line(&e, 2, "x.elf");
    // A folder that is not a Cargo project.
    let e = parse_error("folder", &[("prog/readme.txt", b"")], &x("firmware=prog"));
    at_line(&e, 2, "Cargo.toml");
    // `bin` with an ELF.
    let e = parse_error(
        "bin_elf",
        &[("x.elf", b"hello")],
        &x("firmware=x.elf bin=blinky"),
    );
    at_line(&e, 2, "`bin` names a program of a Cargo project");
    // The MAC address and `usb`.
    let e = parse_error("mac", &[("x.elf", b"")], &x("firmware=x.elf mac=\"02:00\""));
    at_line(&e, 2, "a MAC address is six bytes");
    let e = parse_error("usb", &[("x.elf", b"")], &x("firmware=x.elf usb=2"));
    at_line(&e, 2, "`usb` is 1");
}

#[test]
fn a_projects_program_must_be_named_when_it_has_several_and_must_exist() {
    let Some(programs) = built() else { return };
    let project = project().display().to_string();
    let x = |parameters: &str| format!("* c3\n{}.end\n", chip("X1", parameters));
    let e = parse_error("no_bin", &[], &x(&format!("firmware=\"{project}\"")));
    assert_eq!(e.line, 2, "{e}");
    assert!(e.message.contains("choose one with `bin`"), "{e}");
    for p in programs {
        assert!(e.message.contains(&p.name), "{e}");
    }
    let e = parse_error(
        "bad_bin",
        &[],
        &x(&format!("firmware=\"{project}\" bin=nope")),
    );
    assert_eq!(e.line, 2, "{e}");
    assert!(e.message.contains("no program `nope`"), "{e}");
}

#[test]
fn an_elf_without_an_app_descriptor_is_refused() {
    let Some(_) = built() else { return };
    // The programs have one (esp_app_desc!): a copy with its magic word zeroed has none.
    let mut bytes = std::fs::read(elf("hello").unwrap()).unwrap();
    let magic = simf_esp32c3::APP_DESC_MAGIC.to_le_bytes();
    let at = bytes
        .windows(4)
        .position(|w| w == magic)
        .expect("the app descriptor");
    bytes[at..at + 4].fill(0);
    let main = format!("* c3\n{}.end\n", chip("X1", "firmware=bare.elf"));
    let e = parse_error("no_desc", &[("bare.elf", &bytes)], &main);
    assert_eq!(e.line, 2, "{e}");
    assert!(e.message.contains("app descriptor"), "{e}");
}

// -----------------------------------------------------------------------------------
// Mixed netlists and the analyses (10d2 step 3).

/// The results' first dataset, and a signal of it.
fn dataset(netlist: &Netlist) -> simf_core::Dataset {
    let sim = simulate(netlist).unwrap_or_else(|e| panic!("{e}"));
    sim.runs[0].datasets[0].clone()
}

fn signal<'a>(ds: &'a simf_core::Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values
}

/// Where `name` crosses `level`: (time, rising), interpolated between the points.
fn crossings(ds: &simf_core::Dataset, name: &str, level: f64) -> Vec<(f64, bool)> {
    let t = &ds.axis.as_ref().unwrap().values;
    let v = signal(ds, name);
    (1..t.len())
        .filter_map(|k| {
            let (a, b) = (v[k - 1] - level, v[k] - level);
            (a < 0.0 && b >= 0.0 || a >= 0.0 && b < 0.0)
                .then(|| (t[k - 1] + (t[k] - t[k - 1]) * a / (a - b), b > a))
        })
        .collect()
}

/// The ATmega328P's pins, in the order of its `X` line.
const ATMEGA: [&str; 28] = [
    "pc6", "pd0", "pd1", "pd2", "pd3", "pd4", "vcc", "gnd", "pb6", "pb7", "pd5", "pd6", "pd7",
    "pb0", "pb1", "pb2", "pb3", "pb4", "pb5", "avcc", "aref", "gnd2", "pc0", "pc1", "pc2", "pc3",
    "pc4", "pc5",
];

/// An `X` line for an ATmega328P: its pins on `a_<pin>` unless `nodes` says, VCC and
/// AVCC on `vcc5`, the grounds on 0.
fn atmega(name: &str, nodes: &[(&str, &str)], parameters: &str) -> String {
    let fields: Vec<String> = ATMEGA
        .iter()
        .map(|&pin| match nodes.iter().find(|(p, _)| *p == pin) {
            Some((_, node)) => node.to_string(),
            None => match pin {
                "vcc" | "avcc" => "vcc5".to_string(),
                "gnd" | "gnd2" => "0".to_string(),
                _ => format!("a_{pin}"),
            },
        })
        .collect();
    format!("{name} {} atmega328p {parameters}\n", fields.join(" "))
}

/// An `X` line for a C3 with its GPIOs on `<prefix>gpio<k>` unless `nodes` says, EN and
/// VDD on `vdd` unless `nodes` says, GND on 0.
fn c3_line(name: &str, prefix: &str, nodes: &[(&str, &str)], parameters: &str) -> String {
    let fields: Vec<String> = pins()
        .iter()
        .map(|pin| match nodes.iter().find(|(p, _)| *p == pin) {
            Some((_, node)) => node.to_string(),
            None => match pin.as_str() {
                "en" | "vdd" => "vdd".to_string(),
                "gnd" => "0".to_string(),
                p => format!("{prefix}{p}"),
            },
        })
        .collect();
    format!("{name} {} esp32c3 {parameters}\n", fields.join(" "))
}

#[test]
fn an_atmega328p_and_a_c3_pass_an_edge_there_and_back() {
    if built().is_none() {
        return;
    }
    // A fall at 5 ms on the ATmega's PD2, which `follow` copies to PB2, into the C3's
    // GPIO5 (`button`: its falling-edge interrupt toggles GPIO4 high), from GPIO4 into
    // the ATmega's PD3, which `follow` copies to PB3. The ATmega at 5 V, the C3 at 3.3 V.
    let follow =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/avr/follow.hex")).unwrap();
    let project = project().display().to_string();
    let main = format!(
        "* there and back\nVCC5 vcc5 0 5\nV1 vdd 0 3.3\n\
         VP a_pd2 0 PWL(0 5 5m 5 5.000001m 0)\nRB back 0 10k\n{}{}.tran 0 6m\n.end\n",
        atmega(
            "X1",
            &[("pb2", "link"), ("pd3", "toggle"), ("pb3", "back")],
            "firmware=follow.hex lfuse=0xC0"
        ),
        c3_line(
            "X2",
            "c_",
            &[("gpio5", "link"), ("gpio4", "toggle")],
            &format!("firmware=\"{project}\" bin=button")
        ),
    );
    let netlist =
        parse_in("mixed", &[("follow.hex", &follow)], &main).unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    let link = crossings(&ds, "V(link)", 1.65);
    let toggle = crossings(&ds, "V(toggle)", 1.65);
    let back = crossings(&ds, "V(back)", 2.5);
    // PB2 high from the ATmega's start, then low after the press.
    let fall = link
        .iter()
        .find(|&&(t, up)| !up && t > 5e-3)
        .expect("PB2 falls")
        .0;
    assert!(fall - 5e-3 < 2e-6, "PB2 fell at {fall:e} s");
    // The C3's handler toggles GPIO4 a few µs after the fall (its path is under 2000
    // ticks, 4.2 µs), and `follow` copies it to PB3 within a µs.
    let rose = toggle
        .iter()
        .find(|&&(t, up)| up && t > fall)
        .expect("GPIO4 rises")
        .0;
    assert!(
        rose - fall > 0.0 && rose - fall < 5e-6,
        "fall {fall:e} s, toggle {rose:e} s"
    );
    let back = back
        .iter()
        .find(|&&(t, up)| up && t > rose)
        .expect("PB3 rises")
        .0;
    assert!(
        back - rose > 0.0 && back - rose < 1e-6,
        "toggle {rose:e} s, PB3 {back:e} s"
    );
}

#[test]
fn two_c3s_one_released_later_by_en() {
    if built().is_none() {
        return;
    }
    // X1 runs `button` from power-up; X2 runs it too, released by EN at 1 ms. X2's
    // GPIO4, driven low by its start, is X1's GPIO5, pulled up by X1 until then: its
    // fall is X1's button press, which toggles X1's GPIO4.
    let project = project().display().to_string();
    let firmware = format!("firmware=\"{project}\" bin=button");
    let main = format!(
        "* two C3s\nV1 vdd 0 3.3\nVEN en2 0 PWL(0 0 1m 0 1.000001m 3.3)\nR1 a_gpio4 0 10k\n\
         {}{}.tran 0 5m\n.end\n",
        c3_line("X1", "a_", &[("gpio5", "link")], &firmware),
        c3_line("X2", "b_", &[("gpio4", "link"), ("en", "en2")], &firmware),
    );
    let netlist = parse_in("two", &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    let link = crossings(&ds, "V(link)", 1.65);
    let out = crossings(&ds, "V(a_gpio4)", 1.65);
    let fall = link
        .iter()
        .find(|&&(_, up)| !up)
        .expect("X2 drives GPIO4 low")
        .0;
    // `button`'s own start to GPIO4 low, run alone from X2's release: EN through
    // 0.75·VDD, 0.75 ns into its rise, tick 480 000.36. From that very tick, as the start
    // waits for RC_SLOW_CLK's edges (esp-hal's calibration).
    let program = elf("button").unwrap();
    let alone_firmware = simf_esp32c3::Firmware::read(&program).unwrap();
    let mut alone =
        simf_esp32c3::Esp32c3::new(&alone_firmware, simf_esp32c3::Boot::Bootloader).unwrap();
    use simf_mcu::Mcu;
    alone.set_initial_input(simf_esp32c3::EN, false);
    alone.set_input(simf_esp32c3::EN, true, 480_001);
    let until = 50 * simf_esp32c3::TICK_HZ / 1000;
    let mut low = None;
    while alone.now() < until && low.is_none() {
        alone.run(until).unwrap();
        let mut changes = Vec::new();
        alone.take_changes(&mut changes);
        low = changes.into_iter().find(|c| {
            c.pin == 4
                && matches!(
                    c.drive,
                    simf_mcu::Drive::Pad {
                        out: Some(false),
                        ..
                    }
                )
        });
    }
    let want = low.expect("button drives GPIO4 low").ticks as f64 / simf_esp32c3::TICK_HZ as f64;
    assert!((fall - want).abs() < 20e-9, "{fall:e} s, want {want:e} s");
    let up = out
        .iter()
        .find(|&&(t, up)| up && t > fall)
        .expect("X1 toggles")
        .0;
    assert!(
        up - fall > 0.0 && up - fall < 5e-6,
        "fall {fall:e} s, toggle {up:e} s"
    );
}

#[test]
fn dc_and_ac_hold_it_in_its_reset_state() {
    let Some(hello) = elf("hello") else { return };
    // GPIO19 at reset: the USB pull-up, 2.2 kΩ, against 10 kΩ to ground.
    let bytes = std::fs::read(hello).unwrap();
    let main = format!(
        "* analyses\nV1 vdd 0 3.3 AC 1\nR19 c_gpio19 0 10k\n{}.op\n.dc V1 3 3.6 0.3\n\
         .ac lin 1 1k 1k\n.end\n",
        c3_line("X1", "c_", &[], "firmware=hello.elf")
    );
    let netlist =
        parse_in("analyses", &[("hello.elf", &bytes)], &main).unwrap_or_else(|e| panic!("{e}"));
    let sim = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    let divider = 10e3 / (10e3 + 2.2e3);
    let op = &sim.runs[0].datasets[0];
    assert!((signal(op, "V(c_gpio19)")[0] - 3.3 * divider).abs() < 1e-6);
    let dc = &sim.runs[0].datasets[1];
    for (k, vdd) in [3.0, 3.3, 3.6].into_iter().enumerate() {
        assert!((signal(dc, "V(c_gpio19)")[k] - vdd * divider).abs() < 1e-6);
    }
    let ac = &sim.runs[0].datasets[2];
    let gain = ac.signal("V(c_gpio19)").unwrap().complex(0);
    assert!((gain.re - divider).abs() < 1e-6, "{gain:?}");
}

#[test]
fn from_uic_it_powers_up_at_2_7_v() {
    let Some(blinky) = elf("blinky") else { return };
    // From 0 V, VDD ramps to 3.3 V in 1 µs: through 2.7 V at 0.818 µs, tick 392.7.
    // blinky's start alone from that tick (it waits for RC_SLOW_CLK's edges, in esp-hal's
    // calibration), to GPIO4 driven high.
    let firmware = simf_esp32c3::Firmware::read(&blinky).unwrap();
    let mut alone = simf_esp32c3::Esp32c3::new(&firmware, simf_esp32c3::Boot::Bootloader).unwrap();
    use simf_mcu::Mcu;
    let at = 393;
    alone.set_initial_input(simf_esp32c3::VDD_INPUT, false);
    alone.set_input(simf_esp32c3::VDD_INPUT, true, at);
    let until = 50 * simf_esp32c3::TICK_HZ / 1000;
    let mut changes = Vec::new();
    while alone.now() < until && changes.is_empty() {
        alone.run(until).unwrap();
        alone.take_changes(&mut changes);
    }
    let project = project().display().to_string();
    let main = format!(
        "* uic\nV1 vdd 0 PWL(0 0 1u 3.3)\nR4 c_gpio4 0 1k\n{}.tran 0 2.6m uic\n.end\n",
        c3_line(
            "X1",
            "c_",
            &[],
            &format!("firmware=\"{project}\" bin=blinky")
        )
    );
    let netlist = parse_in("uic", &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    let rise = crossings(&ds, "V(c_gpio4)", 1.65);
    assert_eq!(rise.len(), 1, "{rise:?}");
    let want = changes[0].ticks as f64 / simf_esp32c3::TICK_HZ as f64;
    assert!(
        (rise[0].0 - want).abs() < 20e-9,
        "rose at {:e} s, want {want:e} s",
        rise[0].0
    );
}

/// The warnings about the supply of a chip on `vdd` driven by `supply`, its EN on
/// `enable`'s source, over 200 µs.
fn supply_warnings(test: &str, supply: &str, enable: &str) -> Vec<String> {
    let project = project().display().to_string();
    let main = format!(
        "* supply\nV1 vdd 0 {supply}\nVEN en 0 {enable}\nR4 c_gpio4 0 1k\n{}\
         .tran 0 200u\n.end\n",
        c3_line(
            "X1",
            "c_",
            &[("en", "en")],
            &format!("firmware=\"{project}\" bin=blinky")
        )
    );
    let netlist = parse_in(test, &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let sim = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    sim.warnings
        .into_iter()
        .filter(|w| w.contains("supply"))
        .collect()
}

#[test]
fn a_supply_outside_the_datasheets_range_is_warned_of_once() {
    if built().is_none() {
        return;
    }
    // Datasheet v2.5, Table 5-2: VDD 3.0 to 3.6 V.
    for (k, volts) in ["2.9", "3.7"].iter().enumerate() {
        let w = supply_warnings(&format!("supply_out{k}"), volts, volts);
        assert_eq!(w.len(), 1, "{volts} V: {w:?}");
        for part in ["X1:chip", "at t = ", &format!("{volts} V"), "3 to 3.6 V"] {
            assert!(w[0].contains(part), "no `{part}`: {}", w[0]);
        }
    }
    // Within a millivolt of an end, as a regulator's rounding may leave it, too.
    for (k, volts) in ["3.0", "3.3", "3.6", "2.9995", "3.6005"].iter().enumerate() {
        let w = supply_warnings(&format!("supply_in{k}"), volts, volts);
        assert_eq!(w, [""; 0], "{volts} V");
    }
    // Each run of a .step has its own.
    let w = supply_warnings("supply_step", "{v}\n.step param v list 2.9 3.3 3.7", "3.3");
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].contains("2.9 V") && w[1].contains("3.7 V"), "{w:?}");
}

#[test]
fn a_supply_is_checked_from_where_the_chip_leaves_its_reset() {
    if built().is_none() {
        return;
    }
    // VDD rises over 100 µs; EN goes up at 150 µs: nothing ran below 3.0 V.
    let ramp = "PWL(0 0 100u 3.3)";
    let w = supply_warnings("supply_held", ramp, "PWL(0 0 150u 0 151u 3.3)");
    assert_eq!(w, [""; 0]);
    // VDD sags to 2.8 V at 100 µs, the chip running: said once, at that time, though it
    // comes back and sags again.
    let sag = "PWL(0 3.3 100u 3.3 101u 2.8 120u 2.8 121u 3.3 140u 3.3 141u 2.8)";
    let w = supply_warnings("supply_sag", sag, "3.3");
    assert_eq!(w.len(), 1, "{w:?}");
    let at: f64 = w[0]
        .split("at t = ")
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .and_then(|s| s.parse().ok())
        .expect("a time");
    assert!((100.5e-6..102e-6).contains(&at), "{}", w[0]);
}

// The UARTs (10e1).

/// The events of a dataset, and those that contain `part`.
fn events_with(ds: &simf_core::Dataset, part: &str) -> Vec<String> {
    ds.events
        .iter()
        .filter(|e| e.what.contains(part))
        .map(|e| e.what.clone())
        .collect()
}

/// A C3 running `bin` with a `uart()` source typing `text` at `baud` into GPIO5 from
/// `delay`, GPIO4 (its TX) loaded by 100 kΩ; the dataset of a run to `tstop`.
fn echo_run(
    test: &str,
    bin: &str,
    text: &str,
    baud: &str,
    delay: &str,
    tstop: &str,
) -> simf_core::Dataset {
    let project = project().display().to_string();
    let main = format!(
        "* {test}\nV1 vdd 0 3.3\nVRX gpio5 0 uart(\"{text}\" baud={baud} v=3.3 delay={delay})\n\
         RTX gpio4 0 100k\n{}.tran 0 {tstop}\n.end\n",
        chip("X1", &format!("firmware=\"{project}\" bin={bin}")),
    );
    let netlist = parse_in(test, &[], &main).unwrap_or_else(|e| panic!("{e}"));
    dataset(&netlist)
}

#[test]
fn a_c3_echoes_in_upper_case_what_a_uart_source_types_at_115200_baud() {
    if built().is_none() {
        return;
    }
    let ds = echo_run("echo", "echo", "hi\\n", "115200", "3m", "4m");
    assert_eq!(
        events_with(&ds, "UART1 received"),
        [
            "X1:chip UART1 received 0x68 'h'",
            "X1:chip UART1 received 0x69 'i'",
            "X1:chip UART1 received 0x0a '\\n'",
        ]
    );
    assert_eq!(
        events_with(&ds, "UART1 sent"),
        [
            "X1:chip UART1 sent 0x48 'H'",
            "X1:chip UART1 sent 0x49 'I'",
            "X1:chip UART1 sent 0x0a '\\n'",
        ]
    );
    // The reply's start bit: GPIO4 falls (the first time after the source starts) once
    // the 'h' is in, its stop bit's middle at 3 ms + 9.5 bits.
    let bit = 1.0 / 115_200.0;
    let fall = first_fall(&ds, 3e-3);
    assert!(
        fall > 3e-3 + 9.5 * bit && fall < 3e-3 + 9.5 * bit + 50e-6,
        "the reply started at {fall:e} s"
    );
}

#[test]
fn an_async_c3_reads_on_the_rx_timeout_and_echoes_at_9600_baud() {
    if built().is_none() {
        return;
    }
    let ds = echo_run("async", "uart_async", "abc", "9600", "3m", "21m");
    assert!(
        printed(&ds).ends_with("Ready\ngot 3\n"),
        "printed: {:?}",
        printed(&ds)
    );
    assert_eq!(
        events_with(&ds, "UART1 sent"),
        [
            "X1:chip UART1 sent 0x41 'A'",
            "X1:chip UART1 sent 0x42 'B'",
            "X1:chip UART1 sent 0x43 'C'",
        ]
    );
    // The reply waits for the RX timeout: esp-hal's 10 symbols of 10 bits, 100 bit times
    // after the 'c's stop bit (3 frames of 10 bits from 3 ms), then the task's few µs.
    let bit = 1.0 / 9_600.0;
    let fall = first_fall(&ds, 3e-3);
    let timeout = 3e-3 + 30.0 * bit + 100.0 * bit;
    assert!(
        fall > timeout && fall < timeout + 200e-6,
        "the reply started at {fall:e} s, the timeout at {timeout:e} s"
    );
}

#[test]
fn an_async_c3_reads_32_bytes_on_rxfifo_full_without_waiting_for_the_timeout() {
    if built().is_none() {
        return;
    }
    // 36 bytes: read_async lowers the threshold to its buffer's 32, so RXFIFO_FULL comes
    // when the 32nd is in (at the threshold), long before any timeout. The read takes
    // 32; the next waits for the last 4 and takes them at the timeout.
    let text = "abcdefghijklmnopqrstuvwxyz0123456789";
    let ds = echo_run("full", "uart_async", text, "9600", "3m", "60m");
    assert!(
        printed(&ds).ends_with("Ready\ngot 32\ngot 4\n"),
        "printed: {:?}",
        printed(&ds)
    );
    let bit = 1.0 / 9_600.0;
    let full = 3e-3 + 31.0 * 10.0 * bit + 9.5 * bit;
    let fall = first_fall(&ds, 3e-3);
    assert!(
        fall > full && fall < full + 200e-6,
        "the reply started at {fall:e} s, the 32nd byte was in at {full:e} s"
    );
    let sent = events_with(&ds, "UART1 sent");
    assert_eq!(sent[0], "X1:chip UART1 sent 0x41 'A'");
}

/// When GPIO4 first falls after `after`: a reply's first start bit.
fn first_fall(ds: &simf_core::Dataset, after: f64) -> f64 {
    crossings(ds, "V(gpio4)", 1.65)
        .into_iter()
        .find(|&(t, up)| !up && t > after)
        .expect("GPIO4 falls")
        .0
}

/// What the C3 printed on the USB Serial/JTAG, from its events.
fn printed(ds: &simf_core::Dataset) -> String {
    events_with(ds, "USB Serial/JTAG sent")
        .iter()
        .map(|w| {
            let hex = w.split("sent 0x").nth(1).unwrap();
            char::from(u8::from_str_radix(&hex[..2], 16).unwrap())
        })
        .collect()
}

#[test]
fn an_atmega328p_and_a_c3_talk_over_their_uarts_at_9600_and_115200_baud() {
    if built().is_none() {
        return;
    }
    // The ATmega (5 V, 16 MHz) sends "ok\n" from PD1 into the C3's GPIO5 (UART1's RX);
    // the C3 answers in upper case from GPIO4 into PD0. At 9600 baud the async echo
    // answers on the RX timeout (100 bit times after the '\n'), at 115 200 the blocking
    // echo byte by byte; the ATmega's 115 200 is 117 647 (UBRR0 = 16 with U2X0).
    let project = project().display().to_string();
    for (baud, hex, bin, tstop) in [
        (9600, "ok9600.hex", "uart_async", "26m"),
        (115_200, "ok115200.hex", "echo", "7m"),
    ] {
        let program =
            std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/avr/{hex}")))
                .unwrap();
        let main = format!(
            "* uarts\nVCC5 vcc5 0 5\nV1 vdd 0 3.3\n{}{}.tran 0 {tstop}\n.end\n",
            atmega(
                "X1",
                &[("pd1", "to_c3"), ("pd0", "to_avr")],
                &format!("firmware={hex} lfuse=0xC0")
            ),
            c3_line(
                "X2",
                "c_",
                &[("gpio5", "to_c3"), ("gpio4", "to_avr")],
                &format!("firmware=\"{project}\" bin={bin}")
            ),
        );
        let netlist = parse_in(&format!("uarts{baud}"), &[(hex, &program)], &main)
            .unwrap_or_else(|e| panic!("{e}"));
        let ds = dataset(&netlist);
        assert_eq!(
            events_with(&ds, "UART1 received"),
            [
                "X2:chip UART1 received 0x6f 'o'",
                "X2:chip UART1 received 0x6b 'k'",
                "X2:chip UART1 received 0x0a '\\n'",
            ],
            "{baud} baud"
        );
        assert_eq!(
            events_with(&ds, "USART0 received"),
            [
                "X1:chip USART0 received 0x4f 'O'",
                "X1:chip USART0 received 0x4b 'K'",
                "X1:chip USART0 received 0x0a '\\n'",
            ],
            "{baud} baud"
        );
    }
}

// The LEDC and ADC1 (10e2).

#[test]
fn a_c3s_ledc_puts_esp_hals_pwm_on_gpio4_at_its_exact_period_and_duty() {
    if built().is_none() {
        return;
    }
    // 5 kHz with 10 bits from the 80 MHz APB: a divider of 15 + 160/256, a count of
    // 15.625 cycles; 1024 counts are 16 000 cycles (200 µs) and 256 counts 4000 (50 µs)
    // exactly, the fraction's spread evening out over them. 25 %, then 75 % after
    // "duty 75" (10 ms on).
    let project = project().display().to_string();
    let main = format!(
        "* pwm\nV1 vdd 0 3.3\nRL gpio4 0 100k\nRF gpio4 rc 1k\nCF rc 0 1u\n{}.tran 0 18m\n.end\n",
        chip("X1", &format!("firmware=\"{project}\" bin=pwm")),
    );
    let netlist = parse_in("pwm", &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    assert!(
        printed(&ds).ends_with("duty 25\nduty 75\n"),
        "{:?}",
        printed(&ds)
    );
    let edges = crossings(&ds, "V(gpio4)", 1.65);
    let rises: Vec<f64> = edges.iter().filter(|e| e.1).map(|e| e.0).collect();
    let pulses: Vec<(f64, f64)> = rises
        .iter()
        .filter_map(|&r| {
            let fall = edges.iter().find(|e| !e.1 && e.0 > r)?.0;
            Some((r, fall - r))
        })
        .collect();
    assert!(pulses.len() > 70, "{} pulses", pulses.len());
    for pair in rises.windows(2) {
        let period = pair[1] - pair[0];
        assert!(
            (period - 200e-6).abs() < 20e-9,
            "a period of {period:e} s at {:e}",
            pair[0]
        );
    }
    let first = pulses[0].0;
    for &(at, width) in &pulses {
        let expected = if at < first + 9e-3 {
            50e-6
        } else if at > first + 11e-3 {
            150e-6
        } else {
            continue;
        };
        assert!(
            (width - expected).abs() < 20e-9,
            "{width:e} s high at {at:e}"
        );
    }
    // The RC (τ = 1 ms) settles in the 7 ms after the change; over the last 5 whole
    // periods its mean is the output's: 75 % of 3.3 V, less the pin's drive
    // resistance against the 100k.
    let mean = mean_over(&ds, "V(rc)", 17e-3, 18e-3);
    assert!((mean - 0.75 * 3.3).abs() < 0.03, "V(rc) averages {mean}");
}

/// `name`'s mean from `t0` to `t1` by the trapezoid rule over the points inside.
fn mean_over(ds: &simf_core::Dataset, name: &str, t0: f64, t1: f64) -> f64 {
    let time = signal(ds, "time");
    let v = signal(ds, name);
    let mut area = 0.0;
    for k in 1..time.len() {
        let (a, b) = (time[k - 1].max(t0), time[k].min(t1));
        if b > a {
            let at =
                |t: f64| v[k - 1] + (v[k] - v[k - 1]) * (t - time[k - 1]) / (time[k] - time[k - 1]);
            area += (at(a) + at(b)) / 2.0 * (b - a);
        }
    }
    area / (t1 - t0)
}

#[test]
fn a_c3s_adc_reads_raw_and_calibrated_codes_as_its_factory_calibration_gives() {
    if built().is_none() {
        return;
    }
    // At 11 dB, by ESP-IDF v5.5.5's curve fitting for code 2000 at 1370 mV: v = 0.685 mV a
    // code, and v + 1.4912 + 0.022855 v − 3.5639e-5 v² + 1.7996e-8 v³ − 4.2046e-12 v⁴ mV is
    // the voltage. 1.0 V: v = 997.4 → code 1456; 0.6 V: v = 594.6 → code 868, which the
    // basic calibration leaves as it is, and the line calibration gives without the
    // polynomial: ⌊868 · 44892 / 65536⌋ = 594 mV.
    let project = project().display().to_string();
    let main = format!(
        "* adc\nV1 vdd 0 3.3\nVA gpio0 0 1.0\nVB gpio1 0 0.6\nVC gpio4 0 0.6\n{}.tran 0 10m\n.end\n",
        chip("X1", &format!("firmware=\"{project}\" bin=adc")),
    );
    let netlist = parse_in("adc", &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    assert!(
        printed(&ds).ends_with("raw 1456 basic 868 line 594\n".repeat(3).as_str()),
        "{:?}",
        printed(&ds)
    );
}

// The I2C and SPI masters (10e3), with an ATmega328P as the slave.

/// An ATmega328P at 3.3 V on an 8 MHz external clock (within its speed at 3.3 V,
/// datasheet Figure 29-1), running `hex` from `tests/avr`, its pins on `nodes`.
fn atmega_3v3(nodes: &[(&str, &str)], hex: &str) -> (String, Vec<u8>) {
    let program =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/avr/{hex}")))
            .unwrap();
    let mut all = vec![("vcc", "vdd"), ("avcc", "vdd")];
    all.extend_from_slice(nodes);
    (
        atmega("X1", &all, &format!("firmware={hex} clock=8Meg lfuse=0xC0")),
        program,
    )
}

#[test]
fn a_c3s_i2c_master_writes_and_reads_an_atmega328p_slave_and_gets_a_nack_from_no_one() {
    if built().is_none() {
        return;
    }
    // The ATmega (`twislave.S`) at 0x42 stores what it is written and gives back each
    // byte plus 1, holding SCL about 25 µs before taking each data byte. 4.7 kΩ pull-ups.
    let project = project().display().to_string();
    let (avr, program) = atmega_3v3(&[("pc4", "sda"), ("pc5", "scl")], "twislave.hex");
    let main = format!(
        "* i2c\nV1 vdd 0 3.3\nRSDA sda vdd 4.7k\nRSCL scl vdd 4.7k\n{avr}{}.tran 0 9m\n.end\n",
        c3_line(
            "X2",
            "c_",
            &[("gpio4", "sda"), ("gpio5", "scl")],
            &format!("firmware=\"{project}\" bin=i2c")
        ),
    );
    let netlist =
        parse_in("i2c", &[("twislave.hex", &program)], &main).unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    assert_eq!(
        printed(&ds),
        "Init!\nwrite ok\nread 02 03 04\nwrite ok\nread 08 03\n0x50 AcknowledgeCheckFailed(Unknown)\nwrite ok\n"
    );
    let bytes = events_with(&ds, "I2C master");
    assert_eq!(
        bytes[..4],
        [
            "X2:chip I2C master wrote 0x84, got ACK",
            "X2:chip I2C master wrote 0x01, got ACK",
            "X2:chip I2C master wrote 0x02, got ACK",
            "X2:chip I2C master wrote 0x03, got ACK",
        ]
    );
    assert!(
        bytes.contains(&"X2:chip I2C master wrote 0xa0, got NACK".to_string()),
        "{bytes:?}"
    );
    // esp-hal's 100 kHz from the 40 MHz crystal: low 200 cycles, then high 99 + 103,
    // 10.05 µs a period; the address byte's SCL rises 10.05 µs apart (the RC of 4.7 kΩ
    // and the pins delays each rise alike).
    let rises: Vec<f64> = crossings(&ds, "V(scl)", 1.65)
        .into_iter()
        .filter(|e| e.1)
        .map(|e| e.0)
        .collect();
    for pair in rises[..8].windows(2) {
        assert!((pair[1] - pair[0] - 10.05e-6).abs() < 20e-9, "{pair:?}");
    }
    // After the first data byte's ACK the ATmega holds SCL about 25 µs.
    let longest = rises.windows(2).map(|p| p[1] - p[0]).fold(0.0, f64::max);
    assert!(longest > 30e-6, "no stretched clock: {longest:e}");
}

#[test]
fn a_c3_reads_a_register_of_an_atmega328p_with_a_repeated_start() {
    if built().is_none() {
        return;
    }
    // The same circuit: 1, 2, 3 written, then 7 written and two bytes read in one
    // transfer. The ATmega gives back its buffer's 7 and 2, each plus 1; then a plain
    // write still works.
    let project = project().display().to_string();
    let (avr, program) = atmega_3v3(&[("pc4", "sda"), ("pc5", "scl")], "twislave.hex");
    let main = format!(
        "* i2c\nV1 vdd 0 3.3\nRSDA sda vdd 4.7k\nRSCL scl vdd 4.7k\n{avr}{}.tran 0 7m\n.end\n",
        c3_line(
            "X2",
            "c_",
            &[("gpio4", "sda"), ("gpio5", "scl")],
            &format!("firmware=\"{project}\" bin=i2c_restart")
        ),
    );
    let netlist = parse_in("i2c_restart", &[("twislave.hex", &program)], &main)
        .unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    assert_eq!(printed(&ds), "Init!\nwrite ok\nread 08 03\nwrite ok\n");
    // On the wires: a START or STOP is SDA falling or rising with SCL high. Three
    // transfers, the second with one START inside it.
    let scl = crossings(&ds, "V(scl)", 1.65);
    let marks: String = crossings(&ds, "V(sda)", 1.65)
        .into_iter()
        .filter(|&(t, _)| scl.iter().rfind(|e| e.0 < t).is_none_or(|e| e.1))
        .map(|(_, rising)| if rising { 'P' } else { 'S' })
        .collect();
    assert_eq!(marks, "SPSSPSP");
    assert_eq!(events_with(&ds, "TWI 0xa0").len(), 3);
}

#[test]
fn a_c3s_async_i2c_slave_serves_another_c3() {
    if built().is_none() {
        return;
    }
    // `i2c_master` writes 1, 32 and 60 bytes to 0x55, reads 21, 5 and 24, writes to
    // 0x50 (nobody) and writes again; `i2c_slave_async` answers each read 3 ms late with
    // 13 bytes, and past them esp-hal gives 0xff.
    let project = project().display().to_string();
    let main = format!(
        "* i2c\nV1 vdd 0 3.3\nRSDA sda vdd 4.7k\nRSCL scl vdd 4.7k\n{}{}.tran 0 0.45\n.end\n",
        c3_line(
            "X1",
            "a_",
            &[("gpio2", "sda"), ("gpio3", "scl")],
            &format!("firmware=\"{project}\" bin=i2c_slave_async")
        ),
        c3_line(
            "X2",
            "b_",
            &[("gpio4", "sda"), ("gpio5", "scl")],
            &format!("firmware=\"{project}\" bin=i2c_master")
        ),
    );
    let netlist = parse_in("i2c_async", &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    let by = |chip: &str| {
        let mut one = ds.clone();
        one.events.retain(|e| e.what.starts_with(chip));
        printed(&one)
    };
    let written: Vec<u8> = (1..=60).collect();
    let hello = b"Hello from C3";
    let answer = |n: usize| -> Vec<u8> {
        let all = hello.iter().copied().chain(std::iter::repeat(0xff));
        all.take(n).collect()
    };
    assert_eq!(
        by("X2:chip"),
        format!(
            "write 1: Ok(())\nwrite 32: Ok(())\nwrite 60: Ok(())\nread 21: Ok(()) {:02x?}\n\
             read 5: Ok(()) {:02x?}\nread 24: Ok(()) {:02x?}\n\
             0x50: Err(AcknowledgeCheckFailed(Unknown))\nwrite 1: Ok(())\n",
            answer(21),
            answer(5),
            answer(24)
        )
    );
    let slave = by("X1:chip");
    let lines: Vec<&str> = slave.lines().collect();
    assert_eq!(
        lines[..4],
        [
            "listening".to_string(),
            format!("written {:02x?}", &written[..1]),
            format!("written {:02x?}", &written[..32]),
            format!("written {:02x?}", &written[..]),
        ]
    );
    assert!(
        lines[4..7].iter().all(|l| l.starts_with("read Ok(")),
        "{lines:?}"
    );
    assert_eq!(lines[7..], ["written [09]"]);
    // SCL is held for the slave's 3 ms, three times.
    let held = crossings(&ds, "V(scl)", 1.65)
        .windows(2)
        .filter(|w| !w[0].1 && w[1].0 - w[0].0 > 2.9e-3)
        .count();
    assert_eq!(held, 3);
}

#[test]
fn a_c3s_spi_master_exchanges_bytes_with_an_atmega328p_slave_in_all_four_modes() {
    if built().is_none() {
        return;
    }
    // The ATmega (`spislave.S`) in the mode its PD2 (CPHA) and PD3 (CPOL) say sends back
    // 0xA5 and then each byte it got, one byte late; the C3 reads the mode from GPIO6
    // and GPIO7, tied to the same nodes. CS has a board's 10 kΩ pull-up: the ATmega is
    // not selected while the C3 sets its pins up.
    let project = project().display().to_string();
    for mode in 0..4 {
        let (cpha, cpol) = (mode & 1, mode >> 1);
        let (avr, program) = atmega_3v3(
            &[
                ("pb2", "cs"),
                ("pb3", "mosi"),
                ("pb4", "miso"),
                ("pb5", "sck"),
                ("pd2", "cpha"),
                ("pd3", "cpol"),
            ],
            "spislave.hex",
        );
        let main = format!(
            "* spi\nV1 vdd 0 3.3\nRCS cs vdd 10k\nVA cpha 0 {}\nVB cpol 0 {}\n{avr}{}.tran 0 6m\n.end\n",
            3.3 * f64::from(cpha),
            3.3 * f64::from(cpol),
            c3_line(
                "X2",
                "c_",
                &[
                    ("gpio4", "sck"),
                    ("gpio5", "mosi"),
                    ("gpio10", "miso"),
                    ("gpio1", "cs"),
                    ("gpio6", "cpha"),
                    ("gpio7", "cpol")
                ],
                &format!("firmware=\"{project}\" bin=spi")
            ),
        );
        let netlist = parse_in(&format!("spi{mode}"), &[("spislave.hex", &program)], &main)
            .unwrap_or_else(|e| panic!("{e}"));
        let ds = dataset(&netlist);
        assert_eq!(
            printed(&ds),
            format!("Init!\nmode {mode} got a5 11 22 33\ngot 44 55\n"),
            "mode {mode}"
        );
        // 1 MHz: SCK's leading edges 1 µs apart inside a byte.
        let edges = crossings(&ds, "V(sck)", 1.65);
        let leading: Vec<f64> = edges
            .iter()
            .filter(|e| e.1 == (cpol == 0))
            .map(|e| e.0)
            .collect();
        for pair in leading[..8].windows(2) {
            assert!(
                (pair[1] - pair[0] - 1e-6).abs() < 20e-9,
                "mode {mode}: {pair:?}"
            );
        }
    }
}

// Light sleep (10e4).

#[test]
fn a_c3_sleeps_lightly_and_wakes_on_its_timer_a_button_and_its_uart() {
    if built().is_none() {
        return;
    }
    // `sleep`: a 5 ms deadline; then GPIO6's low level (a button, pressed at 12 ms through
    // 1 kΩ against the pad's pull-up); then UART1's third rising edge on GPIO5 ('U' at
    // 115 200 baud from 25 ms). GPIO4 toggles after each wake-up.
    let project = project().display().to_string();
    let main = format!(
        "* sleep\nV1 vdd 0 3.3\nRLED gpio4 0 100k\nVBTN btn 0 PULSE(3.3 0 12m 1u 1u 5m 100m)\n\
         RB gpio6 btn 1k\nVRX gpio5 0 uart(\"U\" baud=115200 v=3.3 delay=25m)\n{}.tran 0 30m\n.end\n",
        chip("X1", &format!("firmware=\"{project}\" bin=sleep")),
    );
    let netlist = parse_in("sleep", &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    // The corrected SYSTIMER counts the 5 ms slept: the wake-up comes at the end of the
    // RTC timer's cycle the deadline falls in (7.35 µs at most), then esp-hal's exit.
    let text = printed(&ds);
    let slept: u64 = text
        .strip_prefix("Init!\ntimer ")
        .and_then(|t| t.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("printed: {text:?}"));
    assert!((5000..=5020).contains(&slept), "slept {slept} µs");
    assert_eq!(
        text,
        format!("Init!\ntimer {slept} true\nbutton true\nuart true false\ndone\n")
    );
    let edges = crossings(&ds, "V(gpio4)", 1.65);
    assert_eq!(edges.len(), 3, "{edges:?}");
    let (timer, button, uart) = (edges[0], edges[1], edges[2]);
    assert!(timer.1 && timer.0 > 5e-3 && timer.0 < 8e-3, "{timer:?}");
    // A wake-up's toggle comes within 30 µs: esp-hal reads the RTC timer after the sleep
    // (10 µs of ets_delay_us) and corrects SYSTIMER first.
    assert!(
        !button.1 && button.0 > 12e-3 && button.0 < 12e-3 + 30e-6,
        "{button:?}"
    );
    // 'U' (0x55): rising edges at the ends of the start bit and of data bits 1 and 3;
    // the third, 5 bit times from the start, wakes the chip.
    let third = 25e-3 + 5.0 / 115_200.0;
    assert!(
        uart.1 && uart.0 > third && uart.0 < third + 30e-6,
        "{uart:?}"
    );
    // The 'U' itself was lost in the sleep.
    assert!(events_with(&ds, "UART1 received 0x55").is_empty());
}

// -----------------------------------------------------------------------------------
// The start page's ESP32-C3 example (10f).

/// What the C3 sent on `line` (`UART0`, `USB Serial/JTAG`), from its events.
fn sent_on(ds: &simf_core::Dataset, line: &str) -> String {
    events_with(ds, &format!("{line} sent"))
        .iter()
        .map(|w| {
            let hex = w.split("sent 0x").nth(1).unwrap();
            char::from(u8::from_str_radix(&hex[..2], 16).unwrap())
        })
        .collect()
}

/// The example's program (`examples/schematics/c3_blink`) on a bare chip wired as the
/// DevKit wires it: EN's 10 kΩ and 1 µF, BOOT (GPIO9) a switch to ground with only the
/// pad's pull-up, no USB host (`usb=0`: the board's USB goes to a USB-to-UART bridge on
/// UART0), and an LED with 330 Ω on GPIO4. BOOT is pressed from 0.8 s for 50 ms.
#[test]
fn the_c3_example_blinks_every_500_ms_and_prints_on_uart0() {
    if built().is_none() {
        return;
    }
    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/schematics/c3_blink")
        .display()
        .to_string();
    let main = format!(
        "* the C3 example\nV1 vdd 0 3.3\nREN vdd en 10k\nCEN en 0 1u\n\
         RLED gpio4 led_a 330\nXLED led_a 0 led\n\
         VB boot 0 PULSE(0 1 0.8 1u 1u 50m 10)\nSBOOT gpio9 0 boot 0 SBTN\n\
         .model SBTN VSWITCH(RON=0.1 ROFF=1e12 VON=0.6 VOFF=0.4)\n\
         {}.tran 0 1.3 uic\n.end\n",
        c3_line(
            "X1",
            "",
            &[("en", "en")],
            &format!("firmware=\"{example}\" usb=0")
        ),
    );
    let netlist = parse_in("example", &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let ds = dataset(&netlist);
    // esp-println prints to UART0 when no USB host sends SOF frames.
    assert_eq!(
        sent_on(&ds, "UART0"),
        "Hello from the ESP32-C3\nblink 1\nbutton\nblink 2\n"
    );
    assert_eq!(sent_on(&ds, "USB Serial/JTAG"), "");
    // Powered up from rest (`uic`, as the window's Play starts): EN rises through
    // 0.75 VDD after 10k·1µ·ln 4 = 13.86 ms; the program's start path to its first
    // await (esp_hal::init, esp-rtos, the greeting) is 2.48 ms (measured without `uic`,
    // where EN starts high: the first change at 0.502477 s); the first change comes
    // 500 ms later, the next 500 ms after that plus the loop's own time (embassy's
    // timer starts when the loop awaits it). Measured: 0.516161 s, 0.18 ms before
    // 0.51634 s, the solver's steps over the RC (no tmax over 1.3 s; 10d2 saw the same).
    let edges = crossings(&ds, "V(gpio4)", 1.65);
    assert_eq!(edges.len(), 2, "{edges:?}");
    let (on, off) = (edges[0], edges[1]);
    assert!(on.1 && !off.1, "{edges:?}");
    assert!(on.0 > 0.5160 && on.0 < 0.5167, "on at {}", on.0);
    let period = off.0 - on.0;
    assert!((0.5..0.5002).contains(&period), "period {period}");
    eprintln!("example: on at {:.7} s, period {:.7} s", on.0, period);
}

/// The DevKit board's `X` line: its pins on nodes of their own names (GND on 0), and
/// `parameters`.
fn devkit(parameters: &str) -> String {
    let pins = [
        "v3v3", "io2", "io3", "rst", "io0", "io1", "io10", "v5", "0", "tx", "rx", "io9", "io8",
        "io7", "io6", "io5", "io4", "io18", "io19",
    ];
    format!("XDK {} esp32c3_devkit {parameters}\n", pins.join(" "))
}

/// The example's program on the DevKit board (its 5 V, regulator, EN's RC, the
/// USB-to-UART bridge's UART0), from power-up, with `parameters` and an LED on IO4.
fn devkit_run(test: &str, parameters: &str, tstop: &str) -> simf_core::Dataset {
    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/schematics/c3_blink")
        .display()
        .to_string();
    let main = format!(
        "* {test}\nRLED io4 led_a 330\nXLED led_a 0 led\n{}.tran 0 {tstop} uic\n.end\n",
        devkit(&format!("firmware=\"{example}\" {parameters}")),
    );
    let netlist = parse_in(test, &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let sim = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    // The board's regulator keeps the chip in its supply range.
    assert!(
        !sim.warnings.iter().any(|w| w.contains("supply")),
        "{:?}",
        sim.warnings
    );
    sim.runs[0].datasets[0].clone()
}

#[test]
fn the_devkit_powers_its_chip_and_prints_on_uart0() {
    if built().is_none() {
        return;
    }
    let ds = devkit_run("devkit", "", "0.6");
    assert_eq!(sent_on(&ds, "UART0"), "Hello from the ESP32-C3\nblink 1\n");
    // The board's chip is named `c3` in it: its events say whose they are.
    let first = &events_with(&ds, "UART0 sent")[0];
    assert!(first.starts_with("XDK:c3:chip "), "{first}");
    let v = |name: &str| *signal(&ds, name).last().unwrap();
    assert!((v("V(v5)") - 5.0).abs() < 1e-9, "5V at {}", v("V(v5)"));
    assert!((v("V(v3v3)") - 3.3).abs() < 1e-9, "3V3 at {}", v("V(v3v3)"));
    // EN (RST) charges through 10 kΩ into 1 µF: through 0.75·3.3 V after 13.86 ms, the
    // program's first change 2.48 ms + 500 ms later (the bare chip's test).
    let edges = crossings(&ds, "V(io4)", 1.65);
    assert_eq!(edges.len(), 1, "{edges:?}");
    assert!(edges[0].0 > 0.5160 && edges[0].0 < 0.5167, "{edges:?}");
    // IO8 is held high by the board's 10 kΩ, IO9 by the pad's own pull-up.
    assert!(v("V(io8)") > 3.2 && v("V(io9)") > 3.2);
}

#[test]
fn the_devkit_held_in_boot_at_power_up_waits_in_download_mode() {
    if built().is_none() {
        return;
    }
    let ds = devkit_run("devkit_boot", "boot=1", "0.1");
    // GPIO9 low and GPIO8 high (the board's pull-up) at reset: joint download mode.
    let events = events_with(&ds, "XDK");
    assert!(
        events
            .iter()
            .any(|e| e.contains("boot: joint download mode, GPIO9 low at reset")),
        "{events:?}"
    );
    assert_eq!(sent_on(&ds, "UART0"), "");
}

#[test]
fn the_devkit_held_in_rst_does_not_start() {
    if built().is_none() {
        return;
    }
    let ds = devkit_run("devkit_rst", "rst=1", "0.1");
    // EN is shorted to ground: the chip is held in reset, it never prints.
    assert!(*signal(&ds, "V(rst)").last().unwrap() < 0.01);
    assert_eq!(sent_on(&ds, "UART0"), "");
    assert!(crossings(&ds, "V(io4)", 1.65).is_empty());
}

/// Bytes typed into a `uart()` source while a transient runs in pieces (as the window's
/// Serial monitor types) reach the C3's UART0: `echo0` sends them back in upper case.
#[test]
fn bytes_typed_during_a_live_run_reach_the_c3s_uart0() {
    if built().is_none() {
        return;
    }
    let project = project().display().to_string();
    let main = format!(
        "* typing\nV1 vdd 0 3.3\nVUSB u 0 uart(\"\" baud=115200)\nRUSB u rx 100\n\
         {}.tran 0 1\n.end\n",
        c3_line(
            "X1",
            "",
            &[("gpio20", "rx")],
            &format!("firmware=\"{project}\" bin=echo0 usb=0")
        ),
    );
    let netlist = parse_in("typing", &[], &main).unwrap_or_else(|e| panic!("{e}"));
    let mut sim = simf_netlist::prepare(&netlist, &simf_netlist::RunSettings::default()).unwrap();
    let spec = netlist.transient().unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    let mut events = Vec::new();
    sim.advance(&mut run, 5e-3).unwrap();
    events.extend(run.take_events());
    let uart = netlist.uart("VUSB").unwrap();
    let (frames, _) = uart.frames(b"hi\n", run.time());
    sim.append_waveform(&mut run, "VUSB", &frames).unwrap();
    sim.advance(&mut run, 8e-3).unwrap();
    events.extend(run.take_events());
    let sent: String = events
        .iter()
        .filter_map(|e| simf_esp32c3::serial_event(&e.what))
        .filter(|e| e.sent && e.line == "UART0")
        .map(|e| char::from(e.byte))
        .collect();
    assert_eq!(sent, "Ready\nHI\n", "{events:#?}");
}

/// 200 bytes typed at once into the USB Serial/JTAG come back in order, in upper case,
/// while the chip runs ahead of the circuit's solver; the same typing gives the same run
/// twice; and what refuses typing says why.
#[test]
fn bytes_typed_into_the_c3s_usb_port_come_back() {
    if built().is_none() {
        return;
    }
    const USB: &str = "USB Serial/JTAG";
    let project = project().display().to_string();
    let text: Vec<u8> = (0..200u8).map(|k| b'a' + k % 26).collect();
    let run = |usb: u8| {
        let main = format!(
            "* typing\nV1 vdd 0 3.3\n{}.tran 0 1\n.end\n",
            c3_line(
                "X1",
                "",
                &[],
                &format!("firmware=\"{project}\" bin=usb_echo usb={usb}")
            ),
        );
        let netlist = parse_in("typing_usb", &[], &main).unwrap_or_else(|e| panic!("{e}"));
        let mut sim =
            simf_netlist::prepare(&netlist, &simf_netlist::RunSettings::default()).unwrap();
        let spec = netlist.transient().unwrap();
        let mut run = sim.begin_transient(&spec).unwrap();
        sim.advance(&mut run, 5.3e-3).unwrap();
        let why = sim
            .send_bytes(&run, "X9", USB, b"a")
            .unwrap_err()
            .to_string();
        assert!(why.contains("no part of that name"), "{why}");
        let why = sim
            .send_bytes(&run, "X1:chip", "UART0", b"a")
            .unwrap_err()
            .to_string();
        assert!(why.contains("UART0 receives by its pin"), "{why}");
        if usb == 0 {
            let why = sim.send_bytes(&run, "X1:chip", USB, b"a").unwrap_err();
            assert_eq!(
                why.to_string(),
                "cannot change `X1:chip` during the run: no computer is connected to its USB port"
            );
            return Vec::new();
        }
        sim.send_bytes(&run, "x1:CHIP", USB, &text).unwrap();
        sim.advance(&mut run, 20e-3).unwrap();
        run.take_events()
    };
    let events = run(1);
    let bytes = |sent: bool| -> Vec<u8> {
        events
            .iter()
            .filter_map(|e| simf_esp32c3::serial_event(&e.what))
            .filter(|e| e.sent == sent && e.line == USB)
            .map(|e| e.byte)
            .collect()
    };
    assert_eq!(bytes(false), text);
    let expected = [b"Ready\n".to_vec(), text.to_ascii_uppercase()].concat();
    assert_eq!(bytes(true), expected);
    assert_eq!(run(1), events, "the same typing, the same run");
    run(0);
}
