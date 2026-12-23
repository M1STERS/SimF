//! The EEPROM on its own (DS40002061B §8.4): the write sequence (EEMPE, then EEPE within
//! four cycles), Table 8-1's times by EEPM mode (in seconds, from the clock source's
//! frequency), the CPU halts after EEPE and EERE, what a write in progress refuses, the
//! EE_READY interrupt, and the rulings of the 7g2a plan (C1–C6).
//!
//! The chip runs undivided at 16 MHz unless set: cycle k spans ticks 2k to 2k + 2, so
//! 3.4 ms is 54 400 cycles and 1.8 ms 28 800.

mod common;

use common::timing::next_interrupt;
use common::*;
use simf_avr::{Avr, AvrError, EEPROM_BYTES, Step, Warning};

// I/O addresses (OUT, SBI) and data addresses (`data`).
const EECR_IO: u8 = 0x1f;
const EEDR_IO: u8 = 0x20;
const EEARL_IO: u8 = 0x21;
const EEARH_IO: u8 = 0x22;
const EECR: u16 = 0x3f;
const EEDR: u16 = 0x40;
const EEARL: u16 = 0x41;
const EEARH: u16 = 0x42;
const SMCR_IO: u8 = 0x33;

// EECR's bits.
const EERE: u8 = 0;
const EEPE: u8 = 1;
const EEMPE: u8 = 2;
const EERIE: u8 = 3;

/// EE_READY: Table 12-6's vector No. 23 at word 0x002C.
const EE_READY: usize = 0x2c / 2;

const ATOMIC: u64 = 54_400;
const SPLIT: u64 = 28_800;

/// `ldi r16, value` + `out io, r16`: two words, two cycles.
fn put(io: u8, value: u8) -> [u16; 2] {
    [ldi(16, value), out(io, 16)]
}

/// EEAR = `address` and EEDR = `data`: six cycles (ends at cycle 6 from 0).
fn select(address: u16, data: u8) -> Vec<u16> {
    let mut words = Vec::new();
    words.extend(put(EEARL_IO, address as u8));
    words.extend(put(EEARH_IO, (address >> 8) as u8));
    words.extend(put(EEDR_IO, data));
    words
}

/// `words`, then 16 000 NOPs and an RJMP back to them: an instruction starts at every
/// cycle but those inside the RJMP, one every 16 002 cycles from the sled's end (cycles
/// 16 001 + 16 002·k after the sled starts, none of those the tests look at: `run_to`
/// checks).
fn run(words: &[u16]) -> Avr {
    let mut all = words.to_vec();
    all.extend(vec![nop(); 16_000]);
    all.push(rjmp(-16_001));
    avr(&all)
}

/// Runs until an instruction starts at cycle `cycle`, which one must.
fn run_to(avr: &mut Avr, cycle: u64) {
    common::timing::run_to(avr, cycle);
    assert_eq!(
        avr.ticks(),
        2 * cycle,
        "no instruction starts at cycle {cycle}"
    );
}

/// Steps until the instruction executing ends at or after cycle `cycle`; returns the
/// cycle each step started at.
fn step_starts(avr: &mut Avr, cycle: u64) -> Vec<u64> {
    let mut starts = Vec::new();
    while avr.ticks() < 2 * cycle {
        starts.push(avr.ticks() / 2);
        avr.step().unwrap();
    }
    starts
}

#[test]
fn a_write_sequence_programs_the_byte_and_eepe_clears_after_3_4_ms() {
    // EEAR 0x112, EEDR 0xAB (to cycle 6); SBI EEMPE (to 8); SBI EEPE (to 10): the write
    // starts at 10, the CPU halts two cycles, the next instruction starts at 12.
    let mut words = select(0x112, 0xab);
    words.push(sbi(EECR_IO, EEMPE));
    words.push(sbi(EECR_IO, EEPE));
    let mut avr = run(&words);
    let starts = step_starts(&mut avr, 13);
    assert_eq!(starts, [0, 1, 2, 3, 4, 5, 6, 8, 12]);
    assert_eq!(avr.data(EEARL), 0x12);
    assert_eq!(avr.data(EEARH), 0x01);
    // EEPE reads 1 until the write ends, 3.4 ms after it started.
    run_to(&mut avr, 10 + ATOMIC - 1);
    assert_eq!(avr.data(EECR), 1 << EEPE);
    run_to(&mut avr, 10 + ATOMIC);
    assert_eq!(avr.data(EECR), 0);
    assert_eq!(avr.eeprom()[0x112], 0xab);
    assert_eq!(avr.eeprom()[0x111], 0xff);
    assert_eq!(avr.eeprom()[0x113], 0xff);
}

#[test]
fn eempe_reads_1_for_four_cycles_and_eepe_must_end_within_them() {
    // SBI EEMPE ends at 8: EEMPE reads 1 at cycles 8 to 11 and 0 from 12.
    let mut words = select(5, 0x42);
    words.push(sbi(EECR_IO, EEMPE));
    words.extend(vec![nop(); 6]);
    let mut avr = run(&words);
    run_to(&mut avr, 8);
    assert_eq!(avr.data(EECR), 1 << EEMPE);
    run_to(&mut avr, 11);
    assert_eq!(avr.data(EECR), 1 << EEMPE);
    run_to(&mut avr, 12);
    assert_eq!(avr.data(EECR), 0);

    // SBI EEPE ending exactly four cycles after EEMPE's store (8 + 4 = 12) writes.
    let mut words = select(5, 0x42);
    words.push(sbi(EECR_IO, EEMPE));
    words.extend([nop(), nop()]);
    words.push(sbi(EECR_IO, EEPE));
    let mut avr = run(&words);
    run_to(&mut avr, 15);
    assert_eq!(avr.data(EECR) & 1 << EEPE, 1 << EEPE);
    run_to(&mut avr, 12 + ATOMIC);
    assert_eq!(avr.eeprom()[5], 0x42);

    // One cycle later (ending at 13) nothing is written, and the CPU does not halt.
    let mut words = select(5, 0x42);
    words.push(sbi(EECR_IO, EEMPE));
    words.extend([nop(), nop(), nop()]);
    words.push(sbi(EECR_IO, EEPE));
    let mut avr = run(&words);
    let starts = step_starts(&mut avr, 14);
    // SBI EEPE from 11 to 13, then a NOP at 13 (no halt).
    assert_eq!(starts.last(), Some(&13));
    assert_eq!(avr.ticks(), 2 * 14);
    assert_eq!(avr.data(EECR), 0);
    run_to(&mut avr, 15 + ATOMIC);
    assert_eq!(avr.eeprom()[5], 0xff);
}

#[test]
fn a_store_of_eempe_and_eepe_in_the_window_starts_the_write() {
    // SBI EEMPE ends at 8 (the window to 12); an OUT of EEMPE and EEPE ending at 10 (as
    // a read-modify-write of EECR in the window writes back) starts the write there: the
    // CPU halts two cycles, and EEPE reads 1 for 3.4 ms (C15).
    let mut words = select(5, 0x42);
    words.push(sbi(EECR_IO, EEMPE));
    words.extend(put(EECR_IO, 1 << EEMPE | 1 << EEPE));
    let mut avr = run(&words);
    let starts = step_starts(&mut avr, 13);
    assert_eq!(starts, [0, 1, 2, 3, 4, 5, 6, 8, 9, 12]);
    assert_eq!(avr.eeprom()[5], 0x42);
    run_to(&mut avr, 10 + ATOMIC - 1);
    assert_eq!(avr.data(EECR), 1 << EEPE);
    run_to(&mut avr, 10 + ATOMIC);
    assert_eq!(avr.data(EECR), 0);
}

#[test]
fn eearh_keeps_eear9_and_eear8_only() {
    // EEARH written 0xFF reads 0x03 (1 KB: EEAR9:8); EERE (ending at 6) then reads the
    // byte at 0x310, and the next instruction starts after the halt, at 10.
    let mut words = put(EEARL_IO, 0x10).to_vec();
    words.extend(put(EEARH_IO, 0xff));
    words.push(sbi(EECR_IO, EERE));
    let mut avr = run(&words);
    let mut image = vec![0xff; EEPROM_BYTES];
    image[0x310] = 0x3c;
    avr.load_eeprom(&image);
    run_to(&mut avr, 10);
    assert_eq!(avr.data(EEARH), 0x03);
    assert_eq!(avr.data(EEDR), 0x3c);
}

#[test]
fn eempe_set_again_in_its_window_neither_extends_nor_closes_it() {
    // SBI EEMPE ends at 8 (the window to 12), and again at 10: an SBI EEPE ending at 12
    // still writes.
    let mut words = select(5, 0x42);
    words.extend([sbi(EECR_IO, EEMPE), sbi(EECR_IO, EEMPE), sbi(EECR_IO, EEPE)]);
    let mut avr = run(&words);
    run_to(&mut avr, 15);
    assert_eq!(avr.data(EECR), 1 << EEPE);
    assert_eq!(avr.eeprom()[5], 0x42);
    // With a NOP before it, the SBI EEPE ends at 13: too late, nothing is written.
    let mut words = select(5, 0x42);
    words.extend([
        sbi(EECR_IO, EEMPE),
        sbi(EECR_IO, EEMPE),
        nop(),
        sbi(EECR_IO, EEPE),
    ]);
    let mut avr = run(&words);
    run_to(&mut avr, 15);
    assert_eq!(avr.data(EECR), 0);
    assert_eq!(avr.eeprom()[5], 0xff);
}

#[test]
fn eepe_without_eempe_writes_nothing_and_both_at_once_only_open_the_window() {
    // EEPE alone.
    let mut words = select(7, 0x00);
    words.push(sbi(EECR_IO, EEPE));
    let mut avr = run(&words);
    let starts = step_starts(&mut avr, 9);
    assert_eq!(starts, [0, 1, 2, 3, 4, 5, 6, 8]);
    assert_eq!(avr.data(EECR), 0);
    run_to(&mut avr, 8 + ATOMIC);
    assert_eq!(avr.eeprom()[7], 0xff);

    // EEMPE and EEPE in one store (LDI + OUT ends at 8): the window opens (C2); an SBI
    // EEPE ending at 10 then writes.
    let mut words = select(7, 0x00);
    words.extend(put(EECR_IO, 1 << EEMPE | 1 << EEPE));
    words.push(sbi(EECR_IO, EEPE));
    let mut avr = run(&words);
    run_to(&mut avr, 8);
    assert_eq!(avr.data(EECR), 1 << EEMPE);
    let starts = step_starts(&mut avr, 13);
    assert_eq!(starts, [8, 12]);
    run_to(&mut avr, 10 + ATOMIC);
    assert_eq!(avr.eeprom()[7], 0x00);
}

/// EEPM = `mode` (cycles 6–8), then the sequence: the write starts at 12.
fn write_in_mode(mode: u8, address: u16, data: u8, preload: Option<u8>) -> Avr {
    let mut words = select(address, data);
    words.extend(put(EECR_IO, mode << 4));
    words.push(sbi(EECR_IO, EEMPE));
    words.push(sbi(EECR_IO, EEPE));
    let mut avr = run(&words);
    if let Some(byte) = preload {
        let mut image = vec![0xff; EEPROM_BYTES];
        image[address as usize] = byte;
        avr.load_eeprom(&image);
    }
    avr
}

#[test]
fn each_mode_takes_its_table_8_1_time() {
    // Erase only (EEPM 01): 1.8 ms, the byte erased.
    let mut avr = write_in_mode(0b01, 3, 0x55, Some(0x00));
    run_to(&mut avr, 12 + SPLIT - 1);
    assert_eq!(avr.data(EECR), 0b01 << 4 | 1 << EEPE);
    run_to(&mut avr, 12 + SPLIT);
    assert_eq!(avr.data(EECR), 0b01 << 4);
    assert_eq!(avr.eeprom()[3], 0xff);

    // Write only (EEPM 10) onto an erased byte: 1.8 ms, EEDR written.
    let mut avr = write_in_mode(0b10, 3, 0x55, None);
    run_to(&mut avr, 12 + SPLIT - 1);
    assert_eq!(avr.data(EECR) & 1 << EEPE, 1 << EEPE);
    run_to(&mut avr, 12 + SPLIT);
    assert_eq!(avr.data(EECR), 0b10 << 4);
    assert_eq!(avr.eeprom()[3], 0x55);

    // Atomic (EEPM 00) over a programmed byte: 3.4 ms.
    let mut avr = write_in_mode(0b00, 3, 0x55, Some(0x0f));
    run_to(&mut avr, 12 + ATOMIC - 1);
    assert_eq!(avr.data(EECR), 1 << EEPE);
    run_to(&mut avr, 12 + ATOMIC);
    assert_eq!(avr.data(EECR), 0);
    assert_eq!(avr.eeprom()[3], 0x55);
}

#[test]
fn the_times_are_in_seconds_whatever_the_clock() {
    // At 8 MHz a tick is 62.5 ns: 3.4 ms is 54 400 ticks, 27 200 cycles.
    let mut avr = write_in_mode(0b00, 9, 0x66, None);
    avr.set_clock_hz(8e6);
    run_to(&mut avr, 12 + 27_200 - 1);
    assert_eq!(avr.data(EECR), 1 << EEPE);
    run_to(&mut avr, 12 + 27_200);
    assert_eq!(avr.data(EECR), 0);
    // And 1.8 ms at 8 MHz: 14 400 cycles.
    let mut avr = write_in_mode(0b01, 9, 0x66, None);
    avr.set_clock_hz(8e6);
    run_to(&mut avr, 12 + 14_400 - 1);
    assert_ne!(avr.data(EECR) & 1 << EEPE, 0);
    run_to(&mut avr, 12 + 14_400);
    assert_eq!(avr.data(EECR) & 1 << EEPE, 0);
    // At 11.0592 MHz 3.4 ms are 75 202.56 ticks: the write takes 75 203, the first tick
    // at or after its end. From tick 24 to 75 227: EEPE reads 1 at cycle 37 613 (tick
    // 75 226) and 0 at 37 614.
    let mut avr = write_in_mode(0b00, 9, 0x66, None);
    avr.set_clock_hz(11.0592e6);
    run_to(&mut avr, 37_613);
    assert_eq!(avr.data(EECR), 1 << EEPE);
    run_to(&mut avr, 37_614);
    assert_eq!(avr.data(EECR), 0);
}

#[test]
fn writing_only_onto_a_bit_that_is_not_erased_is_an_error() {
    // 0x0F programmed; EEDR 0xF0 needs four bits to go 0 → 1, which write only cannot do
    // and the datasheet does not say what the byte becomes (C5).
    let mut avr = write_in_mode(0b10, 3, 0xf0, Some(0x0f));
    let error = (0..20)
        .find_map(|_| avr.step().err())
        .expect("the write-only onto 0x0F is refused");
    let text = error.to_string();
    match error {
        AvrError::Unspecified { what, .. } => {
            assert!(what.contains("write only"), "{what}");
            assert!(what.contains("Table 8-1"), "{what}");
        }
        e => panic!("{e:?}"),
    }
    // The datasheet is silent here: the message does not say it forbids it.
    assert!(!text.contains("does not allow"), "{text}");
    // A write only that clears bits of a byte is fine: 0x0F → 0x05.
    let mut avr = write_in_mode(0b10, 3, 0x05, Some(0x0f));
    run_to(&mut avr, 12 + SPLIT);
    assert_eq!(avr.eeprom()[3], 0x05);
}

#[test]
fn eepm_11_is_reserved() {
    let mut avr = run(&put(EECR_IO, 0b11 << 4));
    avr.step().unwrap();
    match avr.step() {
        Err(AvrError::Reserved { what, .. }) => assert!(what.contains("EEPM"), "{what}"),
        r => panic!("{r:?}"),
    }
}

#[test]
fn a_read_puts_the_byte_in_eedr_and_halts_four_cycles() {
    // EEAR 0x3FF (cycles 0–4), SBI EERE (to 6), then IN r17, EEDR at 10.
    let mut words = Vec::new();
    words.extend(put(EEARL_IO, 0xff));
    words.extend(put(EEARH_IO, 0x03));
    words.push(sbi(EECR_IO, EERE));
    words.push(in_(17, EEDR_IO));
    let mut avr = run(&words);
    let mut image = vec![0xff; EEPROM_BYTES];
    image[0x3ff] = 0x99;
    avr.load_eeprom(&image);
    let starts = step_starts(&mut avr, 11);
    assert_eq!(starts, [0, 1, 2, 3, 4, 10]);
    assert_eq!(avr.register(17), 0x99);
    assert_eq!(avr.data(EEDR), 0x99);
    // EERE reads 0.
    assert_eq!(avr.data(EECR), 0);
    // EEAR's bits 15:10 are not there: EEARH keeps EEAR9:8.
    assert_eq!(avr.data(EEARH), 0x03);
}

#[test]
fn eear_and_eeprom_reads_wait_for_a_write_in_progress_and_say_so() {
    // A write of 0x11 to 0x020 from 10; at 12 SBI EERE, then EEARL = 0x30, both refused
    // with a warning (the datasheet: "neither possible to read the EEPROM, nor to change
    // the EEAR Register"); EEPM written while EEPE is set is ignored.
    let mut words = select(0x020, 0x11);
    words.push(sbi(EECR_IO, EEMPE));
    words.push(sbi(EECR_IO, EEPE));
    words.push(sbi(EECR_IO, EERE)); // 12 → 14, no halt
    words.extend(put(EEARL_IO, 0x30)); // 14 → 16
    words.extend(put(EECR_IO, 0b01 << 4)); // 16 → 18
    words.push(in_(17, EEDR_IO)); // 18
    words.push(sbi(EECR_IO, EERE)); // 19: again, with no second warning
    let mut avr = run(&words);
    let mut image = vec![0xff; EEPROM_BYTES];
    image[0x30] = 0x77;
    avr.load_eeprom(&image);
    let starts = step_starts(&mut avr, 21);
    assert_eq!(&starts[8..], [12, 14, 15, 16, 17, 18, 19]);
    assert_eq!(avr.register(17), 0x11, "EEDR keeps the byte being written");
    assert_eq!(avr.data(EEARL), 0x20);
    assert_eq!(avr.data(EECR), 1 << EEPE);
    let warnings = avr.take_warnings();
    let registers: Vec<&str> = warnings
        .iter()
        .map(|w| match w {
            Warning::Eeprom { register, .. } => *register,
            w => panic!("{w:?}"),
        })
        .collect();
    assert_eq!(registers, ["EECR", "EEARL"]);
    assert_eq!(warnings[0].ticks(), 2 * 12);
    assert_eq!(warnings[1].ticks(), 2 * 15);
    // The write ends as it would have.
    run_to(&mut avr, 10 + ATOMIC);
    assert_eq!(avr.data(EECR), 0);
    assert_eq!(avr.eeprom()[0x20], 0x11);
    assert_eq!(avr.eeprom()[0x30], 0x77);
}

#[test]
fn eepe_set_again_during_a_write_is_ignored() {
    // A second sequence at 12–16 writes nothing and does not halt: the first write ends
    // at 10 + 3.4 ms with its byte.
    let mut words = select(0x020, 0x11);
    words.push(sbi(EECR_IO, EEMPE));
    words.push(sbi(EECR_IO, EEPE));
    words.push(sbi(EECR_IO, EEMPE)); // 12 → 14
    words.push(sbi(EECR_IO, EEPE)); // 14 → 16
    let mut avr = run(&words);
    let starts = step_starts(&mut avr, 17);
    assert_eq!(&starts[8..], [12, 14, 16]);
    run_to(&mut avr, 10 + ATOMIC);
    assert_eq!(avr.data(EECR), 0);
}

#[test]
fn eedr_written_during_a_write_is_an_error() {
    let mut words = select(0x020, 0x11);
    words.push(sbi(EECR_IO, EEMPE));
    words.push(sbi(EECR_IO, EEPE));
    words.extend(put(EEDR_IO, 0x22));
    let mut avr = run(&words);
    let error = (0..20).find_map(|_| avr.step().err()).expect("refused");
    let text = error.to_string();
    match error {
        AvrError::Unspecified { what, .. } => assert!(what.contains("EEDR"), "{what}"),
        e => panic!("{e:?}"),
    }
    assert!(
        text.starts_with("at 0x") && !text.contains("does not allow"),
        "{text}"
    );
}

#[test]
fn ee_ready_requests_its_interrupt_while_no_write_runs() {
    // EERIE with I set and no write: the interrupt is taken at once (a level, no flag).
    let main = [ldi(16, 1 << EERIE), out(EECR_IO, 16), sei(), nop(), nop()];
    let mut avr = with_vectors(&main, &[(EE_READY, &[cli(), rjmp(-1)])]);
    let (vector, at) = next_interrupt(&mut avr, 10);
    assert_eq!(vector, EE_READY);
    // LDI, OUT (to 2), SEI (to 3), one more instruction (to 4).
    assert_eq!(at, 4);
    // Entering it clears nothing: EERIE is still set.
    assert_eq!(avr.data(EECR), 1 << EERIE);
}

#[test]
fn ee_ready_wakes_idle_when_the_write_ends() {
    // A write from 12 to 12 + 3.4 ms with EERIE set, then SEI and SLEEP (Idle): the
    // interrupt wakes it at the write's end.
    let mut main = select(0x001, 0x5a);
    main.extend(put(SMCR_IO, 1)); // to 8
    main.push(sbi(EECR_IO, EEMPE)); // to 10
    main.push(sbi(EECR_IO, EEPE)); // to 12, halt to 14
    main.extend(put(EECR_IO, 1 << EERIE)); // to 16
    main.push(sei()); // to 17
    main.push(sleep()); // to 18
    let mut avr = with_vectors(&main, &[(EE_READY, &[cli(), rjmp(-1)])]);
    // On its own, the step after SLEEP waits, wakes and enters the interrupt: four
    // cycles to wake and four to enter it, from the write's end.
    let mut entered = None;
    for _ in 0..40 {
        match avr.step().unwrap() {
            Step::Interrupt(v) => {
                entered = Some((v, avr.ticks() / 2));
                break;
            }
            Step::Asleep => panic!("asleep with nothing to wake it"),
            _ => {}
        }
    }
    assert_eq!(entered, Some((EE_READY, 12 + ATOMIC + 8)));
    assert_eq!(avr.eeprom()[1], 0x5a);
}

#[test]
fn the_contents_survive_a_reset_and_load_eeprom_sets_them() {
    let mut words = select(0x200, 0x3c);
    words.push(sbi(EECR_IO, EEMPE));
    words.push(sbi(EECR_IO, EEPE));
    let mut avr = run(&words);
    let mut image = vec![0xff; EEPROM_BYTES];
    image[0] = 1;
    avr.load_eeprom(&image);
    run_to(&mut avr, 10 + ATOMIC);
    avr.reset();
    assert_eq!(avr.eeprom()[0], 1);
    assert_eq!(avr.eeprom()[0x200], 0x3c);
    for address in [EECR, EEDR, EEARL, EEARH] {
        assert_eq!(avr.data(address), 0, "{address:#x}");
    }
}

#[test]
fn a_copy_is_a_snapshot_of_the_eeprom() {
    // The scheduler rolls back to copies: a write after the copy is not in it, and a
    // write by the copy is not in the original.
    let mut words = select(0x010, 0x77);
    words.push(sbi(EECR_IO, EEMPE));
    words.push(sbi(EECR_IO, EEPE));
    let mut avr = run(&words);
    let before = avr.clone();
    run_to(&mut avr, 12);
    assert_eq!(avr.eeprom()[0x10], 0x77);
    assert_eq!(before.eeprom()[0x10], 0xff);
    let mut again = before.clone();
    run_to(&mut again, 12);
    assert_eq!(again.eeprom()[0x10], 0x77);
    assert_eq!(before.eeprom()[0x10], 0xff);
    assert_eq!(before.data(EECR), 0);
}

#[test]
#[should_panic(expected = "1024")]
fn load_eeprom_wants_the_whole_eeprom() {
    let mut avr = run(&[]);
    avr.load_eeprom(&[0; 10]);
}
