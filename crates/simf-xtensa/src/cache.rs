//! Decoded instructions, kept for [`Cpu::run`](crate::Cpu::run), one by one and in blocks.
//!
//! **One by one**: an entry is found by the instruction's address and holds the bits it was
//! decoded from, which are compared with the memory's at each use: a program that writes code
//! sees it at once, and one cache may serve any number of cores and memories.
//!
//! **Blocks**: the instructions from an address up to the first that may go elsewhere without
//! a condition, with what can be worked out of them before they run. A block is good while the
//! bus gives the number it was made at ([`Bus::code_version`]), which names what the memories
//! that hold code have in them: so it, too, may serve any number of cores and copies of a chip.

use crate::bus::Bus;
use crate::decode::{Insn, Op, decode};

/// How many instructions are kept one by one, by the low bits of their address.
const ENTRIES: usize = 1 << 14;
/// How many blocks are kept, by their address.
const BLOCKS: usize = 1 << 14;
/// The most instructions of a block.
const LONGEST: usize = 48;
/// The most instructions of all blocks: past it, they are made anew.
const STEPS: usize = 1 << 18;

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

/// An instruction ready to run: as [`Insn`] has it, but with the address it goes to or loads
/// from in `imm`, the ones that only have another name under that of the common one (RET is
/// JX a0), and an L32R whose word cannot change as the MOVI of that word.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Step {
    pub(crate) op: Op,
    pub(crate) r: u8,
    pub(crate) s: u8,
    pub(crate) t: u8,
    pub(crate) imm: u32,
}

/// Where a step's instruction is, and itself.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place {
    pub(crate) pc: u32,
    pub(crate) insn: Insn,
}

/// A block, by where its steps begin.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Block {
    pc: u32,
    version: u64,
    first: u32,
    pub(crate) len: u32,
    /// The address after its last instruction.
    pub(crate) end: u32,
    /// The most windows past the first that one of its instructions uses.
    pub(crate) window: u8,
    /// Whether its last instruction goes elsewhere without being a branch.
    pub(crate) leaves: bool,
}

/// A cache of decoded instructions. It only saves time: whatever it holds, the
/// instructions run are those of the memory.
#[derive(Debug, Clone)]
pub struct DecodeCache {
    entries: Box<[Entry]>,
    blocks: Box<[Block]>,
    steps: Vec<Step>,
    places: Vec<Place>,
}

impl Default for DecodeCache {
    fn default() -> Self {
        // 0 is ILL: the empty entry is right for it.
        let empty = Entry {
            bits: 0,
            insn: ILLEGAL,
        };
        let none = Block {
            pc: 0,
            version: 0,
            first: 0,
            len: 0,
            end: 0,
            window: 0,
            leaves: false,
        };
        DecodeCache {
            entries: vec![empty; ENTRIES].into(),
            blocks: vec![none; BLOCKS].into(),
            steps: Vec::new(),
            places: Vec::new(),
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
        self.entries[pc as usize & (ENTRIES - 1)] = Entry { bits, insn };
        insn
    }

    /// Makes sure the block at `pc` is there, its bus being at `version`, with no instruction in
    /// it but the last that ends at `loop_end`. False where none can be kept.
    #[inline(always)]
    pub(crate) fn prepare<B: Bus>(
        &mut self,
        bus: &mut B,
        version: u64,
        pc: u32,
        loop_end: u32,
    ) -> bool {
        let block = self.block(pc);
        // (The loop's end is past its start and before its own end.)
        let inside =
            loop_end.wrapping_sub(pc).wrapping_sub(1) < block.end.wrapping_sub(pc).wrapping_sub(1);
        block.pc == pc && block.version == version && !inside || self.make(bus, pc, loop_end)
    }

    /// The block at `pc`, once [prepared](Self::prepare).
    #[inline(always)]
    pub(crate) fn block(&self, pc: u32) -> &Block {
        &self.blocks[place_of(pc)]
    }

    /// A block's steps, the first `len` of them.
    #[inline(always)]
    pub(crate) fn steps(&self, block: &Block, len: usize) -> &[Step] {
        &self.steps[block.first as usize..][..len]
    }

    #[inline(always)]
    pub(crate) fn place(&self, block: &Block, k: usize) -> Place {
        self.places[block.first as usize + k]
    }

    /// How many of a block's instructions run with `free` windows past the first.
    #[cold]
    pub(crate) fn fits(&self, block: &Block, free: u8) -> usize {
        self.places[block.first as usize..][..block.len as usize]
            .iter()
            .take_while(|p| p.insn.window <= free)
            .count()
    }

    #[cold]
    fn make<B: Bus>(&mut self, bus: &mut B, pc: u32, loop_end: u32) -> bool {
        if self.steps.len() + LONGEST > STEPS {
            self.steps.clear();
            self.places.clear();
            for block in &mut self.blocks {
                // (No bus is ever at 0.)
                block.version = 0;
            }
        }
        let first = self.steps.len();
        let (mut at, mut window, mut leaves) = (pc, 0, false);
        while self.steps.len() - first < LONGEST {
            let Some(word) = bus.kept_code(at) else {
                break;
            };
            let insn = decode(word & 0xff_ffff).unwrap_or(ILLEGAL);
            let step = step(bus, insn, at);
            self.steps.push(step);
            self.places.push(Place { pc: at, insn });
            at = at.wrapping_add(insn.len.into());
            window = window.max(insn.window);
            if ends(insn.op) {
                leaves = insn.op != Op::J;
                break;
            }
            if at == loop_end {
                break;
            }
        }
        let len = self.steps.len() - first;
        // (Keeping its code may have changed the number.)
        let Some(version) = bus.code_version().filter(|_| len > 0) else {
            return false;
        };
        self.blocks[place_of(pc)] = Block {
            pc,
            version,
            first: first as u32,
            len: len as u32,
            end: at,
            window,
            leaves,
        };
        true
    }
}

/// Where the block at `pc` is kept.
#[inline(always)]
fn place_of(pc: u32) -> usize {
    (pc ^ pc >> 14) as usize & (BLOCKS - 1)
}

/// Whether a block ends with this instruction: it goes elsewhere, or changes what the core
/// looks at between two blocks (the window, the loop, the interrupts, the wait).
fn ends(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        J | Jx
            | Call0
            | Call4
            | Call8
            | Call12
            | Callx0
            | Callx4
            | Callx8
            | Callx12
            | Ret
            | Retw
            | Entry
            | Loop
            | Loopnez
            | Loopgtz
            | Wsr
            | Xsr
            | Rsil
            | Waiti
            | Rfe
            | Rfde
            | Rfi
            | Rfwo
            | Rfwu
            | Rotw
            | Syscall
            | Break
            | Ill
    )
}

/// `insn`, at `pc`, made ready.
fn step<B: Bus>(bus: &mut B, insn: Insn, pc: u32) -> Step {
    use Op::*;
    let Insn { op, r, s, t, .. } = insn;
    let imm = insn.imm as u32;
    let as_is = Step { op, r, s, t, imm };
    match op {
        L32ai | L32e => Step { op: L32i, ..as_is },
        S32ri | S32e | S32nb => Step { op: S32i, ..as_is },
        Addmi => Step { op: Addi, ..as_is },
        L32r => {
            let imm = insn.target(pc);
            match bus.constant(imm) {
                Some(imm) => Step {
                    op: Movi,
                    imm,
                    ..as_is
                },
                None => Step { imm, ..as_is },
            }
        }
        // (MOV writes `t`, OR writes `r`.)
        Or if s == t => Step {
            op: Mov,
            t: r,
            ..as_is
        },
        // (By 32: nothing is left.)
        Slli if imm > 31 => Step {
            op: Movi,
            t: r,
            imm: 0,
            ..as_is
        },
        Memw | Isync | Sync => Step { op: Nop, ..as_is },
        Ret => Step {
            op: Jx,
            s: 0,
            ..as_is
        },
        // The window a call goes to.
        Call4 | Call8 | Call12 => Step {
            op: Call4,
            t: insn.window,
            imm: insn.target(pc),
            ..as_is
        },
        Callx4 | Callx8 | Callx12 => Step {
            op: Callx4,
            t: 1 + (op as u8 - Callx4 as u8),
            ..as_is
        },
        _ if op.branches() || matches!(op, Call0 | Loop | Loopnez | Loopgtz) => Step {
            imm: insn.target(pc),
            ..as_is
        },
        _ => as_is,
    }
}
