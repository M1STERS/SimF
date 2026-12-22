//! RV32I and M: every computational instruction, branch and jump, with the edge cases
//! the Unprivileged ISA specifies (§2.4–2.5 of RV32I; chapter "M" for multiplication and
//! division, including its table of division by zero and overflow).

mod common;

use common::asm::*;
use common::{Prog, exec, li, machine, run, run_all};
use simf_riscv::{Exception, StepKind};

/// Runs `rd = op(a, b)` with a in x5, b in x6, result in x7.
fn rr(op: fn(u32, u32, u32) -> u32, a: u32, b: u32) -> u32 {
    let mut words = Vec::new();
    words.extend(li(5, a));
    words.extend(li(6, b));
    words.push(op(7, 5, 6));
    exec(&words).x(7)
}

/// Runs `x7 = op(x5 = a, imm)`.
fn ri(op: fn(u32, u32, i32) -> u32, a: u32, imm: i32) -> u32 {
    let mut words = Vec::new();
    words.extend(li(5, a));
    words.push(op(7, 5, imm));
    exec(&words).x(7)
}

/// Runs `x7 = shift(x5 = a, shamt)`.
fn sh(op: fn(u32, u32, u32) -> u32, a: u32, shamt: u32) -> u32 {
    let mut words = Vec::new();
    words.extend(li(5, a));
    words.push(op(7, 5, shamt));
    exec(&words).x(7)
}

#[test]
fn lui_and_auipc_place_the_upper_immediate() {
    let h = exec(&[
        lui(5, 0xdead_b000),
        NOP,
        auipc(6, 0x0000_3000),
        auipc(7, 0xffff_f000),
    ]);
    assert_eq!(h.x(5), 0xdead_b000);
    // auipc at 8 and 12.
    assert_eq!(h.x(6), 0x3008);
    assert_eq!(h.x(7), 0xffff_f00c);
}

#[test]
fn li_helper_loads_any_value() {
    for v in [
        0,
        1,
        0x7ff,
        0x800,
        0xfff,
        0x8000_0000,
        0xffff_ffff,
        0x1234_5678,
        0x8000_0800,
    ] {
        assert_eq!(exec(&li(9, v)).x(9), v, "0x{v:x}");
    }
}

#[test]
fn register_register_arithmetic_and_logic() {
    assert_eq!(rr(add, 0xffff_ffff, 2), 1);
    assert_eq!(rr(add, 0x7fff_ffff, 1), 0x8000_0000);
    assert_eq!(rr(sub, 1, 2), 0xffff_ffff);
    assert_eq!(rr(sub, 0x8000_0000, 1), 0x7fff_ffff);
    assert_eq!(rr(xor, 0xf0f0_f0f0, 0xff00_ff00), 0x0ff0_0ff0);
    assert_eq!(rr(or, 0xf0f0_0000, 0x0000_0f0f), 0xf0f0_0f0f);
    assert_eq!(rr(and, 0xf0f0_f0f0, 0xff00_ff00), 0xf000_f000);
    assert_eq!(rr(slt, 0xffff_ffff, 0), 1);
    assert_eq!(rr(slt, 0, 0xffff_ffff), 0);
    assert_eq!(rr(slt, 3, 3), 0);
    assert_eq!(rr(sltu, 0xffff_ffff, 0), 0);
    assert_eq!(rr(sltu, 0, 0xffff_ffff), 1);
}

#[test]
fn register_shifts_use_the_low_five_bits_of_rs2() {
    assert_eq!(rr(sll, 1, 31), 0x8000_0000);
    assert_eq!(rr(sll, 1, 32), 1);
    assert_eq!(rr(sll, 1, 0xffff_ffe1), 2);
    assert_eq!(rr(srl, 0x8000_0000, 31), 1);
    assert_eq!(rr(srl, 0x8000_0000, 63), 1);
    assert_eq!(rr(sra, 0x8000_0000, 31), 0xffff_ffff);
    assert_eq!(rr(sra, 0x8000_0000, 4), 0xf800_0000);
    assert_eq!(rr(sra, 0x4000_0000, 30), 1);
}

#[test]
fn immediates_are_sign_extended() {
    assert_eq!(ri(addi, 5, -6), 0xffff_ffff);
    assert_eq!(ri(addi, 0, 2047), 2047);
    assert_eq!(ri(addi, 0, -2048), 0xffff_f800);
    assert_eq!(ri(slti, 0, -1), 0);
    assert_eq!(ri(slti, 0xffff_fffe, -1), 1);
    // sltiu compares with the sign-extended immediate as unsigned: -1 is 0xffffffff.
    assert_eq!(ri(sltiu, 5, -1), 1);
    assert_eq!(ri(sltiu, 0xffff_ffff, -1), 0);
    assert_eq!(ri(sltiu, 0, 1), 1); // seqz
    assert_eq!(ri(xori, 0x1234_5678, -1), !0x1234_5678); // not
    assert_eq!(ri(ori, 0, -2048), 0xffff_f800);
    assert_eq!(ri(andi, 0xffff_ffff, 0x7ff), 0x7ff);
    assert_eq!(ri(andi, 0x1234_5678, -16), 0x1234_5670);
}

#[test]
fn immediate_shifts_by_0_to_31() {
    assert_eq!(sh(slli, 0x8000_0001, 0), 0x8000_0001);
    assert_eq!(sh(slli, 1, 31), 0x8000_0000);
    assert_eq!(sh(srli, 0x8000_0000, 31), 1);
    assert_eq!(sh(srai, 0x8000_0000, 31), 0xffff_ffff);
    assert_eq!(sh(srai, 0x7fff_ffff, 31), 0);
}

#[test]
fn immediate_shifts_with_a_bad_funct7_or_shamt_5_are_illegal() {
    // shamt[5] = 1 is reserved on RV32 (§2.4), as is any other funct7.
    for bad in [
        slli(7, 5, 32),
        srli(7, 5, 32),
        srai(7, 5, 32),
        slli(7, 5, 0) | 0x4000_0000,
    ] {
        let (mut h, mut bus) = machine(&Prog::new().i(bad));
        let step = h.step(&mut bus).unwrap();
        assert_eq!(
            step.kind,
            StepKind::Exception(Exception::Illegal { bits: bad }),
            "0x{bad:08x}"
        );
    }
}

#[test]
fn x0_is_always_zero() {
    let h = exec(&[addi(0, 0, 5), lui(0, 0x1000), add(1, 0, 0)]);
    assert_eq!(h.x(0), 0);
    assert_eq!(h.x(1), 0);
}

#[test]
fn multiplication_low_and_high_words() {
    assert_eq!(rr(mul, 0xffff_ffff, 0xffff_ffff), 1);
    assert_eq!(rr(mul, 0x1234_5678, 0x10), 0x2345_6780);
    // (-1)·(-1) = 1: high word 0.
    assert_eq!(rr(mulh, 0xffff_ffff, 0xffff_ffff), 0);
    // (-2^31)·(-2^31) = 2^62.
    assert_eq!(rr(mulh, 0x8000_0000, 0x8000_0000), 0x4000_0000);
    assert_eq!(rr(mulh, 0x8000_0000, 2), 0xffff_ffff);
    // unsigned 0xffffffff² = 0xfffffffe_00000001.
    assert_eq!(rr(mulhu, 0xffff_ffff, 0xffff_ffff), 0xffff_fffe);
    // signed rs1 times unsigned rs2: -1 · 0xffffffff = -0xffffffff → high 0xffffffff.
    assert_eq!(rr(mulhsu, 0xffff_ffff, 0xffff_ffff), 0xffff_ffff);
    assert_eq!(rr(mulhsu, 2, 0xffff_ffff), 1);
    assert_eq!(rr(mulhsu, 0x8000_0000, 0xffff_ffff), 0x8000_0000);
}

#[test]
fn division_rounds_toward_zero() {
    assert_eq!(rr(div, (-7i32) as u32, 2), (-3i32) as u32);
    assert_eq!(rr(rem, (-7i32) as u32, 2), (-1i32) as u32);
    assert_eq!(rr(div, 7, (-2i32) as u32), (-3i32) as u32);
    assert_eq!(rr(rem, 7, (-2i32) as u32), 1);
    assert_eq!(rr(divu, 0xffff_ffff, 2), 0x7fff_ffff);
    assert_eq!(rr(remu, 0xffff_ffff, 2), 1);
}

#[test]
fn division_by_zero_and_overflow_follow_the_table() {
    // The M chapter's table: x/0 → all ones (divu: 2^32-1, div: -1); x%0 → x;
    // -2^31 / -1 → -2^31, remainder 0.
    assert_eq!(rr(div, 5, 0), 0xffff_ffff);
    assert_eq!(rr(divu, 5, 0), 0xffff_ffff);
    assert_eq!(rr(rem, 5, 0), 5);
    assert_eq!(rr(rem, 0x8000_0000, 0), 0x8000_0000);
    assert_eq!(rr(remu, 5, 0), 5);
    assert_eq!(rr(div, 0x8000_0000, 0xffff_ffff), 0x8000_0000);
    assert_eq!(rr(rem, 0x8000_0000, 0xffff_ffff), 0);
}

/// Runs a branch `br(x5=a, x6=b, +12)`: x7 = 1 if not taken (falls into the addi), 0 if
/// taken.
fn taken(br: fn(u32, u32, i32) -> u32, a: u32, b: u32) -> bool {
    let mut words = Vec::new();
    words.extend(li(5, a));
    words.extend(li(6, b));
    words.push(br(5, 6, 8)); // to the NOP after the addi
    words.push(addi(7, 0, 1));
    words.push(NOP);
    let (mut h, mut bus) = machine(&Prog::new().all(&words));
    run(&mut h, &mut bus, 6);
    // Taken: the branch skipped the addi and ran the NOP (pc 28); not taken: the addi ran.
    let t = h.x(7) == 0;
    assert_eq!(h.pc(), if t { 28 } else { 24 });
    t
}

#[test]
fn branches_compare_signed_and_unsigned() {
    assert!(taken(beq, 3, 3));
    assert!(!taken(beq, 3, 4));
    assert!(taken(bne, 3, 4));
    assert!(!taken(bne, 4, 4));
    assert!(taken(blt, 0xffff_ffff, 0));
    assert!(!taken(blt, 0, 0xffff_ffff));
    assert!(!taken(blt, 2, 2));
    assert!(taken(bge, 2, 2));
    assert!(taken(bge, 0, 0xffff_ffff));
    assert!(!taken(bge, 0xffff_ffff, 0));
    assert!(taken(bltu, 0, 0xffff_ffff));
    assert!(!taken(bltu, 0xffff_ffff, 0));
    assert!(taken(bgeu, 0xffff_ffff, 0));
    assert!(taken(bgeu, 5, 5));
    assert!(!taken(bgeu, 0, 1));
}

#[test]
fn backward_branches_and_jumps() {
    // x5 counts down from 3 in a loop: addi; bne back.
    let prog = Prog::new().all(&[addi(5, 0, 3), addi(5, 5, -1), bne(5, 0, -4), NOP]);
    let (mut h, mut bus) = machine(&prog);
    run(&mut h, &mut bus, 1 + 3 * 2);
    assert_eq!(h.x(5), 0);
    assert_eq!(h.pc(), 12);
}

#[test]
fn jal_links_and_jumps_relative() {
    let prog = Prog::new().all(&[NOP, jal(1, 12), NOP, NOP, jal(0, -12)]);
    let (mut h, mut bus) = machine(&prog);
    run(&mut h, &mut bus, 2);
    assert_eq!(h.x(1), 8);
    assert_eq!(h.pc(), 16);
    h.step(&mut bus).unwrap();
    assert_eq!(h.pc(), 4);
}

#[test]
fn jalr_clears_bit_0_of_the_target_and_links_after_reading_rs1() {
    let prog = Prog::new().all(&[addi(5, 0, 21), jalr(5, 5, 2)]);
    let (mut h, mut bus) = machine(&prog);
    run_all(&mut h, &mut bus, 2);
    // rs1 = rd = x5: the target uses the old x5 (21 + 2 = 23 → 22), the link is 8.
    assert_eq!(h.pc(), 22);
    assert_eq!(h.x(5), 8);
}

#[test]
fn fence_and_fence_i_retire_as_no_ops() {
    let h = exec(&[FENCE, FENCE_I, addi(5, 0, 1)]);
    assert_eq!(h.x(5), 1);
    assert_eq!(h.pc(), 12);
}

#[test]
fn unknown_opcodes_and_funct_fields_are_illegal() {
    for bad in [
        0xffff_ffff,                // all ones
        0x0000_0007,                // a floating-point load (no F)
        jalr(1, 2, 0) | 1 << 12,    // jalr with funct3 ≠ 0
        beq(1, 2, 8) | 2 << 12,     // branch funct3 010
        lw(1, 2, 0) | 3 << 12,      // load funct3 011 (ld, RV64)
        sw(1, 2, 0) | 3 << 12,      // sd
        add(1, 2, 3) | 0x0400_0000, // funct7 0000010: neither OP nor M
        sub(1, 2, 3) | 1 << 12,     // funct7 0100000 with sll
        SRET,                       // no S mode
        0x0000_202f,                // an atomic (no A)
        0x0000_401b,                // OP-IMM-32 (RV64)
    ] {
        let (mut h, mut bus) = machine(&Prog::new().i(bad));
        let step = h.step(&mut bus).unwrap();
        assert_eq!(
            step.kind,
            StepKind::Exception(Exception::Illegal { bits: bad }),
            "0x{bad:08x}"
        );
    }
}

#[test]
fn branch_and_jump_offsets_with_mixed_bits() {
    use common::one_at;
    // Branch offsets: +0x800 (only bit 11), 0xaaa and −0x556 (alternating bits).
    for (insn, at, target) in [
        (beq(0, 0, 0x800), 0x100, 0x900),
        (beq(0, 0, 0xaaa), 0x100, 0xbaa),
        (bne(5, 0, -0x556), 0x2000, 0x1aaa),
        (bltu(0, 5, 0x554), 0x2000, 0x2554),
    ] {
        let (h, _) = one_at(at, &insn.to_le_bytes(), &[(5, 1)]);
        assert_eq!(h.pc(), target, "0x{insn:08x}");
    }
    // jal: +0x5000 (bits 12 and 14), +0x5554 and −0xaaaa (alternating bits).
    for (insn, at, target) in [
        (jal(1, 0x5000), 0x100, 0x5100),
        (jal(1, 0x5554), 0x100, 0x5654),
        (jal(1, -0xaaaa), 0xf000, 0x4556),
    ] {
        let (h, _) = one_at(at, &insn.to_le_bytes(), &[]);
        assert_eq!(h.pc(), target, "0x{insn:08x}");
        assert_eq!(h.x(1), at + 4);
    }
    // Load and store offsets: 0x555 and −0x2ab.
    let (mut h, mut bus) = machine(&Prog::new().all(&[sw(6, 5, 0x555 & !3), lw(7, 5, -0x2ac)]));
    h.set_x(5, 0x1000);
    h.set_x(6, 0xfeed_c0de);
    bus.ram.write(0x1000 - 0x2ac, &0x0bad_f00du32.to_le_bytes());
    run_all(&mut h, &mut bus, 2);
    let at = 0x1000 + (0x555 & !3);
    assert_eq!(&bus.ram.bytes()[at..at + 4], &0xfeed_c0deu32.to_le_bytes());
    assert_eq!(h.x(7), 0x0bad_f00d);
}

#[test]
fn fence_i_is_reported_in_the_class_and_fence_is_not() {
    let (mut h, mut bus) = machine(&Prog::new().all(&[FENCE, FENCE_I]));
    assert!(!h.step(&mut bus).unwrap().class.fence_i);
    assert!(h.step(&mut bus).unwrap().class.fence_i);
}
