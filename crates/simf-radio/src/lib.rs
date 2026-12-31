//! The radio of Espressif's chips, as their programs use it: the Wi-Fi driver, ESP-NOW and
//! the Bluetooth controller, answered at the functions a program calls. The chips' own
//! crates (`simf-esp32`, `simf-esp32c3`) bring the core to those functions and carry out
//! what [`Driver`] asks of the program.
//!
//! What is here is SimF's model of Espressif's closed libraries, not the libraries: a
//! program may work here and fail on a board. There is no range, noise or interference.

mod aes;
mod bluetooth;
mod driver;
mod os;
pub mod phone;
mod wifi;

pub use driver::{Driver, ESP32, ESP32C3, Fault, Functions, Next, Program, Site, Symbol};

/// Ticks a second: both chips count periods of a 480 MHz clock.
pub const TICK_HZ: u64 = 480_000_000;

/// The interrupt source of Bluetooth, on the ESP32 and on the ESP32-C3 (RWBLE, Tables 4.3-1
/// and 8.3-1 of their manuals). Wi-Fi's is 0 on both.
pub const RWBLE: [u32; 2] = [7, 8];
