//! # simf-esp32
//!
//! SimF's ESP32, the classic one with two Xtensa LX6 cores: the simf-xtensa cores with the
//! chip around them, behind [`simf_mcu::Mcu`].
//!
//! It runs an Arduino sketch's flash image from where ESP-IDF's second-stage bootloader leaves
//! the chip. Registers and chapters are those of the *ESP32 Technical Reference Manual* v5.9;
//! what a real chip showed where the manual says nothing is told where it is used.
//!
//! **Modeled**: both cores ([`simf_xtensa`]) and their interrupt matrix; the memory map, with
//! the flash through the caches (whose misses take no time); the ROM's functions, in Rust;
//! GPIO, the IO MUX, the GPIO matrix and the RTC pads' pulls; UART0 to UART2; the timer
//! groups' timers; the LED PWM; both ADCs; I2C0, I2C1, SPI2 and SPI3 as masters; the RMT;
//! writes to the flash; EN, the brown-out detector, the restart and the boot mode. Wi-Fi,
//! ESP-NOW and Bluetooth are answered at the functions of Espressif's drivers
//! ([`simf_radio`]).
//!
//! **Not modeled**: the radio's registers, I2S, the pulse counter, MCPWM, TWAI, the DACs, touch, the SD
//! and Ethernet controllers, DMA and sleep: the program's use of one is a warning, once, and its
//! registers keep what is written. Nor the watchdogs, PSRAM and the ULP, without a warning.

mod chip;
pub mod electrical;
mod error;
mod firmware;
pub mod map;
mod memory;
mod peripherals;
mod radio;
mod rom;
mod soc;

pub use chip::{ANALOG_PADS, EN, Esp32, MAC, PADS, SERIAL_LINES, TICK_HZ, VDD_INPUT, serial_event};
pub use error::Esp32Error;
pub use firmware::{FLASH_BYTES, Firmware, LoadError};
