//! The analog comparator on its own (DS40002061B §23): which comparison it reads, the
//! synchronizer before ACO and ACI, its interrupt, its use as Timer1's capture input
//! and as the ADC's trigger, and the 7g1 rulings.
//!
//! The comparisons come from outside, as a circuit's watches give them (with the
//! comparator's propagation delay already in): comparison `7·p + m` is the positive
//! input `p` (0: AIN0, 1: the bandgap) against the negative input `m` (0: AIN1, 1 to 6:
//! ADC0 to ADC5), high while the positive one is at or above the other. Undivided:
//! cycle k spans ticks 2k to 2k + 2; its falling edge is at 2k + 1.

mod common;

use common::timing::run_to;
use common::*;
use simf_avr::{Avr, AvrError, Pin, Ticks, Warning};

const ACSR: u16 = 0x50;
const ADCSRA: u16 = 0x7a;
const ADCSRB: u16 = 0x7b;
const ADMUX: u16 = 0x7c;
const PRR: u16 = 0x64;
const TCCR1B: u16 = 0x81;
const ICR1L: u16 = 0x86;
const TIFR1: u16 = 0x36;

const ACD: u8 = 0x80;
const ACBG: u8 = 0x40;
const ACO: u8 = 0x20;
const ACI: u8 = 0x10;
const ACIE: u8 = 0x08;
const ACIC: u8 = 0x04;
const TOGGLE: u8 = 0x00;
const FALLING: u8 = 0x02;
const RISING: u8 = 0x03;

/// AIN0 against AIN1; the bandgap against AIN1; AIN0 against ADC3.
const AIN0_AIN1: usize = 0;
const BANDGAP_AIN1: usize = 7;
const AIN0_ADC3: usize = 4;

/// The comparator's vector: Table 12-6's ANALOG_COMP at word 0x002E.
const COMPARATOR_VECTOR: usize = 0x2e / 2;

/// A processor making each store (cycle, address, value), `ldi r16` + `sts` ending at
/// that cycle with NOPs between, then NOPs.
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
    words.extend(vec![nop(); 4000]);
    avr(&words)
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

fn first_error(avr: &mut Avr, limit: usize) -> AvrError {
    for _ in 0..limit {
        if let Err(e) = avr.step() {
            return e;
        }
    }
    panic!("no error in {limit} steps");
}

#[test]
fn aco_follows_its_comparison_one_and_a_half_to_two_and_a_half_cycles_later() {
    // AIN0 rises above AIN1 at tick 201 (a falling edge: latched there), ACO reads 1
    // from the second rising edge after the latch, tick 204 (cycle 102). It falls at
    // tick 300 (a rising edge): latched at 301, seen from 304 (cycle 152).
    let mut avr = program(&[]);
    avr.set_compare(AIN0_AIN1, true, 201);
    avr.set_compare(AIN0_AIN1, false, 300);
    assert_eq!(at(&mut avr, 101, ACSR) & ACO, 0);
    assert_eq!(at(&mut avr, 102, ACSR) & ACO, ACO);
    assert_eq!(at(&mut avr, 151, ACSR) & ACO, ACO);
    assert_eq!(at(&mut avr, 152, ACSR) & ACO, 0);
}

#[test]
fn a_change_undone_before_the_latch_is_not_seen() {
    let mut avr = program(&[]);
    avr.set_compare(AIN0_AIN1, true, 202);
    avr.set_compare(AIN0_AIN1, false, 203);
    for cycle in [100, 102, 103, 104, 110] {
        assert_eq!(at(&mut avr, cycle, ACSR) & (ACO | ACI), 0, "cycle {cycle}");
    }
}

#[test]
fn aci_is_set_by_the_edges_acis_selects() {
    // A rise seen at 102, a fall seen at 152. Toggle: ACI from 102 (cleared at 120 by
    // writing it 1) and again from 152. Falling: from 152 only. Rising: from 102 only.
    for (acis, at_102, at_152) in [
        (TOGGLE, true, true),
        (FALLING, false, true),
        (RISING, true, false),
    ] {
        let mut avr = program(&[(3, ACSR, acis), (120, ACSR, acis | ACI)]);
        avr.set_compare(AIN0_AIN1, true, 201);
        avr.set_compare(AIN0_AIN1, false, 300);
        assert_eq!(at(&mut avr, 101, ACSR) & ACI, 0, "{acis}");
        assert_eq!(at(&mut avr, 102, ACSR) & ACI != 0, at_102, "{acis}");
        assert_eq!(at(&mut avr, 121, ACSR) & ACI, 0, "{acis}: cleared");
        assert_eq!(at(&mut avr, 151, ACSR) & ACI, 0, "{acis}");
        assert_eq!(at(&mut avr, 152, ACSR) & ACI != 0, at_152, "{acis}");
    }
}

#[test]
fn the_comparator_interrupt_is_at_word_0x2e_and_clears_aci() {
    let mut main = vec![ldi(16, ACIE | RISING)];
    main.extend(sts(ACSR, 16));
    main.push(sei());
    main.extend(vec![nop(); 150]);
    let mut avr = with_vectors(&main, &[(COMPARATOR_VECTOR, &[nop(), nop()])]);
    avr.set_compare(AIN0_AIN1, true, 41);
    let (vector, _) = common::timing::next_interrupt(&mut avr, 150);
    assert_eq!(vector, COMPARATOR_VECTOR);
    assert_eq!(avr.data(ACSR) & ACI, 0);
}

#[test]
fn acbg_puts_the_bandgap_on_the_positive_input() {
    // The bandgap above AIN1 from the start; AIN0 below. ACBG set at 50: ACO reads 1
    // two rising edges after the next latch (the selection changes at the store's end,
    // tick 100; latched at 101, seen from 104: cycle 52).
    let mut avr = program(&[(50, ACSR, ACBG)]);
    avr.set_initial_compare(BANDGAP_AIN1, true);
    assert_eq!(at(&mut avr, 40, ACSR) & ACO, 0);
    assert_eq!(at(&mut avr, 51, ACSR) & ACO, 0);
    assert_eq!(at(&mut avr, 52, ACSR) & ACO, ACO);
}

#[test]
fn acme_takes_the_negative_input_from_the_adc_multiplexer_while_the_adc_is_off() {
    // AIN0 above ADC3 from the start, not above AIN1. ADMUX MUX = 3 at 10; ACME at 20:
    // ACO from 22. ADEN at 40: AIN1 again (ACO 0 from 42). ADEN off at 60: ADC3 (62).
    // PRADC at 80: AIN1 (82).
    let mut avr = program(&[
        (10, ADMUX, 0x43),
        (20, ADCSRB, 0x40),
        (40, ADCSRA, 0x87),
        (60, ADCSRA, 0x07),
        (80, PRR, 0x01),
    ]);
    avr.set_initial_compare(AIN0_ADC3, true);
    // (Each store's LDI starts three cycles before its end.)
    for (cycle, aco) in [
        (17, 0),
        (22, ACO),
        (37, ACO),
        (42, 0),
        (57, 0),
        (62, ACO),
        (77, ACO),
        (82, 0),
    ] {
        assert_eq!(at(&mut avr, cycle, ACSR) & ACO, aco, "cycle {cycle}");
    }
}

#[test]
fn acd_turns_the_output_to_0_which_is_an_edge() {
    // AIN0 above AIN1 from the start: ACO 1. ACD at 30 (toggle mode): the output falls,
    // ACO 0 from 32 and ACI set there. ACD changed while ACIE is set warns; the same
    // write with ACIE clear does not.
    for acie in [0, ACIE] {
        let mut avr = program(&[(10, ACSR, acie | TOGGLE), (30, ACSR, ACD | acie | TOGGLE)]);
        avr.set_initial_compare(AIN0_AIN1, true);
        assert_eq!(at(&mut avr, 20, ACSR) & (ACO | ACI), ACO);
        assert_eq!(at(&mut avr, 31, ACSR) & (ACO | ACI), ACO);
        assert_eq!(at(&mut avr, 32, ACSR) & (ACO | ACI), ACI);
        let warnings = avr.take_warnings();
        let warned = warnings.iter().any(|w| {
            matches!(
                w,
                Warning::Analog {
                    register: "ACSR",
                    ..
                }
            )
        });
        assert_eq!(warned, acie != 0, "{warnings:?}");
    }
}

#[test]
fn changing_acis_while_acie_is_set_warns_and_acis_01_is_reserved() {
    let mut avr = program(&[(10, ACSR, ACIE), (20, ACSR, ACIE | RISING)]);
    run_to(&mut avr, 30);
    let warnings = avr.take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].to_string().contains("ACIS"), "{}", warnings[0]);
    // Again and again, as in a loop: one warning.
    let mut avr = program(&[
        (10, ACSR, ACIE),
        (20, ACSR, ACIE | RISING),
        (30, ACSR, ACIE),
    ]);
    run_to(&mut avr, 40);
    assert_eq!(avr.take_warnings().len(), 1);
    let mut avr = program(&[(10, ACSR, 0x01)]);
    let err = first_error(&mut avr, 20);
    assert!(matches!(err, AvrError::Reserved { .. }), "{err}");
}

#[test]
fn acme_on_adc6_or_adc7_is_an_error() {
    let mut avr = program(&[(10, ADMUX, 0x06), (20, ADCSRB, 0x40)]);
    let err = first_error(&mut avr, 30);
    let text = err.to_string();
    assert!(text.contains("ADC6") && text.contains("DIP"), "{text}");
}

/// Timer1 counting every edge from 13 (TCCR1B = ICES1 | CS10 at 13), capturing at a
/// rise at tick 401 of ICP1 (`pin`) or of the comparison AIN0/AIN1, with ACIC set at
/// 10 or not: ICR1L and ICF1 at cycle 300.
fn capture(acic: bool, pin: bool) -> (u8, bool) {
    let mut avr = program(&[(10, ACSR, if acic { ACIC } else { 0 }), (13, TCCR1B, 0x41)]);
    if pin {
        avr.set_input(Pin::b(0), true, 401);
    } else {
        avr.set_compare(AIN0_AIN1, true, 401);
    }
    run_to(&mut avr, 300);
    (avr.data(ICR1L), avr.data(TIFR1) & 0x20 != 0)
}

#[test]
fn with_acic_the_comparator_captures_through_icp1s_front_end() {
    // The same front end (synchronizer, edge select): the comparator's rise captures as
    // ICP1's would; with ACIC, ICP1 captures nothing, and without it the comparator
    // nothing.
    let by_pin = capture(false, true);
    assert!(by_pin.1, "ICP1 captures");
    assert_eq!(capture(true, false), by_pin);
    assert_eq!(capture(true, true), (0, false));
    assert_eq!(capture(false, false), (0, false));
}

#[test]
fn switching_acic_between_differing_levels_is_an_edge_for_the_capture() {
    // The comparator's output high from the start, ICP1 low: ACIC set at 20 (with ICES1
    // and Timer1 running since 13) is a rise for the front end, which captures (the
    // ruling C2).
    let mut avr = program(&[(13, TCCR1B, 0x41), (20, ACSR, ACIC)]);
    avr.set_initial_compare(AIN0_AIN1, true);
    run_to(&mut avr, 100);
    assert_eq!(avr.data(TIFR1) & 0x20, 0x20);
}

#[test]
fn the_comparator_triggers_the_adc_as_aci_rises() {
    // ADC on (d = 8, from 3), a first conversion by ADSC at 9 (ends 211). Auto trigger
    // from the comparator (ADTS 001) at 220, rising edges (ACIS 11). AIN0 rises at tick
    // 601: ACI rises at 302 (two rising edges after the latch at 601: tick 604), the
    // trigger: sample at 318, end at 410. ACI stays set: AIN0's next rise (seen at 502)
    // is no edge of the flag, so it starts nothing.
    let mut avr = program(&[
        (3, ADCSRA, 0x83),
        (6, ADMUX, 0x40),
        (9, ADCSRA, 0xc3),
        (12, ACSR, RISING),
        (217, ADCSRB, 0x01),
        (220, ADCSRA, 0xb3),
    ]);
    avr.set_analog_source(|t: Ticks| {
        let cycle = (t / 2) % 1000;
        [
            // The sample's cycle in LSBs, in the middle of its code.
            cycle as f64 * 0.005,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            5.12,
            5.12,
        ]
    });
    avr.set_compare(AIN0_AIN1, true, 601);
    avr.set_compare(AIN0_AIN1, false, 900);
    avr.set_compare(AIN0_AIN1, true, 1001);
    assert_eq!(at(&mut avr, 301, ADCSRA) & 0x40, 0);
    assert_eq!(at(&mut avr, 302, ADCSRA) & 0x40, 0x40);
    assert_eq!(at(&mut avr, 410, ADCSRA) & 0x50, 0x10);
    assert_eq!(avr.data(0x78), (318 % 256) as u8);
    assert_eq!(avr.data(0x79), (318 >> 8) as u8);
    assert_eq!(at(&mut avr, 503, ACSR) & (ACO | ACI), ACO | ACI);
    assert_eq!(at(&mut avr, 503, ADCSRA) & 0x40, 0, "ACI was still set");
    assert_eq!(at(&mut avr, 600, ADCSRA) & 0x40, 0);
}

#[test]
fn the_warnings_look_at_acie_before_the_write() {
    // One store clearing ACIE and setting ACD: ACIE was set, a warning. One store
    // setting ACIE and changing ACIS: ACIE was clear, none.
    let mut avr = program(&[(10, ACSR, ACIE), (20, ACSR, ACD)]);
    run_to(&mut avr, 30);
    let warnings = avr.take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].to_string().contains("ACD"), "{}", warnings[0]);
    let mut avr = program(&[(10, ACSR, 0), (20, ACSR, ACIE | RISING)]);
    run_to(&mut avr, 30);
    assert_eq!(avr.take_warnings(), Vec::new());
}

#[test]
fn without_acie_aci_requests_no_interrupt() {
    // I set, ACIE clear: AIN0 rises at tick 41, ACI is set, and no interrupt is entered.
    let mut main = vec![ldi(16, RISING)];
    main.extend(sts(ACSR, 16));
    main.push(sei());
    main.extend(vec![nop(); 150]);
    let mut avr = with_vectors(&main, &[(COMPARATOR_VECTOR, &[nop(), nop()])]);
    avr.set_compare(AIN0_AIN1, true, 41);
    for _ in 0..140 {
        assert!(!matches!(avr.step().unwrap(), simf_avr::Step::Interrupt(_)));
    }
    assert_eq!(avr.data(ACSR) & ACI, ACI);
}

#[test]
fn asleep_without_acie_the_comparator_still_triggers_the_adc() {
    // Auto trigger from the comparator (rising edges), ACIE clear, ADIE and I set, the
    // chip in Idle sleep (with ADATE, which starts no conversion). AIN0 rises at tick
    // 301: ACI at cycle 152 triggers a conversion (a first one: it ends 25.5 · 8 = 204
    // cycles later), whose interrupt wakes the chip.
    let mut main = Vec::new();
    for (address, value) in [
        (ADCSRA, 0x83),
        (ADMUX, 0x40),
        (ADCSRB, 0x01),
        (ACSR, RISING),
        (ADCSRA, 0xab),
        (0x53, 0x01), // SMCR: SE, Idle
    ] {
        main.push(ldi(16, value));
        main.extend(sts(address, 16));
    }
    main.push(sei());
    main.push(sleep());
    main.extend(vec![nop(); 20]);
    let adc_vector = 0x2a / 2;
    let mut avr = with_vectors(&main, &[(adc_vector, &[nop(), nop()])]);
    avr.set_analog_source(|_| [2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 5.0]);
    avr.set_compare(AIN0_AIN1, true, 301);
    let (vector, _) = common::timing::next_interrupt(&mut avr, 50);
    assert_eq!(vector, adc_vector);
    assert_eq!(avr.data(0x78), 0x00);
    assert_eq!(avr.data(0x79), 0x02, "2.5 V of 5 V: 512");
    // The conversion ends at 356; the entry (four cycles, four more to wake) at 364.
    assert_eq!(avr.ticks(), 2 * 364);
}

/// ACIE and I set, Idle sleep, AIN0 rising at tick 2001: the tick at which the
/// comparator's interrupt is entered. With `switch`, CLKPR divides the clock by 8 before
/// ACSR is written and undivides it after.
fn woken_by_aci(switch: bool) -> Ticks {
    const CLKPR: u16 = 0x61;
    let clkpr = |clkps: u8| {
        let mut words = vec![ldi(16, 0x80), ldi(17, clkps)];
        words.extend(sts(CLKPR, 16));
        words.extend(sts(CLKPR, 17));
        words
    };
    let mut main = Vec::new();
    if switch {
        main.extend(clkpr(0x03));
    }
    main.push(ldi(16, ACIE | RISING));
    main.extend(sts(ACSR, 16));
    if switch {
        main.extend(clkpr(0x00));
    }
    main.push(ldi(16, 0x01));
    main.extend(sts(0x53, 16)); // SMCR: SE, Idle
    main.push(sei());
    main.push(sleep());
    main.extend(vec![nop(); 20]);
    let mut avr = with_vectors(&main, &[(COMPARATOR_VECTOR, &[nop(), nop()])]);
    avr.set_compare(AIN0_AIN1, true, 2001);
    let (vector, _) = common::timing::next_interrupt(&mut avr, 50);
    assert_eq!(vector, COMPARATOR_VECTOR);
    avr.ticks()
}

#[test]
fn after_clkpr_speeds_the_clock_up_aci_wakes_sleep_on_time() {
    // The comparator's next change, reckoned when ACSR was written at the divided
    // clock, comes sooner once the clock is undivided: it wakes the chip as if the clock
    // had never been divided.
    assert_eq!(woken_by_aci(true), woken_by_aci(false));
}

#[test]
fn aci_wakes_idle_sleep() {
    // ACIE and I set, SLEEP into Idle; AIN0 rises at tick 301: ACI at tick 304 (cycle
    // 152) wakes it, and the entry (four cycles, four more to wake) ends at cycle 160.
    // (On its own, the step that sleeps waits and enters in one call.)
    let mut main = vec![ldi(16, ACIE | RISING)];
    main.extend(sts(ACSR, 16));
    main.push(ldi(16, 0x01));
    main.extend(sts(0x53, 16)); // SMCR: SE, Idle
    main.push(sei());
    main.push(sleep());
    main.extend(vec![nop(); 20]);
    let mut avr = with_vectors(&main, &[(COMPARATOR_VECTOR, &[nop(), nop()])]);
    avr.set_compare(AIN0_AIN1, true, 301);
    let (vector, _) = common::timing::next_interrupt(&mut avr, 50);
    assert_eq!(vector, COMPARATOR_VECTOR);
    assert_eq!(avr.ticks(), 2 * 160);
}
