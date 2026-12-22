//! Runs a firmware ELF on the ESP32-C3 for a time and prints what it sent (on UART0 and
//! the USB-Serial-JTAG), its warnings and why it stopped: `cargo run -p simf-esp32c3
//! --release --example run -- <elf> [milliseconds] [bare] [nousb]`.

use std::path::PathBuf;

use simf_esp32c3::{Boot, Esp32c3, Firmware, Options, Serial, TICK_HZ};
use simf_mcu::Mcu;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next().map(PathBuf::from) else {
        eprintln!("usage: run <elf> [milliseconds] [bare] [nousb]");
        std::process::exit(2);
    };
    // The time and the flags, in any order: the time is the argument that is a number.
    let rest: Vec<String> = args.collect();
    let ms: u64 = rest.iter().find_map(|a| a.parse().ok()).unwrap_or(100);
    if let Some(bad) = rest
        .iter()
        .find(|a| a.parse::<u64>().is_err() && !["bare", "nousb"].contains(&a.as_str()))
    {
        eprintln!("unknown argument {bad:?}: usage: run <elf> [milliseconds] [bare] [nousb]");
        std::process::exit(2);
    }
    let boot = if rest.iter().any(|a| a == "bare") {
        Boot::Bare
    } else {
        Boot::Bootloader
    };
    let options = Options {
        usb: !rest.iter().any(|a| a == "nousb"),
        ..Options::default()
    };
    let firmware = Firmware::read(&path).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let mut chip = Esp32c3::with_options(&firmware, boot, options).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let start = std::time::Instant::now();
    // A run stops at each change of a pin.
    let until = ms * TICK_HZ / 1000;
    let mut result = Ok(());
    while result.is_ok() && chip.now() < until {
        result = chip.run(until);
    }
    let wall = start.elapsed();
    for (port, name) in [(Serial::Uart0, "UART0"), (Serial::UsbSerialJtag, "USB")] {
        let mut bytes = Vec::new();
        chip.take_serial(port, &mut bytes);
        if !bytes.is_empty() {
            println!("-- {name}:");
            print!("{}", String::from_utf8_lossy(&bytes));
        }
    }
    let mut warnings = Vec::new();
    chip.take_warnings(&mut warnings);
    for (at, w) in &warnings {
        eprintln!("warning at {:.6} s: {w}", *at as f64 / TICK_HZ as f64);
    }
    let simulated = chip.now() as f64 / TICK_HZ as f64;
    match result {
        Ok(()) => eprintln!(
            "ran {simulated:.6} s in {wall:.2?}, ending at pc 0x{:08x}",
            chip.hart().pc()
        ),
        Err(e) => eprintln!(
            "stopped at {simulated:.6} s (pc 0x{:08x}) after {wall:.2?}: {e}",
            chip.hart().pc()
        ),
    }
}
