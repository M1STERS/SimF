//! The standard machine CSRs that [`MachineCsrs::Standard`] adds to the ESP32-C3's set:
//! mie and mip (no interrupt source wired, so they read zero), the counters mcycle and
//! minstret with their high halves, mcountinhibit, the hardware performance counters and
//! their event selectors (read-only zero), and mcounteren and mstatus.MPRV when user mode
//! exists. The RISC-V Privileged Architecture (20211203) §3.1.6.3 and §3.1.9–§3.1.12.
//! Under [`MachineCsrs::Esp32c3`] none
//! of them exists.

mod common;

use common::asm::*;
use common::{Prog, li, machine_with, run, run_all};
use simf_riscv::csr;
use simf_riscv::{Config, Exception, MachineCsrs, StepKind, Timing};

fn standard() -> Config {
    Config {
        machine_csrs: MachineCsrs::Standard,
        ..Config::default()
    }
}

/// `csrr rd, csr`
fn csrr(rd: u32, id: u16) -> u32 {
    csrrs(rd, u32::from(id), 0)
}

/// `csrw csr, rs`
fn csrw(id: u16, rs: u32) -> u32 {
    csrrw(0, u32::from(id), rs)
}

/// Runs `words` (all retiring) on a hart of `config`; the hart afterwards.
fn exec_with(config: Config, words: &[u32]) -> simf_riscv::Hart {
    let (mut h, mut bus) = machine_with(config, &Prog::new().all(words));
    run_all(&mut h, &mut bus, words.len());
    h
}

#[test]
fn the_default_is_the_esp32c3_set() {
    assert_eq!(Config::default().machine_csrs, MachineCsrs::Esp32c3);
}

#[test]
fn none_of_them_exists_in_the_esp32c3_set() {
    for id in [
        csr::MIE,
        csr::MIP,
        csr::MCOUNTEREN,
        csr::MCOUNTINHIBIT,
        csr::MHPMEVENT3,
        csr::MHPMEVENT3 + 28,
        csr::MCYCLE,
        csr::MINSTRET,
        csr::MHPMCOUNTER3,
        csr::MCYCLEH,
        csr::MINSTRETH,
        csr::MHPMCOUNTER3H + 28,
    ] {
        let bad = csrr(5, id);
        let (mut h, mut bus) = machine_with(Config::default(), &Prog::new().i(bad));
        let step = h.step(&mut bus).unwrap();
        assert_eq!(
            step.kind,
            StepKind::Exception(Exception::Illegal { bits: bad }),
            "csr 0x{id:03x}"
        );
        assert_eq!(h.csr(id), None, "csr 0x{id:03x}");
    }
}

#[test]
fn mie_and_mip_read_zero_and_ignore_writes() {
    let mut words = li(5, u32::MAX).to_vec();
    words.extend([
        csrw(csr::MIE, 5),
        csrw(csr::MIP, 5),
        csrrs(0, u32::from(csr::MIE), 5),
        csrrs(0, u32::from(csr::MIP), 5),
        csrr(6, csr::MIE),
        csrr(7, csr::MIP),
    ]);
    let h = exec_with(standard(), &words);
    assert_eq!(h.x(6), 0);
    assert_eq!(h.x(7), 0);
}

#[test]
fn mcycle_counts_each_steps_cycles() {
    let config = Config {
        timing: Timing {
            instruction: 3,
            ..Timing::default()
        },
        ..standard()
    };
    // The read sees the cycles of the instructions before it, not its own.
    let h = exec_with(config, &[NOP, NOP, NOP, csrr(5, csr::MCYCLE)]);
    assert_eq!(h.x(5), 9);
    assert_eq!(h.csr(csr::MCYCLE), Some(12));
}

#[test]
fn minstret_counts_retired_instructions_not_traps() {
    // ecall at 0 traps to the handler at 0x100 (direct mode), which reads both counters.
    let mut prog = Prog::new().i(ECALL);
    while prog.here() < 0x100 {
        prog = prog.i(NOP);
    }
    prog = prog.all(&[csrr(5, csr::MINSTRET), csrr(6, csr::MCYCLE)]);
    let config = Config {
        timing: Timing {
            trap: 5,
            ..Timing::default()
        },
        ..standard()
    };
    let (mut h, mut bus) = machine_with(config, &prog);
    h.set_csr(csr::MTVEC, 0x100);
    let steps = run(&mut h, &mut bus, 3);
    assert_eq!(steps[0].kind, StepKind::Exception(Exception::EcallM));
    // The ecall did not retire; its trap took 5 cycles; then one instruction ran.
    assert_eq!(h.x(5), 0);
    assert_eq!(h.x(6), 6);
}

#[test]
fn standard_takes_no_bus_interrupt() {
    // mie and mip read zero, so no interrupt is pending or enabled (§3.1.9): the bus's
    // interrupt neither traps nor wakes a WFI.
    let (mut h, mut bus) = machine_with(standard(), &Prog::new().all(&[NOP, WFI, NOP]));
    h.set_csr(csr::MSTATUS, csr::STATUS_MIE);
    bus.interrupt = Some(3);
    assert_eq!(h.step(&mut bus).unwrap().kind, StepKind::Retired);
    assert_eq!(h.csr(csr::MCYCLE), Some(1));
    assert_eq!(h.csr(csr::MINSTRET), Some(1));
    assert_eq!(h.step(&mut bus).unwrap().kind, StepKind::Retired); // the WFI
    assert_eq!(h.step(&mut bus).unwrap().kind, StepKind::Waiting);
    assert_eq!(h.step(&mut bus).unwrap().kind, StepKind::Waiting);
    assert_eq!(h.csr(csr::MCAUSE), Some(0));
}

#[test]
fn a_half_write_keeps_the_other_half() {
    // The usual RV32 way to set a 64-bit counter: one half, then the other.
    let mut words = li(5, 5).to_vec();
    words.extend(li(6, 0x10));
    words.extend([
        csrw(csr::MCYCLEH, 5),
        csrw(csr::MCYCLE, 6),
        csrr(7, csr::MCYCLEH), // mcycle = 0x5_0000_0010 before it
        csrw(csr::MINSTRET, 6),
        csrw(csr::MINSTRETH, 5),
        csrr(8, csr::MINSTRET), // minstret = 0x5_0000_0010 before it
        csrr(9, csr::MINSTRETH),
    ]);
    let h = exec_with(standard(), &words);
    assert_eq!(h.x(7), 5);
    assert_eq!(h.x(8), 0x10);
    assert_eq!(h.x(9), 5);
}

#[test]
fn the_high_halves_carry() {
    let mut words = li(5, u32::MAX).to_vec();
    words.extend([
        // A write to a counter is what the next instruction sees: the writing
        // instruction's own increment is dropped.
        csrw(csr::MINSTRET, 5), // minstret = 0xffff_ffff after it
        csrw(csr::MCYCLE, 5),   // mcycle = 0xffff_ffff after it; minstret carries
        csrr(6, csr::MCYCLEH),  // reads 0, then mcycle carries
        csrr(7, csr::MCYCLEH),
        csrr(8, csr::MCYCLE), // mcycle = 0x1_0000_0001 here
        csrr(9, csr::MINSTRETH),
        csrr(10, csr::MINSTRET), // minstret = 0x1_0000_0004 here
    ]);
    let h = exec_with(standard(), &words);
    assert_eq!(h.x(6), 0);
    assert_eq!(h.x(7), 1);
    assert_eq!(h.x(8), 1);
    assert_eq!(h.x(9), 1);
    assert_eq!(h.x(10), 4);
}

#[test]
fn writes_to_the_counters_are_seen_exactly() {
    let mut words = li(5, 100).to_vec();
    words.extend(li(6, 7));
    words.extend([
        csrw(csr::MINSTRET, 5),
        csrr(7, csr::MINSTRET),
        csrr(8, csr::MINSTRET),
        csrw(csr::MCYCLEH, 6),
        csrr(9, csr::MCYCLEH),
        csrw(csr::MINSTRETH, 6),
        csrr(10, csr::MINSTRETH),
    ]);
    let h = exec_with(standard(), &words);
    assert_eq!(h.x(7), 100);
    assert_eq!(h.x(8), 101);
    assert_eq!(h.x(9), 7);
    assert_eq!(h.x(10), 7);
}

#[test]
fn mcountinhibit_stops_each_counter() {
    let mut words = li(5, u32::MAX).to_vec();
    words.extend([
        csrw(csr::MCOUNTINHIBIT, 5),
        csrr(6, csr::MCOUNTINHIBIT), // only CY (bit 0) and IR (bit 2) are writable
        csrr(7, csr::MCYCLE),
        NOP,
        csrr(8, csr::MCYCLE),
        csrr(9, csr::MINSTRET),
        NOP,
        csrr(10, csr::MINSTRET),
        csrrwi(0, u32::from(csr::MCOUNTINHIBIT), 0b100), // count cycles again
        csrr(11, csr::MCYCLE),
        csrr(12, csr::MCYCLE),
        csrr(13, csr::MINSTRET),
    ]);
    let h = exec_with(standard(), &words);
    assert_eq!(h.x(6), 0b101);
    assert_eq!(h.x(7), h.x(8));
    assert_eq!(h.x(9), h.x(10));
    assert_eq!(h.x(12), h.x(11) + 1);
    assert_eq!(h.x(13), h.x(10));
}

#[test]
fn the_performance_counters_read_zero_and_ignore_writes() {
    let mut words = li(5, u32::MAX).to_vec();
    let mut read = Vec::new();
    for k in 0..29u16 {
        for id in [
            csr::MHPMCOUNTER3 + k,
            csr::MHPMCOUNTER3H + k,
            csr::MHPMEVENT3 + k,
        ] {
            words.push(csrw(id, 5));
            read.push(id);
        }
    }
    let (mut h, mut bus) = machine_with(standard(), &Prog::new().all(&words));
    run_all(&mut h, &mut bus, words.len());
    for id in read {
        assert_eq!(h.csr(id), Some(0), "csr 0x{id:03x}");
    }
}

#[test]
fn mcounteren_exists_with_user_mode_and_reads_zero() {
    let mut words = li(5, u32::MAX).to_vec();
    words.extend([csrw(csr::MCOUNTEREN, 5), csrr(6, csr::MCOUNTEREN)]);
    let h = exec_with(standard(), &words);
    assert_eq!(h.x(6), 0);

    let no_user = Config {
        user_mode: false,
        ..standard()
    };
    let bad = csrr(6, csr::MCOUNTEREN);
    let (mut h, mut bus) = machine_with(no_user, &Prog::new().i(bad));
    let step = h.step(&mut bus).unwrap();
    assert_eq!(
        step.kind,
        StepKind::Exception(Exception::Illegal { bits: bad })
    );
}

#[test]
fn user_mode_cannot_reach_them_and_there_are_no_unprivileged_counters() {
    // cycle and instret (Zicntr) are not part of the set, even in machine mode.
    for id in [0xc00u16, 0xc02, 0xc80] {
        let bad = csrr(5, id);
        let (mut h, mut bus) = machine_with(standard(), &Prog::new().i(bad));
        let step = h.step(&mut bus).unwrap();
        assert_eq!(
            step.kind,
            StepKind::Exception(Exception::Illegal { bits: bad }),
            "csr 0x{id:03x}"
        );
    }
    // From user mode, mcycle is a machine CSR: illegal.
    let bad = csrr(5, csr::MCYCLE);
    let (mut h, mut bus) = machine_with(standard(), &Prog::new().all(&[MRET, bad]));
    // mret to user mode at 4 (MPP = 0); a PMP entry lets user mode run there.
    h.set_csr(csr::MEPC, 4);
    h.set_csr(csr::PMPADDR0, u32::MAX);
    h.set_csr(csr::PMPCFG0, 0x1f); // NAPOT, R W X: everything
    assert_eq!(h.step(&mut bus).unwrap().kind, StepKind::Retired);
    assert_eq!(h.mode(), simf_riscv::Mode::User);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(
        step.kind,
        StepKind::Exception(Exception::Illegal { bits: bad })
    );
}

#[test]
fn reset_clears_the_counters() {
    let mut words = li(5, 0b101).to_vec();
    words.push(csrw(csr::MCOUNTINHIBIT, 5));
    let mut h = exec_with(standard(), &words);
    assert_eq!(h.csr(csr::MCOUNTINHIBIT), Some(0b101));
    assert_ne!(h.csr(csr::MCYCLE), Some(0));
    h.reset(0);
    assert_eq!(h.csr(csr::MCYCLE), Some(0));
    assert_eq!(h.csr(csr::MINSTRET), Some(0));
    assert_eq!(h.csr(csr::MCOUNTINHIBIT), Some(0));
}

#[test]
fn set_csr_writes_a_counter_without_losing_the_next_count() {
    let (mut h, mut bus) = machine_with(standard(), &Prog::new().all(&[NOP, NOP]));
    assert!(h.set_csr(csr::MINSTRET, 50));
    run_all(&mut h, &mut bus, 2);
    assert_eq!(h.csr(csr::MINSTRET), Some(52));
}

// mstatus.MPRV (bit 17): required whenever user mode exists (Privileged Architecture
// §3.1.6.3); the ESP32-C3's mstatus has no such bit (TRM v1.4 Register 1.5).

#[test]
fn mprv_exists_only_in_the_standard_set_with_user_mode() {
    let set = |config: Config| {
        let (mut h, _) = machine_with(config, &Prog::new());
        h.set_csr(csr::MSTATUS, csr::STATUS_MPRV);
        h.csr(csr::MSTATUS).unwrap() & csr::STATUS_MPRV
    };
    assert_eq!(set(standard()), csr::STATUS_MPRV);
    assert_eq!(set(Config::default()), 0);
    let no_user = Config {
        user_mode: false,
        ..standard()
    };
    assert_eq!(set(no_user), 0);
}

/// A machine-mode load at 0x800 with mstatus = `status`; no PMP entry is set, so machine
/// mode may access everything and user mode nothing. The step's kind.
fn load_with_status(config: Config, status: u32) -> StepKind {
    let mut words = li(5, 0x800).to_vec();
    words.push(lw(6, 5, 0));
    let (mut h, mut bus) = machine_with(config, &Prog::new().all(&words));
    h.set_csr(csr::MSTATUS, status);
    run_all(&mut h, &mut bus, 2);
    h.step(&mut bus).unwrap().kind
}

#[test]
fn with_mprv_loads_and_stores_are_checked_as_mpp() {
    let mprv_user = csr::STATUS_MPRV; // MPP = 0: user
    assert_eq!(
        load_with_status(standard(), mprv_user),
        StepKind::Exception(Exception::LoadAccess { address: 0x800 })
    );
    // MPP = machine, or MPRV clear: an ordinary machine-mode load.
    let mprv_machine = csr::STATUS_MPRV | csr::STATUS_MPP;
    assert_eq!(
        load_with_status(standard(), mprv_machine),
        StepKind::Retired
    );
    assert_eq!(load_with_status(standard(), 0), StepKind::Retired);
    // Without the standard set the bit does not exist.
    assert_eq!(
        load_with_status(Config::default(), mprv_user),
        StepKind::Retired
    );

    // A store too; fetches are not affected (the program itself runs on).
    let mut words = li(5, 0x800).to_vec();
    words.push(sw(6, 5, 0));
    let (mut h, mut bus) = machine_with(standard(), &Prog::new().all(&words));
    h.set_csr(csr::MSTATUS, mprv_user);
    run_all(&mut h, &mut bus, 2);
    assert_eq!(
        h.step(&mut bus).unwrap().kind,
        StepKind::Exception(Exception::StoreAccess { address: 0x800 })
    );
}

#[test]
fn mret_to_user_mode_clears_mprv_and_to_machine_mode_keeps_it() {
    let pmp_all = |h: &mut simf_riscv::Hart| {
        h.set_csr(csr::PMPADDR0, u32::MAX);
        h.set_csr(csr::PMPCFG0, 0x1f);
    };
    // To user mode (MPP = 0).
    let (mut h, mut bus) = machine_with(standard(), &Prog::new().all(&[MRET, NOP]));
    pmp_all(&mut h);
    h.set_csr(csr::MEPC, 4);
    h.set_csr(csr::MSTATUS, csr::STATUS_MPRV);
    run_all(&mut h, &mut bus, 1);
    assert_eq!(h.mode(), simf_riscv::Mode::User);
    assert_eq!(h.csr(csr::MSTATUS).unwrap() & csr::STATUS_MPRV, 0);
    // To machine mode (MPP = 3).
    let (mut h, mut bus) = machine_with(standard(), &Prog::new().all(&[MRET, NOP]));
    h.set_csr(csr::MEPC, 4);
    h.set_csr(csr::MSTATUS, csr::STATUS_MPRV | csr::STATUS_MPP);
    run_all(&mut h, &mut bus, 1);
    assert_eq!(h.mode(), simf_riscv::Mode::Machine);
    assert_eq!(
        h.csr(csr::MSTATUS).unwrap() & csr::STATUS_MPRV,
        csr::STATUS_MPRV
    );
}
