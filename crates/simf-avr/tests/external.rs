//! The external interrupts INT0 and INT1 and the pin change interrupts PCINT0–23
//! (DS40002061B §13), without a circuit.
//!
//! The timing: a pin is sampled at the falling edges of the clock (the latch of the
//! synchronizer, §14.2.4); a change sampled at falling edge `f` sets its flag at tick
//! `f + 5`, the third rising edge after it, as Figure 13-1 shows for PCIF (pin_sync and
//! pcint_syn, pcint_setflag, PCIF). The datasheet gives no figure for INT0 and INT1; their
//! flags are set at the same time (a ruling). An instruction starting at tick `t` reads a
//! flag set at or before `t`, and an interrupt whose flag is set at or before the end of
//! an instruction is taken after it.
//!
//! Times are ticks, half periods of the clock: cycle k spans ticks 2k to 2k + 2, its
//! falling edge is at 2k + 1.

mod common;

use common::*;
use simf_avr::{Avr, Pin, Step};

// I/O addresses (IN/OUT).
const PIND: u8 = 0x09;
const DDRD: u8 = 0x0a;
const PORTD: u8 = 0x0b;
const PCIFR: u8 = 0x1b;
const EIFR: u8 = 0x1c;
const EIMSK: u8 = 0x1d;
// Data addresses (STS).
const PCICR: u16 = 0x68;
const EICRA: u16 = 0x69;
const PCMSK0: u16 = 0x6b;
const PCMSK1: u16 = 0x6c;
const PCMSK2: u16 = 0x6d;

/// `ldi r16, value` then `sts address, r16`: three words, three cycles.
fn store(address: u16, value: u8) -> [u16; 3] {
    let [a, b] = sts(address, 16);
    [ldi(16, value), a, b]
}

fn steps(avr: &mut Avr, n: usize) -> Vec<Step> {
    (0..n).map(|_| avr.step().unwrap()).collect()
}

/// Steps until an interrupt is entered; returns its vector and the cycle it started at.
fn next_interrupt(avr: &mut Avr, limit: usize) -> (usize, u64) {
    for _ in 0..limit {
        let start = avr.cycle();
        if let Step::Interrupt(vector) = avr.step().unwrap() {
            return (vector, start);
        }
    }
    panic!("no interrupt in {limit} steps");
}

/// The index of the first of `regs` with `mask` set, if any.
fn first_set(avr: &Avr, regs: std::ops::Range<usize>, mask: u8) -> Option<usize> {
    regs.into_iter().position(|r| avr.register(r) & mask != 0)
}

/// INT0 on rising edges, then ten `in rk, port` (r17..r26), one per cycle from cycle 3
/// (tick 6), with PD2 rising at tick `rise`.
fn reads_after_rise(port: u8, rise: u64) -> Avr {
    let mut program = store(EICRA, 0b11).to_vec();
    program.extend((17..27).map(|r| in_(r, port)));
    let mut avr = avr(&program);
    avr.set_input(Pin::d(2), true, rise);
    steps(&mut avr, 12);
    avr
}

#[test]
fn intf0_is_set_two_cycles_after_pind_shows_the_edge() {
    // Read k starts at tick 6 + 2k. A rise at tick x is latched at the first falling edge
    // at or after it, f; PIND shows it from tick f + 1, INTF0 from f + 5.
    for (rise, pind, intf0) in [(9, 2, 4), (10, 3, 5), (11, 3, 5), (12, 4, 6)] {
        let avr = reads_after_rise(PIND, rise);
        assert_eq!(
            first_set(&avr, 17..27, 1 << 2),
            Some(pind),
            "PIND, rise at tick {rise}"
        );
        let avr = reads_after_rise(EIFR, rise);
        assert_eq!(
            first_set(&avr, 17..27, 1),
            Some(intf0),
            "INTF0, rise at tick {rise}"
        );
        for r in 17..27 {
            assert_eq!(avr.register(r) & !1, 0, "only INTF0 is set");
        }
    }
}

#[test]
fn intf0_follows_the_sense_control() {
    // PD2 rises at tick 21 (flag at 26) and falls at tick 51 (flag at 56). r17 reads EIFR
    // at cycle 20, then writes it back, which clears what it read; r18 reads at cycle 35.
    let mut program = store(EICRA, 0).to_vec();
    program.extend(vec![nop(); 17]);
    program.extend([in_(17, EIFR), out(EIFR, 17)]);
    program.extend(vec![nop(); 13]);
    program.push(in_(18, EIFR));
    for (isc, expected, what) in [
        (0b00, (0, 0), "low level: no flag"),
        (0b01, (1, 1), "any change"),
        (0b10, (0, 1), "falling edge"),
        (0b11, (1, 0), "rising edge"),
    ] {
        let mut words = program.clone();
        words[0] = ldi(16, isc);
        let mut avr = avr(&words);
        avr.set_input(Pin::d(2), true, 21);
        avr.set_input(Pin::d(2), false, 51);
        steps(&mut avr, 35);
        assert_eq!(avr.cycle(), 36);
        assert_eq!((avr.register(17), avr.register(18)), expected, "{what}");
    }
}

#[test]
fn an_external_interrupt_is_taken_when_its_flag_is_set_and_entering_clears_it() {
    // (pin, sense control, EIMSK bit, vector): INT0 on PD2 and INT1 on PD3, both on
    // rising edges.
    for (pin, isc, enable, vector) in [(Pin::d(2), 0b0011, 1, 1), (Pin::d(3), 0b1100, 2, 2)] {
        let mut main = store(EICRA, isc).to_vec();
        main.extend([ldi(16, enable), out(EIMSK, 16), sei()]);
        main.extend(vec![nop(); 20]);
        let mut avr = with_vectors(&main, &[(vector, &[in_(20, EIFR), reti()])]);
        avr.set_register(20, 0xff);
        // The rise at tick 21 sets the flag at tick 26, the start of cycle 13.
        avr.set_input(pin, true, 21);
        assert_eq!(next_interrupt(&mut avr, 30), (vector, 13), "{pin}");
        assert_eq!(avr.cycle(), 17);
        assert_eq!(avr.pc(), 2 * vector as u16);
        // The instructions from cycle 6 are the NOPs from word 0x46: cycle 13's is 0x4d.
        assert_eq!((avr.data(0x08fe), avr.data(0x08ff)), (0x00, 0x4d), "{pin}");
        avr.step().unwrap();
        assert_eq!(
            avr.register(20),
            0,
            "{pin}: entering the vector cleared its flag"
        );
    }
}

#[test]
fn a_low_level_on_int0_interrupts_for_as_long_as_it_lasts() {
    // EICRA 0: low level. PD2 is low from the start: after SEI and the NOP after it, the
    // interrupt; after RETI and one NOP, again.
    let main = [
        ldi(16, 1),
        out(EIMSK, 16),
        sei(),
        nop(),
        nop(),
        nop(),
        nop(),
    ];
    let handlers: &[(usize, &[u16])] = &[(1, &[reti()])];
    let run = Step::Instruction;
    let mut avr = with_vectors(&main, handlers);
    assert_eq!(
        steps(&mut avr, 8),
        [
            run,
            run,
            run,
            run,
            Step::Interrupt(1),
            run,
            run,
            Step::Interrupt(1)
        ]
    );
    assert_eq!(avr.data(0x3c), 0, "a level interrupt sets no flag");
    // The NOP after RETI runs in cycle 12; PD2 high from tick 25, the falling edge before
    // cycle 13: no more interrupt.
    let mut avr = with_vectors(&main, handlers);
    avr.set_input(Pin::d(2), true, 25);
    assert_eq!(
        steps(&mut avr, 8),
        [run, run, run, run, Step::Interrupt(1), run, run, run]
    );
}

#[test]
fn an_int0_pin_driven_as_an_output_interrupts_too() {
    // PD2 an output (end of SBI at tick 4); INT0 on rising edges (STS ends at tick 10);
    // SBI PORTD drives PD2 high from tick 14: latched at 15, INTF0 from 20 (cycle 10).
    let mut program = vec![sbi(DDRD, 2)];
    program.extend(store(EICRA, 0b11));
    program.push(sbi(PORTD, 2));
    program.extend((17..25).map(|r| in_(r, EIFR)));
    let mut avr = avr(&program);
    steps(&mut avr, 12);
    // Read k starts at cycle 7 + k.
    assert_eq!(first_set(&avr, 17..25, 1), Some(3));
}

#[test]
fn a_pin_change_sets_pcif_as_figure_13_1_shows_for_masked_pins_only() {
    // PCMSK2 selects PD4 (PCINT20). PD5, not selected, rises at tick 9: no flag. PD4
    // rises at tick 15, latched at 15: PCIF2 from tick 20, read k starting at 6 + 2k.
    let mut program = store(PCMSK2, 1 << 4).to_vec();
    program.extend((17..27).map(|r| in_(r, PCIFR)));
    let mut avr = avr(&program);
    avr.set_input(Pin::d(5), true, 9);
    avr.set_input(Pin::d(4), true, 15);
    steps(&mut avr, 12);
    let read: Vec<u8> = (17..27).map(|r| avr.register(r)).collect();
    assert_eq!(read, [0, 0, 0, 0, 0, 0, 0, 4, 4, 4]);
}

#[test]
fn each_port_has_its_pin_change_interrupt() {
    // (pin, PCMSKn, its bit, PCIEn, vector): PCINT1 on PB1, PCINT11 on PC3, PCINT22 on PD6.
    for (pin, pcmsk, bit, pcie, vector) in [
        (Pin::b(1), PCMSK0, 1, 0, 3),
        (Pin::c(3), PCMSK1, 3, 1, 4),
        (Pin::d(6), PCMSK2, 6, 2, 5),
    ] {
        let mut main = store(pcmsk, 1 << bit).to_vec();
        main.extend(store(PCICR, 1 << pcie));
        main.push(sei());
        main.extend(vec![nop(); 20]);
        let mut avr = with_vectors(&main, &[(vector, &[in_(20, PCIFR), reti()])]);
        avr.set_register(20, 0xff);
        // The change at tick 21 sets PCIFn at tick 26 (cycle 13).
        avr.set_input(pin, true, 21);
        assert_eq!(next_interrupt(&mut avr, 30), (vector, 13), "{pin}");
        avr.step().unwrap();
        assert_eq!(
            avr.register(20),
            0,
            "{pin}: entering the vector cleared PCIF"
        );
    }
}

#[test]
fn pcif_is_set_without_pcie_but_only_pcie_lets_it_interrupt() {
    let mut main = store(PCMSK0, 1).to_vec();
    main.push(sei());
    main.extend(vec![nop(); 30]);
    main.push(in_(20, PCIFR));
    let mut avr = with_vectors(&main, &[(3, &[reti()])]);
    avr.set_input(Pin::b(0), true, 21);
    assert!(
        steps(&mut avr, 35).iter().all(|&s| s == Step::Instruction),
        "PCIE0 is clear: no interrupt"
    );
    assert_eq!(avr.register(20), 1, "but PCIF0 is set");
}

#[test]
fn int0_goes_before_a_pin_change_on_the_same_pin() {
    // PD2 is INT0 and PCINT18: one rise sets INTF0 and PCIF2 together.
    let mut main = store(EICRA, 0b11).to_vec();
    main.extend(store(PCMSK2, 1 << 2));
    main.extend(store(PCICR, 1 << 2));
    main.extend([ldi(16, 1), out(EIMSK, 16), sei()]);
    main.extend(vec![nop(); 20]);
    let mut avr = with_vectors(&main, &[(1, &[reti()]), (5, &[reti()])]);
    avr.set_input(Pin::d(2), true, 25);
    let (first, _) = next_interrupt(&mut avr, 40);
    assert_eq!(first, 1);
    // RETI, one instruction of the program, then the pin change.
    assert_eq!(
        steps(&mut avr, 3),
        [Step::Instruction, Step::Instruction, Step::Interrupt(5)]
    );
}

#[test]
fn a_pulse_between_two_falling_edges_is_not_seen() {
    // INT0 on rising edges; EIFR read at cycle 20. High during [10, 11) only: the falling
    // edges at 9 and 11 both see it low. High during [11, 12): the edge at 11 sees it.
    let mut program = store(EICRA, 0b11).to_vec();
    program.extend(vec![nop(); 17]);
    program.push(in_(17, EIFR));
    for (from, to, flag) in [(10, 11, 0), (11, 12, 1)] {
        let mut avr = avr(&program);
        avr.set_input(Pin::d(2), true, from);
        avr.set_input(Pin::d(2), false, to);
        steps(&mut avr, 20);
        assert_eq!(avr.register(17), flag, "high during [{from}, {to})");
    }
}

#[test]
fn choosing_the_low_level_clears_intf0_and_intf1() {
    // "This flag is always cleared when INTn is configured as a level interrupt."
    // (pin, rising-edge sense control, flag) for INT0 and INT1.
    for (pin, rising, flag) in [(Pin::d(2), 0b0011, 1), (Pin::d(3), 0b1100, 2)] {
        let mut program = store(EICRA, rising).to_vec();
        program.extend(vec![nop(); 10]);
        program.push(in_(17, EIFR));
        program.extend(store(EICRA, 0));
        program.push(in_(18, EIFR));
        let mut avr = avr(&program);
        avr.set_input(pin, true, 9);
        steps(&mut avr, 16);
        assert_eq!((avr.register(17), avr.register(18)), (flag, 0), "{pin}");
    }
}

#[test]
fn a_flag_is_timed_from_its_latch_inside_a_long_instruction() {
    // LPM takes cycles 3 to 5 (ticks 6 to 12). PD2 rises at tick 7, latched at 7, so
    // INTF0 is due at tick 12, as the IN after the LPM starts: it reads the flag.
    let mut program = store(EICRA, 0b11).to_vec();
    program.extend([lpm(), in_(17, EIFR)]);
    let mut avr = avr(&program);
    avr.set_input(Pin::d(2), true, 7);
    steps(&mut avr, 4);
    assert_eq!(avr.cycle(), 7);
    assert_eq!(avr.register(17), 1);
}

#[test]
fn reserved_bits_read_zero() {
    let mut program = vec![ldi(16, 0xff), out(EIMSK, 16), out(EIFR, 16), out(PCIFR, 16)];
    for address in [EICRA, PCICR, PCMSK0, PCMSK1, PCMSK2] {
        program.extend(sts(address, 16));
    }
    let mut avr = avr(&program);
    steps(&mut avr, 9);
    let read: Vec<u8> = [0x3d, 0x3c, 0x3b, 0x69, 0x68, 0x6b, 0x6c, 0x6d]
        .iter()
        .map(|&a| avr.data(a))
        .collect();
    assert_eq!(read, [0x03, 0, 0, 0x0f, 0x07, 0xff, 0x7f, 0xff]);
}
