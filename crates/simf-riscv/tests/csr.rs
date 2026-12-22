//! The CSR instructions (Zicsr) and the machine CSRs: which bits are writable, read-only
//! CSRs, CSRs the core does not have, and custom CSRs a chip adds through the bus.
//! Values for the ESP32-C3 from its TRM v1.4 §1.4.

mod common;

use common::asm::*;
use common::{Prog, li, machine, machine_with, run_all};
use simf_riscv::csr::{self, STATUS_MIE, STATUS_MPIE, STATUS_MPP, STATUS_TW};
use simf_riscv::{Config, Exception, Ids, StepKind};

fn illegal_at(words: &[u32], bad: u32) {
    let (mut h, mut bus) = machine(&Prog::new().all(words).i(bad));
    run_all(&mut h, &mut bus, words.len());
    let step = h.step(&mut bus).unwrap();
    assert_eq!(
        step.kind,
        StepKind::Exception(Exception::Illegal { bits: bad }),
        "0x{bad:08x}"
    );
}

#[test]
fn misa_and_the_id_csrs() {
    let config = Config {
        ids: Ids {
            vendor: 0x612,
            arch: 0x8000_0001,
            imp: 1,
            hart: 0,
        },
        ..Config::default()
    };
    let words = [
        csrrs(5, csr::MISA as u32, 0),
        csrrs(6, csr::MVENDORID as u32, 0),
        csrrs(7, csr::MARCHID as u32, 0),
        csrrs(8, csr::MIMPID as u32, 0),
        csrrs(9, csr::MHARTID as u32, 0),
    ];
    let (mut h, mut bus) = machine_with(config, &Prog::new().all(&words));
    run_all(&mut h, &mut bus, words.len());
    // MXL = 1 (32-bit), and the I, M, C and U letters: the ESP32-C3's misa.
    assert_eq!(h.x(5), 0x4010_1104);
    assert_eq!(h.x(6), 0x612);
    assert_eq!(h.x(7), 0x8000_0001);
    assert_eq!(h.x(8), 1);
    assert_eq!(h.x(9), 0);
}

#[test]
fn writes_to_misa_are_ignored() {
    let mut words = li(5, 0).to_vec();
    words.extend([csrrw(0, csr::MISA as u32, 5), csrrs(6, csr::MISA as u32, 0)]);
    let (mut h, mut bus) = machine(&Prog::new().all(&words));
    run_all(&mut h, &mut bus, words.len());
    assert_eq!(h.x(6), 0x4010_1104);
}

#[test]
fn read_only_csrs_refuse_writes_but_not_reads() {
    // Writing a read-only CSR is illegal; CSRRS/CSRRC with x0 (or a zero immediate)
    // do not write, so they may read it (Zicsr, "CSR Instructions").
    for id in [csr::MVENDORID, csr::MARCHID, csr::MIMPID, csr::MHARTID] {
        let id = id as u32;
        illegal_at(&[], csrrw(5, id, 0));
        illegal_at(&[], csrrwi(0, id, 0));
        illegal_at(&li(6, 1), csrrs(5, id, 6));
        illegal_at(&li(6, 1), csrrc(5, id, 6));
        illegal_at(&[], csrrsi(5, id, 1));
        let words = [
            csrrs(5, id, 0),
            csrrc(5, id, 0),
            csrrsi(5, id, 0),
            csrrci(5, id, 0),
        ];
        let (mut h, mut bus) = machine(&Prog::new().all(&words));
        run_all(&mut h, &mut bus, words.len());
    }
}

#[test]
fn csrs_the_core_does_not_have_are_illegal() {
    // The ESP32-C3 has no mie, mip, counters or supervisor CSRs (TRM v1.4 §1.4.1).
    for id in [
        0x304, 0x344, 0xb00, 0xb02, 0xc00, 0xc01, 0x180, 0x100, 0x7c0, 0x7b0, 0x306,
    ] {
        illegal_at(&[], csrrs(5, id, 0));
    }
}

#[test]
fn mstatus_keeps_only_mie_mpie_mpp_and_tw_with_mpp_tied_to_its_low_bit() {
    // TRM v1.4 Register 1.5: MIE, MPIE, MPP ("0x0 User, 0x3 Machine") and TW.
    let (mut h, _) = machine(&Prog::new());
    h.set_csr(csr::MSTATUS, 0xffff_ffff);
    assert_eq!(
        h.csr(csr::MSTATUS),
        Some(STATUS_MIE | STATUS_MPIE | STATUS_MPP | STATUS_TW)
    );
    h.set_csr(csr::MSTATUS, 1 << 11);
    assert_eq!(h.csr(csr::MSTATUS), Some(STATUS_MPP));
    h.set_csr(csr::MSTATUS, 2 << 11);
    assert_eq!(h.csr(csr::MSTATUS), Some(0));
}

#[test]
fn mepc_mcause_mtval_and_mscratch_bits() {
    let (mut h, _) = machine(&Prog::new());
    h.set_csr(csr::MEPC, 0xffff_ffff);
    assert_eq!(
        h.csr(csr::MEPC),
        Some(0xffff_fffe),
        "IALIGN 16: bit 0 is zero"
    );
    h.set_csr(csr::MCAUSE, 0xffff_ffff);
    assert_eq!(
        h.csr(csr::MCAUSE),
        Some(0x8000_001f),
        "bit 31 and a 5-bit code"
    );
    h.set_csr(csr::MTVAL, 0xffff_ffff);
    assert_eq!(h.csr(csr::MTVAL), Some(0xffff_ffff));
    h.set_csr(csr::MSCRATCH, 0xa5a5_5a5a);
    assert_eq!(h.csr(csr::MSCRATCH), Some(0xa5a5_5a5a));
}

#[test]
fn standard_mtvec_keeps_mode_0_or_1_and_a_4_byte_aligned_base() {
    let (mut h, _) = machine(&Prog::new());
    h.set_csr(csr::MTVEC, 0x1003);
    // MODE 3 is reserved: SimF keeps the base and selects direct mode.
    assert_eq!(h.csr(csr::MTVEC), Some(0x1000));
    h.set_csr(csr::MTVEC, 0x1005);
    assert_eq!(h.csr(csr::MTVEC), Some(0x1005));
}

#[test]
fn the_instructions_read_set_clear_and_write() {
    let mut words = li(5, 0xf0).to_vec();
    words.extend(li(6, 0x3c));
    words.extend([
        csrrw(7, csr::MSCRATCH as u32, 5),      // x7 = 0, mscratch = 0xf0
        csrrs(8, csr::MSCRATCH as u32, 6),      // x8 = 0xf0, mscratch = 0xfc
        csrrc(9, csr::MSCRATCH as u32, 6),      // x9 = 0xfc, mscratch = 0xc0
        csrrwi(10, csr::MSCRATCH as u32, 31),   // x10 = 0xc0, mscratch = 31
        csrrsi(11, csr::MSCRATCH as u32, 0x0),  // x11 = 31
        csrrci(12, csr::MSCRATCH as u32, 0x10), // x12 = 31, mscratch = 15
        csrrs(13, csr::MSCRATCH as u32, 0),
        csrrw(5, csr::MSCRATCH as u32, 5), // rd = rs1: reads before it writes
    ]);
    let (mut h, mut bus) = machine(&Prog::new().all(&words));
    run_all(&mut h, &mut bus, words.len());
    assert_eq!(
        [h.x(7), h.x(8), h.x(9), h.x(10), h.x(11), h.x(12), h.x(13)],
        [0, 0xf0, 0xfc, 0xc0, 31, 31, 15]
    );
    assert_eq!(h.x(5), 15);
    assert_eq!(h.csr(csr::MSCRATCH), Some(0xf0));
}

#[test]
fn custom_csrs_come_from_the_bus() {
    let words = [
        csrrs(5, 0x7e2, 0),  // read mpccr
        csrrwi(6, 0x7e1, 1), // write mpcmr: old value in x6
        csrrw(0, 0x7e1, 0),  // rd = x0: no read
        csrrs(7, 0x804, 0),  // read cpu_gpio_in
    ];
    let (mut h, mut bus) = machine(&Prog::new().all(&words));
    bus.csrs.insert(0x7e2, (1234, false));
    bus.csrs.insert(0x7e1, (3, false));
    bus.csrs.insert(0x804, (0x5a, true));
    run_all(&mut h, &mut bus, 2);
    assert_eq!(h.x(5), 1234);
    assert_eq!(h.x(6), 3);
    assert_eq!(bus.csrs[&0x7e1].0, 1);
    let reads = bus.csr_reads;
    run_all(&mut h, &mut bus, 1);
    assert_eq!(bus.csr_reads, reads, "CSRRW with rd = x0 does not read");
    assert_eq!(bus.csrs[&0x7e1].0, 0);
    let writes = bus.csr_writes;
    run_all(&mut h, &mut bus, 1);
    assert_eq!(h.x(7), 0x5a);
    assert_eq!(bus.csr_writes, writes, "CSRRS with x0 does not write");
}

#[test]
fn a_custom_csr_the_bus_refuses_to_write_is_illegal() {
    // cpu_gpio_in (0x804) is read-only in the TRM although its address is not.
    let bad = csrrwi(5, 0x804, 1);
    let (mut h, mut bus) = machine(&Prog::new().i(bad));
    bus.csrs.insert(0x804, (0x5a, true));
    let step = h.step(&mut bus).unwrap();
    assert_eq!(
        step.kind,
        StepKind::Exception(Exception::Illegal { bits: bad })
    );
    assert_eq!(h.x(5), 0, "rd is not written");
}

#[test]
fn set_csr_reports_csrs_the_core_does_not_have() {
    let (mut h, _) = machine(&Prog::new());
    assert!(!h.set_csr(0x304, 1));
    assert_eq!(h.csr(0x304), None);
    assert!(h.set_csr(csr::MSCRATCH, 1));
    // A read-only CSR cannot be set either.
    assert!(!h.set_csr(csr::MHARTID, 1));
}
