//! Real firmware on SimF's ESP32-C3: the programs of `tests/firmware/esp32c3`, built with
//! cargo, run as a board boots them, alone and in circuits.
//!
//! The tests skip, saying so, when the firmware's Rust target is not installed; CI
//! installs it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::waveform::{PiecewiseLinear, SourceValue, Waveform};
use simf_core::{Circuit, Dataset, NodeId, Simulator, Transient};
use simf_esp32c3::electrical::{self, Nodes, pads};
use simf_esp32c3::{Boot, EN, Esp32c3, Firmware, GPIOS, Options, Serial, TICK_HZ, VDD_INPUT};
use simf_mcu::cargo::{self, BuildError, Builder, Program};
use simf_mcu::{Change, Drive, Mcu, McuSystem, Speculation, Ticks};

/// The firmware's Rust target.
const TARGET: &str = "riscv32imc-unknown-none-elf";

/// Builds the firmware: its programs, or `None` when its Rust target is not installed.
fn build() -> Option<Vec<Program>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/firmware/esp32c3");
    let program = cargo::find(None, |v| std::env::var_os(v)).expect("cargo");
    match Builder::new(program).build(&dir) {
        Ok(programs) => Some(programs),
        Err(BuildError::MissingTarget { target }) if target == TARGET => None,
        Err(e) => panic!("the firmware does not build: {e}"),
    }
}

/// What the program at `elf` prints on SimF's chip in `ms` milliseconds, as a board
/// boots it, on UART0 (`usb` false) or the USB-Serial-JTAG (`usb` true), with `\r`
/// dropped.
fn run_on_simf(elf: &Path, ms: u64, usb: bool) -> Result<String, String> {
    let firmware = Firmware::read(elf).map_err(|e| e.to_string())?;
    let options = Options {
        usb,
        ..Options::default()
    };
    let mut chip =
        Esp32c3::with_options(&firmware, Boot::Bootloader, options).map_err(|e| e.to_string())?;
    // A run stops at each change of a pin (UART0's TXD among them).
    let until = ms * TICK_HZ / 1000;
    let mut result = Ok(());
    while result.is_ok() && chip.now() < until {
        result = chip.run(until);
    }
    let mut bytes = Vec::new();
    let port = if usb {
        Serial::UsbSerialJtag
    } else {
        Serial::Uart0
    };
    chip.take_serial(port, &mut bytes);
    let text = String::from_utf8_lossy(&bytes).replace('\r', "");
    result.map_err(|e| format!("the chip stopped, having printed {text:?}: {e}"))?;
    Ok(text)
}

/// The firmware's programs (name, ELF), built once for every test; `None` (after a
/// message) when the target is missing.
fn programs() -> Option<&'static [(String, PathBuf)]> {
    static BUILT: OnceLock<Option<Vec<(String, PathBuf)>>> = OnceLock::new();
    BUILT
        .get_or_init(|| match build() {
            Some(programs) => Some(programs.into_iter().map(|p| (p.name, p.elf)).collect()),
            None => {
                eprintln!(
                    "skipped: the Rust target {TARGET} is not installed \
                     (`rustup target add {TARGET}`)"
                );
                None
            }
        })
        .as_deref()
}

fn elf(name: &str) -> Option<PathBuf> {
    let programs = programs()?;
    let found = programs.iter().find(|(n, _)| n == name);
    Some(
        found
            .unwrap_or_else(|| panic!("no program {name}"))
            .1
            .clone(),
    )
}

/// The chip booted as a board boots `elf`, with `usb` as given.
fn chip(elf: &Path, usb: bool) -> Esp32c3 {
    let firmware = Firmware::read(elf).unwrap();
    let options = Options {
        usb,
        ..Options::default()
    };
    Esp32c3::with_options(&firmware, Boot::Bootloader, options).unwrap()
}

/// What `hello` prints.
const HELLO: &str = "Init!\nBing!\nBing!\nBing!\nDone\n";

#[test]
fn hello_prints_on_uart0() {
    let Some(elf) = elf("hello") else { return };
    let simf = run_on_simf(&elf, 40, false).unwrap();
    assert_eq!(simf, HELLO);
}

#[test]
fn with_a_usb_host_hello_prints_the_same_on_the_usb_serial_jtag() {
    let Some(elf) = elf("hello") else { return };
    let mut chip = chip(&elf, true);
    run_to(&mut chip, 40 * TICK_HZ / 1000);
    let (mut usb, mut uart) = (Vec::new(), Vec::new());
    chip.take_serial(Serial::UsbSerialJtag, &mut usb);
    chip.take_serial(Serial::Uart0, &mut uart);
    assert_eq!(String::from_utf8_lossy(&usb).replace('\r', ""), HELLO);
    assert!(uart.is_empty(), "{:?}", String::from_utf8_lossy(&uart));
}

#[test]
fn the_bings_are_ten_milliseconds_apart() {
    let Some(elf) = elf("hello") else { return };
    let mut chip = chip(&elf, false);
    run_to(&mut chip, 40 * TICK_HZ / 1000);
    let mut events = Vec::new();
    chip.take_events(&mut events);
    let bings: Vec<Ticks> = events
        .iter()
        .filter(|(_, e)| e == "UART0 sent 0x42 'B'")
        .map(|&(t, _)| t)
        .collect();
    assert_eq!(bings.len(), 3, "{events:?}");
    // The first 'B' waits in the FIFO behind "Init!\n" (UART0 at 115 200 baud); the
    // later ones are written to an idle transmitter and start at their writes: 10 ms by
    // SYSTIMER apart, plus printing "Bing!" and reading the time, a few µs.
    let us = (bings[2] - bings[1]) as f64 * 1e6 / TICK_HZ as f64;
    assert!((10_000.0..10_020.0).contains(&us), "{us} µs");
    // "Init!\n" is 6 frames of 10 bits: the first 'B' 6 frames after the 'I'.
    let init = events
        .iter()
        .find(|(_, e)| e == "UART0 sent 0x49 'I'")
        .expect("Init!")
        .0;
    assert_eq!(bings[0] - init, 6 * 41_652);
}

#[test]
fn boot_state_reads_every_register_and_the_slow_clocks_period() {
    let Some(elf) = elf("boot_state") else { return };
    // UART0 at 115 200 baud: the 1 KB of text takes about 100 ms.
    let simf = run_on_simf(&elf, 300, false).unwrap();
    // The registers as the ROM and ESP-IDF's bootloader leave them, then as esp-hal's init
    // does. Left out: what the program's own printing changes (UART0_STATUS) and the
    // addresses its build decides (tdata2, syscall_table_ptr).
    let fixed: String = simf
        .lines()
        .filter(|l| {
            !["UART0_STATUS=", "tdata2=", "syscall_table_ptr="]
                .iter()
                .any(|name| l.starts_with(name))
        })
        .map(|l| format!("{l}\n"))
        .collect();
    let expected = include_str!("esp32c3/boot_state.txt").replace('\r', "");
    for (k, (got, want)) in fixed.lines().zip(expected.lines()).enumerate() {
        assert_eq!(got, want, "line {}", k + 1);
    }
    assert_eq!(fixed.lines().count(), expected.lines().count());
    // esp-hal's RC_SLOW_CLK period, from a count of 4706: round(4706 · 2^19 / 640).
    assert!(simf.contains("RTC_CNTL_STORE1=0x003ad333\n"), "{simf}");
}

#[test]
fn esp_hal_reads_the_chips_mac_and_revision_and_draws_random_numbers() {
    let Some(elf) = elf("chip_facts") else { return };
    let options = Options {
        usb: false,
        mac: [0x02, 0x11, 0x22, 0x33, 0x44, 0x55],
        ..Options::default()
    };
    let firmware = Firmware::read(&elf).unwrap();
    let mut chip = Esp32c3::with_options(&firmware, Boot::Bootloader, options).unwrap();
    run_to(&mut chip, 40 * TICK_HZ / 1000);
    let mut bytes = Vec::new();
    chip.take_serial(Serial::Uart0, &mut bytes);
    let text = String::from_utf8_lossy(&bytes).replace('\r', "");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 7, "{text}");
    assert_eq!(lines[0], "mac 02:11:22:33:44:55");
    assert_eq!(lines[1], "revision v0.4");
    let numbers: std::collections::BTreeSet<&str> = lines[2..6].iter().copied().collect();
    assert_eq!(numbers.len(), 4, "{text}");
    assert_eq!(lines[6], "done");
}

#[test]
fn a_rom_function_simf_does_not_have_is_named() {
    let Some(elf) = elf("rom_missing") else {
        return;
    };
    // Over the USB-Serial-JTAG, whose host reads at once: on UART0 the program stops
    // while "Init!\n" still waits in the FIFO.
    let error = run_on_simf(&elf, 20, true).unwrap_err();
    assert!(error.contains("\"Init!\\n\""), "{error}");
    assert!(
        error.contains(
            "the program called the ROM function `ets_efuse_get_uart_print_control` (0x40000728)"
        ),
        "{error}"
    );
}

#[test]
fn busys_loop_takes_one_cycle_an_instruction() {
    let Some(elf) = elf("busy") else { return };
    let simf = run_on_simf(&elf, 20, false).unwrap();
    assert_eq!(simf, "busy: n=0 us=10000\n");
}

/// A program in a circuit through [`McuSystem`] for `seconds`: the events (time, words).
fn in_a_circuit(elf: &Path, speculation: Speculation, seconds: f64) -> Vec<(f64, String)> {
    bench(chip(elf, true), speculation, seconds, |_, _, _| Vec::new()).events
}

/// What a chip did in a circuit: the events (time, words), its pins' changes, and the
/// solver's data.
struct Bench {
    events: Vec<(f64, String)>,
    changes: Vec<Change>,
    data: Dataset,
}

/// `chip` in a circuit through [`McuSystem`] for `seconds`, wired as
/// [`electrical::wiring`] says, against a 3.3 V supply `vdd`: `wire` adds parts to the
/// GPIOs' nodes (`gpio0` …) and returns the pins it wired; every other GPIO has 1 MΩ to
/// ground. EN is on the supply, unless `wire` returns [`EN`] among its pins: then it is
/// the node `en`.
fn bench(
    chip: Esp32c3,
    speculation: Speculation,
    seconds: f64,
    wire: impl FnOnce(&mut Circuit, &[NodeId], NodeId) -> Vec<usize>,
) -> Bench {
    let spec = Transient::new(0.0, seconds);
    bench_with(chip, speculation, &spec, wire)
}

/// [`bench`] with the transient `spec`.
fn bench_with(
    chip: Esp32c3,
    speculation: Speculation,
    spec: &Transient,
    wire: impl FnOnce(&mut Circuit, &[NodeId], NodeId) -> Vec<usize>,
) -> Bench {
    bench_supplied(chip, speculation, spec, SourceValue::dc(3.3), wire)
}

/// [`bench_with`] with VDD from `supply`.
fn bench_supplied(
    chip: Esp32c3,
    speculation: Speculation,
    spec: &Transient,
    supply: SourceValue,
    wire: impl FnOnce(&mut Circuit, &[NodeId], NodeId) -> Vec<usize>,
) -> Bench {
    let mut c = Circuit::new();
    let vdd = c.node("vdd");
    c.add_device(VoltageSource::with_value("VDD", vdd, NodeId::GROUND, supply).unwrap())
        .unwrap();
    let nodes: Vec<NodeId> = (0..GPIOS).map(|k| c.node(&format!("gpio{k}"))).collect();
    let wired = wire(&mut c, &nodes, vdd);
    for (k, &node) in nodes.iter().enumerate() {
        if !wired.contains(&k) {
            c.add_device(Resistor::new(format!("R{k}"), node, NodeId::GROUND, 1e6).unwrap())
                .unwrap();
        }
    }
    let en = if wired.contains(&EN) {
        c.node("en")
    } else {
        vdd
    };
    let nodes = Nodes {
        gpio: nodes.try_into().expect("22 GPIOs"),
        en,
        vdd,
        ground: NodeId::GROUND,
    };
    let wiring = electrical::wiring("U1 (esp32c3)", &nodes);
    let mut chip = chip;
    chip.sample_from_circuit();
    let system = McuSystem::new(chip, wiring)
        .unwrap()
        .with_speculation(speculation)
        .recording();
    let activity = system.activity();
    for device in system.devices().unwrap() {
        c.add_device(device).unwrap();
    }
    for leak in system.leaks().unwrap() {
        c.add_device(leak).unwrap();
    }
    c.add_subsystem(Box::new(system));
    let mut sim = Simulator::new(c).unwrap();
    let data = sim.transient(spec).unwrap();
    let events = data
        .events
        .iter()
        .map(|e| (e.time, e.what.clone()))
        .collect();
    let changes = activity.lock().unwrap().changes.clone();
    Bench {
        events,
        changes,
        data,
    }
}

/// Node `name`'s voltage at the last point at or before `t`.
fn volts(data: &Dataset, name: &str, t: f64) -> f64 {
    let times = &data.axis.as_ref().unwrap().values;
    let values = &data.signal(&format!("V({name})")).unwrap().values;
    let k = times.partition_point(|&x| x <= t);
    assert!(k > 0, "no point by {t}");
    values[k - 1]
}

/// What the chip printed, from its byte events ("... sent 0x41 'A'").
fn printed(events: &[(f64, String)]) -> String {
    events
        .iter()
        .filter(|(_, e)| e.contains(" sent 0x"))
        .filter_map(|(_, e)| e.split_once('\'').map(|(_, c)| c.trim_end_matches('\'')))
        .map(|c| match c {
            "\\n" => "\n",
            "\\r" => "",
            c => c,
        })
        .collect()
}

/// Pin `pin`'s changes: (tick, drive).
fn drives(changes: &[Change], pin: usize) -> Vec<(Ticks, Drive)> {
    changes
        .iter()
        .filter(|c| c.pin == pin)
        .map(|c| (c.ticks, c.drive))
        .collect()
}

/// A pad's output level in `drive`.
fn out(drive: Drive) -> Option<bool> {
    match drive {
        Drive::Pad { out, .. } => out,
        d => panic!("not a pad: {d:?}"),
    }
}

/// Runs `chip` to `until` through every stop at a change of a pin.
fn run_to(chip: &mut Esp32c3, until: Ticks) {
    while Mcu::now(chip) < until {
        chip.run(until).unwrap();
    }
}

/// `elf` booted as a board, run to `seconds` through every stop at a change: its
/// pins' changes.
fn chip_changes(chip: &mut Esp32c3, seconds: f64) -> Vec<Change> {
    let until = (seconds * TICK_HZ as f64) as Ticks;
    while Mcu::now(chip) < until {
        chip.run(until).unwrap();
    }
    let mut out = Vec::new();
    chip.take_changes(&mut out);
    out
}

#[test]
fn blinky_toggles_gpio4_every_500_ms_of_systimer_counts() {
    // esp-hal's `Delay` reads SYSTIMER's count at its start (as whole µs, count / 16)
    // and polls until the µs read are 500 000 more. Each toggle then comes at the
    // first poll after a µs boundary, 500 000 µs after the start's µs, the start being
    // a fixed path after the toggle before it: a period is 500 ms, less the start's
    // fraction of a µs, plus the path and the poll's lag (a few dozen cycles at
    // 80 MHz, well under a µs). So each period is within 1 µs of 500 ms.
    let Some(elf) = elf("blinky") else { return };
    let mut chip = chip(&elf, false);
    let changes = chip_changes(&mut chip, 1.6);
    let gpio4 = drives(&changes, 4);
    let levels: Vec<Option<bool>> = gpio4.iter().map(|&(_, d)| out(d)).collect();
    // init_gpio, the output enabled high, then three toggles.
    assert_eq!(
        levels[levels.len() - 4..],
        [Some(true), Some(false), Some(true), Some(false)],
        "{gpio4:?}"
    );
    let times: Vec<Ticks> = gpio4[gpio4.len() - 4..].iter().map(|c| c.0).collect();
    let us = TICK_HZ / 1_000_000;
    for pair in times.windows(2) {
        let period = pair[1] - pair[0];
        assert!(
            period.abs_diff(500_000 * us) < us,
            "{period} ticks: {} ns off",
            (period as i64 - (500_000 * us) as i64) * 1_000_000_000 / TICK_HZ as i64
        );
    }
}

/// The button's circuit: GPIO5 through `r` to a source that steps from 3.3 V to 0 at
/// `t_press`, with `cap` from GPIO5 to ground; GPIO4 with 1 kΩ to ground.
fn button_circuit(
    t_press: f64,
    r: f64,
    cap: f64,
) -> impl FnOnce(&mut Circuit, &[NodeId], NodeId) -> Vec<usize> {
    move |c, nodes, _| {
        let source = c.node("button");
        let press = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
            points: vec![(0.0, 3.3), (t_press, 3.3), (t_press + 1e-9, 0.0)],
        }));
        c.add_device(VoltageSource::with_value("VB", source, NodeId::GROUND, press).unwrap())
            .unwrap();
        c.add_device(Resistor::new("RB", source, nodes[5], r).unwrap())
            .unwrap();
        c.add_device(Capacitor::new("CB", nodes[5], NodeId::GROUND, cap).unwrap())
            .unwrap();
        c.add_device(Resistor::new("RL", nodes[4], NodeId::GROUND, 1e3).unwrap())
            .unwrap();
        vec![4, 5]
    }
}

/// GPIO4's toggle by the button's handler: its tick.
fn toggle(changes: &[Change]) -> Ticks {
    let gpio4 = drives(changes, 4);
    let highs: Vec<Ticks> = gpio4
        .iter()
        .filter(|&&(_, d)| out(d) == Some(true))
        .map(|c| c.0)
        .collect();
    assert_eq!(highs.len(), 1, "one toggle high: {gpio4:?}");
    highs[0]
}

#[test]
fn the_buttons_interrupt_comes_at_the_rc_crossing_of_half_the_supply() {
    let Some(elf) = elf("button") else { return };
    // The handler's path: a fall given to the chip at a known tick, while it waits in
    // WFI after "Ready", toggles GPIO4 a fixed time later (the matrix's 4 cycles and
    // the handler's instructions up to its store).
    const PRESS_MS: u64 = 5;
    let at = PRESS_MS * TICK_HZ / 1000;
    let mut alone = chip(&elf, true);
    alone.set_initial_input(5, true);
    alone.set_input(5, false, at);
    let path = toggle(&chip_changes(&mut alone, 6e-3)) - at;
    assert!(path < 2_000, "{path} ticks");
    // In the circuit the node falls from 3.3 V toward the divider of RB and the 45 kΩ
    // pull-up, with τ = C (RB ∥ 45 kΩ); it crosses 1.65 V at
    // t = τ ln((3.3 − V∞) / (1.65 − V∞)).
    let (r, cap, pull): (f64, f64, f64) = (10e3, 100e-9, 45e3);
    let v_inf = 3.3 * r / (r + pull);
    let tau = cap * r * pull / (r + pull);
    let crossing = PRESS_MS as f64 * 1e-3 + tau * ((3.3 - v_inf) / (1.65 - v_inf)).ln();
    // Steps of at most 0.2 µs: with the default steps the solver's truncation error
    // (its relative tolerance 1e-3 of the voltage, about 1.7 mV, over the slope at
    // 1.65 V, (1.65 − V∞) / τ ≈ 1.3 V/ms) would move the crossing by up to 1.3 µs.
    let mut spec = Transient::new(0.0, 7e-3);
    spec.tmax = Some(0.2e-6);
    let run = bench_with(
        chip(&elf, true),
        Speculation::Off,
        &spec,
        button_circuit(PRESS_MS as f64 * 1e-3, r, cap),
    );
    let got = (toggle(&run.changes) - path) as f64 / TICK_HZ as f64;
    // The crossing is located to the solver's 1 ns and a quarter of the scheduler's
    // cycle (0.75 tick, 1.6 ns), and given from the next tick (2.1 ns); the core in WFI
    // wakes on a cycle of its 80 MHz clock, up to a cycle (6 ticks, 12.5 ns) after the
    // edge, where the fall given above was on one: from 2.6 ns early to 17.2 ns late.
    assert_eq!(alone.cpu_hz(), 80_000_000);
    let cycle = 1.0 / 80e6;
    assert!(
        got - crossing > -3e-9 && got - crossing < cycle + 5e-9,
        "crossing at {crossing:e} s, interrupt at {got:e} s"
    );
    assert!(
        printed(&run.events).ends_with("Ready\nbutton 1\n"),
        "{:?}",
        run.events
    );
}

#[test]
fn the_pins_drive_their_strengths_open_drain_and_pull_down_into_the_circuit() {
    let Some(elf) = elf("pins") else { return };
    // Output resistances by strength: the datasheet's at 40 mA, the others scaled.
    let electrical = pads(3.3);
    let run = bench(
        chip(&elf, true),
        Speculation::Off,
        12e-3,
        |c, nodes, vdd| {
            let mut r = |name: &str, a, b, ohms| {
                c.add_device(Resistor::new(name, a, b, ohms).unwrap())
                    .unwrap();
            };
            r("R6", nodes[6], NodeId::GROUND, 1e3);
            r("R7", nodes[7], vdd, 10e3);
            r("R10", nodes[10], vdd, 1e6);
            // GPIO2 and GPIO8 pulled up, as on a board: GPIO_STRAPPING reads 0xd.
            r("R2", nodes[2], vdd, 10e3);
            r("R8", nodes[8], vdd, 10e3);
            vec![2, 6, 7, 8, 10]
        },
    );
    assert!(
        printed(&run.events).starts_with("strap=0xd\nstrength 5mA\n"),
        "{}",
        printed(&run.events)
    );
    let seconds = |t: Ticks| t as f64 / TICK_HZ as f64;
    // GPIO6: high at strengths 0, 1, 2 and 3 in turn, each across 1 kΩ.
    let gpio6: Vec<(Ticks, Drive)> = drives(&run.changes, 6)
        .into_iter()
        .filter(|&(_, d)| out(d) == Some(true))
        .collect();
    let strengths: Vec<u8> = gpio6
        .iter()
        .map(|&(_, d)| match d {
            Drive::Pad { strength, .. } => strength,
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(strengths, [0, 1, 2, 3], "{gpio6:?}");
    for (k, &(t, _)) in gpio6.iter().enumerate() {
        let r_out = electrical.strengths[k].0;
        let want = 3.3 * 1e3 / (1e3 + r_out);
        let v = volts(&run.data, "gpio6", seconds(t) + 0.5e-3);
        assert!(
            (v - want).abs() < 1e-6,
            "strength {k}: {v} V, want {want} V"
        );
    }
    // GPIO7 open drain: low through 10 kΩ from the supply, then released.
    let gpio7 = drives(&run.changes, 7);
    let low = gpio7
        .iter()
        .find(|&&(_, d)| out(d) == Some(false))
        .expect("driven low")
        .0;
    let released = gpio7
        .iter()
        .find(|&&(t, d)| t > low && out(d).is_none())
        .expect("released")
        .0;
    let r_low = electrical.strengths[2].1;
    let v = volts(&run.data, "gpio7", seconds(low) + 0.5e-3);
    assert!((v - 3.3 * r_low / (r_low + 10e3)).abs() < 1e-6, "{v} V");
    let v = volts(&run.data, "gpio7", seconds(released) + 0.5e-3);
    assert!((v - 3.3).abs() < 1e-6, "{v} V");
    // GPIO10: the 45 kΩ pull-down against 1 MΩ from the supply.
    let pulled = drives(&run.changes, 10)
        .into_iter()
        .find(|&(_, d)| {
            matches!(
                d,
                Drive::Pad {
                    pull_down: true,
                    ..
                }
            )
        })
        .expect("the pull-down")
        .0;
    let v = volts(&run.data, "gpio10", seconds(pulled) + 0.5e-3);
    assert!((v - 3.3 * 45e3 / 1.045e6).abs() < 1e-6, "{v} V");
}

#[test]
fn a_board_with_gpio9_held_low_waits_in_download_mode_in_a_circuit() {
    let Some(elf) = elf("hello") else { return };
    let run = bench(
        chip(&elf, true),
        Speculation::Off,
        50e-3,
        |c, nodes, vdd| {
            c.add_device(Resistor::new("R9", nodes[9], NodeId::GROUND, 10e3).unwrap())
                .unwrap();
            c.add_device(Resistor::new("R8", nodes[8], vdd, 10e3).unwrap())
                .unwrap();
            vec![8, 9]
        },
    );
    assert_eq!(
        run.events,
        [(
            0.0,
            "U1 (esp32c3) boot: joint download mode, GPIO9 low at reset".to_string()
        )]
    );
    assert!(run.changes.is_empty(), "{:?}", run.changes);
}

#[test]
fn the_pin_programs_running_ahead_give_what_running_in_step_gives() {
    let cycle = TICK_HZ / 80_000_000;
    let speculations = [
        Speculation::default_for(cycle),
        Speculation::Ahead {
            snapshot: 1000 * cycle,
            horizon: 4000 * cycle,
        },
    ];
    let (Some(blinky), Some(button), Some(pins)) = (elf("blinky"), elf("button"), elf("pins"))
    else {
        return;
    };
    // blinky to its first toggle, 500 ms after it drives high. In step, the solver
    // puts a time point at each instruction of a program that never waits (its next
    // step is always now), about 1300 times slower than real time: 0.6 s of blinky
    // would take 13 minutes. Its changes running ahead are compared with the chip run
    // alone, with no scheduler: blinky reads no input, so the circuit gives it nothing
    // to read.
    let mut alone = chip(&blinky, true);
    let want = chip_changes(&mut alone, 0.6);
    let levels: Vec<Option<bool>> = drives(&want, 4).iter().map(|&(_, d)| out(d)).collect();
    assert_eq!(levels, [Some(true), Some(false)], "{want:?}");
    for s in speculations {
        let b = bench(chip(&blinky, true), s, 0.6, |_, _, _| Vec::new());
        assert_eq!(b.changes, want, "blinky: {s:?}");
        assert!(b.events.is_empty(), "{:?}", b.events);
    }
    let run_button = |s| {
        let b = bench(
            chip(&button, true),
            s,
            7e-3,
            button_circuit(5e-3, 10e3, 100e-9),
        );
        (b.events, b.changes)
    };
    let off = run_button(Speculation::Off);
    for s in speculations {
        assert_eq!(run_button(s), off, "button: {s:?}");
    }
    let run_pins = |s| {
        let b = bench(chip(&pins, true), s, 12e-3, |_, _, _| Vec::new());
        (b.events, b.changes)
    };
    let off = run_pins(Speculation::Off);
    for s in speculations {
        assert_eq!(run_pins(s), off, "pins: {s:?}");
    }
}

#[test]
fn running_ahead_gives_what_running_in_step_gives() {
    let Some(elf) = elf("hello") else { return };
    let off = in_a_circuit(&elf, Speculation::Off, 35e-3);
    let printed: String = off
        .iter()
        .filter_map(|(_, e)| e.split_once('\'').map(|(_, c)| c.trim_end_matches('\'')))
        .map(|c| if c == "\\n" { "\n" } else { c })
        .collect();
    assert_eq!(printed.replace("\\r", ""), HELLO, "{off:?}");
    let cycle = TICK_HZ / 80_000_000;
    for speculation in [
        Speculation::default_for(cycle),
        Speculation::Ahead {
            snapshot: 1000 * cycle,
            horizon: 4000 * cycle,
        },
    ] {
        assert_eq!(
            in_a_circuit(&elf, speculation, 35e-3),
            off,
            "{speculation:?}"
        );
    }
}

/// The numbers after `word` on each line that starts with it.
fn numbers(text: &str, word: &str) -> Vec<Vec<u64>> {
    text.lines()
        .filter_map(|l| l.strip_prefix(word))
        .map(|rest| {
            rest.split_whitespace()
                .map(|n| n.parse().unwrap())
                .collect()
        })
        .collect()
}

#[test]
fn interrupts_run_by_priority_then_by_source() {
    let Some(elf) = elf("interrupts") else { return };
    let simf = run_on_simf(&elf, 100, false).unwrap();
    // The alarm's two run after it returns, the higher priority first; the run level
    // holds one back until it is lowered; two at one priority in their sources' order.
    assert_eq!(
        simf,
        "Init!\nalarm: raising 2 and 1\nsoftware 2 (priority 3)\nsoftware 1 (priority 2)\n\
         alarm: returns\nmain: after the alarm\nmain: raised 1 at run level 2\n\
         software 1 (priority 2)\nmain: run level lowered\nsoftware 1 (priority 2)\n\
         software 3 (priority 2)\nDone\n"
    );
}

#[test]
fn delay_waits_1000_us_of_systimer_counts() {
    // esp-hal's Delay polls `elapsed()` in whole µs (count / 16) until it reaches 1000:
    // the count read after it is 16 000 on, by less than a µs's 16 counts and the read.
    let Some(elf) = elf("delay") else { return };
    let simf = run_on_simf(&elf, 10, false).unwrap();
    let delays = numbers(&simf, "delay ");
    assert_eq!(delays.len(), 3, "{simf}");
    for d in delays {
        let counts = d[1] - d[0];
        assert!((16_000..16_016).contains(&counts), "{counts} counts");
    }
}

#[test]
fn the_timers_alarms_come_their_periods_apart() {
    // TIMG0's timer 0 periodic every 200 µs and SYSTIMER's comparator 1 every 300 µs:
    // the alarms come exactly a period apart, so the counts their handlers read (along
    // the same path from WFI) are exactly 3200 and 4800 apart. The one-shot's 100 µs
    // come after esp-hal's own setup, which the count before it does not include.
    let Some(elf) = elf("timers") else { return };
    let simf = run_on_simf(&elf, 20, false).unwrap();
    assert!(simf.ends_with("Done\n"), "{simf}");
    let oneshot = &numbers(&simf, "oneshot ")[0];
    assert!((1600..1800).contains(&(oneshot[1] - oneshot[0])), "{simf}");
    for (word, period) in [("timg ", 3200), ("systimer ", 4800)] {
        let counts: Vec<u64> = numbers(&simf, word).into_iter().map(|n| n[0]).collect();
        assert_eq!(counts.len(), 3, "{simf}");
        for pair in counts.windows(2) {
            assert_eq!(pair[1] - pair[0], period, "{word}{counts:?}");
        }
    }
}

#[test]
fn embassy_wakes_every_ten_milliseconds_and_sleeps_twenty_seconds_unreset() {
    // Each `Timer::after(10 ms)` starts after the last wake-up printed: the wake-ups
    // are 10 ms apart plus the printing and the executor's path, under 50 µs. esp-hal's
    // init turned the watchdogs off, so 20 s asleep end in "slept", not in a reset.
    let Some(elf) = elf("embassy") else { return };
    let simf = run_on_simf(&elf, 20_100, false).unwrap();
    assert_eq!(simf.matches("Init!").count(), 1, "{simf}");
    assert!(simf.ends_with("Done\n"), "{simf}");
    let ticks: Vec<u64> = numbers(&simf, "tick ").into_iter().map(|n| n[0]).collect();
    assert_eq!(ticks.len(), 3, "{simf}");
    for pair in ticks.windows(2) {
        assert!((10_000..10_050).contains(&(pair[1] - pair[0])), "{ticks:?}");
    }
    let slept = numbers(&simf, "slept ")[0][0];
    assert!((20_000_000..20_000_050).contains(&slept), "{slept} µs");
}

#[test]
fn with_interrupts_running_ahead_gives_what_running_in_step_gives() {
    // `timers` waits in WFI and takes the timers' interrupts, `interrupts` nests
    // software interrupts in an alarm's handler, `embassy` (its three 10 ms timers)
    // sleeps between TIMG0's alarms: speculation may run ahead of the circuit and must
    // give the same events.
    let cycle = TICK_HZ / 80_000_000;
    for (name, seconds) in [("timers", 35e-3), ("interrupts", 10e-3), ("embassy", 40e-3)] {
        let Some(elf) = elf(name) else { return };
        let off = in_a_circuit(&elf, Speculation::Off, seconds);
        assert!(off.len() > 20, "{name}: {off:?}");
        for speculation in [
            Speculation::default_for(cycle),
            Speculation::Ahead {
                snapshot: 1000 * cycle,
                horizon: 4000 * cycle,
            },
        ] {
            assert_eq!(
                in_a_circuit(&elf, speculation, seconds),
                off,
                "{name}: {speculation:?}"
            );
        }
    }
}

#[test]
fn watchdog_resets_with_the_causes_of_the_manual() {
    let Some(elf) = elf("watchdog") else { return };
    // Over the USB-Serial-JTAG, whose host reads at once: on UART0 the core resets take
    // the bytes still waiting in its FIFO, as on a board.
    let simf = run_on_simf(&elf, 100, true).unwrap();
    assert_eq!(
        simf,
        "start 1: Some(ChipPowerOn) (0x01)\nfed 1\nfed 2\nfed 3\nnot fed\n\
         start 2: Some(CoreMwdt0) (0x07)\nsoftware_reset_cpu\n\
         start 3: Some(Cpu0Sw) (0x0c)\nsoftware_reset\n\
         start 4: Some(CoreSw) (0x03)\nDone\n"
    );
}

/// `elf` run as a board boots it for `ms`, with no USB host: the chip's events.
fn events(elf: &Path, ms: u64) -> Vec<(Ticks, String)> {
    let mut chip = chip(elf, false);
    run_to(&mut chip, ms * TICK_HZ / 1000);
    let mut events = Vec::new();
    chip.take_events(&mut events);
    events
}

#[test]
fn timg0s_watchdog_bites_10_ms_after_the_last_feed() {
    // "fed 3" is printed just after the feed, to an idle UART0: its 'f', the third, starts
    // at its write, a little after the feed.
    let Some(elf) = elf("watchdog") else { return };
    let events = events(&elf, 100);
    let fed = events
        .iter()
        .filter(|(_, e)| e.contains("'f'"))
        .nth(2)
        .expect("fed 3");
    let reset = events
        .iter()
        .find(|(_, e)| e.starts_with("reset: MWDT0 core reset (cause 0x07)"))
        .expect("the watchdog's reset");
    let after = (reset.0 - fed.0) * 1_000_000 / TICK_HZ;
    assert!((9_900..10_000).contains(&after), "{after} µs");
}

#[test]
fn rwdts_interrupt_stage_then_core_reset() {
    // esp-hal's 20 ms is 2720 RC_SLOW_CLK cycles, written >> 1 (EFUSE_WDT_DELAY_SEL 0):
    // within two cycles (14.7 µs) under 20 ms, plus the poll's few µs.
    let Some(elf) = elf("rwdt") else { return };
    // Over the USB-Serial-JTAG: a core reset takes the bytes waiting in UART0's FIFO.
    let simf = run_on_simf(&elf, 100, true).unwrap();
    let lines: Vec<&str> = simf.lines().collect();
    assert_eq!(lines.len(), 4, "{simf}");
    assert_eq!(lines[0], "start 1: Some(ChipPowerOn) (0x01)");
    assert_eq!(lines[2], "start 2: Some(CoreRtcWdt) (0x09)");
    assert_eq!(lines[3], "Done");
    let us: u64 = lines[1]
        .strip_prefix("interrupt at ")
        .and_then(|l| l.strip_suffix(" us"))
        .and_then(|n| n.parse().ok())
        .expect(lines[1]);
    assert!((19_980..=20_010).contains(&us), "{us} µs");
}

#[test]
fn the_bootloaders_rtc_watchdog_resets_at_9_000_s() {
    let Some(elf) = elf("rwdt_boot") else { return };
    let simf = run_on_simf(&elf, 9_500, false).unwrap();
    assert_eq!(
        simf,
        "start 1: Some(ChipPowerOn) (0x01)\nstart 2: Some(SysRtcWdt) (0x10)\nDone\n"
    );
    let resets: Vec<_> = events(&elf, 9_500)
        .into_iter()
        .filter(|(_, e)| e.starts_with("reset"))
        .collect();
    assert_eq!(
        resets,
        [(
            4_320_000_000,
            "reset: RTC watchdog system reset (cause 0x10)".to_string()
        )]
    );
}

#[test]
fn across_resets_running_ahead_gives_what_running_in_step_gives() {
    let Some(elf) = elf("watchdog") else { return };
    // The fourth start's "Done" comes at 35 ms.
    let off = in_a_circuit(&elf, Speculation::Off, 40e-3);
    assert_eq!(
        off.iter().filter(|(_, e)| e.contains(") reset: ")).count(),
        3,
        "{off:?}"
    );
    let cycle = TICK_HZ / 80_000_000;
    for speculation in [
        Speculation::default_for(cycle),
        Speculation::Ahead {
            snapshot: 1000 * cycle,
            horizon: 4000 * cycle,
        },
    ] {
        assert_eq!(
            in_a_circuit(&elf, speculation, 40e-3),
            off,
            "{speculation:?}"
        );
    }
}

/// 80 MHz, as the bootloader leaves the CPU: ticks a cycle.
const BOOTED: Ticks = TICK_HZ / 80_000_000;

fn seconds(t: Ticks) -> f64 {
    t as f64 / TICK_HZ as f64
}

/// A piecewise-linear source's value.
fn pwl(points: Vec<(f64, f64)>) -> SourceValue {
    SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear { points }))
}

/// blinky's first change (GPIO4 driven high) after a release at `release` seconds, input
/// `input` (EN, or VDD's level) rising there: the ticks from the release's (about
/// 2.44 ms: esp-hal's start). They depend on where in RC_SLOW_CLK's cycle the release
/// comes, as esp-hal's calibration waits for its edges.
fn blinky_start(blinky: &Path, input: usize, release: f64) -> Ticks {
    let at = (release * TICK_HZ as f64).ceil() as Ticks;
    let mut alone = chip(blinky, true);
    alone.set_initial_input(input, false);
    alone.set_input(input, true, at);
    let first = chip_changes(&mut alone, 50e-3)[0];
    assert_eq!(first.pin, 4);
    assert_eq!(out(first.drive), Some(true));
    first.ticks - at
}

/// The events whose words contain `what`: their times.
fn times_of(events: &[(f64, String)], what: &str) -> Vec<f64> {
    events
        .iter()
        .filter(|(_, e)| e.contains(what))
        .map(|(t, _)| *t)
        .collect()
}

#[test]
fn the_usb_pull_up_holds_d_plus_through_2_2_kilohms() {
    let Some(elf) = elf("hello") else { return };
    // GPIO19 (D+) at reset: USB_SERIAL_JTAG_CONF0's DP_PULLUP, PULLUP_VALUE 0 (TRM
    // Register 30.2), against 10 kΩ to ground.
    let run = bench(chip(&elf, true), Speculation::Off, 2e-3, |c, nodes, _| {
        c.add_device(Resistor::new("R19", nodes[19], NodeId::GROUND, 10e3).unwrap())
            .unwrap();
        vec![19]
    });
    let v = volts(&run.data, "gpio19", 1e-3);
    let want = 3.3 * 10e3 / (10e3 + 2.2e3);
    assert!((v - want).abs() < 1e-6, "{v} V, want {want} V");
}

#[test]
fn the_inputs_threshold_is_half_the_supply_at_3_0_3_3_and_3_6_v() {
    let Some(elf) = elf("button") else { return };
    // The handler's path from a fall given at a known tick, as the button test finds it.
    const PRESS_MS: u64 = 5;
    let at = PRESS_MS * TICK_HZ / 1000;
    let mut alone = chip(&elf, true);
    alone.set_initial_input(5, true);
    alone.set_input(5, false, at);
    let path = toggle(&chip_changes(&mut alone, 6e-3)) - at;
    // GPIO5 through 100 Ω from a source falling from 3.6 V to 0 in 1 ms, against the
    // 45 kΩ pull-up to VDD: the node is at half the supply when the source is at
    // vs = (VDD/2 (RB + RPU) − VDD RB) / RPU.
    let (rb, pull, fall, t_press) = (100.0, 45e3, 1e-3, PRESS_MS as f64 * 1e-3);
    for supply in [3.0, 3.3, 3.6] {
        let vs = (0.5 * supply * (rb + pull) - supply * rb) / pull;
        let crossing = t_press + (1.0 - vs / 3.6) * fall;
        let wire = move |c: &mut Circuit, nodes: &[NodeId], _| {
            let source = c.node("button");
            let ramp = pwl(vec![(0.0, 3.6), (t_press, 3.6), (t_press + fall, 0.0)]);
            c.add_device(VoltageSource::with_value("VB", source, NodeId::GROUND, ramp).unwrap())
                .unwrap();
            c.add_device(Resistor::new("RB", source, nodes[5], rb).unwrap())
                .unwrap();
            c.add_device(Resistor::new("RL", nodes[4], NodeId::GROUND, 1e3).unwrap())
                .unwrap();
            vec![4, 5]
        };
        let mut spec = Transient::new(0.0, 7e-3);
        spec.tmax = Some(0.2e-6);
        let run = bench_supplied(
            chip(&elf, true),
            Speculation::Off,
            &spec,
            SourceValue::dc(supply),
            wire,
        );
        let got = seconds(toggle(&run.changes) - path);
        // As the button test's bound: from 3 ns early to a cycle and 5 ns late.
        let cycle = seconds(BOOTED);
        assert!(
            got - crossing > -3e-9 && got - crossing < cycle + 5e-9,
            "{supply} V: crossing at {crossing:e} s, interrupt at {got:e} s"
        );
    }
}

#[test]
fn en_through_10k_and_1uf_releases_the_chip_at_three_quarters_of_the_supply() {
    let Some(blinky) = elf("blinky") else { return };
    // EN charges through 10 kΩ into 1 µF from a source stepping to 3.3 V at 1 µs: it
    // crosses VIH_nRST, 0.75 VDD, at t0 + RC ln 4 (EN has no pull of its own).
    let (r, cap, t0) = (10e3, 1e-6, 1e-6);
    let crossing = t0 + r * cap * 4f64.ln();
    let path = blinky_start(&blinky, EN, crossing);
    let mut spec = Transient::new(0.0, crossing + 2.6e-3);
    spec.tmax = Some(1e-6);
    let run = bench_with(
        chip(&blinky, true),
        Speculation::default_for(BOOTED),
        &spec,
        |c, _, _| {
            let source = c.node("en_source");
            let en = c.node("en");
            let step = pwl(vec![(0.0, 0.0), (t0, 0.0), (t0 + 1e-9, 3.3)]);
            c.add_device(VoltageSource::with_value("VEN", source, NodeId::GROUND, step).unwrap())
                .unwrap();
            c.add_device(Resistor::new("REN", source, en, r).unwrap())
                .unwrap();
            c.add_device(Capacitor::new("CEN", en, NodeId::GROUND, cap).unwrap())
                .unwrap();
            vec![EN]
        },
    );
    let first = run.changes.first().expect("blinky drove GPIO4");
    let got = seconds(first.ticks - path);
    // The solver's steps of 1 µs on τ = 10 ms leave a negligible error; the crossing
    // is located to 1 ns and given from the next tick; the release is that tick.
    assert!(
        (got - crossing).abs() < 10e-9,
        "crossing at {crossing:e} s, released at {got:e} s"
    );
}

/// EN driven low at `t1` for `low` seconds: the run.
fn en_pulse(blinky: &Path, t1: f64, low: f64) -> Bench {
    let mut spec = Transient::new(0.0, t1 + low + 2.6e-3);
    spec.tmax = Some(1e-6);
    bench_with(
        chip(blinky, true),
        Speculation::default_for(BOOTED),
        &spec,
        move |c, _, _| {
            let en = c.node("en");
            let pulse = pwl(vec![
                (0.0, 3.3),
                (t1, 3.3),
                (t1 + 1e-9, 0.0),
                (t1 + low, 0.0),
                (t1 + low + 1e-9, 3.3),
            ]);
            c.add_device(VoltageSource::with_value("VEN", en, NodeId::GROUND, pulse).unwrap())
                .unwrap();
            vec![EN]
        },
    )
}

#[test]
fn en_low_for_40_us_does_not_reset_the_chip_and_60_us_does() {
    let Some(blinky) = elf("blinky") else { return };
    // After GPIO4 is driven high, about 2.44 ms from the start.
    let t1 = 3e-3;
    let run = en_pulse(&blinky, t1, 40e-6);
    assert!(
        times_of(&run.events, "reset").is_empty(),
        "{:?}",
        run.events
    );
    assert_eq!(drives(&run.changes, 4).len(), 1, "driven high once");
    let low = 60e-6;
    let run = en_pulse(&blinky, t1, low);
    let resets = times_of(
        &run.events,
        "U1 (esp32c3) reset: chip reset, EN low (cause 0x01)",
    );
    assert_eq!(resets.len(), 1, "{:?}", run.events);
    // EN crosses 0.25 VDD 0.75 ns into its fall; tRST later, at the end of the
    // instruction it ends in (blinky never waits): up to 2 cycles.
    let due = t1 + 0.75e-9 + 50e-6;
    assert!(
        resets[0] - due > -3e-9 && resets[0] - due < 2.0 * seconds(BOOTED) + 5e-9,
        "due at {due:e} s, reset at {:e} s",
        resets[0]
    );
    // GPIO4 back to its reset drive at the reset, then high again from EN's rise
    // (crossing 0.75 VDD 0.75 ns into it).
    let gpio4 = drives(&run.changes, 4);
    assert_eq!(gpio4.len(), 3, "{gpio4:?}");
    assert_eq!(out(gpio4[1].1), None);
    assert!((seconds(gpio4[1].0) - resets[0]).abs() < 1e-12);
    let path = blinky_start(&blinky, EN, t1 + low + 0.75e-9);
    let release = seconds(gpio4[2].0 - path);
    assert!(
        (release - (t1 + low + 0.75e-9)).abs() < 5e-9,
        "released at {release:e} s"
    );
}

#[test]
fn vdd_rising_through_2_7_v_releases_the_chip_and_a_dip_below_resets_it() {
    let Some(blinky) = elf("blinky") else { return };
    // VDD ramps from 0 to 3.3 V in 1 ms, crossing 2.7 V at 0.818 ms; at 4 ms (after
    // GPIO4 is driven) it dips to 2.5 V in 1 µs (through 2.7 V 0.75 µs in) and rises
    // back at 4.1 ms (0.25 µs in).
    let supply = pwl(vec![
        (0.0, 0.0),
        (1e-3, 3.3),
        (4e-3, 3.3),
        (4e-3 + 1e-6, 2.5),
        (4.1e-3, 2.5),
        (4.1e-3 + 1e-6, 3.3),
    ]);
    let mut spec = Transient::new(0.0, 6.7e-3);
    spec.tmax = Some(1e-6);
    let run = bench_supplied(
        chip(&blinky, true),
        Speculation::default_for(BOOTED),
        &spec,
        supply,
        |_, _, _| Vec::new(),
    );
    let gpio4 = drives(&run.changes, 4);
    assert_eq!(gpio4.len(), 3, "{gpio4:?}");
    let path = blinky_start(&blinky, VDD_INPUT, 2.7 / 3.3 * 1e-3);
    let first = seconds(gpio4[0].0 - path);
    assert!(
        (first - 2.7 / 3.3 * 1e-3).abs() < 5e-9,
        "released at {first:e} s"
    );
    // After the bootloader BROWN_OUT has ANA_RST_EN: a chip reset at the dip.
    let resets = times_of(
        &run.events,
        "U1 (esp32c3) reset: brown-out chip reset (cause 0x01)",
    );
    assert_eq!(resets.len(), 1, "{:?}", run.events);
    let due = 4e-3 + 0.75e-6;
    assert!(
        resets[0] - due > -3e-9 && resets[0] - due < 2.0 * seconds(BOOTED) + 5e-9,
        "due at {due:e} s, reset at {:e} s",
        resets[0]
    );
    assert_eq!(out(gpio4[1].1), None);
    let path = blinky_start(&blinky, VDD_INPUT, 4.1e-3 + 0.25e-6);
    let again = seconds(gpio4[2].0 - path);
    assert!(
        (again - (4.1e-3 + 0.25e-6)).abs() < 5e-9,
        "released at {again:e} s"
    );
}
