//! The system clock prescaler (DS40002061B §9.11, CLKPR §9.12.2, Table 9-17) and CKDIV8,
//! with the synchronizer and the interrupt flags on the divided clock.
//!
//! Times are ticks, half periods of the clock source. Divided by N, a CPU cycle is 2N
//! ticks, from the end of the start-up (tick 0 without a circuit); its falling edge,
//! where the synchronizer latches, is in its middle.
//!
//! When CLKPS changes, the datasheet says the new clock is active between T1 + T2 and
//! T1 + 2·T2 after the write, with two clock edges in between (T1 the old period, T2 the
//! new one), and that the exact moment cannot be predicted. SimF's rule: one more cycle
//! of the old period, then a cycle that ends at the first edge of the new divided clock
//! (its edges are every 2N ticks from the start-up's end, the prescaler's counter) at
//! least T2 later; T2 from there.

mod common;

use common::circuit::*;
use common::*;
use simf_avr::{Avr, AvrError, Fuses, Pin, PinChange};
use simf_mcu::Drive;

fn pin_changes(avr: &mut Avr) -> Vec<(u64, Drive)> {
    avr.take_changes()
        .into_iter()
        .map(|c: PinChange| (c.ticks, c.drive))
        .collect()
}

fn steps(avr: &mut Avr, n: usize) {
    for _ in 0..n {
        avr.step().unwrap();
    }
}

/// PB0 an output (low at tick 4); CLKPCE set by an STS ending at tick 10; `gap` NOPs;
/// CLKPS = 3 (÷8) by an STS; then OUT PINB toggles PB0, one cycle each.
fn switch_after(gap: usize) -> Avr {
    let mut words = vec![ldi(17, 1), out(DDRB, 17)];
    words.extend(store(CLKPR, 0x80));
    words.push(ldi(16, 3));
    words.extend(vec![nop(); gap]);
    words.extend(sts(CLKPR, 16));
    words.extend([out(PINB, 17); 4]);
    avr(&words)
}

#[test]
fn clkpr_divides_the_clock_after_two_edges() {
    // CLKPS written at tick 16 (T1 = 2, T2 = 16). The next OUT is a cycle of the old
    // clock, to 18; the one after ends at the first multiple of 16 at least 16 later,
    // 48 (32 after the write: between T1 + T2 = 18 and T1 + 2·T2 = 34); then 16 each.
    let mut avr = switch_after(0);
    steps(&mut avr, 6);
    assert_eq!(avr.ticks(), 16);
    assert_eq!(avr.clock_division(), 8);
    steps(&mut avr, 4);
    assert_eq!(
        pin_changes(&mut avr),
        [
            (4, Drive::Low),
            (18, Drive::High),
            (48, Drive::Low),
            (64, Drive::High),
            (80, Drive::Low)
        ]
    );
    assert_eq!(avr.cycle(), 12);
    assert_eq!(avr.data(CLKPR), 3);
}

#[test]
fn clkps_is_taken_within_four_cycles_of_clkpce() {
    // CLKPCE is set at tick 10 and cleared four cycles later, at 18. With one NOP, the
    // STS ends at 18: taken. With two, at 20: ignored, and the clock stays undivided.
    let mut avr = switch_after(1);
    steps(&mut avr, 11);
    assert_eq!(avr.clock_division(), 8);
    assert_eq!(
        pin_changes(&mut avr),
        [
            (4, Drive::Low),
            (20, Drive::High),
            (48, Drive::Low),
            (64, Drive::High),
            (80, Drive::Low)
        ]
    );
    let mut avr = switch_after(2);
    steps(&mut avr, 12);
    assert_eq!(avr.clock_division(), 1);
    assert_eq!(
        pin_changes(&mut avr),
        [
            (4, Drive::Low),
            (22, Drive::High),
            (24, Drive::Low),
            (26, Drive::High),
            (28, Drive::Low)
        ]
    );
    assert_eq!(avr.data(CLKPR), 0, "CLKPCE was cleared by hardware");
}

#[test]
fn clkpce_needs_the_other_bits_zero_and_rewriting_it_does_not_extend_the_window() {
    // 0x83 sets neither CLKPCE nor CLKPS; 0x03 alone, without CLKPCE, is ignored.
    let words: Vec<u16> = [store(CLKPR, 0x83), store(CLKPR, 0x03)].concat();
    let mut avr = avr(&words);
    steps(&mut avr, 4);
    assert_eq!((avr.clock_division(), avr.data(CLKPR)), (1, 0));
    // CLKPCE at tick 6 (window to 14), written again at 10: the STS of CLKPS ending at
    // 16 is past the window.
    let mut words = store(CLKPR, 0x80).to_vec();
    words.extend(sts(CLKPR, 16));
    words.extend(store(CLKPR, 0x03));
    let mut avr = common::avr(&words);
    steps(&mut avr, 3);
    assert_eq!(avr.data(CLKPR), 0x80, "CLKPCE reads 1 in its window");
    steps(&mut avr, 2);
    assert_eq!(avr.ticks(), 16);
    assert_eq!((avr.clock_division(), avr.data(CLKPR)), (1, 0));
}

#[test]
fn a_reserved_division_is_an_error() {
    let words: Vec<u16> = [store(CLKPR, 0x80), store(CLKPR, 0x09)].concat();
    let mut avr = avr(&words);
    steps(&mut avr, 3);
    let e = avr.step().unwrap_err();
    assert!(matches!(e, AvrError::Reserved { .. }), "{e}");
    assert!(e.to_string().contains("CLKPS"), "{e}");
}

/// Divides the clock by 8 in the first six instructions (CLKPS written at tick 12):
/// the old clock's last cycle ends at 14, the next at 32, then every 16 ticks.
fn divided(rest: &[u16]) -> Avr {
    let mut words: Vec<u16> = [store(CLKPR, 0x80), store(CLKPR, 0x03)].concat();
    words.extend_from_slice(rest);
    avr(&words)
}

#[test]
fn the_synchronizer_latches_at_the_divided_clocks_falling_edges() {
    // IN r17..r22 start at 12, 14, 32, 48, 64, 80 and read the pins at the falling edge
    // before: 11, 13, 23 (the middle of the 18-tick cycle), 40, 56, 72.
    let reads: Vec<u16> = (17..23).map(|r| in_(r, PIND)).collect();
    for (rise, first) in [(23, 19), (24, 20), (40, 20), (41, 21), (56, 21), (57, 22)] {
        let mut avr = divided(&reads);
        avr.set_input(Pin::d(2), true, rise);
        steps(&mut avr, 10);
        let first_high = (17..23).find(|&r| avr.register(r) & 4 != 0);
        assert_eq!(first_high, Some(first), "PD2 rising at tick {rise}");
    }
}

#[test]
fn an_interrupt_flag_takes_three_divided_clock_edges() {
    // INT0 on any change; then the clock divided by 8, CLKPS written at tick 18: cycles
    // end at 20, 48 and every 16 ticks. IN r17..r24 read EIFR starting at 18, 20, 48,
    // 64, 80, 96, 112, 128. A change latched at falling edge f sets INTF0 at the third
    // rising edge after it.
    let mut words = store(EICRA, 1).to_vec();
    words.extend([store(CLKPR, 0x80), store(CLKPR, 0x03)].concat());
    words.extend((17..25).map(|r| in_(r, EIFR)));
    for (rise, first) in [
        // Latched at 34, the middle of the 28-tick cycle: flag at 48, 64, 80 → 80.
        (30, 21),
        // Latched at 56: flag at 96.
        (50, 22),
        // Latched at 72: flag at 112.
        (57, 23),
    ] {
        let mut avr = avr(&words);
        avr.set_input(Pin::d(2), true, rise);
        steps(&mut avr, 14);
        let first_set = (17..25).find(|&r| avr.register(r) & 1 != 0);
        assert_eq!(first_set, Some(first), "PD2 rising at tick {rise}");
    }
}

#[test]
fn ckdiv8_divides_the_clock_from_reset() {
    // The factory fuses: the RC oscillator at 8 MHz, divided by 8, 6 CK + 14 CK + 65 ms
    // from reset (Table 9-12): the program starts at tick 1 040 040. SBI DDRB, then a
    // loop of SBI PINB (2 cycles) and RJMP (2 cycles): 16 ticks a cycle.
    let program = program(&[&[sbi(DDRB, 5), sbi(PINB, 5), rjmp(-2)]]);
    let mut chip = powered(&program, Fuses::FACTORY, 8e6);
    let t0: u64 = 1_040_000 + 40;
    assert_eq!(simf_mcu::Mcu::next_step(&chip), Some(t0));
    let made = run_to(&mut chip, t0 + 200);
    let pb5 = Pin::b(5);
    assert_eq!(
        made,
        [
            change(t0 + 32, pb5, Drive::Low),
            change(t0 + 64, pb5, Drive::High),
            change(t0 + 128, pb5, Drive::Low),
            change(t0 + 192, pb5, Drive::High),
        ]
    );
    assert_eq!(chip.core().clock_division(), 8);
    // Without CKDIV8 (0xe2), the same at 2 ticks a cycle.
    let fuses = Fuses {
        low: 0xe2,
        ..Fuses::FACTORY
    };
    let mut chip = powered(&program, fuses, 8e6);
    let made = run_to(&mut chip, t0 + 20);
    assert_eq!(
        made[..2],
        [
            change(t0 + 4, pb5, Drive::Low),
            change(t0 + 8, pb5, Drive::High)
        ]
    );
}

#[test]
fn without_a_circuit_a_cycle_is_two_ticks() {
    let mut avr = avr(&[nop(), ldi(16, 1), rjmp(-3)]);
    steps(&mut avr, 30);
    assert_eq!(avr.ticks(), 2 * avr.cycle());
    assert_eq!(avr.clock_division(), 1);
}
