//! The ADC on its own (DS40002061B §24): its prescaler, the conversions' timing (Table
//! 24-1, Figures 24-4 to 24-7), auto triggering, the result, and what the 7g1 rulings
//! decide where the datasheet is silent.
//!
//! The chip runs undivided: cycle k spans ticks 2k to 2k + 2, and CPU clock edge k is
//! at tick 2k. A store `ldi r16` + `sts` ending at cycle E takes effect at edge E. The
//! ADC's prescaler counts from the edge where ADEN was set; its clock rises every `d`
//! edges from there (`d` the division). The analog source is a ramp on ADC0 that reads
//! as the sample's cycle (mod 1000), so a result says when the sample was taken.

mod common;

use common::timing::run_to;
use common::*;
use simf_avr::{Avr, AvrError, Pin, Step, Ticks, Warning};

const ADCL: u16 = 0x78;
const ADCH: u16 = 0x79;
const ADCSRA: u16 = 0x7a;
const ADCSRB: u16 = 0x7b;
const ADMUX: u16 = 0x7c;
const EICRA: u16 = 0x69;
const EIFR: u16 = 0x3c;
const PRR: u16 = 0x64;

const ADEN: u8 = 0x80;
const ADSC: u8 = 0x40;
const ADATE: u8 = 0x20;
const ADIF: u8 = 0x10;
const ADIE: u8 = 0x08;

/// ADMUX: AVCC as the reference, channel ADC0.
const AVCC_ADC0: u8 = 0x40;

/// The ADC's vector: Table 12-6's ADC at word 0x002A.
const ADC_VECTOR: usize = 0x2a / 2;

/// ADPS2:0 for each division (000 divides by 2 too).
const DIVISIONS: [(u8, u64); 8] = [
    (0, 2),
    (1, 2),
    (2, 4),
    (3, 8),
    (4, 16),
    (5, 32),
    (6, 64),
    (7, 128),
];

/// ADC0 a ramp that reads as the sample's cycle (mod 1000) against 5.12 V: that many
/// LSBs, in the middle of its code; ADC1 at 1 V (200); the others 0 V; AREF and AVCC
/// 5.12 V.
fn ramp(tick: Ticks) -> [f64; 8] {
    let cycle = (tick / 2) % 1000;
    [cycle as f64 * 0.005, 1.0, 0.0, 0.0, 0.0, 0.0, 5.12, 5.12]
}

/// A processor making each store (cycle, address, value), `ldi r16` + `sts` ending at
/// that cycle with NOPs between, then NOPs; sampling [`ramp`].
fn program(stores: &[(u64, u16, u8)]) -> Avr {
    let mut words = Vec::new();
    let mut cycle = 0;
    for &(end, address, value) in stores {
        assert!(end >= cycle + 3, "store at {end}");
        words.extend(vec![nop(); (end - 3 - cycle) as usize]);
        words.push(ldi(16, value));
        words.extend(sts(address, 16));
        cycle = end;
    }
    words.extend(vec![nop(); 8000]);
    let mut avr = avr(&words);
    avr.set_analog_source(ramp);
    avr
}

/// The first rising edge of the ADC clock after edge `after`, the prescaler counting
/// from `origin` with division `d` (the ruling C4: strictly after).
fn next_adc_edge(origin: u64, after: u64, d: u64) -> u64 {
    origin + ((after - origin) / d + 1) * d
}

/// Peeks `address` once an instruction starts at cycle `cycle`.
fn at(avr: &mut Avr, cycle: u64, address: u16) -> u8 {
    run_to(avr, cycle);
    assert_eq!(
        avr.ticks(),
        2 * cycle,
        "an instruction starts at cycle {cycle}"
    );
    avr.data(address)
}

/// The 10-bit result as ADCH:ADCL show it (ADLAR clear).
fn result(avr: &Avr) -> u16 {
    u16::from(avr.data(ADCH)) << 8 | u16::from(avr.data(ADCL))
}

#[test]
fn a_first_conversion_takes_25_adc_clocks_and_samples_at_13_5_then_13_and_1_5() {
    // ADEN at 3 (the prescaler from there), ADSC at 9: the conversion starts at the
    // next ADC clock edge S, samples at S + 13.5 d and ends at S + 25 d (Fig 24-4):
    // ADSC clears, ADIF sets and the result is written there. The next ADSC, written
    // 20 cycles after, starts at the ADC clock edge after it: sample at + 1.5 d, end at
    // + 13 d (Fig 24-5).
    for (adps, d) in DIVISIONS {
        let s1 = next_adc_edge(3, 9, d);
        let (hold1, end1) = (s1 + 27 * d / 2, s1 + 25 * d);
        let w2 = end1 + 20;
        let s2 = next_adc_edge(3, w2, d);
        let (hold2, end2) = (s2 + 3 * d / 2, s2 + 13 * d);
        let mut avr = program(&[
            (3, ADCSRA, ADEN | adps),
            (6, ADMUX, AVCC_ADC0),
            (9, ADCSRA, ADEN | ADSC | adps),
            (w2, ADCSRA, ADEN | ADSC | adps),
        ]);
        let csr = |v: u8| v & (ADSC | ADIF);
        assert_eq!(csr(at(&mut avr, 10, ADCSRA)), ADSC, "d {d}: from the write");
        assert_eq!(csr(at(&mut avr, end1 - 1, ADCSRA)), ADSC, "d {d}");
        assert_eq!(csr(at(&mut avr, end1, ADCSRA)), ADIF, "d {d}: end {end1}");
        assert_eq!(
            result(&avr),
            (hold1 % 1000) as u16,
            "d {d}: sampled at {hold1}"
        );
        assert_eq!(csr(at(&mut avr, end2 - 1, ADCSRA)), ADSC | ADIF, "d {d}");
        assert_eq!(csr(at(&mut avr, end2, ADCSRA)), ADIF, "d {d}: end {end2}");
        assert_eq!(
            result(&avr),
            (hold2 % 1000) as u16,
            "d {d}: sampled at {hold2}"
        );
    }
}

#[test]
fn free_running_starts_again_at_each_end_and_takes_a_new_channel_from_the_next() {
    // Free running (ADATE, ADTS 000), d = 8: ADSC at 9 starts the first conversion at
    // S = 11 (ADEN at 3: edges 11, 19, ...); it ends at S + 200 = 211, where the next
    // starts (sample at 223, end at 315), and so on every 104 cycles. ADMUX switches to
    // ADC1 at 250, during the second: the second still converts ADC0, the third ADC1
    // (1 V: 200). ADSC reads 1 throughout.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 3),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | ADATE | 3),
        (250, ADMUX, AVCC_ADC0 | 1),
    ]);
    assert_eq!(at(&mut avr, 211, ADCSRA) & (ADSC | ADIF), ADSC | ADIF);
    assert_eq!(result(&avr), 11 + 108);
    assert_eq!(at(&mut avr, 314, ADCSRA) & ADSC, ADSC);
    assert_eq!(at(&mut avr, 315, ADCSRA) & ADSC, ADSC);
    assert_eq!(result(&avr), 223);
    assert_eq!(at(&mut avr, 419, ADCSRA) & ADSC, ADSC);
    assert_eq!(result(&avr), 200);
}

#[test]
fn a_trigger_resets_the_prescaler_samples_at_2_and_ends_at_13_5() {
    // A first conversion by ADSC at 9 (d = 8, ends 211). Then INT0's flag as the
    // trigger: ADCSRB at 230, auto trigger on at 233. PD2 falls at tick 601 (latched
    // there, INTF0 at the third rising edge after: cycle 303): the prescaler restarts
    // there; sample at 303 + 16 = 319, end at 303 + 108 = 411. INTF0 stays set: the falls
    // after (one during the conversion, one at tick 1101, after its end) change nothing.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 3),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 3),
        (227, EICRA, 0x02),
        (230, ADCSRB, 0x02),
        (233, ADCSRA, ADEN | ADATE | ADIF | 3),
    ]);
    avr.set_input(Pin::d(2), true, 0);
    avr.set_input(Pin::d(2), false, 601);
    avr.set_input(Pin::d(2), true, 701);
    avr.set_input(Pin::d(2), false, 801);
    avr.set_input(Pin::d(2), true, 1001);
    avr.set_input(Pin::d(2), false, 1101);
    assert_eq!(at(&mut avr, 302, ADCSRA) & (ADSC | ADIF), 0);
    assert_eq!(
        at(&mut avr, 303, ADCSRA) & ADSC,
        ADSC,
        "the trigger starts it"
    );
    assert_eq!(at(&mut avr, 410, ADCSRA) & (ADSC | ADIF), ADSC);
    assert_eq!(at(&mut avr, 411, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(result(&avr), 319);
    assert_eq!(at(&mut avr, 600, ADCSRA) & ADSC, 0, "INTF0 was still set");
    assert_eq!(at(&mut avr, 900, ADCSRA) & ADSC, 0, "INTF0 was still set");
}

#[test]
fn a_timers_flag_triggers_as_it_rises() {
    // Timer0's overflow as the trigger (d = 8; a first conversion by ADSC ends at 211).
    // TCCR0B = 1 at 230: TCNT0 counts at every edge from 231, and TOV0 rises at the
    // clock that ends the slot of 255, edge 486: sample at 502, end at 594. TOV0 stays
    // set: the next overflow (742) starts nothing.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 3),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 3),
        (220, ADCSRB, 0x04),
        (223, ADCSRA, ADEN | ADATE | ADIF | 3),
        (230, 0x45, 0x01),
    ]);
    assert_eq!(at(&mut avr, 485, ADCSRA) & ADSC, 0);
    assert_eq!(at(&mut avr, 486, ADCSRA) & ADSC, ADSC);
    assert_eq!(at(&mut avr, 594, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(result(&avr), 502);
    assert_eq!(at(&mut avr, 743, ADCSRA) & ADSC, 0);
}

#[test]
fn a_trigger_during_a_conversion_is_ignored() {
    // As above, but INTF0 is cleared at 340, during the conversion, and PD2 falls again
    // at tick 701 (INTF0 at 353): that edge is ignored, and nothing follows the end
    // at 411.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 3),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 3),
        (227, EICRA, 0x02),
        (230, ADCSRB, 0x02),
        (233, ADCSRA, ADEN | ADATE | ADIF | 3),
        (340, EIFR, 0x01),
    ]);
    avr.set_input(Pin::d(2), true, 0);
    avr.set_input(Pin::d(2), false, 601);
    avr.set_input(Pin::d(2), true, 651);
    avr.set_input(Pin::d(2), false, 701);
    assert_eq!(at(&mut avr, 360, EIFR) & 1, 1, "INTF0 set again");
    assert_eq!(at(&mut avr, 411, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(at(&mut avr, 600, ADCSRA) & ADSC, 0);
}

#[test]
fn switching_to_a_source_whose_flag_is_set_is_a_trigger_but_not_to_free_running() {
    // INTF0 is set at 103 (PD2 falls at tick 201), with ADATE on and ADTS free running
    // (whose signal is ADIF, clear): nothing starts. ADCSRB selects INT0 at 300: its
    // flag is set, the signal rises, the conversion starts there (a first one: sample
    // 300 + 14 d = 412, end 300 + 25.5 d = 504, the ruling C11). Timer0's overflow (clear)
    // at 600, INT0 again at 603: a trigger again, a normal one (sample 2 d after, end
    // 13.5 d after: 619, 711). Timer0's overflow at 750, then free running at 800: ADIF
    // is set (since 711), but switching to free running is no trigger.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 3),
        (6, ADMUX, AVCC_ADC0),
        (9, EICRA, 0x02),
        (12, ADCSRA, ADEN | ADATE | 3),
        (300, ADCSRB, 0x02),
        (600, ADCSRB, 0x04),
        (603, ADCSRB, 0x02),
        (750, ADCSRB, 0x04),
        (800, ADCSRB, 0x00),
    ]);
    avr.set_input(Pin::d(2), true, 0);
    avr.set_input(Pin::d(2), false, 201);
    // (A store's LDI starts three cycles before its end, its STS two.)
    assert_eq!(at(&mut avr, 297, ADCSRA) & ADSC, 0);
    assert_eq!(at(&mut avr, 301, ADCSRA) & ADSC, ADSC);
    assert_eq!(
        at(&mut avr, 503, ADCSRA) & (ADSC | ADIF),
        ADSC,
        "a first auto-triggered conversion ends at 25.5 d"
    );
    assert_eq!(at(&mut avr, 504, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(result(&avr), 412);
    assert_eq!(
        at(&mut avr, 600, ADCSRA) & ADSC,
        0,
        "Timer0's flag is clear"
    );
    assert_eq!(at(&mut avr, 604, ADCSRA) & ADSC, ADSC);
    assert_eq!(at(&mut avr, 711, ADCSRA) & ADSC, 0);
    assert_eq!(result(&avr), 619);
    assert_eq!(
        at(&mut avr, 801, ADCSRA) & ADSC,
        0,
        "to free running: no trigger"
    );
}

#[test]
fn a_trigger_restarts_the_prescaler_for_the_conversions_after_it() {
    // As in the INT0 test: the trigger at 303 restarts the prescaler (edges 303 + 8k from
    // there), its conversion ends at 411. ADATE off at 450; ADSC at 500 starts at the
    // next ADC clock edge, 503 (not 507, the edge counted from ADEN at 3): sample at 515,
    // end at 607.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 3),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 3),
        (227, EICRA, 0x02),
        (230, ADCSRB, 0x02),
        (233, ADCSRA, ADEN | ADATE | ADIF | 3),
        (450, ADCSRA, ADEN | 3),
        (500, ADCSRA, ADEN | ADSC | 3),
    ]);
    avr.set_input(Pin::d(2), true, 0);
    avr.set_input(Pin::d(2), false, 601);
    assert_eq!(at(&mut avr, 411, ADCSRA) & ADSC, 0);
    assert_eq!(at(&mut avr, 606, ADCSRA) & ADSC, ADSC);
    assert_eq!(at(&mut avr, 607, ADCSRA) & ADSC, 0);
    assert_eq!(result(&avr), 515);
}

#[test]
fn enabling_the_adc_again_makes_the_next_conversion_a_first_one() {
    // A first conversion (ADSC at 9, d = 2) ends at 61. ADEN off at 70, on again at 80
    // (the prescaler from 80), ADSC at 83: S = 84, a first conversion again: sample at
    // 111, end at 134 (a normal one would end at 110).
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 1),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 1),
        (70, ADCSRA, 1),
        (80, ADCSRA, ADEN | 1),
        (83, ADCSRA, ADEN | ADSC | 1),
    ]);
    assert_eq!(at(&mut avr, 62, ADCSRA) & ADSC, 0);
    assert_eq!(at(&mut avr, 133, ADCSRA) & ADSC, ADSC);
    assert_eq!(at(&mut avr, 134, ADCSRA) & ADSC, 0);
    assert_eq!(result(&avr), 111);
}

#[test]
fn switching_from_free_running_with_adif_set_to_a_set_source_is_no_trigger() {
    // A first conversion by ADSC at 12 (d = 8, from 19) ends at 219: ADIF set. INTF0 is
    // set since PD2 fell at tick 201. ADATE on at 230 in free running (whose signal is
    // ADIF: set), then ADCSRB selects INT0 at 240 (set): from a set signal to a set
    // one, no edge, so nothing starts.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 3),
        (6, ADMUX, AVCC_ADC0),
        (9, EICRA, 0x02),
        (12, ADCSRA, ADEN | ADSC | 3),
        (230, ADCSRA, ADEN | ADATE | 3),
        (240, ADCSRB, 0x02),
    ]);
    avr.set_input(Pin::d(2), true, 0);
    avr.set_input(Pin::d(2), false, 201);
    assert_eq!(at(&mut avr, 220, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(at(&mut avr, 220, EIFR) & 1, 1);
    assert_eq!(at(&mut avr, 241, ADCSRA) & ADSC, 0);
    assert_eq!(at(&mut avr, 300, ADCSRA) & ADSC, 0);
}

#[test]
fn a_timers_flag_rising_at_a_conversions_end_inside_a_store_is_ignored() {
    // Timer0's overflow is the trigger (ADTS 100). TCCR0B = 1 at 19: TOV0 rises at edge
    // 275. ADSC (with ADATE) at 70 starts a first conversion at 75 (d = 8, from 3): it
    // ends at 275 too. A store to ADMUX ends there: the rise is during the conversion
    // (up to its end edge), so it is ignored, though the store brings the ADC up to
    // date before the timers.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 3),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRB, 0x04),
        (19, 0x45, 0x01),
        (70, ADCSRA, ADEN | ADATE | ADSC | 3),
        (275, ADMUX, AVCC_ADC0),
    ]);
    assert_eq!(at(&mut avr, 272, ADCSRA) & (ADSC | ADIF), ADSC);
    assert_eq!(at(&mut avr, 276, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(result(&avr), 183);
    assert_eq!(at(&mut avr, 300, ADCSRA) & ADSC, 0);
}

#[test]
fn a_tifr_clear_at_the_edge_its_flag_sets_loses_while_the_adc_listens() {
    // As above, but the store ending at 275 writes 1 to TOV0 in TIFR0: the flag set at
    // that edge wins over the clear, as it does without the ADC (timer.rs).
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 3),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRB, 0x04),
        (19, 0x45, 0x01),
        (70, ADCSRA, ADEN | ADATE | ADSC | 3),
        (275, 0x35, 0x01),
    ]);
    assert_eq!(at(&mut avr, 276, 0x35) & 0x01, 0x01, "TOV0 set at 275");
}

#[test]
fn admux_bit_4_is_reserved_and_reads_0() {
    let mut avr = program(&[(3, ADMUX, 0x50)]);
    assert_eq!(at(&mut avr, 4, ADMUX), 0x40);
}

#[test]
fn without_adie_a_conversions_end_requests_no_interrupt() {
    // I set, ADIE clear: the conversion ends (ADSC at 9, d = 2: at 61) with ADIF set,
    // and no interrupt is entered.
    let mut main = Vec::new();
    for (address, value) in [
        (ADCSRA, ADEN | 1),
        (ADMUX, AVCC_ADC0),
        (ADCSRA, ADEN | ADSC | 1),
    ] {
        main.push(ldi(16, value));
        main.extend(sts(address, 16));
    }
    main.push(sei());
    main.extend(vec![nop(); 150]);
    let mut avr = with_vectors(&main, &[(ADC_VECTOR, &[nop(), nop()])]);
    avr.set_analog_source(ramp);
    for _ in 0..140 {
        assert!(!matches!(avr.step().unwrap(), Step::Interrupt(_)));
    }
    assert_eq!(avr.data(ADCSRA) & ADIF, ADIF);
}

#[test]
fn a_capture_found_inside_a_long_instruction_still_triggers_the_adc() {
    // timer1.rs's capture inside a CALL, 9 cycles later: the ADC triggered by ICF1
    // (ADTS 111, d = 2) from 9; OCR1A = 9, N = 1 from 18, so OCF1A's match at 28 brings
    // Timer1 up to the end of the CALL (24–28) before the capture is seen. ICP1 rises at
    // tick 49, inside the CALL: the capture is found after Timer1 has passed its edge,
    // and its flag still starts a conversion (a first one: 51 cycles).
    let tail = {
        let mut tail = vec![nop(); 6];
        tail.extend(call(26)); // to the next word: words 24, 25
        tail
    };
    let mut avr = common::timing::chip(
        &[
            (ADCSRB, 0x07),
            (ADMUX, AVCC_ADC0),
            (ADCSRA, ADEN | ADATE | 1),
            (0x89, 0x00), // OCR1AH
            (0x88, 0x09), // OCR1AL
            (0x81, 0x41), // TCCR1B: ICES1, N = 1
        ],
        &tail,
    );
    avr.set_analog_source(ramp);
    avr.set_input(Pin::b(0), true, 49);
    run_to(&mut avr, 24);
    assert_eq!(avr.data(ADCSRA) & ADSC, 0);
    run_to(&mut avr, 40);
    assert_eq!(avr.data(0x36) & 0x20, 0x20, "ICF1");
    assert_eq!(
        avr.data(ADCSRA) & ADSC,
        ADSC,
        "the capture's flag triggered it"
    );
}

#[test]
fn pradc_after_the_sample_keeps_the_sample_taken() {
    // ADSC at 9 (d = 2): sampled at 38, would end at 61. PRADC set at 45 and cleared at
    // 75: the conversion ends 30 cycles late, at 91, with the voltage held at 38.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 1),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 1),
        (45, PRR, 0x01),
        (75, PRR, 0x00),
    ]);
    assert_eq!(at(&mut avr, 90, ADCSRA) & (ADSC | ADIF), ADSC);
    assert_eq!(at(&mut avr, 91, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(result(&avr), 38);
}

#[test]
fn after_clkpr_speeds_the_clock_up_a_conversion_still_ends_on_time() {
    // CLKPR divides the clock by 8, a first conversion starts (d = 2: 50 edges, ADIE),
    // then CLKPR undivides it: the conversion's last 40-odd edges come every 2 ticks, and
    // its interrupt follows the end within a few cycles (not at the end's tick as
    // reckoned at the divided clock, 8 times later).
    const CLKPR: u16 = 0x61;
    let mut main = Vec::new();
    for clkps in [0x03, 0x00] {
        if clkps == 0x00 {
            for (address, value) in [(ADMUX, AVCC_ADC0), (ADCSRA, ADEN | ADSC | ADIE | 1)] {
                main.push(ldi(16, value));
                main.extend(sts(address, 16));
            }
        }
        main.extend([ldi(16, 0x80), ldi(17, clkps)]);
        main.extend(sts(CLKPR, 16));
        main.extend(sts(CLKPR, 17));
    }
    main.push(sei());
    main.extend(vec![nop(); 150]);
    let mut avr = with_vectors(&main, &[(ADC_VECTOR, &[nop(), nop()])]);
    avr.set_analog_source(ramp);
    // To the SEI: twelve instructions.
    for _ in 0..12 {
        avr.step().unwrap();
    }
    let undivided = avr.ticks();
    let (vector, start) = common::timing::next_interrupt(&mut avr, 200);
    assert_eq!(vector, ADC_VECTOR);
    let after = 2 * start - undivided;
    assert!(after <= 2 * 50 + 20, "entered {after} ticks after");
}

#[test]
fn asleep_a_timers_flag_triggers_the_adc_with_the_timers_interrupt_off() {
    // ADEN at 3 (d = 8), Timer0's overflow as the trigger, ADATE and ADIE at 12, Idle,
    // TCCR0B = 1 at 18 (TIMSK0 clear: Timer0 wakes nothing), I set, SLEEP. TOV0 rises at
    // edge 274: a first conversion samples at 274 + 14·8 = 386 and ends at 274 + 25.5·8 =
    // 478, where its interrupt wakes the chip: the entry (four cycles, four more to
    // wake) ends at 486.
    let mut main = Vec::new();
    for (address, value) in [
        (ADCSRA, ADEN | 3),
        (ADMUX, AVCC_ADC0),
        (ADCSRB, 0x04),
        (ADCSRA, ADEN | ADATE | ADIE | 3),
        (0x53, 0x01), // SMCR: SE, Idle
        (0x45, 0x01), // TCCR0B: N = 1
    ] {
        main.push(ldi(16, value));
        main.extend(sts(address, 16));
    }
    main.push(sei());
    main.push(sleep());
    main.extend(vec![nop(); 20]);
    let mut avr = with_vectors(&main, &[(ADC_VECTOR, &[nop(), nop()])]);
    avr.set_analog_source(ramp);
    let (vector, _) = common::timing::next_interrupt(&mut avr, 50);
    assert_eq!(vector, ADC_VECTOR);
    assert_eq!(avr.ticks(), 2 * 486);
    assert_eq!(result(&avr), 386);
}

/// One conversion of `admux` (ADSC at 9, d = 2: the first, ending at 61) with the
/// voltages `volts` from the start: the ADC's data registers after it.
fn convert(admux: u8, volts: [f64; 8]) -> (u8, u8) {
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 1),
        (6, ADMUX, admux),
        (9, ADCSRA, ADEN | ADSC | 1),
    ]);
    avr.set_analog_source(move |_| volts);
    run_to(&mut avr, 80);
    (avr.data(ADCH), avr.data(ADCL))
}

#[test]
fn the_result_is_the_input_over_the_reference_in_1024ths() {
    // (Each input a little off a code's edge, so rounding cannot move it.)
    let v = |adc0: f64, aref: f64, avcc: f64| [adc0, 0.7001, 0.0, 0.0, 0.0, 0.0, aref, avcc];
    let word = |(h, l): (u8, u8)| u16::from(h) << 8 | u16::from(l);
    // AREF (REFS 00), AVCC (01), the internal 1.1 V (11).
    assert_eq!(word(convert(0x00, v(1.0001, 2.56, 5.12))), 400);
    assert_eq!(word(convert(0x40, v(1.0001, 2.56, 5.12))), 200);
    assert_eq!(word(convert(0xc0, v(0.5503, 2.56, 5.12))), 512);
    // Clamped: at or above the reference 0x3FF, below 0 V zero.
    assert_eq!(word(convert(0x40, v(5.12, 2.56, 5.12))), 1023);
    assert_eq!(word(convert(0x40, v(7.0, 2.56, 5.12))), 1023);
    assert_eq!(word(convert(0x40, v(-0.3, 2.56, 5.12))), 0);
    // A reference at or below 0 V: 0x3FF for any input at or above it, 0 V included.
    assert_eq!(word(convert(0x00, v(1.0, 0.0, 5.12))), 1023);
    assert_eq!(word(convert(0x00, v(0.0, 0.0, 5.12))), 1023);
    // ADC1; the bandgap (1110: 1.1 V, against 5 V: 225.28), GND (1111) and the
    // temperature sensor (1000: Table 24-2 at SimF's 27 °C, 314 + 2·66/60 = 316.2 mV,
    // against 1.1 V: 294.35).
    assert_eq!(word(convert(0x41, v(1.0, 2.56, 5.12))), 140);
    assert_eq!(word(convert(0x4e, v(1.0, 2.56, 5.0))), 225);
    assert_eq!(word(convert(0x4f, v(1.0, 2.56, 5.0))), 0);
    assert_eq!(word(convert(0xc8, v(1.0, 2.56, 5.0))), 294);
    // ADLAR: left-adjusted, 0x2C5 as ADCH 0xB1, ADCL 0x40.
    let volts = 0x2c5 as f64 * 5.12 / 1024.0 + 0.001;
    assert_eq!(convert(0x40, v(volts, 2.56, 5.12)), (0x02, 0xc5));
    assert_eq!(convert(0x60, v(volts, 2.56, 5.12)), (0xb1, 0x40));
}

#[test]
fn the_ideal_transitions_lie_half_an_lsb_from_the_codes() {
    // §24.6.3: the ideal first transition (0x000 to 0x001) is "at 0.5 LSB", the last
    // (0x3FE to 0x3FF) "at 1.5 LSB below maximum", and the quantization error is "always
    // ±0.5 LSB": code k covers k ± 0.5 LSB, the nearest code. With AVCC = 5.12 V an LSB
    // is 5 mV; each input is 0.02 LSB from a transition.
    let v = |adc0: f64| [adc0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.56, 5.12];
    let word = |(h, l): (u8, u8)| u16::from(h) << 8 | u16::from(l);
    for (lsb, code) in [
        (0.48, 0),
        (0.52, 1),
        (200.48, 200),
        (200.52, 201),
        (1022.48, 1022),
        (1022.52, 1023),
        (1023.4, 1023),
        // Nearer 1024 than 1023, still below the reference: the top code.
        (1023.9, 1023),
    ] {
        let volts = lsb * 5.12 / 1024.0;
        assert_eq!(word(convert(0x40, v(volts))), code, "{lsb} LSB");
    }
}

#[test]
fn adlar_changes_the_data_registers_at_once() {
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 1),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 1),
        (80, ADMUX, AVCC_ADC0 | 0x20),
    ]);
    let volts = 0x2c5 as f64 * 5.12 / 1024.0 + 0.001;
    avr.set_analog_source(move |_| [volts, 0.0, 0.0, 0.0, 0.0, 0.0, 5.12, 5.12]);
    // (The store's LDI starts at 77, its STS ends at 80.)
    run_to(&mut avr, 77);
    assert_eq!((avr.data(ADCH), avr.data(ADCL)), (0x02, 0xc5));
    run_to(&mut avr, 81);
    assert_eq!((avr.data(ADCH), avr.data(ADCL)), (0xb1, 0x40));
}

#[test]
fn reading_adcl_keeps_the_data_registers_until_adch_is_read() {
    // Free running, d = 2, ADSC at 9: the first conversion from S = 11 ends at 61
    // (sampled 38), then 87 (64), 113 (90), 139 (116). ADCL is read at 70: the result of
    // 87 is lost (ADIF is set), ADCH read at 100 gives 61's high byte, and from then on
    // the next result (113) is kept.
    let mut words = Vec::new();
    for (address, value) in [
        (ADCSRA, ADEN | 1),
        (ADMUX, AVCC_ADC0),
        (ADCSRA, ADEN | ADSC | ADATE | 1),
    ] {
        words.push(ldi(16, value));
        words.extend(sts(address, 16));
    }
    words.extend(vec![nop(); 70 - 9]);
    words.extend(lds(17, ADCL)); // 70 to 72
    words.extend(vec![nop(); 100 - 72]);
    words.extend(lds(18, ADCH)); // 100 to 102
    words.extend(vec![nop(); 2000]);
    let mut avr = avr(&words);
    avr.set_analog_source(ramp);
    run_to(&mut avr, 72);
    assert_eq!(avr.register(17), 38);
    run_to(&mut avr, 95);
    assert_eq!(result(&avr), 38, "locked: 87's result is lost");
    assert_eq!(avr.data(ADCSRA) & ADIF, ADIF, "ADIF is set all the same");
    run_to(&mut avr, 102);
    assert_eq!(avr.register(18), 0);
    run_to(&mut avr, 113);
    assert_eq!(result(&avr), 90);
}

#[test]
fn clearing_aden_drops_the_conversion_and_the_next_is_a_first_again() {
    // ADSC at 9 (d = 2; would end at 61). ADEN cleared at 30: ADSC clears there, no
    // ADIF, no result. ADEN again at 40 (prescaler from 40), ADSC at 43: S = 44, a first
    // conversion again: sample at 71, end at 94.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 1),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 1),
        (30, ADCSRA, 1),
        (40, ADCSRA, ADEN | 1),
        (43, ADCSRA, ADEN | ADSC | 1),
    ]);
    assert_eq!(at(&mut avr, 31, ADCSRA) & (ADSC | ADIF), 0);
    assert_eq!(at(&mut avr, 62, ADCSRA) & ADIF, 0);
    assert_eq!(result(&avr), 0);
    assert_eq!(at(&mut avr, 93, ADCSRA) & (ADSC | ADIF), ADSC);
    assert_eq!(at(&mut avr, 94, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(result(&avr), 71);
}

#[test]
fn adsc_written_during_a_conversion_does_nothing_and_writing_0_neither() {
    // ADSC at 9 (d = 2: from 11, sampled at 38, ends at 61); ADSC written 1 at 20 and 0
    // at 30: the conversion ends at 61 all the same, and no other follows.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 1),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 1),
        (20, ADCSRA, ADEN | ADSC | 1),
        (30, ADCSRA, ADEN | 1),
    ]);
    assert_eq!(at(&mut avr, 31, ADCSRA) & ADSC, ADSC);
    assert_eq!(at(&mut avr, 61, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(result(&avr), 38);
    assert_eq!(at(&mut avr, 200, ADCSRA) & ADSC, 0);
}

#[test]
fn adsc_without_aden_does_nothing() {
    // The ruling C10: ADSC written while ADEN stays 0 reads 0 and starts nothing.
    let mut avr = program(&[(3, ADMUX, AVCC_ADC0), (6, ADCSRA, ADSC | 1)]);
    assert_eq!(at(&mut avr, 7, ADCSRA) & ADSC, 0);
    assert_eq!(at(&mut avr, 200, ADCSRA) & ADIF, 0);
}

#[test]
fn reserved_references_and_channels_are_errors_at_the_write() {
    for admux in [0x80, 0x49, 0x4d] {
        let mut avr = program(&[(3, ADMUX, admux)]);
        let err = loop {
            match avr.step() {
                Ok(_) => continue,
                Err(e) => break e,
            }
        };
        assert!(
            matches!(err, AvrError::Reserved { .. }),
            "{admux:#04x}: {err}"
        );
    }
}

#[test]
fn adc6_and_adc7_are_not_on_the_dip_package() {
    // Selected by ADMUX, converted from S: an error there, naming the package.
    for channel in [6, 7] {
        let mut avr = program(&[
            (3, ADCSRA, ADEN | 1),
            (6, ADMUX, AVCC_ADC0 | channel),
            (9, ADCSRA, ADEN | ADSC | 1),
        ]);
        let err = loop {
            match avr.step() {
                Ok(_) => continue,
                Err(e) => break e,
            }
        };
        let text = err.to_string();
        assert!(text.contains(&format!("ADC{channel}")), "{text}");
        assert!(text.contains("DIP"), "{text}");
        assert!(
            avr.ticks() <= 2 * 12,
            "at the conversion's start: {}",
            avr.ticks()
        );
    }
}

#[test]
fn an_adc_clock_outside_50_to_1000_khz_warns_once() {
    // Standalone the chip runs at 16 MHz: d = 2 is 8 MHz (a warning at the first
    // conversion's start, once), d = 128 is 125 kHz (none).
    let mut fast = program(&[
        (3, ADCSRA, ADEN | 1),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 1),
        (100, ADCSRA, ADEN | ADSC | 1),
    ]);
    run_to(&mut fast, 200);
    let warnings = fast.take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(matches!(
        warnings[0],
        Warning::AdcClock {
            hertz: 8_000_000,
            ..
        }
    ));
    assert!(
        warnings[0].to_string().contains("8000 kHz"),
        "{}",
        warnings[0]
    );
    let mut slow = program(&[
        (3, ADCSRA, ADEN | 7),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 7),
    ]);
    run_to(&mut slow, 4000);
    assert_eq!(slow.take_warnings(), Vec::new());
}

#[test]
fn the_adc_interrupt_is_at_word_0x2a_and_clears_adif() {
    // ADIE and I set; the conversion (ADSC at 9, d = 2) ends at 61+: the ADC vector is
    // entered, and ADIF is cleared by it.
    let mut main = Vec::new();
    for (address, value) in [
        (ADCSRA, ADEN | 1),
        (ADMUX, AVCC_ADC0),
        (ADCSRA, ADEN | ADSC | ADIE | 1),
    ] {
        main.push(ldi(16, value));
        main.extend(sts(address, 16));
    }
    main.push(sei());
    main.extend(vec![nop(); 150]);
    let mut avr = with_vectors(&main, &[(ADC_VECTOR, &[nop(), nop()])]);
    avr.set_analog_source(ramp);
    let (vector, _) = common::timing::next_interrupt(&mut avr, 150);
    assert_eq!(vector, ADC_VECTOR);
    assert_eq!(avr.data(ADCSRA) & ADIF, 0);
}

#[test]
fn idle_sleep_starts_a_conversion_when_none_runs_and_auto_triggering_is_off() {
    // ADEN at 3 (d = 2), ADIE, I set; SLEEP into Idle ends at 12: a conversion starts
    // at 13 as if ADSC were written there (a first: sample 40, end 63), and its
    // interrupt wakes the chip. With ADATE set, the SLEEP starts nothing.
    for adate in [0, ADATE] {
        let mut main = Vec::new();
        for (address, value) in [
            (ADCSRA, ADEN | ADIE | adate | 1),
            (ADMUX, AVCC_ADC0),
            (0x53, 0x01), // SMCR: SE, Idle
        ] {
            main.push(ldi(16, value));
            main.extend(sts(address, 16));
        }
        main.push(sei()); // 9 to 10
        main.push(nop()); // 10 to 11
        main.push(sleep()); // 11 to 12
        main.extend(vec![nop(); 100]);
        let mut avr = with_vectors(&main, &[(ADC_VECTOR, &[nop(), nop()])]);
        avr.set_analog_source(ramp);
        let mut entered = None;
        for _ in 0..200 {
            let start = avr.ticks() / 2;
            if let Step::Interrupt(v) = avr.step().unwrap() {
                entered = Some((v, start));
                break;
            }
            if avr.ticks() > 2 * 400 {
                break;
            }
        }
        if adate == 0 {
            let (v, _) = entered.expect("the ADC wakes it");
            assert_eq!(v, ADC_VECTOR);
            assert_eq!(result(&avr), 40);
            // The entry (four cycles, four more to wake) ends 8 cycles after the end.
            assert_eq!(avr.ticks(), 2 * 71);
        } else {
            assert_eq!(entered, None, "with ADATE nothing starts");
        }
    }
}

#[test]
fn pradc_set_again_and_again_warns_once() {
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 1),
        (20, PRR, 0x01),
        (30, PRR, 0x00),
        (40, PRR, 0x01),
    ]);
    run_to(&mut avr, 60);
    let warnings = avr.take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

#[test]
fn pradc_stops_the_adc_and_its_registers_read_0() {
    // ADSC at 9 (d = 2; would sample at 38 and end at 61); PRADC set at 20 and cleared
    // at 50: the conversion stops for those 30 cycles, samples at 68 and ends at 91.
    // Setting PRADC while ADEN is set warns (§10.11.3: "The ADC must be disabled before
    // shut down"); ADCSRA reads 0 while stopped, and a store to ADMUX then is ignored,
    // with a warning.
    let mut avr = program(&[
        (3, ADCSRA, ADEN | 1),
        (6, ADMUX, AVCC_ADC0),
        (9, ADCSRA, ADEN | ADSC | 1),
        (20, PRR, 0x01),
        (40, ADMUX, AVCC_ADC0 | 1),
        (50, PRR, 0x00),
    ]);
    assert_eq!(at(&mut avr, 30, ADCSRA), 0);
    assert_eq!(at(&mut avr, 90, ADCSRA) & (ADSC | ADIF), ADSC);
    assert_eq!(at(&mut avr, 91, ADCSRA) & (ADSC | ADIF), ADIF);
    assert_eq!(result(&avr), 68);
    assert_eq!(
        avr.data(ADMUX),
        AVCC_ADC0,
        "the store while stopped is ignored"
    );
    let warnings = avr.take_warnings();
    assert!(
        warnings.iter().any(|w| matches!(
            w,
            Warning::Analog {
                register: "PRR",
                ..
            }
        )),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().any(|w| matches!(
            w,
            Warning::Frozen {
                register: "ADMUX",
                ..
            }
        )),
        "{warnings:?}"
    );
}
