//! Physical memory protection (Privileged Architecture, "Physical Memory Protection";
//! ESP32-C3 TRM v1.4 §1.8: 16 entries, 4-byte granularity, machine mode checked only
//! against locked entries, user mode denied where no entry matches).

mod common;

use common::asm::*;
use common::{Prog, li, machine, machine_with};
use simf_riscv::csr::{self, STATUS_MPP};
use simf_riscv::{Config, Exception, Hart, Mode, StepKind};

const R: u32 = 1;
const W: u32 = 2;
const X: u32 = 4;
const TOR: u32 = 1 << 3;
const NA4: u32 = 2 << 3;
const NAPOT: u32 = 3 << 3;
const L: u32 = 0x80;

/// A NAPOT pmpaddr for `size` bytes at `base` (size a power of two, at least 8).
fn napot(base: u32, size: u32) -> u32 {
    (base >> 2) | ((size >> 3) - 1)
}

/// Sets entry `n`'s configuration byte.
fn set_cfg(h: &mut Hart, n: usize, cfg: u32) {
    let id = csr::PMPCFG0 + (n / 4) as u16;
    let shift = 8 * (n % 4);
    let old = h.csr(id).unwrap();
    h.set_csr(id, (old & !(0xff << shift)) | cfg << shift);
}

/// Program: user code at 0x100 (the words), entry 15 lets user mode run 0x000–0x3ff.
fn user(words: &[u32]) -> (Hart, common::TestBus) {
    user_with(Config::default(), words)
}

fn user_with(config: Config, words: &[u32]) -> (Hart, common::TestBus) {
    let mut prog = Prog::new();
    prog.bytes.resize(0x100, 0);
    let prog = prog.all(words);
    let (mut h, mut bus) = machine_with(config, &prog);
    h.set_csr(csr::MTVEC, 0x800);
    h.set_csr(csr::PMPADDR0 + 15, napot(0, 0x400));
    set_cfg(&mut h, 15, NAPOT | X | R);
    // Enter user mode at 0x100 through MRET at 0x80.
    bus.ram.write(0x80, &MRET.to_le_bytes());
    h.set_pc(0x80);
    h.set_csr(csr::MEPC, 0x100);
    let status = h.csr(csr::MSTATUS).unwrap() & !STATUS_MPP;
    h.set_csr(csr::MSTATUS, status);
    h.step(&mut bus).unwrap();
    assert_eq!(h.mode(), Mode::User);
    (h, bus)
}

fn step_kind(h: &mut Hart, bus: &mut common::TestBus) -> StepKind {
    h.step(bus).unwrap().kind
}

#[test]
fn user_mode_with_no_matching_entry_is_denied() {
    let mut words = li(5, 0x1000).to_vec();
    words.push(lw(6, 5, 0));
    let (mut h, mut bus) = user(&words);
    for _ in 0..2 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step_kind(&mut h, &mut bus),
        StepKind::Exception(Exception::LoadAccess { address: 0x1000 })
    );
    assert_eq!(h.csr(csr::MCAUSE), Some(5));
    assert_eq!(h.csr(csr::MTVAL), Some(0x1000));
}

#[test]
fn napot_na4_and_tor_regions_grant_their_permissions() {
    // NAPOT 0x1000..0x1100: R only.
    let mut words = li(5, 0x1000).to_vec();
    words.extend([lw(6, 5, 0), sw(6, 5, 0)]);
    let (mut h, mut bus) = user(&words);
    h.set_csr(csr::PMPADDR0, napot(0x1000, 0x100));
    set_cfg(&mut h, 0, NAPOT | R);
    for _ in 0..3 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step_kind(&mut h, &mut bus),
        StepKind::Exception(Exception::StoreAccess { address: 0x1000 })
    );
    assert_eq!(h.csr(csr::MCAUSE), Some(7));

    // NA4 at 0x1200: R and W; nothing at 0x1204.
    let mut words = li(5, 0x1200).to_vec();
    words.extend([lw(6, 5, 0), sw(6, 5, 0), lw(6, 5, 4)]);
    let (mut h, mut bus) = user(&words);
    h.set_csr(csr::PMPADDR0 + 1, 0x1200 >> 2);
    set_cfg(&mut h, 1, NA4 | R | W);
    for _ in 0..4 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step_kind(&mut h, &mut bus),
        StepKind::Exception(Exception::LoadAccess { address: 0x1204 })
    );

    // TOR: entry 3 covers [pmpaddr2, pmpaddr3) = [0x2000, 0x2010).
    let mut words = li(5, 0x2000).to_vec();
    words.extend([sw(0, 5, 0), sw(0, 5, 12), sw(0, 5, 16)]);
    let (mut h, mut bus) = user(&words);
    h.set_csr(csr::PMPADDR0 + 2, 0x2000 >> 2);
    h.set_csr(csr::PMPADDR0 + 3, 0x2010 >> 2);
    set_cfg(&mut h, 3, TOR | W | R);
    for _ in 0..4 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step_kind(&mut h, &mut bus),
        StepKind::Exception(Exception::StoreAccess { address: 0x2010 })
    );
}

#[test]
fn tor_in_entry_0_starts_at_address_0() {
    let mut words = li(5, 0x800).to_vec();
    words.push(sw(0, 5, -4));
    let (mut h, mut bus) = user(&words);
    h.set_csr(csr::PMPADDR0, 0x800 >> 2);
    set_cfg(&mut h, 0, TOR | R | W | X);
    for _ in 0..3 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
}

#[test]
fn a_split_access_is_checked_part_by_part() {
    // A misaligned word split into bytes (the core's option), two inside the region and
    // two past its end: each part is checked on its own (Privileged Architecture §3.7.1,
    // "Physical Memory Protection": a misaligned access may be decomposed and some of its
    // parts succeed; the ESP32-C3's erratum CPU-863). The first refused byte faults,
    // mtval is its address, and nothing is loaded.
    let config = Config {
        misaligned: simf_riscv::Misaligned::Split,
        ..Config::default()
    };
    let mut words = li(5, 0x10fc).to_vec();
    words.extend([lw(6, 5, 0), lw(7, 5, 2), lw(7, 5, 3)]);
    let (mut h, mut bus) = user_with(config, &words);
    h.set_csr(csr::PMPADDR0, napot(0x1000, 0x100));
    set_cfg(&mut h, 0, NAPOT | R);
    for _ in 0..3 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step_kind(&mut h, &mut bus),
        StepKind::Exception(Exception::LoadAccess { address: 0x1100 })
    );
    assert_eq!(h.csr(csr::MTVAL), Some(0x1100));
    assert_eq!(h.x(7), 0);
}

#[test]
fn a_split_access_across_two_entries_that_allow_it_succeeds() {
    // Two adjacent NA4 entries, both R: a word at 0x1002 lies half in each. Checked part
    // by part it is allowed (O7 case (a)).
    let config = Config {
        misaligned: simf_riscv::Misaligned::Split,
        ..Config::default()
    };
    let mut words = li(5, 0x1002).to_vec();
    words.push(lw(6, 5, 0));
    let (mut h, mut bus) = user_with(config, &words);
    bus.ram
        .write(0x1000, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
    h.set_csr(csr::PMPADDR0, 0x1000 >> 2);
    set_cfg(&mut h, 0, NA4 | R);
    h.set_csr(csr::PMPADDR0 + 1, 0x1004 >> 2);
    set_cfg(&mut h, 1, NA4 | R);
    for _ in 0..3 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(h.x(6), 0x6655_4433);
}

#[test]
fn locked_adjacent_tor_regions_bind_machine_mode_part_by_part() {
    // The ESP32-C3's bootloader leaves locked TOR regions side by side (ESP-IDF
    // cpu_region_protect.c): here 0x1000–0x1004 R and 0x1004–0x1008 RW. In machine mode
    // a word load across them succeeds; a word store at 0x1002 faults at once, its first
    // two bytes being in the R-only region, and writes nothing.
    let config = Config {
        misaligned: simf_riscv::Misaligned::Split,
        ..Config::default()
    };
    let mut words = li(5, 0x1002).to_vec();
    words.extend(li(8, 0x0807_0605));
    words.extend([lw(6, 5, 0), sw(8, 5, 0)]);
    let prog = Prog::new().all(&words);
    let (mut h, mut bus) = machine_with(config, &prog);
    bus.ram
        .write(0x1000, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
    h.set_csr(csr::MTVEC, 0x800);
    h.set_csr(csr::PMPADDR0, 0x1000 >> 2);
    h.set_csr(csr::PMPADDR0 + 1, 0x1004 >> 2);
    h.set_csr(csr::PMPADDR0 + 2, 0x1008 >> 2);
    set_cfg(&mut h, 0, TOR | R | W | X | L);
    set_cfg(&mut h, 1, TOR | R | L);
    set_cfg(&mut h, 2, TOR | R | W | L);
    let n = words.len() - 2;
    for _ in 0..n {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired, "lw");
    assert_eq!(h.x(6), 0x6655_4433);
    assert_eq!(
        step_kind(&mut h, &mut bus),
        StepKind::Exception(Exception::StoreAccess { address: 0x1002 })
    );
    assert_eq!(
        bus.ram.bytes()[0x1000..0x1008],
        [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]
    );
}

#[test]
fn a_split_store_refused_in_its_second_part_leaves_the_first_written() {
    // O7 case (b): entry 0 lets user mode write 0x1000–0x1004 only; a word stored at
    // 0x1002 writes 0x1002 and 0x1003, then faults at 0x1004 (Privileged Architecture
    // §3.7.1: "a portion of a misaligned store that passes the PMP check may become
    // visible, even if another portion fails the PMP check").
    let config = Config {
        misaligned: simf_riscv::Misaligned::Split,
        ..Config::default()
    };
    let mut words = li(5, 0x1002).to_vec();
    words.extend(li(8, 0x0807_0605));
    words.push(sw(8, 5, 0));
    let (mut h, mut bus) = user_with(config, &words);
    h.set_csr(csr::PMPADDR0, 0x1000 >> 2);
    set_cfg(&mut h, 0, NA4 | R | W);
    for _ in 0..words.len() - 1 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step_kind(&mut h, &mut bus),
        StepKind::Exception(Exception::StoreAccess { address: 0x1004 })
    );
    assert_eq!(h.csr(csr::MTVAL), Some(0x1004));
    assert_eq!(bus.ram.bytes()[0x1000..0x1006], [0, 0, 0x05, 0x06, 0, 0]);
}

#[test]
fn user_fetches_need_x() {
    let mut words = li(5, 0x400).to_vec();
    words.push(jalr(0, 5, 0));
    let (mut h, mut bus) = user(&words);
    h.set_csr(csr::PMPADDR0, napot(0x400, 0x100));
    set_cfg(&mut h, 0, NAPOT | R | W);
    for _ in 0..3 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step_kind(&mut h, &mut bus),
        StepKind::Exception(Exception::InstructionAccess { address: 0x400 })
    );
    assert_eq!(h.csr(csr::MCAUSE), Some(1));
}

#[test]
fn machine_mode_is_checked_only_against_locked_entries() {
    let mut words = li(5, 0x1000).to_vec();
    words.extend([sw(0, 5, 0), sw(0, 5, 0x100)]);
    let (mut h, mut bus) = machine(&Prog::new().all(&words));
    h.set_csr(csr::MTVEC, 0x800);
    // Unlocked, no W: machine mode ignores it.
    h.set_csr(csr::PMPADDR0, napot(0x1000, 0x100));
    set_cfg(&mut h, 0, NAPOT | R);
    // Locked, no W.
    h.set_csr(csr::PMPADDR0 + 1, napot(0x1100, 0x100));
    set_cfg(&mut h, 1, NAPOT | R | L);
    for _ in 0..3 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
    assert_eq!(
        step_kind(&mut h, &mut bus),
        StepKind::Exception(Exception::StoreAccess { address: 0x1100 })
    );
}

#[test]
fn locked_entries_ignore_writes_until_reset() {
    let (mut h, _) = machine(&Prog::new());
    h.set_csr(csr::PMPADDR0, 0x100);
    h.set_csr(csr::PMPADDR0 + 1, 0x400);
    set_cfg(&mut h, 1, TOR | R | L);
    // Entry 1 is locked TOR: its own address and entry 0's are locked too.
    h.set_csr(csr::PMPADDR0 + 1, 0x800);
    h.set_csr(csr::PMPADDR0, 0x200);
    set_cfg(&mut h, 1, 0);
    assert_eq!(h.csr(csr::PMPADDR0 + 1), Some(0x400));
    assert_eq!(h.csr(csr::PMPADDR0), Some(0x100));
    assert_eq!((h.csr(csr::PMPCFG0).unwrap() >> 8) & 0xff, TOR | R | L);
    // The other bytes of the same pmpcfg stay writable.
    set_cfg(&mut h, 2, NA4 | R);
    assert_eq!((h.csr(csr::PMPCFG0).unwrap() >> 16) & 0xff, NA4 | R);
    h.reset(0);
    assert_eq!(h.csr(csr::PMPCFG0), Some(0));
    assert_eq!(h.csr(csr::PMPADDR0 + 1), Some(0));
}

#[test]
fn r0_w1_is_written_as_no_permission() {
    // R = 0 with W = 1 is reserved; R, W and X form one WARL field. SimF writes R = W = X
    // = 0 (keeping A and L), a legal value (the ESP32-C3's TRM is silent).
    let (mut h, _) = machine(&Prog::new());
    for (written, kept) in [
        (W | NAPOT, NAPOT),
        (W | X | TOR, TOR),
        (W | X | NA4 | L, NA4 | L),
        (R | W | NAPOT, R | W | NAPOT),
        (X | TOR, X | TOR),
    ] {
        h.reset(0);
        set_cfg(&mut h, 5, written);
        assert_eq!(
            (h.csr(csr::PMPCFG0 + 1).unwrap() >> 8) & 0xff,
            kept,
            "written 0x{written:02x}"
        );
    }
}

#[test]
fn fewer_entries_leave_the_rest_zero() {
    let config = Config {
        pmp_entries: 4,
        ..Config::default()
    };
    let (mut h, _) = machine_with(config, &Prog::new());
    assert!(h.set_csr(csr::PMPADDR0 + 5, 0x1234));
    assert_eq!(h.csr(csr::PMPADDR0 + 5), Some(0));
    assert!(h.set_csr(csr::PMPCFG0 + 1, 0x1f1f_1f1f));
    assert_eq!(h.csr(csr::PMPCFG0 + 1), Some(0));
    assert!(h.set_csr(csr::PMPCFG0, 0x1f1f_1f1f));
    assert_eq!(h.csr(csr::PMPCFG0), Some(0x1f1f_1f1f));
}

#[test]
fn pmpaddr_holds_bits_33_to_2_of_a_32_bit_address() {
    // RV32: pmpaddr holds bits 33:2 of a 34-bit physical address, all 32 writable.
    let (mut h, _) = machine(&Prog::new());
    h.set_csr(csr::PMPADDR0, 0xffff_ffff);
    assert_eq!(h.csr(csr::PMPADDR0), Some(0xffff_ffff));
}

#[test]
fn the_lowest_numbered_matching_entry_decides() {
    // Entry 0 read-only and entry 1 read-write over the same bytes: entry 0 decides, so a
    // store fails (the specification's priority; the ESP32-C3's TRM would grant it, see
    // pmp.rs). With the order reversed the store succeeds.
    let mut words = li(5, 0x1000).to_vec();
    words.push(sw(0, 5, 0));
    for (first, second, refused) in [(R, R | W, true), (R | W, R, false)] {
        let (mut h, mut bus) = user(&words);
        h.set_csr(csr::PMPADDR0, napot(0x1000, 0x100));
        h.set_csr(csr::PMPADDR0 + 1, napot(0x1000, 0x100));
        set_cfg(&mut h, 0, NAPOT | first);
        set_cfg(&mut h, 1, NAPOT | second);
        for _ in 0..2 {
            assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
        }
        let expect = if refused {
            StepKind::Exception(Exception::StoreAccess { address: 0x1000 })
        } else {
            StepKind::Retired
        };
        assert_eq!(step_kind(&mut h, &mut bus), expect);
    }
}

#[test]
fn an_empty_tor_region_matches_nothing() {
    // pmpaddr0 = pmpaddr1: entry 1's TOR region is empty and must not catch an access
    // that crosses its address; entry 2 grants it (a split misaligned word).
    let config = Config {
        misaligned: simf_riscv::Misaligned::Split,
        ..Config::default()
    };
    let mut words = li(5, 0x10fe).to_vec();
    words.push(lw(6, 5, 0));
    let (mut h, mut bus) = user_with(config, &words);
    h.set_csr(csr::PMPADDR0, 0x1100 >> 2);
    h.set_csr(csr::PMPADDR0 + 1, 0x1100 >> 2);
    set_cfg(&mut h, 1, TOR);
    h.set_csr(csr::PMPADDR0 + 2, napot(0x1000, 0x1000));
    set_cfg(&mut h, 2, NAPOT | R | W);
    for _ in 0..3 {
        assert_eq!(step_kind(&mut h, &mut bus), StepKind::Retired);
    }
}

#[test]
fn a_locked_entry_above_locks_this_address_only_if_it_is_tor() {
    let (mut h, _) = machine(&Prog::new());
    h.set_csr(csr::PMPADDR0 + 1, napot(0x1000, 0x100));
    set_cfg(&mut h, 1, NAPOT | R | L);
    assert!(h.set_csr(csr::PMPADDR0, 0x123));
    assert_eq!(
        h.csr(csr::PMPADDR0),
        Some(0x123),
        "NAPOT above: entry 0 stays writable"
    );
}

#[test]
fn data_allowed_answers_as_a_load_or_store_would() {
    let (mut h, _) = machine(&Prog::new());
    h.set_csr(csr::PMPADDR0, napot(0x1000, 0x100));
    set_cfg(&mut h, 0, NAPOT | R);
    // Machine mode, entry not locked: everything.
    assert!(h.data_allowed(0x1000, 4, true));
    set_cfg(&mut h, 0, NAPOT | R | L);
    assert!(h.data_allowed(0x1000, 4, false));
    assert!(!h.data_allowed(0x1000, 4, true));
    assert!(!h.data_allowed(0x10fe, 4, false), "partly outside");
    assert!(
        h.data_allowed(0x2000, 4, true),
        "no entry: machine mode may"
    );
    assert!(!h.data_allowed(0xffff_fffe, 4, false), "past the top");
}
