//! The C extension: each RV32C instruction does what its 32-bit expansion does (the
//! "RVC Instruction Set Listings"), the HINTs run as their expansion, and the reserved
//! encodings are illegal instructions whose mtval holds the 16 bits.

mod common;

use common::asm::*;
use common::{Prog, li, machine, run, run_all};
use simf_riscv::{Exception, StepKind};

/// Runs `setup` (32-bit) then the compressed instruction; returns the hart.
fn after(setup: &[u32], c: u16) -> (simf_riscv::Hart, common::TestBus) {
    let prog = Prog::new().all(setup).c(c).c(c_nop());
    let (mut h, mut bus) = machine(&prog);
    run_all(&mut h, &mut bus, setup.len() + 1);
    (h, bus)
}

#[test]
fn stack_pointer_forms() {
    // addi4spn: x8 = sp + 1020.
    let (h, _) = after(&li(2, 0x1000), c_addi4spn(8, 1020));
    assert_eq!(h.x(8), 0x1000 + 1020);
    let (h, _) = after(&li(2, 0x1000), c_addi4spn(15, 4));
    assert_eq!(h.x(15), 0x1004);
    // addi16sp: sp += -512 and +496.
    let (h, _) = after(&li(2, 0x1000), c_addi16sp(-512));
    assert_eq!(h.x(2), 0x1000 - 512);
    let (h, _) = after(&li(2, 0x1000), c_addi16sp(496));
    assert_eq!(h.x(2), 0x1000 + 496);
    // lwsp / swsp with the largest offsets (252).
    let mut setup = li(2, 0x400).to_vec();
    setup.extend(li(5, 0xcafe_f00d));
    let prog = Prog::new()
        .all(&setup)
        .c(c_swsp(5, 252))
        .c(c_lwsp(6, 252))
        .c(c_lwsp(7, 4));
    let (mut h, mut bus) = machine(&prog);
    run_all(&mut h, &mut bus, setup.len() + 3);
    assert_eq!(
        &bus.ram.bytes()[0x4fc..0x500],
        &0xcafe_f00du32.to_le_bytes()
    );
    assert_eq!(h.x(6), 0xcafe_f00d);
    assert_eq!(h.x(7), 0);
}

#[test]
fn register_based_loads_and_stores() {
    let mut setup = li(9, 0x300).to_vec();
    setup.extend(li(10, 0x1234_5678));
    let prog = Prog::new()
        .all(&setup)
        .c(c_sw(10, 9, 124))
        .c(c_lw(11, 9, 124));
    let (mut h, mut bus) = machine(&prog);
    run_all(&mut h, &mut bus, setup.len() + 2);
    assert_eq!(
        &bus.ram.bytes()[0x37c..0x380],
        &0x1234_5678u32.to_le_bytes()
    );
    assert_eq!(h.x(11), 0x1234_5678);
}

#[test]
fn immediates_and_upper_immediates() {
    let (h, _) = after(&[], c_li(5, -32));
    assert_eq!(h.x(5), (-32i32) as u32);
    let (h, _) = after(&[], c_li(5, 31));
    assert_eq!(h.x(5), 31);
    let (h, _) = after(&li(5, 10), c_addi(5, -11));
    assert_eq!(h.x(5), 0xffff_ffff);
    // c.lui with bits 17:12 = 0b100000 (-32): the value is sign-extended from bit 17.
    let (h, _) = after(&[], c_lui(5, -32));
    assert_eq!(h.x(5), 0xfffe_0000);
    let (h, _) = after(&[], c_lui(5, 1));
    assert_eq!(h.x(5), 0x1000);
}

#[test]
fn shifts_and_logic_on_compressed_registers() {
    let (h, _) = after(&li(8, 0x8000_0000), c_srli(8, 31));
    assert_eq!(h.x(8), 1);
    let (h, _) = after(&li(8, 0x8000_0000), c_srai(8, 4));
    assert_eq!(h.x(8), 0xf800_0000);
    let (h, _) = after(&li(8, 0xffff_ffff), c_andi(8, -16));
    assert_eq!(h.x(8), 0xffff_fff0);
    let (h, _) = after(&li(8, 3), c_slli(8, 31));
    assert_eq!(h.x(8), 0x8000_0000);
    let mut setup = li(8, 0xf0f0).to_vec();
    setup.extend(li(9, 0x0ff0));
    let (h, _) = after(&setup, c_sub(8, 9));
    assert_eq!(h.x(8), 0xe100);
    let (h, _) = after(&setup, c_xor(8, 9));
    assert_eq!(h.x(8), 0xff00);
    let (h, _) = after(&setup, c_or(8, 9));
    assert_eq!(h.x(8), 0xfff0);
    let (h, _) = after(&setup, c_and(8, 9));
    assert_eq!(h.x(8), 0x00f0);
    let (h, _) = after(&li(20, 7), c_mv(21, 20));
    assert_eq!(h.x(21), 7);
    let mut setup = li(20, 7).to_vec();
    setup.extend(li(21, 5));
    let (h, _) = after(&setup, c_add(21, 20));
    assert_eq!(h.x(21), 12);
}

#[test]
fn compressed_jumps_and_branches() {
    // c.jal at 0 to +6: links 2 (the next 16-bit instruction).
    let prog = Prog::new().c(c_jal(6)).c(c_nop()).c(c_nop()).c(c_j(-4));
    let (mut h, mut bus) = machine(&prog);
    run(&mut h, &mut bus, 1);
    assert_eq!(h.x(1), 2);
    assert_eq!(h.pc(), 6);
    run(&mut h, &mut bus, 1);
    assert_eq!(h.pc(), 2);
    // c.jr / c.jalr to x5 = 0x40 (and bit 0 cleared for c.jalr from 0x41).
    let mut setup = li(5, 0x41).to_vec();
    setup.push(NOP);
    let prog = Prog::new().all(&setup).c(c_jalr(5));
    let (mut h, mut bus) = machine(&prog);
    run(&mut h, &mut bus, setup.len() + 1);
    assert_eq!(h.pc(), 0x40);
    assert_eq!(h.x(1), 4 * setup.len() as u32 + 2);
    let prog = Prog::new().all(&li(5, 0x40)).c(c_jr(5));
    let (mut h, mut bus) = machine(&prog);
    run(&mut h, &mut bus, 3);
    assert_eq!(h.pc(), 0x40);
    assert_eq!(h.x(1), 0);
    // beqz / bnez, backwards and forwards, the largest offsets (−256, +254).
    for (c, value, target) in [
        (c_beqz(8, 254), 0, 8 + 254),
        (c_beqz(8, 254), 1, 10),
        (c_bnez(8, -256), 1, (8i32 - 256) as u32),
        (c_bnez(8, -256), 0, 10),
    ] {
        let prog = Prog::new().all(&li(8, value)).c(c);
        let (mut h, mut bus) = machine(&prog);
        run(&mut h, &mut bus, 3);
        assert_eq!(h.pc(), target, "{c:04x} with x8 = {value}");
    }
}

#[test]
fn c_jal_reaches_its_largest_offsets() {
    let mut prog = Prog::new().i(jal(0, 2048));
    prog.bytes.resize(2048, 0);
    let prog = prog.c(c_jal(-2048));
    let (mut h, mut bus) = machine(&prog);
    run(&mut h, &mut bus, 2);
    assert_eq!(h.pc(), 0);
    assert_eq!(h.x(1), 2050);
    let mut prog = Prog::new().c(c_jal(2046));
    prog.bytes.resize(2046, 0);
    let prog = prog.c(c_nop());
    let (mut h, mut bus) = machine(&prog);
    run(&mut h, &mut bus, 1);
    assert_eq!(h.pc(), 2046);
}

#[test]
fn hints_execute_as_their_expansion() {
    // c.nop with an immediate, c.addi with 0, c.li/c.lui/c.mv/c.add/c.slli to x0, shifts
    // by 0: all change nothing.
    let hints = [
        c_addi(0, 5),
        c_addi(5, 0),
        c_li(0, 3),
        c_lui(0, 1),
        c_mv(0, 5),
        c_add(0, 5),
        c_slli(0, 1),
        c_slli(5, 0),
        c_srli(8, 0),
        c_srai(8, 0),
    ];
    let mut setup = li(5, 77).to_vec();
    setup.extend(li(8, 0x8000_0000));
    let mut prog = Prog::new().all(&setup);
    for h in hints {
        prog = prog.c(h);
    }
    let (mut h, mut bus) = machine(&prog);
    run_all(&mut h, &mut bus, setup.len() + hints.len());
    assert_eq!(h.x(0), 0);
    assert_eq!(h.x(5), 77);
    assert_eq!(h.x(8), 0x8000_0000);
}

#[test]
fn reserved_and_other_extensions_encodings_are_illegal() {
    let reserved: [(u16, &str); 14] = [
        (0x0000, "all zeros"),
        (c_addi4spn(8, 0), "c.addi4spn with nzuimm 0"),
        (0x2000, "c.fld"),
        (0x6000, "c.flw"),
        (0x8000, "quadrant 0, funct3 100"),
        (0xa000, "c.fsd"),
        (0xe000, "c.fsw"),
        (c_addi16sp(0), "c.addi16sp with 0"),
        (c_lui(5, 0), "c.lui with 0"),
        (c_srli(8, 32), "c.srli with shamt[5] (RV32)"),
        (c_slli(5, 32), "c.slli with shamt[5] (RV32)"),
        (c_sub(8, 9) | 1 << 12, "c.subw (RV64)"),
        (c_lwsp(0, 4), "c.lwsp to x0"),
        (c_jr(0), "c.jr x0"),
    ];
    for (bits, what) in reserved.iter().copied().chain([
        (c_srai(8, 32), "c.srai with shamt[5] (RV32)"),
        (0x2002, "c.fldsp"),
        (0x6002, "c.flwsp"),
        (0xa002, "c.fsdsp"),
        (0xe002, "c.fswsp"),
        (c_sub(8, 9) | 1 << 12 | 1 << 5, "c.addw (RV64)"),
    ]) {
        let (mut h, mut bus) = machine(&Prog::new().c(bits).c(c_nop()));
        let step = h.step(&mut bus).unwrap();
        assert_eq!(
            step.kind,
            StepKind::Exception(Exception::Illegal {
                bits: u32::from(bits)
            }),
            "{what}: 0x{bits:04x}"
        );
    }
}

#[test]
fn c_ebreak_is_a_breakpoint() {
    let (mut h, mut bus) = machine(&Prog::new().c(c_ebreak()));
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Exception(Exception::Breakpoint));
}

#[test]
fn mixed_lengths_advance_the_pc_by_2_or_4() {
    let prog = Prog::new()
        .c(c_li(5, 1))
        .i(addi(5, 5, 1))
        .c(c_addi(5, 1))
        .i(NOP);
    let (mut h, mut bus) = machine(&prog);
    run_all(&mut h, &mut bus, 3);
    assert_eq!(h.pc(), 8);
    assert_eq!(h.x(5), 3);
}

/// One compressed instruction at `at` with these registers.
fn c_at(at: u32, c: u16, regs: &[(usize, u32)]) -> (simf_riscv::Hart, common::TestBus) {
    common::one_at(at, &c.to_le_bytes(), regs)
}

#[test]
fn immediate_fields_with_mixed_bits() {
    // Offsets whose bits differ inside each field, so a field taken from the wrong
    // instruction bits shows (all-ones and all-zero offsets would hide it).
    for (c, x8, target) in [
        (c_beqz(8, 0x4a), 0, 0x24a),
        (c_beqz(8, -0xb6), 0, 0x14a),
        (c_bnez(8, 0x4a), 1, 0x24a),
        (c_bnez(8, -0xb6), 1, 0x14a),
    ] {
        let (h, _) = c_at(0x200, c, &[(8, x8)]);
        assert_eq!(h.pc(), target, "0x{c:04x}");
    }
    let (h, _) = c_at(0x800, c_j(0x2aa), &[]);
    assert_eq!(h.pc(), 0xaaa);
    let (h, _) = c_at(0x800, c_j(-0x556), &[]);
    assert_eq!(h.pc(), 0x2aa);
    let (h, _) = c_at(0x800, c_jal(-0x556), &[]);
    assert_eq!((h.pc(), h.x(1)), (0x2aa, 0x802));
    let (h, _) = c_at(0, c_addi16sp(0x150), &[(2, 0x1000)]);
    assert_eq!(h.x(2), 0x1150);
    let (h, _) = c_at(0, c_addi16sp(-0x1b0), &[(2, 0x1000)]);
    assert_eq!(h.x(2), 0x1000 - 0x1b0);
    let (h, _) = c_at(0, c_addi4spn(9, 0x154), &[(2, 0x1000)]);
    assert_eq!(h.x(9), 0x1154);
    let (h, _) = c_at(0, c_addi4spn(9, 0x2a8), &[(2, 0x1000)]);
    assert_eq!(h.x(9), 0x12a8);
    let (h, _) = c_at(0, c_li(5, -22), &[]);
    assert_eq!(h.x(5), (-22i32) as u32);
    let (h, _) = c_at(0, c_andi(8, 21), &[(8, 0xff)]);
    assert_eq!(h.x(8), 21);
    for offset in [0x44, 0x38] {
        let (mut h, mut bus) = common::machine(&Prog::new());
        bus.ram.write(0x300 + offset, &0xdead_beefu32.to_le_bytes());
        bus.ram.write(0, &c_lw(9, 8, offset).to_le_bytes());
        bus.ram.write(2, &c_sw(9, 10, offset).to_le_bytes());
        h.set_x(8, 0x300);
        h.set_x(10, 0x600);
        run_all(&mut h, &mut bus, 2);
        assert_eq!(h.x(9), 0xdead_beef, "c.lw at +0x{offset:x}");
        let at = (0x600 + offset) as usize;
        assert_eq!(&bus.ram.bytes()[at..at + 4], &0xdead_beefu32.to_le_bytes());
    }
    for offset in [0xa4, 0x64] {
        let (mut h, mut bus) = common::machine(&Prog::new());
        bus.ram.write(0, &c_swsp(9, offset).to_le_bytes());
        bus.ram.write(2, &c_lwsp(10, offset).to_le_bytes());
        h.set_x(2, 0x400);
        h.set_x(9, 0x1234_5678);
        run_all(&mut h, &mut bus, 2);
        let at = (0x400 + offset) as usize;
        assert_eq!(&bus.ram.bytes()[at..at + 4], &0x1234_5678u32.to_le_bytes());
        assert_eq!(h.x(10), 0x1234_5678, "c.lwsp at +0x{offset:x}");
    }
}
