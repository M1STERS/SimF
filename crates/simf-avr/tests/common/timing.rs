//! Programs and probes for the timer tests, on a bare `Avr` from reset, undivided: cycle
//! k spans ticks 2k to 2k + 2.

use super::*;
use simf_avr::{Avr, Drive, Pin, PinChange, Step};

/// The writes, each `ldi r16` + `sts` (the k-th ends at cycle 3(k + 1)), then `tail`,
/// then a thousand NOPs and a jump back to them.
pub fn words(writes: &[(u16, u8)], tail: &[u16]) -> Vec<u16> {
    let mut words = Vec::new();
    for &(address, value) in writes {
        words.push(ldi(16, value));
        words.extend(sts(address, 16));
    }
    words.extend_from_slice(tail);
    words.extend(std::iter::repeat_n(nop(), 1000));
    words.push(rjmp(-1001));
    words
}

/// A processor running [`words`] from address 0.
pub fn chip(writes: &[(u16, u8)], tail: &[u16]) -> Avr {
    avr(&words(writes, tail))
}

/// Runs until the next instruction starts at or after cycle `cycle` (undivided).
pub fn run_to(avr: &mut Avr, cycle: u64) {
    while avr.ticks() < 2 * cycle {
        avr.step().unwrap();
    }
}

/// Runs to `cycle` and returns the changes of `pin` until then: (cycle, drive).
pub fn changes(avr: &mut Avr, pin: Pin, cycle: u64) -> Vec<(u64, Drive)> {
    run_to(avr, cycle);
    of(&avr.take_changes(), pin)
}

/// The changes of `pin` among `changes`: (cycle, drive).
pub fn of(changes: &[PinChange], pin: Pin) -> Vec<(u64, Drive)> {
    changes
        .iter()
        .filter(|c| c.pin == pin)
        .map(|c| (c.ticks / 2, c.drive))
        .collect()
}

/// `address` as read at cycle `cycle` (each listed in order).
pub fn reads(avr: &mut Avr, address: u16, cycles: &[u64]) -> Vec<u8> {
    cycles
        .iter()
        .map(|&c| {
            run_to(avr, c);
            assert_eq!(avr.ticks(), 2 * c, "an instruction starts at cycle {c}");
            avr.data(address)
        })
        .collect()
}

/// The first timer clock of a division `n` after the edge `after`, with the prescaler
/// counting from edge 0 (the ruling: it counts from the program's start).
pub fn first_clock(after: u64, n: u64) -> u64 {
    if n == 1 {
        after + 1
    } else {
        n * (after / n + 1)
    }
}

/// Steps until an interrupt is entered: its vector and the cycle it started at.
pub fn next_interrupt(avr: &mut Avr, limit: usize) -> (usize, u64) {
    for _ in 0..limit {
        let start = avr.ticks() / 2;
        if let Step::Interrupt(vector) = avr.step().unwrap() {
            return (vector, start);
        }
    }
    panic!("no interrupt in {limit} steps");
}
