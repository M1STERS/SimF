//! # simf-esp32c3
//!
//! SimF's ESP32-C3: the simf-riscv core with the chip around it, behind
//! [`simf_mcu::Mcu`]. Sources: the ESP32-C3 Technical Reference Manual v1.4 (TRM), and
//! ESP-IDF's code read for what the second-stage bootloader leaves (verification only:
//! none of Espressif's code or ROM is in SimF).
//!
//! - **The core** ([`core_config`]): RV32IMC, Zicsr, Zifencei, machine and user modes,
//!   16 PMP entries, 8 triggers, mtvec vectored only, misaligned accesses in hardware.
//! - **The memory map** ([`map`]): SRAM1 seen on both buses, SRAM0 as the cache, RTC FAST
//!   memory, the flash windows IROM and DROM holding the program's image, the ROM, the
//!   peripherals, and the reserved rest (an access fault). The instruction bus takes
//!   stores, and loads from the flash image, only as aligned words (TRM §3.3.1); anything
//!   narrower stops the run. Narrower loads from SRAM1 are read: esp-hal reads its interrupt
//!   tables in `.rwtext` that way, on the chip.
//! - **Programs** ([`Firmware`]): an ELF's segments where the bootloader puts them, its
//!   app descriptor, and the names of the ROM's functions from its symbols.
//! - **The start** ([`Boot`]): as the bootloader leaves the chip (the PMP's 16 locked
//!   regions, 80 MHz and the ROM's print flags; the RTC watchdog armed to reset the chip after 9 s, as ESP-IDF's bootloader
//!   code does), or bare, from reset.
//! - **Resets**: a watchdog's or the program's reset restarts the chip at its level
//!   (CPU, core or system), with RAM kept, the program's segments loaded again and the
//!   start applied again; each is an event, and the cause is what the ROM's
//!   `rtc_get_reset_reason` gives.
//! - **Power** ([`EN`], [`VDD_INPUT`]): the chip is held in reset while EN or VDD (against
//!   2.7 V) is low and runs its first instruction when both are up; EN low for 50 µs is
//!   a chip reset, which loses the RAM and latches the strapping pins again; a drop of
//!   VDD resets the chip as RTC_CNTL_BROWN_OUT_REG says (after the bootloader, a chip
//!   reset). The pads drive their reset state while held.
//! - **In a circuit** ([`electrical`]): the pins' values from the datasheet, and the
//!   chip's [`Wiring`](simf_mcu::Wiring).
//! - **The ROM**: SimF's own versions of the functions programs call; a call to one SimF
//!   lacks stops the run, naming it.
//! - **Wi-Fi and Bluetooth LE**: Espressif's drivers, libraries in the program, are answered
//!   at their functions, which SimF finds by name: its own model of what they do
//!   ([`simf_radio`]), not the radio's hardware. What they send and hear passes through
//!   [`Mcu::send_network`](simf_mcu::Mcu::send_network); a function it does not answer
//!   stops the run, naming it.
//! - **Peripherals** ([`Options`]): the CPU's clock registers, SYSTIMER's counters and
//!   alarms, USB-Serial-JTAG output ([`Serial`]), UART0 and UART1 both ways, the LED
//!   PWM, the RMT, the ADCs' one-shot conversions, I2C as master and slave, SPI2, the
//!   GDMA, the RTC timer, its alarm and light sleep, the timer groups' T0 and RTC clock calibration, the three watchdogs (two MWDTs and the RWDT counting; the
//!   super watchdog not run), RTC_CNTL's reset cause, resets, interrupt and stores,
//!   eFuse, the RNG, the interrupt matrix and the CPU's interrupt controller,
//!   ASSIST_DEBUG, and the pins: GPIO, the IO MUX and the GPIO matrix, pin interrupts,
//!   and the strapping pins latched at the chip's reset (download mode stops the
//!   program). Every other register keeps what was written and is warned of once.
//! - **Time** counts ticks of 480 MHz ([`TICK_HZ`]), one cycle an instruction.
//!
//! A copy of an [`Esp32c3`] is a snapshot: its memory is shared, page by page, until
//! either copy writes.

mod chip;
mod csrs;
mod driver;
pub mod electrical;
mod error;
mod fast;
mod firmware;
pub mod map;
mod memory;
mod peripherals;
mod rom;
mod rom_idf;
mod soc;

pub use chip::{Boot, EN, Esp32c3, GPIOS, INPUTS, PINS, TICK_HZ, VDD_INPUT, core_config};
pub use error::Esp32c3Error;
pub use firmware::{APP_DESC_MAGIC, Firmware, LoadError};
pub use peripherals::{Options, SERIAL_LINES, Serial, serial_event, uart1_receives};
pub use rom::rom_functions;
pub use simf_mcu::SerialEvent;
