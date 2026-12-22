//! Traps: exceptions and interrupts entering machine mode, MRET, WFI and user mode
//! (Privileged Architecture, "Machine-Level ISA": mstatus, mtvec, mepc, mcause, mtval;
//! ESP32-C3 TRM v1.4 §1.4–1.5 for the vectored-only mtvec and interrupt IDs 1–31).

mod common;

use common::asm::*;
use common::{Prog, machine, machine_with, run, run_all};
use simf_riscv::csr::{self, STATUS_MIE, STATUS_MPIE, STATUS_MPP, STATUS_TW};
use simf_riscv::{Config, Exception, Mode, StepKind, TrapVector};

const HANDLER: u32 = 0x800;

/// A hart whose mtvec is HANDLER (direct mode), with the program at 0.
fn trapping(prog: &Prog) -> (simf_riscv::Hart, common::TestBus) {
    let (mut h, bus) = machine(prog);
    assert!(h.set_csr(csr::MTVEC, HANDLER));
    (h, bus)
}

/// Puts the hart in user mode at `pc` through MRET (MPP = U, mepc = pc), as software does.
/// PMP entry 0 first grants user mode all of memory: with PMP entries and none matching,
/// user mode may not even fetch.
fn enter_user(h: &mut simf_riscv::Hart, bus: &mut common::TestBus, pc: u32) {
    h.set_csr(csr::PMPADDR0, 0xffff_ffff);
    h.set_csr(csr::PMPCFG0, 0x1f); // NAPOT, R W X
    let here = h.pc();
    bus.ram.write(here, &MRET.to_le_bytes());
    h.set_csr(csr::MEPC, pc);
    let status = h.csr(csr::MSTATUS).unwrap() & !STATUS_MPP;
    h.set_csr(csr::MSTATUS, status);
    let step = h.step(bus).unwrap();
    assert_eq!(step.kind, StepKind::Retired);
    assert_eq!(h.mode(), Mode::User);
    assert_eq!(h.pc(), pc);
}

#[test]
fn ecall_from_machine_mode() {
    let (mut h, mut bus) = trapping(&Prog::new().all(&[NOP, ECALL]));
    h.set_csr(csr::MSTATUS, STATUS_MIE);
    run(&mut h, &mut bus, 1);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Exception(Exception::EcallM));
    assert_eq!(h.pc(), HANDLER);
    assert_eq!(h.csr(csr::MEPC), Some(4));
    assert_eq!(h.csr(csr::MCAUSE), Some(11));
    assert_eq!(h.csr(csr::MTVAL), Some(0));
    let status = h.csr(csr::MSTATUS).unwrap();
    assert_eq!(status & STATUS_MIE, 0, "MIE cleared");
    assert_ne!(status & STATUS_MPIE, 0, "MPIE holds the old MIE");
    assert_eq!(status & STATUS_MPP, STATUS_MPP, "MPP = M");
    assert_eq!(h.mode(), Mode::Machine);
}

#[test]
fn ecall_from_user_mode_and_mret_back() {
    let mut prog = Prog::new();
    prog.bytes.resize(0x100, 0);
    let prog = prog.i(ECALL);
    let (mut h, mut bus) = trapping(&prog);
    enter_user(&mut h, &mut bus, 0x100);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Exception(Exception::EcallU));
    assert_eq!(h.csr(csr::MCAUSE), Some(8));
    assert_eq!(h.csr(csr::MEPC), Some(0x100));
    assert_eq!(h.csr(csr::MSTATUS).unwrap() & STATUS_MPP, 0, "MPP = U");
    assert_eq!(h.mode(), Mode::Machine);
    // The handler returns past the ecall.
    bus.ram.write(HANDLER, &MRET.to_le_bytes());
    h.set_csr(csr::MEPC, 0x104);
    h.step(&mut bus).unwrap();
    assert_eq!(h.mode(), Mode::User);
    assert_eq!(h.pc(), 0x104);
}

#[test]
fn mret_restores_mie_sets_mpie_and_leaves_mpp_at_u() {
    let (mut h, mut bus) = machine(&Prog::new().i(MRET));
    h.set_csr(csr::MEPC, 0x40);
    h.set_csr(csr::MSTATUS, STATUS_MPIE | STATUS_MPP);
    h.step(&mut bus).unwrap();
    assert_eq!(h.pc(), 0x40);
    assert_eq!(h.mode(), Mode::Machine);
    let status = h.csr(csr::MSTATUS).unwrap();
    assert_ne!(status & STATUS_MIE, 0);
    assert_ne!(status & STATUS_MPIE, 0);
    assert_eq!(status & STATUS_MPP, 0, "MPP = U, the least-privileged mode");
}

#[test]
fn without_user_mode_mpp_stays_m_and_mret_stays_in_m() {
    let config = Config {
        user_mode: false,
        ..Config::default()
    };
    let (mut h, mut bus) = machine_with(config, &Prog::new().i(MRET));
    h.set_csr(csr::MSTATUS, 0);
    assert_eq!(h.csr(csr::MSTATUS).unwrap() & STATUS_MPP, STATUS_MPP);
    h.set_csr(csr::MEPC, 0x40);
    h.step(&mut bus).unwrap();
    assert_eq!(h.mode(), Mode::Machine);
    assert_eq!(h.csr(csr::MSTATUS).unwrap() & STATUS_MPP, STATUS_MPP);
    assert_eq!(h.csr(csr::MISA).unwrap() & 1 << 20, 0, "misa.U clear");
}

#[test]
fn illegal_instructions_record_their_bits_and_ebreak_records_nothing() {
    let (mut h, mut bus) = trapping(&Prog::new().i(0xffff_ffff));
    let step = h.step(&mut bus).unwrap();
    assert_eq!(
        step.kind,
        StepKind::Exception(Exception::Illegal { bits: 0xffff_ffff })
    );
    assert_eq!(h.csr(csr::MCAUSE), Some(2));
    assert_eq!(h.csr(csr::MTVAL), Some(0xffff_ffff));
    assert_eq!(h.csr(csr::MEPC), Some(0));

    let (mut h, mut bus) = trapping(&Prog::new().i(NOP).i(EBREAK));
    h.set_csr(csr::MTVAL, 0x1234);
    run(&mut h, &mut bus, 2);
    assert_eq!(h.csr(csr::MCAUSE), Some(3));
    assert_eq!(h.csr(csr::MEPC), Some(4));
    // The TRM: mtval is "not valid" for a breakpoint; SimF writes 0.
    assert_eq!(h.csr(csr::MTVAL), Some(0));
}

#[test]
fn interrupts_wait_for_mie_in_machine_mode() {
    let (mut h, mut bus) = trapping(&Prog::new().all(&[NOP, NOP, NOP]));
    bus.interrupt = Some(5);
    run_all(&mut h, &mut bus, 1);
    assert_eq!(h.pc(), 4);
    h.set_csr(csr::MSTATUS, STATUS_MIE);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Interrupt(5));
    // Direct mode: every trap to the base.
    assert_eq!(h.pc(), HANDLER);
    assert_eq!(
        h.csr(csr::MEPC),
        Some(4),
        "the instruction not yet executed"
    );
    assert_eq!(h.csr(csr::MCAUSE), Some(0x8000_0005));
    assert_eq!(h.csr(csr::MTVAL), Some(0));
    let status = h.csr(csr::MSTATUS).unwrap();
    assert_eq!(status & STATUS_MIE, 0);
    assert_ne!(status & STATUS_MPIE, 0);
}

#[test]
fn vectored_mode_sends_interrupt_n_to_base_plus_4n_and_exceptions_to_base() {
    let (mut h, mut bus) = machine(&Prog::new().all(&[NOP, ECALL]));
    h.set_csr(csr::MTVEC, HANDLER | 1);
    h.set_csr(csr::MSTATUS, STATUS_MIE);
    bus.interrupt = Some(31);
    h.step(&mut bus).unwrap();
    assert_eq!(h.pc(), HANDLER + 4 * 31);
    bus.interrupt = None;
    h.set_csr(csr::MEPC, 4);
    h.set_pc(4);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Exception(Exception::EcallM));
    assert_eq!(h.pc(), HANDLER);
}

#[test]
fn the_esp32c3_mtvec_is_vectored_only_and_256_byte_aligned() {
    // TRM v1.4 Register 1.7: MODE "Only vectored mode 0x1 is available. (RO)", BASE bits
    // 31:8.
    let config = Config {
        trap_vector: TrapVector::VectoredOnly { align: 256 },
        ..Config::default()
    };
    let (mut h, _) = machine_with(config, &Prog::new());
    assert_eq!(h.csr(csr::MTVEC), Some(1), "reset: BASE 0, MODE 1");
    h.set_csr(csr::MTVEC, 0x4038_01fc);
    assert_eq!(h.csr(csr::MTVEC), Some(0x4038_0101));
    h.set_csr(csr::MTVEC, 0x4038_0200);
    assert_eq!(h.csr(csr::MTVEC), Some(0x4038_0201));
}

#[test]
fn in_user_mode_machine_interrupts_are_taken_even_with_mie_clear() {
    let mut prog = Prog::new();
    prog.bytes.resize(0x100, 0);
    let prog = prog.all(&[NOP, NOP]);
    let (mut h, mut bus) = trapping(&prog);
    enter_user(&mut h, &mut bus, 0x100);
    assert_eq!(h.csr(csr::MSTATUS).unwrap() & STATUS_MIE, 0);
    bus.interrupt = Some(2);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Interrupt(2));
    assert_eq!(h.mode(), Mode::Machine);
    assert_eq!(h.csr(csr::MSTATUS).unwrap() & STATUS_MPP, 0);
}

#[test]
fn wfi_waits_until_an_interrupt_is_pending() {
    let (mut h, mut bus) = trapping(&Prog::new().all(&[WFI, addi(5, 0, 1)]));
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Retired);
    assert!(h.waiting());
    assert_eq!(h.pc(), 4);
    for _ in 0..3 {
        let step = h.step(&mut bus).unwrap();
        assert_eq!(step.kind, StepKind::Waiting);
        assert_eq!(step.cycles, 0);
    }
    // An interrupt with MIE clear wakes the hart without a trap.
    bus.interrupt = Some(3);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Retired);
    assert!(!h.waiting());
    assert_eq!(h.x(5), 1);
}

#[test]
fn wfi_with_mie_set_takes_the_interrupt_with_mepc_after_the_wfi() {
    let (mut h, mut bus) = trapping(&Prog::new().all(&[WFI, NOP]));
    h.set_csr(csr::MSTATUS, STATUS_MIE);
    h.step(&mut bus).unwrap();
    bus.interrupt = Some(7);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Interrupt(7));
    assert_eq!(h.csr(csr::MEPC), Some(4));
    assert!(!h.waiting());
}

#[test]
fn wfi_in_user_mode_is_illegal_only_with_tw() {
    let mut prog = Prog::new();
    prog.bytes.resize(0x100, 0);
    let prog = prog.i(WFI);
    let (mut h, mut bus) = trapping(&prog);
    h.set_csr(csr::MSTATUS, STATUS_TW);
    enter_user(&mut h, &mut bus, 0x100);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(
        step.kind,
        StepKind::Exception(Exception::Illegal { bits: WFI })
    );

    let (mut h, mut bus) = trapping(&prog);
    enter_user(&mut h, &mut bus, 0x100);
    h.step(&mut bus).unwrap();
    assert!(h.waiting());
}

#[test]
fn user_mode_cannot_run_mret_or_reach_machine_csrs() {
    let mut prog = Prog::new();
    prog.bytes.resize(0x100, 0);
    let prog = prog.all(&[
        MRET,
        csrrs(5, csr::MSTATUS as u32, 0),
        csrrs(5, csr::MSCRATCH as u32, 0),
    ]);
    for (at, bits) in [
        (0x100, MRET),
        (0x104, csrrs(5, csr::MSTATUS as u32, 0)),
        (0x108, csrrs(5, csr::MSCRATCH as u32, 0)),
    ] {
        let (mut h, mut bus) = trapping(&prog);
        enter_user(&mut h, &mut bus, at);
        let step = h.step(&mut bus).unwrap();
        assert_eq!(step.kind, StepKind::Exception(Exception::Illegal { bits }));
        assert_eq!(h.mode(), Mode::Machine);
    }
}

#[test]
fn a_trap_in_a_handler_overwrites_mepc_and_mcause() {
    // No nesting in hardware: an exception in the handler (MIE clear) traps again.
    let (mut h, mut bus) = trapping(&Prog::new().i(ECALL));
    bus.ram.write(HANDLER, &EBREAK.to_le_bytes());
    run(&mut h, &mut bus, 2);
    assert_eq!(h.csr(csr::MEPC), Some(HANDLER));
    assert_eq!(h.csr(csr::MCAUSE), Some(3));
    assert_eq!(h.pc(), HANDLER);
}

#[test]
fn a_reset_returns_to_machine_mode_with_reset_csrs() {
    let (mut h, mut bus) = trapping(&Prog::new().i(ECALL));
    h.set_csr(csr::MSCRATCH, 5);
    h.step(&mut bus).unwrap();
    h.reset(0x40);
    assert_eq!(h.pc(), 0x40);
    assert_eq!(h.mode(), Mode::Machine);
    assert_eq!(h.csr(csr::MSTATUS), Some(0));
    assert_eq!(h.csr(csr::MCAUSE), Some(0));
    assert_eq!(h.csr(csr::MSCRATCH), Some(0));
    assert_eq!(h.csr(csr::MTVEC), Some(0));
    assert!(!h.waiting());
}

#[test]
fn mret_sets_mpie_even_when_it_was_clear() {
    // MPIE ← 1 is the Privileged Architecture's rule; the ESP32-C3's TRM (p. 43) says MRET
    // clears it. SimF follows the specification.
    let (mut h, mut bus) = machine(&Prog::new().i(MRET));
    h.set_csr(csr::MEPC, 0x40);
    h.set_csr(csr::MSTATUS, STATUS_MPP);
    h.step(&mut bus).unwrap();
    let status = h.csr(csr::MSTATUS).unwrap();
    assert_eq!(status & STATUS_MIE, 0, "MIE from the clear MPIE");
    assert_ne!(status & STATUS_MPIE, 0, "MPIE set");
}

#[test]
fn tw_does_not_affect_wfi_in_machine_mode() {
    let (mut h, mut bus) = trapping(&Prog::new().i(WFI));
    h.set_csr(csr::MSTATUS, STATUS_TW);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Retired);
    assert!(h.waiting());
}

#[test]
#[should_panic(expected = "mtvec's alignment must be a power of two of at least 4, not 6")]
fn a_vectored_only_alignment_that_is_not_a_power_of_two_is_refused() {
    simf_riscv::Hart::new(Config {
        trap_vector: TrapVector::VectoredOnly { align: 6 },
        ..Config::default()
    });
}
