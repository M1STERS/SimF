//! Programs made by hand for the chip's tests: their code at the start of IRAM, in a flash
//! with a partition table, as the tools lay it out.

#![allow(dead_code)]

use simf_esp32::{Esp32, Firmware, PADS};
use simf_mcu::{Change, Mcu, Ticks};

/// Where the code is: SRAM 0 past the caches (TRM Table 3.3-1).
pub const CODE: u32 = 0x4008_0000;
/// Ticks a microsecond (one is a 480 MHz cycle).
pub const US: Ticks = 480;
/// Ticks of a CPU cycle at 80 MHz, the clock the bootloader leaves with CPUPERIOD_SEL 0.
pub const CYCLE: Ticks = 6;

/// A flash with `code` (in hexadecimal) as its program, for the chip `chip` (0: the ESP32).
pub fn flash(code: &str, chip: u8) -> Vec<u8> {
    let mut code: Vec<u8> = code
        .as_bytes()
        .chunks(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect();
    code.resize(code.len().next_multiple_of(4), 0);
    let mut flash = vec![0xff; 0x1_0000];
    // The partition table: an application of type 0 at 0x10000.
    flash[0x8000..0x8002].copy_from_slice(&[0xaa, 0x50]);
    flash[0x8002..0x8004].copy_from_slice(&[0, 0x10]);
    flash[0x8004..0x8008].copy_from_slice(&0x1_0000u32.to_le_bytes());
    flash[0x8008..0x800c].copy_from_slice(&0x10_0000u32.to_le_bytes());
    // Its image: the header, then one part.
    let mut header = [0; 24];
    header[0] = 0xe9;
    header[1] = 1;
    header[4..8].copy_from_slice(&CODE.to_le_bytes());
    header[12] = chip;
    flash.extend(header);
    flash.extend(CODE.to_le_bytes());
    flash.extend((code.len() as u32).to_le_bytes());
    flash.extend(code);
    flash
}

pub fn chip(code: &str) -> Esp32 {
    Esp32::new(&Firmware::new(flash(code, 0), None).unwrap()).unwrap()
}

/// The pin of GPIO `n`.
pub fn pin(n: usize) -> usize {
    PADS.iter().position(|&p| p == n).unwrap()
}

/// Runs to `until` and gives the pins' changes.
pub fn run(chip: &mut Esp32, until: Ticks) -> Vec<Change> {
    let mut changes = Vec::new();
    while chip.now() < until {
        chip.run(until).unwrap();
        chip.take_changes(&mut changes);
        assert_eq!(
            chip.sample_needed(),
            None,
            "a test with the ADC gives its source"
        );
    }
    changes
}

pub fn events(chip: &mut Esp32) -> Vec<String> {
    let mut events = Vec::new();
    chip.take_events(&mut events);
    events.into_iter().map(|(_, e)| e).collect()
}

pub fn warnings(chip: &mut Esp32) -> Vec<String> {
    let mut warnings = Vec::new();
    chip.take_warnings(&mut warnings);
    warnings.into_iter().map(|(_, w)| w).collect()
}

/// A word of memory.
pub fn word(chip: &Esp32, address: u32) -> u32 {
    u32::from_le_bytes([0, 1, 2, 3].map(|k| chip.peek(address + k).unwrap()))
}
