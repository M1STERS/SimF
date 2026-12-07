//! A small AVR assembler for the tests: one function per instruction, returning its
//! words, from the encodings of the AVR Instruction Set Manual (DS40002198C). The tests
//! build programs with it, so they need no toolchain.

#![allow(dead_code)]

use simf_avr::{Avr, Program};

pub mod circuit;
pub mod timing;

/// Rd (0..31) in bits 8..4 and Rr (0..31) in bits 9 and 3..0.
fn two(base: u16, d: u8, r: u8) -> u16 {
    base | u16::from(d & 0x1f) << 4 | u16::from(r & 0x10) << 5 | u16::from(r & 0x0f)
}

/// Rd (16..31) in bits 7..4 and K in bits 11..8 and 3..0.
fn imm(base: u16, d: u8, k: u8) -> u16 {
    assert!(
        (16..32).contains(&d),
        "r{d}: the immediate forms take r16..r31"
    );
    base | u16::from(k & 0xf0) << 4 | u16::from(d - 16) << 4 | u16::from(k & 0x0f)
}

/// Rd (0..31) in bits 8..4.
fn one(base: u16, d: u8) -> u16 {
    base | u16::from(d & 0x1f) << 4
}

pub fn add(d: u8, r: u8) -> u16 {
    two(0x0c00, d, r)
}
pub fn adc(d: u8, r: u8) -> u16 {
    two(0x1c00, d, r)
}
pub fn sub(d: u8, r: u8) -> u16 {
    two(0x1800, d, r)
}
pub fn sbc(d: u8, r: u8) -> u16 {
    two(0x0800, d, r)
}
pub fn and(d: u8, r: u8) -> u16 {
    two(0x2000, d, r)
}
pub fn or(d: u8, r: u8) -> u16 {
    two(0x2800, d, r)
}
pub fn eor(d: u8, r: u8) -> u16 {
    two(0x2400, d, r)
}
pub fn mov(d: u8, r: u8) -> u16 {
    two(0x2c00, d, r)
}
pub fn cp(d: u8, r: u8) -> u16 {
    two(0x1400, d, r)
}
pub fn cpc(d: u8, r: u8) -> u16 {
    two(0x0400, d, r)
}
pub fn cpse(d: u8, r: u8) -> u16 {
    two(0x1000, d, r)
}
pub fn mul(d: u8, r: u8) -> u16 {
    two(0x9c00, d, r)
}
pub fn muls(d: u8, r: u8) -> u16 {
    assert!((16..32).contains(&d) && (16..32).contains(&r));
    0x0200 | u16::from(d - 16) << 4 | u16::from(r - 16)
}
fn mul_small(base: u16, d: u8, r: u8) -> u16 {
    assert!((16..24).contains(&d) && (16..24).contains(&r));
    base | u16::from(d - 16) << 4 | u16::from(r - 16)
}
pub fn mulsu(d: u8, r: u8) -> u16 {
    mul_small(0x0300, d, r)
}
pub fn fmul(d: u8, r: u8) -> u16 {
    mul_small(0x0308, d, r)
}
pub fn fmuls(d: u8, r: u8) -> u16 {
    mul_small(0x0380, d, r)
}
pub fn fmulsu(d: u8, r: u8) -> u16 {
    mul_small(0x0388, d, r)
}
pub fn movw(d: u8, r: u8) -> u16 {
    assert!(d.is_multiple_of(2) && r.is_multiple_of(2));
    0x0100 | u16::from(d / 2) << 4 | u16::from(r / 2)
}
pub fn subi(d: u8, k: u8) -> u16 {
    imm(0x5000, d, k)
}
pub fn sbci(d: u8, k: u8) -> u16 {
    imm(0x4000, d, k)
}
pub fn andi(d: u8, k: u8) -> u16 {
    imm(0x7000, d, k)
}
pub fn ori(d: u8, k: u8) -> u16 {
    imm(0x6000, d, k)
}
pub fn cpi(d: u8, k: u8) -> u16 {
    imm(0x3000, d, k)
}
pub fn ldi(d: u8, k: u8) -> u16 {
    imm(0xe000, d, k)
}
fn word_imm(base: u16, d: u8, k: u8) -> u16 {
    assert!(matches!(d, 24 | 26 | 28 | 30) && k < 64);
    base | u16::from(k & 0x30) << 2 | u16::from((d - 24) / 2) << 4 | u16::from(k & 0x0f)
}
pub fn adiw(d: u8, k: u8) -> u16 {
    word_imm(0x9600, d, k)
}
pub fn sbiw(d: u8, k: u8) -> u16 {
    word_imm(0x9700, d, k)
}
pub fn com(d: u8) -> u16 {
    one(0x9400, d)
}
pub fn neg(d: u8) -> u16 {
    one(0x9401, d)
}
pub fn swap(d: u8) -> u16 {
    one(0x9402, d)
}
pub fn inc(d: u8) -> u16 {
    one(0x9403, d)
}
pub fn asr(d: u8) -> u16 {
    one(0x9405, d)
}
pub fn lsr(d: u8) -> u16 {
    one(0x9406, d)
}
pub fn ror(d: u8) -> u16 {
    one(0x9407, d)
}
pub fn dec(d: u8) -> u16 {
    one(0x940a, d)
}
pub fn push(r: u8) -> u16 {
    one(0x920f, r)
}
pub fn pop(d: u8) -> u16 {
    one(0x900f, d)
}
pub fn bld(d: u8, b: u8) -> u16 {
    one(0xf800, d) | u16::from(b & 7)
}
pub fn bst(d: u8, b: u8) -> u16 {
    one(0xfa00, d) | u16::from(b & 7)
}
pub fn sbrc(r: u8, b: u8) -> u16 {
    one(0xfc00, r) | u16::from(b & 7)
}
pub fn sbrs(r: u8, b: u8) -> u16 {
    one(0xfe00, r) | u16::from(b & 7)
}
pub fn bset(s: u8) -> u16 {
    0x9408 | u16::from(s & 7) << 4
}
pub fn bclr(s: u8) -> u16 {
    0x9488 | u16::from(s & 7) << 4
}
pub fn sei() -> u16 {
    bset(7)
}
pub fn cli() -> u16 {
    bclr(7)
}
fn io(base: u16, reg: u8, a: u8) -> u16 {
    assert!(a < 64);
    base | u16::from(a & 0x30) << 5 | u16::from(reg & 0x1f) << 4 | u16::from(a & 0x0f)
}
pub fn in_(d: u8, a: u8) -> u16 {
    io(0xb000, d, a)
}
pub fn out(a: u8, r: u8) -> u16 {
    io(0xb800, r, a)
}
fn bit_io(base: u16, a: u8, b: u8) -> u16 {
    assert!(a < 32 && b < 8);
    base | u16::from(a) << 3 | u16::from(b)
}
pub fn cbi(a: u8, b: u8) -> u16 {
    bit_io(0x9800, a, b)
}
pub fn sbic(a: u8, b: u8) -> u16 {
    bit_io(0x9900, a, b)
}
pub fn sbi(a: u8, b: u8) -> u16 {
    bit_io(0x9a00, a, b)
}
pub fn sbis(a: u8, b: u8) -> u16 {
    bit_io(0x9b00, a, b)
}
/// RJMP by `k` words (−2048..2047), from the next instruction.
pub fn rjmp(k: i16) -> u16 {
    0xc000 | (k as u16 & 0x0fff)
}
pub fn rcall(k: i16) -> u16 {
    0xd000 | (k as u16 & 0x0fff)
}
fn long(base: u16, k: u32) -> [u16; 2] {
    let high = (k >> 16) as u16;
    [base | (high & 0x3e) << 3 | (high & 1), k as u16]
}
/// JMP to word address `k`.
pub fn jmp(k: u32) -> [u16; 2] {
    long(0x940c, k)
}
pub fn call(k: u32) -> [u16; 2] {
    long(0x940e, k)
}
pub fn ijmp() -> u16 {
    0x9409
}
pub fn icall() -> u16 {
    0x9509
}
pub fn ret() -> u16 {
    0x9508
}
pub fn reti() -> u16 {
    0x9518
}
/// BRBS s by `k` words (−64..63).
pub fn brbs(s: u8, k: i8) -> u16 {
    0xf000 | (k as u16 & 0x7f) << 3 | u16::from(s & 7)
}
pub fn brbc(s: u8, k: i8) -> u16 {
    0xf400 | (k as u16 & 0x7f) << 3 | u16::from(s & 7)
}
pub fn breq(k: i8) -> u16 {
    brbs(1, k)
}
pub fn brne(k: i8) -> u16 {
    brbc(1, k)
}

/// The pointer registers.
#[derive(Clone, Copy)]
pub enum P {
    X,
    Y,
    Z,
}

/// How a load or store moves its pointer.
#[derive(Clone, Copy)]
pub enum M {
    Plain,
    Inc,
    Dec,
}

fn ptr_bits(p: P, m: M) -> u16 {
    match (p, m) {
        (P::X, M::Plain) => 0xc,
        (P::X, M::Inc) => 0xd,
        (P::X, M::Dec) => 0xe,
        (P::Y, M::Plain) => 0x8,
        (P::Y, M::Inc) => 0x9,
        (P::Y, M::Dec) => 0xa,
        (P::Z, M::Plain) => 0x0,
        (P::Z, M::Inc) => 0x1,
        (P::Z, M::Dec) => 0x2,
    }
}

/// LD Rd, (X | Y | Z) with the pointer mode.
pub fn ld(d: u8, p: P, m: M) -> u16 {
    let base = match (p, m) {
        // LD Y and LD Z are LDD with q = 0.
        (P::Y | P::Z, M::Plain) => 0x8000,
        _ => 0x9000,
    };
    one(base, d) | ptr_bits(p, m)
}
pub fn st(p: P, m: M, r: u8) -> u16 {
    let base = match (p, m) {
        (P::Y | P::Z, M::Plain) => 0x8200,
        _ => 0x9200,
    };
    one(base, r) | ptr_bits(p, m)
}
fn displaced(base: u16, reg: u8, p: P, q: u8) -> u16 {
    assert!(q < 64);
    let y = match p {
        P::Y => 0x8,
        P::Z => 0,
        P::X => panic!("LDD and STD take Y or Z"),
    };
    base | u16::from(q & 0x20) << 8
        | u16::from(q & 0x18) << 7
        | u16::from(reg & 0x1f) << 4
        | y
        | u16::from(q & 7)
}
pub fn ldd(d: u8, p: P, q: u8) -> u16 {
    displaced(0x8000, d, p, q)
}
pub fn std(p: P, q: u8, r: u8) -> u16 {
    displaced(0x8200, r, p, q)
}
pub fn lds(d: u8, k: u16) -> [u16; 2] {
    [one(0x9000, d), k]
}
pub fn sts(k: u16, r: u8) -> [u16; 2] {
    [one(0x9200, r), k]
}
/// LPM r0, Z.
pub fn lpm() -> u16 {
    0x95c8
}
pub fn lpm_z(d: u8, increment: bool) -> u16 {
    one(0x9004, d) | u16::from(increment)
}
pub fn spm() -> u16 {
    0x95e8
}
pub fn nop() -> u16 {
    0
}
pub fn sleep() -> u16 {
    0x9588
}
pub fn wdr() -> u16 {
    0x95a8
}
pub fn brk() -> u16 {
    0x9598
}

/// A program from instructions given as words or word pairs.
pub fn program(parts: &[&[u16]]) -> Program {
    let words: Vec<u16> = parts.iter().flat_map(|p| p.iter().copied()).collect();
    Program::from_words(&words)
}

/// A processor running `words` from address 0.
pub fn avr(words: &[u16]) -> Avr {
    Avr::new(&Program::from_words(words))
}

/// A processor with `main` from word 0x40, where it starts, and each (vector, handler)
/// at word 2·vector; NOPs everywhere else.
pub fn with_vectors(main: &[u16], handlers: &[(usize, &[u16])]) -> Avr {
    let mut words = vec![nop(); 0x100];
    for (k, &w) in main.iter().enumerate() {
        words[0x40 + k] = w;
    }
    for &(vector, handler) in handlers {
        for (k, &w) in handler.iter().enumerate() {
            words[2 * vector + k] = w;
        }
    }
    let mut avr = Avr::new(&Program::from_words(&words));
    avr.set_pc(0x40);
    avr
}

/// SREG bits.
pub const C: u8 = 0;
pub const Z: u8 = 1;
pub const N: u8 = 2;
pub const V: u8 = 3;
pub const S: u8 = 4;
pub const H: u8 = 5;
pub const T: u8 = 6;
pub const I: u8 = 7;
