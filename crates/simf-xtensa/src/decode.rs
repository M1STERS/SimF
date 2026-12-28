//! Decoding: the instruction formats and opcode maps of the Xtensa Instruction Set
//! Architecture Summary (Cadence, RI-2021.8, chapter 9), little-endian, for the options
//! the ESP32's LX6 cores have. The operands are extracted once, ready to use.

use std::fmt;

/// What an instruction does. The narrow forms of the Code Density Option (`l32i.n`) are
/// the wide ones' operations with a length of 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[rustfmt::skip]
#[allow(missing_docs)]
pub enum Op {
    // Loads and stores.
    L8ui, L16ui, L16si, L32i, L32r, S8i, S16i, S32i, L32ai, S32ri, S32c1i, L32e, S32e, S32nb,
    // Calls, jumps and returns.
    Call0, Call4, Call8, Call12, Callx0, Callx4, Callx8, Callx12, J, Jx, Ret, Retw, Entry,
    // Branches.
    Beqz, Bnez, Bltz, Bgez, Beqi, Bnei, Blti, Bgei, Bltui, Bgeui,
    Bnone, Beq, Blt, Bltu, Ball, Bbc, Bbci, Bany, Bne, Bge, Bgeu, Bnall, Bbs, Bbsi, Bf, Bt,
    Loop, Loopnez, Loopgtz,
    // Moves and arithmetic.
    Movi, Mov, Movsp, Add, Addi, Addmi, Addx2, Addx4, Addx8, Sub, Subx2, Subx4, Subx8, Neg, Abs,
    Moveqz, Movnez, Movltz, Movgez, Movf, Movt, And, Or, Xor, Extui, Sext, Clamps,
    Min, Max, Minu, Maxu, Nsa, Nsau, Slli, Srai, Srli, Src, Srl, Sll, Sra, Ssr, Ssl, Ssa8l, Ssa8b,
    Ssai, Mull, Mul16u, Mul16s, Muluh, Mulsh, Quou, Quos, Remu, Rems, Rotw,
    // Booleans.
    Andb, Andbc, Orb, Orbc, Xorb, Any4, All4, Any8, All8,
    // The processor's state.
    Rsr, Wsr, Xsr, Rur, Wur, Rsil, Waiti, Rfe, Rfde, Rfi, Rfwo, Rfwu, Syscall, Break, Ill,
    Isync, Sync, Memw, Nop, Rer, Wer, Cache, Tlb,
    // Single-precision floating point.
    Lsi, Ssi, Lsip, Ssip, Lsx, Ssx, Lsxp, Ssxp, AddS, SubS, MulS, MaddS, MsubS, MaddnS, DivnS,
    RoundS, TruncS, FloorS, CeilS, UtruncS, FloatS, UfloatS, MovS, AbsS, NegS, ConstS, Rfr, Wfr,
    Div0S, Recip0S, Sqrt0S, Rsqrt0S, Nexp01S, MksadjS, MkdadjS, AddexpS, AddexpmS,
    UnS, OeqS, UeqS, OltS, UltS, OleS, UleS, MoveqzS, MovnezS, MovltzS, MovgezS, MovfS, MovtS,
    // MAC16: `r` holds the operation (op2) and `imm` op1 (see `mac16`).
    Mac16,
}

impl Op {
    /// Whether it jumps to its address plus `imm`, always or if its condition holds.
    pub(crate) fn branches(self) -> bool {
        use Op::*;
        matches!(
            self,
            J | Beqz
                | Bnez
                | Bltz
                | Bgez
                | Beqi
                | Bnei
                | Blti
                | Bgei
                | Bltui
                | Bgeui
                | Bnone
                | Beq
                | Blt
                | Bltu
                | Ball
                | Bbc
                | Bbci
                | Bany
                | Bne
                | Bge
                | Bgeu
                | Bnall
                | Bbs
                | Bbsi
                | Bf
                | Bt
        )
    }
}

/// A decoded instruction. `r`, `s` and `t` are its register fields (or what the operation
/// says), `imm` its constant: an offset in bytes from the instruction for branches, calls
/// and `l32r` (whose base is the instruction's address rounded as the ISA says).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Insn {
    /// The operation.
    pub op: Op,
    /// Field `r`.
    pub r: u8,
    /// Field `s`.
    pub s: u8,
    /// Field `t`.
    pub t: u8,
    /// Its bytes: 2 or 3.
    pub len: u8,
    /// The highest group of four address registers it uses beyond the first, 0 to 3: what
    /// the window overflow check looks at.
    pub window: u8,
    /// The constant.
    pub imm: i32,
}

pub(crate) const B4CONST: [i32; 16] = [-1, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 16, 32, 64, 128, 256];
pub(crate) const B4CONSTU: [i32; 16] = [
    0x8000, 0x1_0000, 2, 3, 4, 5, 6, 7, 8, 10, 12, 16, 32, 64, 128, 256,
];

fn signed(value: u32, bits: u32) -> i32 {
    ((value << (32 - bits)) as i32) >> (32 - bits)
}

/// Which of the fields name address registers.
const R: u8 = 1;
const S: u8 = 2;
const T: u8 = 4;

/// The length in bytes of the instruction whose first byte is `first`: 2 for the narrow
/// formats (op0 of 8 to 13), else 3.
#[inline]
pub fn length(first: u8) -> u8 {
    if (8..14).contains(&(first & 15)) {
        2
    } else {
        3
    }
}

/// Decodes the instruction in the low 24 bits of `word` (16 for a narrow one). `None` for
/// an encoding no option of the core gives a meaning: an illegal instruction.
pub fn decode(word: u32) -> Option<Insn> {
    let field = |at: u32| (word >> at & 15) as u8;
    let (op0, t, s, r, op1, op2) = (
        field(0),
        field(4),
        field(8),
        field(12),
        field(16),
        field(20),
    );
    let imm8 = word >> 16 & 0xff;
    let simm8 = signed(imm8, 8);
    // An operation with its registers as they are, which of them are ARs, and a constant.
    let insn = |op: Op, ars: u8, imm: i32| {
        let of = |mask: u8, field: u8| if ars & mask != 0 { field >> 2 } else { 0 };
        Some(Insn {
            op,
            r,
            s,
            t,
            len: length(op0),
            window: of(R, r).max(of(S, s)).max(of(T, t)),
            imm,
        })
    };
    use Op::*;
    match op0 {
        0 => match op1 {
            0 => match op2 {
                0 => match r {
                    0 => match (t >> 2, t & 3) {
                        (0, 0) if s == 0 => insn(Ill, 0, 0),
                        (2, 0) => insn(Ret, 0, 0),
                        (2, 1) => insn(Retw, 0, 0),
                        (2, 2) => insn(Jx, S, 0),
                        (3, n) => {
                            let mut i = insn([Callx0, Callx4, Callx8, Callx12][n as usize], S, 0)?;
                            i.window = i.window.max(n);
                            Some(i)
                        }
                        _ => None,
                    },
                    1 => insn(Movsp, S | T, 0),
                    2 => match t {
                        0 => insn(Isync, 0, 0),
                        1..=3 | 8 | 13 => insn(Sync, 0, i32::from(t)),
                        12 => insn(Memw, 0, 0),
                        15 => insn(Nop, 0, 0),
                        _ => None,
                    },
                    3 => match (t, s) {
                        (0, 0) => insn(Rfe, 0, 0),
                        (0, 2) => insn(Rfde, 0, 0),
                        (0, 4) => insn(Rfwo, 0, 0),
                        (0, 5) => insn(Rfwu, 0, 0),
                        (1, _) => insn(Rfi, 0, i32::from(s)),
                        _ => None,
                    },
                    4 => insn(Break, 0, 0),
                    5 if s == 0 => insn(Syscall, 0, 0),
                    6 => insn(Rsil, T, i32::from(s)),
                    7 if t == 0 => insn(Waiti, 0, i32::from(s)),
                    8 => insn(Any4, 0, 0),
                    9 => insn(All4, 0, 0),
                    10 => insn(Any8, 0, 0),
                    11 => insn(All8, 0, 0),
                    _ => None,
                },
                1 => insn(And, R | S | T, 0),
                2 => insn(Or, R | S | T, 0),
                3 => insn(Xor, R | S | T, 0),
                4 => match r {
                    0 => insn(Ssr, S, 0),
                    1 => insn(Ssl, S, 0),
                    2 => insn(Ssa8l, S, 0),
                    3 => insn(Ssa8b, S, 0),
                    4 => insn(Ssai, 0, i32::from(s | (t & 1) << 4)),
                    6 => insn(Rer, S | T, 0),
                    7 => insn(Wer, S | T, 0),
                    8 => insn(Rotw, 0, signed(u32::from(t), 4)),
                    14 => insn(Nsa, S | T, 0),
                    15 => insn(Nsau, S | T, 0),
                    _ => None,
                },
                5 => match r {
                    4 | 12 => insn(Tlb, S, i32::from(r)),
                    3 | 5..=7 | 11 | 13..=15 => insn(Tlb, S | T, i32::from(r)),
                    _ => None,
                },
                6 => match s {
                    0 => insn(Neg, R | T, 0),
                    1 => insn(Abs, R | T, 0),
                    _ => None,
                },
                7 => None,
                _ => insn(
                    [Add, Addx2, Addx4, Addx8, Sub, Subx2, Subx4, Subx8][usize::from(op2 - 8)],
                    R | S | T,
                    0,
                ),
            },
            1 => match op2 {
                0 | 1 => insn(Slli, R | S, 32 - i32::from(t | (op2 & 1) << 4)),
                2 | 3 => insn(Srai, R | T, i32::from(s | (op2 & 1) << 4)),
                4 => insn(Srli, R | T, i32::from(s)),
                6 => insn(Xsr, T, i32::from(r << 4 | s)),
                8 => insn(Src, R | S | T, 0),
                9 => insn(Srl, R | T, 0),
                10 => insn(Sll, R | S, 0),
                11 => insn(Sra, R | T, 0),
                12 => insn(Mul16u, R | S | T, 0),
                13 => insn(Mul16s, R | S | T, 0),
                _ => None,
            },
            2 => {
                const OPS: [Option<Op>; 16] = [
                    Some(Andb),
                    Some(Andbc),
                    Some(Orb),
                    Some(Orbc),
                    Some(Xorb),
                    None,
                    None,
                    None,
                    Some(Mull),
                    None,
                    Some(Muluh),
                    Some(Mulsh),
                    Some(Quou),
                    Some(Quos),
                    Some(Remu),
                    Some(Rems),
                ];
                insn(
                    OPS[usize::from(op2)]?,
                    if op2 >= 8 { R | S | T } else { 0 },
                    0,
                )
            }
            3 => match op2 {
                0 => insn(Rsr, T, i32::from(r << 4 | s)),
                1 => insn(Wsr, T, i32::from(r << 4 | s)),
                2 => insn(Sext, R | S, i32::from(t) + 7),
                3 => insn(Clamps, R | S, i32::from(t) + 7),
                4 => insn(Min, R | S | T, 0),
                5 => insn(Max, R | S | T, 0),
                6 => insn(Minu, R | S | T, 0),
                7 => insn(Maxu, R | S | T, 0),
                8 => insn(Moveqz, R | S | T, 0),
                9 => insn(Movnez, R | S | T, 0),
                10 => insn(Movltz, R | S | T, 0),
                11 => insn(Movgez, R | S | T, 0),
                12 => insn(Movf, R | S, 0),
                13 => insn(Movt, R | S, 0),
                14 => insn(Rur, R, i32::from(s << 4 | t)),
                _ => insn(Wur, T, i32::from(r << 4 | s)),
            },
            4 | 5 => {
                let mut i = insn(Extui, R | T, i32::from(s | (op1 & 1) << 4))?;
                // `s` holds the width, 1 to 16.
                i.s = op2 + 1;
                Some(i)
            }
            8 => match op2 {
                0 => insn(Lsx, S | T, 0),
                1 => insn(Lsxp, S | T, 0),
                4 => insn(Ssx, S | T, 0),
                5 => insn(Ssxp, S | T, 0),
                _ => None,
            },
            9 => match op2 {
                0 => insn(L32e, S | T, i32::from(r) * 4 - 64),
                4 => insn(S32e, S | T, i32::from(r) * 4 - 64),
                5 => insn(S32nb, S | T, i32::from(r) * 4),
                _ => None,
            },
            10 => match op2 {
                0 => insn(AddS, 0, 0),
                1 => insn(SubS, 0, 0),
                2 => insn(MulS, 0, 0),
                4 => insn(MaddS, 0, 0),
                5 => insn(MsubS, 0, 0),
                6 => insn(MaddnS, 0, 0),
                7 => insn(DivnS, 0, 0),
                8 => insn(RoundS, R, i32::from(t)),
                9 => insn(TruncS, R, i32::from(t)),
                10 => insn(FloorS, R, i32::from(t)),
                11 => insn(CeilS, R, i32::from(t)),
                12 => insn(FloatS, S, i32::from(t)),
                13 => insn(UfloatS, S, i32::from(t)),
                14 => insn(UtruncS, R, i32::from(t)),
                15 => {
                    const OPS: [Option<Op>; 16] = [
                        Some(MovS),
                        Some(AbsS),
                        None,
                        Some(ConstS),
                        Some(Rfr),
                        Some(Wfr),
                        Some(NegS),
                        Some(Div0S),
                        Some(Recip0S),
                        Some(Sqrt0S),
                        Some(Rsqrt0S),
                        Some(Nexp01S),
                        Some(MksadjS),
                        Some(MkdadjS),
                        Some(AddexpS),
                        Some(AddexpmS),
                    ];
                    let ars = [0, 0, 0, 0, R, S][usize::from(t).min(5)] * u8::from(t < 6);
                    insn(OPS[usize::from(t)]?, ars, 0)
                }
                _ => None,
            },
            11 => match op2 {
                1 => insn(UnS, 0, 0),
                2 => insn(OeqS, 0, 0),
                3 => insn(UeqS, 0, 0),
                4 => insn(OltS, 0, 0),
                5 => insn(UltS, 0, 0),
                6 => insn(OleS, 0, 0),
                7 => insn(UleS, 0, 0),
                8 => insn(MoveqzS, T, 0),
                9 => insn(MovnezS, T, 0),
                10 => insn(MovltzS, T, 0),
                11 => insn(MovgezS, T, 0),
                12 => insn(MovfS, 0, 0),
                13 => insn(MovtS, 0, 0),
                _ => None,
            },
            _ => None,
        },
        1 => insn(L32r, T, ((word >> 8 & 0xffff) as i32 - 0x1_0000) * 4),
        2 => match r {
            0 => insn(L8ui, S | T, imm8 as i32),
            1 => insn(L16ui, S | T, imm8 as i32 * 2),
            2 => insn(L32i, S | T, imm8 as i32 * 4),
            4 => insn(S8i, S | T, imm8 as i32),
            5 => insn(S16i, S | T, imm8 as i32 * 2),
            6 => insn(S32i, S | T, imm8 as i32 * 4),
            7 => insn(Cache, S, imm8 as i32 * 4),
            9 => insn(L16si, S | T, imm8 as i32 * 2),
            10 => insn(Movi, T, signed(u32::from(s) << 8 | imm8, 12)),
            11 => insn(L32ai, S | T, imm8 as i32 * 4),
            12 => insn(Addi, S | T, simm8),
            13 => insn(Addmi, S | T, simm8 * 256),
            14 => insn(S32c1i, S | T, imm8 as i32 * 4),
            15 => insn(S32ri, S | T, imm8 as i32 * 4),
            _ => None,
        },
        3 => match r {
            0 => insn(Lsi, S, imm8 as i32 * 4),
            4 => insn(Ssi, S, imm8 as i32 * 4),
            8 => insn(Lsip, S, imm8 as i32 * 4),
            12 => insn(Ssip, S, imm8 as i32 * 4),
            _ => None,
        },
        4 => {
            // The MAC16 Option (Tables 238 to 248): op2 is kept in `imm`'s high nibble, op1
            // in its low one; `r` keeps w (bits 1:0) and x (bit 2), `t` y (bit 2).
            let ars = match op2 {
                0 | 1 | 4 | 5 | 8 | 9 => S,
                2 => 0,
                3 => T,
                6 => S,
                7 => S | T,
                _ => return None,
            };
            let valid = match op2 {
                0 | 1 | 4 | 5 => op1 & 12 == 8,
                2 | 3 | 6 => op1 >= 4,
                7 => true,
                _ => op1 == 0,
            };
            let ars = if op2 == 4 || op2 == 5 { S | T } else { ars };
            if valid {
                insn(Mac16, ars, i32::from(op2 << 4 | op1))
            } else {
                None
            }
        }
        5 => {
            let n = t & 3;
            let mut i = insn(
                [Call0, Call4, Call8, Call12][usize::from(n)],
                0,
                signed(word >> 6 & 0x3_ffff, 18) * 4 + 4,
            )?;
            i.window = n;
            Some(i)
        }
        6 => {
            let imm12 = signed(word >> 12 & 0xfff, 12) + 4;
            match (t & 3, t >> 2) {
                (0, _) => insn(J, 0, signed(word >> 6 & 0x3_ffff, 18) + 4),
                (1, m) => insn([Beqz, Bnez, Bltz, Bgez][usize::from(m)], S, imm12),
                (2, m) => insn([Beqi, Bnei, Blti, Bgei][usize::from(m)], S, simm8 + 4),
                (_, 0) => insn(Entry, S, (word >> 12 & 0xfff) as i32 * 8),
                (_, 1) => match r {
                    0 => insn(Bf, 0, simm8 + 4),
                    1 => insn(Bt, 0, simm8 + 4),
                    8 => insn(Loop, S, imm8 as i32 + 4),
                    9 => insn(Loopnez, S, imm8 as i32 + 4),
                    10 => insn(Loopgtz, S, imm8 as i32 + 4),
                    _ => None,
                },
                (_, m) => insn([Bltui, Bgeui][usize::from(m - 2)], S, simm8 + 4),
            }
        }
        7 => {
            const OPS: [Op; 16] = [
                Bnone, Beq, Blt, Bltu, Ball, Bbc, Bbci, Bbci, Bany, Bne, Bge, Bgeu, Bnall, Bbs,
                Bbsi, Bbsi,
            ];
            let bit = matches!(r, 6 | 7 | 14 | 15);
            let mut i = insn(OPS[usize::from(r)], if bit { S } else { S | T }, simm8 + 4)?;
            if bit {
                i.t = t | (r & 1) << 4;
            }
            Some(i)
        }
        8 => insn(L32i, S | T, i32::from(r) * 4),
        9 => insn(S32i, S | T, i32::from(r) * 4),
        10 => insn(Add, R | S | T, 0),
        11 => {
            let mut i = insn(Addi, R | S, if t == 0 { -1 } else { i32::from(t) })?;
            // `addi` writes `t`.
            i.t = r;
            Some(i)
        }
        12 => {
            let imm6 = i32::from((t & 3) << 4 | r) + 4;
            match t >> 2 {
                0 | 1 => {
                    let imm7 = i32::from((t & 7) << 4 | r);
                    let mut i = insn(Movi, S, if imm7 >= 96 { imm7 - 128 } else { imm7 })?;
                    i.t = s;
                    Some(i)
                }
                2 => insn(Beqz, S, imm6),
                _ => insn(Bnez, S, imm6),
            }
        }
        13 => match (r, t) {
            (0, _) => insn(Mov, S | T, 0),
            (15, 0) => insn(Ret, 0, 0),
            (15, 1) => insn(Retw, 0, 0),
            (15, 2) => insn(Break, 0, 0),
            (15, 3) => insn(Nop, 0, 0),
            (15, 6) => insn(Ill, 0, 0),
            _ => None,
        },
        _ => None,
    }
}

impl Insn {
    /// The constant a branch on an immediate compares with.
    #[inline]
    pub fn compared(&self) -> i32 {
        if matches!(self.op, Op::Bltui | Op::Bgeui) {
            B4CONSTU[usize::from(self.r)]
        } else {
            B4CONST[usize::from(self.r)]
        }
    }

    /// The address a branch, loop, call or jump at `pc` goes to, or `l32r` loads from.
    #[inline]
    pub fn target(&self, pc: u32) -> u32 {
        let from = match self.op {
            Op::Call0 | Op::Call4 | Op::Call8 | Op::Call12 => pc & !3,
            Op::L32r => pc.wrapping_add(3) & !3,
            _ => pc,
        };
        from.wrapping_add(self.imm as u32)
    }

    /// It in the assembler's words, at the address `pc`.
    pub fn text(&self, pc: u32) -> impl fmt::Display {
        crate::text::of(self, pc)
    }
}
