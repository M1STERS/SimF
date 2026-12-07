//! The sleep modes other than Idle (DS40002061B §10): ADC Noise Reduction, Power-down,
//! Power-save, Standby and Extended Standby, chosen by SMCR's SM2:0 (Table 10-2), and
//! what SLEEP refuses before it sleeps in them.

mod common;

use common::timing::{chip, reads};
use common::*;
use simf_avr::{Avr, AvrError, ClockSource, Pin, Step, Ticks, Warning};

const SMCR: u16 = 0x53;
const EECR_IO: u8 = 0x1f;
const EEDR: u16 = 0x40;
const TCCR0B: u16 = 0x45;
const TCNT0: u16 = 0x46;
const ACSR: u16 = 0x50;
const TIMSK0: u16 = 0x6e;
const ADCL: u16 = 0x78;
const ADCH: u16 = 0x79;
const ADCSRA: u16 = 0x7a;
const ADMUX: u16 = 0x7c;
const TCNT2: u16 = 0xb2;
const ASSR: u16 = 0xb6;
const TWCR: u16 = 0xbc;
const UCSR0B: u16 = 0xc1;
const UBRR0L: u16 = 0xc4;
const UDR0: u16 = 0xc6;

const ADEN: u8 = 0x80;
const ADSC: u8 = 0x40;
const ADIE: u8 = 0x08;
/// ADMUX: AVCC as the reference, channel ADC0.
const AVCC_ADC0: u8 = 0x40;
/// ACSR's ACIE and ACI.
const ACIE: u8 = 0x08;
const ACI: u8 = 0x10;
/// UCSR0B's TXEN0.
const TXEN0: u8 = 0x08;

/// The vectors (Table 12-6): TIMER0_OVF at word 0x20, ADC at 0x2A, ANALOG_COMP at 0x2E.
const TIMER0_OVF: usize = 0x20 / 2;
const ADC_VECTOR: usize = 0x2a / 2;
const COMPARATOR_VECTOR: usize = 0x2e / 2;

/// ADC0 a ramp that reads as the sample's cycle (mod 1000) against 5.12 V (as in
/// adc.rs), AREF and AVCC 5.12 V.
fn ramp(tick: Ticks) -> [f64; 8] {
    let cycle = (tick / 2) % 1000;
    [cycle as f64 * 0.005, 0.0, 0.0, 0.0, 0.0, 0.0, 5.12, 5.12]
}

/// Each store `ldi r16` + `sts` (3 cycles), then `tail`, from word 0x40 (cycle 0), with
/// NOP handlers at `vectors`; sampling [`ramp`].
fn sleeper(stores: &[(u16, u8)], tail: &[u16], vectors: &[usize]) -> Avr {
    let mut main = Vec::new();
    for &(address, value) in stores {
        main.push(ldi(16, value));
        main.extend(sts(address, 16));
    }
    main.extend_from_slice(tail);
    main.extend(vec![nop(); 100]);
    let handler = [nop(), nop()];
    let handlers: Vec<(usize, &[u16])> = vectors.iter().map(|&v| (v, &handler[..])).collect();
    let mut avr = with_vectors(&main, &handlers);
    avr.set_analog_source(ramp);
    avr
}

/// Steps until an interrupt is entered, at most `limit` steps: its vector and the cycle
/// its entry ends at (asleep, a step waits and enters in one call); `None` if none is,
/// or if it reports that it sleeps with nothing to wake it.
fn entered(avr: &mut Avr, limit: usize) -> Option<(usize, u64)> {
    for _ in 0..limit {
        match avr.step().unwrap() {
            Step::Interrupt(v) => return Some((v, avr.ticks() / 2)),
            Step::Asleep => return None,
            _ => {}
        }
    }
    None
}

/// The sleep warnings among `avr`'s: (cycle, unit, mode).
fn asleep(avr: &mut Avr) -> Vec<(u64, &'static str, &'static str)> {
    avr.take_warnings()
        .into_iter()
        .filter_map(|w| match w {
            Warning::Asleep { ticks, unit, mode } => Some((ticks / 2, unit, mode)),
            _ => None,
        })
        .collect()
}

/// SMCR's SE with SM2:0 = `mode`.
fn smcr(mode: u8) -> u8 {
    mode << 1 | 1
}

const ADC_NR: u8 = 0b001;
const POWER_DOWN: u8 = 0b010;
const POWER_SAVE: u8 = 0b011;
const STANDBY: u8 = 0b110;
const EXT_STANDBY: u8 = 0b111;

/// AS2 in ASSR.
const AS2: u8 = 0x20;

/// A timer oscillator of 32.768 kHz with the calibrated RC oscillator at 8 MHz: 488.28125
/// ticks a period.
const P8MHZ: f64 = 488.28125;

/// Steps until an error, which must come within 100 steps.
fn error(avr: &mut Avr) -> AvrError {
    (0..100)
        .find_map(|_| avr.step().err())
        .expect("an error within 100 steps")
}

#[test]
fn the_reserved_sleep_modes_are_errors() {
    for mode in [0b100, 0b101] {
        let mut avr = chip(&[(SMCR, smcr(mode))], &[sleep()]);
        match error(&mut avr) {
            AvrError::Reserved { what, .. } => {
                assert!(
                    what.contains("SM2:0") && what.contains("Table 10-2"),
                    "{what}"
                )
            }
            e => panic!("{e:?}"),
        }
    }
}

#[test]
fn standby_needs_a_crystal_or_resonator() {
    // §10.7, §10.8: SM 110 and 111 are Standby and Extended Standby "when ... an external
    // crystal/resonator clock option is selected"; with another source the datasheet does
    // not say what SLEEP does (A3).
    for (mode, section) in [(STANDBY, "§10.7"), (EXT_STANDBY, "§10.8")] {
        for source in [
            ClockSource::InternalRc,
            ClockSource::Internal128k,
            ClockSource::External,
        ] {
            let mut avr = chip(&[(SMCR, smcr(mode))], &[sleep()]);
            avr.set_clock_source(source);
            let e = error(&mut avr);
            let text = e.to_string();
            match e {
                AvrError::Unspecified { what, .. } => {
                    assert!(what.contains(section) && what.contains("crystal"), "{what}")
                }
                e => panic!("{source:?}: {e:?}"),
            }
            assert!(text.starts_with("at 0x"), "{text}");
        }
    }
}

#[test]
fn sleeping_with_the_clocks_stopped_during_an_eeprom_write_is_an_error() {
    // An EEPROM write from cycle 7 (EEDR, SBI EEMPE, SBI EEPE), then SMCR and SLEEP: in
    // the four modes that stop the clocks, an error (A6).
    for mode in [POWER_DOWN, POWER_SAVE, STANDBY, EXT_STANDBY] {
        let tail = [
            sbi(EECR_IO, 2),
            sbi(EECR_IO, 1),
            ldi(16, smcr(mode)),
            out(0x33, 16),
            sleep(),
        ];
        let mut avr = chip(&[(EEDR, 0x12)], &tail);
        match error(&mut avr) {
            AvrError::Unspecified { what, .. } => {
                assert!(what.contains("EEPROM") && what.contains("§8.4"), "{what}")
            }
            e => panic!("mode {mode:03b}: {e:?}"),
        }
    }
}

#[test]
fn power_down_and_standby_with_timer2_asynchronous_are_errors() {
    // AS2 set: the timer oscillator stops in Power-down and Standby, and Timer2's
    // registers "must be considered lost" after the wake (§18.9, A5).
    for mode in [POWER_DOWN, STANDBY] {
        let mut avr = chip(&[(ASSR, AS2), (SMCR, smcr(mode))], &[sleep()]);
        avr.set_timer_oscillator(P8MHZ);
        match error(&mut avr) {
            AvrError::Unspecified { what, .. } => {
                assert!(what.contains("AS2") && what.contains("§18.9"), "{what}")
            }
            e => panic!("mode {mode:03b}: {e:?}"),
        }
    }
}

#[test]
fn power_save_with_a_timer2_write_still_busy_is_an_error() {
    // AS2 set, then a write to TCNT2 (TCN2UB set until the timer clock latches it) and at
    // once Power-save or Extended Standby: §18.9 says the change is not effective before
    // the sleep, not what becomes of it (C9).
    for mode in [POWER_SAVE, EXT_STANDBY] {
        let mut avr = chip(&[(ASSR, AS2), (TCNT2, 5), (SMCR, smcr(mode))], &[sleep()]);
        avr.set_timer_oscillator(P8MHZ);
        match error(&mut avr) {
            AvrError::Unspecified { what, .. } => {
                assert!(what.contains("busy") && what.contains("§18.9"), "{what}")
            }
            e => panic!("mode {mode:03b}: {e:?}"),
        }
    }
}

// --- The clocks each mode stops (Table 10-1) ---

#[test]
fn adc_noise_reduction_starts_a_conversion_whose_interrupt_wakes_the_chip_as_in_idle() {
    // As adc.rs's Idle test: ADEN at 3 (d = 2), ADIE, I set, SLEEP ending at 12 starts a
    // first conversion at 13 (sample 40, end 63); its interrupt is entered 4 + 4 cycles
    // later (§24.6: "The ADC will start a conversion once the CPU has been halted").
    for mode in [0b000, ADC_NR] {
        let mut avr = sleeper(
            &[
                (ADCSRA, ADEN | ADIE | 1),
                (ADMUX, AVCC_ADC0),
                (SMCR, smcr(mode)),
            ],
            &[sei(), nop(), sleep()],
            &[ADC_VECTOR],
        );
        assert_eq!(
            entered(&mut avr, 200),
            Some((ADC_VECTOR, 71)),
            "mode {mode:03b}"
        );
        let result = u16::from(avr.data(ADCH)) << 8 | u16::from(avr.data(ADCL));
        assert_eq!(result, 40);
    }
}

#[test]
fn timer0_and_its_prescaler_stop_in_adc_noise_reduction() {
    // Timer0 at clk/8 from 3 (taps at the multiples of 8), ADEN at 6, SLEEP ending at 14:
    // the conversion starts at 16 and ends at 66, where the ADC wakes the chip (entry to
    // 74). clkIO stops from 14 to 66 (C, Table 10-1): Timer0 counted the tap at 8 only,
    // and the prescaler, stopped 52 cycles, fires at 68, 76, 84 … In Idle it counts on:
    // taps 16 to 72 by 74, then 80.
    for (mode, counts) in [(ADC_NR, [2, 2, 3, 4]), (0b000, [9, 9, 9, 10])] {
        let mut avr = sleeper(
            &[
                (TCCR0B, 0x02),
                (ADCSRA, ADEN | ADIE | 1),
                (ADMUX, AVCC_ADC0),
                (SMCR, smcr(mode)),
            ],
            &[sei(), sleep()],
            &[ADC_VECTOR],
        );
        assert_eq!(
            entered(&mut avr, 200),
            Some((ADC_VECTOR, 74)),
            "mode {mode:03b}"
        );
        let cycles = if mode == ADC_NR {
            [74, 75, 76, 84]
        } else {
            [74, 75, 76, 80]
        };
        assert_eq!(reads(&mut avr, TCNT0, &cycles), counts, "mode {mode:03b}");
    }
}

#[test]
fn timer0_keeps_what_it_counted_up_to_the_sleep() {
    // Timer0 at clk/1 from 3, the ADC set up by 12, 40 NOPs, SEI, SLEEP ending at 54 in
    // ADC Noise Reduction: Timer0 counted the edges 4 to 54 (51), stands still to 106,
    // where the conversion (from 56) wakes the chip, and counts again from 107: 59 at the
    // entry's end, 114.
    let mut tail = vec![nop(); 40];
    tail.extend([sei(), sleep()]);
    let mut avr = sleeper(
        &[
            (TCCR0B, 0x01),
            (ADCSRA, ADEN | ADIE | 1),
            (ADMUX, AVCC_ADC0),
            (SMCR, smcr(ADC_NR)),
        ],
        &tail,
        &[ADC_VECTOR],
    );
    assert_eq!(entered(&mut avr, 200), Some((ADC_VECTOR, 114)));
    assert_eq!(reads(&mut avr, TCNT0, &[114, 115]), [59, 60]);
}

#[test]
fn the_comparator_stops_in_adc_noise_reduction_and_sees_its_change_after_the_wake() {
    // ACIE (any change), then the ADC set up as above, I set, SLEEP ending at 14; AIN0
    // rises at tick 61. In Idle the comparator's interrupt wakes the chip at 32 (latched
    // at 61, seen at 64; entry to 40). In ADC Noise Reduction its clock is stopped (C6):
    // the ADC wakes the chip at 66 (entry to 74), and the comparator, let go there, sees
    // the change at 68: ACI is set by the entry's end.
    for (mode, first) in [(0b000, (COMPARATOR_VECTOR, 40)), (ADC_NR, (ADC_VECTOR, 74))] {
        let mut avr = sleeper(
            &[
                (ACSR, ACIE),
                (ADCSRA, ADEN | ADIE | 1),
                (ADMUX, AVCC_ADC0),
                (SMCR, smcr(mode)),
            ],
            &[sei(), sleep()],
            &[ADC_VECTOR, COMPARATOR_VECTOR],
        );
        avr.set_compare(0, true, 61);
        assert_eq!(entered(&mut avr, 200), Some(first), "mode {mode:03b}");
        if mode == ADC_NR {
            assert_ne!(avr.data(ACSR) & ACI, 0);
        }
    }
}

#[test]
fn timer0_cannot_wake_the_chip_from_power_down() {
    // TOIE0, Timer0 at clk/1 from 6, I set, SLEEP ending at 11: in Idle TOV0 wakes the
    // chip; in Power-down Timer0 is stopped, and nothing else can.
    for (mode, woken) in [(0b000, true), (POWER_DOWN, false)] {
        let mut avr = sleeper(
            &[(TIMSK0, 0x01), (TCCR0B, 0x01), (SMCR, smcr(mode))],
            &[sei(), sleep()],
            &[TIMER0_OVF],
        );
        let first = entered(&mut avr, 200);
        assert_eq!(first.is_some(), woken, "mode {mode:03b}: {first:?}");
        assert!(asleep(&mut avr).is_empty(), "C7: no warning for Timer0");
    }
}

#[test]
fn the_adc_stops_in_power_down_with_a_warning_but_converts_in_adc_noise_reduction() {
    // A conversion started at 6 (ADSC, ADIE), I set, SLEEP from 10: in ADC Noise
    // Reduction its interrupt wakes the chip; in the deeper modes the ADC's clock is
    // stopped (C15), in Standby and Extended Standby too, where the oscillator runs:
    // nothing wakes it, and the warning A8 says so, once.
    for (mode, woken) in [
        (ADC_NR, true),
        (POWER_DOWN, false),
        (STANDBY, false),
        (EXT_STANDBY, false),
    ] {
        let mut avr = sleeper(
            &[
                (ADMUX, AVCC_ADC0),
                (ADCSRA, ADEN | ADSC | ADIE | 1),
                (SMCR, smcr(mode)),
            ],
            &[sei(), sleep()],
            &[ADC_VECTOR],
        );
        let first = entered(&mut avr, 200);
        assert_eq!(first.is_some(), woken, "mode {mode:03b}: {first:?}");
        let warnings = asleep(&mut avr);
        if woken {
            assert!(warnings.is_empty(), "{warnings:?}");
        } else {
            let name = match mode {
                POWER_DOWN => "Power-down",
                STANDBY => "Standby",
                _ => "Extended Standby",
            };
            assert_eq!(warnings, [(10, "the ADC", name)]);
        }
    }
}

const TWBR: u16 = 0xb8;
/// TWCR's TWINT, TWSTA and TWEN: a START, as a master.
const TWI_START: u8 = 0xa4;

#[test]
fn usart0_and_the_twi_stand_still_in_adc_noise_reduction_and_standby() {
    // USART0 sending 0x55 (144 cycles a bit) and the TWI sending a START (TWBR = 2: SCL
    // pulled low 10 cycles after it), both just before SLEEP; the watchdog wakes the chip
    // 16 ms later. In Idle both go on; in ADC Noise Reduction and Standby clkIO stops
    // (Table 10-1), with the oscillator running: TXD and SCL do not move until the CPU
    // clock runs again.
    for (mode, moves) in [(0b000, true), (ADC_NR, false), (STANDBY, false)] {
        let mut main = vec![sei()];
        for (address, value) in [
            (TWBR, 2),
            (UBRR0L, 8),
            (UCSR0B, TXEN0),
            (WDTCSR, WDIE),
            (SMCR, smcr(mode)),
            (UDR0, 0x55),
            (TWCR, TWI_START),
        ] {
            main.push(ldi(16, value));
            main.extend(sts(address, 16));
        }
        main.extend([sleep(), rjmp(-1)]);
        let mut avr = with_vectors(&main, &[(WDT_VECTOR, &[reti()])]);
        avr.set_input(Pin::c(4), true, 0);
        avr.set_input(Pin::c(5), true, 0);
        while !avr.is_sleeping() {
            avr.step().unwrap();
        }
        let from = avr.ticks();
        let woken = (0..100_000)
            .find(|_| avr.step().unwrap() == Step::Interrupt(WDT_VECTOR))
            .map(|_| avr.ticks());
        // The CPU clock ran again 8 cycles before the entry's end.
        let r = woken.expect("the watchdog wakes it") - 16;
        let asleep: Vec<_> = avr
            .take_changes()
            .into_iter()
            .filter(|c| [Pin::d(1), Pin::c(5)].contains(&c.pin) && from < c.ticks && c.ticks < r)
            .map(|c| (c.ticks, c.pin))
            .collect();
        for pin in [Pin::d(1), Pin::c(5)] {
            assert_eq!(
                asleep.iter().any(|&(_, p)| p == pin),
                moves,
                "mode {mode:03b}, {pin}: {asleep:?}"
            );
        }
    }
}

#[test]
fn a_usart_frame_under_way_at_sleep_gives_one_warning_per_run() {
    // Timer0 running, a byte sent from 12 (UBRR0L = 8: 144 cycles a bit), then the ADC as
    // the wake source: each SLEEP in ADC Noise Reduction starts a conversion whose
    // interrupt (RETI) wakes the chip, and the loop sleeps again, many times within the
    // frame. USART0's clock stops at each: one warning, at the first SLEEP (cycle 22);
    // none for Timer0 (C7). In Idle, none.
    for (mode, expected) in [
        (ADC_NR, vec![(22, "USART0", "ADC Noise Reduction")]),
        (0b000, vec![]),
    ] {
        let mut main = Vec::new();
        for (address, value) in [
            (TCCR0B, 0x01),
            (UBRR0L, 8),
            (UCSR0B, TXEN0),
            (UDR0, 0x55),
            (ADMUX, AVCC_ADC0),
            (ADCSRA, ADEN | ADIE | 1),
            (SMCR, smcr(mode)),
        ] {
            main.push(ldi(16, value));
            main.extend(sts(address, 16));
        }
        main.extend([sei(), sleep(), rjmp(-2)]);
        let mut avr = with_vectors(&main, &[(ADC_VECTOR, &[reti()])]);
        avr.set_analog_source(ramp);
        let mut wakes = 0;
        while avr.ticks() < 2 * 1000 {
            if let Step::Interrupt(ADC_VECTOR) = avr.step().unwrap() {
                wakes += 1;
            }
        }
        assert!(wakes >= 10, "mode {mode:03b}: {wakes} wakes");
        assert_eq!(asleep(&mut avr), expected, "mode {mode:03b}");
    }
}

// --- The wake-up: the oscillator's start-up, the 6 CK of Standby, the 4-cycle halt ---

const WDTCSR: u16 = 0x60;
const CLKPR: u16 = 0x61;
/// WDTCSR's WDIE: interrupt mode, WDP 0 (2K cycles of 128 kHz: 16 ms).
const WDIE: u8 = 0x40;
const WDT_VECTOR: usize = 6;

/// The watchdog in interrupt mode from 3 (16 ms: 512000 ticks at 16 MHz, its time-out at
/// tick 512006), SMCR, I set, SLEEP: the tick at which its interrupt's entry ends.
fn woken_by_the_watchdog(mode: u8, setup: impl Fn(&mut Avr)) -> Ticks {
    let mut avr = sleeper(
        &[(WDTCSR, WDIE), (SMCR, smcr(mode))],
        &[sei(), sleep()],
        &[],
    );
    setup(&mut avr);
    let (vector, _) = entered(&mut avr, 100).expect("the watchdog wakes it");
    assert_eq!(vector, WDT_VECTOR);
    avr.ticks()
}

#[test]
fn power_down_and_power_save_wake_after_the_oscillators_start_up_then_four_cycles() {
    // §10.5: "a delay from the wake-up condition occurs until the wake-up becomes
    // effective", the column "Start-up Time from Power-down and Power-save" (C2): 16K
    // CK (the crystal's, the default on its own: 32768 ticks) from the time-out, then the
    // four-cycle halt and the entry's four. Idle and ADC Noise Reduction: the next edge.
    for mode in [0b000, ADC_NR] {
        assert_eq!(
            woken_by_the_watchdog(mode, |_| {}),
            512006 + 16,
            "{mode:03b}"
        );
    }
    for mode in [POWER_DOWN, POWER_SAVE] {
        assert_eq!(
            woken_by_the_watchdog(mode, |_| {}),
            512006 + 32768 + 16,
            "{mode:03b}"
        );
        // 6 CK for the RC oscillator, 258 CK for a fast ceramic resonator.
        for ck in [6, 258] {
            let ticks = woken_by_the_watchdog(mode, |avr| avr.set_power_down_start_up(ck));
            assert_eq!(
                ticks,
                512006 + 2 * u64::from(ck) + 16,
                "{mode:03b}, {ck} CK"
            );
        }
    }
}

#[test]
fn what_the_pins_and_the_comparator_did_in_power_down_is_seen_as_their_last_level() {
    // The watchdog wakes Power-down (6 CK: its entry ends at 512006 + 12 + 16), while PD5
    // and AIN0 (low before) change 1000 or 1001 times, from tick 100 000, 10 ticks apart.
    // With no clock, nothing latches them until it runs again: then only their levels
    // count. The handler's IN reads PD5's last level, and the comparator, let go at the
    // restart, sees a change (ACI, ACO) only if its last level differs from the one before.
    const PIND_IO: u8 = 0x09;
    const ACO: u8 = 0x20;
    for (changes, high) in [(1000, false), (1001, true)] {
        let mut main = Vec::new();
        for (address, value) in [(WDTCSR, WDIE), (SMCR, smcr(POWER_DOWN))] {
            main.push(ldi(16, value));
            main.extend(sts(address, 16));
        }
        main.extend([sei(), sleep()]);
        main.extend(vec![nop(); 100]);
        let handler = [in_(17, PIND_IO), nop()];
        let mut avr = with_vectors(&main, &[(WDT_VECTOR, &handler[..])]);
        avr.set_power_down_start_up(6);
        avr.set_input(Pin::d(5), false, 0);
        for k in 0..changes {
            let t = 100_000 + 10 * k;
            avr.set_input(Pin::d(5), k % 2 == 0, t);
            avr.set_compare(0, k % 2 == 0, t);
        }
        assert_eq!(entered(&mut avr, 100).map(|(v, _)| v), Some(WDT_VECTOR));
        assert_eq!(avr.ticks(), 512006 + 12 + 16, "{changes} changes");
        avr.step().unwrap();
        assert_eq!(avr.register(17) & 1 << 5 != 0, high, "{changes} changes");
        let seen = if high { ACI | ACO } else { 0 };
        assert_eq!(avr.data(ACSR) & (ACI | ACO), seen, "{changes} changes");
    }
}

#[test]
fn standby_wakes_after_six_clock_cycles_then_four() {
    // §10.7, §10.8: "the device wakes up in six clock cycles", then the halt (A7).
    for mode in [STANDBY, EXT_STANDBY] {
        assert_eq!(
            woken_by_the_watchdog(mode, |_| {}),
            512006 + 12 + 16,
            "{mode:03b}"
        );
    }
}

#[test]
fn the_cpu_clock_starts_again_with_its_division_from_the_oscillators_start() {
    // CLKPR divides by 4 from 12 (edges 14, then 24 + 8k). At 11.0592 MHz the 16 ms are
    // 353895 ticks: the WDTCSR store ends at 32, the time-out comes at 353927, the
    // oscillator's next edge is 353928, and 258 CK later (516 ticks) the CPU clock starts
    // at 354444, off the old edges, with its cycles of 8 ticks from there: the entry ends
    // 8 cycles later, at 354508, and the next NOPs start 8 ticks apart.
    let mut avr = sleeper(
        &[
            (CLKPR, 0x80),
            (CLKPR, 0x02),
            (WDTCSR, WDIE),
            (SMCR, smcr(POWER_DOWN)),
        ],
        &[sei(), sleep()],
        &[WDT_VECTOR],
    );
    avr.set_clock_hz(11.0592e6);
    avr.set_power_down_start_up(258);
    assert_eq!(entered(&mut avr, 100).map(|(v, _)| v), Some(WDT_VECTOR));
    assert_eq!(avr.ticks(), 354508);
    avr.step().unwrap();
    assert_eq!(avr.ticks(), 354516);
}

#[test]
fn standby_wakes_at_a_cpu_clock_edge_when_the_clock_is_divided() {
    // As above in Standby, where the clock runs on: six cycles of the source from the
    // oscillator's edge 353928 are 353940, between the CPU's edges (24 + 8k); the CPU
    // clock runs again at the next, 353944 (A7), and the entry ends at 354008.
    let mut avr = sleeper(
        &[
            (CLKPR, 0x80),
            (CLKPR, 0x02),
            (WDTCSR, WDIE),
            (SMCR, smcr(STANDBY)),
        ],
        &[sei(), sleep()],
        &[WDT_VECTOR],
    );
    avr.set_clock_hz(11.0592e6);
    assert_eq!(entered(&mut avr, 100).map(|(v, _)| v), Some(WDT_VECTOR));
    assert_eq!(avr.ticks(), 354008);
}

// --- The asynchronous wakes: pins, the watchdog (C3, C4, C14), and the clamp (C5) ---

const EIFR: u16 = 0x3c;
const EIMSK: u16 = 0x3d;
const PCIFR: u16 = 0x3b;
const PCICR: u16 = 0x68;
const EICRA: u16 = 0x69;
const PCMSK0: u16 = 0x6b;
const INT0_VECTOR: usize = 1;
const PCINT0_VECTOR: usize = 3;

/// `stores`, I set, SLEEP into Power-down with a start-up of 6 CK (12 ticks), the pin
/// `pin` high or not from 0 and changing at each of `changes`: the interrupt entered and
/// the cycle its entry ends at, as [`entered`].
fn power_down_woken_by(
    stores: &[(u16, u8)],
    pin: Pin,
    high: bool,
    changes: &[Ticks],
) -> Option<(usize, u64)> {
    woken_by(POWER_DOWN, stores, pin, high, changes)
}

/// As [`power_down_woken_by`], in `mode`.
fn woken_by(
    mode: u8,
    stores: &[(u16, u8)],
    pin: Pin,
    high: bool,
    changes: &[Ticks],
) -> Option<(usize, u64)> {
    let mut stores = stores.to_vec();
    stores.push((SMCR, smcr(mode)));
    let mut avr = sleeper(&stores, &[sei(), sleep()], &[INT0_VECTOR, PCINT0_VECTOR]);
    avr.set_power_down_start_up(6);
    avr.set_input(pin, high, 0);
    let mut level = high;
    for &t in changes {
        level = !level;
        avr.set_input(pin, level, t);
    }
    entered(&mut avr, 100)
}

#[test]
fn int0_wakes_power_down_at_the_pins_own_tick_on_each_sense() {
    // EIMSK's INT0 (exempt from the clamp), I set, SLEEP ending at tick 22, PD2 changing
    // at tick 1001: with no clock, its flag (or its low level) is seen there (A2, C3,
    // C4), the oscillator starts at its next edge, 1002, runs 6 CK to 1014, and the
    // entry ends 8 cycles later, at 1030 (cycle 515). An edge the sense does not select
    // wakes nothing.
    for (sense, high, woken) in [
        (0b00, true, true),
        (0b01, true, true),
        (0b01, false, true),
        (0b10, true, true),
        (0b10, false, false),
        (0b11, false, true),
        (0b11, true, false),
    ] {
        let first = power_down_woken_by(&[(EICRA, sense), (EIMSK, 1)], Pin::d(2), high, &[1001]);
        let expected = woken.then_some((INT0_VECTOR, 515));
        assert_eq!(first, expected, "sense {sense:02b}, from high {high}");
    }
    // At an even tick, 1000, the oscillator starts there: 1012, then 1028 (cycle 514).
    let first = power_down_woken_by(&[(EICRA, 0b10), (EIMSK, 1)], Pin::d(2), true, &[1000]);
    assert_eq!(first, Some((INT0_VECTOR, 514)));
}

#[test]
fn an_edge_latched_as_the_sleep_instruction_runs_still_wakes_power_down() {
    // SLEEP runs from tick 20 to 22. A fall of PD2 at 20 or 21 is latched by the
    // synchronizer at the falling edge 21, with the clock still running: its flag is due
    // at the third rising edge after, 26, where the wake-up starts as for a flag due
    // after the stop (the oscillator from 26, 6 CK to 38, the entry to 54: cycle 27). At
    // 22 the change is the asynchronous logic's: from 22, to 50 (cycle 25). PCINT0 the
    // same.
    for (t, cycle) in [(20, 27), (21, 27), (22, 25)] {
        let first = power_down_woken_by(&[(EICRA, 0b10), (EIMSK, 1)], Pin::d(2), true, &[t]);
        assert_eq!(first, Some((INT0_VECTOR, cycle)), "INT0 at {t}");
        let first = power_down_woken_by(&[(PCICR, 1), (PCMSK0, 1)], Pin::b(0), false, &[t]);
        assert_eq!(first, Some((PCINT0_VECTOR, cycle)), "PCINT0 at {t}");
    }
}

#[test]
fn adc_noise_reduction_woken_by_a_pin_runs_on_from_a_cpu_clock_edge() {
    // ADC Noise Reduction stops clkIO, so INT0's edge is seen at its own tick (A2), and
    // the CPU clock, which runs on, takes it at its next rising edge after: a fall at 100
    // (an edge) or 101 wakes the chip at 102, and the entry ends at 118 (cycle 59), with
    // the next instruction on an edge.
    for t in [100, 101] {
        let first = woken_by(ADC_NR, &[(EICRA, 0b10), (EIMSK, 1)], Pin::d(2), true, &[t]);
        assert_eq!(first, Some((INT0_VECTOR, 59)), "INT0 at {t}");
    }
}

#[test]
fn a_low_level_at_sleep_wakes_the_chip_at_once_with_the_start_up() {
    // PD2 low from 0, INT0 at its low level: requested as SLEEP ends at 22 (C12): the
    // oscillator's start-up from there, 6 CK to 34, then 8 cycles: 50 (cycle 25).
    let first = power_down_woken_by(&[(EICRA, 0), (EIMSK, 1)], Pin::d(2), false, &[]);
    assert_eq!(first, Some((INT0_VECTOR, 25)));
}

#[test]
fn a_low_level_gone_before_the_clock_starts_wakes_the_chip_without_its_interrupt() {
    // PD2 low at 1001 wakes the chip (the start-up ends at 1014), but is high again at
    // 1005: "the MCU will still wake up, but no interrupt will be generated" (§13.2.1,
    // C4). After the 4-cycle halt, to 1022, the NOP after SLEEP runs, to 1024.
    let stores = [(EICRA, 0), (EIMSK, 1), (SMCR, smcr(POWER_DOWN))];
    let mut avr = sleeper(&stores, &[sei(), sleep()], &[INT0_VECTOR]);
    avr.set_power_down_start_up(6);
    avr.set_input(Pin::d(2), true, 0);
    avr.set_input(Pin::d(2), false, 1001);
    avr.set_input(Pin::d(2), true, 1005);
    let sleep_at = 0x40 + 3 * stores.len() as u16 + 1;
    for _ in 0..stores.len() * 2 + 2 {
        avr.step().unwrap();
    }
    assert_eq!(avr.pc(), sleep_at + 1);
    assert!(avr.is_sleeping());
    assert_eq!(avr.step().unwrap(), Step::Instruction);
    assert_eq!((avr.ticks(), avr.pc()), (1024, sleep_at + 2));
    assert!(!avr.is_sleeping());
    // Held low past the start-up, it is taken.
    let first = power_down_woken_by(&stores[..2], Pin::d(2), true, &[1001]);
    assert_eq!(first, Some((INT0_VECTOR, 515)));
}

#[test]
fn a_pin_change_wakes_power_down_at_its_own_tick() {
    // PCIE0 and PCINT0 (PB0, exempt from the clamp): PB0 rising at 1001 wakes the chip as
    // INT0 does. PB1, not in PCMSK0, wakes nothing.
    let stores = [(PCICR, 1), (PCMSK0, 1)];
    let first = power_down_woken_by(&stores, Pin::b(0), false, &[1001]);
    assert_eq!(first, Some((PCINT0_VECTOR, 515)));
    let first = power_down_woken_by(&stores, Pin::b(1), false, &[1001]);
    assert_eq!(first, None);
}

#[test]
fn the_clamp_sets_the_flags_of_a_rising_edge_when_it_lets_go() {
    // INT0 for rising edges but not enabled, PCINT0 in PCMSK0 but PCIE0 clear: neither is
    // exempt (§10.10.6, C5). PD2 and PB0 high throughout; the watchdog wakes the chip.
    // The clamp holds their latches low from the SLEEP, and lets go as the clock starts:
    // the 0 → 1 sets INTF0 and PCIF0 (§14.2.5: "the clamping ... produces the requested
    // logic change"). In Idle and ADC Noise Reduction nothing is clamped.
    for (mode, flags) in [(POWER_DOWN, 1), (STANDBY, 1), (0b000, 0), (ADC_NR, 0)] {
        let mut avr = sleeper(
            &[
                (EICRA, 0b11),
                (PCMSK0, 1),
                (WDTCSR, WDIE),
                (SMCR, smcr(mode)),
            ],
            &[sei(), sleep()],
            &[WDT_VECTOR],
        );
        avr.set_power_down_start_up(6);
        avr.set_input(Pin::d(2), true, 0);
        avr.set_input(Pin::b(0), true, 0);
        assert_eq!(entered(&mut avr, 100).map(|(v, _)| v), Some(WDT_VECTOR));
        assert_eq!(
            (avr.data(EIFR) & 1, avr.data(PCIFR) & 1),
            (flags, flags),
            "mode {mode:03b}"
        );
    }
}

#[test]
fn a_clamped_pins_pulse_during_the_sleep_sets_no_flag() {
    // As above, PD2 and PB0 low from 0, high from tick 100 000 to 100 100, while the chip
    // sleeps: in Power-down the clamp holds their latches at 0, and they are low again
    // when it lets go, so neither INTF0 nor PCIF0 is set. In Idle the pulse is latched.
    for (mode, flags) in [(POWER_DOWN, 0), (0b000, 1)] {
        let mut avr = sleeper(
            &[
                (EICRA, 0b11),
                (PCMSK0, 1),
                (WDTCSR, WDIE),
                (SMCR, smcr(mode)),
            ],
            &[sei(), sleep()],
            &[WDT_VECTOR],
        );
        avr.set_power_down_start_up(6);
        for pin in [Pin::d(2), Pin::b(0)] {
            avr.set_input(pin, false, 0);
            avr.set_input(pin, true, 100_000);
            avr.set_input(pin, false, 100_100);
        }
        assert_eq!(entered(&mut avr, 100).map(|(v, _)| v), Some(WDT_VECTOR));
        assert_eq!(
            (avr.data(EIFR) & 1, avr.data(PCIFR) & 1),
            (flags, flags),
            "mode {mode:03b}"
        );
    }
}

#[test]
fn the_pins_exempt_from_the_clamp_do_not_move() {
    // INT0 enabled for rising edges and PCINT0 enabled, PD2 and PB0 high throughout: they
    // are exempt (C5), so the clamp neither lowers nor raises their latches, and the
    // watchdog's interrupt is the one that wakes the chip.
    for mode in [POWER_DOWN, POWER_SAVE, STANDBY, EXT_STANDBY] {
        let mut avr = sleeper(
            &[
                (EICRA, 0b11),
                (EIMSK, 1),
                (PCICR, 1),
                (PCMSK0, 1),
                (WDTCSR, WDIE),
                (SMCR, smcr(mode)),
            ],
            &[sei(), sleep()],
            &[INT0_VECTOR, PCINT0_VECTOR, WDT_VECTOR],
        );
        avr.set_power_down_start_up(6);
        avr.set_input(Pin::d(2), true, 0);
        avr.set_input(Pin::b(0), true, 0);
        assert_eq!(
            entered(&mut avr, 100).map(|(v, _)| v),
            Some(WDT_VECTOR),
            "mode {mode:03b}"
        );
        assert_eq!((avr.data(EIFR), avr.data(PCIFR)), (0, 0), "mode {mode:03b}");
    }
}

#[test]
fn a_watchdog_reset_in_power_down_comes_at_its_time_out_tick() {
    // CLKPR divides by 8 (cycles of 16 ticks, edges at 32 + 16k), the watchdog in reset
    // mode from 48 at 11.0592 MHz: its time-out at 48 + 353 895 = 353 943. In Idle the
    // CPU sees it at its next edge, 353 952, and starts again a cycle of the source
    // later, at 353 954. In Power-down no clock runs: the reset is at 353 943 itself
    // (C14), and the program starts at the source's next edge but one, 353 946.
    for (mode, start) in [(0b000, 353_954), (POWER_DOWN, 353_946), (STANDBY, 353_946)] {
        let mut avr = sleeper(
            &[
                (CLKPR, 0x80),
                (CLKPR, 0x03),
                (WDTCSR, 0x08),
                (SMCR, smcr(mode)),
            ],
            &[sleep()],
            &[],
        );
        avr.set_clock_hz(11.0592e6);
        let step = (0..20)
            .map(|_| avr.step().unwrap())
            .find(|&s| s == Step::Reset);
        assert_eq!(
            (step, avr.ticks()),
            (Some(Step::Reset), start),
            "mode {mode:03b}"
        );
    }
}

#[test]
fn a_watchdog_reset_during_the_start_up_from_power_down_comes_at_its_own_tick() {
    // At 128 kHz the watchdog's 16 ms are 4096 ticks, and a start-up of 16K CK from
    // Power-down is 32768. WDE and WDIE from tick 6: the first time-out, at 4102, sets
    // WDIF and wakes the chip, whose clock runs again only at 4102 + 32768; the second,
    // at 8198, finds WDIF still set and resets the chip there (§11.9.2), during the
    // start-up. The program starts at the next edge but one, 8200 (C14).
    let mut avr = sleeper(
        &[(WDTCSR, 0x48), (SMCR, smcr(POWER_DOWN))],
        &[sei(), sleep()],
        &[WDT_VECTOR],
    );
    avr.set_clock_hz(128e3);
    avr.set_power_down_start_up(16384);
    let step = (0..20)
        .map(|_| avr.step().unwrap())
        .find(|s| matches!(s, Step::Reset | Step::Interrupt(_)));
    assert_eq!((step, avr.ticks()), (Some(Step::Reset), 8200));
}

// --- Power-save with Timer2 asynchronous (§18.9, C10) ---

const TCCR2B: u16 = 0xb1;
const TIMSK2: u16 = 0x70;
const TIMER2_OVF: usize = 9;

/// The tick of the 32.768 kHz oscillator's rising edge `k` at 8 MHz (as tosc.rs: the
/// first tick at or after k periods).
fn tosc_edge(k: u64) -> Ticks {
    (k as f64 * P8MHZ).ceil() as Ticks
}

/// Timer2 asynchronous from 0xF0 at clkT2S/1 with TOIE2, SMCR, the wait for ASSR's busy
/// flags, SEI, TCNT2 into r19, SLEEP, then a loop; the overflow's handler reads TCNT2
/// into r18. At 8 MHz
/// with a 32.768 kHz crystal and a start-up of 6 CK: the tick its entry ends.
fn woken_by_timer2(mode: u8) -> (Avr, Ticks) {
    let mut main = Vec::new();
    for (address, value) in [
        (ASSR, AS2),
        (TCNT2, 0xf0),
        (TCCR2B, 0x01),
        (TIMSK2, 0x01),
        (SMCR, smcr(mode)),
    ] {
        main.push(ldi(16, value));
        main.extend(sts(address, 16));
    }
    main.extend(lds(17, ASSR));
    main.extend([andi(17, 0x1f), brne(-4), sei()]);
    main.extend(lds(19, TCNT2));
    main.extend([sleep(), rjmp(-1)]);
    let mut handler = lds(18, TCNT2).to_vec();
    handler.push(reti());
    let mut avr = with_vectors(&main, &[(TIMER2_OVF, &handler)]);
    avr.set_clock_hz(8e6);
    avr.set_clock_source(ClockSource::InternalRc);
    avr.set_timer_oscillator(P8MHZ);
    avr.set_power_down_start_up(6);
    let (vector, _) =
        entered(&mut avr, 10_000).unwrap_or_else(|| panic!("Timer2 wakes it from mode {mode:03b}"));
    assert_eq!(vector, TIMER2_OVF);
    let end = avr.ticks();
    (avr, end)
}

#[test]
fn timer2_wakes_power_save_a_timer_cycle_after_its_overflow() {
    // In Idle the CPU sees TOV2 at its third rising edge after the oscillator's edge e
    // that set it (§18.9), and enters 8 cycles later. In Power-save no CPU clock runs:
    // "the wake up process is started on the following cycle of the timer clock" (C3),
    // the oscillator's edge e + 1; the RC oscillator starts at its next edge and runs 6
    // CK (12 ticks), then the halt and the entry (16 ticks).
    let (_, idle) = woken_by_timer2(0b000);
    let seen = idle - 16;
    let e = (1..)
        .find(|&e| {
            let t = tosc_edge(e);
            // The third even tick after it.
            (t / 2 + 3) * 2 == seen
        })
        .expect("the overflow's oscillator edge");
    let (mut avr, save) = woken_by_timer2(POWER_SAVE);
    let w = tosc_edge(e + 1);
    assert_eq!(save, ((w + 1) & !1) + 12 + 16, "e = {e}");
    // C10: right after the wake TCNT2 reads what it read before SLEEP (§18.9: "TCNT2
    // will read as the previous value (before entering sleep) until the next rising
    // TOSC1 edge"), not the 1 it has counted since; in Idle it reads 0, just overflowed.
    avr.step().unwrap();
    let before = avr.register(19);
    assert!(before >= 0xf0, "{before:#x}");
    assert_eq!(avr.register(18), before);
    assert_eq!(avr.data(TCNT2), before);
    // From the next edge, what it counts.
    while avr.ticks() <= tosc_edge(e + 2) {
        avr.step().unwrap();
    }
    assert_eq!(avr.data(TCNT2), 2);
    let (mut avr, _) = woken_by_timer2(0b000);
    avr.step().unwrap();
    assert_eq!(avr.register(18), 0);
}

// --- BODS: the BOD turned off while asleep (§10.2, §10.11.2, C8) ---

const MCUCR: u16 = 0x55;
const BODS: u8 = 0x40;
const BODSE: u8 = 0x20;
const GPIOR0: u16 = 0x3e;

#[test]
fn bods_is_set_by_its_timed_sequence_and_clears_itself_three_cycles_later() {
    // BODS and BODSE (a store ending at cycle 3) open a four-cycle window, where BODSE
    // reads 1; BODS alone in it (ending at 6) sets BODS, which reads 1 for three cycles,
    // to 9 (C8).
    let mut avr = chip(&[(MCUCR, BODS | BODSE), (MCUCR, BODS)], &[]);
    assert_eq!(
        reads(&mut avr, MCUCR, &[3, 4, 6, 7, 8, 9, 10]),
        [BODSE, BODSE, BODS, BODS, BODS, 0, 0]
    );
    // After the window (it closed at 7, the store ends at 9), or with no first store:
    // BODS stays 0.
    for writes in [
        &[(MCUCR, BODS | BODSE), (GPIOR0, 0), (MCUCR, BODS)][..],
        &[(MCUCR, BODS)],
    ] {
        let mut avr = chip(writes, &[]);
        let end = 3 * writes.len() as u64;
        assert_eq!(
            reads(&mut avr, MCUCR, &[end, end + 1]),
            [0, 0],
            "{writes:?}"
        );
    }
    // The window's last cycle: BODS alone in a store ending at 7, where it closes, sets
    // BODS; one ending at 8 does not.
    for (nops, expected) in [(1, BODS), (2, 0)] {
        let mut words = vec![ldi(16, BODS | BODSE)];
        words.extend(sts(MCUCR, 16));
        words.extend(vec![nop(); nops]);
        words.push(ldi(17, BODS));
        words.extend(sts(MCUCR, 17));
        words.extend(vec![nop(); 10]);
        let mut avr = common::avr(&words);
        let end = 6 + nops as u64;
        assert_eq!(reads(&mut avr, MCUCR, &[end]), [expected], "{nops} NOPs");
    }
}

#[test]
fn bods_at_the_sleep_makes_the_wake_up_take_60_us() {
    // The watchdog's interrupt (its time-out at 512006), SMCR, BODS's sequence (ending at
    // 24), SEI, `nops` NOPs, SLEEP; a start-up of 6 CK. In the four deep modes a SLEEP
    // while BODS reads 1 turns the BOD off, and the wake-up takes 60 µs (1920 ticks at
    // 16 MHz) instead (§10.2: "approximately 60µs to ensure that the BOD is working
    // correctly"), then the halt and the entry. In Idle and ADC Noise Reduction BODS does
    // nothing (Table 10-1); a SLEEP at 30 comes after BODS cleared itself.
    let bod_off = 512006 + 1920 + 16;
    for (mode, nops, expected) in [
        (POWER_DOWN, 0, bod_off),
        (POWER_SAVE, 0, bod_off),
        (STANDBY, 0, bod_off),
        (EXT_STANDBY, 0, bod_off),
        (POWER_DOWN, 2, 512006 + 12 + 16),
        (0b000, 0, 512006 + 16),
        (ADC_NR, 0, 512006 + 16),
    ] {
        let mut tail = vec![sei()];
        tail.extend(vec![nop(); nops]);
        tail.push(sleep());
        let mut avr = sleeper(
            &[
                (WDTCSR, WDIE),
                (SMCR, smcr(mode)),
                (MCUCR, BODS | BODSE),
                (MCUCR, BODS),
            ],
            &tail,
            &[WDT_VECTOR],
        );
        avr.set_power_down_start_up(6);
        assert_eq!(entered(&mut avr, 100).map(|(v, _)| v), Some(WDT_VECTOR));
        assert_eq!(avr.ticks(), expected, "mode {mode:03b}, {nops} NOPs");
    }
    // At 7.3728 MHz the 60 µs are 884.736 ticks: 885, the next even tick 886, so that the
    // clock runs again at a source edge. The watchdog's 16 ms are 235 930 ticks: its
    // time-out at 235 936, the clock at 236 822, the entry's end at 236 838.
    let mut avr = sleeper(
        &[
            (WDTCSR, WDIE),
            (SMCR, smcr(POWER_DOWN)),
            (MCUCR, BODS | BODSE),
            (MCUCR, BODS),
        ],
        &[sei(), sleep()],
        &[WDT_VECTOR],
    );
    avr.set_clock_hz(7.3728e6);
    avr.set_power_down_start_up(6);
    assert_eq!(entered(&mut avr, 100).map(|(v, _)| v), Some(WDT_VECTOR));
    assert_eq!(avr.ticks(), 236_838);
}

#[test]
fn the_twi_address_watch_is_not_modeled() {
    // TWEN and TWEA: in a mode that stops clkIO, the TWI would wake the chip on its address
    // (answer 6 of the 7g2a plan). In ADC NR too.
    for mode in [ADC_NR, POWER_DOWN, POWER_SAVE, STANDBY, EXT_STANDBY] {
        let mut avr = chip(&[(TWCR, 0x44), (SMCR, smcr(mode))], &[sleep()]);
        match error(&mut avr) {
            AvrError::NotModeled { what, .. } => assert!(what.contains("address"), "{what}"),
            e => panic!("mode {mode:03b}: {e:?}"),
        }
    }
    // In Idle clkIO runs, and the TWI with it: SLEEP sleeps.
    let mut avr = chip(&[(TWCR, 0x44), (SMCR, smcr(0b000))], &[sleep()]);
    for _ in 0..10 {
        avr.step().unwrap();
    }
    assert!(avr.is_sleeping());
}
