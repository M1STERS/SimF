//! The I/O ports, without a circuit: what each pin drives, when it changes, and when
//! the program reads an input (DS40002061B §14.2: the synchronizer).
//!
//! Times are ticks, half periods of the clock: cycle k spans ticks 2k to 2k + 2, and its
//! falling edge is at 2k + 1.

mod common;

use common::*;
use simf_avr::{Drive, Pin, PinChange};

// I/O addresses (IN/OUT).
const PINB: u8 = 0x03;
const DDRB: u8 = 0x04;
const PORTB: u8 = 0x05;
const PIND: u8 = 0x09;
const MCUCR: u8 = 0x35;

#[test]
fn pins_start_as_inputs_without_pull_ups() {
    let avr = avr(&[]);
    for pin in [Pin::b(0), Pin::b(7), Pin::c(6), Pin::d(3)] {
        assert_eq!(avr.drive(pin), Drive::Input { pull_up: false }, "{pin}");
    }
}

#[test]
fn a_pin_changes_at_the_end_of_the_instruction_that_writes_it() {
    // SBI takes 2 cycles: DDRB5 at the end of cycle 2 (tick 4), PORTB5 at tick 8.
    let mut avr = avr(&[sbi(DDRB, 5), sbi(PORTB, 5), cbi(PORTB, 5)]);
    avr.step().unwrap();
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(
        avr.take_changes(),
        vec![
            PinChange {
                ticks: 4,
                pin: Pin::b(5),
                drive: Drive::Low
            },
            PinChange {
                ticks: 8,
                pin: Pin::b(5),
                drive: Drive::High
            },
            PinChange {
                ticks: 12,
                pin: Pin::b(5),
                drive: Drive::Low
            },
        ]
    );
    assert!(avr.take_changes().is_empty(), "taken once");
}

#[test]
fn the_pull_up_follows_port_and_pud() {
    let mut avr = avr(&[sbi(PORTB, 1), ldi(16, 0x10), out(MCUCR, 16)]);
    avr.step().unwrap();
    assert_eq!(avr.drive(Pin::b(1)), Drive::Input { pull_up: true });
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(
        avr.drive(Pin::b(1)),
        Drive::Input { pull_up: false },
        "PUD disables every pull-up"
    );
    let changes: Vec<Drive> = avr.take_changes().into_iter().map(|c| c.drive).collect();
    assert_eq!(
        changes,
        vec![
            Drive::Input { pull_up: true },
            Drive::Input { pull_up: false }
        ]
    );
}

#[test]
fn writing_one_to_pin_toggles_port() {
    let mut avr = avr(&[
        sbi(DDRB, 2),
        ldi(16, 0b100),
        out(PINB, 16),
        out(PINB, 16),
        sbi(PINB, 2),
        sbi(PINB, 2),
    ]);
    for _ in 0..3 {
        avr.step().unwrap();
    }
    assert_eq!(
        avr.drive(Pin::b(2)),
        Drive::High,
        "OUT PINB toggles PORTB2 up"
    );
    avr.step().unwrap();
    assert_eq!(avr.drive(Pin::b(2)), Drive::Low, "and down");
    avr.step().unwrap();
    assert_eq!(avr.drive(Pin::b(2)), Drive::High, "SBI PINB toggles it up");
    avr.step().unwrap();
    assert_eq!(avr.drive(Pin::b(2)), Drive::Low, "and down");
}

#[test]
fn reading_back_a_written_pin_needs_one_more_cycle() {
    // As the datasheet's Figure 14-4: OUT PORTB, then IN PINB reads the old value; after
    // a NOP it reads the new one.
    let mut avr = avr(&[
        ldi(16, 1),
        out(DDRB, 16),
        out(PORTB, 16),
        in_(17, PINB),
        nop(),
        in_(18, PINB),
    ]);
    for _ in 0..6 {
        avr.step().unwrap();
    }
    assert_eq!(avr.register(17) & 1, 0, "the IN right after OUT");
    assert_eq!(avr.register(18) & 1, 1, "the IN after a NOP");
}

#[test]
fn an_input_is_seen_half_to_one_and_a_half_cycles_after_it_changes() {
    // Eight `IN rk, PIND`, one per cycle: instruction k starts at tick 2k and reads the
    // pins as they were at the falling edge before it, tick 2k - 1.
    let program: Vec<u16> = (16..24).map(|r| in_(r, PIND)).collect();
    for (change, first) in [(5u64, 3usize), (6, 4), (7, 4), (0, 1)] {
        let mut avr = avr(&program);
        avr.set_input(Pin::d(2), true, change);
        for _ in 0..8 {
            avr.step().unwrap();
        }
        let seen: Vec<bool> = (16..24).map(|r| avr.register(r) & 0b100 != 0).collect();
        let expected: Vec<bool> = (0..8).map(|k| k >= first).collect();
        assert_eq!(seen, expected, "a change at tick {change}");
    }
}

#[test]
fn an_output_pin_reads_what_it_drives_and_an_input_what_drives_it() {
    let mut avr = avr(&[sbi(DDRB, 0), sbi(PORTB, 0), nop(), in_(16, PINB)]);
    avr.set_input(Pin::b(0), false, 0);
    avr.set_input(Pin::b(3), true, 0);
    for _ in 0..4 {
        avr.step().unwrap();
    }
    assert_eq!(avr.register(16) & 0b1001, 0b1001);
}

/// Runs `in r16, PIND` (or PINB) once per cycle for `n` cycles, and returns what each read.
fn reads(avr: &mut simf_avr::Avr, n: usize, bit: u8) -> Vec<bool> {
    (0..n)
        .map(|_| {
            avr.step().unwrap();
            avr.register(16) & 1 << bit != 0
        })
        .collect()
}

#[test]
fn several_scheduled_input_changes_are_each_read_at_their_time() {
    // High from tick 100, low again from tick 200: instruction k reads tick 2k - 1.
    let mut avr = avr(&vec![in_(16, PIND); 160]);
    avr.set_input(Pin::d(2), true, 100);
    avr.set_input(Pin::d(2), false, 200);
    let seen = reads(&mut avr, 160, 2);
    let expected: Vec<bool> = (0..160u64)
        .map(|k| (100..200).contains(&(2 * k - k.min(1))))
        .collect();
    assert_eq!(seen, expected);
}

#[test]
fn a_pin_turned_into_an_input_reads_its_scheduled_drive_only_from_its_time() {
    // PB1 drives high, then becomes an input at the end of the CBI (tick 12); outside, it
    // is driven high only from tick 100.
    let mut program = vec![sbi(DDRB, 1), sbi(PORTB, 1), cbi(DDRB, 1)];
    program.extend(vec![in_(16, PINB); 60]);
    let mut avr = avr(&program);
    avr.set_input(Pin::b(1), true, 100);
    for _ in 0..3 {
        avr.step().unwrap();
    }
    // The INs start at cycle 6 (tick 12): instruction k reads tick 11 + 2k. The first
    // reads tick 11, when PB1 still drove high; then the outside's low, until tick 100.
    let seen = reads(&mut avr, 60, 1);
    let expected: Vec<bool> = (0..60u64).map(|k| k == 0 || 11 + 2 * k >= 100).collect();
    assert_eq!(seen, expected);
}

#[test]
fn didr0_disables_a_pins_input_at_the_end_of_its_write() {
    // PC3 is driven high from outside. PCMSK1 enables its pin change interrupt's flag,
    // then DIDR0 disables its input: the STS ends at tick 12. The IN at tick 12 reads the
    // latch at 11 (high), the IN at 14 the latch at 13 (0). The fall is a pin change:
    // latched at 13, PCIF1 set three rising edges later (18), seen by the IN at 24.
    // Without the DIDR0 bit nothing changes.
    const PINC: u8 = 0x06;
    const PCIFR: u8 = 0x1b;
    for didr in [0x08, 0x00] {
        let mut program = vec![ldi(16, 0x08), ldi(17, didr)];
        program.extend(sts(0x6c, 16)); // PCMSK1
        program.extend(sts(0x7e, 17)); // DIDR0
        program.extend([in_(18, PINC), in_(19, PINC), nop(), nop(), nop(), nop()]);
        program.push(in_(20, PCIFR));
        program.extend(lds(21, 0x7e));
        let mut avr = avr(&program);
        avr.set_input(Pin::c(3), true, 0);
        for _ in 0..12 {
            avr.step().unwrap();
        }
        let bit3 = |r: usize| avr.register(r) & 0x08 != 0;
        assert!(bit3(18), "DIDR0 {didr:#04x}: the read before");
        assert_eq!(bit3(19), didr == 0, "DIDR0 {didr:#04x}: the read after");
        assert_eq!(
            avr.register(20) & 0x02 != 0,
            didr != 0,
            "DIDR0 {didr:#04x}: PCIF1"
        );
        assert_eq!(avr.register(21), didr, "DIDR0 reads back");
    }
}

#[test]
fn didr1_disables_ain0_and_ain1_on_pd6_and_pd7() {
    // DIDR1's AIN0D (bit 0) and AIN1D (bit 1) disable PD6 and PD7; bits 7:2 are
    // reserved and read 0. Both pins driven high from outside.
    let mut program = vec![ldi(16, 0xff)];
    program.extend(sts(0x7f, 16)); // DIDR1
    program.extend([nop(), in_(17, PIND)]);
    program.extend(lds(18, 0x7f));
    let mut avr = avr(&program);
    avr.set_input(Pin::d(6), true, 0);
    avr.set_input(Pin::d(7), true, 0);
    avr.set_input(Pin::d(5), true, 0);
    for _ in 0..5 {
        avr.step().unwrap();
    }
    assert_eq!(
        avr.register(17) & 0xe0,
        0x20,
        "PD5 reads, PD6 and PD7 do not"
    );
    assert_eq!(avr.register(18), 0x03);
}

#[test]
fn sbi_and_cbi_on_pin_toggle_only_their_own_pin() {
    // PB2 and PB4 are outputs, PB4 high; PB3 an input driven high from outside. SBI PINB, 2
    // toggles PB2 alone; CBI PINB, 2 does nothing.
    let mut avr = avr(&[
        ldi(16, 0b1_0100),
        out(DDRB, 16),
        sbi(PORTB, 4),
        sbi(PINB, 2),
        cbi(PINB, 2),
    ]);
    avr.set_input(Pin::b(3), true, 0);
    for _ in 0..4 {
        avr.step().unwrap();
    }
    assert_eq!(avr.drive(Pin::b(2)), Drive::High, "SBI PINB, 2 toggles PB2");
    assert_eq!(avr.drive(Pin::b(4)), Drive::High, "and leaves PB4");
    assert_eq!(
        avr.drive(Pin::b(3)),
        Drive::Input { pull_up: false },
        "and PB3"
    );
    avr.step().unwrap();
    assert_eq!(
        avr.drive(Pin::b(2)),
        Drive::High,
        "CBI PINB, 2 changes nothing"
    );
}
