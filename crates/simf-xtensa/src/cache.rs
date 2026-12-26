//! Decoded instructions, kept for [`Cpu::run`](crate::Cpu::run).
//!
//! An entry is found by the instruction's address and holds the bits it was decoded from,
//! which are compared with the memory's at each use: a program that writes code sees it at
//! once, and one cache may serve any number of cores and memories.

use std::sync::Arc;

use crate::decode::{Insn, Op, decode};

/// How many instructions are kept, by the low bits of their address.
const ENTRIES: usize = 1 << 14;

/// What an illegal encoding decodes to.
const ILLEGAL: Insn = Insn {
    op: Op::Ill,
    r: 0,
    s: 0,
    t: 0,
    len: 3,
    window: 0,
    imm: 0,
};

#[derive(Debug, Clone, Copy)]
struct Entry {
    bits: u32,
    insn: Insn,
}

/// A cache of decoded instructions. It only saves time: whatever it holds, the
/// instructions run are those of the memory. A copy shares what it holds until one of
/// them decodes something new.
#[derive(Debug, Clone)]
pub struct DecodeCache {
    entries: Arc<[Entry]>,
}

impl Default for DecodeCache {
    fn default() -> Self {
        // 0 is ILL: the empty entry is right for it.
        let empty = Entry {
            bits: 0,
            insn: ILLEGAL,
        };
        DecodeCache {
            entries: vec![empty; ENTRIES].into(),
        }
    }
}

impl DecodeCache {
    /// The instruction of the low 24 bits of `word`, at `pc`.
    #[inline(always)]
    pub(crate) fn get(&mut self, pc: u32, word: u32) -> Insn {
        // (What follows a narrow instruction is compared too: code seldom changes.)
        let bits = word & 0xff_ffff;
        let entry = &self.entries[pc as usize & (ENTRIES - 1)];
        if entry.bits == bits {
            return entry.insn;
        }
        self.fill(pc, bits)
    }

    #[cold]
    fn fill(&mut self, pc: u32, bits: u32) -> Insn {
        let insn = decode(bits).unwrap_or(ILLEGAL);
        Arc::make_mut(&mut self.entries)[pc as usize & (ENTRIES - 1)] = Entry { bits, insn };
        insn
    }
}
