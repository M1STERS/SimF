//! USART0 (DS40002061B §20), without a circuit: on its own, from reset and undivided,
//! cycle k spans ticks 2k to 2k + 2.
//!
//! The rules under test (the user's answers and the rulings of the 7f plan):
//! - The baud rate counter runs from the program's start and restarts at a UBRR0L
//!   write: it ticks every UBRR0 + 1 cycles after its last restart, the first a whole
//!   period after it. The transmitter's clock is every 16th tick (8th with U2X0),
//!   counted from the same restart.
//! - A frame's start bit begins at the first transmitter clock after the UDR0 write's
//!   end; each bit lasts one transmitter clock; UDRE0 clears at the write's end and sets
//!   when the frame starts; TXC0 sets at the end of the last stop bit, unless a byte
//!   waits, which follows with no gap.
//! - TXEN0 drives TXD (PD1) high from the write's end; cleared, it gives PD1 back once
//!   the transmitter is empty.

mod common;

use common::timing::*;
use common::*;
use simf_avr::{Avr, AvrError, Drive, Pin, Program};

// Data addresses.
const SMCR: u16 = 0x53;
const UCSR0A: u16 = 0xc0;
const UCSR0B: u16 = 0xc1;
const UCSR0C: u16 = 0xc2;
const UBRR0L: u16 = 0xc4;
const UBRR0H: u16 = 0xc5;
const UDR0: u16 = 0xc6;

// UCSR0A.
const TXC0: u8 = 0x40;
const UDRE0: u8 = 0x20;
const U2X0: u8 = 0x02;
// UCSR0B.
const TXCIE0: u8 = 0x40;
const UDRIE0: u8 = 0x20;
const TXEN0: u8 = 0x08;
const UCSZ02: u8 = 0x04;
const TXB80: u8 = 0x01;
/// UCSR0C as it resets: asynchronous, no parity, one stop bit, 8 bits.
const FORMAT_8N1: u8 = 0x06;

const TXD: Pin = Pin::d(1);
const HIGH: Drive = Drive::High;
const LOW: Drive = Drive::Low;
const FLOATING: Drive = Drive::Input { pull_up: false };

/// The levels of a frame, from its start bit to its last stop bit: start (low), `bits`
/// data bits of `data` LSB first, the parity bit (`Some(odd)`), `stops` stop bits.
fn frame(data: u16, bits: u32, parity: Option<bool>, stops: usize) -> Vec<bool> {
    let mut levels = vec![false];
    let data_bits: Vec<bool> = (0..bits).map(|k| data >> k & 1 != 0).collect();
    levels.extend(&data_bits);
    if let Some(odd) = parity {
        // "an exclusive-or of all the data bits. If odd parity is used, the result of
        // the exclusive or is inverted" (§20.4.1).
        let ones = data_bits.iter().filter(|&&b| b).count();
        levels.push((ones % 2 == 1) ^ odd);
    }
    levels.extend(std::iter::repeat_n(true, stops));
    levels
}

/// The changes of TXD for `levels` sent from cycle `start`, `bit` cycles a bit, the line
/// high before.
fn sent(start: u64, bit: u64, levels: &[bool]) -> Vec<(u64, Drive)> {
    let mut out = Vec::new();
    let mut level = true;
    for (i, &l) in levels.iter().enumerate() {
        if l != level {
            out.push((start + i as u64 * bit, if l { HIGH } else { LOW }));
            level = l;
        }
    }
    out
}

/// `count` NOPs.
fn nops(count: usize) -> Vec<u16> {
    vec![nop(); count]
}

/// `ldi r16` + `sts` for each write.
fn stores(writes: &[(u16, u8)]) -> Vec<u16> {
    let mut words = Vec::new();
    for &(address, value) in writes {
        words.push(ldi(16, value));
        words.extend(sts(address, 16));
    }
    words
}

/// Waits until UCSR0A has `bit` set: `lds r17, UCSR0A; sbrs r17, bit; rjmp back`.
fn wait_for(bit: u8) -> Vec<u16> {
    let mut words = lds(17, UCSR0A).to_vec();
    words.push(sbrs(17, bit));
    words.push(rjmp(-4));
    words
}

/// The events of `avr` so far, at their cycles.
fn events(avr: &mut Avr) -> Vec<(u64, String)> {
    avr.take_events()
        .into_iter()
        .map(|(ticks, words)| (ticks / 2, words))
        .collect()
}

// --- The transmitter's timing ---

#[test]
fn a_frame_starts_at_the_first_transmit_clock_after_the_write_and_a_bit_lasts_d_ubrr_plus_1() {
    // UBRR0L's write ends at cycle 6: the counter restarts there and the transmitter's
    // clocks come every D·(UBRR0 + 1) cycles after it, D = 16 (8 with U2X0). TXEN0's
    // write ends at 15, UDR0's at 18. 'H' = 0x48 (Table 20-1 rates at 16 MHz: 9600,
    // 115200 at UBRR0 8, 117647 at 16 with U2X0, 2 Mbps at 0 with U2X0).
    for (ubrr, u2x) in [(103u8, false), (8, false), (16, true), (0, true)] {
        let d = if u2x { 8 } else { 16 };
        let bit = d * (u64::from(ubrr) + 1);
        let mut avr = chip(
            &[
                (UBRR0H, 0),
                (UBRR0L, ubrr),
                (UCSR0A, if u2x { U2X0 } else { 0 }),
                (UCSR0C, FORMAT_8N1),
                (UCSR0B, TXEN0),
                (UDR0, b'H'),
            ],
            &[],
        );
        // The first transmitter clock after 18.
        let start = 6 + bit * (12 / bit + 1);
        let end = start + 10 * bit;
        let mut expected = vec![(15, HIGH)];
        expected.extend(sent(start, bit, &frame(0x48, 8, None, 1)));
        assert_eq!(
            changes(&mut avr, TXD, end + bit),
            expected,
            "UBRR0 = {ubrr}, U2X0 = {u2x}"
        );
        assert_eq!(
            events(&mut avr),
            [
                (
                    end,
                    format!("USART0 sends at {:.0} baud, 8N1", 16e6 / bit as f64)
                ),
                (end, "USART0 sent 0x48 'H'".to_string())
            ],
            "UBRR0 = {ubrr}, U2X0 = {u2x}"
        );
    }
}

#[test]
fn the_start_bit_waits_up_to_a_bit_for_the_transmit_clock() {
    // UBRR0 = 8 (a bit of 144 cycles) from the write ending at cycle 3: the
    // transmitter's clocks are at 147, 291 … UDR0 written by a store ending at 3 + 3 + n
    // (n NOPs between): the start bit is at the first clock after it.
    for n in [0usize, 100, 137, 138, 139, 200] {
        let words = [
            stores(&[(UBRR0L, 8), (UCSR0B, TXEN0)]),
            nops(n),
            stores(&[(UDR0, 0x00)]),
            nops(2000),
        ]
        .concat();
        let mut avr = avr(&words);
        let written = 6 + n as u64 + 3;
        let start = 3 + 144 * ((written - 3) / 144 + 1);
        let got = changes(&mut avr, TXD, start + 1);
        assert_eq!(got, [(6, HIGH), (start, LOW)], "{n} NOPs");
    }
}

#[test]
fn a_ubrr0l_write_restarts_the_counter_and_the_divider() {
    // UBRR0 = 8 written at 3, then again at 15: the transmitter's clock counts from 15,
    // so UDR0's write at 18 starts its frame at 15 + 144, not at 147.
    let mut avr = chip(
        &[
            (UBRR0L, 8),
            (UCSR0B, TXEN0),
            (UCSR0C, FORMAT_8N1),
            (UBRR0H, 0),
            (UBRR0L, 8),
            (UDR0, 0x00),
        ],
        &[],
    );
    assert_eq!(changes(&mut avr, TXD, 200), [(6, HIGH), (159, LOW)]);
}

#[test]
fn a_ubrr0h_write_acts_at_the_next_reload() {
    // UBRR0L = 0 at 3: a tick every cycle, at 4, 5, 6, 7 … UBRR0H = 1 at 6 is read when
    // the counter next reloads, after its tick at 7: from then on a tick every 257
    // cycles. The divider counts on: the 16th tick is at 7 + 12·257 = 3091, where the
    // frame of UDR0 (written at 12) starts, with bits of 16·257 cycles.
    let mut avr = chip(
        &[(UBRR0L, 0), (UBRR0H, 1), (UCSR0B, TXEN0), (UDR0, 0x00)],
        &[],
    );
    let got = changes(&mut avr, TXD, 3091 + 9 * 4112 + 1);
    assert_eq!(got, [(9, HIGH), (3091, LOW), (3091 + 9 * 4112, HIGH)]);
    assert_eq!(avr.data(UBRR0H), 1);
}

#[test]
fn udre0_clears_at_the_writes_end_and_sets_when_the_frame_starts() {
    // The UDR0 store runs from cycle 10 to 12; its frame starts at 147.
    let mut avr = chip(
        &[(UBRR0L, 8), (UCSR0B, TXEN0), (UCSR0A, 0), (UDR0, 0x41)],
        &[],
    );
    assert_eq!(
        reads(&mut avr, UCSR0A, &[10, 12, 146, 147]),
        [UDRE0, 0, 0, UDRE0]
    );
}

#[test]
fn txc0_sets_at_the_end_of_the_last_stop_bit_and_a_waiting_byte_follows_with_no_gap() {
    // 'A' written at 9 starts at 147; once UDRE0 sets (at 147), 'B' is written: it
    // waits, and starts as 'A' ends, at 147 + 1440. TXC0 sets only after 'B'.
    let words = [
        stores(&[(UBRR0L, 8), (UCSR0B, TXEN0), (UDR0, b'A')]),
        wait_for(5),
        stores(&[(UDR0, b'B')]),
        nops(4000),
    ]
    .concat();
    let mut avr = avr(&words);
    let (a, b, end) = (147, 147 + 1440, 147 + 2880);
    assert_eq!(
        reads(&mut avr, UCSR0A, &[a + 20, b, end]),
        [0, UDRE0, TXC0 | UDRE0]
    );
    let mut expected = vec![(6, HIGH)];
    expected.extend(sent(a, 144, &frame(0x41, 8, None, 1)));
    expected.extend(sent(b, 144, &frame(0x42, 8, None, 1)));
    assert_eq!(of(&avr.take_changes(), TXD), expected);
    assert_eq!(
        events(&mut avr),
        [
            (b, "USART0 sends at 111111 baud, 8N1".to_string()),
            (b, "USART0 sent 0x41 'A'".to_string()),
            // (Said once: the next byte goes the same way.)
            (end, "USART0 sent 0x42 'B'".to_string())
        ]
    );
}

#[test]
fn txc0_is_cleared_by_writing_one_to_it_and_kept_by_writing_zero() {
    // The frame of 0x00 written at 9 ends at 147 + 1440 = 1587. UCSR0A written with
    // TXC0 = 0, then 1.
    let words = [
        stores(&[(UBRR0L, 8), (UCSR0B, TXEN0), (UDR0, 0)]),
        nops(1600),
        stores(&[(UCSR0A, 0)]),
        nops(10),
        stores(&[(UCSR0A, TXC0)]),
        nops(10),
    ]
    .concat();
    let mut avr = avr(&words);
    assert_eq!(
        reads(&mut avr, UCSR0A, &[1600, 1613, 1626]),
        [TXC0 | UDRE0, TXC0 | UDRE0, UDRE0]
    );
}

#[test]
fn the_registers_reset_and_keep_what_the_datasheet_lets_a_write_leave() {
    // At reset UCSR0A = 0x20 (UDRE0) and UCSR0C = 0x06 (§20.11). Written with ones,
    // UCSR0A keeps U2X0 and MPCM0 (TXC0 is cleared by the 1, the others are read-only),
    // UCSR0B all but RXB80, UBRR0H its four low bits. (UCSR0C = 0x3F: odd parity, two
    // stop bits, 9 bits with UCSZ02, UCPOL0.)
    let mut avr = chip(
        &[
            (UCSR0A, 0xff),
            (UCSR0B, 0xff),
            (UCSR0C, 0x3f),
            (UBRR0H, 0xff),
            (UBRR0L, 0xff),
        ],
        &[],
    );
    let all = [UCSR0A, UCSR0B, UCSR0C, UBRR0L, UBRR0H, UDR0];
    assert_eq!(all.map(|a| avr.data(a)), [0x20, 0, 0x06, 0, 0, 0]);
    run_to(&mut avr, 15);
    assert_eq!(all.map(|a| avr.data(a)), [0x23, 0xfd, 0x3f, 0xff, 0x0f, 0]);
    avr.reset();
    assert_eq!(all.map(|a| avr.data(a)), [0x20, 0, 0x06, 0, 0, 0]);
}

#[test]
fn the_chip_gives_its_events_to_the_scheduler_with_their_ticks() {
    use common::circuit::{FAST, FAST_START, MHZ16, powered, run_to};
    use simf_mcu::Mcu;

    // From the start (tick 40, two ticks a cycle): UBRR0L = 0 ends at cycle 3, TXEN0 at
    // 6, UDR0 at 9. A transmitter clock every 16 cycles from 3: the frame runs from 19
    // for 160 cycles, to cycle 179.
    let words = [
        stores(&[(UBRR0L, 0), (UCSR0B, TXEN0), (UDR0, b'H')]),
        vec![rjmp(-1)],
    ]
    .concat();
    let mut chip = powered(&Program::from_words(&words), FAST, MHZ16);
    run_to(&mut chip, FAST_START + 400);
    let mut out = Vec::new();
    chip.take_events(&mut out);
    assert_eq!(
        out,
        [
            (
                FAST_START + 2 * 179,
                "USART0 sends at 1000000 baud, 8N1".to_string()
            ),
            (FAST_START + 2 * 179, "USART0 sent 0x48 'H'".to_string())
        ]
    );
    chip.take_events(&mut out);
    assert_eq!(out.len(), 2, "taken once");
}

#[test]
fn a_change_of_rate_is_said_before_the_first_byte_sent_so() {
    use common::circuit::{CLKPR, FAST, FAST_START, MHZ16, powered, run_to};
    use simf_mcu::Mcu;
    // 'A' at UBRR0 = 0 (1 Mbaud), then U2X0 (2 Mbaud) for 'B' and 'C', then the CPU clock
    // halved (CLKPR) for 'D'.
    let words = [
        stores(&[(UBRR0L, 0), (UCSR0B, TXEN0), (UDR0, b'A')]),
        nops(200),
        stores(&[(UCSR0A, U2X0), (UDR0, b'B')]),
        nops(20),
        stores(&[(UDR0, b'C')]),
        nops(200),
        stores(&[(CLKPR, 0x80), (CLKPR, 0x01), (UDR0, b'D')]),
        vec![rjmp(-1)],
    ]
    .concat();
    let mut chip = powered(&Program::from_words(&words), FAST, MHZ16);
    run_to(&mut chip, FAST_START + 3000);
    let mut out = Vec::new();
    chip.take_events(&mut out);
    let words: Vec<&str> = out.iter().map(|(_, w)| w.as_str()).collect();
    assert_eq!(
        words,
        [
            "USART0 sends at 1000000 baud, 8N1",
            "USART0 sent 0x41 'A'",
            "USART0 sends at 2000000 baud, 8N1",
            "USART0 sent 0x42 'B'",
            "USART0 sent 0x43 'C'",
            "USART0 sends at 1000000 baud, 8N1",
            "USART0 sent 0x44 'D'",
        ]
    );
}

// --- Frame formats ---

#[test]
fn every_frame_format_is_sent_as_figure_20_4_draws_it() {
    // 5 to 9 data bits, no, even or odd parity, 1 or 2 stop bits; 0x1A5 (TXB80 = 1,
    // UDR0 = 0xA5), of which a 5- to 8-bit frame sends the low bits. UBRR0 = 8 at 3:
    // the frame of UDR0 (written at 12) starts at 147; TXEN0 drives TXD high from 9.
    for (ucsz, bits) in [(0u8, 5u32), (1, 6), (2, 7), (3, 8), (7, 9)] {
        for (upm, parity) in [(0u8, None), (2, Some(false)), (3, Some(true))] {
            for stops in [1usize, 2] {
                let ucsr0c = upm << 4 | u8::from(stops == 2) << 3 | (ucsz & 3) << 1;
                let ucsr0b = TXEN0 | ((ucsz >> 2) * UCSZ02) | TXB80;
                let mut avr = chip(
                    &[
                        (UBRR0L, 8),
                        (UCSR0C, ucsr0c),
                        (UCSR0B, ucsr0b),
                        (UDR0, 0xa5),
                    ],
                    &[],
                );
                let data = 0x1a5 & ((1 << bits) - 1);
                let levels = frame(data, bits, parity, stops);
                let end = 147 + 144 * levels.len() as u64;
                let mut expected = vec![(9, HIGH)];
                expected.extend(sent(147, 144, &levels));
                let what = format!("{bits} bits, UPM0 {upm}, {stops} stop bits");
                assert_eq!(changes(&mut avr, TXD, end + 200), expected, "{what}");
                let letter = parity.map_or('N', |odd| if odd { 'O' } else { 'E' });
                // A character is shown for 7- and 8-bit frames: 7 bits of 0xA5 are 0x25.
                let shown = match bits {
                    9 => format!("0x{data:03x}"),
                    7 => format!("0x{data:02x} '%'"),
                    _ => format!("0x{data:02x}"),
                };
                assert_eq!(
                    events(&mut avr),
                    [
                        (
                            end,
                            format!("USART0 sends at 111111 baud, {bits}{letter}{stops}")
                        ),
                        (end, format!("USART0 sent {shown}"))
                    ],
                    "{what}"
                );
            }
        }
    }
}

#[test]
fn the_event_shows_a_printable_byte_and_the_common_escapes() {
    for (byte, shown) in [
        (b'~', "0x7e '~'"),
        (b' ', "0x20 ' '"),
        (b'\n', "0x0a '\\n'"),
        (b'\r', "0x0d '\\r'"),
        (b'\t', "0x09 '\\t'"),
        (b'\'', "0x27 '\\''"),
        (b'\\', "0x5c '\\\\'"),
        (0x00, "0x00"),
        (0x7f, "0x7f"),
        (0xe9, "0xe9"),
    ] {
        let mut avr = chip(&[(UBRR0L, 0), (UCSR0B, TXEN0), (UDR0, byte)], &[]);
        run_to(&mut avr, 200);
        let got = events(&mut avr);
        assert_eq!(got.len(), 2, "{byte:#04x}");
        assert_eq!(got[1].1, format!("USART0 sent {shown}"));
    }
}

// --- Enabling and disabling ---

#[test]
fn txen0_cleared_with_a_frame_on_its_way_ends_it_then_gives_pd1_back() {
    // TXEN0 cleared at 12, as the frame of 0x00 (written at 9) waits for 147: it is sent
    // whole, and PD1 floats again (DDRD1 = PORTD1 = 0) at its end, 147 + 1440.
    let mut avr = chip(
        &[(UBRR0L, 8), (UCSR0B, TXEN0), (UDR0, 0x00), (UCSR0B, 0)],
        &[],
    );
    let got = changes(&mut avr, TXD, 2000);
    assert_eq!(
        got,
        [
            (6, HIGH),
            (147, LOW),
            (147 + 9 * 144, HIGH),
            (1587, FLOATING)
        ]
    );
    assert_eq!(avr.data(UCSR0B), 0);
}

#[test]
fn txen0_cleared_with_nothing_to_send_gives_pd1_back_at_once() {
    let mut avr = chip(&[(UCSR0B, TXEN0), (UCSR0B, 0)], &[]);
    assert_eq!(changes(&mut avr, TXD, 100), [(3, HIGH), (6, FLOATING)]);
}

// --- What the datasheet says is wrong ---

#[test]
fn reserved_settings_are_errors() {
    // UMSEL0 = 10 and UPM0 = 01 (Tables 20-8, 20-9); UCSZ0 = 100, 101, 110 (Table
    // 20-11), set by whichever register completes them.
    let cases: [(&[(u16, u8)], &str); 5] = [
        (&[(UCSR0C, 0x80 | FORMAT_8N1)], "UMSEL0"),
        (&[(UCSR0C, 0x10 | FORMAT_8N1)], "UPM0"),
        (&[(UCSR0C, 0x00), (UCSR0B, UCSZ02)], "UCSZ0"),
        (&[(UCSR0B, UCSZ02), (UCSR0C, 0x02)], "UCSZ0"),
        (&[(UCSR0C, 0x04), (UCSR0B, UCSZ02)], "UCSZ0"),
    ];
    for (writes, field) in cases {
        let mut avr = chip(writes, &[]);
        let error = (0..10).find_map(|_| avr.step().err());
        match error {
            Some(AvrError::Reserved { address, what }) => {
                assert_eq!(address, 2 * (3 * writes.len() as u32 - 2), "{field}");
                assert!(what.contains(field), "{what}");
            }
            other => panic!("{field}: {other:?}"),
        }
    }
}

/// The words of `avr`'s warnings.
fn warnings(avr: &mut Avr) -> Vec<String> {
    avr.take_warnings()
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn udr0_written_while_the_buffer_is_full_is_ignored_with_a_warning() {
    // 'A' at 9 waits for 147; 'B' at 12 finds UDRE0 = 0.
    let mut avr = chip(
        &[(UBRR0L, 8), (UCSR0B, TXEN0), (UDR0, b'A'), (UDR0, b'B')],
        &[],
    );
    run_to(&mut avr, 3000);
    assert_eq!(
        events(&mut avr),
        [
            (1587, "USART0 sends at 111111 baud, 8N1".to_string()),
            (1587, "USART0 sent 0x41 'A'".to_string())
        ]
    );
    let got = warnings(&mut avr);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].contains("UDR0") && got[0].contains("UDRE0"),
        "{}",
        got[0]
    );
}

#[test]
fn udr0_written_with_the_transmitter_off_is_ignored_with_a_warning() {
    let mut avr = chip(&[(UBRR0L, 8), (UDR0, b'A')], &[]);
    run_to(&mut avr, 2000);
    assert_eq!(events(&mut avr), []);
    assert_eq!(avr.data(UCSR0A), UDRE0);
    let got = warnings(&mut avr);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].contains("UDR0") && got[0].contains("TXEN0"),
        "{}",
        got[0]
    );
}

#[test]
fn a_warning_that_every_byte_would_repeat_is_given_once_a_run() {
    // A sketch that prints and never calls `Serial.begin`; then one that never looks at
    // UDRE0: 'A' waits in the buffer from 9 to 147, the others are ignored.
    let off = [(UBRR0L, 8), (UDR0, b'A'), (UDR0, b'B'), (UDR0, b'C')];
    let on = [(UCSR0B, TXEN0), (UDR0, b'A'), (UDR0, b'B'), (UDR0, b'C')];
    let mut avr = chip(&[&off[..], &on[..]].concat(), &[]);
    for _ in 0..2 {
        run_to(&mut avr, 100);
        let got = warnings(&mut avr);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[0].contains("TXEN0"), "{}", got[0]);
        assert!(got[1].contains("UDRE0"), "{}", got[1]);
        // A new run says it again.
        avr.reset();
    }
}

#[test]
fn a_change_of_rate_or_format_during_a_frame_warns_and_acts_at_once() {
    // The frame of 0x00 starts at 147 (UDRE0 sets). The loop polls UCSR0A at 9 + 5k:
    // at 149 it sees UDRE0, and the store of `register` ends at 156 (`lds` 2, `sbrs` 2
    // over the jump, `ldi` 1, `sts` 2).
    for (register, value) in [(UBRR0L, 3u8), (UCSR0A, U2X0), (UCSR0C, 0x0e)] {
        let words = [
            stores(&[(UBRR0L, 8), (UCSR0B, TXEN0), (UDR0, 0x00)]),
            wait_for(5),
            stores(&[(register, value)]),
            nops(3000),
        ]
        .concat();
        let mut avr = avr(&words);
        run_to(&mut avr, 3000);
        let got = warnings(&mut avr);
        assert_eq!(got.len(), 1, "{register:#x}: {got:?}");
        assert!(got[0].contains("during a frame"), "{}", got[0]);
        if register == UBRR0L {
            // The counter restarts at 156 with UBRR0 = 3: the transmitter's clocks come
            // at 156 + 64k, and the old one at 291 never does. The start bit began at
            // 147; data bit 0 at 220, …, data bit 7 at 220 + 7·64, the stop bit at
            // 220 + 8·64.
            let all = of(&avr.take_changes(), TXD);
            assert_eq!(all, [(6, HIGH), (147, LOW), (220 + 8 * 64, HIGH)]);
        }
    }
}

// --- Interrupts ---

/// As [`with_vectors`], with 3000 NOPs after `main` and a jump back to them, so that it
/// runs for thousands of cycles one instruction a cycle.
fn long_with_vectors(main: &[u16], handlers: &[(usize, &[u16])]) -> Avr {
    let mut words = vec![nop(); 0x40 + main.len() + 3000];
    words[0x40..0x40 + main.len()].copy_from_slice(main);
    words.push(rjmp(-3001));
    for &(vector, handler) in handlers {
        words[2 * vector..2 * vector + handler.len()].copy_from_slice(handler);
    }
    let mut avr = Avr::new(&Program::from_words(&words));
    avr.set_pc(0x40);
    avr
}

/// USART0's vectors by their program addresses in Table 12-6 (words 0x24, 0x26, 0x28):
/// the core numbers vector k at word 2k.
const USART_RX: usize = 0x24 / 2;
const USART_UDRE: usize = 0x26 / 2;
const USART_TX: usize = 0x28 / 2;

#[test]
fn the_transmit_complete_interrupt_comes_at_the_frames_end_and_clears_txc0() {
    // USART_TX (0x28) at 147 + 1440 = 1587, where TXC0 sets; entering it clears TXC0.
    let main = [
        stores(&[(UBRR0L, 8), (UCSR0B, TXEN0 | TXCIE0), (UDR0, 0x55)]),
        vec![sei()],
    ]
    .concat();
    let mut avr = long_with_vectors(&main, &[(USART_TX, &[reti()])]);
    assert_eq!(next_interrupt(&mut avr, 3000), (USART_TX, 1587));
    assert_eq!(avr.data(UCSR0A) & TXC0, 0);
}

#[test]
fn the_data_register_empty_interrupt_comes_as_long_as_udre0_is_set() {
    // UDRE0 is set from reset: with UDRIE0, USART_UDRE (0x26) at once, and again after
    // each RETI and one instruction, until UDR0 is written.
    let main = [
        stores(&[(UBRR0L, 8), (UCSR0B, TXEN0 | UDRIE0)]),
        vec![sei()],
    ]
    .concat();
    let mut avr = long_with_vectors(&main, &[(USART_UDRE, &[reti()])]);
    let (vector, first) = next_interrupt(&mut avr, 100);
    assert_eq!(vector, USART_UDRE);
    // 4 cycles to enter, the vector's RETI (4), one instruction (1).
    assert_eq!(next_interrupt(&mut avr, 100), (USART_UDRE, first + 9));
}

#[test]
fn the_data_register_empty_interrupt_waits_while_a_byte_waits_in_udr0() {
    // 'U' written at 9 waits in UDR0 until its frame starts at 147: UDRIE0 (12) and SEI
    // (13) bring USART_UDRE only then, when UDRE0 sets.
    let main = [
        stores(&[
            (UBRR0L, 8),
            (UCSR0B, TXEN0),
            (UDR0, 0x55),
            (UCSR0B, TXEN0 | UDRIE0),
        ]),
        vec![sei()],
    ]
    .concat();
    let mut avr = long_with_vectors(&main, &[(USART_UDRE, &[reti()])]);
    assert_eq!(next_interrupt(&mut avr, 200), (USART_UDRE, 147));
}

#[test]
fn the_transmit_complete_interrupt_wakes_the_chip_from_idle() {
    // SMCR = SE (Idle): asleep from the SLEEP after `sei`; TXC0 at 1587 wakes it, and
    // the entry ends 4 + 4 cycles later (§7.7: four more cycles from sleep). The step
    // that enters it began asleep, at the last change of TXD.
    let main = [
        stores(&[
            (UBRR0L, 8),
            (UCSR0B, TXEN0 | TXCIE0),
            (UDR0, 0x55),
            (SMCR, 0x01),
        ]),
        vec![sei(), sleep()],
    ]
    .concat();
    let mut avr = long_with_vectors(&main, &[(USART_TX, &[reti()])]);
    assert_eq!(next_interrupt(&mut avr, 3000).0, USART_TX);
    assert_eq!(avr.ticks() / 2, 1587 + 8);
}

// --- The receiver ---
//
// The rules under test (the user's answers and the plan's rulings):
// - RXD is read as PINx reads it: a sample taken at the counter's tick at cycle e reads
//   the level latched at the falling edge before e, so it sees a change at cycle c when
//   e > c. Every tick of the counter is a sample (16 a bit, 8 with U2X0).
// - Sample 1 is the first sample that reads low after one read high. A bit is the
//   majority of its samples 8, 9 and 10 (U2X0: 4, 5, 6); a start bit whose majority is
//   high is noise. The majority stands for the line's level after a bit, so a start can
//   follow a frame at the next sample, and a low line after a frame error waits for a
//   high sample first; after a rejected start the last sample does, so a line it read
//   low waits for a high sample too.
// - The frame is complete at its first stop bit's majority: it moves to the FIFO (two
//   frames, each with its RXB80, FE0, DOR0, UPE0), RXC0 sets, and the event is given.
//   A third frame waits in the shift register; a fourth start bit, once its majority
//   is low, loses it, and the next frame moved to the FIFO carries DOR0.

const RXC0: u8 = 0x80;
const FE0: u8 = 0x10;
const DOR0: u8 = 0x08;
const UPE0: u8 = 0x04;
const MPCM0: u8 = 0x01;
const RXCIE0: u8 = 0x80;
const RXEN0: u8 = 0x10;
const RXB80: u8 = 0x02;
const DDRD: u16 = 0x2a;
const PORTD: u16 = 0x2b;
const RXD: Pin = Pin::d(0);

/// A processor that makes `writes` (the k-th store ending at cycle 3k), then runs one
/// instruction a cycle for 16000 cycles; RXD is driven high from the start.
fn receiver(writes: &[(u16, u8)], tail: &[u16]) -> Avr {
    let words = [stores(writes), tail.to_vec(), nops(16000 - tail.len())].concat();
    let mut avr = avr(&words);
    avr.set_input(RXD, true, 0);
    avr
}

/// Drives RXD with `levels` from cycle `from`, `bit` cycles each, then high.
fn feed(avr: &mut Avr, from: u64, bit: u64, levels: &[bool]) {
    for (i, &level) in levels.iter().enumerate() {
        avr.set_input(RXD, level, 2 * (from + i as u64 * bit));
    }
    avr.set_input(RXD, true, 2 * (from + levels.len() as u64 * bit));
}

/// The first sample of a counter ticking every 9 cycles from cycle 3 (UBRR0 = 8 written
/// by the first store) that sees a change at cycle `c`.
fn first_sample(c: u64) -> u64 {
    3 + 9 * ((c - 3) / 9 + 1)
}

/// A frame of 8 data bits, no parity and one stop bit, with its stop bit `stop`.
fn frame_8n1(data: u16, stop: bool) -> Vec<bool> {
    let mut levels = frame(data, 8, None, 1);
    *levels.last_mut().unwrap() = stop;
    levels
}

/// The event of a byte received, at its cycle.
fn received(cycle: u64, words: &str) -> (u64, String) {
    (cycle, format!("USART0 received {words}"))
}

#[test]
fn a_frame_is_received_at_the_majority_of_its_first_stop_bit() {
    // UBRR0 = 8 from cycle 3: samples every 9 cycles. RXD falls at 100: sample 1 at
    // 102. The stop bit (bit 9) is decided at its sample 10 (6 with U2X0):
    // 102 + 9·(9·16 + 9), or 102 + 9·(9·8 + 5).
    for (u2x, samples, majority) in [(false, 16u64, 10u64), (true, 8, 6)] {
        let a = if u2x { U2X0 } else { 0 };
        let mut avr = receiver(&[(UBRR0L, 8), (UCSR0A, a), (UCSR0B, RXEN0)], &[]);
        assert_eq!(first_sample(100), 102);
        feed(&mut avr, 100, 9 * samples, &frame_8n1(0x48, true));
        let at = 102 + 9 * (9 * samples + majority - 1);
        assert_eq!(
            reads(&mut avr, UCSR0A, &[at - 1, at]),
            [UDRE0 | a, RXC0 | UDRE0 | a],
            "U2X0 = {u2x}"
        );
        assert_eq!(events(&mut avr), [received(at, "0x48 'H'")], "U2X0 = {u2x}");
        // Looking does not take it.
        assert_eq!(avr.data(UDR0), 0x48);
        assert_eq!(avr.data(UCSR0A), RXC0 | UDRE0 | a);
    }
}

#[test]
fn reading_udr0_takes_the_byte_and_an_empty_udr0_gives_it_again() {
    // RXC0 sets at 1479; the loop sees it, then UDR0 is read twice and UCSR0A once.
    let tail = [
        wait_for(7),
        lds(18, UDR0).to_vec(),
        lds(19, UDR0).to_vec(),
        lds(20, UCSR0A).to_vec(),
    ]
    .concat();
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &tail);
    feed(&mut avr, 100, 144, &frame_8n1(0x48, true));
    run_to(&mut avr, 1600);
    assert_eq!([18, 19, 20].map(|r| avr.data(r)), [0x48, 0x48, UDRE0]);
}

#[test]
fn rxen0_makes_pd0_an_input_whose_pull_up_portd0_gives() {
    // DDRD0 = PORTD0 = 1 (an output driving high) until RXEN0 at 9; cleared at 12.
    let mut avr = receiver(&[(DDRD, 1), (PORTD, 1), (UCSR0B, RXEN0), (UCSR0B, 0)], &[]);
    assert_eq!(
        changes(&mut avr, RXD, 100),
        [
            (3, LOW),
            (6, HIGH),
            (9, Drive::Input { pull_up: true }),
            (12, HIGH)
        ]
    );
}

#[test]
fn each_bit_is_the_majority_of_its_three_middle_samples() {
    // 0x00: data bit 3 (bit 4) has its sample 9 at x = 102 + 9·(4·16 + 8). A glitch high
    // over sample 9 alone leaves it 0; one over samples 9 and 10, 1.
    let x = 102 + 9 * (4 * 16 + 8);
    for (until, byte) in [(x + 1, "0x00"), (x + 10, "0x08")] {
        let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &[]);
        feed(&mut avr, 100, 144, &frame_8n1(0x00, true));
        avr.set_input(RXD, true, 2 * (x - 1));
        avr.set_input(RXD, false, 2 * until);
        run_to(&mut avr, 2000);
        assert_eq!(events(&mut avr), [received(1479, byte)]);
    }
}

#[test]
fn a_start_bit_whose_majority_is_high_is_noise() {
    // Low from 100 for 45 cycles: samples 1 to 5 low, 8 to 10 high. Nothing is
    // received; a frame from 2000 is (sample 1 at 2001).
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &[]);
    avr.set_input(RXD, false, 200);
    avr.set_input(RXD, true, 290);
    feed(&mut avr, 2000, 144, &frame_8n1(0x41, true));
    run_to(&mut avr, 1900);
    assert_eq!(avr.data(UCSR0A), UDRE0);
    run_to(&mut avr, 4000);
    assert_eq!(first_sample(2000), 2001);
    assert_eq!(events(&mut avr), [received(2001 + 1377, "0x41 'A'")]);
}

#[test]
fn a_line_still_low_after_a_rejected_start_waits_for_a_high_sample() {
    // Low from 100 (sample 1 at 102, sample k at 102 + 9(k − 1)); high from 160 to 178,
    // over samples 8 (165) and 9 (174); low from 178, over 10 (183) and 11 (192), until
    // 2000. The start is noise (two of three high), and as sample 10 read low the
    // receiver waits for a high sample before the next start (§20.8.1: "the next high to
    // low-transition"): nothing until 'A' from 3000 (sample 1 at 3009).
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &[]);
    avr.set_input(RXD, false, 200);
    avr.set_input(RXD, true, 320);
    avr.set_input(RXD, false, 356);
    avr.set_input(RXD, true, 4000);
    feed(&mut avr, 3000, 144, &frame_8n1(0x41, true));
    run_to(&mut avr, 5000);
    assert_eq!(first_sample(3000), 3009);
    assert_eq!(events(&mut avr), [received(3009 + 1377, "0x41 'A'")]);
}

#[test]
fn a_low_stop_bit_is_a_frame_error_and_a_break_is_one_frame() {
    // A frame whose stop bit is low: FE0 with it.
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &[]);
    feed(&mut avr, 100, 144, &frame_8n1(0x48, false));
    run_to(&mut avr, 1479);
    assert_eq!(avr.data(UCSR0A), RXC0 | UDRE0 | FE0);
    assert_eq!(events(&mut avr), [received(1479, "0x48 'H' (frame error)")]);
    // A break (low for 30 bits): one frame of 0x00 with FE0, then nothing until the line
    // has been high; then a frame from 6000 is received (sample 1 at 6006).
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &[]);
    avr.set_input(RXD, false, 200);
    avr.set_input(RXD, true, 2 * (100 + 30 * 144));
    feed(&mut avr, 6000, 144, &frame_8n1(0x42, true));
    run_to(&mut avr, 8000);
    assert_eq!(first_sample(6000), 6006);
    assert_eq!(
        events(&mut avr),
        [
            received(1479, "0x00 (frame error)"),
            received(6006 + 1377, "0x42 'B'")
        ]
    );
}

#[test]
fn a_break_with_no_change_after_it_is_received_all_the_same() {
    // RXD falls at 100 and stays low: the frame of 0x00 with FE0 at 1479, though no
    // change of RXD follows to bring the receiver up to date. Asleep in Idle, its
    // USART_RX wakes the chip there (entered 4 + 4 cycles later).
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &[]);
    avr.set_input(RXD, false, 200);
    run_to(&mut avr, 2000);
    assert_eq!(events(&mut avr), [received(1479, "0x00 (frame error)")]);
    let main = [
        stores(&[(UBRR0L, 8), (UCSR0B, RXEN0 | RXCIE0), (SMCR, 0x01)]),
        vec![sei(), sleep()],
    ]
    .concat();
    let mut avr = long_with_vectors(&main, &[(USART_RX, &[reti()])]);
    avr.set_input(RXD, true, 0);
    avr.set_input(RXD, false, 200);
    assert_eq!(next_interrupt(&mut avr, 3000).0, USART_RX);
    assert_eq!(avr.ticks() / 2, 1479 + 8);
}

#[test]
fn a_wrong_parity_bit_sets_upe0() {
    // Even parity (UPM0 = 10): 0x48 has two ones, so its parity bit is 0. The stop bit
    // is bit 10, decided at 102 + 9·(10·16 + 9).
    let at = 102 + 9 * (10 * 16 + 9);
    for (parity, flag, words) in [
        (false, 0, "0x48 'H'"),
        (true, UPE0, "0x48 'H' (parity error)"),
    ] {
        let mut avr = receiver(
            &[(UBRR0L, 8), (UCSR0C, 0x20 | FORMAT_8N1), (UCSR0B, RXEN0)],
            &[],
        );
        let mut levels = frame(0x48, 8, Some(false), 1);
        levels[9] = parity;
        feed(&mut avr, 100, 144, &levels);
        run_to(&mut avr, at);
        assert_eq!(avr.data(UCSR0A), RXC0 | UDRE0 | flag, "{words}");
        assert_eq!(events(&mut avr), [received(at, words)]);
    }
}

#[test]
fn the_fifo_keeps_each_frames_own_flags() {
    // A frame with a frame error, then a good one; read late: FE0 goes with the first.
    let tail = [
        nops(4000),
        lds(18, UCSR0A).to_vec(),
        lds(19, UDR0).to_vec(),
        lds(20, UCSR0A).to_vec(),
        lds(21, UDR0).to_vec(),
        lds(22, UCSR0A).to_vec(),
    ]
    .concat();
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &tail);
    feed(&mut avr, 100, 144, &frame_8n1(0x31, false));
    feed(&mut avr, 1700, 144, &frame_8n1(0x32, true));
    run_to(&mut avr, 4020);
    assert_eq!(
        [18, 19, 20, 21, 22].map(|r| avr.data(r)),
        [RXC0 | UDRE0 | FE0, 0x31, RXC0 | UDRE0, 0x32, UDRE0]
    );
}

#[test]
fn a_fourth_start_bit_loses_the_waiting_frame_and_the_next_one_carries_dor0() {
    // 'A' to 'D' back to back from 100 (1440 cycles each); UDR0 is read from 7006 on.
    // 'A' and 'B' fill the FIFO, 'C' waits, 'D''s start bit loses it; 'D' waits, and
    // moves to the FIFO, with DOR0, when the first read frees a place.
    let tail = [
        nops(7000),
        lds(18, UDR0).to_vec(),
        lds(19, UDR0).to_vec(),
        lds(22, UCSR0A).to_vec(),
        lds(20, UDR0).to_vec(),
        lds(21, UDR0).to_vec(),
    ]
    .concat();
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &tail);
    let levels: Vec<bool> = b"ABCD"
        .iter()
        .flat_map(|&c| frame_8n1(u16::from(c), true))
        .collect();
    feed(&mut avr, 100, 144, &levels);
    run_to(&mut avr, 7020);
    assert_eq!(
        [18, 19, 22, 20, 21].map(|r| avr.data(r)),
        [b'A', b'B', RXC0 | UDRE0 | DOR0, b'D', b'D']
    );
    assert_eq!(first_sample(1540), 1542);
    assert_eq!(
        events(&mut avr),
        [
            received(1479, "0x41 'A'"),
            received(1542 + 1377, "0x42 'B'"),
            received(7006, "0x44 'D' (data overrun before it)"),
        ]
    );
}

#[test]
fn three_frames_fit_two_in_the_fifo_and_one_waiting() {
    let tail = [
        nops(6000),
        lds(18, UDR0).to_vec(),
        lds(19, UDR0).to_vec(),
        lds(20, UCSR0A).to_vec(),
        lds(21, UDR0).to_vec(),
    ]
    .concat();
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &tail);
    let levels: Vec<bool> = b"ABC"
        .iter()
        .flat_map(|&c| frame_8n1(u16::from(c), true))
        .collect();
    feed(&mut avr, 100, 144, &levels);
    run_to(&mut avr, 6020);
    assert_eq!(
        [18, 19, 20, 21].map(|r| avr.data(r)),
        [b'A', b'B', RXC0 | UDRE0, b'C']
    );
    // 'C' moves to the FIFO at the first read, 6006.
    assert_eq!(
        events(&mut avr).last().unwrap(),
        &received(6006, "0x43 'C'")
    );
}

#[test]
fn a_frame_lost_at_a_start_bit_stays_lost_when_a_read_frees_a_place() {
    // 'A' to 'D' from 100, as above: 'D''s start bit (sample 1 at 4422, decided at 4503)
    // loses the waiting 'C'. UDR0 read at 5000 frees a place, but 'C' is gone: 'D' moves
    // to the FIFO when it is complete, at 4422 + 1377, with DOR0.
    let tail = [
        nops(4994),
        lds(18, UDR0).to_vec(),
        nops(2000),
        lds(19, UDR0).to_vec(),
        lds(20, UCSR0A).to_vec(),
        lds(21, UDR0).to_vec(),
    ]
    .concat();
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &tail);
    let levels: Vec<bool> = b"ABCD"
        .iter()
        .flat_map(|&c| frame_8n1(u16::from(c), true))
        .collect();
    feed(&mut avr, 100, 144, &levels);
    run_to(&mut avr, 7020);
    assert_eq!(first_sample(4420), 4422);
    assert_eq!(
        [18, 19, 20, 21].map(|r| avr.data(r)),
        [b'A', b'B', RXC0 | UDRE0 | DOR0, b'D']
    );
    assert_eq!(
        events(&mut avr),
        [
            received(1479, "0x41 'A'"),
            received(2919, "0x42 'B'"),
            received(4422 + 1377, "0x44 'D' (data overrun before it)"),
        ]
    );
}

#[test]
fn a_start_bit_just_after_rxen0_is_received() {
    // RXEN0's write ends at 6 with RXD high (the latch before it), and RXD falls at 7,
    // before the first sample, 12: that sample is the start bit's sample 1.
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &[]);
    assert_eq!(first_sample(7), 12);
    feed(&mut avr, 7, 144, &frame_8n1(0x41, true));
    run_to(&mut avr, 2000);
    assert_eq!(events(&mut avr), [received(12 + 1377, "0x41 'A'")]);
}

#[test]
fn a_ubrr0l_write_during_a_frame_keeps_its_place_in_the_bit() {
    // 'H' from 100: sample 1 at 102, the counter's tick 11 (at 3 + 9k). UBRR0 = 8 again
    // at 600 restarts the counter there: the frame's next samples come at 600 + 9k, 3
    // cycles later than they would have, and it is received at 1479 + 3.
    let tail = [nops(591), stores(&[(UBRR0L, 8)])].concat();
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &tail);
    feed(&mut avr, 100, 144, &frame_8n1(0x48, true));
    run_to(&mut avr, 2000);
    assert_eq!(events(&mut avr), [received(1482, "0x48 'H'")]);
}

#[test]
fn clearing_rxen0_flushes_the_fifo_and_loses_the_frame_on_its_way() {
    // 'A' is received at 1479; 0xFF follows at once (sample 1 at 1542). RXEN0 cleared at
    // 1600 flushes 'A' and loses 0xFF on its way. Set again at 1700 (the line is high,
    // 0xFF's data bits), it takes the frame from 4000 (sample 1 at 4008).
    let tail = [
        nops(1591),
        stores(&[(UCSR0B, 0)]),
        nops(97),
        stores(&[(UCSR0B, RXEN0)]),
    ]
    .concat();
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0B, RXEN0)], &tail);
    feed(&mut avr, 100, 144, &frame_8n1(0x41, true));
    feed(&mut avr, 1540, 144, &frame_8n1(0xff, true));
    feed(&mut avr, 4000, 144, &frame_8n1(0x43, true));
    assert_eq!(
        reads(&mut avr, UCSR0A, &[1597, 1600]),
        [RXC0 | UDRE0, UDRE0]
    );
    run_to(&mut avr, 6000);
    assert_eq!(first_sample(4000), 4008);
    assert_eq!(
        events(&mut avr),
        [
            received(1479, "0x41 'A'"),
            received(4008 + 1377, "0x43 'C'")
        ]
    );
}

#[test]
fn mpcm0_ignores_frames_whose_frame_type_bit_is_zero() {
    // 9 bits (UCSZ02 + UCSZ01:0 = 11): the ninth bit tells an address (1) from data (0).
    // Data 0x55 is ignored; address 0x122 is received, with RXB80 = 1.
    let mut avr = receiver(
        &[(UBRR0L, 8), (UCSR0A, MPCM0), (UCSR0B, RXEN0 | UCSZ02)],
        &[],
    );
    feed(&mut avr, 100, 144, &frame(0x055, 9, None, 1));
    feed(&mut avr, 2000, 144, &frame(0x122, 9, None, 1));
    run_to(&mut avr, 4000);
    assert_eq!(first_sample(2000), 2001);
    assert_eq!(
        events(&mut avr),
        [received(2001 + 9 * (10 * 16 + 9), "0x122")]
    );
    assert_eq!(avr.data(UCSR0A), RXC0 | UDRE0 | MPCM0);
    assert_eq!(avr.data(UCSR0B), RXEN0 | UCSZ02 | RXB80);
    // 8 bits: the first stop bit is the frame type. A data frame (stop bit 0) is
    // ignored, without a frame error.
    let mut avr = receiver(&[(UBRR0L, 8), (UCSR0A, MPCM0), (UCSR0B, RXEN0)], &[]);
    feed(&mut avr, 100, 144, &frame_8n1(0x55, false));
    feed(&mut avr, 2000, 144, &frame_8n1(0x22, true));
    run_to(&mut avr, 4000);
    assert_eq!(events(&mut avr), [received(2001 + 1377, "0x22 '\"'")]);
}

#[test]
fn frames_within_table_20_2s_range_are_received_and_beyond_it_are_not() {
    // UBRR0 = 103 (9600 Bd at 16 MHz): a bit of 1664 cycles. Table 20-2 (8 bits):
    // Rslow 95.36 %, Rfast 104.58 %; inside, at 95.41 % and 104.52 %, 0x48 is received.
    // 0x48's data bit 7 is 0: too slow (93.97 %), the stop bit's samples 8 and 9 fall in
    // it, a frame error; too fast (105.99 %), its samples 9 and 10 fall in the stop bit,
    // and the data is wrong. At several phases of the start bit against the samples.
    for (bit, inside, slow) in [
        (1744u64, true, true),
        (1592, true, false),
        (1770, false, true),
        (1570, false, false),
    ] {
        for phase in 0..8 {
            let from = 1000 + 13 * phase;
            let mut avr = chip(&[(UBRR0L, 103), (UCSR0B, RXEN0)], &[]);
            avr.set_input(RXD, true, 0);
            feed(&mut avr, from, bit, &frame_8n1(0x48, true));
            run_to(&mut avr, from + 12 * bit);
            let got = events(&mut avr);
            let what = format!("a bit of {bit} cycles from {from}: {got:?}");
            assert_eq!(got.len(), 1, "{what}");
            let words = &got[0].1;
            if inside {
                assert_eq!(words, "USART0 received 0x48 'H'", "{what}");
            } else if slow {
                assert!(words.ends_with("(frame error)"), "{what}");
            } else {
                assert!(
                    !words.contains("0x48") && !words.contains("error"),
                    "{what}"
                );
            }
        }
    }
}

#[test]
fn the_receive_complete_interrupt_wakes_the_chip_and_comes_while_rxc0_is_set() {
    // Asleep in Idle: RXC0 at 1479 wakes it into USART_RX (0x24; 4 + 4 cycles), whose
    // handler reads UDR0.
    let main = [
        stores(&[(UBRR0L, 8), (UCSR0B, RXEN0 | RXCIE0), (SMCR, 0x01)]),
        vec![sei(), sleep()],
    ]
    .concat();
    let handler = [lds(18, UDR0).to_vec(), vec![reti()]].concat();
    let mut avr = long_with_vectors(&main, &[(USART_RX, &handler)]);
    avr.set_input(RXD, true, 0);
    feed(&mut avr, 100, 144, &frame_8n1(0x48, true));
    assert_eq!(next_interrupt(&mut avr, 3000).0, USART_RX);
    assert_eq!(avr.ticks() / 2, 1479 + 8);
    run_to(&mut avr, 1600);
    assert_eq!(avr.data(18), 0x48);
    // Not read, RXC0 asks again after RETI and one instruction.
    let main = [
        stores(&[(UBRR0L, 8), (UCSR0B, RXEN0 | RXCIE0)]),
        vec![sei()],
    ]
    .concat();
    let mut avr = long_with_vectors(&main, &[(USART_RX, &[reti()])]);
    avr.set_input(RXD, true, 0);
    feed(&mut avr, 100, 144, &frame_8n1(0x48, true));
    assert_eq!(next_interrupt(&mut avr, 3000), (USART_RX, 1479));
    assert_eq!(next_interrupt(&mut avr, 100), (USART_RX, 1479 + 9));
}
