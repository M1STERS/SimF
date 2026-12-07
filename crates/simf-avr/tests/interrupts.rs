//! Interrupts, as the ATmega328P datasheet (DS40002061B, §7.7) describes them: entry
//! takes four cycles and pushes the PC; the lowest vector wins; after RETI and after SEI
//! one more instruction runs before a pending interrupt; CLI acts at once; waking from
//! sleep adds four cycles.

mod common;

use common::*;
use simf_avr::Step;

/// SREG's I/O address.
const SREG: u8 = 0x3f;

#[test]
fn an_interrupt_takes_four_cycles_pushes_the_pc_and_clears_i() {
    let mut avr = with_vectors(&[sei(), nop(), nop(), nop()], &[(3, &[reti()])]);
    avr.raise_interrupt(3);
    assert_eq!(avr.step().unwrap(), Step::Instruction, "SEI");
    // The instruction after SEI runs before the pending interrupt.
    assert_eq!(avr.step().unwrap(), Step::Instruction, "the NOP after SEI");
    assert_eq!(avr.pc(), 0x42);
    let start = avr.cycle();
    assert_eq!(avr.step().unwrap(), Step::Interrupt(3));
    assert_eq!(avr.cycle() - start, 4);
    assert_eq!(avr.pc(), 6, "vector 3 is at word 6");
    assert_eq!(avr.sreg() & 1 << I, 0, "I is cleared");
    assert_eq!(avr.sp(), 0x08fd);
    assert_eq!((avr.data(0x08fe), avr.data(0x08ff)), (0x00, 0x42));
    // RETI: 4 cycles, back to 0x42 with I set.
    let start = avr.cycle();
    avr.step().unwrap();
    assert_eq!(avr.cycle() - start, 4, "RETI");
    assert_eq!(avr.pc(), 0x42);
    assert_ne!(avr.sreg() & 1 << I, 0);
}

#[test]
fn the_lowest_vector_goes_first() {
    let mut avr = with_vectors(&[sei(), nop(), nop()], &[(2, &[reti()]), (5, &[reti()])]);
    avr.raise_interrupt(5);
    avr.raise_interrupt(2);
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(avr.step().unwrap(), Step::Interrupt(2));
    avr.step().unwrap(); // RETI
    // One instruction of the main program runs before vector 5.
    assert_eq!(avr.step().unwrap(), Step::Instruction);
    assert_eq!(avr.step().unwrap(), Step::Interrupt(5));
}

/// The steps a program takes from its start, with vector 3 requested from the start
/// and handled by RETI.
fn steps_with_vector_3_pending(main: &[u16], n: usize) -> Vec<Step> {
    let mut avr = with_vectors(main, &[(3, &[reti()])]);
    avr.raise_interrupt(3);
    (0..n).map(|_| avr.step().unwrap()).collect()
}

const RUN: Step = Step::Instruction;

#[test]
fn a_store_to_sreg_that_turns_i_on_delays_interrupts_as_sei_does() {
    // Your answer for 7b: any write that turns I on lets one more instruction run.
    let with_out = steps_with_vector_3_pending(&[ldi(16, 0x80), out(SREG, 16), nop(), nop()], 4);
    assert_eq!(
        with_out,
        [RUN, RUN, RUN, Step::Interrupt(3)],
        "OUT SREG: the NOP after it runs first"
    );
    let sts_sreg = sts(0x5f, 16);
    let with_sts =
        steps_with_vector_3_pending(&[ldi(16, 0x80), sts_sreg[0], sts_sreg[1], nop(), nop()], 4);
    assert_eq!(with_sts, [RUN, RUN, RUN, Step::Interrupt(3)], "STS SREG");
    let with_st = steps_with_vector_3_pending(
        &[
            ldi(16, 0x80),
            ldi(30, 0x5f),
            ldi(31, 0),
            st(P::Z, M::Plain, 16),
            nop(),
            nop(),
        ],
        6,
    );
    assert_eq!(
        with_st,
        [RUN, RUN, RUN, RUN, RUN, Step::Interrupt(3)],
        "ST Z, SREG: the NOP after it runs first"
    );
}

#[test]
fn turning_i_on_when_it_is_already_on_adds_no_delay() {
    // SEI turns I on (the instruction after it runs); that instruction sets I again, and
    // the pending interrupt follows it at once.
    let out_again =
        steps_with_vector_3_pending(&[ldi(16, 0x80), sei(), out(SREG, 16), nop(), nop()], 4);
    assert_eq!(out_again, [RUN, RUN, RUN, Step::Interrupt(3)], "OUT SREG");
    let sei_again = steps_with_vector_3_pending(&[sei(), sei(), nop(), nop()], 3);
    assert_eq!(sei_again, [RUN, RUN, Step::Interrupt(3)], "SEI");
}

#[test]
fn cli_disables_interrupts_at_once() {
    let mut avr = with_vectors(&[sei(), nop(), cli(), nop(), nop()], &[(1, &[reti()])]);
    avr.step().unwrap();
    avr.step().unwrap();
    avr.raise_interrupt(1);
    assert_eq!(
        avr.step().unwrap(),
        Step::Interrupt(1),
        "pending while I is set"
    );
    avr.step().unwrap(); // RETI
    avr.step().unwrap(); // CLI
    avr.raise_interrupt(1);
    assert_eq!(
        avr.step().unwrap(),
        Step::Instruction,
        "after CLI, none is taken"
    );
    assert_eq!(avr.step().unwrap(), Step::Instruction);
}

#[test]
fn sleep_waits_for_an_interrupt_and_waking_adds_four_cycles() {
    // SMCR (I/O 0x33): SE set, idle mode. SLEEP, then the interrupt wakes it.
    let mut avr = with_vectors(
        &[ldi(16, 1), out(0x33, 16), sei(), sleep(), nop()],
        &[(1, &[reti()])],
    );
    for _ in 0..4 {
        avr.step().unwrap();
    }
    assert!(avr.is_sleeping());
    assert_eq!(
        avr.step().unwrap(),
        Step::Asleep,
        "nothing pending: still asleep"
    );
    avr.raise_interrupt(1);
    let start = avr.cycle();
    assert_eq!(avr.step().unwrap(), Step::Interrupt(1));
    assert_eq!(avr.cycle() - start, 8, "4 to wake, 4 to enter");
    assert!(!avr.is_sleeping());
    avr.step().unwrap(); // RETI
    assert_eq!(avr.pc(), 0x44, "back after the SLEEP");
}

#[test]
fn sleep_without_se_does_nothing() {
    let mut avr = with_vectors(&[sleep(), nop()], &[]);
    avr.step().unwrap();
    assert!(!avr.is_sleeping());
    assert_eq!(avr.pc(), 0x41);
}

#[test]
fn reset_starts_at_zero_with_everything_cleared() {
    let mut avr = avr(&[ldi(16, 5), out(0x3f, 16)]);
    avr.step().unwrap();
    avr.step().unwrap();
    avr.reset();
    assert_eq!(
        (avr.pc(), avr.sreg(), avr.sp(), avr.cycle()),
        (0, 0, 0x08ff, 0)
    );
}

#[test]
#[should_panic(expected = "interrupt vectors are 1 to 25")]
fn only_the_interrupt_vectors_can_be_raised() {
    avr(&[]).raise_interrupt(0);
}
