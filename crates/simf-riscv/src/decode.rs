//! Decoding: 32-bit instructions (RV32I, M, Zicsr, Zifencei and the machine-mode
//! instructions) and 16-bit ones (RV32C), which expand to the same operations.
//!
//! Sources: the RISC-V Unprivileged ISA (RV32I's "Instruction Formats" and opcode map,
//! the M and C chapters, the C chapter's "RVC Instruction Set Listings"), and the
//! Privileged Architecture for MRET and WFI. An encoding neither lists, a reserved one,
//! or one of an extension the core does not have (F, D, A, RV64's) decodes to `None`:
//! an illegal instruction.

use crate::bus::Width;

/// A branch condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cond {
    /// `beq`
    Eq,
    /// `bne`
    Ne,
    /// `blt` (signed)
    Lt,
    /// `bge` (signed)
    Ge,
    /// `bltu`
    Ltu,
    /// `bgeu`
    Geu,
}

/// A load: its width and whether it sign-extends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    /// `lb`
    Byte,
    /// `lh`
    Half,
    /// `lw`
    Word,
    /// `lbu`
    ByteU,
    /// `lhu`
    HalfU,
}

impl Load {
    /// Its width.
    pub fn width(self) -> Width {
        match self {
            Load::Byte | Load::ByteU => Width::Byte,
            Load::Half | Load::HalfU => Width::Half,
            Load::Word => Width::Word,
        }
    }
}

/// An integer operation of OP or OP-IMM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alu {
    /// `add`, `addi`
    Add,
    /// `sub`
    Sub,
    /// `sll`, `slli`
    Sll,
    /// `slt`, `slti`
    Slt,
    /// `sltu`, `sltiu`
    Sltu,
    /// `xor`, `xori`
    Xor,
    /// `srl`, `srli`
    Srl,
    /// `sra`, `srai`
    Sra,
    /// `or`, `ori`
    Or,
    /// `and`, `andi`
    And,
}

/// A multiplication or division (M).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MulDiv {
    /// `mul`
    Mul,
    /// `mulh`
    Mulh,
    /// `mulhsu`
    Mulhsu,
    /// `mulhu`
    Mulhu,
    /// `div`
    Div,
    /// `divu`
    Divu,
    /// `rem`
    Rem,
    /// `remu`
    Remu,
}

/// A CSR instruction's operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsrOp {
    /// `csrrw`, `csrrwi`
    Write,
    /// `csrrs`, `csrrsi`
    Set,
    /// `csrrc`, `csrrci`
    Clear,
}

/// A decoded instruction. Registers are 0 to 31; immediates are sign-extended values
/// (byte offsets for branches, jumps, loads and stores).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// `lui rd, imm` (imm holds bits 31:12).
    Lui { rd: u8, imm: u32 },
    /// `auipc rd, imm` (imm holds bits 31:12).
    Auipc { rd: u8, imm: u32 },
    /// `jal rd, offset`
    Jal { rd: u8, offset: i32 },
    /// `jalr rd, offset(rs1)`
    Jalr { rd: u8, rs1: u8, offset: i32 },
    /// A conditional branch.
    Branch {
        cond: Cond,
        rs1: u8,
        rs2: u8,
        offset: i32,
    },
    /// A load.
    Load {
        kind: Load,
        rd: u8,
        rs1: u8,
        offset: i32,
    },
    /// A store.
    Store {
        width: Width,
        rs1: u8,
        rs2: u8,
        offset: i32,
    },
    /// OP-IMM (shift amounts in `imm`).
    Imm { op: Alu, rd: u8, rs1: u8, imm: i32 },
    /// OP.
    Reg { op: Alu, rd: u8, rs1: u8, rs2: u8 },
    /// M.
    MulDiv {
        op: MulDiv,
        rd: u8,
        rs1: u8,
        rs2: u8,
    },
    /// `fence` (any predecessor and successor sets, `fence.tso`, `pause`).
    Fence,
    /// `fence.i` (Zifencei).
    FenceI,
    /// `ecall`
    Ecall,
    /// `ebreak`, `c.ebreak`
    Ebreak,
    /// `mret`
    Mret,
    /// `wfi`
    Wfi,
    /// A CSR instruction; `src` is rs1, or the 5-bit immediate when `imm`.
    Csr {
        op: CsrOp,
        rd: u8,
        src: u8,
        imm: bool,
        csr: u16,
    },
}

impl Op {
    /// Whether the operation reads register `r` (not x0).
    pub fn reads(&self, r: u8) -> bool {
        if r == 0 {
            return false;
        }
        match *self {
            Op::Jalr { rs1, .. } | Op::Load { rs1, .. } | Op::Imm { rs1, .. } => rs1 == r,
            Op::Branch { rs1, rs2, .. }
            | Op::Store { rs1, rs2, .. }
            | Op::Reg { rs1, rs2, .. }
            | Op::MulDiv { rs1, rs2, .. } => rs1 == r || rs2 == r,
            Op::Csr { src, imm, .. } => !imm && src == r,
            _ => false,
        }
    }
}

/// Bits `hi:lo` of `v`.
fn bits(v: u32, hi: u32, lo: u32) -> u32 {
    (v >> lo) & ((1 << (hi - lo + 1)) - 1)
}

/// Sign-extends the low `n` bits of `v`.
fn sext(v: u32, n: u32) -> i32 {
    ((v << (32 - n)) as i32) >> (32 - n)
}

/// Decodes a 32-bit instruction (its low two bits 11).
pub fn decode(insn: u32) -> Option<Op> {
    let rd = bits(insn, 11, 7) as u8;
    let rs1 = bits(insn, 19, 15) as u8;
    let rs2 = bits(insn, 24, 20) as u8;
    let funct3 = bits(insn, 14, 12);
    let funct7 = bits(insn, 31, 25);
    let imm_i = sext(insn >> 20, 12);
    let op = match bits(insn, 6, 0) {
        0x37 => Op::Lui {
            rd,
            imm: insn & 0xffff_f000,
        },
        0x17 => Op::Auipc {
            rd,
            imm: insn & 0xffff_f000,
        },
        0x6f => {
            let imm = bits(insn, 31, 31) << 20
                | bits(insn, 19, 12) << 12
                | bits(insn, 20, 20) << 11
                | bits(insn, 30, 21) << 1;
            Op::Jal {
                rd,
                offset: sext(imm, 21),
            }
        }
        0x67 if funct3 == 0 => Op::Jalr {
            rd,
            rs1,
            offset: imm_i,
        },
        0x63 => {
            let cond = match funct3 {
                0 => Cond::Eq,
                1 => Cond::Ne,
                4 => Cond::Lt,
                5 => Cond::Ge,
                6 => Cond::Ltu,
                7 => Cond::Geu,
                _ => return None,
            };
            let imm = bits(insn, 31, 31) << 12
                | bits(insn, 7, 7) << 11
                | bits(insn, 30, 25) << 5
                | bits(insn, 11, 8) << 1;
            Op::Branch {
                cond,
                rs1,
                rs2,
                offset: sext(imm, 13),
            }
        }
        0x03 => {
            let kind = match funct3 {
                0 => Load::Byte,
                1 => Load::Half,
                2 => Load::Word,
                4 => Load::ByteU,
                5 => Load::HalfU,
                _ => return None,
            };
            Op::Load {
                kind,
                rd,
                rs1,
                offset: imm_i,
            }
        }
        0x23 => {
            let width = match funct3 {
                0 => Width::Byte,
                1 => Width::Half,
                2 => Width::Word,
                _ => return None,
            };
            let imm = bits(insn, 31, 25) << 5 | bits(insn, 11, 7);
            Op::Store {
                width,
                rs1,
                rs2,
                offset: sext(imm, 12),
            }
        }
        0x13 => {
            let shamt = i32::from(rs2);
            let (op, imm) = match (funct3, funct7) {
                (0, _) => (Alu::Add, imm_i),
                (2, _) => (Alu::Slt, imm_i),
                (3, _) => (Alu::Sltu, imm_i),
                (4, _) => (Alu::Xor, imm_i),
                (6, _) => (Alu::Or, imm_i),
                (7, _) => (Alu::And, imm_i),
                (1, 0x00) => (Alu::Sll, shamt),
                (5, 0x00) => (Alu::Srl, shamt),
                (5, 0x20) => (Alu::Sra, shamt),
                _ => return None,
            };
            Op::Imm { op, rd, rs1, imm }
        }
        0x33 => match funct7 {
            0x00 | 0x20 => {
                let op = match (funct3, funct7) {
                    (0, 0x00) => Alu::Add,
                    (0, 0x20) => Alu::Sub,
                    (1, 0x00) => Alu::Sll,
                    (2, 0x00) => Alu::Slt,
                    (3, 0x00) => Alu::Sltu,
                    (4, 0x00) => Alu::Xor,
                    (5, 0x00) => Alu::Srl,
                    (5, 0x20) => Alu::Sra,
                    (6, 0x00) => Alu::Or,
                    (7, 0x00) => Alu::And,
                    _ => return None,
                };
                Op::Reg { op, rd, rs1, rs2 }
            }
            0x01 => {
                let op = match funct3 {
                    0 => MulDiv::Mul,
                    1 => MulDiv::Mulh,
                    2 => MulDiv::Mulhsu,
                    3 => MulDiv::Mulhu,
                    4 => MulDiv::Div,
                    5 => MulDiv::Divu,
                    6 => MulDiv::Rem,
                    _ => MulDiv::Remu,
                };
                Op::MulDiv { op, rd, rs1, rs2 }
            }
            _ => return None,
        },
        // FENCE and FENCE.I: their unused fields are ignored, as the ISA asks of base
        // implementations "for forward compatibility".
        0x0f => match funct3 {
            0 => Op::Fence,
            1 => Op::FenceI,
            _ => return None,
        },
        0x73 => match funct3 {
            0 => match insn {
                0x0000_0073 => Op::Ecall,
                0x0010_0073 => Op::Ebreak,
                0x3020_0073 => Op::Mret,
                0x1050_0073 => Op::Wfi,
                _ => return None,
            },
            4 => return None,
            _ => Op::Csr {
                op: match funct3 & 3 {
                    1 => CsrOp::Write,
                    2 => CsrOp::Set,
                    _ => CsrOp::Clear,
                },
                rd,
                src: rs1,
                imm: funct3 & 4 != 0,
                csr: (insn >> 20) as u16,
            },
        },
        _ => return None,
    };
    Some(op)
}

/// Expands a 16-bit instruction (its low two bits not 11) to its operation. HINTs
/// expand to the instruction they are encoded as, which changes nothing.
pub fn expand(insn: u16) -> Option<Op> {
    let c = u32::from(insn);
    // The 3-bit register fields name x8 to x15.
    let r3 = |hi: u32, lo: u32| (bits(c, hi, lo) + 8) as u8;
    let rd = bits(c, 11, 7) as u8;
    let rs2 = bits(c, 6, 2) as u8;
    let imm6 = sext(bits(c, 12, 12) << 5 | bits(c, 6, 2), 6);
    let funct3 = bits(c, 15, 13);
    let op = match (bits(c, 1, 0), funct3) {
        // Quadrant 0.
        (0, 0) => {
            let nzuimm = bits(c, 10, 7) << 6
                | bits(c, 12, 11) << 4
                | bits(c, 5, 5) << 3
                | bits(c, 6, 6) << 2;
            if nzuimm == 0 {
                return None; // includes the all-zero instruction
            }
            Op::Imm {
                op: Alu::Add,
                rd: r3(4, 2),
                rs1: 2,
                imm: nzuimm as i32,
            }
        }
        (0, 2) | (0, 6) => {
            let offset = (bits(c, 5, 5) << 6 | bits(c, 12, 10) << 3 | bits(c, 6, 6) << 2) as i32;
            if funct3 == 2 {
                Op::Load {
                    kind: Load::Word,
                    rd: r3(4, 2),
                    rs1: r3(9, 7),
                    offset,
                }
            } else {
                Op::Store {
                    width: Width::Word,
                    rs1: r3(9, 7),
                    rs2: r3(4, 2),
                    offset,
                }
            }
        }
        // Quadrant 1.
        (1, 0) => Op::Imm {
            op: Alu::Add,
            rd,
            rs1: rd,
            imm: imm6,
        },
        (1, 1) | (1, 5) => {
            let imm = bits(c, 12, 12) << 11
                | bits(c, 8, 8) << 10
                | bits(c, 10, 9) << 8
                | bits(c, 6, 6) << 7
                | bits(c, 7, 7) << 6
                | bits(c, 2, 2) << 5
                | bits(c, 11, 11) << 4
                | bits(c, 5, 3) << 1;
            Op::Jal {
                rd: if funct3 == 1 { 1 } else { 0 },
                offset: sext(imm, 12),
            }
        }
        (1, 2) => Op::Imm {
            op: Alu::Add,
            rd,
            rs1: 0,
            imm: imm6,
        },
        (1, 3) if rd == 2 => {
            let imm = bits(c, 12, 12) << 9
                | bits(c, 4, 3) << 7
                | bits(c, 5, 5) << 6
                | bits(c, 2, 2) << 5
                | bits(c, 6, 6) << 4;
            if imm == 0 {
                return None;
            }
            Op::Imm {
                op: Alu::Add,
                rd: 2,
                rs1: 2,
                imm: sext(imm, 10),
            }
        }
        (1, 3) => {
            if imm6 == 0 {
                return None;
            }
            Op::Lui {
                rd,
                imm: (imm6 as u32) << 12,
            }
        }
        (1, 4) => {
            let rd = r3(9, 7);
            match bits(c, 11, 10) {
                0 | 1 => {
                    if bits(c, 12, 12) != 0 {
                        return None; // shamt[5] on RV32
                    }
                    Op::Imm {
                        op: if bits(c, 11, 10) == 0 {
                            Alu::Srl
                        } else {
                            Alu::Sra
                        },
                        rd,
                        rs1: rd,
                        imm: bits(c, 6, 2) as i32,
                    }
                }
                2 => Op::Imm {
                    op: Alu::And,
                    rd,
                    rs1: rd,
                    imm: imm6,
                },
                _ => {
                    if bits(c, 12, 12) != 0 {
                        return None; // c.subw, c.addw (RV64) and reserved
                    }
                    let op = match bits(c, 6, 5) {
                        0 => Alu::Sub,
                        1 => Alu::Xor,
                        2 => Alu::Or,
                        _ => Alu::And,
                    };
                    Op::Reg {
                        op,
                        rd,
                        rs1: rd,
                        rs2: r3(4, 2),
                    }
                }
            }
        }
        (1, 6) | (1, 7) => {
            let imm = bits(c, 12, 12) << 8
                | bits(c, 6, 5) << 6
                | bits(c, 2, 2) << 5
                | bits(c, 11, 10) << 3
                | bits(c, 4, 3) << 1;
            Op::Branch {
                cond: if funct3 == 6 { Cond::Eq } else { Cond::Ne },
                rs1: r3(9, 7),
                rs2: 0,
                offset: sext(imm, 9),
            }
        }
        // Quadrant 2.
        (2, 0) => {
            if bits(c, 12, 12) != 0 {
                return None; // shamt[5] on RV32
            }
            Op::Imm {
                op: Alu::Sll,
                rd,
                rs1: rd,
                imm: bits(c, 6, 2) as i32,
            }
        }
        (2, 2) => {
            if rd == 0 {
                return None;
            }
            let offset = (bits(c, 3, 2) << 6 | bits(c, 12, 12) << 5 | bits(c, 6, 4) << 2) as i32;
            Op::Load {
                kind: Load::Word,
                rd,
                rs1: 2,
                offset,
            }
        }
        (2, 4) => match (bits(c, 12, 12), rd, rs2) {
            (0, 0, 0) => return None, // c.jr x0
            (0, _, 0) => Op::Jalr {
                rd: 0,
                rs1: rd,
                offset: 0,
            },
            (0, _, _) => Op::Reg {
                op: Alu::Add,
                rd,
                rs1: 0,
                rs2,
            },
            (_, 0, 0) => Op::Ebreak,
            (_, _, 0) => Op::Jalr {
                rd: 1,
                rs1: rd,
                offset: 0,
            },
            _ => Op::Reg {
                op: Alu::Add,
                rd,
                rs1: rd,
                rs2,
            },
        },
        (2, 6) => {
            let offset = (bits(c, 8, 7) << 6 | bits(c, 12, 9) << 2) as i32;
            Op::Store {
                width: Width::Word,
                rs1: 2,
                rs2,
                offset,
            }
        }
        // The floating-point loads and stores, quadrant 0's funct3 100, and the rest.
        _ => return None,
    };
    Some(op)
}
