//! Loads and stores: widths, sign and zero extension, misaligned accesses (trapped or
//! split, the core's two options), and access faults from the bus.

mod common;

use common::asm::*;
use common::{Prog, RAM, li, machine, machine_with, run_all};
use simf_riscv::{Bus, Config, Exception, Misaligned, StepKind, Width};

fn with_data(words: &[u32], data_at: u32, data: &[u8]) -> (simf_riscv::Hart, common::TestBus) {
    let (h, mut bus) = machine(&Prog::new().all(words));
    bus.ram.write(data_at, data);
    (h, bus)
}

#[test]
fn loads_extend_by_width_and_sign() {
    let mut words = li(5, 0x100).to_vec();
    words.extend([
        lb(6, 5, 0),
        lbu(7, 5, 0),
        lh(8, 5, 0),
        lhu(9, 5, 0),
        lw(10, 5, 0),
        lb(11, 5, 3),
    ]);
    let (mut h, mut bus) = with_data(&words, 0x100, &[0x80, 0xff, 0x34, 0x12]);
    run_all(&mut h, &mut bus, words.len());
    assert_eq!(h.x(6), 0xffff_ff80);
    assert_eq!(h.x(7), 0x80);
    assert_eq!(h.x(8), 0xffff_ff80);
    assert_eq!(h.x(9), 0xff80);
    assert_eq!(h.x(10), 0x1234_ff80);
    assert_eq!(h.x(11), 0x12);
}

#[test]
fn stores_write_only_their_width() {
    let mut words = li(5, 0x200).to_vec();
    words.extend(li(6, 0xa1b2_c3d4));
    words.extend([sw(6, 5, 0), sb(6, 5, 4), sh(6, 5, 6), sh(6, 5, -2)]);
    let (mut h, mut bus) = with_data(&words, 0x1fc, &[0xee; 16]);
    run_all(&mut h, &mut bus, words.len());
    let mut got = [0; 12];
    got.copy_from_slice(&bus.ram.bytes()[0x1fc..0x208]);
    assert_eq!(
        got,
        [
            0xee, 0xee, 0xd4, 0xc3, 0xd4, 0xc3, 0xb2, 0xa1, 0xd4, 0xee, 0xd4, 0xc3
        ]
    );
}

#[test]
fn negative_offsets_and_wraparound_addresses() {
    // x5 = 0x104, lw x6, -4(x5) reads 0x100.
    let mut words = li(5, 0x104).to_vec();
    words.push(lw(6, 5, -4));
    let (mut h, mut bus) = with_data(&words, 0x100, &[1, 2, 3, 4]);
    run_all(&mut h, &mut bus, words.len());
    assert_eq!(h.x(6), 0x0403_0201);
}

#[test]
fn misaligned_accesses_trap_by_default_with_the_address() {
    for (insn, exc) in [
        (lw(6, 5, 1), Exception::LoadMisaligned { address: 0x101 }),
        (lh(6, 5, 3), Exception::LoadMisaligned { address: 0x103 }),
        (lhu(6, 5, 1), Exception::LoadMisaligned { address: 0x101 }),
        (sw(6, 5, 2), Exception::StoreMisaligned { address: 0x102 }),
        (sh(6, 5, 1), Exception::StoreMisaligned { address: 0x101 }),
    ] {
        let mut words = li(5, 0x100).to_vec();
        words.push(insn);
        let (mut h, mut bus) = machine(&Prog::new().all(&words));
        run_all(&mut h, &mut bus, 2);
        let step = h.step(&mut bus).unwrap();
        assert_eq!(step.kind, StepKind::Exception(exc));
        // Nothing was written.
        assert!(bus.ram.bytes()[0x100..0x108].iter().all(|b| *b == 0));
    }
    // Bytes are never misaligned.
    let mut words = li(5, 0x101).to_vec();
    words.extend([lb(6, 5, 0), sb(6, 5, 2)]);
    let (mut h, mut bus) = machine(&Prog::new().all(&words));
    run_all(&mut h, &mut bus, words.len());
}

#[test]
fn misaligned_accesses_are_split_into_bytes_when_configured() {
    let config = Config {
        misaligned: Misaligned::Split,
        ..Config::default()
    };
    let mut words = li(5, 0x101).to_vec();
    words.extend(li(6, 0x1122_3344));
    words.extend([sw(6, 5, 0), lw(7, 5, 0), lh(8, 5, 2), lhu(9, 5, 0)]);
    let (mut h, mut bus) = machine_with(config, &Prog::new().all(&words));
    run_all(&mut h, &mut bus, words.len());
    assert_eq!(
        &bus.ram.bytes()[0x100..0x106],
        &[0, 0x44, 0x33, 0x22, 0x11, 0]
    );
    assert_eq!(h.x(7), 0x1122_3344);
    assert_eq!(h.x(8), 0x1122);
    assert_eq!(h.x(9), 0x3344);
}

#[test]
fn bus_faults_become_access_faults_with_the_address() {
    let end = RAM as u32;
    for (insn, exc) in [
        (lw(6, 5, 0), Exception::LoadAccess { address: end }),
        (lb(6, 5, 0), Exception::LoadAccess { address: end }),
        (sw(6, 5, 0), Exception::StoreAccess { address: end }),
        (sh(6, 5, 0), Exception::StoreAccess { address: end }),
    ] {
        let mut words = li(5, end).to_vec();
        words.push(insn);
        let (mut h, mut bus) = machine(&Prog::new().all(&words));
        run_all(&mut h, &mut bus, 2);
        let step = h.step(&mut bus).unwrap();
        assert_eq!(step.kind, StepKind::Exception(exc));
        assert_eq!(h.x(6), 0, "the destination is not written");
    }
}

#[test]
fn a_fetch_from_outside_memory_is_an_instruction_access_fault() {
    let mut words = li(5, RAM as u32).to_vec();
    words.push(jalr(0, 5, 0));
    let (mut h, mut bus) = machine(&Prog::new().all(&words));
    run_all(&mut h, &mut bus, 3);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(
        step.kind,
        StepKind::Exception(Exception::InstructionAccess {
            address: RAM as u32
        })
    );
}

#[test]
fn a_32_bit_instruction_straddling_the_end_faults_at_its_second_half() {
    // A 32-bit instruction whose second half lies past the end of RAM: mtval is the address
    // of the half that faulted, mepc the instruction's start.
    let start = RAM as u32 - 2;
    let mut words = li(5, start).to_vec();
    words.push(jalr(0, 5, 0));
    let (mut h, mut bus) = machine(&Prog::new().all(&words));
    bus.ram.write(start, &[0x13, 0x00]); // the low half of a NOP
    run_all(&mut h, &mut bus, 3);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(
        step.kind,
        StepKind::Exception(Exception::InstructionAccess {
            address: RAM as u32
        })
    );
    assert_eq!(h.csr(simf_riscv::csr::MEPC), Some(start));
}

#[test]
fn ram_reads_and_writes_little_endian() {
    let mut ram = simf_riscv::Ram::new(0x4000, 16);
    ram.store(0x4004, Width::Word, 0xdead_beef).unwrap();
    assert_eq!(ram.load(0x4004, Width::Half).unwrap(), 0xbeef);
    assert_eq!(ram.load(0x4007, Width::Byte).unwrap(), 0xde);
    assert_eq!(ram.fetch(0x4006).unwrap(), 0xdead);
    assert!(ram.load(0x3fff, Width::Byte).is_err());
    assert!(ram.load(0x400e, Width::Word).is_err());
    assert!(ram.store(0x4010, Width::Byte, 0).is_err());
}

#[test]
fn a_split_access_that_faults_reports_the_byte_that_faulted() {
    // The Privileged Architecture: mtval holds "the portion of the access that caused the
    // fault". A word at the last two bytes of RAM: bytes +2 and +3 lie outside.
    let config = Config {
        misaligned: Misaligned::Split,
        ..Config::default()
    };
    let start = RAM as u32 - 2;
    for (insn, exc) in [
        (
            lw(6, 5, 0),
            Exception::LoadAccess {
                address: RAM as u32,
            },
        ),
        (
            sw(6, 5, 0),
            Exception::StoreAccess {
                address: RAM as u32,
            },
        ),
    ] {
        let (mut h, mut bus) = machine_with(config.clone(), &Prog::new().i(insn));
        h.set_x(5, start);
        let step = h.step(&mut bus).unwrap();
        assert_eq!(step.kind, StepKind::Exception(exc));
    }
}
