//! Arithmetic and logic: every instruction against the AVR Instruction Set Manual
//! (DS40002198C), for every operand value. The expected flags are the manual's Boolean
//! formulas, written here as it prints them (Rd7 is bit 7 of Rd before the operation,
//! R7 bit 7 of the result).

mod common;

use common::*;
use simf_avr::Avr;

/// Bit `n` of `v`.
fn b(v: u32, n: u32) -> bool {
    v >> n & 1 == 1
}

/// SREG from its flags (I and T clear).
fn sreg(h: bool, s: bool, v: bool, n: bool, z: bool, c: bool) -> u8 {
    u8::from(h) << H
        | u8::from(s) << S
        | u8::from(v) << V
        | u8::from(n) << N
        | u8::from(z) << Z
        | u8::from(c) << C
}

/// Executes the single instruction `op` (at address 0) with these registers and SREG,
/// and returns the processor after it.
fn exec(avr: &mut Avr, regs: &[(usize, u8)], sreg_in: u8) {
    avr.set_pc(0);
    avr.set_sreg(sreg_in);
    for &(r, v) in regs {
        avr.set_register(r, v);
    }
    avr.step().unwrap();
}

/// The flags an addition gives, with the manual's formulas for ADD and ADC.
fn add_flags(rd: u32, rr: u32, r: u32) -> u8 {
    let h = b(rd, 3) & b(rr, 3) | b(rr, 3) & !b(r, 3) | !b(r, 3) & b(rd, 3);
    let v = b(rd, 7) & b(rr, 7) & !b(r, 7) | !b(rd, 7) & !b(rr, 7) & b(r, 7);
    let n = b(r, 7);
    let c = b(rd, 7) & b(rr, 7) | b(rr, 7) & !b(r, 7) | !b(r, 7) & b(rd, 7);
    sreg(h, n ^ v, v, n, r & 0xff == 0, c)
}

/// The flags a subtraction gives (SUB, SUBI, CP, CPI; and SBC, SBCI, CPC with `z_in`
/// for "Z unchanged when the result is zero").
fn sub_flags(rd: u32, rr: u32, r: u32, z_in: Option<bool>) -> u8 {
    let h = !b(rd, 3) & b(rr, 3) | b(rr, 3) & b(r, 3) | b(r, 3) & !b(rd, 3);
    let v = b(rd, 7) & !b(rr, 7) & !b(r, 7) | !b(rd, 7) & b(rr, 7) & b(r, 7);
    let n = b(r, 7);
    let c = !b(rd, 7) & b(rr, 7) | b(rr, 7) & b(r, 7) | b(r, 7) & !b(rd, 7);
    let zero = r & 0xff == 0;
    let z = match z_in {
        Some(old) => zero & old,
        None => zero,
    };
    sreg(h, n ^ v, v, n, z, c)
}

/// The flags of AND, OR, EOR, ANDI, ORI: V cleared, H, C, T and I unchanged.
fn logic_flags(r: u32, sreg_in: u8) -> u8 {
    let n = b(r, 7);
    sreg_in & (1 << H | 1 << C | KEPT) | sreg(false, n, false, n, r & 0xff == 0, false)
}

/// I and T, which no arithmetic or logic instruction changes: the tests set them, to see
/// that they are kept.
const KEPT: u8 = 1 << I | 1 << T;

#[test]
fn add_and_adc_match_the_manual_for_every_operand() {
    let mut avr = avr(&[add(16, 17), adc(16, 17)]);
    for rd in 0..256u32 {
        for rr in 0..256u32 {
            // ADD.
            exec(&mut avr, &[(16, rd as u8), (17, rr as u8)], KEPT);
            let r = (rd + rr) & 0xff;
            assert_eq!(avr.register(16), r as u8, "ADD {rd} {rr}");
            assert_eq!(avr.sreg(), KEPT | add_flags(rd, rr, r), "ADD {rd} {rr}");
            // ADC with the carry set (at address 1).
            avr.set_pc(1);
            avr.set_sreg(KEPT | 1 << C);
            avr.set_register(16, rd as u8);
            avr.set_register(17, rr as u8);
            avr.step().unwrap();
            let r = (rd + rr + 1) & 0xff;
            assert_eq!(avr.register(16), r as u8, "ADC {rd} {rr}");
            assert_eq!(avr.sreg(), KEPT | add_flags(rd, rr, r), "ADC {rd} {rr}");
        }
    }
}

#[test]
fn sub_sbc_cp_cpc_match_the_manual_for_every_operand() {
    for (name, op, carry, keeps_z, stores) in [
        ("SUB", sub(16, 17), false, false, true),
        ("SBC", sbc(16, 17), true, true, true),
        ("CP", cp(16, 17), false, false, false),
        ("CPC", cpc(16, 17), true, true, false),
    ] {
        let mut avr = avr(&[op]);
        for rd in 0..256u32 {
            for rr in 0..256u32 {
                for (c_in, z_in) in [(false, false), (true, true), (true, false), (false, true)] {
                    if !carry && c_in {
                        continue;
                    }
                    let s_in = KEPT | u8::from(c_in) << C | u8::from(z_in) << Z;
                    exec(&mut avr, &[(16, rd as u8), (17, rr as u8)], s_in);
                    let r = rd.wrapping_sub(rr).wrapping_sub(u32::from(carry && c_in)) & 0xff;
                    let expected = KEPT | sub_flags(rd, rr, r, keeps_z.then_some(z_in));
                    assert_eq!(avr.sreg(), expected, "{name} {rd} {rr} C{c_in} Z{z_in}");
                    let kept = if stores { r as u8 } else { rd as u8 };
                    assert_eq!(avr.register(16), kept, "{name} {rd} {rr}");
                }
            }
        }
    }
}

#[test]
fn immediates_match_the_manual_for_every_operand() {
    for k in 0..256u32 {
        let mut avr = avr(&[
            subi(20, k as u8),
            sbci(20, k as u8),
            cpi(20, k as u8),
            andi(20, k as u8),
            ori(20, k as u8),
            ldi(20, k as u8),
        ]);
        for rd in 0..256u32 {
            let run = |avr: &mut Avr, at: u16, s_in: u8| {
                avr.set_pc(at);
                avr.set_sreg(s_in);
                avr.set_register(20, rd as u8);
                avr.step().unwrap();
            };
            run(&mut avr, 0, KEPT);
            let r = rd.wrapping_sub(k) & 0xff;
            assert_eq!(
                (avr.register(20), avr.sreg()),
                (r as u8, KEPT | sub_flags(rd, k, r, None)),
                "SUBI {rd} {k}"
            );
            for (c_in, z_in) in [(false, false), (true, false), (false, true), (true, true)] {
                run(
                    &mut avr,
                    1,
                    KEPT | u8::from(c_in) << C | u8::from(z_in) << Z,
                );
                let r = rd.wrapping_sub(k).wrapping_sub(u32::from(c_in)) & 0xff;
                assert_eq!(
                    (avr.register(20), avr.sreg()),
                    (r as u8, KEPT | sub_flags(rd, k, r, Some(z_in))),
                    "SBCI {rd} {k} C{c_in} Z{z_in}"
                );
            }
            run(&mut avr, 2, KEPT);
            let r = rd.wrapping_sub(k) & 0xff;
            assert_eq!(
                (avr.register(20), avr.sreg()),
                (rd as u8, KEPT | sub_flags(rd, k, r, None)),
                "CPI {rd} {k}"
            );
            let s_in = KEPT | 1 << H | 1 << C;
            run(&mut avr, 3, s_in);
            assert_eq!(
                (avr.register(20), avr.sreg()),
                ((rd & k) as u8, logic_flags(rd & k, s_in)),
                "ANDI {rd} {k}"
            );
            run(&mut avr, 4, KEPT);
            assert_eq!(
                (avr.register(20), avr.sreg()),
                ((rd | k) as u8, logic_flags(rd | k, KEPT)),
                "ORI {rd} {k}"
            );
            run(&mut avr, 5, 0xff);
            assert_eq!((avr.register(20), avr.sreg()), (k as u8, 0xff), "LDI {k}");
        }
    }
}

#[test]
fn and_or_eor_mov_match_the_manual_for_every_operand() {
    let mut avr = avr(&[and(16, 17), or(16, 17), eor(16, 17), mov(16, 17)]);
    for rd in 0..256u32 {
        for rr in 0..256u32 {
            for (at, name, r) in [(0, "AND", rd & rr), (1, "OR", rd | rr), (2, "EOR", rd ^ rr)] {
                for s_in in [0, KEPT | 1 << H | 1 << C] {
                    avr.set_pc(at);
                    avr.set_sreg(s_in);
                    avr.set_register(16, rd as u8);
                    avr.set_register(17, rr as u8);
                    avr.step().unwrap();
                    assert_eq!(
                        (avr.register(16), avr.sreg()),
                        (r as u8, logic_flags(r, s_in)),
                        "{name} {rd} {rr}"
                    );
                }
            }
            avr.set_pc(3);
            avr.set_sreg(0x5a);
            avr.set_register(16, rd as u8);
            avr.set_register(17, rr as u8);
            avr.step().unwrap();
            assert_eq!((avr.register(16), avr.sreg()), (rr as u8, 0x5a), "MOV");
        }
    }
}

#[test]
fn the_one_operand_instructions_match_the_manual() {
    let mut avr = avr(&[
        com(20),
        neg(20),
        inc(20),
        dec(20),
        asr(20),
        lsr(20),
        ror(20),
        swap(20),
    ]);
    for rd in 0..256u32 {
        for c_in in [false, true] {
            // All other flags start set, to show which are kept.
            let s_in = 0b0111_1110 | u8::from(c_in);
            let run = |avr: &mut Avr, at: u16| {
                avr.set_pc(at);
                avr.set_sreg(s_in);
                avr.set_register(20, rd as u8);
                avr.step().unwrap();
                (avr.register(20), avr.sreg())
            };
            let keep = |mask: u8| s_in & mask;
            // COM: C = 1, V = 0, H unchanged.
            let r = !rd & 0xff;
            let n = b(r, 7);
            assert_eq!(
                run(&mut avr, 0),
                (
                    r as u8,
                    keep(1 << H | 1 << T) | sreg(false, n, false, n, r == 0, true)
                ),
                "COM {rd}"
            );
            // NEG: H = R3 | Rd3; V = R is 0x80; C = R is not 0.
            let r = 0u32.wrapping_sub(rd) & 0xff;
            let (n, v) = (b(r, 7), r == 0x80);
            assert_eq!(
                run(&mut avr, 1),
                (
                    r as u8,
                    keep(1 << T) | sreg(b(r, 3) | b(rd, 3), n ^ v, v, n, r == 0, r != 0)
                ),
                "NEG {rd}"
            );
            // INC: V = R is 0x80; H and C unchanged.
            let r = (rd + 1) & 0xff;
            let (n, v) = (b(r, 7), r == 0x80);
            assert_eq!(
                run(&mut avr, 2),
                (
                    r as u8,
                    keep(1 << H | 1 << T | 1 << C) | sreg(false, n ^ v, v, n, r == 0, false)
                ),
                "INC {rd}"
            );
            // DEC: V = R is 0x7f.
            let r = rd.wrapping_sub(1) & 0xff;
            let (n, v) = (b(r, 7), r == 0x7f);
            assert_eq!(
                run(&mut avr, 3),
                (
                    r as u8,
                    keep(1 << H | 1 << T | 1 << C) | sreg(false, n ^ v, v, n, r == 0, false)
                ),
                "DEC {rd}"
            );
            // ASR, LSR, ROR: C = Rd0, V = N ^ C, H unchanged.
            let shifts = [
                (4, "ASR", rd >> 1 | rd & 0x80),
                (5, "LSR", rd >> 1),
                (6, "ROR", rd >> 1 | u32::from(c_in) << 7),
            ];
            for (at, name, r) in shifts {
                let (n, c) = (b(r, 7), b(rd, 0));
                let v = n ^ c;
                assert_eq!(
                    run(&mut avr, at),
                    (
                        r as u8,
                        keep(1 << H | 1 << T) | sreg(false, n ^ v, v, n, r == 0, c)
                    ),
                    "{name} {rd} C{c_in}"
                );
            }
            // SWAP: no flags.
            let r = (rd << 4 | rd >> 4) & 0xff;
            assert_eq!(run(&mut avr, 7), (r as u8, s_in), "SWAP {rd}");
        }
    }
}

#[test]
fn adiw_and_sbiw_match_the_manual_for_every_word() {
    let mut avr = avr(&[
        adiw(24, 0),
        adiw(26, 1),
        adiw(30, 63),
        sbiw(24, 0),
        sbiw(28, 1),
        sbiw(30, 63),
    ]);
    let cases = [
        (0, 24, 0u32, true),
        (1, 26, 1, true),
        (2, 30, 63, true),
        (3, 24, 0, false),
        (4, 28, 1, false),
        (5, 30, 63, false),
    ];
    for w in 0..0x1_0000u32 {
        for &(at, d, k, add) in &cases {
            avr.set_pc(at);
            avr.set_sreg(1 << H | 1 << T);
            avr.set_register(d, w as u8);
            avr.set_register(d + 1, (w >> 8) as u8);
            avr.step().unwrap();
            let r = if add { w + k } else { w.wrapping_sub(k) } & 0xffff;
            let rdh7 = b(w, 15);
            let r15 = b(r, 15);
            let (v, c) = if add {
                (!rdh7 & r15, !r15 & rdh7)
            } else {
                (rdh7 & !r15, r15 & !rdh7)
            };
            let n = r15;
            let expected = 1 << H | 1 << T | sreg(false, n ^ v, v, n, r == 0, c);
            let got = u32::from(avr.register(d)) | u32::from(avr.register(d + 1)) << 8;
            assert_eq!(
                (got, avr.sreg()),
                (r, expected),
                "{} {w} {k}",
                if add { "ADIW" } else { "SBIW" }
            );
        }
    }
}

#[test]
fn the_multiplications_match_the_manual_for_every_operand() {
    let mut avr = avr(&[
        mul(16, 17),
        muls(16, 17),
        mulsu(16, 17),
        fmul(16, 17),
        fmuls(16, 17),
        fmulsu(16, 17),
    ]);
    for a in 0..256u32 {
        for bb in 0..256u32 {
            let (ua, ub) = (a, bb);
            let (sa, sb) = (i32::from(a as u8 as i8), i32::from(bb as u8 as i8));
            let products = [
                (0, "MUL", (ua * ub) as i32, false),
                (1, "MULS", sa * sb, false),
                (2, "MULSU", sa * ub as i32, false),
                (3, "FMUL", (ua * ub) as i32, true),
                (4, "FMULS", sa * sb, true),
                (5, "FMULSU", sa * ub as i32, true),
            ];
            for (at, name, p, fractional) in products {
                avr.set_pc(at);
                avr.set_sreg(0b0111_1100);
                avr.set_register(16, a as u8);
                avr.set_register(17, bb as u8);
                let start = avr.cycle();
                avr.step().unwrap();
                let p = p as u32 & 0xffff;
                // MUL: C = R15. FMUL: C = bit 15 before the shift, and the result shifted.
                let (r, c) = if fractional {
                    ((p << 1) & 0xffff, b(p, 15))
                } else {
                    (p, b(p, 15))
                };
                let expected =
                    0b0111_1100 & !(1 << Z | 1 << C) | u8::from(r == 0) << Z | u8::from(c);
                let got = u32::from(avr.register(0)) | u32::from(avr.register(1)) << 8;
                assert_eq!((got, avr.sreg()), (r, expected), "{name} {a} {bb}");
                assert_eq!(avr.cycle() - start, 2, "{name}: 2 cycles");
            }
        }
    }
}

#[test]
fn movw_bld_bst_and_the_flag_instructions() {
    let mut avr = avr(&[movw(2, 30), bst(5, 3), bld(6, 7), bst(5, 4), bld(6, 7)]);
    avr.set_register(30, 0x34);
    avr.set_register(31, 0x12);
    avr.set_register(5, 0b0000_1000);
    avr.set_register(6, 0);
    avr.step().unwrap();
    assert_eq!((avr.register(2), avr.register(3)), (0x34, 0x12));
    avr.step().unwrap();
    assert!(avr.sreg() & 1 << T != 0, "BST copies bit 3 into T");
    avr.step().unwrap();
    assert_eq!(avr.register(6), 0x80, "BLD sets bit 7 from T");
    avr.step().unwrap();
    assert!(avr.sreg() & 1 << T == 0, "BST copies bit 4 (clear) into T");
    avr.step().unwrap();
    assert_eq!(avr.register(6), 0, "BLD clears bit 7");

    for s in 0..8u8 {
        let mut avr = common::avr(&[bset(s), bclr(s)]);
        avr.step().unwrap();
        assert_eq!(avr.sreg(), 1 << s, "BSET {s}");
        avr.step().unwrap();
        assert_eq!(avr.sreg(), 0, "BCLR {s}");
    }
}
