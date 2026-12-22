//! The trigger module (RISC-V External Debug Support 0.13.2 §5; ESP32-C3 TRM v1.4 §1.7):
//! tselect, tdata1 as mcontrol, tdata2 and tcontrol; address triggers on execute, load
//! and store that raise a breakpoint exception before the instruction runs.

mod common;

use common::asm::*;
use common::{Prog, li, machine_with};
use simf_riscv::csr::{self, STATUS_MPP};
use simf_riscv::{Config, Exception, Hart, Mode, StepKind};

const TSELECT: u16 = 0x7a0;
const TDATA1: u16 = 0x7a1;
const TDATA2: u16 = 0x7a2;
const TCONTROL: u16 = 0x7a5;

/// mcontrol's fields (TRM Register 1.26).
const HIT: u32 = 1 << 20;
const NAPOT: u32 = 1 << 7;
const M: u32 = 1 << 6;
const U: u32 = 1 << 3;
const EXECUTE: u32 = 1 << 2;
const STORE: u32 = 1 << 1;
const LOAD: u32 = 1 << 0;
/// tdata1's fixed part: type 2 (bits 31:28) and bits 26:21 reading 0x1f (TRM
/// Register 1.23: data resets to 0x3e00000).
const FIXED: u32 = 2 << 28 | 0x1f << 21;
/// tcontrol's fields (TRM Register 1.25).
const MTE: u32 = 1 << 3;
const MPTE: u32 = 1 << 7;

fn c3() -> Config {
    Config {
        triggers: 8,
        ..Config::default()
    }
}

/// A hart with eight triggers running `words` from 0, mtvec 0x800.
fn hart(words: &[u32]) -> (Hart, common::TestBus) {
    let (mut h, bus) = machine_with(c3(), &Prog::new().all(words));
    h.set_csr(csr::MTVEC, 0x800);
    (h, bus)
}

/// Trigger `n` set to `tdata1` / `tdata2`.
fn arm(h: &mut Hart, n: u32, tdata1: u32, tdata2: u32) {
    assert!(h.set_csr(TSELECT, n));
    assert!(h.set_csr(TDATA1, tdata1));
    assert!(h.set_csr(TDATA2, tdata2));
}

fn step(h: &mut Hart, bus: &mut common::TestBus) -> StepKind {
    h.step(bus).unwrap().kind
}

#[test]
fn without_triggers_their_csrs_do_not_exist() {
    let (mut h, mut bus) = machine_with(Config::default(), &Prog::new().i(csrrs(5, 0x7a0, 0)));
    assert_eq!(h.csr(TSELECT), None);
    assert!(matches!(
        step(&mut h, &mut bus),
        StepKind::Exception(Exception::Illegal { .. })
    ));
}

#[test]
fn reset_values_are_the_trms() {
    let (h, _) = hart(&[]);
    assert_eq!(h.csr(TSELECT), Some(0));
    assert_eq!(h.csr(TDATA1), Some(FIXED));
    assert_eq!(h.csr(TDATA2), Some(0));
    assert_eq!(h.csr(TCONTROL), Some(0));
    // No tdata3 or tinfo (TRM §1.4.1 lists only 0x7A0–0x7A2 and 0x7A5).
    assert_eq!(h.csr(0x7a3), None);
    assert_eq!(h.csr(0x7a4), None);
}

#[test]
fn tselect_clips_to_the_last_trigger_and_each_has_its_own_tdata() {
    let (mut h, _) = hart(&[]);
    h.set_csr(TSELECT, 9);
    assert_eq!(h.csr(TSELECT), Some(7));
    arm(&mut h, 2, M | STORE, 0x1234);
    arm(&mut h, 5, U | LOAD, 0x5678);
    h.set_csr(TSELECT, 2);
    assert_eq!(h.csr(TDATA1), Some(FIXED | M | STORE));
    assert_eq!(h.csr(TDATA2), Some(0x1234));
    h.set_csr(TSELECT, 5);
    assert_eq!(h.csr(TDATA1), Some(FIXED | U | LOAD));
    assert_eq!(h.csr(TDATA2), Some(0x5678));
    h.set_csr(TSELECT, 0);
    assert_eq!(h.csr(TDATA1), Some(FIXED));
}

#[test]
fn tdata1_keeps_its_fixed_fields_and_clips_action_and_match() {
    let (mut h, _) = hart(&[]);
    // Type, dmode and the reserved bits cannot be written; action 1 (debug mode) needs
    // dmode, so it reads 0; match 5 clips to 1 (NAPOT, the largest).
    h.set_csr(TDATA1, !(0xf << 7) | 5 << 7);
    assert_eq!(
        h.csr(TDATA1),
        Some(FIXED | HIT | NAPOT | M | U | EXECUTE | STORE | LOAD)
    );
    h.set_csr(TDATA1, 0);
    assert_eq!(h.csr(TDATA1), Some(FIXED));
    h.set_csr(TCONTROL, 0xffff_ffff);
    assert_eq!(h.csr(TCONTROL), Some(MTE | MPTE));
}

#[test]
fn a_store_watchpoint_fires_before_the_store() {
    let mut words = li(5, 0x1000).to_vec();
    words.extend(li(6, 0xdead_beef));
    words.push(sw(6, 5, 0));
    let n = words.len();
    let (mut h, mut bus) = hart(&words);
    arm(&mut h, 3, M | STORE, 0x1002);
    h.set_csr(TCONTROL, MTE);
    for _ in 0..n - 1 {
        assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    }
    let pc = h.pc();
    assert_eq!(
        step(&mut h, &mut bus),
        StepKind::Exception(Exception::Trigger)
    );
    assert_eq!(h.csr(csr::MEPC), Some(pc));
    assert_eq!(h.csr(csr::MCAUSE), Some(3));
    assert_eq!(h.csr(csr::MTVAL), Some(0), "TRM Register 1.11: not valid");
    assert_eq!(bus.ram.bytes()[0x1000..0x1004], [0; 4], "nothing stored");
    h.set_csr(TSELECT, 3);
    assert_eq!(h.csr(TDATA1), Some(FIXED | HIT | M | STORE));
    assert_eq!(h.csr(TCONTROL), Some(MPTE), "mpte from mte, mte cleared");
}

#[test]
fn mret_restores_mte_from_mpte() {
    let (mut h, mut bus) = hart(&[MRET]);
    h.set_csr(csr::MEPC, 0x100);
    h.set_csr(TCONTROL, MPTE);
    assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    // Debug Spec 0.13.2, tcontrol: mret sets mte to mpte and leaves mpte (the TRM reads
    // "popped back into mte, so this becomes 0", which does not say which bit).
    assert_eq!(h.csr(TCONTROL), Some(MTE | MPTE));
}

#[test]
fn an_interrupt_also_saves_and_clears_mte() {
    let (mut h, mut bus) = hart(&[NOP]);
    h.set_csr(csr::MSTATUS, csr::STATUS_MIE);
    h.set_csr(TCONTROL, MTE);
    bus.interrupt = Some(5);
    assert_eq!(step(&mut h, &mut bus), StepKind::Interrupt(5));
    assert_eq!(h.csr(TCONTROL), Some(MPTE));
}

#[test]
fn in_machine_mode_triggers_need_mte() {
    let mut words = li(5, 0x1000).to_vec();
    words.push(sw(0, 5, 0));
    let (mut h, mut bus) = hart(&words);
    arm(&mut h, 0, M | STORE, 0x1000);
    for _ in 0..3 {
        assert_eq!(step(&mut h, &mut bus), StepKind::Retired, "mte = 0");
    }
}

#[test]
fn a_trigger_without_m_does_not_fire_in_machine_mode() {
    let mut words = li(5, 0x1000).to_vec();
    words.push(sw(0, 5, 0));
    let (mut h, mut bus) = hart(&words);
    arm(&mut h, 0, U | STORE, 0x1000);
    h.set_csr(TCONTROL, MTE);
    for _ in 0..3 {
        assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    }
}

#[test]
fn in_user_mode_triggers_with_u_fire_whatever_mte() {
    // User code at 0x100 loads from 0x1000; PMP entry 15 lets it run and read.
    let mut prog = Prog::new();
    prog.bytes.resize(0x100, 0);
    let mut words = li(5, 0x1000).to_vec();
    words.push(lw(6, 5, 0));
    let prog = prog.all(&words);
    let (mut h, mut bus) = machine_with(c3(), &prog);
    h.set_csr(csr::MTVEC, 0x800);
    h.set_csr(csr::PMPADDR0 + 15, (0x2000 >> 3) - 1); // NAPOT 0–0x1fff
    h.set_csr(csr::PMPCFG0 + 3, (3 << 3 | 7) << 24);
    arm(&mut h, 1, U | LOAD, 0x1000);
    bus.ram.write(0x80, &MRET.to_le_bytes());
    h.set_pc(0x80);
    h.set_csr(csr::MEPC, 0x100);
    h.set_csr(csr::MSTATUS, h.csr(csr::MSTATUS).unwrap() & !STATUS_MPP);
    assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    assert_eq!(h.mode(), Mode::User);
    h.set_x(6, 0x55);
    for _ in 0..2 {
        assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step(&mut h, &mut bus),
        StepKind::Exception(Exception::Trigger)
    );
    assert_eq!(h.x(6), 0x55, "the load did not run");
    assert_eq!(h.mode(), Mode::Machine);
}

#[test]
fn in_user_mode_a_machine_only_trigger_does_not_fire() {
    // As above, with the trigger armed for machine mode only (m, not u), MTE on.
    let mut prog = Prog::new();
    prog.bytes.resize(0x100, 0);
    let mut words = li(5, 0x1000).to_vec();
    words.push(lw(6, 5, 0));
    let prog = prog.all(&words);
    let (mut h, mut bus) = machine_with(c3(), &prog);
    h.set_csr(csr::MTVEC, 0x800);
    h.set_csr(csr::PMPADDR0 + 15, (0x2000 >> 3) - 1);
    h.set_csr(csr::PMPCFG0 + 3, (3 << 3 | 7) << 24);
    arm(&mut h, 1, M | LOAD, 0x1000);
    h.set_csr(TCONTROL, MTE);
    bus.ram.write(0x80, &MRET.to_le_bytes());
    h.set_pc(0x80);
    h.set_csr(csr::MEPC, 0x100);
    h.set_csr(csr::MSTATUS, h.csr(csr::MSTATUS).unwrap() & !STATUS_MPP);
    assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    assert_eq!(h.mode(), Mode::User);
    for _ in 0..3 {
        assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    }
}

#[test]
fn a_load_trigger_ignores_a_store_at_its_address() {
    let mut words = li(5, 0x1000).to_vec();
    words.push(sw(0, 5, 0));
    let (mut h, mut bus) = hart(&words);
    arm(&mut h, 0, M | LOAD, 0x1000);
    h.set_csr(TCONTROL, MTE);
    for _ in 0..3 {
        assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    }
}

#[test]
fn an_execute_trigger_fires_before_a_fetch_that_would_fault() {
    // Nothing is at 0x9000_0000: the trigger, checked before the fetch, wins.
    let (mut h, mut bus) = hart(&[]);
    arm(&mut h, 0, M | EXECUTE, 0x9000_0000);
    h.set_csr(TCONTROL, MTE);
    h.set_pc(0x9000_0000);
    assert_eq!(
        step(&mut h, &mut bus),
        StepKind::Exception(Exception::Trigger)
    );
    assert_eq!(h.csr(csr::MEPC), Some(0x9000_0000));
}

#[test]
fn a_napot_region_is_at_most_2_to_the_31_bytes() {
    // maskmax reads 0x1f (tdata1 bits 26:21): the largest region is 2^31 bytes (TRM
    // Table 1.7-1 ends there). tdata2 = 0x7fff_ffff is 0–0x7fff_ffff; 0xffff_ffff is
    // 0x8000_0000–0xffff_ffff, so a load at 0x1000 fires only for the first.
    for (tdata2, fires) in [(0x7fff_ffff, true), (0xffff_ffff, false)] {
        let mut words = li(5, 0x1000).to_vec();
        words.push(lw(6, 5, 0));
        let (mut h, mut bus) = hart(&words);
        arm(&mut h, 0, NAPOT | M | LOAD, tdata2);
        h.set_csr(TCONTROL, MTE);
        for _ in 0..2 {
            assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
        }
        let kind = step(&mut h, &mut bus);
        assert_eq!(
            kind == StepKind::Exception(Exception::Trigger),
            fires,
            "tdata2 0x{tdata2:x}"
        );
    }
}

#[test]
fn napot_matches_any_byte_in_its_region() {
    // tdata2 = 0x1003: the lowest 0 is bit 2, so 2^3 = 8 bytes, 0x1000–0x1007 (TRM
    // Table 1.7-1). A byte load at 0x1007 fires; one at 0x1008 does not.
    for (address, fires) in [(0x1007, true), (0x1008, false), (0x0fff, false)] {
        let mut words = li(5, address).to_vec();
        words.push(lb(6, 5, 0));
        let (mut h, mut bus) = hart(&words);
        arm(&mut h, 0, NAPOT | M | LOAD, 0x1003);
        h.set_csr(TCONTROL, MTE);
        for _ in 0..2 {
            assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
        }
        let expect = if fires {
            StepKind::Exception(Exception::Trigger)
        } else {
            StepKind::Retired
        };
        assert_eq!(step(&mut h, &mut bus), expect, "lb at 0x{address:x}");
    }
}

#[test]
fn an_exact_match_is_any_byte_of_the_access() {
    // A word store at 0x1000 covers 0x1000–0x1003: tdata2 = 0x1000 and 0x1003 fire,
    // 0x0fff and 0x1004 do not (an exact match is one byte, not two).
    for (tdata2, fires) in [
        (0x1000, true),
        (0x1003, true),
        (0x0fff, false),
        (0x1004, false),
    ] {
        let mut words = li(5, 0x1000).to_vec();
        words.push(sw(0, 5, 0));
        let (mut h, mut bus) = hart(&words);
        arm(&mut h, 0, M | STORE, tdata2);
        h.set_csr(TCONTROL, MTE);
        for _ in 0..2 {
            assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
        }
        let kind = step(&mut h, &mut bus);
        assert_eq!(kind == StepKind::Exception(Exception::Trigger), fires);
    }
}

#[test]
fn a_store_trigger_ignores_loads() {
    let mut words = li(5, 0x1000).to_vec();
    words.extend([lw(6, 5, 0), sw(0, 5, 0)]);
    let (mut h, mut bus) = hart(&words);
    arm(&mut h, 0, M | STORE, 0x1000);
    arm(&mut h, 1, M | LOAD, 0x2000);
    h.set_csr(TCONTROL, MTE);
    for _ in 0..3 {
        assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step(&mut h, &mut bus),
        StepKind::Exception(Exception::Trigger)
    );
    h.set_csr(TSELECT, 1);
    assert_eq!(
        h.csr(TDATA1).unwrap() & HIT,
        0,
        "only the trigger that fired"
    );
}

#[test]
fn an_execute_trigger_fires_before_the_instruction() {
    // addi x6 at 0x8; a 4-byte instruction matches on either of its halves.
    for tdata2 in [0x8, 0xa] {
        let (mut h, mut bus) = hart(&[NOP, NOP, addi(6, 0, 7)]);
        arm(&mut h, 0, M | EXECUTE, tdata2);
        h.set_csr(TCONTROL, MTE);
        for _ in 0..2 {
            assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
        }
        assert_eq!(
            step(&mut h, &mut bus),
            StepKind::Exception(Exception::Trigger)
        );
        assert_eq!(h.csr(csr::MEPC), Some(8));
        assert_eq!(h.x(6), 0);
    }
}

#[test]
fn a_data_trigger_comes_before_misaligned_and_access_faults() {
    // Privileged spec §3.7 (exception priority): a load/store address breakpoint ranks
    // above address-misaligned and access-fault exceptions.
    let mut words = li(5, 0x1001).to_vec();
    words.push(lw(6, 5, 0)); // misaligned: the core traps them by default
    let (mut h, mut bus) = hart(&words);
    arm(&mut h, 0, M | LOAD, 0x1001);
    h.set_csr(TCONTROL, MTE);
    for _ in 0..2 {
        assert_eq!(step(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step(&mut h, &mut bus),
        StepKind::Exception(Exception::Trigger)
    );
}

#[test]
fn triggers_reset_with_the_hart() {
    let (mut h, _) = hart(&[]);
    arm(&mut h, 4, M | STORE, 0x1234);
    h.set_csr(TCONTROL, MTE);
    h.reset(0);
    assert_eq!(h.csr(TSELECT), Some(0));
    assert_eq!(h.csr(TCONTROL), Some(0));
    h.set_csr(TSELECT, 4);
    assert_eq!(h.csr(TDATA1), Some(FIXED));
    assert_eq!(h.csr(TDATA2), Some(0));
}
