//! Timer/Counter2 clocked asynchronously (DS40002061B §18.9, ASSR §18.11.8): from the
//! timer oscillator's crystal, or from the edges on TOSC1 (EXCLK), without a circuit.
//!
//! On its own, from reset and undivided, cycle k spans ticks 2k to 2k + 2, and the
//! timer oscillator has a period of P ticks given to the test: its rising edge k is at
//! the first tick at or after k·P. With P = 20 the edges are at the cycles 10k; with
//! P = 488.28125 (32.768 kHz against an 8 MHz clock) at ticks that need not be even.
//!
//! The rulings tested (the user's, 2026-11-29): a write to TCNT2, OCR2x or TCCR2x is
//! latched at the 2nd rising TOSC1 edge strictly after the writing instruction's end,
//! as a synchronous write at that timer edge, its busy flag set from the write's end to
//! that edge; a write while busy is an error; TCNT2 reads the count after the latest
//! edge; a flag set at a TOSC1 edge is seen by the CPU at the 3rd rising CPU edge after
//! it, while OC2x changes at the edge itself.
//!
//! Most programs are `ldi r16` + `sts` per write, so the k-th write (from 0) ends at
//! cycle 3(k + 1), tick 6(k + 1), then NOPs.

mod common;

use common::timing::*;
use common::*;
use simf_avr::{Avr, AvrError, Drive, Pin, PinChange, Step, Warning};

// Data addresses.
const PINB: u16 = 0x23;
const DDRB: u16 = 0x24;
const PORTB: u16 = 0x25;
const TIFR2: u16 = 0x37;
const PCIFR: u16 = 0x3b;
const GTCCR: u16 = 0x43;
const CLKPR: u16 = 0x61;
const PCICR: u16 = 0x68;
const PCMSK0: u16 = 0x6b;
const TIMSK2: u16 = 0x70;
const TCCR2A: u16 = 0xb0;
const TCCR2B: u16 = 0xb1;
const TCNT2: u16 = 0xb2;
const OCR2A: u16 = 0xb3;
const OCR2B: u16 = 0xb4;
const ASSR: u16 = 0xb6;
// I/O addresses.
const PINB_IO: u8 = 0x03;
const SMCR_IO: u8 = 0x33;

// ASSR's bits.
const EXCLK: u8 = 0x40;
const AS2: u8 = 0x20;
const TCN2UB: u8 = 0x10;
const OCR2AUB: u8 = 0x08;
const OCR2BUB: u8 = 0x04;
const TCR2AUB: u8 = 0x02;
const TCR2BUB: u8 = 0x01;

/// TIMER2_OVF's vector (word 0x12).
const TIMER2_OVF: usize = 9;

/// 32.768 kHz against an 8 MHz clock: 2 · 8e6 / 32768 ticks.
const P8MHZ: f64 = 488.28125;

/// A processor running [`words`] with a timer oscillator of `period` ticks.
fn osc(writes: &[(u16, u8)], tail: &[u16], period: f64) -> Avr {
    let mut avr = chip(writes, tail);
    avr.set_timer_oscillator(period);
    avr
}

/// As [`osc`], with 16 000 NOPs after the writes before the jump back to them: up to
/// cycle 16 000, an instruction starts at every cycle after the writes.
fn long(writes: &[(u16, u8)], period: f64) -> Avr {
    let mut words = Vec::new();
    for &(address, value) in writes {
        words.push(ldi(16, value));
        words.extend(sts(address, 16));
    }
    let sled = words.len() as u32;
    words.extend(nops(16_000));
    words.extend(jmp(sled));
    let mut avr = avr(&words);
    avr.set_timer_oscillator(period);
    avr
}

/// The tick of rising edge `k` of an oscillator of `period` ticks.
fn edge(period: f64, k: u64) -> u64 {
    (k as f64 * period).ceil() as u64
}

/// The cycle at which the CPU sees a flag set at tick `t`: the 3rd rising edge after it.
fn seen(t: u64) -> u64 {
    t / 2 + 3
}

/// The changes of `pin` among `changes`, at their ticks.
fn at_ticks(changes: &[PinChange], pin: Pin) -> Vec<(u64, Drive)> {
    changes
        .iter()
        .filter(|c| c.pin == pin)
        .map(|c| (c.ticks, c.drive))
        .collect()
}

/// The first error within `steps` steps.
fn error_within(avr: &mut Avr, steps: usize) -> Option<AvrError> {
    (0..steps).find_map(|_| avr.step().err())
}

/// `n` NOPs.
fn nops(n: usize) -> Vec<u16> {
    vec![nop(); n]
}

/// A store of `value` to `address` with r17: three cycles.
fn store(address: u16, value: u8) -> Vec<u16> {
    let mut words = vec![ldi(17, value)];
    words.extend(sts(address, 17));
    words
}

// --- 1. What may select it ---

#[test]
fn as2_needs_the_timer_oscillator_and_exclk_must_come_first() {
    // No timer oscillator (on a chip: a clock source other than the calibrated RC
    // oscillator, §9.10): setting AS2 is an error.
    let mut avr = chip(&[(ASSR, AS2)], &[]);
    match error_within(&mut avr, 4) {
        Some(AvrError::Forbidden { what, .. }) => {
            assert!(what.contains("calibrated"), "{what}")
        }
        other => panic!("AS2 without the oscillator: {other:?}"),
    }
    // EXCLK changed while AS2 is set (§18.11.8: "Writing to EXCLK should be done before
    // asynchronous operation is selected"), either way.
    for writes in [
        &[(ASSR, AS2), (ASSR, AS2 | EXCLK)][..],
        &[(ASSR, AS2 | EXCLK), (ASSR, AS2)],
    ] {
        let mut avr = osc(writes, &[], 20.0);
        match error_within(&mut avr, 8) {
            Some(AvrError::Forbidden { what, .. }) => assert!(what.contains("EXCLK"), "{what}"),
            other => panic!("{writes:?}: {other:?}"),
        }
    }
    // Both in one write, or EXCLK before AS2, or EXCLK alone: they run. So does clearing
    // both in one write, the mirror of setting them together (the ruling), and EXCLK
    // cleared after AS2.
    for writes in [
        &[(ASSR, AS2 | EXCLK)][..],
        &[(ASSR, EXCLK), (ASSR, AS2 | EXCLK)],
        &[(ASSR, EXCLK)],
        &[(ASSR, AS2 | EXCLK), (ASSR, 0)],
        &[(ASSR, AS2 | EXCLK), (ASSR, EXCLK), (ASSR, 0)],
    ] {
        let mut avr = osc(writes, &[], 20.0);
        assert!(error_within(&mut avr, 40).is_none(), "{writes:?}");
        assert_eq!(avr.data(ASSR), writes.last().unwrap().1, "{writes:?}");
    }
}

// --- 2. Counting ---

#[test]
fn it_counts_the_oscillators_edges_through_its_prescaler() {
    // P = 10: edge k at cycle 5k. AS2 at tick 6 restarts the prescaler there (no edge
    // yet: its count starts at edge 0); TCCR2B (ends tick 12) is latched at the 2nd edge
    // after, edge 3 (tick 30). Divided by 1 it counts at edges 4, 5 …; by N > 1 at the
    // taps N, 2N ….
    for (cs, n) in (1u8..).zip([1u64, 8, 32, 64, 128, 256, 1024]) {
        let mut avr = long(&[(ASSR, AS2), (TCCR2B, cs)], 10.0);
        let count = |k: u64| -> u64 { if n == 1 { k.saturating_sub(3) } else { k / n } };
        let ks: Vec<u64> = [3, 4, 5, n, n + 1, 2 * n, 3 * n]
            .into_iter()
            .filter(|&k| k >= 3 && count(k) < 256)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        for k in ks {
            // At the edge's own cycle the count is the edge's; a cycle before, not yet.
            let got = reads(&mut avr, TCNT2, &[5 * k - 1, 5 * k]);
            let wanted = [count(k - 1), count(k)].map(|c| c as u8);
            assert_eq!(got, wanted, "N = {n}, edge {k}");
        }
    }
}

// --- 3. The datasheet's formulas ---

#[test]
fn ctc_toggles_oc2a_at_tosc_over_2n_1_plus_ocr_at_the_oscillators_edges() {
    // f_OC2A = f_clkT2S / (2·N·(1 + OCR2A)) (§18.7.2) with the 32.768 kHz crystal: a
    // toggle every N·(1 + OCR2A) edges, each at its edge's own tick (not synchronized,
    // §18.9). The writes end before edge 1 (tick 489); OCR2A, TCCR2A and TCCR2B are all
    // latched at edge 2. The first count is at edge 3 (N = 1) or the tap N, and the
    // match of OCR2A ends its slot OCR2A timer clocks later.
    for (cs, n) in [(1u8, 1u64), (2, 8)] {
        for ocr in [0u8, 3, 100] {
            let mut avr = osc(
                &[
                    (ASSR, AS2),
                    (DDRB, 0x08),
                    (OCR2A, ocr),
                    (TCCR2A, 0x42), // COM2A0 (toggle), WGM21 (CTC)
                    (TCCR2B, cs),
                ],
                &[],
                P8MHZ,
            );
            let first_clock = if n == 1 { 3 } else { n };
            let first = first_clock + u64::from(ocr) * n;
            let period = n * (u64::from(ocr) + 1);
            let last = edge(P8MHZ, first + 3 * period);
            run_to(&mut avr, last / 2 + 1);
            let got = at_ticks(&avr.take_changes(), Pin::b(3));
            let mut wanted = vec![(12, Drive::Low)];
            for j in 0..4 {
                let level = if j % 2 == 0 { Drive::High } else { Drive::Low };
                wanted.push((edge(P8MHZ, first + j * period), level));
            }
            assert_eq!(got, wanted, "N = {n}, OCR2A = {ocr}");
        }
    }
}

#[test]
fn tov2_wakes_idle_every_256_n_periods_of_the_crystal() {
    // Overflow every 256·N edges: 256·N / 32768 s, 125 000·N ticks at 8 MHz. Asleep in
    // Idle, each TOV2 wakes it at the cycle the CPU sees the flag (the 3rd rising edge
    // after the TOSC1 edge), and the entry takes 8 cycles (4 to wake, §10.1).
    for (cs, n, first_edge) in [(1u8, 1u64, 258u64), (2, 8, 2048)] {
        // N = 1: counts from edge 3, the slot of 255 ends at edge 258. N = 8: the tap
        // 8 counts 0 → 1, the slot of 255 ends at the tap 256·8.
        let main = [
            &[ldi(16, AS2)][..],
            &sts(ASSR, 16),
            &[ldi(16, cs)],
            &sts(TCCR2B, 16),
            &[ldi(16, 1)],
            &sts(TIMSK2, 16),
            &[ldi(16, 1), out(SMCR_IO, 16), sei(), sleep(), rjmp(-2)],
        ]
        .concat();
        let mut avr = with_vectors(&main, &[(TIMER2_OVF, &[reti()])]);
        avr.set_timer_oscillator(P8MHZ);
        let mut entries = Vec::new();
        while entries.len() < 3 {
            if let Step::Interrupt(v) = avr.step().unwrap() {
                assert_eq!(v, TIMER2_OVF);
                entries.push(avr.ticks() / 2 - 8);
            }
        }
        let first = seen(edge(P8MHZ, first_edge));
        let wanted: Vec<u64> = (0..3).map(|j| first + j * 62_500 * n).collect();
        assert_eq!(entries, wanted, "N = {n}");
    }
}

// --- 4, 5. The write latches and the busy flags ---

#[test]
fn each_write_is_latched_at_the_second_edge_after_it_with_its_busy_flag_set_until_then() {
    // P = 30: edges at ticks 30k (cycles 15k). The writes end at ticks 6, 12 … 36. Each is
    // latched at the 2nd edge whose tick is after its end: those ending before tick 30
    // at edge 2 (cycle 30); OCR2B's ends at tick 30, on edge 1, which does not count, so
    // it and TCCR2B's (tick 36) are latched at edge 3 (cycle 45).
    let mut avr = osc(
        &[
            (ASSR, AS2),    // ends cycle 3
            (TCNT2, 7),     // 6
            (OCR2A, 9),     // 9
            (TCCR2A, 0x02), // 12
            (OCR2B, 11),    // 15
            (TCCR2B, 0x00), // 18
        ],
        &[],
        30.0,
    );
    let cycles = [3, 6, 9, 12, 15, 18, 29, 30, 44, 45];
    assert_eq!(
        reads(&mut avr.clone(), ASSR, &cycles),
        [
            AS2,
            AS2 | TCN2UB,
            AS2 | TCN2UB | OCR2AUB,
            AS2 | TCN2UB | OCR2AUB | TCR2AUB,
            AS2 | TCN2UB | OCR2AUB | TCR2AUB | OCR2BUB,
            AS2 | 0x1f,
            AS2 | 0x1f,
            AS2 | OCR2BUB | TCR2BUB,
            AS2 | OCR2BUB | TCR2BUB,
            AS2,
        ]
    );
    // TCNT2 reads the counter: the old value until the latch. OCR2x and TCCR2x read the
    // value written at once (§18.11.8: "the value in the temporary storage register").
    assert_eq!(reads(&mut avr.clone(), TCNT2, &[6, 29, 30]), [0, 0, 7]);
    assert_eq!(reads(&mut avr.clone(), OCR2A, &[6, 9, 30]), [0, 9, 9]);
    assert_eq!(reads(&mut avr.clone(), OCR2B, &[12, 15]), [0, 11]);
    assert_eq!(reads(&mut avr, TCCR2A, &[9, 12]), [0, 0x02]);
}

#[test]
fn a_waiting_tccr2b_reads_its_force_bits_as_0() {
    // FOC2A and FOC2B read 0 (§18.11.2), from the temporary register as from TCCR2B: the
    // write of 0xc1 ending at cycle 6 (latched at edge 2, cycle 30) reads 0x01 throughout.
    let mut avr = osc(&[(ASSR, AS2), (TCCR2B, 0xc1)], &[], 30.0);
    assert_eq!(reads(&mut avr, TCCR2B, &[6, 29, 30]), [0x01; 3]);
    // TCCR2A's reserved bits 3:2 read 0 the same way.
    let mut avr = osc(&[(ASSR, AS2), (TCCR2A, 0x0e)], &[], 30.0);
    assert_eq!(reads(&mut avr, TCCR2A, &[6, 29, 30]), [0x02; 3]);
}

#[test]
fn a_reserved_setting_latched_later_names_the_instruction_that_wrote_it() {
    // TCCR2B = WGM22 with WGM21:0 = 0 (mode 4, reserved, Table 18-8), written by the STS
    // at byte address 8 (ending at cycle 6), latched at edge 2 (cycle 20) while NOPs run.
    let mut avr = osc(&[(ASSR, AS2), (TCCR2B, 0x08)], &[], 20.0);
    match error_within(&mut avr, 40) {
        Some(AvrError::Reserved { address, .. }) => assert_eq!(address, 8),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_tcnt2_latch_overrides_that_edges_count_and_blocks_the_next_compare() {
    // P = 20, counting from edge 3 (TCNT2 = k − 2 after edge k), OCR2A = 50. TCNT2 = 50
    // is written ending at cycle 95 (tick 190): latched at edge 11 (cycle 110), where
    // the count would have made 9. The slot of 50 ends at edge 12 with its compare
    // blocked: no OCF2A, which the CPU would see at cycle 123. (OCF2B, of OCR2B = 0, was
    // set at edge 3.)
    let tail = [nops(83), store(TCNT2, 50)].concat();
    let mut avr = osc(&[(ASSR, AS2), (TCCR2B, 1), (OCR2A, 50)], &tail, 20.0);
    assert_eq!(
        reads(&mut avr.clone(), ASSR, &[92, 95, 109, 110]),
        [AS2, AS2 | TCN2UB, AS2 | TCN2UB, AS2]
    );
    assert_eq!(
        reads(&mut avr.clone(), TCNT2, &[109, 110, 119, 120]),
        [8, 50, 50, 51]
    );
    assert_eq!(reads(&mut avr, TIFR2, &[130]), [0b100]);
}

#[test]
fn a_write_while_its_busy_flag_is_set_is_an_error() {
    // The second TCNT2 write ends at cycle 9, before the first's latch at edge 2
    // (cycle 20): "the updated value might get corrupted" (§18.11.8).
    let mut avr = osc(&[(ASSR, AS2), (TCNT2, 1), (TCNT2, 2)], &[], 20.0);
    match error_within(&mut avr, 10) {
        Some(AvrError::Forbidden { what, .. }) => {
            assert!(what.contains("TCNT2") && what.contains("busy"), "{what}")
        }
        other => panic!("{other:?}"),
    }
    // Each register has its own temporary register: OCR2A while TCNT2 is busy runs.
    let mut avr = osc(&[(ASSR, AS2), (TCNT2, 1), (OCR2A, 2)], &[], 20.0);
    assert!(error_within(&mut avr, 100).is_none());
    // After the latch, TCNT2 may be written again.
    let tail = [nops(20), store(TCNT2, 2)].concat();
    let mut avr = osc(&[(ASSR, AS2), (TCNT2, 1)], &tail, 20.0);
    assert!(error_within(&mut avr.clone(), 100).is_none());
    assert_eq!(reads(&mut avr, TCNT2, &[60]), [2]);
}

// --- 6, 7, 14. The flags' synchronization ---

#[test]
fn the_cpu_sees_a_flag_at_the_third_rising_edge_after_its_tosc1_edge() {
    // P = 30 (edges at cycles 15k), TCNT2 = 254 and OCR2A = 1, latched at edge 2: the
    // count is 255 after edge 3, 0 after edge 4 (TOV2 set there, tick 120), the slot of
    // 0 ends at edge 5 (OCF2B, of OCR2B = 0, tick 150) and the slot of 1 at edge 6
    // (OCF2A, tick 180; Fig 18-10: the flag at the timer clock that ends the matching
    // slot). The CPU sees them at cycles 63, 78 and 93; TCNT2 has moved on by then ("the
    // timer is therefore advanced by at least one", §18.9).
    let mut avr = osc(
        &[(ASSR, AS2), (TCNT2, 254), (OCR2A, 1), (TCCR2B, 1)],
        &[],
        30.0,
    );
    assert_eq!(
        reads(&mut avr.clone(), TIFR2, &[60, 62, 63, 77, 78, 92, 93]),
        [0, 0, 1, 1, 0b101, 0b101, 0b111]
    );
    assert_eq!(reads(&mut avr, TCNT2, &[59, 60, 90]), [255, 0, 2]);
    // An edge that is not on a CPU edge: P = 488.28125, TCNT2 = 255, the overflow at
    // edge 3, tick 1465; the CPU edges after it are at ticks 1466, 1468, 1470.
    let mut avr = osc(&[(ASSR, AS2), (TCNT2, 255), (TCCR2B, 1)], &[], P8MHZ);
    assert_eq!(edge(P8MHZ, 3), 1465);
    assert_eq!(reads(&mut avr, TIFR2, &[733, 734, 735]), [0, 0, 1]);
}

#[test]
fn an_interrupt_is_entered_where_the_cpu_sees_its_flag() {
    // As above (P = 30), with TOIE2 and I set: the entry starts at cycle 63.
    let main = [
        &[ldi(16, AS2)][..],
        &sts(ASSR, 16),
        &[ldi(16, 254)],
        &sts(TCNT2, 16),
        &[ldi(16, 1)],
        &sts(TCCR2B, 16),
        &sts(TIMSK2, 16),
        &[sei()],
    ]
    .concat();
    let mut avr = with_vectors(&main, &[(TIMER2_OVF, &[reti()])]);
    avr.set_timer_oscillator(30.0);
    assert_eq!(next_interrupt(&mut avr, 200), (TIMER2_OVF, 63));
}

#[test]
fn a_flag_on_its_way_survives_a_clear_written_before_the_cpu_sees_it() {
    // As above (P = 30): TOV2 is set at tick 120 (cycle 60), seen at cycle 63. A TIFR2
    // write of 1 ending at cycle 61 finds nothing to clear; one ending at cycle 73
    // clears it at once.
    let tail = [nops(49), store(TIFR2, 1), nops(9), store(TIFR2, 1)].concat();
    let mut avr = osc(&[(ASSR, AS2), (TCNT2, 254), (TCCR2B, 1)], &tail, 30.0);
    assert_eq!(
        reads(&mut avr, TIFR2, &[58, 61, 62, 63, 70, 73]),
        [0, 0, 0, 1, 1, 0]
    );
}

#[test]
fn a_flag_the_cpu_sees_inside_a_clearing_store_is_cleared() {
    // As above (P = 30): TOV2 is seen at cycle 63, inside the STS from 62 to 64 that
    // writes TIFR2 = 1 at its end: the flag is there by then, and is cleared, as a
    // synchronous timer's flag set inside the instruction is.
    let tail = [nops(52), store(TIFR2, 1)].concat();
    let mut avr = osc(&[(ASSR, AS2), (TCNT2, 254), (TCCR2B, 1)], &tail, 30.0);
    assert_eq!(reads(&mut avr, TIFR2, &[64, 70]), [0, 0]);
}

// --- 8. PSRASY ---

#[test]
fn psrasy_waits_for_the_next_edge_to_reset_the_prescaler() {
    // P = 20, N = 8: the taps at 8, 16 … from the AS2 write's restart; TCNT2 = 1 after
    // edge 8 (cycle 80). PSRASY written ending at cycle 125 (tick 250) "will remain one
    // until the prescaler has been reset" (§18.11.9): at edge 13 (cycle 130), from
    // which the taps are at 21, 29 …: the count 2 comes at cycle 210, not at 160.
    let tail = [nops(116), store(GTCCR, 0x02)].concat();
    let mut avr = osc(&[(ASSR, AS2), (TCCR2B, 2)], &tail, 20.0);
    assert_eq!(
        reads(&mut avr.clone(), GTCCR, &[122, 125, 129, 130]),
        [0, 0x02, 0x02, 0]
    );
    assert_eq!(
        reads(&mut avr, TCNT2, &[79, 80, 160, 209, 210]),
        [0, 1, 1, 1, 2]
    );
}

#[test]
fn tsm_keeps_a_psrasy_on_its_way() {
    // PSRASY written ending at cycle 6, then TSM | PSRASY at cycle 9, both before edge 1
    // (cycle 10): "The bit will not be cleared by hardware if the TSM bit is set"
    // (§18.11.9), so GTCCR keeps reading TSM | PSRASY after the edge.
    let mut avr = osc(&[(ASSR, AS2), (GTCCR, 0x02), (GTCCR, 0x82)], &[], 20.0);
    assert_eq!(reads(&mut avr, GTCCR, &[9, 10, 30]), [0x82; 3]);
}

// --- 9. Changing AS2 ---

#[test]
fn changing_as2_keeps_the_registers_and_the_count_and_restarts_the_prescaler() {
    // Synchronous at N = 1 from the write ending at cycle 3 (TCNT2 = c − 3 at cycle c),
    // OCR2A = 77 (cycle 6). AS2 ends at cycle 9 (tick 18) with TCNT2 = 6: from there it
    // counts the oscillator's edges (P = 20: cycles 10, 20 …), from 6. The clock ran:
    // a warning (§18.9: the registers "might be corrupted"), at the write's first tick.
    let mut avr = osc(&[(TCCR2B, 1), (OCR2A, 77), (ASSR, AS2)], &[], 20.0);
    assert_eq!(
        reads(&mut avr.clone(), TCNT2, &[6, 9, 10, 19, 20]),
        [3, 6, 7, 7, 8]
    );
    assert_eq!(reads(&mut avr, OCR2A, &[9]), [77]);
    let warnings = avr.take_warnings();
    assert!(
        matches!(warnings[..], [Warning::As2Changed { ticks: 14 }]),
        "{warnings:?}"
    );
    assert!(warnings[0].to_string().contains("AS2"), "{}", warnings[0]);
}

#[test]
fn the_datasheets_safe_procedure_gives_no_warning() {
    // §18.9: interrupts off, AS2, then the registers, then wait for the busy flags.
    let tail = [nops(30), store(TIFR2, 7), store(TIMSK2, 1)].concat();
    let mut avr = osc(
        &[
            (ASSR, AS2),
            (TCNT2, 0),
            (OCR2A, 9),
            (TCCR2A, 0),
            (TCCR2B, 5),
        ],
        &tail,
        20.0,
    );
    run_to(&mut avr, 200);
    assert!(avr.take_warnings().is_empty());
}

#[test]
fn clearing_as2_completes_a_pending_write_and_counts_the_io_clock_again() {
    // TCNT2 = 100 written ending at cycle 6 (latched at edge 2, cycle 20), then AS2
    // cleared at cycle 9: the write completes at the change, with a warning (a busy
    // flag set). TCCR2B = 1 at cycle 12, synchronous: TCNT2 = 100 + c − 12.
    let mut avr = osc(
        &[(ASSR, AS2), (TCNT2, 100), (ASSR, 0), (TCCR2B, 1)],
        &[],
        20.0,
    );
    assert_eq!(reads(&mut avr.clone(), ASSR, &[6, 9]), [AS2 | TCN2UB, 0]);
    assert_eq!(reads(&mut avr, TCNT2, &[9, 12, 20]), [100, 100, 108]);
    assert!(matches!(
        avr.take_warnings()[..],
        [Warning::As2Changed { ticks: 14 }]
    ));
}

#[test]
fn as2_changed_again_and_again_warns_once() {
    let mut avr = osc(
        &[(TCCR2B, 1), (ASSR, AS2), (ASSR, 0), (ASSR, AS2)],
        &[],
        20.0,
    );
    run_to(&mut avr, 30);
    assert_eq!(avr.take_warnings().len(), 1);
}

#[test]
fn setting_as2_restarts_the_prescaler_on_the_new_clock() {
    // Synchronous at N = 8 from cycle 3: counts at the taps 8, 16, 24 and 32 (TCNT2 = 4).
    // AS2 ends at cycle 33 (tick 66), after the oscillator's edge 3 (P = 20): the
    // prescaler restarts there, so its taps are the edges 11 and 19 (cycles 110 and 190),
    // not 8 and 16.
    let tail = [nops(27), store(ASSR, AS2)].concat();
    let mut avr = osc(&[(TCCR2B, 2)], &tail, 20.0);
    assert_eq!(
        reads(&mut avr, TCNT2, &[33, 80, 109, 110, 189, 190]),
        [4, 4, 4, 5, 5, 6]
    );
}

// --- 10. EXCLK ---

/// Rising edges on TOSC1 (PB6) at `rises`, each high for `high` ticks.
fn tosc1(avr: &mut Avr, rises: &[u64], high: u64) {
    for &t in rises {
        avr.set_input(Pin::b(6), true, t);
        avr.set_input(Pin::b(6), false, t + high);
    }
}

#[test]
fn with_exclk_it_counts_the_rising_edges_on_tosc1_at_their_ticks() {
    // AS2 and EXCLK at cycle 3, TCCR2B = 1 ending at tick 12: latched at the 2nd rising
    // edge after it (tick 50). It counts the edges after: 70, 91 (an odd tick), 110 …
    let mut avr = chip(&[(ASSR, AS2 | EXCLK), (TCCR2B, 1)], &[]);
    avr.set_timer_oscillator(20.0);
    tosc1(&mut avr, &[30, 50, 70, 91, 110, 130], 8);
    assert_eq!(
        reads(&mut avr, TCNT2, &[34, 35, 45, 46, 54, 55, 65]),
        [0, 1, 1, 2, 2, 3, 4]
    );
}

#[test]
fn with_exclk_the_prescaler_divides_the_edges() {
    // N = 8 from the AS2 write's restart (no edge before it): TCNT2 = 1 after the 8th
    // rising edge, 2 after the 16th.
    let mut avr = chip(&[(ASSR, AS2 | EXCLK), (TCCR2B, 2)], &[]);
    avr.set_timer_oscillator(20.0);
    let rises: Vec<u64> = (1..=20).map(|k| 20 * k).collect();
    tosc1(&mut avr, &rises, 8);
    assert_eq!(reads(&mut avr, TCNT2, &[79, 80, 159, 160]), [0, 1, 1, 2]);
}

#[test]
fn exclk_edges_closer_than_four_cpu_cycles_are_an_error() {
    // "The CPU main clock frequency must be more than four times the Oscillator
    // frequency" (§18.9), strictly, as for the crystal: 5 cycles (10 ticks) apart run; 4
    // (8 ticks) and 3 (6 ticks) do not.
    let mut avr = osc(&[(ASSR, AS2 | EXCLK)], &[], 20.0);
    tosc1(&mut avr, &[40, 50, 60], 4);
    assert!(error_within(&mut avr, 60).is_none());
    for (gap, high) in [(8, 4), (6, 3)] {
        let mut avr = osc(&[(ASSR, AS2 | EXCLK)], &[], 20.0);
        tosc1(&mut avr, &[40, 40 + gap], high);
        match error_within(&mut avr, 60) {
            Some(AvrError::Forbidden { what, .. }) => {
                assert!(what.contains("not more than four"), "{what}")
            }
            other => panic!("{gap} ticks apart: {other:?}"),
        }
    }
}

#[test]
fn with_exclk_a_timer2_read_on_a_tosc1_edge_shows_what_that_edge_does() {
    // OC2A toggling at every timer clock (CTC, OCR2A = 0), the program reading TCNT2 in a
    // loop (LDS + RJMP, 4 cycles: LDS from tick 30 + 8m), TOSC1 rising every 16 ticks on
    // an LDS's first tick. The writes are latched at the rise at 54; from the rise at 70
    // on, each rise toggles OC2A at its tick, though the LDS reads TOSC1 itself there.
    let [a, b] = lds(0, TCNT2);
    let mut avr = osc(
        &[
            (DDRB, 0x08),
            (ASSR, AS2 | EXCLK),
            (OCR2A, 0),
            (TCCR2A, 0x42),
            (TCCR2B, 1),
        ],
        &[a, b, rjmp(-3)],
        20.0,
    );
    let rises: Vec<u64> = (0..12).map(|j| 38 + 16 * j).collect();
    tosc1(&mut avr, &rises, 8);
    run_to(&mut avr, 120);
    let toggles = at_ticks(&avr.take_changes(), Pin::b(3));
    // The rises at 70 to 214, the last.
    let wanted: Vec<(u64, Drive)> = (0..10)
        .map(|j| {
            let level = if j % 2 == 0 { Drive::High } else { Drive::Low };
            (70 + 16 * j, level)
        })
        .collect();
    assert_eq!(toggles[1..], wanted[..], "{toggles:?}");
}

#[test]
fn with_exclk_tosc1s_edges_before_as2_do_not_count() {
    // EXCLK alone at cycle 3, then AS2 | EXCLK in an STS from tick 8 to 12. A pulse on
    // TOSC1 inside that STS comes before Timer2 reads TOSC1: it is no edge, so a rise
    // 6 ticks after it is the first, not one less than four cycles after another.
    for r in 7..=11 {
        let mut avr = osc(&[(ASSR, EXCLK), (ASSR, AS2 | EXCLK)], &[], 20.0);
        tosc1(&mut avr, &[r], 1);
        tosc1(&mut avr, &[r + 6], 4);
        assert!(error_within(&mut avr, 40).is_none(), "a pulse at {r}");
    }
}

// --- 11. PB6 and PB7 ---

#[test]
fn with_as2_pb6_and_pb7_leave_the_port() {
    // PB6 and PB7 outputs, high, then AS2 (ending at tick 18): they float and DDRB,
    // PORTB and PINB read 0 in their bits (Table 14-4, §14.3.1); writes to them are lost.
    let tail = [store(DDRB, 0xff), store(PORTB, 0xff)].concat();
    let mut avr = osc(&[(DDRB, 0xc0), (PORTB, 0xc0), (ASSR, AS2)], &tail, 20.0);
    run_to(&mut avr, 30);
    let changes = avr.take_changes();
    for pin in [Pin::b(6), Pin::b(7)] {
        assert_eq!(
            at_ticks(&changes, pin),
            [
                (6, Drive::Low),
                (12, Drive::High),
                (18, Drive::Input { pull_up: false })
            ],
            "{pin}"
        );
    }
    assert_eq!(avr.data(DDRB), 0x3f);
    assert_eq!(avr.data(PORTB), 0x3f);
    assert_eq!(avr.data(PINB) & 0xc0, 0);
}

#[test]
fn the_pins_read_0_from_the_first_sample_after_as2_and_pcint_sees_it() {
    // PB6 driven high from outside, PCINT6 enabled. AS2 ends at cycle 9: the IN at cycle
    // 9 samples PINB at the falling edge before (tick 17) and reads PB6 high; the IN at
    // cycle 10 reads it low. The pin change interrupt logic sees the fall too.
    let tail = [in_(20, PINB_IO), in_(21, PINB_IO)];
    let mut avr = osc(&[(PCICR, 1), (PCMSK0, 0x40), (ASSR, AS2)], &tail, 20.0);
    avr.set_input(Pin::b(6), true, 0);
    assert_eq!(reads(&mut avr, PCIFR, &[9]), [0]);
    run_to(&mut avr, 20);
    assert_eq!(avr.register(20) & 0x40, 0x40);
    assert_eq!(avr.register(21) & 0x40, 0);
    assert_eq!(avr.data(PCIFR) & 1, 1);
}

#[test]
fn clearing_as2_gives_the_pins_back_as_inputs() {
    // DDRB/PORTB bits 6 and 7 were cleared at the take; after AS2 = 0 they are inputs
    // without pull-ups that read their level again and take writes.
    let tail = [store(DDRB, 0x40)].concat();
    let mut avr = osc(&[(PORTB, 0xc0), (ASSR, AS2), (ASSR, 0)], &tail, 20.0);
    avr.set_input(Pin::b(7), true, 0);
    run_to(&mut avr, 30);
    assert_eq!(avr.data(PORTB), 0x00);
    assert_eq!(avr.data(DDRB), 0x40);
    assert_eq!(avr.data(PINB) & 0x80, 0x80);
}

// --- 12. Four times faster ---

#[test]
fn the_cpu_clock_must_stay_more_than_four_times_the_oscillators() {
    // P = 20 ticks: a cycle of 4 ticks (divided by 2) is more than four times faster; one
    // of 8 ticks (by 4) is not.
    let runs = |writes: &[(u16, u8)]| {
        let mut avr = osc(writes, &[], 20.0);
        error_within(&mut avr, 40)
    };
    assert!(runs(&[(ASSR, AS2), (CLKPR, 0x80), (CLKPR, 0x01)]).is_none());
    for writes in [
        &[(ASSR, AS2), (CLKPR, 0x80), (CLKPR, 0x02)][..],
        &[(CLKPR, 0x80), (CLKPR, 0x02), (ASSR, AS2)],
    ] {
        match runs(writes) {
            Some(AvrError::Forbidden { what, .. }) => assert!(what.contains("four"), "{what}"),
            other => panic!("{writes:?}: {other:?}"),
        }
    }
    // With EXCLK, TOSC1's edges clock Timer2, not the oscillator: a period of 8 ticks
    // (four cycles) does not stop AS2.
    let mut avr = osc(&[(ASSR, AS2 | EXCLK)], &[], 8.0);
    assert!(error_within(&mut avr, 40).is_none());
    let mut avr = osc(&[(ASSR, AS2)], &[], 8.0);
    assert!(matches!(
        error_within(&mut avr, 40),
        Some(AvrError::Forbidden { .. })
    ));
}

// --- 13. Asleep ---

#[test]
fn asleep_with_an_asynchronous_timer_nothing_sees_no_time_is_lost() {
    // Timer2 counts asynchronously but wakes nothing and drives no pin: the step reports
    // that it sleeps, rather than waiting for ever.
    let tail = [ldi(16, 1), out(SMCR_IO, 16), sleep()];
    let mut avr = osc(&[(ASSR, AS2), (TCCR2B, 1)], &tail, 20.0);
    let mut asleep = false;
    for _ in 0..20 {
        if avr.step().unwrap() == Step::Asleep {
            asleep = true;
            break;
        }
    }
    assert!(asleep);
}

#[test]
fn asleep_with_exclk_a_write_on_its_way_is_waited_for() {
    // AS2 | EXCLK and TOIE2, then TCCR2B = 1 and SLEEP (Idle) before its latch: Timer2 is
    // stopped until the latch, then counts TOSC1's rises (every 20 ticks), and its
    // overflow wakes the CPU. Waiting stops at the latch, though nothing counts before.
    let main = [
        &[ldi(16, AS2 | EXCLK)][..],
        &sts(ASSR, 16),
        &[ldi(16, 1)],
        &sts(TIMSK2, 16),
        &sts(TCCR2B, 16),
        &[out(SMCR_IO, 16), sei(), sleep(), rjmp(-2)],
    ]
    .concat();
    let mut avr = with_vectors(&main, &[(TIMER2_OVF, &[reti()])]);
    avr.set_timer_oscillator(20.0);
    let rises: Vec<u64> = (1..=300).map(|k| 20 * k).collect();
    tosc1(&mut avr, &rises, 8);
    for _ in 0..40 {
        match avr.step().unwrap() {
            Step::Interrupt(v) => {
                assert_eq!(v, TIMER2_OVF);
                return;
            }
            Step::Asleep => panic!("asleep for ever from tick {}", avr.ticks()),
            _ => {}
        }
    }
    panic!("no interrupt");
}
