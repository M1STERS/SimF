//! How fast the emulated chips run, with nothing around them but a pulled-up two-wire bus:
//! `cargo run --release -p simf-avr --example chip_bench -- uno|mega SECONDS program.hex ...`.
//!
//! For each program: how long a copy of the chip takes, how many times faster than real time
//! it ran (the best of five), how many of its cycles ran back to back, and a digest of every
//! change of a pin and every event with its tick, to compare two builds by.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

use simf_avr::model::Model;
use simf_avr::{Atmega328p, Atmega2560, AvrChip, Config, FLASH_BYTES_2560, Pin, PortId, Program};
use simf_mcu::{Change, Drive, Mcu, Ticks};

/// Runs `chip` for `seconds` in slices of 1000 cycles, as a scheduler that has to stop at each
/// change; SDA and SCL (`bus`) read what the chip drives, two ticks later.
fn run<M: Model>(chip: &mut AvrChip<M>, seconds: f64, bus: [Pin; 2]) -> (u64, u64) {
    let end = (seconds / chip.tick()) as Ticks;
    let bus = bus.map(|pin| chip.package().index(pin).expect("a pin of the chip"));
    let analog = vec![2.5; 18];
    let mut digest = DefaultHasher::new();
    let mut changes: Vec<Change> = Vec::new();
    let mut events = Vec::new();
    let mut count = 0;
    let mut slice = 2000;
    while chip.now() < end {
        chip.run(slice.min(end)).expect("the program runs");
        chip.take_changes(&mut changes);
        chip.take_events(&mut events);
        count += changes.len() as u64;
        for c in changes.drain(..) {
            let drive = match c.drive {
                Drive::Input { pull_up } => u8::from(pull_up),
                Drive::Low => 2,
                Drive::High => 3,
                _ => 4,
            };
            (c.ticks, c.pin, drive).hash(&mut digest);
            if bus.contains(&c.pin) {
                let high = !matches!(c.drive, Drive::Low);
                let at = (c.ticks + 2).max(chip.earliest_input());
                chip.set_input(c.pin, high, at);
            }
        }
        for e in events.drain(..) {
            e.hash(&mut digest);
        }
        if let Some(at) = chip.sample_needed()
            && at <= chip.now()
        {
            chip.set_sample(at, &analog);
        }
        while slice <= chip.now() {
            slice += 2000;
        }
    }
    (chip.now(), chip.core().cycle()).hash(&mut digest);
    for a in 0..0x900 {
        chip.core().data(a).hash(&mut digest);
    }
    (digest.finish(), count)
}

fn bench<M: Model>(name: &str, chip: &AvrChip<M>, seconds: f64, bus: [Pin; 2]) {
    let mut best = f64::MAX;
    let mut found = (0, 0);
    let mut fast = 0.0;
    for _ in 0..5 {
        let mut chip = chip.clone();
        for input in 0..chip.package().mcu_pins() + 2 {
            chip.set_initial_input(input, true);
        }
        let start = Instant::now();
        found = run(&mut chip, seconds, bus);
        best = best.min(start.elapsed().as_secs_f64());
        fast = 100.0 * chip.fast_cycles() as f64 / chip.core().cycle() as f64;
    }
    let (digest, changes) = found;
    let copies: Vec<_> = (0..1000).map(|_| chip.clone()).collect();
    drop(copies);
    let start = Instant::now();
    for _ in 0..10_000 {
        std::hint::black_box(chip.clone());
    }
    let copy = start.elapsed().as_secs_f64() / 1e4 * 1e9;
    println!("copy {copy:.0} ns, {} B", size_of::<AvrChip<M>>());
    println!(
        "{:6.1} x real time, {fast:5.1} % fast, {changes:8} changes, {digest:016x}  {name}",
        seconds / best
    );
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(kind), Some(seconds)) = (args.next(), args.next()) else {
        eprintln!("chip_bench uno|mega SECONDS program.hex ...");
        std::process::exit(2);
    };
    let seconds: f64 = seconds.parse().expect("a number of seconds");
    for path in args {
        let text = std::fs::read_to_string(&path).expect("a readable file");
        if kind == "mega" {
            let program = Program::from_hex_in(&text, FLASH_BYTES_2560).expect("an Intel HEX file");
            let chip = Atmega2560::new(&program, Config::mega()).unwrap();
            let bus = [Pin::new(PortId::D, 1), Pin::new(PortId::D, 0)];
            bench(&path, &chip, seconds, bus);
        } else {
            let program = Program::from_hex(&text).expect("an Intel HEX file");
            let chip = Atmega328p::new(&program, Config::uno()).unwrap();
            bench(&path, &chip, seconds, [Pin::c(4), Pin::c(5)]);
        }
    }
}
