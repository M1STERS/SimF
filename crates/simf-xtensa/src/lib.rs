//! # simf-xtensa
//!
//! The Xtensa LX6 core of the ESP32, with no chip around it: what is outside it, memory and
//! peripherals, is a [`Bus`].
//!
//! It has the options the ESP32's cores have: windowed registers, zero-overhead loops, the
//! multipliers and MAC16, booleans, the single-precision floating-point unit, interrupts of
//! seven levels and three timers. Every instruction takes one cycle. The instructions that help
//! double-precision software (the F64 ones) are not there: no compiler for the chip makes them.
//!
//! The results of its instructions are those a real ESP32 gave for the same inputs
//! (`tests/chip.rs`).
#![deny(unsafe_code)]
mod bus;
mod cache;
mod cpu;
mod decode;
mod float;
mod spin;
mod text;

pub use bus::{Bus, Fault, Width};
pub use cache::DecodeCache;
pub use cpu::{Config, Cpu, Exit, FETCH_PROHIBITED, sr};
pub use decode::{Insn, Op, decode, length};
pub use spin::{Look, WaitingLoop};
