//! The Power Reduction Register (DS40002061B §10.9, PRR §10.11.3) and the timers it
//! stops, without a circuit.
//!
//! The rulings tested (the user's, 2026-11-29): PRTIMn freezes its timer: it counts no
//! clock (the clocks, T0/T1 edges and ICP1 captures of the frozen time are lost; the
//! prescalers run on); its registers (TCCRnx, TCNTn, OCRnx, ICR1, TIMSKn, TIFRn) read 0
//! and ignore writes, with a warning at the first access; its OCnx pins keep their
//! level and their hold on the port; a flag set before stays, and if enabled is served
//! and cleared by its vector; clearing PRTIMn resumes from the frozen state. PRTIM2 does
//! nothing while Timer2 runs asynchronously. The other bits are stored and do nothing.
//!
//! On its own, undivided, cycle k spans ticks 2k to 2k + 2; a write takes effect at the
//! end of its instruction; at N = 1 a timer counts at every edge after its write.

mod common;

use common::timing::*;
use common::*;
use simf_avr::{Avr, Drive, Pin, Step, Warning};

// Data addresses.
const TIFR0: u16 = 0x35;
const TIFR1: u16 = 0x36;
const DDRD: u16 = 0x2a;
const PORTD: u16 = 0x2b;
const GTCCR: u16 = 0x43;
const TCCR0A: u16 = 0x44;
const TCCR0B: u16 = 0x45;
const TCNT0: u16 = 0x46;
const PRR: u16 = 0x64;
const TIMSK0: u16 = 0x6e;
const TCCR1B: u16 = 0x81;
const TCNT1L: u16 = 0x84;
const TCCR2B: u16 = 0xb1;
const TCNT2: u16 = 0xb2;
const ASSR: u16 = 0xb6;

// PRR's bits.
const PRTWI: u8 = 0x80;
const PRTIM2: u8 = 0x40;
const PRTIM0: u8 = 0x20;
const PRTIM1: u8 = 0x08;
const PRSPI: u8 = 0x04;
const PRUSART0: u8 = 0x02;
const PRADC: u8 = 0x01;

/// TIMER0_OVF's vector (word 0x20).
const TIMER0_OVF: usize = 16;

/// A store of `value` to `address` with r17: three cycles.
fn store(address: u16, value: u8) -> Vec<u16> {
    let mut words = vec![ldi(17, value)];
    words.extend(sts(address, 17));
    words
}

fn nops(n: usize) -> Vec<u16> {
    vec![nop(); n]
}

/// The frozen-timer warnings among `avr`'s, by register.
fn frozen(avr: &mut Avr) -> Vec<(u64, &'static str, &'static str)> {
    avr.take_warnings()
        .into_iter()
        .filter_map(|w| match w {
            Warning::Frozen {
                ticks,
                register,
                peripheral,
            } => Some((ticks, register, peripheral)),
            _ => None,
        })
        .collect()
}

#[test]
fn prtimn_freezes_its_timer_which_then_reads_0_and_ignores_writes() {
    // Each timer at N = 1 from the write ending at cycle 3: TCNT = c − 3 at cycle c. PRR
    // stops it at cycle 6, with TCNT = 3. LDS of TCNT (cycle 6) reads 0 and warns; the
    // STS of 100 (ending at cycle 11) is lost; PRR = 0 at cycle 20 lets it count on
    // from 3 at the edges 21, 22 …
    for (tccrb, tcnt, bit, name, timer) in [
        (TCCR0B, TCNT0, PRTIM0, "TCNT0", "Timer/Counter0"),
        (TCCR1B, TCNT1L, PRTIM1, "TCNT1L", "Timer/Counter1"),
        (TCCR2B, TCNT2, PRTIM2, "TCNT2", "Timer/Counter2"),
    ] {
        let tail = [
            &lds(20, tcnt)[..],
            &store(tcnt, 100),
            &nops(6),
            &store(PRR, 0),
        ]
        .concat();
        let mut avr = chip(&[(tccrb, 1), (PRR, bit)], &tail);
        assert_eq!(
            reads(&mut avr, tcnt, &[4, 6, 11, 17, 20, 25]),
            [1, 0, 0, 0, 3, 8],
            "{name}"
        );
        assert_eq!(avr.register(20), 0, "{name}");
        // One warning for the timer, at the LDS (cycle 6), though it was accessed twice.
        assert_eq!(frozen(&mut avr), [(12, name, timer)], "{name}");
        assert_eq!(avr.data(PRR), 0);
    }
}

#[test]
fn a_frozen_timers_prescaler_runs_on() {
    // Timer0 at N = 8 from cycle 3: taps at 8, 16, 24 …. Frozen from cycle 6 to 20, the
    // taps 8 and 16 are lost: the first count is at 24.
    let tail = [nops(11), store(PRR, 0)].concat();
    let mut avr = chip(&[(TCCR0B, 2), (PRR, PRTIM0)], &tail);
    assert_eq!(reads(&mut avr, TCNT0, &[20, 23, 24, 32]), [0, 0, 1, 2]);
}

#[test]
fn a_frozen_timers_pins_keep_their_level_and_their_hold_on_the_port() {
    // OC0A toggling every cycle (CTC, OCR0A = 0, N = 1 from cycle 9): PD6 changes at
    // the edges 10, 11, 12, where PRR stops Timer0, high. Then PORTD6 = 1 (cycle 15)
    // changes nothing: OC0A still drives the pin. PRR = 0 at cycle 18: the toggles go
    // on from the edge 19, from high, to the edge 25 where the run stops (the NOP ending
    // there shows its change).
    let tail = [store(PORTD, 0x40), store(PRR, 0)].concat();
    let mut avr = chip(
        &[(DDRD, 0x40), (TCCR0A, 0x42), (TCCR0B, 1), (PRR, PRTIM0)],
        &tail,
    );
    let got = changes(&mut avr, Pin::d(6), 25);
    let mut wanted = vec![(3, Drive::Low)];
    for c in 10..=12 {
        wanted.push((c, if c % 2 == 0 { Drive::High } else { Drive::Low }));
    }
    for c in 19..=25 {
        wanted.push((c, if c % 2 == 0 { Drive::High } else { Drive::Low }));
    }
    assert_eq!(got, wanted);
}

#[test]
fn a_flag_set_before_the_freeze_is_served_and_cleared_by_its_vector() {
    // TCNT0 = 254, N = 1 from cycle 6: the overflow at the edge 8. TOIE0 is set and PRR
    // stops Timer0 at cycle 12, with TOV0 set; SEI (cycle 12): the interrupt is entered
    // at cycle 14 (one instruction after SEI), and clears TOV0. After PRR = 0 it reads
    // clear.
    let main = [
        &store(TCNT0, 254)[..],
        &store(TCCR0B, 1),
        &store(TIMSK0, 1),
        &store(PRR, PRTIM0),
        &[sei(), nop()],
        &store(PRR, 0),
    ]
    .concat();
    let mut avr = with_vectors(&main, &[(TIMER0_OVF, &[reti()])]);
    assert_eq!(next_interrupt(&mut avr, 20), (TIMER0_OVF, 14));
    for _ in 0..10 {
        assert_ne!(avr.step().unwrap(), Step::Interrupt(TIMER0_OVF));
    }
    assert_eq!(avr.data(TIFR0) & 1, 0);
}

#[test]
fn edges_and_captures_in_the_frozen_time_are_lost() {
    // Timer1 counting T1 (PD5) rising (CS = 7) from cycle 3, with ICES1, frozen from
    // cycle 6 to 40. T1 and ICP1 (PB0) rise at ticks 20, 60 and 100: the first two act
    // (2.5 to 3.5 cycles later) while Timer1 is frozen, and are lost; the rise at 100
    // (cycle 50) counts and captures.
    let tail = [nops(31), store(PRR, 0)].concat();
    let mut avr = chip(&[(TCCR1B, 0x47), (PRR, PRTIM1)], &tail);
    for t in [20, 60, 100] {
        for pin in [Pin::d(5), Pin::b(0)] {
            avr.set_input(pin, true, t);
            avr.set_input(pin, false, t + 10);
        }
    }
    run_to(&mut avr, 45);
    assert_eq!(avr.data(TCNT1L), 0);
    assert_eq!(avr.data(TIFR1) & 0x20, 0);
    run_to(&mut avr, 60);
    assert_eq!(avr.data(TCNT1L), 1);
    assert_eq!(avr.data(TIFR1) & 0x20, 0x20);
}

#[test]
fn a_capture_found_after_the_frozen_timer1_passed_its_edge_is_lost_too() {
    // Timer0 in CTC with OCR0A = 0 has an event every cycle, so Timer1 is brought up to
    // the end of each instruction; the program runs LPMs (3 cycles), so a rise of ICP1
    // inside one may be found after Timer1 passed its edge, and taken late. Frozen
    // (from cycle 12 to 45), it is lost all the same.
    let tail = [vec![lpm(); 10], store(PRR, 0)].concat();
    for rise in 26..80 {
        let mut avr = chip(
            &[
                (TCCR0A, 0x02),
                (TCCR0B, 0x01),
                (TCCR1B, 0x41),
                (PRR, PRTIM1),
            ],
            &tail,
        );
        avr.set_input(Pin::b(0), true, rise);
        avr.set_input(Pin::b(0), false, rise + 30);
        run_to(&mut avr, 60);
        assert_eq!(avr.data(TIFR1) & 0x20, 0, "a rise at {rise}");
    }
}

#[test]
fn prtim2_does_not_stop_the_asynchronous_timer2() {
    // P = 20 (edges at the cycles 10k): AS2 at cycle 3, TCCR2B latched at edge 2: TCNT2 =
    // k − 2 after edge k. PRTIM2 at cycle 9 changes nothing. AS2 cleared at cycle 45
    // (TCNT2 = 2): synchronous now, and frozen, from 2; AS2 again at cycle 63: running
    // asynchronously again, from 2, counting the edges 7, 8 ….
    let tail = [nops(33), store(ASSR, 0), nops(15), store(ASSR, 0x20)].concat();
    let mut avr = chip(&[(ASSR, 0x20), (TCCR2B, 1), (PRR, PRTIM2)], &tail);
    avr.set_timer_oscillator(20.0);
    assert_eq!(
        reads(&mut avr, TCNT2, &[30, 40, 42, 45, 59, 63, 70, 80]),
        [1, 2, 2, 0, 0, 2, 3, 4]
    );
    assert!(frozen(&mut avr).is_empty());
}

// --- The serial interfaces (the 7f plan's ruling C15: as a timer under PRTIMn) ---

const UCSR0A: u16 = 0xc0;
const UCSR0B: u16 = 0xc1;
const UBRR0L: u16 = 0xc4;
const UDR0: u16 = 0xc6;
const DDRB: u16 = 0x24;
const SPCR: u16 = 0x4c;
const SPSR: u16 = 0x4d;
const SPDR: u16 = 0x4e;
const TWBR: u16 = 0xb8;
const TWSR: u16 = 0xb9;
const TWCR: u16 = 0xbc;
const SMCR: u16 = 0x53;

/// The events of `avr` so far, at their cycles.
fn events(avr: &mut Avr) -> Vec<(u64, String)> {
    avr.take_events()
        .into_iter()
        .map(|(ticks, words)| (ticks / 2, words))
        .collect()
}

#[test]
fn prusart0_freezes_usart0_which_resumes_where_it_stopped() {
    // UBRR0 = 8 from cycle 3, TXEN0 at 6, 'A' at 9: its frame would start at 147. PRR
    // stops USART0 from 100 to 300: the counter stands still, so the frame starts 200
    // cycles late, at 347, and ends at 347 + 1440. UCSR0A read while frozen reads 0, with
    // one warning for the two reads; TXD holds high.
    let tail = [
        nops(88),
        store(PRR, PRUSART0),
        lds(20, UCSR0A).to_vec(),
        lds(21, UCSR0A).to_vec(),
        nops(193),
        store(PRR, 0),
    ]
    .concat();
    let mut avr = chip(&[(UBRR0L, 8), (UCSR0B, 0x08), (UDR0, b'A')], &tail);
    run_to(&mut avr, 2000);
    assert_eq!([20, 21].map(|r| avr.register(r)), [0, 0]);
    assert_eq!(frozen(&mut avr), [(200, "UCSR0A", "USART0")]);
    assert_eq!(
        events(&mut avr),
        [
            (1787, "USART0 sends at 111111 baud, 8N1".to_string()),
            (1787, "USART0 sent 0x41 'A'".to_string())
        ]
    );
    let txd: Vec<u64> = of(&avr.take_changes(), Pin::d(1))
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    assert_eq!(txd[..2], [6, 347]);
}

#[test]
fn prspi_freezes_spi_which_resumes_where_it_stopped() {
    // A master at fosc/128 from 9: SCK's edges at 9 + 64k. PRR stops SPI from 100 to
    // 300: SCK holds high (its first edge, 73) and the other edges come 200 cycles late;
    // SPIF at 9 + 1024 + 200. SPSR read while frozen reads 0, with a warning.
    let tail = [
        nops(88),
        store(PRR, PRSPI),
        lds(20, SPSR).to_vec(),
        nops(195),
        store(PRR, 0),
    ]
    .concat();
    let mut avr = chip(&[(DDRB, 0x2c), (SPCR, 0x53), (SPDR, 0x96)], &tail);
    run_to(&mut avr, 2000);
    assert_eq!(avr.register(20), 0);
    assert_eq!(frozen(&mut avr), [(200, "SPSR", "SPI")]);
    assert_eq!(
        events(&mut avr),
        [(1233, "SPI master sent 0x96, received 0x00".to_string())]
    );
    let sck: Vec<u64> = of(&avr.take_changes(), Pin::b(5))
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    assert_eq!(sck[..4], [3, 73, 337, 401]);
}

#[test]
fn prtwi_freezes_twi_which_resumes_where_it_stopped() {
    // TWBR = 2 (H = 10); START at 6: SCL would fall at 16 with 0x08. PRR stops TWI from 10
    // to 50: it falls 40 cycles late, at 56. TWSR read while frozen reads 0.
    let tail = [
        nops(1),
        store(PRR, PRTWI),
        lds(20, TWSR).to_vec(),
        nops(35),
        store(PRR, 0),
    ]
    .concat();
    let mut avr = chip(&[(TWBR, 2), (TWCR, 0xa4)], &tail);
    avr.set_input(Pin::c(4), true, 0);
    avr.set_input(Pin::c(5), true, 0);
    run_to(&mut avr, 100);
    assert_eq!(avr.register(20), 0);
    assert_eq!(frozen(&mut avr), [(20, "TWSR", "TWI")]);
    let scl = of(&avr.take_changes(), Pin::c(5));
    assert_eq!(scl, [(56, Drive::Low)]);
    assert_eq!(avr.data(TWSR), 0x08);
}

#[test]
fn spi_and_twi_wake_the_chip_from_idle() {
    // SPIE: a master transfer at fosc/4 from 9, SEI, SLEEP in Idle: SPIF at 41 wakes it
    // into SPI_STC (Table 12-6: word 0x22), entered 8 cycles later. TWIE: a START at 9
    // (TWBR = 2): TWINT at 19 wakes it into TWI (word 0x30).
    for (writes, vector, at) in [
        (
            vec![(SMCR, 0x01), (DDRB, 0x2c), (SPCR, 0xd0), (SPDR, 0x96)],
            0x22 / 2,
            12 + 32,
        ),
        (
            vec![(SMCR, 0x01), (TWBR, 2), (TWCR, 0xa5)],
            0x30 / 2,
            9 + 10,
        ),
    ] {
        let mut main = Vec::new();
        for &(address, value) in &writes {
            main.extend(store(address, value));
        }
        main.extend([sei(), sleep()]);
        let mut avr = with_vectors(&main, &[(vector, &[reti()])]);
        avr.set_input(Pin::c(4), true, 0);
        avr.set_input(Pin::c(5), true, 0);
        let mut entered = None;
        for _ in 0..200 {
            if let Step::Interrupt(v) = avr.step().unwrap() {
                entered = Some((v, avr.ticks() / 2));
                break;
            }
        }
        assert_eq!(entered, Some((vector, at + 8)), "vector {vector}");
    }
}

#[test]
fn prr_reads_back_its_bits_and_the_others_do_nothing() {
    // Bit 4 is reserved. The bits of the peripherals SimF does not model yet are stored,
    // without a warning (their own registers warn). GTCCR is the prescalers': it works
    // while the timers are frozen.
    let all = PRTWI | PRTIM2 | PRTIM0 | PRTIM1 | PRSPI | PRUSART0 | PRADC;
    let mut avr = chip(&[(PRR, 0xff), (GTCCR, 0x80)], &[]);
    run_to(&mut avr, 10);
    assert_eq!(avr.data(PRR), all);
    assert_eq!(all, 0xef);
    assert_eq!(avr.data(GTCCR), 0x80);
    assert!(avr.take_warnings().is_empty());
}
