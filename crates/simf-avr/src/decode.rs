//! Decoding: each word of flash becomes an [`Op`] once, when a program is loaded.
//!
//! The encodings are the AVR Instruction Set Manual's (DS40002198C). An encoding the
//! chip does not have (the ATmega328P is AVRe+; the ATmega2560, with a program counter of
//! more than 16 bits, also has ELPM, EIJMP and EICALL) decodes as [`Op::Invalid`], and a form whose result
//! the manual leaves undefined (`LD r26, X+`) as [`Op::Undefined`]: executing either
//! stops the program with an error.

/// A pointer register: X (r27:r26), Y (r29:r28) or Z (r31:r30).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ptr {
    X,
    Y,
    Z,
}

impl Ptr {
    /// The register number of its low byte.
    #[inline]
    pub(crate) fn low(self) -> usize {
        match self {
            Ptr::X => 26,
            Ptr::Y => 28,
            Ptr::Z => 30,
        }
    }
}

/// How a load or store uses its pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Unchanged.
    Plain,
    /// Incremented after the access.
    PostIncrement,
    /// Decremented before the access.
    PreDecrement,
}

/// A decoded instruction. Register numbers are 0–31; I/O addresses are I/O space
/// addresses (0–63); relative jumps are in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Add(u8, u8),
    Adc(u8, u8),
    Sub(u8, u8),
    Sbc(u8, u8),
    And(u8, u8),
    Or(u8, u8),
    Eor(u8, u8),
    Mov(u8, u8),
    Cp(u8, u8),
    Cpc(u8, u8),
    Cpse(u8, u8),
    Mul(u8, u8),
    Muls(u8, u8),
    Mulsu(u8, u8),
    Fmul(u8, u8),
    Fmuls(u8, u8),
    Fmulsu(u8, u8),
    /// Rd+1:Rd ← Rr+1:Rr (even registers).
    Movw(u8, u8),
    Subi(u8, u8),
    Sbci(u8, u8),
    Andi(u8, u8),
    Ori(u8, u8),
    Cpi(u8, u8),
    Ldi(u8, u8),
    /// Rd+1:Rd + K, d one of 24, 26, 28, 30.
    Adiw(u8, u8),
    Sbiw(u8, u8),
    Com(u8),
    Neg(u8),
    Swap(u8),
    Inc(u8),
    Dec(u8),
    Asr(u8),
    Lsr(u8),
    Ror(u8),
    Push(u8),
    Pop(u8),
    /// Rd(b) ← T.
    Bld(u8, u8),
    /// T ← Rd(b).
    Bst(u8, u8),
    Sbrc(u8, u8),
    Sbrs(u8, u8),
    /// Sets SREG bit s.
    Bset(u8),
    /// Clears SREG bit s.
    Bclr(u8),
    /// Rd ← I/O(A).
    In(u8, u8),
    /// I/O(A) ← Rr.
    Out(u8, u8),
    Sbi(u8, u8),
    Cbi(u8, u8),
    Sbic(u8, u8),
    Sbis(u8, u8),
    Rjmp(i16),
    Rcall(i16),
    Jmp(u32),
    Call(u32),
    Ijmp,
    Icall,
    Ret,
    Reti,
    /// Branch if SREG bit s is set, by k words.
    Brbs(u8, i8),
    Brbc(u8, i8),
    Ld(u8, Ptr, Mode),
    /// Rd ← (Y or Z + q).
    Ldd(u8, Ptr, u8),
    Lds(u8, u16),
    St(Ptr, Mode, u8),
    Std(Ptr, u8, u8),
    Sts(u16, u8),
    /// Rd ← flash byte at Z, Z incremented if asked.
    Lpm(u8, bool),
    Spm,
    Nop,
    Sleep,
    Wdr,
    Break,
    /// As LPM, from RAMPZ:Z.
    Elpm(u8, bool),
    /// As IJMP and ICALL, to EIND:Z.
    Eijmp,
    Eicall,
    /// Not an instruction of the chip; the note says what it is, if anything.
    Invalid(Note),
    /// A form whose result the manual leaves undefined.
    Undefined(Note),
}

/// What an encoding that cannot run is, for its error: a byte in the instruction, so that
/// an [`Op`] stays small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Note {
    Unknown,
    Erased,
    LoadsItsPointer,
    StoresItsPointer,
    LpmIntoZ,
    ElpmIntoZ,
    Elpm,
    Exchange,
    SpmZ,
    Eijmp,
    Eicall,
    Des,
}

impl Note {
    /// Its words (none if nothing is known of it).
    pub(crate) fn text(self) -> &'static str {
        match self {
            Note::Unknown => "",
            Note::Erased => {
                "erased flash: the program ran past its end, or jumped where nothing was loaded"
            }
            Note::LoadsItsPointer => {
                "a load into the pointer it increments or decrements (such as `LD r26, X+`)"
            }
            Note::StoresItsPointer => {
                "a store of the pointer it increments or decrements (such as `ST X+, r26`)"
            }
            Note::LpmIntoZ => "`LPM r30, Z+` or `LPM r31, Z+`",
            Note::ElpmIntoZ => "`ELPM r30, Z+` or `ELPM r31, Z+`",
            Note::Elpm => "ELPM, which the ATmega328P does not have",
            Note::Exchange => "XCH, LAS, LAC or LAT, which only AVRxm cores have",
            Note::SpmZ => "SPM Z+, which only AVRxm and AVRxt cores have",
            Note::Eijmp => "EIJMP, which the ATmega328P does not have",
            Note::Eicall => "EICALL, which the ATmega328P does not have",
            Note::Des => "DES, which only AVRxm cores have",
        }
    }
}

impl Op {
    /// How many words it takes in flash: 2 for LDS, STS, JMP and CALL.
    #[inline]
    pub(crate) fn words(self) -> u32 {
        match self {
            Op::Lds(..) | Op::Sts(..) | Op::Jmp(_) | Op::Call(_) => 2,
            _ => 1,
        }
    }

    /// Whether it reads and writes only r0 to r31 and the flags H to C and T of SREG, and
    /// the next instruction is the one after it, or after the one it skips.
    pub(crate) fn only_registers(self) -> bool {
        use Op::*;
        matches!(
            self,
            Add(..)
                | Adc(..)
                | Sub(..)
                | Sbc(..)
                | And(..)
                | Or(..)
                | Eor(..)
                | Mov(..)
                | Cp(..)
                | Cpc(..)
                | Cpse(..)
                | Movw(..)
                | Subi(..)
                | Sbci(..)
                | Andi(..)
                | Ori(..)
                | Cpi(..)
                | Ldi(..)
                | Adiw(..)
                | Sbiw(..)
                | Com(_)
                | Neg(_)
                | Swap(_)
                | Inc(_)
                | Dec(_)
                | Asr(_)
                | Lsr(_)
                | Ror(_)
                | Bld(..)
                | Bst(..)
                | Sbrc(..)
                | Sbrs(..)
                | Nop
        )
    }
}

/// Bits `hi..=lo` of `w`.
fn bits(w: u16, hi: u32, lo: u32) -> u16 {
    (w >> lo) & ((1 << (hi - lo + 1)) - 1)
}

/// The 5-bit Rd field (bits 8..4).
fn d5(w: u16) -> u8 {
    bits(w, 8, 4) as u8
}

/// The 5-bit Rr field (bit 9 and bits 3..0).
fn r5(w: u16) -> u8 {
    (bits(w, 9, 9) << 4 | bits(w, 3, 0)) as u8
}

/// The 4-bit Rd of the immediate instructions (bits 7..4), r16–r31.
fn d4(w: u16) -> u8 {
    16 + bits(w, 7, 4) as u8
}

/// The 8-bit immediate K (bits 11..8 and 3..0).
fn k8(w: u16) -> u8 {
    (bits(w, 11, 8) << 4 | bits(w, 3, 0)) as u8
}

/// Sign-extends the low `n` bits of `v`.
fn signed(v: u16, n: u32) -> i16 {
    let shift = 16 - n;
    ((v << shift) as i16) >> shift
}

/// Decodes the word `w`, with `next` the word after it (for 2-word instructions), on a
/// chip that has the instructions of a `long` program counter or not.
pub(crate) fn decode(w: u16, next: u16, long: bool) -> Op {
    if w == 0xffff {
        return Op::Invalid(Note::Erased);
    }
    match w >> 12 {
        0x0 => decode_0(w),
        0x1 => {
            let (d, r) = (d5(w), r5(w));
            match bits(w, 11, 10) {
                0 => Op::Cpse(d, r),
                1 => Op::Cp(d, r),
                2 => Op::Sub(d, r),
                _ => Op::Adc(d, r),
            }
        }
        0x2 => {
            let (d, r) = (d5(w), r5(w));
            match bits(w, 11, 10) {
                0 => Op::And(d, r),
                1 => Op::Eor(d, r),
                2 => Op::Or(d, r),
                _ => Op::Mov(d, r),
            }
        }
        0x3 => Op::Cpi(d4(w), k8(w)),
        0x4 => Op::Sbci(d4(w), k8(w)),
        0x5 => Op::Subi(d4(w), k8(w)),
        0x6 => Op::Ori(d4(w), k8(w)),
        0x7 => Op::Andi(d4(w), k8(w)),
        0x8 | 0xa => {
            // 10q0 qqsd dddd yqqq: LDD/STD (q = 0 is LD/ST Y or Z).
            let q = (bits(w, 13, 13) << 5 | bits(w, 11, 10) << 3 | bits(w, 2, 0)) as u8;
            let ptr = if bits(w, 3, 3) == 1 { Ptr::Y } else { Ptr::Z };
            let d = d5(w);
            if bits(w, 9, 9) == 0 {
                Op::Ldd(d, ptr, q)
            } else {
                Op::Std(ptr, q, d)
            }
        }
        0x9 => decode_9(w, next, long),
        0xb => {
            let a = (bits(w, 10, 9) << 4 | bits(w, 3, 0)) as u8;
            if bits(w, 11, 11) == 0 {
                Op::In(d5(w), a)
            } else {
                Op::Out(a, d5(w))
            }
        }
        0xc => Op::Rjmp(signed(w, 12)),
        0xd => Op::Rcall(signed(w, 12)),
        0xe => Op::Ldi(d4(w), k8(w)),
        _ => {
            // 0xf: branches, BLD/BST, SBRC/SBRS.
            if bits(w, 11, 11) == 0 {
                let k = signed(bits(w, 9, 3), 7) as i8;
                let s = bits(w, 2, 0) as u8;
                if bits(w, 10, 10) == 0 {
                    Op::Brbs(s, k)
                } else {
                    Op::Brbc(s, k)
                }
            } else if bits(w, 3, 3) == 1 {
                Op::Invalid(Note::Unknown)
            } else {
                let (d, b) = (d5(w), bits(w, 2, 0) as u8);
                match bits(w, 10, 9) {
                    0 => Op::Bld(d, b),
                    1 => Op::Bst(d, b),
                    2 => Op::Sbrc(d, b),
                    _ => Op::Sbrs(d, b),
                }
            }
        }
    }
}

fn decode_0(w: u16) -> Op {
    match bits(w, 11, 10) {
        0 => match bits(w, 9, 8) {
            0 => {
                if w == 0 {
                    Op::Nop
                } else {
                    Op::Invalid(Note::Unknown)
                }
            }
            1 => Op::Movw(2 * bits(w, 7, 4) as u8, 2 * bits(w, 3, 0) as u8),
            2 => Op::Muls(16 + bits(w, 7, 4) as u8, 16 + bits(w, 3, 0) as u8),
            _ => {
                let (d, r) = (16 + bits(w, 6, 4) as u8, 16 + bits(w, 2, 0) as u8);
                match (bits(w, 7, 7), bits(w, 3, 3)) {
                    (0, 0) => Op::Mulsu(d, r),
                    (0, _) => Op::Fmul(d, r),
                    (_, 0) => Op::Fmuls(d, r),
                    _ => Op::Fmulsu(d, r),
                }
            }
        },
        1 => Op::Cpc(d5(w), r5(w)),
        2 => Op::Sbc(d5(w), r5(w)),
        _ => Op::Add(d5(w), r5(w)),
    }
}

/// LD with a post-increment or pre-decrement of the pointer it loads into is undefined.
fn load(d: u8, ptr: Ptr, mode: Mode) -> Op {
    let low = ptr.low() as u8;
    if mode != Mode::Plain && (d == low || d == low + 1) {
        return Op::Undefined(Note::LoadsItsPointer);
    }
    Op::Ld(d, ptr, mode)
}

/// ST of the pointer register it increments or decrements is undefined.
fn store(ptr: Ptr, mode: Mode, r: u8) -> Op {
    let low = ptr.low() as u8;
    if mode != Mode::Plain && (r == low || r == low + 1) {
        return Op::Undefined(Note::StoresItsPointer);
    }
    Op::St(ptr, mode, r)
}

fn decode_9(w: u16, next: u16, long: bool) -> Op {
    let d = d5(w);
    match bits(w, 11, 9) {
        // 1001 000d dddd xxxx: loads.
        0b000 => match bits(w, 3, 0) {
            0x0 => Op::Lds(d, next),
            0x1 => load(d, Ptr::Z, Mode::PostIncrement),
            0x2 => load(d, Ptr::Z, Mode::PreDecrement),
            0x4 => Op::Lpm(d, false),
            0x5 => {
                if d >= 30 {
                    Op::Undefined(Note::LpmIntoZ)
                } else {
                    Op::Lpm(d, true)
                }
            }
            0x7 if long && d >= 30 => Op::Undefined(Note::ElpmIntoZ),
            v @ (0x6 | 0x7) if long => Op::Elpm(d, v == 0x7),
            0x6 | 0x7 => Op::Invalid(Note::Elpm),
            0x9 => load(d, Ptr::Y, Mode::PostIncrement),
            0xa => load(d, Ptr::Y, Mode::PreDecrement),
            0xc => load(d, Ptr::X, Mode::Plain),
            0xd => load(d, Ptr::X, Mode::PostIncrement),
            0xe => load(d, Ptr::X, Mode::PreDecrement),
            0xf => Op::Pop(d),
            _ => Op::Invalid(Note::Unknown),
        },
        // 1001 001r rrrr xxxx: stores.
        0b001 => match bits(w, 3, 0) {
            0x0 => Op::Sts(next, d),
            0x1 => store(Ptr::Z, Mode::PostIncrement, d),
            0x2 => store(Ptr::Z, Mode::PreDecrement, d),
            0x4..=0x7 => Op::Invalid(Note::Exchange),
            0x9 => store(Ptr::Y, Mode::PostIncrement, d),
            0xa => store(Ptr::Y, Mode::PreDecrement, d),
            0xc => store(Ptr::X, Mode::Plain, d),
            0xd => store(Ptr::X, Mode::PostIncrement, d),
            0xe => store(Ptr::X, Mode::PreDecrement, d),
            0xf => Op::Push(d),
            _ => Op::Invalid(Note::Unknown),
        },
        // 1001 010x xxxx xxxx: one-operand and the rest.
        0b010 => decode_94(w, next, long),
        // 1001 011x: ADIW, SBIW.
        0b011 => {
            let d = 24 + 2 * bits(w, 5, 4) as u8;
            let k = (bits(w, 7, 6) << 4 | bits(w, 3, 0)) as u8;
            if bits(w, 8, 8) == 0 {
                Op::Adiw(d, k)
            } else {
                Op::Sbiw(d, k)
            }
        }
        // 1001 10xx AAAA Abbb: CBI, SBIC, SBI, SBIS.
        0b100 | 0b101 => {
            let a = bits(w, 7, 3) as u8;
            let b = bits(w, 2, 0) as u8;
            match bits(w, 9, 8) {
                0 => Op::Cbi(a, b),
                1 => Op::Sbic(a, b),
                2 => Op::Sbi(a, b),
                _ => Op::Sbis(a, b),
            }
        }
        // 1001 11rd dddd rrrr: MUL.
        _ => Op::Mul(d, r5(w)),
    }
}

fn decode_94(w: u16, next: u16, long: bool) -> Op {
    let d = d5(w);
    match bits(w, 3, 0) {
        0x0 => Op::Com(d),
        0x1 => Op::Neg(d),
        0x2 => Op::Swap(d),
        0x3 => Op::Inc(d),
        0x5 => Op::Asr(d),
        0x6 => Op::Lsr(d),
        0x7 => Op::Ror(d),
        0xa => Op::Dec(d),
        0x8 => match w {
            0x9508 => Op::Ret,
            0x9518 => Op::Reti,
            0x9588 => Op::Sleep,
            0x9598 => Op::Break,
            0x95a8 => Op::Wdr,
            0x95c8 => Op::Lpm(0, false),
            0x95d8 if long => Op::Elpm(0, false),
            0x95d8 => Op::Invalid(Note::Elpm),
            0x95e8 => Op::Spm,
            0x95f8 => Op::Invalid(Note::SpmZ),
            _ if bits(w, 8, 8) == 0 => {
                let s = bits(w, 6, 4) as u8;
                if bits(w, 7, 7) == 0 {
                    Op::Bset(s)
                } else {
                    Op::Bclr(s)
                }
            }
            _ => Op::Invalid(Note::Unknown),
        },
        0x9 => match w {
            0x9409 => Op::Ijmp,
            0x9509 => Op::Icall,
            0x9419 if long => Op::Eijmp,
            0x9519 if long => Op::Eicall,
            0x9419 => Op::Invalid(Note::Eijmp),
            0x9519 => Op::Invalid(Note::Eicall),
            _ => Op::Invalid(Note::Unknown),
        },
        0xb if bits(w, 8, 8) == 0 => Op::Invalid(Note::Des),
        0xc | 0xd => {
            let k = u32::from(bits(w, 8, 4) << 1 | bits(w, 0, 0)) << 16 | u32::from(next);
            Op::Jmp(k)
        }
        0xe | 0xf => {
            let k = u32::from(bits(w, 8, 4) << 1 | bits(w, 0, 0)) << 16 | u32::from(next);
            Op::Call(k)
        }
        _ => Op::Invalid(Note::Unknown),
    }
}
