//! A counted loop timed by SYSTIMER: 400 000 passes of two instructions (`addi`, a taken
//! `bnez`), 800 000 cycles, which at one cycle an instruction and esp-hal's default 80
//! MHz CPU clock is 10 000 µs. Prints the microseconds SYSTIMER measured.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{main, time::Instant};

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let _peripherals = esp_hal::init(esp_hal::Config::default());
    let start = Instant::now();
    let mut n: u32 = 400_000;
    // SAFETY: a register-only loop: it reads and writes `n` and touches no memory.
    unsafe {
        core::arch::asm!(
            ".option push",
            ".option norvc",
            "1: addi {n}, {n}, -1",
            "bnez {n}, 1b",
            ".option pop",
            n = inout(reg) n,
            options(nomem, nostack),
        );
    }
    let us = start.elapsed().as_micros();
    esp_println::println!("busy: n={} us={}", n, us);
    loop {
        core::hint::spin_loop();
    }
}
