//! TWI (DS40002061B §22), without a circuit: on its own, from reset and undivided, cycle
//! k spans ticks 2k to 2k + 2. The bus's pull-ups are inputs driven high from the start;
//! another device on the bus is inputs driven low; a line the chip pulls low reads low.
//!
//! The rules under test (the user's answers and the rulings of the 7f plan):
//! - Master: SCL's low and high halves are each H = (16 + 2·TWBR·4^TWPS)/2 cycles,
//!   counted from the cycle whose latch sees the SCL edge (so a line that rises late,
//!   held by a slave, lengthens the period); SDA changes H/2 into a low half and is
//!   sampled H/2 into a high half. A START from a free bus: SDA falls at the end of the
//!   write, SCL H later, with TWINT and 0x08. TWINT sets at the 9th SCL falling edge,
//!   and SCL is held low until it is cleared. A repeated START releases SDA mid-low
//!   and pulls it low mid-high (0x10); a STOP pulls SDA low mid-low and releases it
//!   mid-high, then TWSTO clears and TWINT stays 0.
//! - Slave: it follows SCL's edges as seen through the synchronizer (an edge at cycle
//!   c is seen at c + 1), reads SDA at each rising one, drives its ACK from the 8th
//!   falling edge to the 9th, where TWINT sets (SCL held low). A slave transmitter
//!   puts each bit on SDA as TWINT is cleared and after each falling edge.
//! - A START or STOP inside a byte is a bus error (0x00); a STOP or repeated START
//!   while addressed as a slave receiver is 0xA0. An SCL period under 16 CPU cycles
//!   seen by a slave is an error.

mod common;

use common::timing::*;
use common::*;
use simf_avr::{Avr, AvrError, Drive, Pin};

const TWBR: u16 = 0xb8;
const TWSR: u16 = 0xb9;
const TWAR: u16 = 0xba;
const TWDR: u16 = 0xbb;
const TWCR: u16 = 0xbc;
const TWAMR: u16 = 0xbd;

const TWINT: u8 = 0x80;
const TWEA: u8 = 0x40;
const TWSTA: u8 = 0x20;
const TWSTO: u8 = 0x10;
const TWWC: u8 = 0x08;
const TWEN: u8 = 0x04;

const SDA: Pin = Pin::c(4);
const SCL: Pin = Pin::c(5);
const LOW: Drive = Drive::Low;
const RELEASED: Drive = Drive::Input { pull_up: false };

/// A processor making each store (cycle, address, value), `ldi r16` + `sts` ending at
/// that cycle with NOPs between, then running NOPs; SDA and SCL pulled up from the
/// start.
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
    words.extend(vec![nop(); 6000]);
    let mut avr = avr(&words);
    avr.set_input(SDA, true, 0);
    avr.set_input(SCL, true, 0);
    avr
}

/// Drives `pin` from outside with `level` from cycle `cycle`.
fn drive(avr: &mut Avr, pin: Pin, cycle: u64, level: bool) {
    avr.set_input(pin, level, 2 * cycle);
}

/// The status codes the chip entered so far, with their cycles (from its events).
fn codes(avr: &mut Avr) -> Vec<(u64, u8)> {
    avr.take_events()
        .into_iter()
        .filter_map(|(ticks, words)| {
            let hex = words.strip_prefix("TWI 0x")?.get(..2)?;
            Some((ticks / 2, u8::from_str_radix(hex, 16).ok()?))
        })
        .collect()
}

/// A device on the bus pulls SDA low from `from` to `to` (an ACK, a 0 bit).
fn hold_sda(avr: &mut Avr, from: u64, to: u64) {
    drive(avr, SDA, from, false);
    drive(avr, SDA, to, true);
}

// --- Master ---
//
// TWBR = 2: a period of 20 cycles, H = 10, H/2 = 5. A byte whose TWINT is cleared at w:
// bit b's low half from w + 20b, SDA set at +5, SCL released at +10 (seen high at +11,
// its high half from +10), SDA sampled at +15, SCL pulled low at +20; the 9th bit ends
// at w + 180, where TWINT sets.

/// The changes of SCL for a byte whose TWINT is cleared at `w`: released and pulled low
/// each bit.
fn scl_of_byte(w: u64) -> Vec<(u64, Drive)> {
    (0..9)
        .flat_map(|b| [(w + 20 * b + 10, RELEASED), (w + 20 * b + 20, LOW)])
        .collect()
}

#[test]
fn a_master_transmitter_sends_start_address_data_and_stop() {
    // TWBR at 3; START at 6 (SDA low), SCL low at 16 with 0x08. SLA+W (0x50) from 33,
    // ACKed by the slave in its 9th bit (from 193): 0x18 at 213. Data 0x41 from 233,
    // ACKed (from 393): 0x28 at 413. STOP from 430: SDA low at 435, SCL released at
    // 440, SDA released at 445.
    let mut avr = program(&[
        (3, TWBR, 2),
        (6, TWCR, TWINT | TWSTA | TWEN),
        (30, TWDR, 0xa0),
        (33, TWCR, TWINT | TWEN),
        (230, TWDR, 0x41),
        (233, TWCR, TWINT | TWEN),
        (430, TWCR, TWINT | TWSTO | TWEN),
    ]);
    hold_sda(&mut avr, 199, 214);
    hold_sda(&mut avr, 399, 414);
    assert_eq!(reads(&mut avr, TWSR, &[15, 16]), [0xf8, 0x08]);
    // TWSTA stays until the program clears it (§22.9.2).
    assert_eq!(avr.data(TWCR), TWINT | TWSTA | TWEN);
    run_to(&mut avr, 600);
    let all = avr.take_changes();
    let mut scl = vec![(16, LOW)];
    scl.extend(scl_of_byte(33));
    scl.extend(scl_of_byte(233));
    scl.push((440, RELEASED));
    assert_eq!(of(&all, SCL), scl);
    // 0xA0 = 1010 0000, 0x41 = 0100 0001, MSB first; the ACK bits released.
    assert_eq!(
        of(&all, SDA),
        [
            (6, LOW),
            (38, RELEASED),
            (58, LOW),
            (78, RELEASED),
            (98, LOW),
            (198, RELEASED),
            (238, LOW),
            (258, RELEASED),
            (278, LOW),
            (378, RELEASED),
            (435, LOW),
            (445, RELEASED),
        ]
    );
    assert_eq!(codes(&mut avr), [(16, 0x08), (213, 0x18), (413, 0x28)]);
    assert_eq!(avr.data(TWSR), 0xf8);
    assert_eq!(avr.data(TWCR), TWEN, "TWSTO cleared, TWINT not set");
}

#[test]
fn a_master_keeps_its_timing_while_instructions_take_two_cycles() {
    // As above, with 2-cycle instructions (RJMP to the next word) from the TWINT clear
    // at 33, ending at odd cycles, or at even ones after a NOP: the master's own SCL and
    // SDA changes inside an instruction are seen as they happen, so the byte runs as
    // with NOPs and ends with 0x18 at 213.
    for nops in [0usize, 1] {
        // The stores end at 3 and 6, then (after the START's TWINT at 16) at 30 and 33.
        let store = |words: &mut Vec<u16>, address: u16, value: u8| {
            words.push(ldi(16, value));
            words.extend(sts(address, 16));
        };
        let mut words = Vec::new();
        store(&mut words, TWBR, 2);
        store(&mut words, TWCR, TWINT | TWSTA | TWEN);
        words.extend(vec![nop(); 21]);
        store(&mut words, TWDR, 0xa0);
        store(&mut words, TWCR, TWINT | TWEN);
        words.extend(vec![nop(); nops]);
        words.extend(vec![rjmp(0); 3000]);
        let mut avr = avr(&words);
        avr.set_input(SDA, true, 0);
        avr.set_input(SCL, true, 0);
        hold_sda(&mut avr, 199, 214);
        run_to(&mut avr, 300);
        let mut scl = vec![(16, LOW)];
        scl.extend(scl_of_byte(33));
        assert_eq!(of(&avr.take_changes(), SCL), scl, "{nops} NOPs");
        assert_eq!(codes(&mut avr), [(16, 0x08), (213, 0x18)], "{nops} NOPs");
    }
}

#[test]
fn the_events_tell_each_status_in_the_datasheets_words() {
    let mut avr = program(&[
        (3, TWBR, 2),
        (6, TWCR, TWINT | TWSTA | TWEN),
        (30, TWDR, 0xa0),
        (33, TWCR, TWINT | TWEN),
        (230, TWDR, 0x41),
        (233, TWCR, TWINT | TWEN),
    ]);
    hold_sda(&mut avr, 199, 214);
    run_to(&mut avr, 500);
    let words: Vec<String> = avr.take_events().into_iter().map(|e| e.1).collect();
    assert_eq!(
        words,
        [
            "TWI 0x08: A START condition has been transmitted",
            "TWI 0x18: SLA+W has been transmitted; ACK has been received (address 0x50 write)",
            "TWI 0x30: Data byte has been transmitted; NOT ACK has been received (data 0x41)",
        ]
    );
}

#[test]
fn a_master_gets_not_ack_codes_and_sends_a_repeated_start() {
    // No ACK for SLA+W: 0x20 at 213. A repeated START from 230: SDA released at 235,
    // SCL at 240, SDA low at 245 (SCL high), SCL low at 250 with 0x10.
    let mut avr = program(&[
        (3, TWBR, 2),
        (6, TWCR, TWINT | TWSTA | TWEN),
        (30, TWDR, 0xa0),
        (33, TWCR, TWINT | TWEN),
        (230, TWCR, TWINT | TWSTA | TWEN),
    ]);
    run_to(&mut avr, 300);
    assert_eq!(codes(&mut avr), [(16, 0x08), (213, 0x20), (250, 0x10)]);
    let all = avr.take_changes();
    let sda: Vec<_> = of(&all, SDA).into_iter().filter(|c| c.0 > 200).collect();
    assert_eq!(sda, [(245, LOW)], "released since the ACK bit at 198");
    let scl: Vec<_> = of(&all, SCL).into_iter().filter(|c| c.0 > 213).collect();
    assert_eq!(scl, [(240, RELEASED), (250, LOW)]);
}

#[test]
fn a_master_receiver_reads_bytes_and_acks_by_twea() {
    // SLA+R (0x50) ACKed: 0x40 at 213. Cleared with TWEA at 233: the slave sends 0x5A
    // (its 0 bits held low in their low halves) and the master ACKs: 0x50 at 413, TWDR
    // 0x5A. Cleared without TWEA at 433: 0xFF (the slave sends nothing), NOT ACK: 0x58
    // at 613.
    let mut avr = program(&[
        (3, TWBR, 2),
        (6, TWCR, TWINT | TWSTA | TWEN),
        (30, TWDR, 0xa1),
        (33, TWCR, TWINT | TWEN),
        (233, TWCR, TWINT | TWEA | TWEN),
        (433, TWCR, TWINT | TWEN),
    ]);
    hold_sda(&mut avr, 199, 214);
    for b in 0..8 {
        if 0x5a >> (7 - b) & 1 == 0 {
            hold_sda(&mut avr, 233 + 20 * b + 2, 233 + 20 * b + 22);
        }
    }
    assert_eq!(reads(&mut avr, TWDR, &[413]), [0x5a]);
    run_to(&mut avr, 700);
    assert_eq!(
        codes(&mut avr),
        [(16, 0x08), (213, 0x40), (413, 0x50), (613, 0x58)]
    );
    assert_eq!(avr.data(TWDR), 0xff);
    // The master's ACK: SDA low from its 9th bit's middle of low (398) to the next bit's
    // (438).
    let sda: Vec<_> = of(&avr.take_changes(), SDA)
        .into_iter()
        .filter(|c| c.0 > 230)
        .collect();
    assert_eq!(sda, [(398, LOW), (438, RELEASED)]);
}

#[test]
fn a_master_receivers_address_not_acked_is_0x48() {
    // SLA+R (0x50) with no slave answering: 0x48 at 213.
    let mut avr = program(&[
        (3, TWBR, 2),
        (6, TWCR, TWINT | TWSTA | TWEN),
        (30, TWDR, 0xa1),
        (33, TWCR, TWINT | TWEN),
    ]);
    run_to(&mut avr, 300);
    assert_eq!(codes(&mut avr), [(16, 0x08), (213, 0x48)]);
}

#[test]
fn a_stop_then_a_start_is_sent_with_both_bits() {
    // No ACK for SLA+W (0x20 at 213); TWSTA and TWSTO at 230: the STOP as above (SDA low
    // at 235, SCL released at 240, SDA released at 245), then a START on the free bus,
    // whose 0x08 follows; TWSTO clears.
    let mut avr = program(&[
        (3, TWBR, 2),
        (6, TWCR, TWINT | TWSTA | TWEN),
        (30, TWDR, 0xa0),
        (33, TWCR, TWINT | TWEN),
        (230, TWCR, TWINT | TWSTA | TWSTO | TWEN),
    ]);
    run_to(&mut avr, 400);
    let got = codes(&mut avr);
    assert_eq!(got[..2], [(16, 0x08), (213, 0x20)]);
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[2].1, 0x08, "{got:?}");
    assert!(got[2].0 > 245, "{got:?}");
    let all = avr.take_changes();
    let sda: Vec<_> = of(&all, SDA).into_iter().filter(|c| c.0 > 213).collect();
    assert_eq!(sda[..2], [(235, LOW), (245, RELEASED)]);
    assert_eq!(sda.get(2).map(|c| c.1), Some(LOW), "{sda:?}");
    assert_eq!(avr.data(TWCR) & TWSTO, 0);
}

#[test]
fn a_master_waiting_for_scl_to_rise_finds_it_high_when_prr_lets_it_go() {
    // As below, a slave holds SCL low from 40 (the master releases it at 43); PRTWI stops
    // TWI from 60 to 120, and the slave lets SCL go at 100, unseen. Let go at 120, the
    // master finds SCL high: its high half runs from 119, as for a rise seen at 120; SCL
    // low at 129, and the byte ends 76 cycles late (0x20 at 289; no ACK).
    const PRR: u16 = 0x64;
    let mut avr = program(&[
        (3, TWBR, 2),
        (6, TWCR, TWINT | TWSTA | TWEN),
        (30, TWDR, 0xa0),
        (33, TWCR, TWINT | TWEN),
        (60, PRR, 0x80),
        (120, PRR, 0),
    ]);
    drive(&mut avr, SCL, 40, false);
    drive(&mut avr, SCL, 100, true);
    run_to(&mut avr, 400);
    assert_eq!(codes(&mut avr), [(16, 0x08), (289, 0x20)]);
    let scl: Vec<_> = of(&avr.take_changes(), SCL).into_iter().take(4).collect();
    assert_eq!(
        scl,
        [(16, LOW), (43, RELEASED), (129, LOW), (139, RELEASED)]
    );
}

#[test]
fn a_slave_held_low_scl_stretches_the_masters_clock() {
    // The slave holds SCL low from 60 to 100 in bit 1 (whose low half starts at 53): the
    // master's release at 63 is seen only at 101; that high half runs from 100, and every
    // later edge comes 37 cycles late (0x18 at 250 instead of 213).
    let mut avr = program(&[
        (3, TWBR, 2),
        (6, TWCR, TWINT | TWSTA | TWEN),
        (30, TWDR, 0xa0),
        (33, TWCR, TWINT | TWEN),
    ]);
    drive(&mut avr, SCL, 60, false);
    drive(&mut avr, SCL, 100, true);
    hold_sda(&mut avr, 236, 251);
    run_to(&mut avr, 300);
    assert_eq!(codes(&mut avr), [(16, 0x08), (250, 0x18)]);
}

// --- Slave ---

/// A master outside: START at `at` (SDA low, SCL high), SCL low at `at` + 20; then for
/// each byte's 9 bits (the 9th released for the ACK), bit k's SDA from
/// `at + 30 + 40k`, SCL rising at `at + 40 + 40k` and falling at `at + 60 + 40k`.
/// Returns the cycle where the bytes end (the last falling edge).
fn master_outside(avr: &mut Avr, at: u64, bytes: &[u8]) -> u64 {
    drive(avr, SDA, at, false);
    drive(avr, SCL, at + 20, false);
    let mut k = 0;
    for &byte in bytes {
        for b in 0..9 {
            let bit = b == 8 || byte >> (7 - b) & 1 != 0;
            let t = at + 40 * k;
            drive(avr, SDA, t + 30, bit);
            drive(avr, SCL, t + 40, true);
            drive(avr, SCL, t + 60, false);
            k += 1;
        }
    }
    at + 20 + 40 * k
}

#[test]
fn a_slave_receiver_acks_its_address_and_data_then_sees_a_stop() {
    // TWAR = 0x50, TWEA. Address 0xA0 from 100: the 8th falling edge (at 440) is seen at
    // 441, where the slave pulls SDA low; the 9th (480) at 481: 0x60, SCL held low,
    // SDA released. Cleared at 500, a byte 0x3C from 500 (re-clocked by the master):
    // 0x80 at 861 with TWDR 0x3C. Cleared at 900; STOP (SDA rising, SCL high) at 960:
    // 0xA0 at 961.
    let mut avr = program(&[
        (3, TWAR, 0xa0),
        (6, TWCR, TWEA | TWEN),
        (500, TWCR, TWINT | TWEA | TWEN),
        (900, TWCR, TWINT | TWEA | TWEN),
    ]);
    master_outside(&mut avr, 100, &[0xa0]);
    // The master's second byte: its clock waits for SCL's release at 500.
    for b in 0..9u64 {
        let bit = b == 8 || 0x3c >> (7 - b) & 1 != 0;
        let t = 500 + 40 * b;
        drive(&mut avr, SDA, t + 10, bit);
        drive(&mut avr, SCL, t + 20, true);
        drive(&mut avr, SCL, t + 40, false);
    }
    drive(&mut avr, SDA, 880, false);
    drive(&mut avr, SCL, 940, true);
    drive(&mut avr, SDA, 960, true);
    run_to(&mut avr, 1000);
    assert_eq!(codes(&mut avr), [(481, 0x60), (861, 0x80), (961, 0xa0)]);
    assert_eq!(avr.data(TWDR), 0x3c);
    let all = avr.take_changes();
    assert_eq!(
        of(&all, SCL),
        [(481, LOW), (500, RELEASED), (861, LOW), (900, RELEASED)]
    );
    assert_eq!(
        of(&all, SDA),
        [(441, LOW), (481, RELEASED), (821, LOW), (861, RELEASED)]
    );
}

#[test]
fn a_slave_receivers_data_codes_follow_its_address_and_twea() {
    // As above: addressed by its own SLA+W (0x60) or a general call (0x70, TWGCE), then
    // a byte from 500, cleared with or without TWEA: ACKed, 0x80 or 0x90 (SDA low from
    // the 8th falling edge seen, 821); not, 0x88 or 0x98 (SDA left alone).
    for (twar, address, twea, first, code) in [
        (0xa0u8, 0xa0u8, TWEA, 0x60u8, 0x80u8),
        (0xa0, 0xa0, 0, 0x60, 0x88),
        (0xa1, 0x00, TWEA, 0x70, 0x90),
        (0xa1, 0x00, 0, 0x70, 0x98),
    ] {
        let mut avr = program(&[
            (3, TWAR, twar),
            (6, TWCR, TWEA | TWEN),
            (500, TWCR, TWINT | twea | TWEN),
        ]);
        master_outside(&mut avr, 100, &[address]);
        for b in 0..9u64 {
            let bit = b == 8 || 0x3c >> (7 - b) & 1 != 0;
            let t = 500 + 40 * b;
            drive(&mut avr, SDA, t + 10, bit);
            drive(&mut avr, SCL, t + 20, true);
            drive(&mut avr, SCL, t + 40, false);
        }
        run_to(&mut avr, 900);
        let what = format!("TWAR {twar:#04x}, address {address:#04x}, TWEA {twea}");
        assert_eq!(codes(&mut avr), [(481, first), (861, code)], "{what}");
        assert_eq!(avr.data(TWDR), 0x3c, "{what}");
        let sda: Vec<_> = of(&avr.take_changes(), SDA)
            .into_iter()
            .filter(|c| c.0 > 500)
            .collect();
        let acked = if twea != 0 {
            vec![(821, LOW), (861, RELEASED)]
        } else {
            vec![]
        };
        assert_eq!(sda, acked, "{what}");
    }
}

#[test]
fn a_slave_transmitters_last_byte_acked_is_0xc8() {
    // As below, TWDR = 0x5A cleared at 503 without TWEA (the last byte): the master ACKs
    // it all the same, 0xC8.
    let mut avr = program(&[
        (3, TWAR, 0xa0),
        (6, TWCR, TWEA | TWEN),
        (500, TWDR, 0x5a),
        (503, TWCR, TWINT | TWEN),
    ]);
    master_outside(&mut avr, 100, &[0xa1]);
    for b in 0..9u64 {
        let t = 503 + 40 * b;
        drive(&mut avr, SCL, t + 20, true);
        drive(&mut avr, SCL, t + 40, false);
    }
    hold_sda(&mut avr, 833, 868);
    run_to(&mut avr, 1000);
    assert_eq!(codes(&mut avr), [(481, 0xa8), (864, 0xc8)]);
}

#[test]
fn a_slave_transmitter_sends_twdr_and_ends_on_not_ack() {
    // Address 0xA1 (read) from 100: 0xA8 at 481. TWDR = 0x5A, cleared at 503 with TWEA:
    // bit 7 (0) on SDA at once, SCL released; each next bit after a falling edge seen.
    // The master ACKs: 0xB8. Then TWDR = 0xC3 at 900, cleared at 903; the master does
    // not ACK: 0xC0.
    let mut avr = program(&[
        (3, TWAR, 0xa0),
        (6, TWCR, TWEA | TWEN),
        (500, TWDR, 0x5a),
        (503, TWCR, TWINT | TWEA | TWEN),
        (900, TWDR, 0xc3),
        (903, TWCR, TWINT | TWEA | TWEN),
    ]);
    master_outside(&mut avr, 100, &[0xa1]);
    // Two bytes clocked by the master from the releases at 503 and 903; it ACKs the
    // first (SDA low in its 9th bit) and not the second.
    for (from, ack) in [(503u64, true), (903, false)] {
        for b in 0..9u64 {
            let t = from + 40 * b;
            drive(&mut avr, SCL, t + 20, true);
            drive(&mut avr, SCL, t + 40, false);
        }
        if ack {
            hold_sda(&mut avr, from + 330, from + 365);
        }
    }
    run_to(&mut avr, 1400);
    assert_eq!(codes(&mut avr), [(481, 0xa8), (864, 0xb8), (1264, 0xc0)]);
    // 0x5A = 0101 1010: bit 7 at 503, the others after the falling edges seen at
    // 544 + 40k; released for the master's ACK after the 8th (824).
    let sda: Vec<_> = of(&avr.take_changes(), SDA)
        .into_iter()
        .filter(|c| (500..860).contains(&c.0))
        .collect();
    assert_eq!(
        sda,
        [
            (503, LOW),
            (544, RELEASED),
            (584, LOW),
            (624, RELEASED),
            (704, LOW),
            (744, RELEASED),
            (784, LOW),
            (824, RELEASED),
        ]
    );
}

#[test]
fn general_calls_and_twamr_widen_what_a_slave_answers() {
    // TWAR = 0x50 | TWGCE: address 0x00 (write) is a general call, 0x70.
    let mut avr = program(&[(3, TWAR, 0xa1), (6, TWCR, TWEA | TWEN)]);
    master_outside(&mut avr, 100, &[0x00]);
    run_to(&mut avr, 500);
    assert_eq!(codes(&mut avr), [(481, 0x70)]);
    // TWAMR masks address bits 0 and 1: 0x53 matches 0x50, 0x54 does not.
    for (address, expected) in [(0x53u8, vec![(481, 0x60)]), (0x54, vec![])] {
        let mut avr = program(&[(3, TWAR, 0xa0), (6, TWAMR, 0x06), (9, TWCR, TWEA | TWEN)]);
        master_outside(&mut avr, 100, &[address << 1]);
        run_to(&mut avr, 500);
        assert_eq!(codes(&mut avr), expected, "{address:#04x}");
    }
}

#[test]
fn a_slave_without_twea_does_not_answer() {
    let mut avr = program(&[(3, TWAR, 0xa0), (6, TWCR, TWEN)]);
    master_outside(&mut avr, 100, &[0xa0]);
    run_to(&mut avr, 500);
    assert_eq!(codes(&mut avr), []);
    assert_eq!(of(&avr.take_changes(), SDA), []);
}

#[test]
fn twdr_written_while_twint_is_clear_sets_twwc_and_is_discarded() {
    // At reset TWINT = 0: TWDR keeps 0xFF and TWWC sets. Once TWINT is set (the START,
    // 0x08 at 19), a write takes and clears TWWC.
    let mut avr = program(&[
        (3, TWDR, 0x12),
        (6, TWBR, 2),
        (9, TWCR, TWINT | TWSTA | TWEN),
        (30, TWDR, 0x34),
    ]);
    assert_eq!(reads(&mut avr, TWDR, &[3]), [0xff]);
    assert_eq!(avr.data(TWCR), TWWC);
    run_to(&mut avr, 30);
    assert_eq!(
        [TWDR, TWCR].map(|a| avr.data(a)),
        [0x34, TWINT | TWSTA | TWEN]
    );
}

#[test]
fn a_start_inside_a_byte_is_a_bus_error() {
    // Addressed (0x60 at 481) and receiving: a START (SDA falling, SCL high) in the
    // middle of the next byte is a bus error: 0x00 at once, the lines released.
    let mut avr = program(&[
        (3, TWAR, 0xa0),
        (6, TWCR, TWEA | TWEN),
        (500, TWCR, TWINT | TWEA | TWEN),
    ]);
    master_outside(&mut avr, 100, &[0xa0]);
    drive(&mut avr, SDA, 510, true);
    drive(&mut avr, SCL, 520, true);
    drive(&mut avr, SCL, 540, false);
    drive(&mut avr, SCL, 560, true);
    drive(&mut avr, SDA, 570, false);
    run_to(&mut avr, 700);
    assert_eq!(codes(&mut avr), [(481, 0x60), (571, 0x00)]);
    assert_eq!(avr.data(TWCR) & TWINT, TWINT);
}

#[test]
fn a_slave_needs_sixteen_cpu_cycles_an_scl_period() {
    // Rising edges 16 cycles apart run; 15 apart are an error (Table 29-14).
    for (period, fails) in [(16u64, false), (15, true)] {
        let mut avr = program(&[(3, TWAR, 0xa0), (6, TWCR, TWEA | TWEN)]);
        for k in 0..6 {
            drive(&mut avr, SCL, 100 + period * k, false);
            drive(&mut avr, SCL, 100 + period * k + 7, true);
        }
        let error = (0..400).find_map(|_| avr.step().err());
        match (fails, error) {
            (false, None) => {}
            (true, Some(AvrError::Forbidden { what, .. })) => {
                assert!(what.contains("SCL"), "{what}")
            }
            (_, other) => panic!("a period of {period}: {other:?}"),
        }
    }
}

#[test]
fn a_master_losing_arbitration_follows_the_byte_as_a_slave() {
    // Another master sends 0x20 (address 0x10, write) at the same time: its first bit,
    // 0, holds SDA low from 34 while this one sends 1 (0xA0's MSB): lost at the sample
    // (48). It releases the lines and follows the byte; SCL is the other master's (the
    // same timing). Not addressed: 0x38 at the 9th falling edge seen (214). With
    // TWAR = 0x20 it is addressed and ACKs: 0x68.
    for (twar, code) in [(0x00u8, 0x38u8), (0x20, 0x68)] {
        let mut avr = program(&[
            (3, TWBR, 2),
            (6, TWAR, twar),
            (9, TWCR, TWINT | TWSTA | TWEN | TWEA),
            (30, TWDR, 0xa0),
            (33, TWCR, TWINT | TWEN | TWEA),
        ]);
        // The other master's SCL, as this one's would be from 33; its SDA: 0x20 =
        // 0010 0000, each bit from just after a falling edge, then released.
        for b in 0..9u64 {
            drive(&mut avr, SCL, 33 + 20 * b, false);
            drive(&mut avr, SCL, 43 + 20 * b, true);
        }
        drive(&mut avr, SCL, 213, false);
        drive(&mut avr, SDA, 34, false);
        drive(&mut avr, SDA, 74, true);
        drive(&mut avr, SDA, 94, false);
        drive(&mut avr, SDA, 194, true);
        run_to(&mut avr, 300);
        let got = codes(&mut avr);
        assert_eq!(got.last(), Some(&(214, code)), "TWAR {twar:#04x}: {got:?}");
    }
}

#[test]
fn a_master_losing_arbitration_to_a_read_or_a_general_call_answers_it() {
    // As above, the other master sending 0x21 (address 0x10, read; its bits from just
    // after each falling edge): this one, TWAR = 0x20, is addressed for reading, 0xB0.
    // Sending 0x00 (a general call) with TWAR = 0x01 (TWGCE): 0x78.
    for (other, twar, code) in [(0x21u8, 0x20u8, 0xb0u8), (0x00, 0x01, 0x78)] {
        let mut avr = program(&[
            (3, TWBR, 2),
            (6, TWAR, twar),
            (9, TWCR, TWINT | TWSTA | TWEN | TWEA),
            (30, TWDR, 0xa0),
            (33, TWCR, TWINT | TWEN | TWEA),
        ]);
        for b in 0..9u64 {
            drive(&mut avr, SCL, 33 + 20 * b, false);
            drive(&mut avr, SCL, 43 + 20 * b, true);
        }
        drive(&mut avr, SCL, 213, false);
        for b in 0..9u64 {
            let bit = b == 8 || other >> (7 - b) & 1 != 0;
            drive(&mut avr, SDA, 34 + 20 * b, bit);
        }
        run_to(&mut avr, 300);
        let got = codes(&mut avr);
        assert_eq!(
            got.last(),
            Some(&(214, code)),
            "other {other:#04x}: {got:?}"
        );
    }
}
