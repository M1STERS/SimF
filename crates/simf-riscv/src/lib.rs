//! # simf-riscv
//!
//! SimF's RISC-V core, standalone: nothing of a particular chip is in it. A chip (the
//! ESP32-C3 in `simf-esp32c3`) gives it memory, its own CSRs and interrupts through the
//! [`Bus`] trait and chooses its variable parts with a [`Config`].
//!
//! - **The instructions**: RV32I, M, C, Zicsr and Zifencei (the RISC-V Unprivileged
//!   ISA), and `mret` and `wfi` (the Privileged Architecture). Compressed instructions
//!   expand to the same operations as their 32-bit forms ([`decode::expand`]); their
//!   HINTs run as the instruction they are encoded as. Anything else is an illegal
//!   instruction: the reserved encodings, and the F, D, A and RV64 ones.
//! - **Modes and traps**: machine mode, and user mode when configured; exceptions and
//!   interrupts enter machine mode through mtvec (direct or vectored, or vectored only
//!   as the ESP32-C3's), with mepc, mcause, mtval and mstatus's MIE, MPIE and MPP; `mret`,
//!   `ecall`, `ebreak`, `wfi` and mstatus.TW. The interrupt controller is the chip's: the
//!   bus presents one interrupt and its cause number, the core applies mstatus.MIE
//!   (under [`MachineCsrs::Standard`] it takes none).
//! - **CSRs**: the set the ESP32-C3 has (its TRM v1.4 §1.4): the machine information
//!   registers, mstatus, misa, mtvec, mscratch, mepc, mcause, mtval and the PMP's, with
//!   their writable bits ([`csr`]). There are no mie, mip or counters; the chip adds
//!   its own CSRs. [`MachineCsrs::Standard`] adds the standard machine-mode state the
//!   C3 lacks (mie, mip, the counters, mcountinhibit, mcounteren, mstatus.MPRV).
//! - **PMP**: up to 16 entries of 4-byte granularity, TOR, NA4 and NAPOT, locking.
//! - **Misaligned loads and stores** trap, or are split into bytes ([`Misaligned`]).
//! - **Cycles**: each [`Step`] reports its cycles from a [`Timing`] table (one per
//!   instruction by default: the ESP32-C3's TRM gives no instruction timing) and the
//!   instruction's [`Class`], for a chip's performance counters.
//! - **Programs**: an ELF32 reader ([`Elf`]) for segments, the entry point and symbols.
//!
//! A copy of a [`Hart`] is a snapshot of it.

#[cfg(feature = "asm")]
pub mod asm;
mod bus;
mod cache;
pub mod csr;
pub mod decode;
mod elf;
mod hart;
mod memory;
mod pmp;
mod trigger;

pub use bus::{Bus, Fault, Width};
pub use cache::DecodeCache;
pub use elf::{Elf, ElfError, Segment, Symbol, SymbolKind};
pub use hart::{
    Class, Config, Exception, Hart, Ids, MachineCsrs, Misaligned, Mode, Plain, Step, StepKind,
    Timing, TrapVector,
};
pub use memory::Ram;
