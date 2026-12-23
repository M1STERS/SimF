//! Decoded instructions, kept for [`Hart::run_plain`](crate::Hart::run_plain).
//!
//! An entry is found by the instruction's address and holds the bits it was decoded
//! from, which are compared with the memory's at each use: a program that writes code
//! sees it at once, and one cache may serve any number of harts and memories.

use crate::decode::{Op, decode, expand};

/// How many instructions are kept, by address: 8 KB of code.
const ENTRIES: usize = 4096;

#[derive(Debug, Clone, Copy)]
struct Entry {
    bits: u32,
    op: Option<Op>,
}

/// A cache of decoded instructions. It only saves time: whatever it holds, the
/// instructions run are those of the memory.
#[derive(Debug, Clone)]
pub struct DecodeCache {
    entries: Box<[Entry; ENTRIES]>,
}

impl Default for DecodeCache {
    fn default() -> Self {
        // 0 is an illegal instruction: the empty entry is right for it.
        let empty = Entry { bits: 0, op: None };
        DecodeCache {
            entries: Box::new([empty; ENTRIES]),
        }
    }
}

impl DecodeCache {
    /// The plain instruction `bits` (16 of them if it is a compressed one) at `pc`; `None`
    /// if it is illegal or [not plain](plain).
    #[inline(always)]
    pub(crate) fn get(&mut self, pc: u32, bits: u32) -> Option<Op> {
        let entry = &mut self.entries[(pc >> 1) as usize % ENTRIES];
        if entry.bits != bits {
            *entry = Entry {
                bits,
                op: decode_plain(bits),
            };
        }
        entry.op
    }
}

#[cold]
fn decode_plain(bits: u32) -> Option<Op> {
    let op = if bits & 3 == 3 {
        decode(bits)
    } else {
        expand(bits as u16)
    };
    op.filter(plain)
}

/// Whether an instruction touches nothing but the registers and, by loads and stores,
/// the bus: no CSR, no mode, no wait, no code synchronization.
fn plain(op: &Op) -> bool {
    !matches!(
        op,
        Op::Csr { .. } | Op::Mret | Op::Wfi | Op::Ecall | Op::Ebreak | Op::FenceI
    )
}
