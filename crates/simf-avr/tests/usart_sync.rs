//! USART0's synchronous mode (DS40002061B §20.3.3–20.3.4) and its Master SPI mode, MSPIM
//! (§21), without a circuit: on its own, from reset and undivided, cycle k spans ticks
//! 2k to 2k + 2.
//!
//! The rules under test (the user's answers and the rulings of the 7f plan):
//! - Synchronous master (UMSEL0 = 01, DDRD4 = 1): the transmitter's clock is every
//!   second tick of the baud rate counter (Figure 20-2's /2), so a bit lasts 2·(UBRR0 + 1)
//!   cycles. A frame starts at the first such clock after the UDR0 write, as the
//!   asynchronous one does. XCK runs only while a frame is sent and idles at UCPOL0's
//!   level: data changes on the edge leaving it (rising with UCPOL0 = 0) and is sampled
//!   on the edge back (Table 20-12), at the counter's tick between.
//! - Synchronous slave (DDRD4 = 0): XCK's edges come through the synchronizer and the
//!   edge detector: an edge acts one cycle after the first sample that sees it (an
//!   edge at cycle c acts at c + 2), "a two CPU clock period delay" (§20.3.3). An XCK
//!   period of four cycles or less is an error ("fXCK < fOSC/4").
//! - Synchronous reception: a 0 sampled while idle is a start bit; then the data bits,
//!   the parity bit and the first stop bit, one a sampling edge.
//! - MSPIM: a byte written while the shift register is empty moves into it at once
//!   (UDRE0 stays set) and its first XCK edge comes at the counter's next tick; XCK
//!   then changes at each tick, idle at UCPOL0's level; Table 21-2 gives the sampling
//!   and setup edges. RXC0 sets at the last sampling edge, TXC0 at the 16th edge, where
//!   a waiting byte follows with no gap; TXD goes back high when nothing follows.

mod common;

use common::timing::*;
use common::*;
use simf_avr::{Avr, AvrError, Drive, Pin};

const DDRD: u16 = 0x2a;
const UCSR0A: u16 = 0xc0;
const UCSR0B: u16 = 0xc1;
const UCSR0C: u16 = 0xc2;
const UBRR0L: u16 = 0xc4;
const UDR0: u16 = 0xc6;

const RXC0: u8 = 0x80;
const TXC0: u8 = 0x40;
const UDRE0: u8 = 0x20;
const RXEN0: u8 = 0x10;
const TXEN0: u8 = 0x08;
/// UCSR0C: synchronous, 8 bits, no parity, one stop bit; UCPOL0 is bit 0.
const SYNC_8N1: u8 = 0x46;
/// UCSR0C: Master SPI; UDORD0 (LSB first), UCPHA0, UCPOL0 are bits 2, 1, 0.
const MSPIM: u8 = 0xc0;

const RXD: Pin = Pin::d(0);
const TXD: Pin = Pin::d(1);
const XCK: Pin = Pin::d(4);
const HIGH: Drive = Drive::High;
const LOW: Drive = Drive::Low;

/// `ldi r16` + `sts` for each write (the k-th ends at cycle 3k).
fn stores(writes: &[(u16, u8)]) -> Vec<u16> {
    let mut words = Vec::new();
    for &(address, value) in writes {
        words.push(ldi(16, value));
        words.extend(sts(address, 16));
    }
    words
}

/// A processor that makes `writes`, then `tail`, then runs one instruction a cycle for
/// 10000 cycles; RXD is driven high and XCK low from the start.
fn usart(writes: &[(u16, u8)], tail: &[u16]) -> Avr {
    let words = [stores(writes), tail.to_vec(), vec![nop(); 10000]].concat();
    let mut avr = avr(&words);
    avr.set_input(RXD, true, 0);
    avr.set_input(XCK, false, 0);
    avr
}

/// The levels of a frame of 8 data bits, no parity and one stop bit: start, LSB first,
/// stop.
fn frame_8n1(data: u8) -> Vec<bool> {
    let mut levels = vec![false];
    levels.extend((0..8).map(|k| data >> k & 1 != 0));
    levels.push(true);
    levels
}

/// The changes of a line that is high before and takes `levels[k]` at `at(k)`.
fn line(levels: &[bool], at: impl Fn(u64) -> u64) -> Vec<(u64, Drive)> {
    let mut out = Vec::new();
    let mut level = true;
    for (k, &l) in levels.iter().enumerate() {
        if l != level {
            out.push((at(k as u64), if l { HIGH } else { LOW }));
            level = l;
        }
    }
    out
}

/// The events of `avr` so far, at their cycles.
fn events(avr: &mut Avr) -> Vec<(u64, String)> {
    avr.take_events()
        .into_iter()
        .map(|(ticks, words)| (ticks / 2, words))
        .collect()
}

/// Drives `pin` with `level` from cycle `cycle`.
fn drive(avr: &mut Avr, pin: Pin, cycle: u64, level: bool) {
    avr.set_input(pin, level, 2 * cycle);
}

// --- Synchronous master ---

#[test]
fn a_synchronous_master_clocks_its_frame_out_on_xck() {
    // DDRD4 = 1 at 3; UBRR0 = 3 at 6: the counter ticks at 6 + 4c; the transmitter's
    // clocks at even c. UCSR0C at 9, TXEN0 at 12, UDR0 = 0x48 at 15: the frame starts at
    // 22 (c = 4), a bit every 8 cycles; each bit's change edge leaves UCPOL0's level, the
    // sampling edge 4 cycles later comes back. It ends at 102, where TXC0 sets.
    for ucpol in [0u8, 1] {
        let mut avr = usart(
            &[
                (DDRD, 0x10),
                (UBRR0L, 3),
                (UCSR0C, SYNC_8N1 | ucpol),
                (UCSR0B, TXEN0),
                (UDR0, 0x48),
            ],
            &[],
        );
        let idle = ucpol == 1;
        let level = |high: bool| if high { HIGH } else { LOW };
        let mut xck = vec![(3, LOW)];
        if idle {
            xck.push((9, HIGH));
        }
        for j in 0..10 {
            xck.push((22 + 8 * j, level(!idle)));
            xck.push((26 + 8 * j, level(idle)));
        }
        let mut txd = vec![(12, HIGH)];
        txd.extend(line(&frame_8n1(0x48), |k| 22 + 8 * k));
        run_to(&mut avr, 200);
        let all = avr.take_changes();
        assert_eq!(of(&all, XCK), xck, "UCPOL0 = {ucpol}");
        assert_eq!(of(&all, TXD), txd, "UCPOL0 = {ucpol}");
        assert_eq!(
            events(&mut avr),
            [(102, "USART0 sent 0x48 'H'".to_string())]
        );
        assert_eq!(avr.data(UCSR0A), TXC0 | UDRE0);
    }
}

#[test]
fn a_synchronous_master_samples_rxd_on_the_edge_back_to_idle() {
    // As above, receiving too: 0x5A on RXD, each bit from the change edge (22 + 8j);
    // sampled at 26 + 8j (XCK falling with UCPOL0 = 0, rising with 1), the stop bit at
    // 98, where the frame is received.
    for ucpol in [0u8, 1] {
        let mut avr = usart(
            &[
                (DDRD, 0x10),
                (UBRR0L, 3),
                (UCSR0C, SYNC_8N1 | ucpol),
                (UCSR0B, TXEN0 | RXEN0),
                (UDR0, 0x48),
            ],
            &[],
        );
        for (j, level) in frame_8n1(0x5a).into_iter().enumerate() {
            drive(&mut avr, RXD, 22 + 8 * j as u64, level);
        }
        assert_eq!(
            reads(&mut avr, UCSR0A, &[97, 98]),
            [UDRE0, RXC0 | UDRE0],
            "UCPOL0 = {ucpol}"
        );
        run_to(&mut avr, 200);
        assert_eq!(
            events(&mut avr),
            [
                (98, "USART0 received 0x5a 'Z'".to_string()),
                (102, "USART0 sent 0x48 'H'".to_string())
            ],
            "UCPOL0 = {ucpol}"
        );
    }
}

#[test]
fn a_waiting_byte_follows_with_no_gap_and_xck_runs_on() {
    // 'A' starts at 22; 'B', written once UDRE0 sets, starts as 'A' ends at 102: XCK's
    // change edges come every 8 cycles from 22 to 174, then it rests.
    let tail = [
        lds(17, UCSR0A).to_vec(),
        vec![sbrs(17, 5), rjmp(-4)],
        stores(&[(UDR0, b'B')]),
    ]
    .concat();
    let mut avr = usart(
        &[
            (DDRD, 0x10),
            (UBRR0L, 3),
            (UCSR0C, SYNC_8N1),
            (UCSR0B, TXEN0),
            (UDR0, b'A'),
        ],
        &tail,
    );
    run_to(&mut avr, 300);
    let rising: Vec<u64> = of(&avr.take_changes(), XCK)
        .into_iter()
        .filter(|&(_, d)| d == HIGH)
        .map(|(c, _)| c)
        .collect();
    assert_eq!(rising, (0..20).map(|j| 22 + 8 * j).collect::<Vec<_>>());
    assert_eq!(
        events(&mut avr),
        [
            (102, "USART0 sent 0x41 'A'".to_string()),
            (182, "USART0 sent 0x42 'B'".to_string())
        ]
    );
}

// --- Synchronous slave ---

#[test]
fn a_synchronous_slave_shifts_on_the_xck_edges_it_sees_two_cycles_late() {
    // UCSR0C at 3 (DDRD4 = 0: slave), RXEN0 | TXEN0 at 6, UDR0 = 0xA5 at 9. XCK from
    // outside: rising (change) at 100 + 20j, falling (sampling) at 110 + 20j; each acts
    // two cycles later. The frame of 0xA5 goes out from 102, a bit each 20 cycles; it
    // ends at the 11th change edge seen, 302. RXD carries 0x3C from 100, each bit from a
    // rising edge; its stop bit is sampled at 292.
    let mut avr = usart(
        &[(UCSR0C, SYNC_8N1), (UCSR0B, TXEN0 | RXEN0), (UDR0, 0xa5)],
        &[],
    );
    for j in 0..14 {
        drive(&mut avr, XCK, 100 + 20 * j, true);
        drive(&mut avr, XCK, 110 + 20 * j, false);
    }
    for (j, level) in frame_8n1(0x3c).into_iter().enumerate() {
        drive(&mut avr, RXD, 100 + 20 * j as u64, level);
    }
    run_to(&mut avr, 400);
    let mut txd = vec![(6, HIGH)];
    txd.extend(line(&frame_8n1(0xa5), |k| 102 + 20 * k));
    assert_eq!(of(&avr.take_changes(), TXD), txd);
    assert_eq!(
        events(&mut avr),
        [
            (292, "USART0 received 0x3c '<'".to_string()),
            (302, "USART0 sent 0xa5".to_string())
        ]
    );
    assert_eq!(avr.data(UCSR0A), RXC0 | TXC0 | UDRE0);
}

#[test]
fn a_slaves_change_inside_an_instruction_is_reported_when_that_instruction_ends() {
    // As above: XCK rising at 100 is seen at 101 and acts at 102, where the start bit of
    // 0xA5 goes out. The JMP from 100 to 103 reports it as it ends, not the instruction
    // after it: joined to a circuit, a change found a step late could lie behind what
    // the scheduler has committed.
    let tail = [vec![nop(); 91], jmp(102).to_vec()].concat();
    let mut avr = usart(&[(UCSR0C, SYNC_8N1), (UCSR0B, TXEN0), (UDR0, 0xa5)], &tail);
    drive(&mut avr, XCK, 100, true);
    drive(&mut avr, XCK, 110, false);
    run_to(&mut avr, 100);
    assert_eq!(avr.ticks(), 200);
    avr.step().unwrap();
    assert_eq!(avr.ticks(), 206);
    assert_eq!(of(&avr.take_changes(), TXD), [(6, HIGH), (102, LOW)]);
}

#[test]
fn an_xck_period_of_four_cycles_or_less_is_an_error() {
    // Rising edges 5 cycles apart run; 4 apart are an error ("fXCK < fOSC/4", §20.3.3).
    for (period, fails) in [(5u64, false), (4, true)] {
        let mut avr = usart(&[(UCSR0C, SYNC_8N1), (UCSR0B, RXEN0)], &[]);
        for j in 0..20 {
            drive(&mut avr, XCK, 100 + period * j, true);
            drive(&mut avr, XCK, 102 + period * j, false);
        }
        let error = (0..300).find_map(|_| avr.step().err());
        match (fails, error) {
            (false, None) => {}
            (true, Some(AvrError::Forbidden { what, .. })) => {
                assert!(what.contains("XCK"), "{what}");
            }
            (_, other) => panic!("a period of {period}: {other:?}"),
        }
    }
}

// --- Master SPI mode ---

/// The bits of `data` in the order MSPIM sends them: LSB first with UDORD0.
fn spi_bits(data: u8, lsb_first: bool) -> Vec<bool> {
    (0..8)
        .map(|j| {
            let k = if lsb_first { j } else { 7 - j };
            data >> k & 1 != 0
        })
        .collect()
}

#[test]
fn mspim_runs_each_of_table_21_2s_modes_in_both_bit_orders() {
    // DDRD4 = 1 at 3, UBRR0 = 3 at 6 (ticks at 6 + 4c), UCSR0C at 9, TXEN0 | RXEN0 at
    // 12, UDR0 = 0x96 at 15: XCK's 16 edges at 18 + 4(k - 1), the leading ones odd.
    // UCPHA0 = 0: sample on the leading edges (18 + 8j), set up on the trailing ones
    // (bit 0 at the load, 15); UCPHA0 = 1: set up on the leading, sample on the trailing
    // (22 + 8j). RXD carries 0x3C, each bit 4 cycles before its sample. The byte ends at
    // the 16th edge, 78 (TXC0); RXC0 at the last sample.
    for mode in 0u8..4 {
        for lsb_first in [false, true] {
            let (cpha, cpol) = (mode >> 1 & 1 == 1, mode & 1 == 1);
            let ucsr0c = MSPIM | u8::from(lsb_first) << 2 | mode;
            let mut avr = usart(
                &[
                    (DDRD, 0x10),
                    (UBRR0L, 3),
                    (UCSR0C, ucsr0c),
                    (UCSR0B, TXEN0 | RXEN0),
                    (UDR0, 0x96),
                ],
                &[],
            );
            let sample = |j: u64| if cpha { 22 + 8 * j } else { 18 + 8 * j };
            for (j, level) in spi_bits(0x3c, lsb_first).into_iter().enumerate() {
                drive(&mut avr, RXD, sample(j as u64) - 4, level);
            }
            run_to(&mut avr, 200);
            let all = avr.take_changes();
            let what = format!("mode {mode}, LSB first {lsb_first}");
            let level = |high: bool| if high { HIGH } else { LOW };
            let mut xck = vec![(3, LOW)];
            if cpol {
                xck.push((9, HIGH));
            }
            for k in 0..16 {
                let leading = k % 2 == 0;
                xck.push((18 + 4 * k, level(leading != cpol)));
            }
            assert_eq!(of(&all, XCK), xck, "{what}");
            // TXD: high from TXEN0; each bit from its setup; high again at the end.
            let bits = spi_bits(0x96, lsb_first);
            let setup = |j: u64| match (cpha, j) {
                (false, 0) => 15,
                (false, j) => 14 + 8 * j,
                (true, j) => 18 + 8 * j,
            };
            let mut levels = bits.clone();
            levels.push(true);
            let mut txd = vec![(12, HIGH)];
            let mut on = true;
            for (j, &l) in levels.iter().enumerate() {
                let at = if j == 8 { 78 } else { setup(j as u64) };
                if l != on {
                    txd.push((at, level(l)));
                    on = l;
                }
            }
            assert_eq!(of(&all, TXD), txd, "{what}");
            let last = sample(7);
            assert_eq!(
                events(&mut avr),
                [
                    (last, "USART0 received 0x3c '<'".to_string()),
                    (78, "USART0 sent 0x96".to_string())
                ],
                "{what}"
            );
        }
    }
}

#[test]
fn mspim_is_double_buffered_with_no_gap_between_bytes() {
    // 0x11 moves into the shift register at its write's end (15): UDRE0 stays set, so
    // 0x22 is written at once (18) and waits; it moves in at the 16th edge, 78 (UDRE0
    // sets), and its first edge follows at 82. TXC0 only at 142.
    let mut avr = usart(
        &[
            (DDRD, 0x10),
            (UBRR0L, 3),
            (UCSR0C, MSPIM),
            (UCSR0B, TXEN0),
            (UDR0, 0x11),
            (UDR0, 0x22),
        ],
        &[],
    );
    assert_eq!(
        reads(&mut avr, UCSR0A, &[16, 18, 77, 78, 141, 142]),
        [UDRE0, 0, 0, UDRE0, UDRE0, TXC0 | UDRE0]
    );
    run_to(&mut avr, 300);
    let edges: Vec<u64> = of(&avr.take_changes(), XCK)
        .into_iter()
        .skip(1)
        .map(|(c, _)| c)
        .collect();
    assert_eq!(edges, (0..32).map(|k| 18 + 4 * k).collect::<Vec<_>>());
    assert_eq!(
        events(&mut avr),
        [
            (78, "USART0 sent 0x11".to_string()),
            (142, "USART0 sent 0x22 '\"'".to_string())
        ]
    );
}

#[test]
fn mspim_loses_a_waiting_byte_at_the_next_bytes_first_sample() {
    // Four bytes back to back, as above (0x33 written at 81, once 0x22 moved in at 78;
    // 0x44 at 145): byte k's samples at 18 + 64k + 8j. RXD carries 0x00, 0x00, 0xFF,
    // 0xF0. The first two fill the FIFO (74, 138); the third waits (202) and is lost at
    // the fourth's first sample (210), with no flag and no event. UDR0 read at 240 frees
    // a place; the fourth moves in when complete (266). The next reads give 0x00, 0xF0.
    let tail = [
        vec![nop(); 60],
        stores(&[(UDR0, 0x33)]),
        vec![nop(); 61],
        stores(&[(UDR0, 0x44)]),
        vec![nop(); 95],
        lds(18, UDR0).to_vec(),
        vec![nop(); 58],
        lds(19, UDR0).to_vec(),
        lds(20, UDR0).to_vec(),
    ]
    .concat();
    let mut avr = usart(
        &[
            (DDRD, 0x10),
            (UBRR0L, 3),
            (UCSR0C, MSPIM),
            (UCSR0B, TXEN0 | RXEN0),
            (UDR0, 0x11),
            (UDR0, 0x22),
        ],
        &tail,
    );
    drive(&mut avr, RXD, 0, false);
    drive(&mut avr, RXD, 142, true);
    drive(&mut avr, RXD, 238, false);
    run_to(&mut avr, 320);
    assert_eq!([18, 19, 20].map(|r| avr.data(r)), [0x00, 0x00, 0xf0]);
    let received: Vec<(u64, String)> = events(&mut avr)
        .into_iter()
        .filter(|(_, w)| w.contains("received"))
        .collect();
    assert_eq!(
        received,
        [
            (74, "USART0 received 0x00".to_string()),
            (138, "USART0 received 0x00".to_string()),
            (266, "USART0 received 0xf0".to_string()),
        ]
    );
    assert!(avr.take_warnings().is_empty());
}

#[test]
fn mspim_without_ddrd4_warns_and_runs_with_no_clock_on_the_pin() {
    let mut avr = usart(
        &[(UBRR0L, 3), (UCSR0C, MSPIM), (UCSR0B, TXEN0), (UDR0, 0x5a)],
        &[],
    );
    run_to(&mut avr, 200);
    let all = avr.take_changes();
    assert_eq!(of(&all, XCK), []);
    assert_eq!(events(&mut avr), [(75, "USART0 sent 0x5a 'Z'".to_string())]);
    let warnings: Vec<String> = avr
        .take_warnings()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("DDRD4"), "{}", warnings[0]);
}
