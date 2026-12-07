//! Timer/Counter0 and Timer/Counter2 (clocked from the I/O clock) and their prescalers
//! (DS40002061B §15, §17, §18), without a circuit.
//!
//! On its own, from reset and undivided, cycle k spans ticks 2k to 2k + 2: the I/O
//! clock's edge k is at tick 2k, and the prescalers count from edge 0. The rule of every
//! test, from the datasheet's timing figures: a timer clock ends a slot, the time TCNT
//! holds one value, and what that value decides (a compare match, TOP, BOTTOM, MAX)
//! happens at that timer clock: the flag, the OCRx update, the OCnx pin. A register
//! write takes effect at the edge that ends the writing instruction.
//!
//! Most programs below are `ldi r16` + `sts` per write, so the k-th write (from 0) ends
//! at cycle 3(k + 1), then NOPs: one instruction per cycle.

mod common;

use common::circuit::store;
use common::timing::*;
use common::*;
use simf_avr::{AvrError, Drive, Pin, Step};

// Data addresses.
const DDRB: u16 = 0x24;
const DDRD: u16 = 0x2a;
const PORTD: u16 = 0x2b;
const TIFR0: u16 = 0x35;
const TIFR2: u16 = 0x37;
const GTCCR: u16 = 0x43;
const TCCR0A: u16 = 0x44;
const TCCR0B: u16 = 0x45;
const TCNT0: u16 = 0x46;
const OCR0A: u16 = 0x47;
const OCR0B: u16 = 0x48;
const CLKPR: u16 = 0x61;
const TIMSK0: u16 = 0x6e;
const TIMSK2: u16 = 0x70;
const TCCR2A: u16 = 0xb0;
const TCCR2B: u16 = 0xb1;
const TCNT2: u16 = 0xb2;
const OCR2A: u16 = 0xb3;
const OCR2B: u16 = 0xb4;
const ASSR: u16 = 0xb6;
// I/O addresses (OUT, SBI).
const TIFR0_IO: u8 = 0x15;
const PIND_IO: u8 = 0x09;
const SMCR_IO: u8 = 0x33;

const LOW: Drive = Drive::Low;
const HIGH: Drive = Drive::High;

// --- Each mode's waveform, from the datasheet's formulas ---

#[test]
fn ctc_toggles_ocna_at_f_over_2n_1_plus_ocr_for_every_prescaler() {
    // f_OCnx = f_clk / (2·N·(1 + OCRnx)) (§15.7.2, §18.7.2): a toggle every N·(1 + OCR)
    // cycles. The first comes when the slot of value OCR ends: OCR + 1 timer clocks
    // after the clock starts, whose first clock is the prescaler's next tap.
    let timers = [
        (
            TCCR0A,
            TCCR0B,
            OCR0A,
            DDRD,
            Pin::d(6),
            &[1u64, 8, 64, 256, 1024][..],
        ),
        (
            TCCR2A,
            TCCR2B,
            OCR2A,
            DDRB,
            Pin::b(3),
            &[1, 8, 32, 64, 128, 256, 1024],
        ),
    ];
    for (tccra, tccrb, ocra, ddr, pin, divisions) in timers {
        for (cs, &n) in (1u8..).zip(divisions) {
            for ocr in [0u8, 1, 100, 255] {
                let mut avr = chip(
                    &[
                        (ddr, 1 << pin.bit),
                        (ocra, ocr),
                        (tccra, 0x42), // COMnA0 (toggle), WGMn1 (CTC)
                        (tccrb, cs),
                    ],
                    &[],
                );
                let period = n * (u64::from(ocr) + 1);
                let first = first_clock(12, n) + u64::from(ocr) * n;
                let got = changes(&mut avr, pin, first + 3 * period);
                let expected: Vec<(u64, Drive)> = [(3, LOW)]
                    .into_iter()
                    .chain(
                        (0..4).map(|k| (first + k * period, if k % 2 == 0 { HIGH } else { LOW })),
                    )
                    .collect();
                assert_eq!(got, expected, "{pin} N = {n}, OCR = {ocr}");
            }
        }
    }
}

#[test]
fn fast_pwm_has_a_period_of_256_n_and_a_duty_of_ocr_plus_1() {
    // Timer0 mode 3, N = 8 (clocks at 16, 24 …: slot v ends at 16 + 8v), OC0A
    // non-inverting (OCR0A = 63) and OC0B inverting (OCR0B = 191). f = f_clk/(N·256)
    // (§15.7.3): a period of 2048 cycles. OC0A is set at BOTTOM (the end of slot 255,
    // cycle 2056) and cleared at the end of slot 63: high for 64·8 cycles. OC0B is set
    // at the end of slot 191 (1544) and cleared at BOTTOM.
    let mut avr = chip(
        &[
            (DDRD, 0x60),
            (OCR0A, 63),
            (OCR0B, 191),
            (TCCR0A, 0b1011_0011),
            (TCCR0B, 0x02),
        ],
        &[],
    );
    run_to(&mut avr, 4700);
    let all = avr.take_changes();
    assert_eq!(
        of(&all, Pin::d(6)),
        [
            (3, LOW),
            (2056, HIGH),
            (2568, LOW),
            (4104, HIGH),
            (4616, LOW)
        ]
    );
    assert_eq!(
        of(&all, Pin::d(5)),
        [
            (3, LOW),
            (1544, HIGH),
            (2056, LOW),
            (3592, HIGH),
            (4104, LOW)
        ]
    );
}

#[test]
fn fast_pwm_at_bottom_is_a_spike_and_at_top_is_constant() {
    // Timer2 mode 3, N = 1 from cycle 18 (slot v ends at 19 + v). OC2A with OCR2A = 0:
    // set at BOTTOM (274), cleared at the end of slot 0 (275): "a narrow spike for
    // each MAX+1 timer clock cycle". OC2B with OCR2B = 255 = TOP: the match and BOTTOM
    // come together and BOTTOM wins (Table 18-6's note, as Tables 15-3, 16-2 and 18-3
    // say), so it goes high once and stays.
    let mut avr = chip(
        &[
            (DDRB, 0x08),
            (DDRD, 0x08),
            (OCR2A, 0),
            (OCR2B, 255),
            (TCCR2A, 0b1010_0011),
            (TCCR2B, 0x01),
        ],
        &[],
    );
    run_to(&mut avr, 1100);
    let all = avr.take_changes();
    assert_eq!(
        of(&all, Pin::b(3)),
        [
            (3, LOW),
            (274, HIGH),
            (275, LOW),
            (530, HIGH),
            (531, LOW),
            (786, HIGH),
            (787, LOW),
            (1042, HIGH),
            (1043, LOW)
        ]
    );
    assert_eq!(of(&all, Pin::d(3)), [(6, LOW), (274, HIGH)]);
}

#[test]
fn fast_pwm_with_ocra_as_top_toggles_oc0a_and_sets_tov_at_top() {
    // Mode 7, N = 1 from cycle 15 (slot v ends at 16 + v), OCR0A = 99 = TOP: a period of
    // 100 cycles. COM0A = 01 with WGM02 set toggles OC0A at each TOP; OC0B (OCR0B = 24,
    // non-inverting) is set at BOTTOM and cleared at the end of slot 24.
    let mut avr = chip(
        &[
            (DDRD, 0x60),
            (OCR0A, 99),
            (OCR0B, 24),
            (TCCR0A, 0b0110_0011),
            (TCCR0B, 0b0000_1001),
        ],
        &[],
    );
    // OCF0B first at the end of slot 24 (40), TOV0 and OCF0A at TOP (115).
    assert_eq!(
        reads(&mut avr, TIFR0, &[39, 40, 114, 115]),
        [0, 0b100, 0b100, 0b111]
    );
    run_to(&mut avr, 400);
    let all = avr.take_changes();
    assert_eq!(
        of(&all, Pin::d(6)),
        [(3, LOW), (115, HIGH), (215, LOW), (315, HIGH)]
    );
    assert_eq!(
        of(&all, Pin::d(5)),
        [
            (3, LOW),
            (115, HIGH),
            (140, LOW),
            (215, HIGH),
            (240, LOW),
            (315, HIGH),
            (340, LOW)
        ]
    );
}

#[test]
fn phase_correct_pwm_has_a_period_of_510_n_and_a_duty_of_ocr_over_255() {
    // Timer0 mode 1, N = 1 from cycle 12: up from slot 0 (ending at 13), TOP's slot 255
    // ends at 268, down to slot 0, which ends at 523 (TOV0), up again. f = f_clk/(N·510)
    // (§15.7.4). OC0A (OCR0A = 64, non-inverting): cleared by the up-counting match,
    // set by the down-counting one (the end of slot 64 going down: 268 + 191 = 459):
    // high for 2·64 cycles.
    let mut avr = chip(
        &[
            (DDRD, 0x40),
            (OCR0A, 64),
            (TCCR0A, 0b1000_0001),
            (TCCR0B, 0x01),
        ],
        &[],
    );
    // OCF0B (OCR0B = 0) from the end of the first slot 0, OCF0A from the match at 77.
    assert_eq!(
        reads(&mut avr.clone(), TIFR0, &[522, 523, 1032, 1033]),
        [0b110, 0b111, 0b111, 0b111]
    );
    assert_eq!(
        reads(&mut avr.clone(), TCNT0, &[13, 267, 268, 269, 522, 523, 524]),
        [1, 255, 254, 253, 0, 1, 2]
    );
    assert_eq!(
        changes(&mut avr, Pin::d(6), 1100),
        [(3, LOW), (459, HIGH), (587, LOW), (969, HIGH), (1097, LOW)]
    );
}

#[test]
fn phase_correct_pwm_with_ocra_as_top_has_a_period_of_2_n_top() {
    // Timer2 mode 5, N = 1 from cycle 15, OCR2A = 99 = TOP: up from slot 0 (ending at
    // 16), TOP's slot ends at 115, down, slot 0 ends at 214 (TOV2): f = f_clk/(2·N·TOP)
    // (Timer1's formula; Timer2's mode 5 counts the same). OC2B (OCR2B = 25): set going
    // down at the end of slot 25 (189), cleared going up (239).
    let mut avr = chip(
        &[
            (DDRD, 0x08),
            (OCR2A, 99),
            (OCR2B, 25),
            (TCCR2A, 0b0010_0001),
            (TCCR2B, 0b0000_1001),
        ],
        &[],
    );
    assert_eq!(reads(&mut avr, TIFR2, &[213, 214]), [0b110, 0b111]);
    assert_eq!(
        changes(&mut avr, Pin::d(3), 450),
        [(3, LOW), (189, HIGH), (239, LOW), (387, HIGH), (437, LOW)]
    );
}

#[test]
fn phase_correct_pwm_at_bottom_is_low_and_at_top_is_high() {
    // OCR0A = 0: "continuously low"; OCR0A = MAX: "continuously high" for non-inverted
    // PWM (§15.7.4), here from the first TOP (268), where the output takes the
    // down-counting match's level. Inverted, the opposite.
    for (ocr, com, expected) in [
        (0u8, 0b1000_0001u8, vec![(3, LOW)]),
        (255, 0b1000_0001, vec![(3, LOW), (268, HIGH)]),
        (0, 0b1100_0001, vec![(3, LOW), (13, HIGH)]),
        (255, 0b1100_0001, vec![(3, LOW)]),
    ] {
        let mut avr = chip(
            &[(DDRD, 0x40), (OCR0A, ocr), (TCCR0A, com), (TCCR0B, 0x01)],
            &[],
        );
        assert_eq!(
            changes(&mut avr, Pin::d(6), 2000),
            expected,
            "OCR0A = {ocr}, TCCR0A = {com:#010b}"
        );
    }
}

#[test]
fn phase_correct_pwm_changes_at_top_without_a_match_when_ocr_leaves_max() {
    // §15.7.4 (p.110): with OCR0A at MAX the output is high; written 100 during the first
    // period, the new value is taken at the next TOP (778 = 268 + 510), where the output
    // falls "even though there is no Compare Match", then the down-counting match at 100
    // sets it (778 + 155) and the up-counting one clears it (1033 + 100).
    let mut tail = vec![nop(); 285];
    tail.extend(store(OCR0A, 100)); // ends at cycle 300
    let mut avr = chip(
        &[
            (DDRD, 0x40),
            (OCR0A, 255),
            (TCCR0A, 0b1000_0001),
            (TCCR0B, 0x01),
        ],
        &tail,
    );
    // The CPU reads the buffer at once.
    assert_eq!(reads(&mut avr, OCR0A, &[298, 300]), [255, 100]);
    assert_eq!(
        changes(&mut avr, Pin::d(6), 1200),
        [(3, LOW), (268, HIGH), (778, LOW), (933, HIGH), (1133, LOW)]
    );
}

// --- Flags (Figures 15-8 to 15-11, 18-8 to 18-11) ---

#[test]
fn tov_is_set_as_tcnt_goes_from_max_to_bottom() {
    // Normal mode, N = 1 from cycle 3: TCNT = cycle − 3, slot 255 ends at 259. (OCR0A
    // and OCR0B are 0: both match as the first slot 0 ends, at 4.)
    let mut avr = chip(&[(TCCR0B, 0x01)], &[]);
    let mut probe = avr.clone();
    assert_eq!(
        reads(&mut probe, TCNT0, &[3, 4, 100, 258, 259, 260]),
        [0, 1, 97, 255, 0, 1]
    );
    assert_eq!(
        reads(&mut avr, TIFR0, &[3, 4, 258, 259]),
        [0, 0b110, 0b110, 0b111]
    );
}

#[test]
fn ocf_is_set_one_timer_clock_after_the_match() {
    // Undivided (Fig 15-10's shape): OCR0A = 10, from cycle 6: the slot of 10 ends at 17.
    // (OCF0B, OCR0B = 0, from the end of slot 0.)
    let mut avr = chip(&[(OCR0A, 10), (TCCR0B, 0x01)], &[]);
    assert_eq!(reads(&mut avr.clone(), TCNT0, &[16, 17]), [10, 11]);
    assert_eq!(reads(&mut avr, TIFR0, &[16, 17]), [0b100, 0b110]);
    // Divided by 8 (Fig 15-10): clocks at 8, 16 …; slot 10 is cycles 80–87 and ends at 88.
    let mut avr = chip(&[(OCR0A, 10), (TCCR0B, 0x02)], &[]);
    assert_eq!(
        reads(&mut avr.clone(), TCNT0, &[7, 8, 87, 88]),
        [0, 1, 10, 11]
    );
    assert_eq!(
        reads(&mut avr, TIFR0, &[7, 8, 87, 88]),
        [0, 0b100, 0b100, 0b110]
    );
}

#[test]
fn in_ctc_ocf_is_set_as_the_counter_is_cleared() {
    // Fig 15-11: OCR0A = 10 from cycle 9: the slot of 10 ends at 20, with the clear.
    let mut avr = chip(&[(OCR0A, 10), (TCCR0A, 0x02), (TCCR0B, 0x01)], &[]);
    assert_eq!(reads(&mut avr.clone(), TCNT0, &[19, 20, 21]), [10, 0, 1]);
    assert_eq!(reads(&mut avr, TIFR0, &[19, 20]), [0b100, 0b110]);
}

// --- Clearing flags, interrupts ---

#[test]
fn a_flag_is_cleared_by_writing_one_and_sbi_clears_only_its_bit() {
    // OCR0A = OCR0B = 0 from cycle 6: OCF0A and OCF0B at 7, TOV0 at 262. Stopped at 306,
    // then: OUT 0 keeps all three, SBI on OCF0A clears it alone, OUT 1 clears TOV0.
    let mut tail = vec![nop(); 297];
    tail.extend(store(TCCR0B, 0)); // ends at 306
    tail.extend([
        ldi(17, 0),
        out(TIFR0_IO, 17), // ends at 308
        sbi(TIFR0_IO, 1),  // ends at 310
        ldi(17, 1),
        out(TIFR0_IO, 17), // ends at 312
    ]);
    let mut avr = chip(&[(OCR0A, 0), (TCCR0B, 0x01)], &tail);
    assert_eq!(
        reads(&mut avr, TIFR0, &[306, 308, 310, 312]),
        [0b111, 0b111, 0b101, 0b100]
    );
}

#[test]
fn a_flag_set_at_the_edge_that_ends_a_clearing_write_stays() {
    // TOV0 at 259 (from cycle 3). An OUT ending at 259 does not clear it (setting wins);
    // one ending at 260 does.
    for (nops, expected) in [(254, 1), (255, 0)] {
        let mut tail = vec![ldi(17, 1)];
        tail.extend(std::iter::repeat_n(nop(), nops));
        tail.push(out(TIFR0_IO, 17));
        let mut avr = chip(&[(TCCR0B, 0x01)], &tail);
        assert_eq!(
            reads(&mut avr, TIFR0, &[261])[0] & 1,
            expected,
            "{nops} NOPs"
        );
    }
}

#[test]
fn tov0_interrupts_at_the_first_instruction_boundary_and_clears_its_flag() {
    // From word 0x40: TIMSK0 (ends at 3), TCCR0B (6), SEI, then NOPs: TOV0 at 262.
    // (NOPs to 150, then a two-cycle loop: an instruction starts at 262.)
    let mut main = words(&[(TIMSK0, 1), (TCCR0B, 0x01)], &[sei()]);
    main.truncate(150);
    main.push(rjmp(-1));
    // TIMER0_OVF's vector is at word 0x0020 (Table 12-6): vector 16 (word 2·16).
    let mut avr = with_vectors(&main, &[(16, &[reti()])]);
    assert_eq!(next_interrupt(&mut avr, 1000), (16, 262));
    assert_eq!(avr.data(TIFR0) & 1, 0, "entering the vector clears TOV0");
    assert_eq!(avr.pc(), 0x0020);
}

#[test]
fn each_timer_interrupt_jumps_to_its_address_in_table_12_6() {
    // Each flag alone, with its enable: (TIMSK, bit, the timer's setup, its address).
    let cases: [(u16, u8, (u16, u8), u16); 6] = [
        (TIMSK2, 0b010, (TCCR2B, 0x01), 0x000e), // TIMER2_COMPA
        (TIMSK2, 0b100, (TCCR2B, 0x01), 0x0010), // TIMER2_COMPB
        (TIMSK2, 0b001, (TCCR2B, 0x01), 0x0012), // TIMER2_OVF
        (TIMSK0, 0b010, (TCCR0B, 0x01), 0x001c), // TIMER0_COMPA
        (TIMSK0, 0b100, (TCCR0B, 0x01), 0x001e), // TIMER0_COMPB
        (TIMSK0, 0b001, (TCCR0B, 0x01), 0x0020), // TIMER0_OVF
    ];
    for (timsk, bit, setup, address) in cases {
        let mut main = words(&[(timsk, bit), setup], &[sei()]);
        main.truncate(150);
        main.push(rjmp(-1));
        let vector = usize::from(address / 2);
        let mut avr = with_vectors(&main, &[(vector, &[reti()])]);
        assert_eq!(next_interrupt(&mut avr, 1000).0, vector, "{address:#06x}");
        assert_eq!(avr.pc(), address);
    }
}

#[test]
fn the_lowest_vector_goes_first() {
    // Timer2's COMPA (word 0x0E) at 10 and Timer0's OVF (word 0x20) at 268, flagged
    // before SEI at 312 (after a 299-cycle loop), and INT0 (word 0x02) raised.
    let mut main = words(
        &[(TIMSK0, 1), (TIMSK2, 0b010), (TCCR2B, 0x01), (TCCR0B, 0x01)],
        &[],
    );
    main.truncate(12);
    main.extend([
        ldi(17, 100),
        dec(17),
        brne(-2),
        sei(),
        nop(),
        nop(),
        rjmp(-1),
    ]);
    let handlers: [(usize, &[u16]); 3] = [(1, &[reti()]), (7, &[reti()]), (16, &[reti()])];
    let mut avr = with_vectors(&main, &handlers);
    avr.raise_interrupt(1);
    let order: Vec<usize> = (0..3).map(|_| next_interrupt(&mut avr, 1000).0).collect();
    assert_eq!(order, [1, 7, 16]);
}

// --- The compare unit ---

#[test]
fn fast_pwm_takes_a_new_ocr_at_bottom() {
    // Mode 3, N = 1 from 12 (slot v ends at 13 + v), OCR0A = 100: high at BOTTOM (268),
    // low at the end of slot 100 (369). OCR0A = 50 written at 300 is buffered: this
    // period still ends its high at 369, the next at 524 + 51.
    let mut tail = vec![nop(); 285];
    tail.extend(store(OCR0A, 50)); // ends at 300
    let mut avr = chip(
        &[
            (DDRD, 0x40),
            (OCR0A, 100),
            (TCCR0A, 0b1000_0011),
            (TCCR0B, 0x01),
        ],
        &tail,
    );
    assert_eq!(
        changes(&mut avr, Pin::d(6), 800),
        [
            (3, LOW),
            (268, HIGH),
            (369, LOW),
            (524, HIGH),
            (575, LOW),
            (780, HIGH)
        ]
    );
}

#[test]
fn in_ctc_a_new_ocr_below_tcnt_misses_the_match_and_wraps_at_max() {
    // OCR0A = 200 from cycle 9 (TCNT = cycle − 9); OCR0A = 100 written at 149, when TCNT
    // is 140: the match is missed, TCNT counts to MAX, wraps with TOV0 at 265, and
    // matches 100 at 265 + 101.
    let mut tail = vec![nop(); 137];
    tail.extend(store(OCR0A, 100)); // ends at 149
    // (OCF0B, OCR0B = 0, from the end of the first slot 0, at 10.)
    let mut avr = chip(&[(OCR0A, 200), (TCCR0A, 0x02), (TCCR0B, 0x01)], &tail);
    assert_eq!(
        reads(&mut avr, TIFR0, &[147, 210, 264, 265, 365, 366]),
        [0b100, 0b100, 0b100, 0b101, 0b101, 0b111]
    );
}

#[test]
fn a_tcnt_write_blocks_the_next_match_and_wins_over_the_count() {
    // OCR0A = 50, counting from 6; TCNT0 = 50 written at 9: the slot of 50 ends at 10
    // without a match; TOV0 at 215 (the slot of 255 ends at 9 + 206), then the match at
    // 215 + 51. (OCF0B, OCR0B = 0, from 7.)
    let mut avr = chip(&[(OCR0A, 50), (TCCR0B, 0x01), (TCNT0, 50)], &[]);
    assert_eq!(
        reads(&mut avr.clone(), TCNT0, &[7, 9, 10]),
        [1, 50, 51],
        "the written value, not the count, at the write's edge"
    );
    assert_eq!(
        reads(&mut avr, TIFR0, &[10, 214, 215, 265, 266]),
        [0b100, 0b100, 0b101, 0b101, 0b111]
    );
}

#[test]
fn a_tcnt_write_while_stopped_blocks_the_first_match_once_it_runs() {
    // TCNT0 = OCR0A = 5 written while stopped (at 6), started at 9: the slot of 5 ends
    // at 10 without a match (§15.5.2: "even when the timer is stopped"). TOV0 at 260,
    // OCF0B (OCR0B = 0) at 261, OCF0A at 266.
    let mut avr = chip(&[(OCR0A, 5), (TCNT0, 5), (TCCR0B, 0x01)], &[]);
    assert_eq!(
        reads(&mut avr, TIFR0, &[10, 259, 260, 265, 266]),
        [0, 0, 0b001, 0b101, 0b111]
    );
}

#[test]
fn foc_forces_the_output_alone_outside_the_pwm_modes() {
    // Normal mode, COM0A = 01: each FOC0A toggles OC0A at the write's end, sets no flag,
    // and reads 0.
    let mut avr = chip(
        &[(DDRD, 0x40), (TCCR0A, 0x40), (TCCR0B, 0x80), (TCCR0B, 0x80)],
        &[],
    );
    assert_eq!(
        changes(&mut avr, Pin::d(6), 20),
        [(3, LOW), (9, HIGH), (12, LOW)]
    );
    assert_eq!((avr.data(TIFR0), avr.data(TCCR0B)), (0, 0));
    // In CTC it does not clear the counter: TCNT counts on.
    let mut avr = chip(
        &[(OCR0A, 200), (TCCR0A, 0x42), (TCCR0B, 0x01), (TCCR0B, 0x81)],
        &[],
    );
    assert_eq!(reads(&mut avr, TCNT0, &[12, 13]), [3, 4]);
    // In fast PWM (COM0A = 11, set on match) it does nothing.
    let mut avr = chip(&[(DDRD, 0x40), (TCCR0A, 0xc3), (TCCR0B, 0x80)], &[]);
    assert_eq!(changes(&mut avr, Pin::d(6), 20), [(3, LOW)]);
}

#[test]
fn the_compare_output_takes_the_pin_at_once_and_ddr_still_decides() {
    // PORTD6 high, DDRD6 output: high at 6; COM0A = 01 at 9 shows OC0A (low); COM0A = 0
    // at 12 gives the pin back to PORTD.
    let mut avr = chip(
        &[(PORTD, 0x40), (DDRD, 0x40), (TCCR0A, 0x40), (TCCR0A, 0x00)],
        &[],
    );
    assert_eq!(
        changes(&mut avr, Pin::d(6), 20),
        [
            (3, Drive::Input { pull_up: true }),
            (6, HIGH),
            (9, LOW),
            (12, HIGH)
        ]
    );
    // An input: the compare output does not show and PORTD keeps its pull-up, until
    // DDRD makes it an output (OC0A high from the FOC0A at 9).
    let mut avr = chip(
        &[(PORTD, 0x40), (TCCR0A, 0x40), (TCCR0B, 0x80), (DDRD, 0x40)],
        &[],
    );
    assert_eq!(
        changes(&mut avr, Pin::d(6), 20),
        [(3, Drive::Input { pull_up: true }), (12, HIGH)]
    );
}

#[test]
fn the_oc_register_keeps_its_level_across_modes_and_a_reset_clears_it() {
    // OC0A set high by FOC0A in normal mode, then CTC: still high. After a reset the same
    // connection shows low.
    let setup = [(DDRD, 0x40), (TCCR0A, 0x40), (TCCR0B, 0x80), (TCCR0A, 0x42)];
    let mut avr = chip(&setup, &[]);
    assert_eq!(changes(&mut avr, Pin::d(6), 20), [(3, LOW), (9, HIGH)]);
    // After a reset the program runs again: connecting OC0A at 6 shows it low (it was
    // high before the reset) until the FOC0A at 9.
    avr.reset();
    assert_eq!(changes(&mut avr, Pin::d(6), 7), [(3, LOW)]);
}

// --- Rulings where the datasheet is silent ---

#[test]
fn above_top_the_counter_counts_to_max_and_wraps() {
    // Mode 7 with OCR0A = 50, TCNT0 = 100 written while stopped, started at 12: slot 255
    // ends at 12 + 156 (a wrap, no TOV0: mode 7 sets it at TOP), then the slot of 50 ends
    // at 168 + 51 with OCF0A and TOV0.
    let mut avr = chip(
        &[(OCR0A, 50), (TCCR0A, 0x03), (TCNT0, 100), (TCCR0B, 0x09)],
        &[],
    );
    // (OCF0B, OCR0B = 0, as the slot of 0 after the wrap ends, at 169.)
    assert_eq!(
        reads(&mut avr.clone(), TCNT0, &[167, 168, 169]),
        [255, 0, 1]
    );
    assert_eq!(reads(&mut avr, TIFR0, &[168, 218, 219]), [0, 0b100, 0b111]);
}

#[test]
fn a_tcnt_write_keeps_the_direction_of_a_dual_slope_count() {
    // Mode 1 from 6: TOP's slot ends at 262, then down (TCNT = 516 − cycle). TCNT0 = 100
    // written at 300 counts on down.
    let mut tail = vec![nop(); 291];
    tail.extend(store(TCNT0, 100)); // ends at 300
    let mut avr = chip(&[(TCCR0A, 0x01), (TCCR0B, 0x01)], &tail);
    assert_eq!(reads(&mut avr, TCNT0, &[298, 300, 301]), [218, 100, 99]);
}

// --- The prescalers (§17, §18.10) ---

#[test]
fn the_prescaler_runs_free_so_the_first_count_waits_for_its_tap() {
    // N = 64 started at 3 or at 33: both count first at 64.
    let mut avr = chip(&[(TCCR0B, 0x03)], &[]);
    assert_eq!(reads(&mut avr, TCNT0, &[63, 64, 127, 128]), [0, 1, 1, 2]);
    let mut late = vec![nop(); 30];
    late.extend(store(TCCR0B, 0x03)); // ends at 33
    let mut started_late = chip(&[], &late);
    assert_eq!(reads(&mut started_late, TCNT0, &[63, 64]), [0, 1]);
}

#[test]
fn psrsync_resets_the_prescaler_and_reads_zero_again() {
    // PSRSYNC at 3: the taps of 64 at 67, 131.
    let mut avr = chip(&[(GTCCR, 0x01), (TCCR0B, 0x03)], &[]);
    assert_eq!(avr.data(GTCCR), 0);
    assert_eq!(reads(&mut avr, TCNT0, &[66, 67, 130, 131]), [0, 1, 1, 2]);
    assert_eq!(avr.data(GTCCR), 0);
}

#[test]
fn tsm_holds_the_prescaled_clocks_until_it_is_cleared() {
    // TSM, PSRASY and PSRSYNC at 3 hold both prescalers: Timer0 at N = 64 waits until
    // GTCCR = 0 at 103 lets it count from there, first at 167. The undivided Timer2 does
    // not go through its prescaler (Figure 18-12) and counts from 9.
    let mut tail = vec![nop(); 91];
    tail.extend(store(GTCCR, 0)); // ends at 103
    let mut avr = chip(&[(GTCCR, 0x83), (TCCR0B, 0x03), (TCCR2B, 0x01)], &tail);
    assert_eq!(reads(&mut avr, GTCCR, &[10]), [0x83]);
    assert_eq!(reads(&mut avr.clone(), TCNT2, &[10, 11]), [1, 2]);
    assert_eq!(reads(&mut avr, TCNT0, &[101, 103, 166, 167]), [0, 0, 0, 1]);
    assert_eq!(avr.data(GTCCR), 0);
}

#[test]
fn psrasy_resets_timer2s_prescaler_alone() {
    // PSRASY at 3: Timer2 (N = 64) first counts at 67, Timer0 (N = 64) at 64.
    let mut avr = chip(&[(GTCCR, 0x02), (TCCR0B, 0x03), (TCCR2B, 0x04)], &[]);
    assert_eq!(reads(&mut avr.clone(), TCNT0, &[63, 64]), [0, 1]);
    assert_eq!(reads(&mut avr, TCNT2, &[66, 67]), [0, 1]);
}

#[test]
fn a_divided_cpu_clock_stretches_every_timer_period() {
    // CTC toggling every 10 cycles from 12; CLKPR divides the clock by 2 at about cycle
    // 80: the toggles, 20 ticks apart, become 40 ticks apart.
    let mut tail = vec![nop(); 60];
    tail.extend(store(CLKPR, 0x80));
    tail.extend(store(CLKPR, 0x01));
    let mut avr = chip(
        &[(DDRD, 0x40), (OCR0A, 9), (TCCR0A, 0x42), (TCCR0B, 0x01)],
        &tail,
    );
    while avr.ticks() < 1000 {
        avr.step().unwrap();
    }
    let ticks: Vec<u64> = avr
        .take_changes()
        .iter()
        .filter(|c| c.pin == Pin::d(6))
        .map(|c| c.ticks)
        .collect();
    let gaps: Vec<u64> = ticks.windows(2).skip(1).map(|w| w[1] - w[0]).collect();
    assert_eq!(&gaps[..3], [20, 20, 20]);
    assert!(gaps.ends_with(&[40, 40, 40, 40]), "{gaps:?}");
}

// --- Sleeping ---

#[test]
fn idle_sleep_is_woken_by_a_timer_interrupt() {
    // TIMSK0 (3), TCCR0B (6), SEI (7), SMCR SE (9), SLEEP (10): asleep from 10; TOV0 at
    // 262 wakes it: four cycles to wake and four to enter the vector, so the handler
    // starts at 270.
    let mut main = words(&[(TIMSK0, 1), (TCCR0B, 0x01)], &[]);
    main.truncate(6);
    main.extend([sei(), ldi(16, 1), out(SMCR_IO, 16), sleep(), rjmp(-1)]);
    let mut avr = with_vectors(&main, &[(16, &[reti()])]);
    for _ in 0..8 {
        avr.step().unwrap();
    }
    assert!(avr.is_sleeping());
    assert_eq!(avr.ticks(), 20);
    assert_eq!(avr.step().unwrap(), Step::Interrupt(16));
    assert_eq!(avr.ticks(), 2 * 270);
    assert!(!avr.is_sleeping());
}

#[test]
fn asleep_on_its_own_a_timer_still_changes_its_pin() {
    // CTC toggling PD6 every 10 cycles from 12 (first at 22), then SLEEP with interrupts
    // off: each step lets time pass to the next toggle.
    let tail = [ldi(17, 1), out(SMCR_IO, 17), sleep()];
    let mut avr = chip(
        &[(DDRD, 0x40), (OCR0A, 9), (TCCR0A, 0x42), (TCCR0B, 0x01)],
        &tail,
    );
    while !avr.is_sleeping() {
        avr.step().unwrap();
    }
    assert_eq!(avr.ticks(), 2 * 15);
    avr.take_changes();
    let mut seen = Vec::new();
    for _ in 0..4 {
        assert_eq!(avr.step().unwrap(), Step::Asleep);
        seen.extend(of(&avr.take_changes(), Pin::d(6)));
    }
    assert_eq!(seen, [(22, HIGH), (32, LOW), (42, HIGH), (52, LOW)]);
}

// --- On its own, the pins read what the timers drive ---

#[test]
fn pinx_reads_every_toggle_even_inside_a_long_instruction() {
    // OCR0A = 0: OC0A toggles at every edge from 10. An LPM (cycles 9–11), then IN at 12
    // reads the level at the falling edge before it (two toggles: low), IN at 13 three
    // (high).
    let tail = [lpm(), in_(20, PIND_IO), in_(21, PIND_IO)];
    let mut avr = chip(&[(DDRD, 0x40), (TCCR0A, 0x42), (TCCR0B, 0x01)], &tail);
    run_to(&mut avr, 14);
    assert_eq!(
        (avr.register(20) & 0x40, avr.register(21) & 0x40),
        (0, 0x40)
    );
}

// --- What the mutation check asked for ---

/// Bit `mask` of each value.
fn bits(values: Vec<u8>, mask: u8) -> Vec<u8> {
    values.into_iter().map(|v| v & mask).collect()
}

#[test]
fn a_tcnt_write_blocks_only_the_next_timer_clock() {
    // OCR0A = 20, counting from 6; TCNT0 = 10 written at 9: the slot of 20 ends at 20,
    // ten clocks later, with its match.
    let mut avr = chip(&[(OCR0A, 20), (TCCR0B, 0x01), (TCNT0, 10)], &[]);
    assert_eq!(bits(reads(&mut avr, TIFR0, &[19, 20]), 0b010), [0, 0b010]);
}

#[test]
fn a_tcnt_write_blocks_a_top_that_is_a_compare_value_but_not_a_fixed_one() {
    // CTC with OCR0A = 50, from 9; TCNT0 = 50 written at 12: no clear at 13 (§16.7.3:
    // "the compare match for the TOP will be ignored"), so it counts on, to MAX, and
    // wraps with TOV0 at 12 + 206.
    let mut avr = chip(
        &[(OCR0A, 50), (TCCR0A, 0x02), (TCCR0B, 0x01), (TCNT0, 50)],
        &[],
    );
    assert_eq!(reads(&mut avr.clone(), TCNT0, &[12, 13, 14]), [50, 51, 52]);
    assert_eq!(bits(reads(&mut avr, TIFR0, &[217, 218]), 1), [0, 1]);
    // Fast PWM's TOP is fixed (0xFF): TCNT0 = 255 written at 9 still ends at 10 with
    // TOV0 and BOTTOM.
    let mut avr = chip(&[(TCCR0A, 0x03), (TCCR0B, 0x01), (TCNT0, 255)], &[]);
    assert_eq!(reads(&mut avr.clone(), TCNT0, &[9, 10]), [255, 0]);
    assert_eq!(bits(reads(&mut avr, TIFR0, &[9, 10]), 1), [0, 1]);
}

#[test]
fn phase_correct_above_top_wraps_at_max_without_tov() {
    // Mode 5, OCR0A = 50, TCNT0 = 100 written while stopped, started at 12: up to MAX
    // (slot 255 ends at 168), a wrap without TOV0, up to TOP (slot 50 ends at 219), down,
    // and TOV0 as the BOTTOM slot ends at 269.
    let mut avr = chip(
        &[(OCR0A, 50), (TCCR0A, 0x01), (TCNT0, 100), (TCCR0B, 0x09)],
        &[],
    );
    assert_eq!(
        bits(reads(&mut avr, TIFR0, &[168, 169, 268, 269]), 1),
        [0, 0, 0, 1]
    );
}

#[test]
fn a_disconnected_output_keeps_its_register_through_matches() {
    // OC0A set high by FOC0A (at 9), disconnected at 12 (the pin back to PORTD6, low),
    // the timer started at 15 with OCR0A = 0: matches at 16, 272 … with COM0A = 0 leave
    // the OC0A register alone (§15.6.1), so connecting it again at 300 shows it high.
    let mut tail = vec![nop(); 282];
    tail.extend(store(TCCR0A, 0x40)); // ends at 300
    let mut avr = chip(
        &[
            (DDRD, 0x40),
            (TCCR0A, 0x40),
            (TCCR0B, 0x80),
            (TCCR0A, 0x00),
            (TCCR0B, 0x01),
        ],
        &tail,
    );
    assert_eq!(
        changes(&mut avr, Pin::d(6), 400),
        [(3, LOW), (9, HIGH), (12, LOW), (300, HIGH)]
    );
}

#[test]
fn com_01_is_normal_port_operation_in_fast_pwm_with_wgm02_clear() {
    // Table 15-3: COM0A = 01 in mode 3 leaves PD6 to PORTD (high), toggling nothing.
    let mut avr = chip(
        &[(PORTD, 0x40), (DDRD, 0x40), (TCCR0A, 0x43), (TCCR0B, 0x01)],
        &[],
    );
    assert_eq!(
        changes(&mut avr, Pin::d(6), 600),
        [(3, Drive::Input { pull_up: true }), (6, HIGH)]
    );
}

#[test]
fn each_foc_bit_forces_its_own_output() {
    // COM0A and COM0B toggle: FOC0B (bit 6) at 9 toggles OC0B alone, FOC0A (bit 7) at 12
    // OC0A alone.
    let mut avr = chip(
        &[(DDRD, 0x60), (TCCR0A, 0x50), (TCCR0B, 0x40), (TCCR0B, 0x80)],
        &[],
    );
    run_to(&mut avr, 20);
    let all = avr.take_changes();
    assert_eq!(of(&all, Pin::d(5)), [(3, LOW), (9, HIGH)]);
    assert_eq!(of(&all, Pin::d(6)), [(3, LOW), (12, HIGH)]);
}

#[test]
fn leaving_a_pwm_mode_the_comparator_takes_the_buffered_ocr() {
    // Fast PWM from 9 with OCR0A = 10 (its match at 20); OCR0A = 100 written at 30 waits
    // in the buffer; normal mode from 33 compares with 100: OCF0A, cleared at 35, again
    // as the slot of 100 ends at 110.
    let mut tail = vec![nop(); 18];
    tail.extend(store(OCR0A, 100)); // ends at 30
    tail.extend(store(TCCR0A, 0x00)); // ends at 33
    tail.extend([ldi(17, 0x07), out(TIFR0_IO, 17)]); // ends at 35
    let mut avr = chip(&[(OCR0A, 10), (TCCR0A, 0x03), (TCCR0B, 0x01)], &tail);
    assert_eq!(
        bits(reads(&mut avr, TIFR0, &[35, 109, 110]), 0b010),
        [0, 0, 0b010]
    );
}

#[test]
fn a_timer_changes_its_pin_while_an_interrupt_is_entered() {
    // Timer2 toggles OC2A (PB3) at every cycle; TOV0's interrupt is entered in four
    // cycles, during which the toggles go on: after the step that enters it, the pin's
    // last change is at its end.
    let mut main = words(
        &[
            (DDRB, 0x08),
            (TCCR2A, 0x42),
            (TCCR2B, 0x01),
            (TIMSK0, 1),
            (TCCR0B, 0x01),
        ],
        &[sei()],
    );
    main.truncate(150);
    main.push(rjmp(-1));
    let mut avr = with_vectors(&main, &[(16, &[reti()])]);
    loop {
        if let Step::Interrupt(16) = avr.step().unwrap() {
            break;
        }
        assert!(avr.ticks() < 2000);
    }
    let last = *of(&avr.take_changes(), Pin::b(3)).last().unwrap();
    assert_eq!(2 * last.0, avr.ticks());
}

#[test]
fn a_faster_cpu_clock_brings_the_timers_events_forward() {
    // The clock divided by 8, Timer0 started, then undivided again: TOV0 comes 256 I/O
    // clocks after the start, the last of them short, and its handler, entered at once
    // from the NOPs, reads TCNT0 after the four cycles of the entry: 4.
    let mut main = Vec::new();
    main.extend(store(CLKPR, 0x80));
    main.extend(store(CLKPR, 0x03));
    main.extend(store(TIMSK0, 1));
    main.extend(store(TCCR0B, 0x01));
    main.push(sei());
    main.extend(store(CLKPR, 0x80));
    main.extend(store(CLKPR, 0x00));
    main.extend(std::iter::repeat_n(nop(), 150));
    main.push(rjmp(-151));
    let mut avr = with_vectors(&main, &[(16, &[in_(20, 0x26), reti()])]);
    for _ in 0..2000 {
        if let Step::Interrupt(16) = avr.step().unwrap() {
            avr.step().unwrap();
            assert_eq!(avr.register(20), 4);
            return;
        }
    }
    panic!("no TOV0 interrupt");
}

#[test]
fn on_its_own_the_changes_of_two_timers_come_in_time_order() {
    // OC0A toggles every 3 cycles, OC2A every 2, under 3-cycle LPMs: each instruction's
    // end brings both timers up to it, with changes of each between.
    let mut avr = chip(
        &[
            (DDRD, 0x40),
            (DDRB, 0x08),
            (OCR0A, 2),
            (TCCR0A, 0x42),
            (OCR2A, 1),
            (TCCR2A, 0x42),
            (TCCR2B, 0x01),
            (TCCR0B, 0x01),
        ],
        &[lpm(); 300],
    );
    run_to(&mut avr, 600);
    let ticks: Vec<u64> = avr.take_changes().iter().map(|c| c.ticks).collect();
    assert!(ticks.len() > 300, "{}", ticks.len());
    assert!(ticks.windows(2).all(|w| w[0] <= w[1]), "{ticks:?}");
}

// --- What the review asked for ---

#[test]
fn leaving_a_dual_slope_mode_counts_up_again() {
    // Mode 1 from 6, counting down after TOP's slot (ending at 262): TCNT = 516 − cycle.
    // Normal mode from 300, where TCNT is 216: up to MAX, TOV0 as its slot ends at 340.
    let mut tail = vec![nop(); 291];
    tail.extend(store(TCCR0A, 0x00)); // ends at 300
    let mut avr = chip(&[(TCCR0A, 0x01), (TCCR0B, 0x01)], &tail);
    assert_eq!(
        reads(&mut avr.clone(), TCNT0, &[298, 300, 301, 302]),
        [218, 216, 217, 218]
    );
    assert_eq!(bits(reads(&mut avr, TIFR0, &[339, 340]), 1), [0, 1]);
}

#[test]
fn asleep_with_nothing_its_timers_do_seen_no_time_passes() {
    // Interrupts off: CTC with OC0A disconnected; OC0A toggling on PD6, an input; fast PWM
    // with OCR0A at MAX, constant after its first BOTTOM (its one change). Each sleeps
    // for ever: a step while asleep returns at once, with no time passing.
    let cases: [(&[(u16, u8)], usize); 3] = [
        (&[(OCR0A, 9), (TCCR0A, 0x02), (TCCR0B, 0x01)], 0),
        (&[(OCR0A, 9), (TCCR0A, 0x42), (TCCR0B, 0x01)], 0),
        (
            &[(DDRD, 0x40), (OCR0A, 255), (TCCR0A, 0x83), (TCCR0B, 0x01)],
            1,
        ),
    ];
    for (writes, edges) in cases {
        let tail = [ldi(17, 1), out(SMCR_IO, 17), sleep()];
        let mut avr = chip(writes, &tail);
        while !avr.is_sleeping() {
            avr.step().unwrap();
        }
        avr.take_changes();
        for _ in 0..edges {
            assert_eq!(avr.step().unwrap(), Step::Asleep);
        }
        assert_eq!(
            of(&avr.take_changes(), Pin::d(6)).len(),
            edges,
            "{writes:?}"
        );
        let now = avr.ticks();
        assert_eq!(avr.step().unwrap(), Step::Asleep);
        assert_eq!(avr.ticks(), now, "{writes:?}");
    }
}

#[test]
fn a_toggle_inside_a_port_write_sees_the_port_as_it_was() {
    // OC2A toggles PB3 at every edge from 10. CBI DDRB, 3 runs from 11 to 13: the toggle
    // at 12 is still an output's; PB3 becomes an input at 13.
    let mut avr = chip(
        &[(DDRB, 0x08), (TCCR2A, 0x42), (TCCR2B, 0x01)],
        &[nop(), nop(), cbi(0x04, 3)],
    );
    assert_eq!(
        changes(&mut avr, Pin::b(3), 14),
        [
            (3, LOW),
            (10, HIGH),
            (11, LOW),
            (12, HIGH),
            (13, Drive::Input { pull_up: false })
        ]
    );
    // OC0A toggles PD6 at every edge from 10; SBI PORTD, 0 runs from 9 to 11, with a
    // toggle at 10: PD0 (an output) is high from 11, so IN at 11 still reads it low, IN
    // at 12 high (Figure 14-4).
    let mut avr = chip(
        &[(DDRD, 0x41), (TCCR0A, 0x42), (TCCR0B, 0x01)],
        &[sbi(0x0b, 0), in_(20, PIND_IO), in_(21, PIND_IO)],
    );
    run_to(&mut avr, 13);
    assert_eq!((avr.register(20) & 1, avr.register(21) & 1), (0, 1));
}

#[test]
fn tsm_alone_holds_nothing() {
    // TSM with PSRSYNC and PSRASY written 0: the prescalers run; Timer0 at N = 64 counts
    // first at 64. TSM reads back.
    let mut avr = chip(&[(GTCCR, 0x80), (TCCR0B, 0x03)], &[]);
    assert_eq!(reads(&mut avr.clone(), GTCCR, &[6]), [0x80]);
    assert_eq!(reads(&mut avr, TCNT0, &[63, 64]), [0, 1]);
}

// --- Registers and errors ---

#[test]
fn the_timers_registers_read_back_their_bits() {
    let cases: [(u16, u8, u8); 14] = [
        (TCCR0A, 0xff, 0xf3),
        (TCCR0B, 0xf2, 0x02), // FOC0A/B read 0, bits 5:4 reserved; CS 2
        (TCNT0, 0xff, 0xff),
        (OCR0A, 0xff, 0xff),
        (OCR0B, 0xff, 0xff),
        (TIMSK0, 0xff, 0x07),
        (TIFR0, 0xff, 0x00), // writing 1 clears
        (TCCR2A, 0xff, 0xf3),
        (TCCR2B, 0xf7, 0x07),
        (OCR2A, 0xff, 0xff),
        (OCR2B, 0xff, 0xff),
        (TIMSK2, 0xff, 0x07),
        (GTCCR, 0x83, 0x83), // held by TSM
        (ASSR, 0x00, 0x00),
    ];
    for (address, value, read) in cases {
        let mut avr = chip(&[(address, value)], &[]);
        assert_eq!(avr.data(address), 0, "{address:#04x} at reset");
        run_to(&mut avr, 3);
        assert_eq!(avr.data(address), read, "{address:#04x}");
    }
}

#[test]
fn reserved_settings_and_unmodeled_clocks_stop_the_program() {
    let run = |writes: &[(u16, u8)]| {
        let mut avr = chip(writes, &[]);
        (0..4).find_map(|_| avr.step().err())
    };
    for (writes, wanted) in [
        (&[(TCCR0B, 0x08)][..], "reserved waveform generation mode 4"),
        (
            &[(TCCR2A, 0x02), (TCCR2B, 0x08)],
            "reserved waveform generation mode 6",
        ),
        (&[(TCCR0A, 0x13)], "COMnB1:0 = 01"),
    ] {
        match run(writes) {
            Some(AvrError::Reserved { what, .. }) => assert!(what.contains(wanted), "{what}"),
            other => panic!("{writes:?}: {other:?}"),
        }
    }
    // (T0 as Timer0's clock is modeled since 7e2: see `timer1.rs`; Timer2's asynchronous
    // clock since 7e3, with the timer oscillator, which a bare processor lacks: see
    // `timer2_async.rs`.)
    match run(&[(ASSR, 0x20)]) {
        Some(AvrError::Forbidden { what, .. }) => assert!(what.contains("asynchronous"), "{what}"),
        other => panic!("ASSR: {other:?}"),
    }
}
