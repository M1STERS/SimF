//! The watchdog on its own (DS40002061B §11.8, §11.9.2): its 128 kHz oscillator (answer 4
//! of the 7g2a plan), Table 11-2's periods, the three modes of Table 11-1, the timed
//! sequence for clearing WDE and changing WDP, WDR, WDRF forcing WDE, and the rulings
//! where the datasheet is silent (C7–C14).
//!
//! The chip runs undivided at 16 MHz: an oscillator cycle is 250 ticks, 125 CPU cycles,
//! so 2K cycles (16 ms) are 256 000 CPU cycles. A time-out comes exactly N oscillator
//! cycles after the count's restart (answer 7), and the CPU sees it at the next rising
//! edge. Asleep in Idle, an interrupt is entered there: four cycles to wake, four to
//! enter, so the entry ends eight cycles after the time-out.

mod common;

use common::*;
use simf_avr::{Avr, AvrError, Step};

const WDTCSR: u16 = 0x60;
const MCUSR: u16 = 0x54;
const MCUSR_IO: u8 = 0x34;
const SMCR_IO: u8 = 0x33;
const CLKPR: u16 = 0x61;

// WDTCSR's bits.
const WDIF: u8 = 0x80;
const WDIE: u8 = 0x40;
const WDP3: u8 = 0x20;
const WDCE: u8 = 0x10;
const WDE: u8 = 0x08;

/// MCUSR's WDRF and PORF.
const WDRF: u8 = 0x08;
const PORF: u8 = 0x01;

/// The watchdog's vector: Table 12-6's No. 7, at word 0x000C.
const WDT: usize = 0x0c / 2;

/// CPU cycles in 2K oscillator cycles at 16 MHz.
const P2K: u64 = 256_000;

/// `ldi r16, value` + `sts address, r16`: three words, three cycles.
fn store(address: u16, value: u8) -> [u16; 3] {
    let [a, b] = sts(address, 16);
    [ldi(16, value), a, b]
}

/// Steps until an interrupt is entered or the watchdog resets the core: the step, and
/// the cycle it ended at.
fn next_event(avr: &mut Avr, limit: usize) -> (Step, u64) {
    for _ in 0..limit {
        match avr.step().unwrap() {
            Step::Instruction => {}
            Step::Asleep => panic!("asleep with nothing to wake it, at {}", avr.ticks()),
            step => return (step, avr.ticks() / 2),
        }
    }
    panic!("nothing in {limit} steps");
}

/// From word 0x40: SMCR's SE (cycles 0–2), then `setup` (stores), SEI, then SLEEP in a
/// loop; the watchdog's handler is RETI.
fn sleeper(setup: &[[u16; 3]]) -> Avr {
    let mut main = vec![ldi(16, 1), out(SMCR_IO, 16)];
    for s in setup {
        main.extend(s);
    }
    main.extend([sei(), sleep(), rjmp(-2)]);
    with_vectors(&main, &[(WDT, &[reti()])])
}

#[test]
fn interrupt_mode_times_out_every_16_ms_and_wakes_idle() {
    // WDIE by STS ending at 5: the watchdog starts there (tick 10); SEI (6), SLEEP (7).
    let mut avr = sleeper(&[store(WDTCSR, WDIE)]);
    let (step, end) = next_event(&mut avr, 20);
    assert_eq!(step, Step::Interrupt(WDT));
    assert_eq!(end, 5 + P2K + 8);
    // Interrupt mode: entering the vector clears WDIF and keeps WDIE.
    assert_eq!(avr.data(WDTCSR), WDIE);
    // Periodic: the next one 16 ms after the first time-out.
    let (step, end) = next_event(&mut avr, 20);
    assert_eq!(step, Step::Interrupt(WDT));
    assert_eq!(end, 5 + 2 * P2K + 8);
}

#[test]
fn the_periods_are_table_11_2s_at_128_khz() {
    // The timed sequence: WDCE and WDE (to 5, which starts the watchdog in reset mode),
    // then within four cycles WDIE and the period (to 8). The count runs from 5.
    for (wdp, cycles) in [
        (0b0000, P2K),
        (0b0001, 2 * P2K),
        (0b0101, 32 * P2K),
        (WDP3 | 0b001, 512 * P2K), // 1024K cycles: 8.192 s
    ] {
        let mut avr = sleeper(&[store(WDTCSR, WDCE | WDE), store(WDTCSR, WDIE | wdp)]);
        let (step, end) = next_event(&mut avr, 30);
        assert_eq!(step, Step::Interrupt(WDT), "WDP {wdp:#04x}");
        assert_eq!(end, 5 + cycles + 8, "WDP {wdp:#04x}");
    }
}

#[test]
fn reset_mode_resets_the_core_and_wdrf_keeps_it_on() {
    // WDE alone needs no sequence: the watchdog starts at 5 in reset mode; asleep with I
    // clear, only the reset comes. The core restarts one cycle after the time-out, with
    // WDRF set and WDE forced on: 16 ms later it resets again.
    let mut words = vec![nop(); 0x40];
    words.extend([ldi(16, 1), out(SMCR_IO, 16)]);
    words.extend(store(WDTCSR, WDE));
    words.push(sleep());
    let mut avr = avr(&words);
    avr.set_pc(0x40);
    let (step, end) = next_event(&mut avr, 20);
    assert_eq!(step, Step::Reset);
    // The time-out at 5 + 2K; the program starts again a cycle later, from address 0.
    assert_eq!(end, 5 + P2K + 1);
    assert_eq!(avr.pc(), 0);
    assert_eq!(avr.data(MCUSR), WDRF | PORF);
    assert_eq!(avr.data(WDTCSR), WDE);
    // From 0: 64 NOPs, then the same main again (its WDE write changes nothing): the
    // count runs from the program's start.
    let start = end;
    let (step, end) = next_event(&mut avr, 200);
    assert_eq!(step, Step::Reset);
    assert_eq!(end, start + P2K + 1);
}

#[test]
fn interrupt_then_reset_mode_interrupts_once_then_resets() {
    // WDE and WDIE (no sequence needed to set them): the first time-out interrupts and
    // its vector clears WDIE (and WDIF): the next one resets.
    let mut avr = sleeper(&[store(WDTCSR, WDE | WDIE)]);
    let (step, end) = next_event(&mut avr, 20);
    assert_eq!(step, Step::Interrupt(WDT));
    assert_eq!(end, 5 + P2K + 8);
    assert_eq!(avr.data(WDTCSR), WDE);
    let (step, end) = next_event(&mut avr, 20);
    assert_eq!(step, Step::Reset);
    assert_eq!(end, 5 + 2 * P2K + 1);
}

#[test]
fn interrupt_then_reset_mode_resets_if_its_interrupt_was_not_taken() {
    // I clear: the first time-out sets WDIF; the next, with WDIF still set, resets (C14).
    let mut words = vec![nop(); 0x40];
    words.extend([ldi(16, 1), out(SMCR_IO, 16)]);
    words.extend(store(WDTCSR, WDE | WDIE));
    words.push(sleep());
    let mut avr = avr(&words);
    avr.set_pc(0x40);
    let (step, end) = next_event(&mut avr, 20);
    assert_eq!(step, Step::Reset);
    assert_eq!(end, 5 + 2 * P2K + 1);
}

/// `head` from word 0, then NOPs up to word 15 000 and an RJMP back to them (an
/// instruction starts at every cycle but one per turn; the flash's 16K words hold it
/// all), then `tail`, which only `set_pc` reaches: its word address is the second value.
fn sled(head: &[u16], tail: &[u16]) -> (Avr, u16) {
    let mut words = head.to_vec();
    let nops = 15_000 - head.len();
    words.extend(vec![nop(); nops]);
    words.push(rjmp(-(nops as i16) - 1));
    let at = words.len() as u16;
    words.extend(tail);
    words.extend([nop(); 4]);
    (common::avr(&words), at)
}

/// Runs until an instruction starts at cycle `cycle`, which one must.
fn run_to(avr: &mut Avr, cycle: u64) {
    common::timing::run_to(avr, cycle);
    assert_eq!(
        avr.ticks(),
        2 * cycle,
        "no instruction starts at cycle {cycle}"
    );
}

#[test]
fn interrupt_mode_with_i_clear_sets_wdif_at_the_time_out_and_writing_1_clears_it() {
    // WDIE from 3; WDIF reads 1 from the edge of the time-out, 2K later. WDR then leaves
    // it; a store with WDIF set clears it.
    let mut tail = vec![wdr()];
    tail.extend(store(WDTCSR, WDIF | WDIE));
    let (mut avr, at) = sled(&store(WDTCSR, WDIE), &tail);
    run_to(&mut avr, 3 + P2K - 1);
    assert_eq!(avr.data(WDTCSR), WDIE);
    run_to(&mut avr, 3 + P2K);
    assert_eq!(avr.data(WDTCSR), WDIF | WDIE);
    avr.set_pc(at);
    avr.step().unwrap();
    assert_eq!(avr.data(WDTCSR), WDIF | WDIE, "WDR leaves WDIF");
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(avr.data(WDTCSR), WDIE, "WDIF cleared by writing 1");
}

#[test]
fn a_wdp_change_without_the_sequence_is_ignored_and_wde_cannot_be_cleared() {
    // WDIE with WDP 001 in one store: WDIE is taken, WDP is not (the period stays 2K).
    let mut avr = sleeper(&[store(WDTCSR, WDIE | 0b001)]);
    assert_eq!(
        next_event(&mut avr, 20),
        (Step::Interrupt(WDT), 5 + P2K + 8)
    );
    // WDE set, then a store of 0 without the sequence: WDE stays.
    let mut words = store(WDTCSR, WDE).to_vec();
    words.extend(store(WDTCSR, 0));
    words.push(nop());
    let mut avr = common::avr(&words);
    for _ in 0..4 {
        avr.step().unwrap();
    }
    assert_eq!(avr.data(WDTCSR), WDE);
}

#[test]
fn wdce_reads_1_for_four_cycles_and_the_second_store_must_end_within_them() {
    // WDCE and WDE by STS ending at 3: WDCE reads 1 at cycles 3 to 6.
    let mut avr = common::timing::chip(&[(WDTCSR, WDCE | WDE)], &[]);
    let reads = common::timing::reads(&mut avr, WDTCSR, &[3, 6, 7]);
    assert_eq!(reads, [WDCE | WDE, WDCE | WDE, WDE]);

    // The second store ending at 7 (= 3 + 4) clears WDE and sets the period.
    let mut words = store(WDTCSR, WDCE | WDE).to_vec();
    words.push(nop());
    words.extend(store(WDTCSR, 0b0011));
    words.extend([nop(); 4]);
    let mut avr = common::avr(&words);
    run_to(&mut avr, 8);
    assert_eq!(avr.data(WDTCSR), 0b0011);

    // Ending at 8: too late; WDE stays and the period too.
    let mut words = store(WDTCSR, WDCE | WDE).to_vec();
    words.extend([nop(), nop()]);
    words.extend(store(WDTCSR, 0b0011));
    words.extend([nop(); 4]);
    let mut avr = common::avr(&words);
    run_to(&mut avr, 9);
    assert_eq!(avr.data(WDTCSR), WDE);
}

#[test]
fn a_reserved_period_is_an_error() {
    // WDP 1010 in the window (Table 11-2: reserved).
    let mut words = store(WDTCSR, WDCE | WDE).to_vec();
    words.extend(store(WDTCSR, WDE | WDP3 | 0b010));
    let mut avr = common::avr(&words);
    avr.step().unwrap();
    avr.step().unwrap();
    avr.step().unwrap();
    match avr.step() {
        Err(AvrError::Reserved { what, .. }) => {
            assert!(
                what.contains("WDP") && what.contains("Table 11-2"),
                "{what}"
            )
        }
        r => panic!("{r:?}"),
    }
}

#[test]
fn a_wdp_change_keeps_the_count_and_a_shorter_period_times_out_at_once() {
    // Interrupt mode at 256K cycles (2.048 s) from 8; a loop of 4-cycle turns runs past
    // 2K cycles (16 ms); then the sequence sets 2K: the count is past it, so the
    // time-out is at the second store's end, and the interrupt is entered there.
    let mut main = vec![sei()];
    main.extend(store(WDTCSR, WDCE | WDE)); // to 4
    main.extend(store(WDTCSR, WDIE | 0b0111)); // to 7: the count from 4
    // 64 500 turns of SBIW + BRNE: 4 cycles each, the last BRNE 1 cycle short.
    main.extend([ldi(24, 0xf4), ldi(25, 0xfb), sbiw(24, 1), brne(-2)]);
    main.extend(store(WDTCSR, WDCE | WDE));
    main.extend(store(WDTCSR, WDIE));
    main.push(rjmp(-1));
    let mut avr = with_vectors(&main, &[(WDT, &[reti()])]);
    // LDIs at 7 and 8, the loop from 9 to 9 + 4·64 500 − 1 = 258 008; the stores to
    // 258 011 and 258 014.
    let (step, end) = common::timing::next_interrupt(&mut avr, 300_000);
    assert_eq!(step, WDT);
    assert_eq!(end, 258_014);
    // The count runs on from that time-out, not from the one the shorter period passed
    // (4 + 2K): the next is 2K later, entered at the end of the RJMP it falls in.
    let (step, end) = common::timing::next_interrupt(&mut avr, 300_000);
    assert_eq!(step, WDT);
    assert!((258_014 + P2K..=258_015 + P2K).contains(&end), "{end}");
}

#[test]
fn a_time_out_inside_a_store_comes_before_it() {
    // Interrupt mode from 3, I clear: the time-out at 3 + 2K falls inside an STS (from
    // 3 + 2K − 1 to 3 + 2K + 1) that writes WDIF: the time-out sets WDIF first, and the
    // store clears it.
    let (mut avr, at) = sled(&store(WDTCSR, WDIE), &store(WDTCSR, WDIF | WDIE));
    run_to(&mut avr, 3 + P2K - 2);
    avr.set_pc(at);
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(avr.ticks(), 2 * (3 + P2K + 1));
    assert_eq!(avr.data(WDTCSR), WDIE);
}

#[test]
fn a_reset_time_out_at_the_end_of_a_store_resets_whatever_the_store_does() {
    // Reset mode from 3: the time-out at 3 + 2K. It comes before a store ending there,
    // so the chip resets at that store's end (the program starting again a cycle later)
    // whatever the store does to the watchdog: a WDR (1 cycle) ...
    let (mut avr, at) = sled(&store(WDTCSR, WDE), &[wdr()]);
    run_to(&mut avr, 3 + P2K - 1);
    avr.set_pc(at);
    assert_eq!(next_event(&mut avr, 5), (Step::Reset, 3 + P2K + 1));
    // ... or the sequence that stops it (its second STS ending at 3 + 2K), then SLEEP.
    let mut tail = store(WDTCSR, WDCE | WDE).to_vec();
    tail.extend(store(WDTCSR, 0));
    tail.extend([ldi(16, 1), out(SMCR_IO, 16), sleep()]);
    let (mut avr, at) = sled(&store(WDTCSR, WDE), &tail);
    run_to(&mut avr, 3 + P2K - 6);
    avr.set_pc(at);
    assert_eq!(next_event(&mut avr, 10), (Step::Reset, 3 + P2K + 1));
}

#[test]
fn a_wdce_store_without_wde_does_nothing_and_another_in_the_window_does_not_extend_it() {
    // WDCE alone (ending at 3): WDE is not set and no window opens.
    let mut avr = common::timing::chip(&[(WDTCSR, WDCE)], &[]);
    assert_eq!(common::timing::reads(&mut avr, WDTCSR, &[3]), [0]);
    // WDCE and WDE ending at 3 (the window to 7), again at 6: the window still closes at
    // 7, so the store ending at 9 is too late: WDE stays, and the period too.
    let mut avr = common::timing::chip(
        &[(WDTCSR, WDCE | WDE), (WDTCSR, WDCE | WDE), (WDTCSR, 0b0011)],
        &[],
    );
    assert_eq!(common::timing::reads(&mut avr, WDTCSR, &[9]), [WDE]);
}

#[test]
fn wdif_without_wdie_requests_nothing() {
    // Interrupt mode from 3, I clear: WDIF is set at the time-out. A store of 0 then stops
    // the watchdog and leaves WDIF (only a 1 clears it); with I set, no interrupt comes.
    let mut tail = store(WDTCSR, 0).to_vec();
    tail.extend([sei(), nop(), nop(), nop(), nop()]);
    let (mut avr, at) = sled(&store(WDTCSR, WDIE), &tail);
    run_to(&mut avr, 3 + P2K);
    avr.set_pc(at);
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(avr.data(WDTCSR), WDIF);
    for _ in 0..5 {
        assert_eq!(avr.step().unwrap(), Step::Instruction);
    }
}

#[test]
fn asleep_with_i_clear_the_interrupt_modes_time_outs_wake_nothing() {
    // Interrupt mode, I clear, asleep in Idle: each time-out only sets WDIF, which
    // nothing sees: on its own the processor has nothing to do.
    let mut words = vec![ldi(16, 1), out(SMCR_IO, 16)];
    words.extend(store(WDTCSR, WDIE));
    words.push(sleep());
    let mut avr = common::avr(&words);
    for _ in 0..5 {
        assert_eq!(avr.step().unwrap(), Step::Instruction);
    }
    let asleep = avr.ticks();
    assert_eq!(avr.step().unwrap(), Step::Asleep);
    assert_eq!(avr.step().unwrap(), Step::Asleep);
    assert_eq!(avr.ticks(), asleep);
}

#[test]
fn wdrf_set_by_the_program_turns_the_watchdog_on_and_wde_stays_when_it_is_cleared() {
    // MCUSR is a plain register: a store of WDRF (ending at 3) forces WDE on, and the
    // count starts there. The sequence's second store, of 0 (ending at 9), keeps WDE
    // (WDRF is set), and clearing WDRF (at 12) leaves it: the reset comes 2K after 3.
    let mut words = store(MCUSR, WDRF).to_vec();
    words.extend(store(WDTCSR, WDCE | WDE));
    words.extend(store(WDTCSR, 0));
    words.extend(store(MCUSR, 0));
    words.extend(lds(17, WDTCSR));
    words.extend([ldi(16, 1), out(SMCR_IO, 16), sleep()]);
    let mut avr = common::avr(&words);
    for _ in 0..9 {
        avr.step().unwrap();
    }
    assert_eq!(avr.register(17), WDE);
    assert_eq!(next_event(&mut avr, 20), (Step::Reset, 3 + P2K + 1));
}

#[test]
fn after_a_watchdog_reset_clearing_wdrf_leaves_wde_set() {
    // The watchdog reset sets WDRF, which sets WDE: clearing WDRF first, from the
    // program's start, leaves WDE, and the count goes on from that start.
    let mut words = store(MCUSR, 0).to_vec();
    words.extend(lds(17, WDTCSR));
    words.extend([ldi(16, 1), out(SMCR_IO, 16), sleep()]);
    words.resize(0x40, nop());
    words.extend([ldi(16, 1), out(SMCR_IO, 16)]);
    words.extend(store(WDTCSR, WDE));
    words.push(sleep());
    let mut avr = common::avr(&words);
    avr.set_pc(0x40);
    let (step, start) = next_event(&mut avr, 20);
    assert_eq!((step, start), (Step::Reset, 5 + P2K + 1));
    for _ in 0..3 {
        avr.step().unwrap();
    }
    assert_eq!(avr.data(MCUSR), 0);
    assert_eq!(avr.register(17), WDE);
    assert_eq!(next_event(&mut avr, 20), (Step::Reset, start + P2K + 1));
}

#[test]
fn at_11_0592_mhz_the_period_rounds_up_and_the_count_runs_from_the_time_out() {
    // 16 ms are 353 894.4 ticks of 11.0592 MHz: a period of 353 895, the first tick at or
    // after it. Interrupt mode from tick 10: the time-outs at 353 905 and 707 800 (the
    // count runs on from the time-out, not from the edge that sees it), seen at the edges
    // 353 906 and 707 800; each entry ends eight cycles (16 ticks) later.
    let mut avr = sleeper(&[store(WDTCSR, WDIE)]);
    avr.set_clock_hz(11.0592e6);
    let (step, _) = next_event(&mut avr, 20);
    assert_eq!((step, avr.ticks()), (Step::Interrupt(WDT), 353_906 + 16));
    let (step, _) = next_event(&mut avr, 20);
    assert_eq!((step, avr.ticks()), (Step::Interrupt(WDT), 707_800 + 16));

    // Reset mode from tick 10: the time-out at 353 905, seen at 353 906; the program
    // starts again a cycle later, at 353 908, and the count from there (the watchdog the
    // reset leaves keeps the clock's frequency): the next at 707 803, seen at 707 804.
    let mut words = vec![ldi(16, 1), out(SMCR_IO, 16)];
    words.extend(store(WDTCSR, WDE));
    words.push(sleep());
    let mut avr = common::avr(&words);
    avr.set_clock_hz(11.0592e6);
    let (step, _) = next_event(&mut avr, 20);
    assert_eq!((step, avr.ticks()), (Step::Reset, 353_908));
    let (step, _) = next_event(&mut avr, 20);
    assert_eq!((step, avr.ticks()), (Step::Reset, 707_806));
}

#[test]
fn a_clock_division_change_moves_where_the_time_out_is_seen() {
    // At 11.0592 MHz the period is 353 895 ticks, odd. SEI; CLKPR divides by 8, WDIE
    // starts the count at R (an edge of that clock), then CLKPR undivides: the time-out
    // at R + 353 895 is seen at the next edge of the undivided clock, R + 353 896 (or at
    // the end of the RJMP it falls in, 2 ticks later), not at the divided clock's next
    // edge, R + 353 904: the interrupt is entered there.
    let mut head = vec![sei()];
    head.extend(store(CLKPR, 0x80));
    head.extend(store(CLKPR, 0x03));
    head.extend(store(WDTCSR, WDIE));
    head.extend(store(CLKPR, 0x80));
    head.extend(store(CLKPR, 0x00));
    let (mut avr, _) = sled(&head, &[]);
    avr.set_clock_hz(11.0592e6);
    for _ in 0..7 {
        avr.step().unwrap();
    }
    let restart = avr.ticks();
    for _ in 0..4 {
        avr.step().unwrap();
    }
    assert_eq!(avr.clock_division(), 1);
    let entered = loop {
        let start = avr.ticks();
        if let Step::Interrupt(vector) = avr.step().unwrap() {
            assert_eq!(vector, WDT);
            break start;
        }
    };
    assert!(
        (restart + 353_896..=restart + 353_898).contains(&entered),
        "restart {restart}, entered {entered}"
    );
}

#[test]
fn wdr_restarts_the_count() {
    // Interrupt mode from 3, I clear; WDR from 1000 to 1001: the time-out 2K after the
    // WDR's end, not after 3.
    let mut head = store(WDTCSR, WDIE).to_vec();
    head.extend(vec![nop(); 997]);
    head.push(wdr());
    let (mut avr, _) = sled(&head, &[]);
    run_to(&mut avr, 3 + P2K);
    assert_eq!(avr.data(WDTCSR), WDIE, "no time-out 2K after the start");
    run_to(&mut avr, 1001 + P2K - 1);
    assert_eq!(avr.data(WDTCSR), WDIE);
    run_to(&mut avr, 1001 + P2K);
    assert_eq!(avr.data(WDTCSR), WDIF | WDIE);
}

#[test]
fn wdrf_keeps_wde_until_the_program_clears_it() {
    // After a watchdog reset (WDRF set), the WDT_off sequence of p.61 without clearing
    // WDRF first leaves WDE set; with WDRF cleared, it stops the watchdog, and asleep
    // with I clear nothing comes.
    let first_run = [
        store(WDTCSR, WDE)[0],
        store(WDTCSR, WDE)[1],
        store(WDTCSR, WDE)[2],
        ldi(16, 1),
        out(SMCR_IO, 16),
        sleep(),
    ];
    let mut words = vec![in_(16, MCUSR_IO), sbrc(16, 3), rjmp(first_run.len() as i16)];
    words.extend(first_run);
    // After the reset.
    words.extend(store(WDTCSR, WDCE | WDE));
    words.extend(store(WDTCSR, 0));
    words.extend(lds(17, WDTCSR));
    words.extend([ldi(16, 0), out(MCUSR_IO, 16)]);
    words.extend(store(WDTCSR, WDCE | WDE));
    words.extend(store(WDTCSR, 0));
    words.extend(lds(18, WDTCSR));
    // The reset cleared SMCR.
    words.extend([ldi(16, 1), out(SMCR_IO, 16), sleep()]);
    let mut avr = common::avr(&words);
    let (step, _) = next_event(&mut avr, 20);
    assert_eq!(step, Step::Reset);
    let mut asleep = false;
    for _ in 0..40 {
        if avr.step().unwrap() == Step::Asleep {
            asleep = true;
            break;
        }
    }
    assert!(asleep);
    assert_eq!(avr.register(17), WDE, "WDE stays while WDRF is set");
    assert_eq!(avr.register(18), 0, "the watchdog is stopped");
    // Nothing more: it sleeps with nothing to wake it.
    assert_eq!(avr.step().unwrap(), Step::Asleep);
}

#[test]
fn the_watchdog_does_not_follow_the_cpu_clock_prescaler() {
    // CLKPR divides by 4 from tick 12 (cycles of 8 ticks); WDIE by STS ending at tick
    // 52; SEI, SLEEP. 2K oscillator cycles are 512 000 ticks whatever the division: the
    // time-out at tick 512 052, then eight cycles of 8 ticks.
    let mut main = store(CLKPR, 0x80).to_vec();
    main.extend(store(CLKPR, 0x02));
    main.extend([ldi(16, 1), out(SMCR_IO, 16)]);
    main.extend(store(WDTCSR, WDIE));
    main.extend([sei(), sleep(), rjmp(-2)]);
    let mut avr = with_vectors(&main, &[(WDT, &[reti()])]);
    // The stores, LDI, OUT, LDI and STS: the count starts where the STS ends.
    for _ in 0..8 {
        avr.step().unwrap();
    }
    let restart = avr.ticks();
    assert_eq!(avr.clock_division(), 4);
    loop {
        if let Step::Interrupt(v) = avr.step().unwrap() {
            assert_eq!(v, WDT);
            break;
        }
    }
    // Seen at the first edge at or after the time-out, then eight cycles of 8 ticks.
    let seen = avr.ticks() - 64;
    assert!(
        (restart + 512_000..restart + 512_008).contains(&seen),
        "restart {restart}, seen {seen}"
    );
}
