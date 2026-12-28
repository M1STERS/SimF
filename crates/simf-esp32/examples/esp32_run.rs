//! Runs a program on the ESP32 alone for a time and prints its events, its warnings, how long
//! it took and how much each core did: `cargo run -p simf-esp32 --release --example esp32_run --
//! <merged.bin> [milliseconds] [quiet]`.

use std::path::PathBuf;

use simf_esp32::{Esp32, Firmware, TICK_HZ};
use simf_mcu::Mcu;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first().map(PathBuf::from) else {
        eprintln!("usage: run <merged.bin> [milliseconds] [quiet]");
        std::process::exit(2);
    };
    let ms: u64 = args.iter().find_map(|a| a.parse().ok()).unwrap_or(100);
    let quiet = args.iter().any(|a| a == "quiet");
    let stop = |e: &dyn std::fmt::Display| -> ! {
        eprintln!("{e}");
        std::process::exit(1)
    };
    let firmware = Firmware::read(&path, None).unwrap_or_else(|e| stop(&e));
    let mut chip = Esp32::new(&firmware).unwrap_or_else(|e| stop(&e));
    // The ADCs read the ground.
    chip.set_analog_source(|_| [0.0; 18]);
    let start = std::time::Instant::now();
    let until = ms * TICK_HZ / 1000;
    let mut result = Ok(());
    // (A run stops at each change of a pin.)
    let mut changes = Vec::new();
    while result.is_ok() && chip.now() < until {
        result = chip.run(until);
        chip.take_changes(&mut changes);
    }
    let wall = start.elapsed();
    let (mut warnings, mut events) = (Vec::new(), Vec::new());
    chip.take_warnings(&mut warnings);
    chip.take_events(&mut events);
    if !quiet {
        for (at, what) in warnings.iter().chain(&events) {
            println!("{:.6} s: {what}", *at as f64 / TICK_HZ as f64);
        }
    }
    if let Err(e) = result {
        println!("{e}");
    }
    let simulated = chip.now() as f64 / TICK_HZ as f64;
    println!(
        "{simulated:.6} s in {wall:.2?}: {:.2} times real time; {} pin changes, the cores at \
         cycles {} and {}",
        simulated / wall.as_secs_f64(),
        changes.len(),
        chip.cpu(0).cycle(),
        chip.cpu(1).cycle(),
    );
}
