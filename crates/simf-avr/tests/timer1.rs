//! Timer/Counter1, the 16-bit timer (DS40002061B §16), without a circuit.
//!
//! The rule is 7e1's (see `timers.rs`): a timer clock ends a slot, the time TCNT1 holds
//! one value, and what that value decides (a compare match, TOP, BOTTOM, MAX) happens at
//! that clock; a register write takes effect at the edge that ends the writing
//! instruction. With N = 1 and the clock started by a write ending at cycle w, the slot
//! of value v (counting up from 0) ends at w + 1 + v.
//!
//! Most programs are `ldi r16` + `sts` per write, so the k-th write (from 0) ends at
//! cycle 3(k + 1), then NOPs.

mod common;

use common::circuit::store;
use common::timing::*;
use common::*;
use simf_avr::{AvrError, Drive, Pin};

// Data addresses.
const DDRB: u16 = 0x24;
const PORTB: u16 = 0x25;
const TIFR1: u16 = 0x36;
const GTCCR: u16 = 0x43;
const TCCR0B: u16 = 0x45;
const TCNT0: u16 = 0x46;
const TIMSK1: u16 = 0x6f;
const TCCR1A: u16 = 0x80;
const TCCR1B: u16 = 0x81;
const TCCR1C: u16 = 0x82;
const TCNT1L: u16 = 0x84;
const TCNT1H: u16 = 0x85;
const ICR1L: u16 = 0x86;
const ICR1H: u16 = 0x87;
const OCR1AL: u16 = 0x88;
const OCR1AH: u16 = 0x89;
const OCR1BL: u16 = 0x8a;
const OCR1BH: u16 = 0x8b;

const LOW: Drive = Drive::Low;
const HIGH: Drive = Drive::High;
const OC1A: Pin = Pin::b(1);
const OC1B: Pin = Pin::b(2);

/// A 16-bit write as the datasheet asks: the high byte, then the low byte.
fn w16(low: u16, value: u16) -> [(u16, u8); 2] {
    [(low + 1, (value >> 8) as u8), (low, value as u8)]
}

/// The writes of `parts`, in order.
fn writes(parts: &[&[(u16, u8)]]) -> Vec<(u16, u8)> {
    parts.iter().flat_map(|p| p.iter().copied()).collect()
}

/// OCR1A or OCR1B (by its low byte's address), read without side effects: their reads
/// do not go through TEMP.
fn ocr16(avr: &simf_avr::Avr, low: u16) -> u16 {
    u16::from(avr.data(low)) | u16::from(avr.data(low + 1)) << 8
}

/// `lds` of each address in turn into r20, r21 …, as words.
fn loads(addresses: &[u16]) -> Vec<u16> {
    addresses
        .iter()
        .zip(20u8..)
        .flat_map(|(&a, r)| lds(r, a))
        .collect()
}

// --- Each mode's waveform, from the datasheet's formulas (§16.9) ---

#[test]
fn ctc_mode_4_toggles_oc1a_at_f_over_2n_1_plus_ocr_for_every_prescaler() {
    // f_OC1A = f_clk / (2·N·(1 + OCR1A)) (§16.9.2): a toggle every N·(1 + OCR1A) cycles,
    // the first as the slot of value OCR1A ends.
    for (cs, n) in [(1u8, 1u64), (2, 8), (3, 64), (4, 256), (5, 1024)] {
        for ocr in [0u16, 1, 300] {
            let mut avr = chip(
                &writes(&[
                    &[(DDRB, 0x02)],
                    &w16(OCR1AL, ocr),
                    &[(TCCR1A, 0x40), (TCCR1B, 0x08 | cs)], // COM1A0, WGM12; ends at 15
                ]),
                &[],
            );
            let period = n * (u64::from(ocr) + 1);
            let first = first_clock(15, n) + u64::from(ocr) * n;
            let expected: Vec<(u64, Drive)> = [(3, LOW)]
                .into_iter()
                .chain((0..4).map(|k| (first + k * period, if k % 2 == 0 { HIGH } else { LOW })))
                .collect();
            let mut got = changes(&mut avr, OC1A, first + 3 * period + 1);
            got.retain(|&(cycle, _)| cycle <= first + 3 * period);
            assert_eq!(got, expected, "N = {n}, OCR1A = {ocr}");
        }
    }
}

#[test]
fn ctc_mode_12_counts_to_icr1_and_sets_icf1_there() {
    // Mode 12 (WGM13:12) set first, so that ICR1 can be written (§16.6); started at 24:
    // slot v ends at 25 + v, TOP = ICR1 = 99 ends at 124, where ICF1 is set and TCNT1 is
    // cleared (§16.9.2: "the OCF1A or ICF1 Flag according to the register used to define
    // the TOP value"). OC1A toggles at the match with OCR1A = 5: 30, 130, 230. OCF1B
    // (OCR1B = 0) from the end of the first slot 0, at 25.
    let mut avr = chip(
        &writes(&[
            &[(DDRB, 0x02), (TCCR1B, 0x18)],
            &w16(ICR1L, 99),
            &w16(OCR1AL, 5),
            &[(TCCR1A, 0x40), (TCCR1B, 0x19)],
        ]),
        &[],
    );
    assert_eq!(
        reads(&mut avr.clone(), TCNT1L, &[123, 124, 125]),
        [99, 0, 1]
    );
    assert_eq!(
        reads(&mut avr.clone(), TIFR1, &[29, 30, 123, 124]),
        [0b100, 0b110, 0b110, 0b10_0110]
    );
    assert_eq!(
        changes(&mut avr, OC1A, 240),
        [(3, LOW), (30, HIGH), (130, LOW), (230, HIGH)]
    );
}

#[test]
fn fast_pwm_with_a_fixed_top_has_a_period_of_n_top_plus_1() {
    // Modes 5, 6, 7 (TOP 0xFF, 0x1FF, 0x3FF), N = 8 from 21: slot v ends at 24 + 8v,
    // f = f_clk/(N·(1 + TOP)) (§16.9.3). OC1A non-inverting (OCR1A = 63): set at BOTTOM
    // (the end of the TOP slot), cleared as slot 63 ends: high for 8·64 cycles. OC1B
    // inverting: set as slot OCR1B ends, cleared at BOTTOM.
    for (wgm, top, b) in [(1u8, 255u64, 191u16), (2, 511, 400), (3, 1023, 1000)] {
        let mut avr = chip(
            &writes(&[
                &[(DDRB, 0x06)],
                &w16(OCR1AL, 63),
                &w16(OCR1BL, b),
                &[(TCCR1A, 0b1011_0000 | wgm), (TCCR1B, 0x0a)],
            ]),
            &[],
        );
        let e0 = 24 + 8 * top;
        let p = 8 * (top + 1);
        let a_high = 8 * 64;
        let b_set = 24 + 8 * u64::from(b);
        run_to(&mut avr, e0 + p + a_high + 1);
        let all = avr.take_changes();
        assert_eq!(
            of(&all, OC1A),
            [
                (3, LOW),
                (e0, HIGH),
                (e0 + a_high, LOW),
                (e0 + p, HIGH),
                (e0 + p + a_high, LOW)
            ],
            "TOP {top}"
        );
        assert_eq!(
            of(&all, OC1B),
            [
                (3, LOW),
                (b_set, HIGH),
                (e0, LOW),
                (b_set + p, HIGH),
                (e0 + p, LOW)
            ],
            "TOP {top}"
        );
    }
}

#[test]
fn fast_pwm_mode_15_has_ocr1a_as_top_and_toggles_oc1a_there() {
    // OCR1A = 99 = TOP, OCR1B = 24, N = 1 from 21: slot v ends at 22 + v, TOP at 121.
    // COM1A = 01 toggles OC1A at each TOP (Table 16-2, WGM13:0 = 15): f_clk/(2·N·(1 +
    // TOP)). OC1B non-inverting: set at BOTTOM, cleared at the end of slot 24. TOV1 and
    // OCF1A are set at TOP (§16.9.3); OCF1B at the first match, 46.
    let mut avr = chip(
        &writes(&[
            &[(DDRB, 0x06)],
            &w16(OCR1AL, 99),
            &w16(OCR1BL, 24),
            &[(TCCR1A, 0x63), (TCCR1B, 0x19)],
        ]),
        &[],
    );
    assert_eq!(
        reads(&mut avr.clone(), TIFR1, &[45, 46, 120, 121]),
        [0, 0b100, 0b100, 0b111]
    );
    run_to(&mut avr, 330);
    let all = avr.take_changes();
    assert_eq!(
        of(&all, OC1A),
        [(3, LOW), (121, HIGH), (221, LOW), (321, HIGH)]
    );
    assert_eq!(
        of(&all, OC1B),
        [
            (3, LOW),
            (121, HIGH),
            (146, LOW),
            (221, HIGH),
            (246, LOW),
            (321, HIGH)
        ]
    );
}

#[test]
fn fast_pwm_mode_14_has_icr1_as_top() {
    // Mode 12 first (ICR1 can be written), ICR1 = 99, OCR1A = 24 (non-inverting), OCR1B =
    // 49 (inverting), then mode 14 and N = 1 from 30: slot v ends at 31 + v, TOP at 130,
    // where TOV1 and ICF1 are set (§16.9.3).
    let mut avr = chip(
        &writes(&[
            &[(DDRB, 0x06), (TCCR1B, 0x18)],
            &w16(ICR1L, 99),
            &w16(OCR1AL, 24),
            &w16(OCR1BL, 49),
            &[(TCCR1A, 0xb2), (TCCR1B, 0x19)],
        ]),
        &[],
    );
    assert_eq!(
        reads(&mut avr.clone(), TIFR1, &[129, 130]),
        [0b110, 0b10_0111]
    );
    run_to(&mut avr, 260);
    let all = avr.take_changes();
    assert_eq!(
        of(&all, OC1A),
        [(3, LOW), (130, HIGH), (155, LOW), (230, HIGH), (255, LOW)]
    );
    assert_eq!(
        of(&all, OC1B),
        [(3, LOW), (80, HIGH), (130, LOW), (180, HIGH), (230, LOW)]
    );
}

#[test]
fn phase_correct_with_a_fixed_top_has_a_period_of_2_n_top() {
    // Modes 1, 2, 3, N = 1 from 15: up from slot 0 (ending at 16), TOP's slot ends at 16 +
    // T, down to the BOTTOM slot, which ends at 16 + 2T with TOV1 (§16.9.4): f = f_clk /
    // (2·N·TOP). OC1A (OCR1A = 64, non-inverting) is set by the down-counting match and
    // cleared by the up-counting one: high for 2·64 cycles around BOTTOM.
    for (wgm, t) in [(1u8, 255u64), (2, 511), (3, 1023)] {
        let mut avr = chip(
            &writes(&[
                &[(DDRB, 0x02)],
                &w16(OCR1AL, 64),
                &[(TCCR1A, 0x80 | wgm), (TCCR1B, 0x01)],
            ]),
            &[],
        );
        // OCF1B (OCR1B = 0) as the first slot 0 ends, OCF1A at 80, TOV1 at BOTTOM.
        assert_eq!(
            reads(&mut avr.clone(), TIFR1, &[15 + 2 * t, 16 + 2 * t]),
            [0b110, 0b111],
            "TOP {t}"
        );
        assert_eq!(
            changes(&mut avr, OC1A, 16 + 4 * t + 65),
            [
                (3, LOW),
                (16 + 2 * t - 64, HIGH),
                (16 + 2 * t + 64, LOW),
                (16 + 4 * t - 64, HIGH),
                (16 + 4 * t + 64, LOW)
            ],
            "TOP {t}"
        );
    }
}

#[test]
fn phase_correct_mode_10_has_icr1_as_top_and_sets_icf1_there() {
    // OCR1B = 25 written in mode 0 (straight to the comparator), mode 8 to write ICR1 =
    // 99, then mode 10, N = 1 from 24: TOP's slot ends at 124 (ICF1, §16.9.4), the BOTTOM
    // slot at 223 (TOV1). OC1B: set going down at the end of slot 25 (124 + 74), cleared
    // going up (223 + 25).
    let mut avr = chip(
        &writes(&[
            &[(DDRB, 0x04)],
            &w16(OCR1BL, 25),
            &[(TCCR1B, 0x10)],
            &w16(ICR1L, 99),
            &[(TCCR1A, 0x22), (TCCR1B, 0x11)],
        ]),
        &[],
    );
    assert_eq!(
        reads(&mut avr.clone(), TIFR1, &[123, 124, 222, 223]),
        [0b110, 0b10_0110, 0b10_0110, 0b10_0111]
    );
    assert_eq!(
        changes(&mut avr, OC1B, 450),
        [(3, LOW), (198, HIGH), (248, LOW), (396, HIGH), (446, LOW)]
    );
}

#[test]
fn phase_correct_mode_11_has_ocr1a_as_top_and_toggles_oc1a_at_50_percent() {
    // OCR1A = 99 = TOP, OCR1B = 25, N = 1 from 21: TOP's slot ends at 121 (OCF1A), the
    // BOTTOM slot at 220 (TOV1). COM1A = 01 toggles OC1A at each TOP "with a 50% duty
    // cycle" (§16.9.4).
    let mut avr = chip(
        &writes(&[
            &[(DDRB, 0x06)],
            &w16(OCR1AL, 99),
            &w16(OCR1BL, 25),
            &[(TCCR1A, 0x63), (TCCR1B, 0x11)],
        ]),
        &[],
    );
    assert_eq!(
        reads(&mut avr.clone(), TIFR1, &[120, 121, 219, 220]),
        [0b100, 0b110, 0b110, 0b111]
    );
    run_to(&mut avr, 520);
    let all = avr.take_changes();
    assert_eq!(
        of(&all, OC1A),
        [(3, LOW), (121, HIGH), (319, LOW), (517, HIGH)]
    );
    assert_eq!(
        of(&all, OC1B),
        [(3, LOW), (195, HIGH), (245, LOW), (393, HIGH), (443, LOW)]
    );
}

#[test]
fn phase_and_frequency_correct_has_a_period_of_2_n_top() {
    // OCR1A = 30 (mode 0, straight to the comparator), mode 8 with ICR1 = 100, N = 1 from
    // 24: TOP's slot ends at 125 (ICF1), the BOTTOM slot at 225 (TOV1 and the update,
    // §16.9.5). OC1A non-inverting: set going down at the end of slot 30 (125 + 70),
    // cleared going up (225 + 30); f = f_clk/(2·N·TOP).
    let mut avr = chip(
        &writes(&[
            &[(DDRB, 0x02)],
            &w16(OCR1AL, 30),
            &[(TCCR1B, 0x10)],
            &w16(ICR1L, 100),
            &[(TCCR1A, 0x80), (TCCR1B, 0x11)],
        ]),
        &[],
    );
    // OCF1B (OCR1B = 0) at 25, OCF1A at 55.
    assert_eq!(
        reads(&mut avr.clone(), TIFR1, &[124, 125, 224, 225]),
        [0b110, 0b10_0110, 0b10_0110, 0b10_0111]
    );
    assert_eq!(
        changes(&mut avr, OC1A, 460),
        [(3, LOW), (195, HIGH), (255, LOW), (395, HIGH), (455, LOW)]
    );
}

#[test]
fn pfc_takes_a_new_ocr_at_bottom_and_phase_correct_at_top() {
    // OCR1A = 100 = TOP and OCR1B = 20 written in mode 0, then mode 9 (PFC) or 11 (PC),
    // N = 1 from 21: TOP ends at 122, BOTTOM at 222, TOP at 322, BOTTOM at 422. OCR1B = 60
    // written at 50, on the first rising slope. PFC takes it at BOTTOM (222): every period
    // from BOTTOM to BOTTOM is symmetric around its TOP. Phase correct takes it at TOP
    // (122): the first period's low part runs from the up-counting match of the old value
    // (42) to the down-counting one of the new (162), around 102, not TOP.
    let mut tail = vec![nop(); 23];
    tail.extend(store(OCR1BH, 0)); // ends at 47
    tail.extend(store(OCR1BL, 60)); // ends at 50
    for (tccra, expected) in [
        (0x21u8, [(202, HIGH), (282, LOW), (362, HIGH), (482, LOW)]),
        (0x23, [(162, HIGH), (282, LOW), (362, HIGH), (482, LOW)]),
    ] {
        let mut avr = chip(
            &writes(&[
                &[(DDRB, 0x04)],
                &w16(OCR1AL, 100),
                &w16(OCR1BL, 20),
                &[(TCCR1A, tccra), (TCCR1B, 0x11)],
            ]),
            &tail,
        );
        let mut wanted = vec![(3, LOW)];
        wanted.extend(expected);
        assert_eq!(
            changes(&mut avr, OC1B, 490),
            wanted,
            "TCCR1A = {tccra:#04x}"
        );
    }
}

#[test]
fn pfc_reaching_or_leaving_bottom_is_symmetric_from_the_first_period() {
    // Mode 9, TOP = OCR1A = 100, N = 1 from 21 (TOP at 122, BOTTOM at 222, 422 …). OCR1B
    // written at 50 takes effect at BOTTOM (222), where the output then takes what the
    // up-counting match gives if OCR1B is BOTTOM, else what the down-counting one gives
    // (the ruling, mirroring the phase-correct rule at TOP): leaving 50 for 0, it falls at
    // 222 and stays low; leaving 0 for 50, it rises at 222 for 50 cycles.
    for (from, to, expected) in [
        (50u8, 0u8, vec![(3, LOW), (172, HIGH), (222, LOW)]),
        (
            0,
            50,
            vec![
                (3, LOW),
                (222, HIGH),
                (272, LOW),
                (372, HIGH),
                (472, LOW),
                (572, HIGH),
                (672, LOW),
            ],
        ),
    ] {
        let mut tail = vec![nop(); 26];
        tail.extend(store(OCR1BL, to)); // ends at 50 (OCR1BH stays 0 in TEMP)
        let mut avr = chip(
            &writes(&[
                &[(DDRB, 0x04)],
                &w16(OCR1AL, 100),
                &w16(OCR1BL, u16::from(from)),
                &[(TCCR1A, 0x21), (TCCR1B, 0x11)],
            ]),
            &tail,
        );
        assert_eq!(
            changes(&mut avr, OC1B, 700),
            expected,
            "OCR1B {from} → {to}"
        );
    }
}

#[test]
fn with_icr1_as_top_pfc_takes_a_new_ocr_at_bottom_and_phase_correct_at_top() {
    // As above, with ICR1 = 100 as TOP (written in mode 8), modes 8 (PFC) and 10 (PC),
    // N = 1 from 24: TOP at 125, BOTTOM at 225, TOP at 325, BOTTOM at 425. OCR1B = 20,
    // then 60 written at 53.
    let mut tail = vec![nop(); 23];
    tail.extend(store(OCR1BH, 0)); // ends at 50
    tail.extend(store(OCR1BL, 60)); // ends at 53
    for (tccra, expected) in [
        (0x20u8, [(205, HIGH), (285, LOW), (365, HIGH), (485, LOW)]),
        (0x22, [(165, HIGH), (285, LOW), (365, HIGH), (485, LOW)]),
    ] {
        let mut avr = chip(
            &writes(&[
                &[(DDRB, 0x04)],
                &w16(OCR1BL, 20),
                &[(TCCR1B, 0x10)],
                &w16(ICR1L, 100),
                &[(TCCR1A, tccra), (TCCR1B, 0x11)],
            ]),
            &tail,
        );
        let mut wanted = vec![(3, LOW)];
        wanted.extend(expected);
        assert_eq!(
            changes(&mut avr, OC1B, 490),
            wanted,
            "TCCR1A = {tccra:#04x}"
        );
    }
}

#[test]
fn pfc_with_top_at_bottom_takes_a_new_top_at_once() {
    // Mode 9 with OCR1A = 0: TOP = BOTTOM, so every clock (from 6, N = 1) ends a TOP and a
    // BOTTOM slot, which takes the double buffer. OCR1A = 10 written at 12 becomes TOP
    // as the slot ending at 13 ends; from there the count rises: 1 at 14, 7 at 20.
    let mut tail = store(OCR1AH, 0).to_vec();
    tail.extend(store(OCR1AL, 10));
    let mut avr = chip(&[(TCCR1A, 0x01), (TCCR1B, 0x11)], &tail);
    assert_eq!(reads(&mut avr, TCNT1L, &[13, 14, 20]), [0, 1, 7]);
}

#[test]
fn icf1_is_set_at_top_only_going_up() {
    // Mode 10, ICR1 = 100, N = 1 from 15: TOP at 116 sets ICF1, then down. ICF1 cleared
    // at 127 and TCNT1 = 150 written at 133, still counting down: the count passes 100
    // going down without setting ICF1 (§16.9.4: at TOP).
    let mut tail = vec![nop(); 110];
    tail.extend([ldi(17, 0x20), out(0x16, 17)]); // ends at 127
    tail.extend(store(TCNT1H, 0));
    tail.extend(store(TCNT1L, 150)); // ends at 133
    let mut avr = chip(
        &writes(&[
            &[(TCCR1B, 0x10)],
            &w16(ICR1L, 100),
            &[(TCCR1A, 0x02), (TCCR1B, 0x11)],
        ]),
        &tail,
    );
    assert_eq!(reads(&mut avr.clone(), TIFR1, &[120])[0] & 0x20, 0x20);
    assert_eq!(reads(&mut avr, TIFR1, &[240])[0] & 0x20, 0);
}

#[test]
fn icnc1_and_ices1_written_to_tccr1b_force_nothing() {
    // Timer1's FOC1A and FOC1B are in TCCR1C; TCCR1B's bits 7 and 6 are ICNC1 and ICES1
    // (§16.11.2): writing them toggles no output.
    let mut avr = chip(&[(DDRB, 0x06), (TCCR1A, 0x50), (TCCR1B, 0xc0)], &[]);
    run_to(&mut avr, 20);
    let all = avr.take_changes();
    assert_eq!(of(&all, OC1A), [(3, LOW)]);
    assert_eq!(of(&all, OC1B), [(3, LOW)]);
}

#[test]
fn dual_slope_at_bottom_is_low_and_at_top_is_high() {
    // "If the OCR1x is set equal to BOTTOM the output will be continuously low and if set
    // equal to TOP the output will be continuously high for non-inverted PWM mode. For
    // inverted PWM the output will have the opposite logic values" (§16.9.4; §16.9.5 says
    // "set to high"). Modes 9 (PFC) and 11 (PC), TOP = OCR1A = 100, N = 1 from 21: the
    // first TOP at 122, the first slot 0 ends at 22.
    for wgm in [0x01u8, 0x03] {
        for (ocr, com, expected) in [
            (0u16, 0x20u8, vec![(3, LOW)]),
            (100, 0x20, vec![(3, LOW), (122, HIGH)]),
            (0, 0x30, vec![(3, LOW), (22, HIGH)]),
            (100, 0x30, vec![(3, LOW)]),
        ] {
            let mut avr = chip(
                &writes(&[
                    &[(DDRB, 0x04)],
                    &w16(OCR1AL, 100),
                    &w16(OCR1BL, ocr),
                    &[(TCCR1A, com | wgm), (TCCR1B, 0x11)],
                ]),
                &[],
            );
            assert_eq!(
                changes(&mut avr, OC1B, 1000),
                expected,
                "WGM11:10 = {wgm}, OCR1B = {ocr}, COM1B = {:#04x}",
                com >> 4
            );
        }
    }
}

// --- Interrupts (Table 12-6) ---

#[test]
fn each_timer1_interrupt_jumps_to_its_address_in_table_12_6() {
    // Each flag alone, with its enable: (TIMSK1 bit, the timer's setup, its address).
    let fast_pwm: &[(u16, u8)] = &[(TCCR1A, 0x01), (TCCR1B, 0x09)];
    let running: &[(u16, u8)] = &[(TCCR1B, 0x01)];
    let ctc_icr: Vec<(u16, u8)> = writes(&[&[(TCCR1B, 0x18)], &w16(ICR1L, 10), &[(TCCR1B, 0x19)]]);
    type Case<'a> = (u8, &'a [(u16, u8)], u16);
    let cases: [Case; 4] = [
        (0x20, &ctc_icr, 0x0014), // TIMER1_CAPT: ICF1 at TOP in mode 12
        (0x02, running, 0x0016),  // TIMER1_COMPA (OCR1A = 0)
        (0x04, running, 0x0018),  // TIMER1_COMPB (OCR1B = 0)
        (0x01, fast_pwm, 0x001a), // TIMER1_OVF at TOP in mode 5
    ];
    for (bit, setup, address) in cases {
        let mut main = words(&writes(&[&[(TIMSK1, bit)], setup]), &[sei()]);
        // Then a two-cycle loop until the interrupt.
        main.truncate(150);
        main.push(rjmp(-1));
        let vector = usize::from(address / 2);
        let mut avr = with_vectors(&main, &[(vector, &[reti()])]);
        assert_eq!(next_interrupt(&mut avr, 1000).0, vector, "{address:#06x}");
        assert_eq!(avr.pc(), address);
        assert_eq!(
            avr.data(TIFR1) & bit,
            0,
            "entering {address:#06x} clears its flag"
        );
    }
}

#[test]
fn timer1s_vectors_come_after_timer2s_and_before_timer0s_in_priority() {
    // All four of Timer1's flags set and enabled, with Timer0's OVF, both timers stopped
    // before SEI: CAPT (word 0x14) first, then COMPA, COMPB, OVF, then Timer0's OVF (word
    // 0x20). Mode 12 with ICR1 = 10 gives ICF1 at TOP and OCF1A/OCF1B (OCR = 0); TCNT1
    // written 0xFFFF gives TOV1 as it wraps at MAX; Timer0 (N = 1 from 21) TOV0 at 277.
    let mut main = words(
        &writes(&[
            &[(TIMSK1, 0x27), (0x6e, 0x01), (TCCR1B, 0x18)],
            &w16(ICR1L, 10),
            &[(TCCR1B, 0x19), (TCCR0B, 0x01)],
        ]),
        &[],
    );
    main.truncate(21);
    main.extend(store(TCNT1H, 0xff));
    main.extend(store(TCNT1L, 0xff));
    main.extend([ldi(17, 100), dec(17), brne(-2)]); // about 300 cycles
    main.extend(store(TCCR1B, 0x18));
    main.extend(store(TCCR0B, 0));
    main.extend([sei(), nop(), nop(), rjmp(-1)]);
    let handlers: [(usize, &[u16]); 5] = [
        (10, &[reti()]),
        (11, &[reti()]),
        (12, &[reti()]),
        (13, &[reti()]),
        (16, &[reti()]),
    ];
    let mut avr = with_vectors(&main, &handlers);
    let order: Vec<usize> = (0..5).map(|_| next_interrupt(&mut avr, 2000).0).collect();
    assert_eq!(order, [10, 11, 12, 13, 16]);
}

// --- TEMP: 16-bit access (§16.3) ---

#[test]
fn a_16_bit_write_high_then_low_and_a_read_low_then_high_go_through_temp() {
    let mut avr = chip(&w16(TCNT1L, 0x1234), &loads(&[TCNT1L, TCNT1H]));
    run_to(&mut avr, 10);
    assert_eq!((avr.register(20), avr.register(21)), (0x34, 0x12));
    assert_eq!(ocr16(&avr, OCR1AL), 0, "OCR1A untouched");
}

#[test]
fn one_temp_serves_every_16_bit_register_of_timer1() {
    // "The same temporary register is shared between all 16-bit registers" (§16.3): the
    // high byte written for OCR1A goes into TCNT1 with TCNT1L's write, and OCR1A is not
    // written (only its low byte's write would).
    let mut avr = chip(
        &[(OCR1AH, 0x05), (TCNT1L, 0x10)],
        &loads(&[TCNT1L, TCNT1H, OCR1AL, OCR1AH]),
    );
    run_to(&mut avr, 6 + 8);
    let got: Vec<u8> = (20..24).map(|r| avr.register(r)).collect();
    assert_eq!(got, [0x10, 0x05, 0, 0]);
}

#[test]
fn reading_a_low_byte_between_the_two_writes_replaces_the_high_byte() {
    // The hazard of §16.3 ("the result of the access outside the interrupt will be
    // corrupted"): an ICR1L read loads TEMP with ICR1H (0) before TCNT1L is written.
    let mut tail = loads(&[ICR1L]);
    tail.extend(store(TCNT1L, 0x33));
    // TCNT1L into r20, TCNT1H into r21.
    tail.extend(loads(&[TCNT1L, TCNT1H]));
    let mut avr = chip(&[(TCNT1H, 0x22)], &tail);
    run_to(&mut avr, 3 + 2 + 3 + 4);
    assert_eq!((avr.register(20), avr.register(21)), (0x33, 0x00));
}

#[test]
fn a_high_byte_read_returns_temp_and_ocr1x_reads_bypass_it() {
    // TCNT1H without a TCNT1L read first gives TEMP (the last high byte written); the
    // OCR1A reads do not use TEMP (§16.3: "Reading the OCR1A/B 16-bit registers does not
    // involve using the temporary register"), so TCNT1H still reads 0x55 after them.
    let mut avr = chip(
        &writes(&[&w16(OCR1AL, 0x0102), &[(TCNT1H, 0x55)]]),
        &loads(&[OCR1AL, OCR1AH, TCNT1H, ICR1H]),
    );
    run_to(&mut avr, 9 + 8);
    let got: Vec<u8> = (20..24).map(|r| avr.register(r)).collect();
    assert_eq!(got, [0x02, 0x01, 0x55, 0x55]);
}

#[test]
fn temp_is_zero_after_a_reset() {
    // TCNT1H written (TEMP = 9), then a reset: TEMP reads 0 again (the ruling).
    let mut avr = chip(&[(TCNT1H, 9)], &loads(&[TCNT1H]));
    run_to(&mut avr, 3);
    avr.reset();
    avr.set_pc(3);
    avr.step().unwrap();
    assert_eq!(avr.register(20), 0);
    let mut fresh = chip(&[], &loads(&[TCNT1H]));
    fresh.step().unwrap();
    assert_eq!(fresh.register(20), 0);
}

#[test]
fn the_low_byte_read_takes_the_high_byte_at_the_same_cycle() {
    // TCNT1 = 0x00FE written while stopped (ends at 6), N = 1 from 9: TCNT1 = 0xFE + (c −
    // 9). TCNT1L read at 9 gives 0xFE and puts 0x00 in TEMP; TCNT1H read at 11, when the
    // counter is 0x100, still gives 0x00. The next pair, at 13 and 15, reads 0x0102.
    let mut avr = chip(
        &writes(&[&w16(TCNT1L, 0x00fe), &[(TCCR1B, 0x01)]]),
        &loads(&[TCNT1L, TCNT1H, TCNT1L, TCNT1H]),
    );
    run_to(&mut avr, 17);
    let got: Vec<u8> = (20..24).map(|r| avr.register(r)).collect();
    assert_eq!(got, [0xfe, 0x00, 0x02, 0x01]);
}

// --- Writes and settings ---

#[test]
fn timer1s_registers_read_back_their_bits() {
    // Each register written 0xFF alone (TEMP 0 before), read without side effects.
    let cases: [(u16, u8); 13] = [
        (TCCR1A, 0xf3),
        (TCCR1B, 0xdf), // bit 5 reserved (mode 12, T1 rising)
        (TCCR1C, 0x00), // FOC1A/B read 0
        (TIMSK1, 0x27), // ICIE1, OCIE1B, OCIE1A, TOIE1
        (TIFR1, 0x00),  // writing 1 clears
        (TCNT1L, 0xff), // with TEMP's 0 as its high byte
        (TCNT1H, 0xff), // TEMP, which a TCNT1H read returns
        (ICR1L, 0x00),  // mode 0: ICR1 is not TOP, the write is lost
        (ICR1H, 0xff),  // TEMP
        (OCR1AL, 0xff),
        (OCR1AH, 0x00), // TEMP is written, OCR1A is not: its read bypasses TEMP
        (OCR1BL, 0xff),
        (OCR1BH, 0x00),
    ];
    for (address, read) in cases {
        let mut avr = chip(&[(address, 0xff)], &[]);
        assert_eq!(avr.data(address), 0, "{address:#04x} at reset");
        run_to(&mut avr, 3);
        assert_eq!(avr.data(address), read, "{address:#04x}");
    }
}

#[test]
fn icr1_can_be_written_only_where_it_is_top() {
    // §16.6: "The ICR1 Register can only be written when using a Waveform Generation mode
    // that utilizes the ICR1 Register for defining the counter's TOP value." Elsewhere the
    // write is ignored (the ruling).
    for (mode, expected) in [
        (&[][..], [0u8, 0]),
        (&[(TCCR1B, 0x18)][..], [0x02, 0x01]), // mode 12
        (&[(TCCR1A, 0x02), (TCCR1B, 0x18)], [0x02, 0x01]), // mode 14
        (&[(TCCR1A, 0x02), (TCCR1B, 0x10)], [0x02, 0x01]), // mode 10
        (&[(TCCR1B, 0x10)], [0x02, 0x01]),     // mode 8
        (&[(TCCR1B, 0x08)], [0, 0]),           // mode 4
        (&[(TCCR1A, 0x03), (TCCR1B, 0x18)], [0, 0]), // mode 15
    ] {
        let setup = writes(&[mode, &w16(ICR1L, 0x0102)]);
        let k = setup.len() as u64;
        let mut avr = chip(&setup, &loads(&[ICR1L, ICR1H]));
        run_to(&mut avr, 3 * k + 4);
        assert_eq!([avr.register(20), avr.register(21)], expected, "{mode:?}");
    }
}

#[test]
fn a_fixed_top_masks_the_unused_bits_of_an_ocr1x_write() {
    // §16.9.3, §16.9.4: "when using fixed TOP values, the unused bits are masked to zero
    // when any of the OCR1x Registers are written."
    for (tccra, tccrb, value, expected) in [
        (0x01u8, 0x08u8, 0x0140u16, 0x0040u16), // mode 5, 8-bit
        (0x02, 0x08, 0x0340, 0x0140),           // mode 6, 9-bit
        (0x03, 0x08, 0x0740, 0x0340),           // mode 7, 10-bit
        (0x01, 0x00, 0x0140, 0x0040),           // mode 1
        (0x02, 0x00, 0x0340, 0x0140),           // mode 2
        (0x03, 0x00, 0x0740, 0x0340),           // mode 3
        (0x02, 0x18, 0x0740, 0x0740),           // mode 14: TOP is ICR1
        (0x00, 0x00, 0x0740, 0x0740),           // mode 0
    ] {
        let mut avr = chip(
            &writes(&[
                &[(TCCR1A, tccra), (TCCR1B, tccrb)],
                &w16(OCR1AL, value),
                &w16(OCR1BL, value),
            ]),
            &[],
        );
        run_to(&mut avr, 18);
        assert_eq!(
            (ocr16(&avr, OCR1AL), ocr16(&avr, OCR1BL)),
            (expected, expected),
            "mode {tccra:#04x}/{tccrb:#04x}"
        );
    }
    // A value written before such a mode is entered stays as written (the ruling).
    let mut avr = chip(
        &writes(&[&w16(OCR1AL, 0x0140), &[(TCCR1A, 0x01), (TCCR1B, 0x08)]]),
        &[],
    );
    run_to(&mut avr, 12);
    assert_eq!(ocr16(&avr, OCR1AL), 0x0140);
}

#[test]
fn a_tcnt1_write_blocks_a_variable_top_and_the_count_goes_on() {
    // Mode 14 with ICR1 = 99, N = 1 from 15. TCNT1 = 99 written (ends at 21): the TOP
    // that slot would end at 22 is missed ("The compare match for the TOP will be ignored
    // and the counter will continue to 0xFFFF", §16.7.3): 100 at 22, 101 at 23, 103 at
    // 25, and neither TOV1 nor ICF1 (OCF1A and OCF1B from the first slot 0, OCR = 0).
    let mut tail = store(TCNT1H, 0).to_vec();
    tail.extend(store(TCNT1L, 99));
    tail.extend(loads(&[TCNT1L, TCNT1L, TCNT1L, TIFR1]));
    let mut avr = chip(
        &writes(&[
            &[(TCCR1A, 0x02), (TCCR1B, 0x18)],
            &w16(ICR1L, 99),
            &[(TCCR1B, 0x19)],
        ]),
        &tail,
    );
    run_to(&mut avr, 30);
    let got: Vec<u8> = (20..24).map(|r| avr.register(r)).collect();
    assert_eq!(got, [99, 101, 103, 0b110]);
}

#[test]
fn mode_13_is_reserved_and_com1b_01_in_pwm_is_the_port() {
    let mut avr = chip(&[(TCCR1A, 0x01), (TCCR1B, 0x18)], &[]);
    match (0..4).find_map(|_| avr.step().err()) {
        Some(AvrError::Reserved { what, .. }) => {
            assert!(what.contains("mode 13"), "{what}")
        }
        other => panic!("{other:?}"),
    }
    // COM1B = 01 in a PWM mode: "normal port operation, OC1A/OC1B disconnected" (Table
    // 16-2), not an error as on Timer0 and Timer2. PB2 stays PORTB2's.
    let mut avr = chip(
        &[(DDRB, 0x04), (PORTB, 0x04), (TCCR1A, 0x11), (TCCR1B, 0x09)],
        &[],
    );
    assert_eq!(changes(&mut avr, OC1B, 1000), [(3, LOW), (6, HIGH)]);
}

#[test]
fn foc1x_in_tccr1c_forces_the_outputs_outside_the_pwm_modes() {
    // Normal mode, stopped, COM1A = COM1B = 01 (toggle): FOC1A (bit 7) at 9 toggles OC1A,
    // FOC1B (bit 6) at 12 toggles OC1B, FOC1A again at 15; no flag; TCCR1C reads 0. In
    // mode 5 (PWM), FOC1A does nothing.
    let mut avr = chip(
        &[
            (DDRB, 0x06),
            (TCCR1A, 0x50),
            (TCCR1C, 0x80),
            (TCCR1C, 0x40),
            (TCCR1C, 0x80),
        ],
        &loads(&[TCCR1C, TIFR1]),
    );
    run_to(&mut avr, 20);
    let all = avr.take_changes();
    assert_eq!(of(&all, OC1A), [(3, LOW), (9, HIGH), (15, LOW)]);
    assert_eq!(of(&all, OC1B), [(3, LOW), (12, HIGH)]);
    assert_eq!((avr.register(20), avr.register(21)), (0, 0));
    let mut avr = chip(
        &[(DDRB, 0x02), (TCCR1A, 0x81), (TCCR1B, 0x08), (TCCR1C, 0x80)],
        &[],
    );
    assert_eq!(changes(&mut avr, OC1A, 100), [(3, LOW)]);
}

// --- T0 and T1 as the clocks of Timer0 and Timer1 (§17.3) ---

const DDRD: u16 = 0x2a;
const TCCR0A: u16 = 0x44;
const OCR0A: u16 = 0x47;
const TIMSK0: u16 = 0x6e;
const PORTD_IO: u8 = 0x0b;
const SMCR_IO: u8 = 0x33;
const T0: Pin = Pin::d(4);
const T1: Pin = Pin::d(5);

#[test]
fn a_pin_edge_counts_three_rising_edges_after_the_falling_edge_that_latches_it() {
    // "The synchronization and edge detector logic introduces a delay of 2.5 to 3.5
    // system clock cycles from an edge has been applied to the T1/T0 pin to the counter
    // is updated" (§17.3); the ruling: the counter takes it at the third rising edge after
    // the falling edge that latches it, as INT0's flag. A change at tick 21 (a falling
    // edge) is latched there and counted at tick 26, cycle 13 (2.5 cycles); one at tick
    // 60 (a rising edge) is latched at 61 and counted at cycle 33 (3 cycles). CS = 7
    // counts the rising edges, CS = 6 the falling one at tick 40: latched at 41, counted
    // at cycle 23.
    for (tccrb, tcnt, pin) in [(TCCR1B, TCNT1L, T1), (TCCR0B, TCNT0, T0)] {
        for (cs, cycles, expected) in [
            (7u8, [12u64, 13, 22, 23, 32, 33], [0u8, 1, 1, 1, 1, 2]),
            (6, [12, 13, 22, 23, 32, 33], [0, 0, 0, 1, 1, 1]),
        ] {
            let mut avr = chip(&[(tccrb, cs)], &[]);
            avr.set_input(pin, true, 21);
            avr.set_input(pin, false, 40);
            avr.set_input(pin, true, 60);
            assert_eq!(reads(&mut avr, tcnt, &cycles), expected, "{pin}, CS = {cs}");
        }
    }
}

#[test]
fn a_pulse_no_falling_edge_latches_is_not_counted() {
    // T1 high from tick 20 to 21: the falling edge at 21 latches it low again, so no
    // edge; high from 40 to 43: latched high at 41, counted at 23.
    let mut avr = chip(&[(TCCR1B, 0x07)], &[]);
    avr.set_input(T1, true, 20);
    avr.set_input(T1, false, 21);
    avr.set_input(T1, true, 40);
    avr.set_input(T1, false, 43);
    assert_eq!(reads(&mut avr, TCNT1L, &[20, 22, 23]), [0, 0, 1]);
}

#[test]
fn a_flag_set_where_a_clearing_write_ends_stays_while_t1_clocks_timer1() {
    // 7e1's ruling (setting wins) while Timer1 counts T1, which reads the pins ahead:
    // TOV0 at 262 (N = 1 from 6). An OUT to TIFR0 ending at 262 keeps it; one ending at
    // 263 clears it.
    for (nops, expected) in [(254, 1), (255, 0)] {
        let mut tail = vec![ldi(17, 1)];
        tail.extend(std::iter::repeat_n(nop(), nops));
        tail.push(out(0x15, 17));
        let mut avr = chip(&[(TCCR1B, 0x07), (TCCR0B, 0x01)], &tail);
        assert_eq!(
            reads(&mut avr, 0x35, &[264])[0] & 1,
            expected,
            "{nops} NOPs"
        );
    }
}

#[test]
fn a_clock_select_write_makes_no_count_by_itself() {
    // T1 high from tick 0, so steady when CS = 7 is written at 30 and CS = 6 at 50: no
    // count either time (the ruling: an edge counts if the clock select in effect where
    // the counter would take it selects that edge; a write is not an edge).
    let mut tail = vec![nop(); 24];
    tail.extend(store(TCCR1B, 0x07)); // ends at 30
    tail.extend(vec![nop(); 17]);
    tail.extend(store(TCCR1B, 0x06)); // ends at 50
    let mut avr = chip(&[(TCCR1B, 0x00)], &tail);
    avr.set_input(T1, true, 0);
    assert_eq!(reads(&mut avr, TCNT1L, &[40, 60]), [0, 0]);
}

#[test]
fn an_output_pin_counts_what_it_drives() {
    // "transitions on the T1 pin will clock the counter even if the pin is configured as
    // an output" (§16.11.2). PD5 an output from 6, raised by SBI at 8 (its pin changes at
    // the instruction's end, tick 16, latched at 17: counted at 11), lowered at 10,
    // raised at 12 (counted at 15).
    let mut avr = chip(
        &[(TCCR1B, 0x07), (DDRD, 0x20)],
        &[sbi(PORTD_IO, 5), cbi(PORTD_IO, 5), sbi(PORTD_IO, 5)],
    );
    assert_eq!(reads(&mut avr, TCNT1L, &[6, 12, 14, 15]), [0, 1, 1, 2]);
}

#[test]
fn timer0s_oc0b_on_pd5_can_clock_timer1() {
    // Timer0 in CTC with OCR0A = 9, toggling OC0B (PD5, OCR0B = 0) as each slot 0 ends,
    // N = 1 from 15: high at 16, 36, 56 … Timer1 counts each rise three cycles later.
    let mut avr = chip(
        &[
            (DDRD, 0x20),
            (OCR0A, 9),
            (TCCR0A, 0x12),
            (TCCR1B, 0x07),
            (TCCR0B, 0x01),
        ],
        &[],
    );
    assert_eq!(
        reads(&mut avr, TCNT1L, &[18, 19, 38, 39, 58, 59]),
        [0, 1, 1, 2, 2, 3]
    );
}

#[test]
fn oc0b_clocks_timer1_the_same_from_inside_long_instructions() {
    // As above, with Timer1 in CTC at OCR1A = 0 toggling OC1A at each count: OC0B (N = 1
    // from 21, a toggle every p = OCR0A + 1 cycles) rises at 22 + 2pk, so OC1A toggles at
    // 25 + 2pk. The program then runs RCALL and RET (3 and 4 cycles) or LPMs (3), inside
    // which most of those rises and counts fall, at every phase of p = 9 … 15: the same
    // edges as with NOPs.
    let loops: [(&str, Vec<u16>); 3] = [
        ("NOPs", vec![]),
        ("RCALL and RET", vec![rcall(1), rjmp(-2), nop(), ret()]),
        ("LPM", vec![lpm(), lpm(), rjmp(-3)]),
    ];
    for ocr in 8u8..=14 {
        let p = u64::from(ocr) + 1;
        let setup = writes(&[
            &[(DDRD, 0x20), (DDRB, 0x02), (OCR0A, ocr), (TCCR0A, 0x12)],
            &[(TCCR1A, 0x40), (TCCR1B, 0x0f), (TCCR0B, 0x01)],
        ]);
        let expected: Vec<(u64, Drive)> = [(6, LOW)]
            .into_iter()
            .chain((0..16).map(|k| (25 + 2 * p * k, if k % 2 == 0 { HIGH } else { LOW })))
            .collect();
        for (what, tail) in &loops {
            let mut avr = chip(&setup, tail);
            let mut got = changes(&mut avr, OC1A, 25 + 2 * p * 16);
            got.retain(|&(c, _)| c <= 25 + 2 * p * 15);
            assert_eq!(got, expected, "OCR0A = {ocr}, {what}");
        }
    }
}

#[test]
fn ctc_on_t1_toggles_oc1a_after_ocr1a_plus_1_edges() {
    // OCR1A = 2, CS = 7 from 15; T1 rises at tick 40k (k ≥ 1), counted at cycle 20k + 3:
    // the third count (63) ends slot 2, the sixth (123) again.
    let mut avr = chip(
        &writes(&[
            &[(DDRB, 0x02)],
            &w16(OCR1AL, 2),
            &[(TCCR1A, 0x40), (TCCR1B, 0x0f)],
        ]),
        &[],
    );
    for k in 1..=8 {
        avr.set_input(T1, true, 40 * k);
        avr.set_input(T1, false, 40 * k + 20);
    }
    assert_eq!(
        changes(&mut avr, OC1A, 130),
        [(3, LOW), (63, HIGH), (123, LOW)]
    );
}

#[test]
fn an_edge_counted_inside_a_call_is_counted_on_time() {
    // OCR1A = 0 in CTC: OC1A toggles at every count. T1 rises at tick 41, inside a CALL
    // that runs from 20 to 24: latched at 41, counted at cycle 23, before the CALL ends.
    // With NOPs instead, the same.
    for with_call in [true, false] {
        let mut tail = vec![nop(); 5];
        if with_call {
            tail.extend(call(22)); // to the next word: words 20, 21
        } else {
            tail.extend([nop(); 4]);
        }
        let mut avr = chip(
            &writes(&[
                &[(DDRB, 0x02)],
                &w16(OCR1AL, 0),
                &[(TCCR1A, 0x40), (TCCR1B, 0x0f)],
            ]),
            &tail,
        );
        avr.set_input(T1, true, 41);
        assert_eq!(
            changes(&mut avr, OC1A, 40),
            [(3, LOW), (23, HIGH)],
            "with a CALL: {with_call}"
        );
    }
}

#[test]
fn asleep_t0_edges_still_count_and_their_overflow_wakes_it() {
    // TIMSK0 (3), TCNT0 = 0xFE (6), CS0 = 7 (9), SEI, SMCR SE, SLEEP: asleep from 13. T0
    // rises at ticks 100 (counted at 53: 0xFF) and 140 (counted at 73: the slot of 0xFF
    // ends, TOV0). Four cycles to wake and four to enter the vector: the handler at 81.
    let mut main = words(&[(TIMSK0, 1), (TCNT0, 0xfe), (TCCR0B, 0x07)], &[]);
    main.truncate(9);
    main.extend([sei(), ldi(16, 1), out(SMCR_IO, 16), sleep(), rjmp(-1)]);
    let mut avr = with_vectors(&main, &[(16, &[reti()])]);
    avr.set_input(T0, true, 100);
    avr.set_input(T0, false, 120);
    avr.set_input(T0, true, 140);
    for _ in 0..10 {
        avr.step().unwrap();
    }
    assert!(avr.is_sleeping());
    assert_eq!(avr.ticks(), 26);
    assert_eq!(avr.step().unwrap(), simf_avr::Step::Interrupt(16));
    assert_eq!(avr.ticks(), 2 * 81);
}

// --- Input capture (§16.6) ---

const ICP1: Pin = Pin::b(0);
const PORTB_IO: u8 = 0x05;

#[test]
fn an_icp1_edge_captures_tcnt1_as_a_t1_edge_would_count() {
    // ICP1 is "sampled using the same technique as for the T1 pin" (§16.6.1): the
    // ruling, the capture comes at the third rising edge after the falling edge that
    // latches the change, and ICR1 takes the value TCNT1 held just before it. N = 1 from
    // 3: TCNT1 = c − 3 at cycle c. ICES1 = 1: rises at tick 21 (captured at 13: ICR1 =
    // 12 − 3 = 9) and 60 (at 33: 29). ICES1 = 0: the fall at tick 40 (at 23: 19).
    let mut avr = chip(&[(TCCR1B, 0x41)], &[]);
    avr.set_input(ICP1, true, 21);
    avr.set_input(ICP1, false, 40);
    avr.set_input(ICP1, true, 60);
    let probe = avr.clone();
    assert_eq!(reads(&mut avr, ICR1L, &[12, 13, 32, 33]), [0, 9, 9, 29]);
    // OCF1A and OCF1B from the first slot 0 (OCR1A = OCR1B = 0); ICF1 from 13.
    assert_eq!(
        reads(&mut probe.clone(), TIFR1, &[12, 13]),
        [0b110, 0b10_0110]
    );
    let mut avr = chip(&[(TCCR1B, 0x01)], &[]);
    avr.set_input(ICP1, true, 21);
    avr.set_input(ICP1, false, 40);
    assert_eq!(reads(&mut avr, ICR1L, &[22, 23]), [0, 19]);
}

#[test]
fn ices1_is_read_where_the_capture_happens_and_its_change_captures_nothing() {
    // ICP1 rises at tick 21: its capture is at 13. ICES1 set by a write ending at 12
    // takes it (ICR1 = 9); one ending at 13 comes too late (the edge's own events come
    // before the write, as for the counter).
    for (nops, expected) in [(6, 9u8), (7, 0)] {
        let mut tail = vec![nop(); nops];
        tail.extend(store(TCCR1B, 0x41));
        let mut avr = chip(&[(TCCR1B, 0x01)], &tail);
        avr.set_input(ICP1, true, 21);
        assert_eq!(reads(&mut avr, ICR1L, &[20])[0], expected, "{nops} NOPs");
    }
    // ICP1 high from tick 0, ICES1 changed at 30 and at 50: no capture (the ruling).
    let mut tail = vec![nop(); 24];
    tail.extend(store(TCCR1B, 0x41)); // ends at 30
    tail.extend(vec![nop(); 17]);
    tail.extend(store(TCCR1B, 0x01)); // ends at 50
    let mut avr = chip(&[(TCCR1B, 0x01)], &tail);
    avr.set_input(ICP1, true, 0);
    assert_eq!(reads(&mut avr, TIFR1, &[60])[0] & 0x20, 0);
}

#[test]
fn the_noise_canceler_needs_four_equal_samples_and_adds_four_cycles() {
    // ICNC1 (TCCR1B bit 7): "four successive equal valued samples" (p.142) and "four
    // system clock cycles of delay" (§16.6.2). ICP1 rises at tick 21: latched at the
    // falling edges 21, 23, 25, 27; without the canceler the capture would be at 13, with
    // it at 17 (ICR1 = 16 − 3 = 13). Low again at tick 28 (latched at 29): four samples,
    // captured; or staying high, the same. Low at tick 26 (latched at 27): three,
    // filtered out; without the canceler it is captured at 13 (9). With ICES1 = 0 the
    // filtered pulse captures nothing either: the canceler's output never rose, so it
    // has no fall.
    for (tccrb, low_at, cycle, expected) in [
        (0xc1u8, Some(28u64), 17u64, 13u8),
        (0xc1, None, 17, 13),
        (0xc1, Some(26), 17, 0),
        (0x41, Some(26), 13, 9),
        (0x81, Some(26), 17, 0),
    ] {
        let mut avr = chip(&[(TCCR1B, tccrb)], &[]);
        avr.set_input(ICP1, true, 21);
        if let Some(t) = low_at {
            avr.set_input(ICP1, false, t);
        }
        let probe = avr.clone();
        let got = reads(&mut avr, ICR1L, &[cycle - 1, cycle, 40]);
        let what = format!("TCCR1B = {tccrb:#04x}, low at tick {low_at:?}");
        assert_eq!(got, [0, expected, expected], "{what}");
        let flag = reads(&mut probe.clone(), TIFR1, &[40])[0] & 0x20;
        assert_eq!(flag != 0, expected != 0, "{what}");
    }
}

#[test]
fn a_run_of_samples_completes_before_a_change_sampled_with_it() {
    // ICNC1, N = 1 from 3, the program in LPMs (3 cycles), so one sampling can take a
    // run's fourth sample and the next change together: ICP1 high from tick 23 (latched
    // at 23, 25, 27, 29) to 30 (latched low at 31). Four samples: captured at tick 36,
    // cycle 18 (ICR1 = 17 − 3 = 14).
    let mut avr = chip(&[(TCCR1B, 0xc1)], &[lpm(), lpm(), rjmp(-3)]);
    avr.set_input(ICP1, true, 23);
    avr.set_input(ICP1, false, 30);
    run_to(&mut avr, 40);
    assert_eq!(avr.data(ICR1L), 14);
    assert_eq!(avr.data(TIFR1) & 0x20, 0x20);
}

#[test]
fn a_capture_waits_through_another_timer_write() {
    // ICNC1: the rise at tick 21 captures at 17, found at 15 as its fourth sample is
    // read. An OUT to GTCCR ending at 16 brings the timers up to date in between: the
    // capture still comes (ICR1 = 13).
    let mut tail = vec![nop(); 11];
    tail.extend([ldi(17, 0), out(0x23, 17)]);
    let mut avr = chip(&[(TCCR1B, 0xc1)], &tail);
    avr.set_input(ICP1, true, 21);
    assert_eq!(reads(&mut avr, ICR1L, &[20]), [13]);
}

#[test]
fn icp1_captures_for_timer1_alone() {
    // Timer0 running while PB0 rises and falls: TIFR0 has no ICF bit.
    let mut avr = chip(&[(TCCR0B, 0x01)], &[]);
    avr.set_input(ICP1, true, 21);
    avr.set_input(ICP1, false, 40);
    assert_eq!(reads(&mut avr, 0x35, &[50])[0] & !0x07, 0);
}

#[test]
fn a_capture_wakes_idle_sleep_with_timer1_stopped() {
    // TIMSK1's ICIE1 (3), ICES1 with Timer1 stopped (6), SEI, SMCR SE, SLEEP: asleep from
    // 10. ICP1 rises at tick 41: captured at 23 (the edge detector needs no timer clock),
    // and ICF1 wakes it: the TIMER1_CAPT handler at 23 + 8.
    let mut main = words(&[(TIMSK1, 0x20), (TCCR1B, 0x40)], &[]);
    main.truncate(6);
    main.extend([sei(), ldi(16, 1), out(SMCR_IO, 16), sleep(), rjmp(-1)]);
    let mut avr = with_vectors(&main, &[(10, &[reti()])]);
    avr.set_input(ICP1, true, 41);
    for _ in 0..8 {
        avr.step().unwrap();
    }
    assert!(avr.is_sleeping());
    assert_eq!(avr.step().unwrap(), simf_avr::Step::Interrupt(10));
    assert_eq!(avr.ticks(), 2 * 31);
}

#[test]
fn a_capture_through_the_noise_canceler_wakes_idle_sleep() {
    // As above with ICNC1: the rise at tick 41 is latched at 41, 43, 45 and 47, and
    // captures four cycles later, at 27: the handler at 27 + 8. Asleep, the chip waits
    // for the canceler's fourth sample, which no pin change marks.
    let mut main = words(&[(TIMSK1, 0x20), (TCCR1B, 0xc0)], &[]);
    main.truncate(6);
    main.extend([sei(), ldi(16, 1), out(SMCR_IO, 16), sleep(), rjmp(-1)]);
    let mut avr = with_vectors(&main, &[(10, &[reti()])]);
    avr.set_input(ICP1, true, 41);
    for _ in 0..8 {
        avr.step().unwrap();
    }
    assert!(avr.is_sleeping());
    assert_eq!(avr.step().unwrap(), simf_avr::Step::Interrupt(10));
    assert_eq!(avr.ticks(), 2 * 35);
}

#[test]
fn a_t0_edge_inside_a_wake_up_is_counted_while_t1_clocks_timer1_too() {
    // CS0 = CS1 = 7, then asleep from 10 (tick 20). INT0 requested: waking and entering
    // take eight cycles, 10 to 18, inside which T0's rise at tick 21 (latched there) is
    // counted at 13. Both pins are read ahead in those cycles; T0's count must not be
    // lost to Timer0 being brought up to date for T1 first.
    let mut main = words(&[(TCCR0B, 0x07), (TCCR1B, 0x07)], &[]);
    main.truncate(6);
    main.extend([sei(), ldi(16, 1), out(SMCR_IO, 16), sleep(), rjmp(-1)]);
    let mut avr = with_vectors(&main, &[(1, &[reti()])]);
    for _ in 0..8 {
        avr.step().unwrap();
    }
    assert!(avr.is_sleeping());
    assert_eq!(avr.ticks(), 20);
    avr.set_input(T0, true, 21);
    avr.raise_interrupt(1);
    assert_eq!(avr.step().unwrap(), simf_avr::Step::Interrupt(1));
    assert_eq!(avr.ticks(), 36);
    assert_eq!(avr.data(TCNT0), 1);
}

#[test]
fn a_capture_at_a_ctc_clear_takes_top() {
    // CTC with OCR1A = 20, N = 1 from 9: the TOP slot ends at 30, clearing TCNT1. ICP1
    // rises at tick 55 (latched there): captured at 30, the same edge: ICR1 takes 20, the
    // value before it, and TCNT1 is cleared as usual.
    let mut avr = chip(&writes(&[&w16(OCR1AL, 20), &[(TCCR1B, 0x49)]]), &[]);
    avr.set_input(ICP1, true, 55);
    let probe = avr.clone();
    assert_eq!(reads(&mut avr, ICR1L, &[29, 30]), [0, 20]);
    assert_eq!(reads(&mut probe.clone(), TCNT1L, &[30, 31]), [0, 1]);
    // The match and the clear at 30 happen too: OCF1A with ICF1 (and OCF1B from the
    // first slot 0), no TOV1.
    assert_eq!(reads(&mut probe.clone(), TIFR1, &[31]), [0x26]);
}

#[test]
fn a_capture_at_the_edge_where_a_write_clears_icf1_keeps_it() {
    // 7e1's ruling, setting wins, for ICF1: ICP1 rises at tick 35, captured at 20. An STS
    // to TIFR1 clearing ICF1 that ends at 20 leaves it set; one ending at 21 clears it.
    for (nops, expected) in [(14, 0x20u8), (15, 0)] {
        let mut tail = vec![nop(); nops];
        tail.extend(store(TIFR1, 0x20));
        let mut avr = chip(&[(TCCR1B, 0x41)], &tail);
        avr.set_input(ICP1, true, 35);
        assert_eq!(
            reads(&mut avr, TIFR1, &[22])[0] & 0x20,
            expected,
            "{nops} NOPs"
        );
    }
}

#[test]
fn icp1_is_disconnected_while_icr1_is_top() {
    // Mode 12 with ICR1 = 1000, ICES1, N = 1 from 12: ICP1's rise at tick 41 captures
    // nothing; ICR1 stays 1000 and ICF1 waits for TOP.
    let mut avr = chip(
        &writes(&[&[(TCCR1B, 0x58)], &w16(ICR1L, 1000), &[(TCCR1B, 0x59)]]),
        &[],
    );
    avr.set_input(ICP1, true, 41);
    let probe = avr.clone();
    assert_eq!(reads(&mut avr, ICR1L, &[30])[0], 0xe8);
    assert_eq!(reads(&mut probe.clone(), TIFR1, &[30])[0] & 0x20, 0);
}

#[test]
fn writing_portb0_triggers_a_capture() {
    // "An Input Capture can be triggered by software by controlling the port of the ICP1
    // pin" (§16.6.1). PB0 an output from 6, raised by SBI at 8 (its pin changes at tick
    // 16, latched at 17): captured at 11, ICR1 = 10 − 3 = 7.
    let mut avr = chip(&[(TCCR1B, 0x41), (DDRB, 0x01)], &[sbi(PORTB_IO, 0)]);
    assert_eq!(reads(&mut avr, ICR1L, &[10, 11]), [0, 7]);
}

#[test]
fn a_capture_inside_a_call_takes_the_count_of_its_own_edge() {
    // OCR1A = 9, N = 1 from 9 (TCNT1 = c − 9): OCF1A's match at 19 brings Timer1 up to the
    // end of the CALL (15–19) before the capture is seen. ICP1 rises at tick 31, inside
    // the CALL: captured at 18 (ICR1 = 17 − 9 = 8), whether the CALL is there or not.
    for with_call in [true, false] {
        let mut tail = vec![nop(); 6];
        if with_call {
            tail.extend(call(17)); // to the next word: words 15, 16
        } else {
            tail.extend([nop(); 4]);
        }
        let mut avr = chip(&writes(&[&w16(OCR1AL, 9), &[(TCCR1B, 0x41)]]), &tail);
        avr.set_input(ICP1, true, 31);
        let probe = avr.clone();
        assert_eq!(
            reads(&mut avr, ICR1L, &[20])[0],
            8,
            "with a CALL: {with_call}"
        );
        assert_eq!(reads(&mut probe.clone(), TIFR1, &[20])[0] & 0x20, 0x20);
        // With ICES1 = 0 the rise captures nothing, inside the CALL too.
        let mut avr = chip(&writes(&[&w16(OCR1AL, 9), &[(TCCR1B, 0x01)]]), &tail);
        avr.set_input(ICP1, true, 31);
        run_to(&mut avr, 20);
        assert_eq!(
            (avr.data(ICR1L), avr.data(TIFR1) & 0x20),
            (0, 0),
            "ICES1 = 0, with a CALL: {with_call}"
        );
    }
}

#[test]
fn a_capture_inside_a_call_while_t1_clocks_timer1_counts_t1_up_to_its_edge() {
    // OCR1A = 1, then ICES1 with CS1 = 7 from 9: T1 rises at ticks 2 + 8k, counted at
    // cycles 4 + 4k from 12 on. ICP1 rises at tick 31, inside a CALL (15–19): captured
    // at 18, after the counts at 12 and 16: ICR1 = 2, whether the CALL is there or not.
    // The count at 16 ends the slot of OCR1A, an event: Timer1 is brought past the
    // capture's edge inside the CALL. ICP1 is read ahead with T1, so the capture is
    // queued before that; found only after it, it would be taken late with none of the
    // T1 counts in the CALL (ICR1 = 1).
    for with_call in [true, false] {
        let mut tail = vec![nop(); 6];
        if with_call {
            tail.extend(call(17)); // to the next word: words 15, 16
        } else {
            tail.extend([nop(); 4]);
        }
        let mut avr = chip(&writes(&[&w16(OCR1AL, 1), &[(TCCR1B, 0x47)]]), &tail);
        for k in 0..12 {
            avr.set_input(T1, true, 2 + 8 * k);
            avr.set_input(T1, false, 6 + 8 * k);
        }
        avr.set_input(ICP1, true, 31);
        assert_eq!(
            reads(&mut avr, ICR1L, &[20])[0],
            2,
            "with a CALL: {with_call}"
        );
    }
}

// --- The prescaler Timer1 shares with Timer0 (§17) ---

#[test]
fn psrsync_resets_the_prescaler_of_timer1_and_timer0_together() {
    // N = 64 for both, PSRSYNC at 9: both count first at 73, not at 64.
    let avr = chip(&[(TCCR1B, 0x03), (TCCR0B, 0x03), (GTCCR, 0x01)], &[]);
    assert_eq!(reads(&mut avr.clone(), TCNT1L, &[72, 73]), [0, 1]);
    assert_eq!(reads(&mut avr.clone(), TCNT0, &[72, 73]), [0, 1]);
}

#[test]
fn tsm_holds_timer1_and_timer0_until_it_is_cleared() {
    // TSM with PSRSYNC at 3, both at N = 8, TSM cleared at 32: both count first at 40.
    let mut tail = vec![nop(); 20];
    tail.extend(store(GTCCR, 0)); // ends at 32
    let avr = chip(&[(GTCCR, 0x81), (TCCR1B, 0x02), (TCCR0B, 0x02)], &tail);
    assert_eq!(reads(&mut avr.clone(), TCNT1L, &[39, 40]), [0, 1]);
    assert_eq!(reads(&mut avr.clone(), TCNT0, &[39, 40]), [0, 1]);
}
