//! SPI (DS40002061B §19), without a circuit: on its own, from reset and undivided, cycle
//! k spans ticks 2k to 2k + 2.
//!
//! The rules under test (the user's answers and the rulings of the 7f plan):
//! - Master: the clock divider restarts at the end of the SPDR write; SCK's 16 edges
//!   come every N/2 cycles from then (N of Table 19-5), the first N/2 after it; SPIF
//!   sets at the 16th, the end of the 8th period, and the clock stops. With CPHA = 0
//!   the first bit is on MOSI at the write's end.
//! - One shift register, a ring (Figure 19-2): it shifts a bit in at each sampling edge
//!   and shows its outgoing bit from each setup edge (Table 19-2); at SPIF it is copied
//!   to the receive buffer. A slave not given a new byte sends back the byte it last
//!   received.
//! - Slave: SS and SCK come through the synchronizer; an edge acts at the first CPU
//!   cycle that sees it (one at cycle c at c + 1), MOSI read at that same latch; SPIF at
//!   the 8th sampling edge. SS high resets the logic: a partial byte is dropped, with no
//!   SPIF, and the byte to send is kept. SCK high or low for under two CPU cycles is an
//!   error (Table 29-13).
//! - SPDR written during a transfer sets WCOL and is discarded. Reading SPSR with SPIF
//!   or WCOL set, then accessing SPDR, clears both; so does the vector (SPIF).
//! - A master whose SS is an input seen low loses MSTR, sets SPIF and stops.

mod common;

use common::timing::*;
use common::*;
use simf_avr::{Avr, AvrError, Drive, Pin, Step};

const DDRB: u16 = 0x24;
const SPCR: u16 = 0x4c;
const SPSR: u16 = 0x4d;
const SPDR: u16 = 0x4e;

const SPIE: u8 = 0x80;
const SPE: u8 = 0x40;
const DORD: u8 = 0x20;
const MSTR: u8 = 0x10;
const SPIF: u8 = 0x80;
const WCOL: u8 = 0x40;

const SS: Pin = Pin::b(2);
const MOSI: Pin = Pin::b(3);
const MISO: Pin = Pin::b(4);
const SCK: Pin = Pin::b(5);
const HIGH: Drive = Drive::High;
const LOW: Drive = Drive::Low;
const INPUT: Drive = Drive::Input { pull_up: false };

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
/// 10000 cycles; SS is driven high from the start.
fn spi(writes: &[(u16, u8)], tail: &[u16]) -> Avr {
    let words = [stores(writes), tail.to_vec(), vec![nop(); 10000]].concat();
    let mut avr = avr(&words);
    avr.set_input(SS, true, 0);
    avr
}

/// Drives `pin` with `level` from cycle `cycle`.
fn drive(avr: &mut Avr, pin: Pin, cycle: u64, level: bool) {
    avr.set_input(pin, level, 2 * cycle);
}

/// The events of `avr` so far, at their cycles.
fn events(avr: &mut Avr) -> Vec<(u64, String)> {
    avr.take_events()
        .into_iter()
        .map(|(ticks, words)| (ticks / 2, words))
        .collect()
}

/// Bit `j` (0 to 7, in the order sent) of `byte`: LSB first with DORD.
fn bit(byte: u8, j: u64, lsb_first: bool) -> bool {
    let k = if lsb_first { j } else { 7 - j };
    byte >> k & 1 != 0
}

/// The changes of a line at `level` before, taking each (cycle, level) in turn.
fn line(mut level: bool, steps: &[(u64, bool)]) -> Vec<(u64, Drive)> {
    let mut out = Vec::new();
    for &(at, l) in steps {
        if l != level {
            out.push((at, if l { HIGH } else { LOW }));
            level = l;
        }
    }
    out
}

/// A line's levels in time: (cycle, level) in turn.
type Steps = Vec<(u64, bool)>;

/// A master's SCK and MOSI for a transfer of `sent` (receiving `received`) whose SPDR
/// write ends at `w`, an edge every `h` cycles: SCK leaves CPOL's level on the odd
/// (leading) edges; MOSI takes bit 0 at `w` (CPHA = 0) and each next bit on the setup
/// edges, and after the 16th (a setup edge with CPHA = 0) the ring shows the received
/// byte's first bit.
fn master_lines(
    w: u64,
    h: u64,
    mode: u8,
    lsb_first: bool,
    sent: u8,
    received: u8,
) -> (Steps, Steps) {
    let (cpol, cpha) = (mode & 2 != 0, mode & 1 != 0);
    let sck: Vec<(u64, bool)> = (1..=16)
        .map(|k| (w + h * k, (k % 2 == 1) != cpol))
        .collect();
    let mut mosi = Vec::new();
    if !cpha {
        mosi.push((w, bit(sent, 0, lsb_first)));
        for j in 0..7 {
            mosi.push((w + h * (2 * j + 2), bit(sent, j + 1, lsb_first)));
        }
        mosi.push((w + 16 * h, bit(received, 0, lsb_first)));
    } else {
        for j in 0..8 {
            mosi.push((w + h * (2 * j + 1), bit(sent, j, lsb_first)));
        }
    }
    (sck, mosi)
}

/// Drives MISO with `byte`'s bits, each `h` cycles before its sampling edge.
fn feed_miso(avr: &mut Avr, w: u64, h: u64, cpha: bool, lsb_first: bool, byte: u8) {
    for j in 0..8 {
        let sample = w + h * (2 * j + 1 + u64::from(cpha));
        drive(avr, MISO, sample - h, bit(byte, j, lsb_first));
    }
}

// --- Master ---

#[test]
fn a_master_clocks_at_each_rate_of_table_19_5() {
    // DDRB = SS | MOSI | SCK at 3 (low), SPSR at 6, SPCR at 9, SPDR = 0x96 at 12. Mode 0,
    // MSB first. MISO carries 0x3C.
    for (spi2x, spr, n) in [
        (0u8, 0u8, 4u64),
        (0, 1, 16),
        (0, 2, 64),
        (0, 3, 128),
        (1, 0, 2),
        (1, 1, 8),
        (1, 2, 32),
        (1, 3, 64),
    ] {
        let mut avr = spi(
            &[
                (DDRB, 0x2c),
                (SPSR, spi2x),
                (SPCR, SPE | MSTR | spr),
                (SPDR, 0x96),
            ],
            &[],
        );
        let (w, h) = (12, n / 2);
        feed_miso(&mut avr, w, h, false, false, 0x3c);
        let end = w + 16 * h;
        let what = format!("SPI2X {spi2x}, SPR {spr}");
        assert_eq!(
            reads(&mut avr, SPSR, &[end - 1, end]),
            [spi2x, SPIF | spi2x],
            "{what}"
        );
        run_to(&mut avr, end + 100);
        let all = avr.take_changes();
        let (sck, mosi) = master_lines(w, h, 0, false, 0x96, 0x3c);
        let mut expected = vec![(3, LOW)];
        expected.extend(line(false, &sck));
        assert_eq!(of(&all, SCK), expected, "{what}");
        let mut expected = vec![(3, LOW)];
        expected.extend(line(false, &mosi));
        assert_eq!(of(&all, MOSI), expected, "{what}");
        assert_eq!(
            events(&mut avr),
            [(end, "SPI master sent 0x96, received 0x3c".to_string())],
            "{what}"
        );
        assert_eq!(avr.data(SPDR), 0x3c, "{what}");
    }
}

#[test]
fn a_master_runs_each_data_mode_of_table_19_2_in_both_bit_orders() {
    // At fosc/4 (an edge every 2 cycles): DDRB at 3, SPCR at 6, SPDR = 0x96 at 9.
    for mode in 0u8..4 {
        for lsb_first in [false, true] {
            let spcr = SPE | MSTR | if lsb_first { DORD } else { 0 } | mode << 2;
            let mut avr = spi(&[(DDRB, 0x2c), (SPCR, spcr), (SPDR, 0x96)], &[]);
            let (w, h) = (9, 2);
            feed_miso(&mut avr, w, h, mode & 1 != 0, lsb_first, 0x3c);
            run_to(&mut avr, 100);
            let all = avr.take_changes();
            let what = format!("mode {mode}, LSB first {lsb_first}");
            let (sck, mosi) = master_lines(w, h, mode, lsb_first, 0x96, 0x3c);
            let cpol = mode & 2 != 0;
            let mut expected = vec![(3, LOW)];
            expected.extend(line(false, &[(6, cpol)]));
            expected.extend(line(cpol, &sck));
            assert_eq!(of(&all, SCK), expected, "{what}");
            let mut expected = vec![(3, LOW)];
            expected.extend(line(false, &mosi));
            assert_eq!(of(&all, MOSI), expected, "{what}");
            assert_eq!(
                events(&mut avr),
                [(41, "SPI master sent 0x96, received 0x3c".to_string())],
                "{what}"
            );
        }
    }
}

#[test]
fn spdr_written_during_a_transfer_sets_wcol_and_is_discarded() {
    // At fosc/128 from 9; SPDR written again at 12. After SPIF (1033): SPDR read alone
    // clears nothing; SPSR read with the flags set, then SPDR, clears both.
    let tail = [
        vec![nop(); 1100],
        lds(18, SPDR).to_vec(),
        lds(19, SPSR).to_vec(),
        lds(20, SPDR).to_vec(),
        lds(21, SPSR).to_vec(),
    ]
    .concat();
    let mut avr = spi(
        &[
            (DDRB, 0x2c),
            (SPCR, SPE | MSTR | 3),
            (SPDR, 0x96),
            (SPDR, 0x55),
        ],
        &tail,
    );
    assert_eq!(reads(&mut avr, SPSR, &[9, 12]), [0, WCOL]);
    run_to(&mut avr, 1130);
    assert_eq!([19, 21].map(|r| avr.data(r)), [SPIF | WCOL, 0]);
    assert_eq!(
        events(&mut avr),
        [(1033, "SPI master sent 0x96, received 0x00".to_string())]
    );
}

#[test]
fn the_transfer_complete_interrupt_comes_with_spif_and_clears_it() {
    // SPIE: SPI_STC (Table 12-6: word 0x22, the core's vector 17) at SPIF,
    // 9 + 16·2 = 41 (fosc/4); entering it clears SPIF.
    const SPI_STC: usize = 0x22 / 2;
    let main = [
        stores(&[(DDRB, 0x2c), (SPCR, SPIE | SPE | MSTR), (SPDR, 0x96)]),
        vec![sei()],
        vec![nop(); 100],
    ]
    .concat();
    let mut avr = with_vectors(&main, &[(SPI_STC, &[reti()])]);
    assert_eq!(next_interrupt(&mut avr, 200), (SPI_STC, 41));
    assert_eq!(avr.data(SPSR) & SPIF, 0);
}

#[test]
fn spif_without_spie_requests_no_interrupt() {
    // As above without SPIE: SPIF sets at 41, and the vector never comes.
    const SPI_STC: usize = 0x22 / 2;
    let main = [
        stores(&[(DDRB, 0x2c), (SPCR, SPE | MSTR), (SPDR, 0x96)]),
        vec![sei()],
        vec![nop(); 100],
    ]
    .concat();
    let mut avr = with_vectors(&main, &[(SPI_STC, &[reti()])]);
    for _ in 0..100 {
        let step = avr.step().unwrap();
        assert!(!matches!(step, Step::Interrupt(_)), "{step:?}");
    }
    assert!(avr.ticks() > 2 * 41);
    assert_eq!(avr.data(SPSR), SPIF);
}

#[test]
fn a_read_of_spsr_before_spif_sets_does_not_arm_its_clearing() {
    // At fosc/4 from 9: SPIF at 41. SPSR read at 9 finds no flag set, so the SPDR read at
    // 51 clears nothing: SPSR read at 53 shows SPIF.
    let tail = [
        lds(19, SPSR).to_vec(),
        vec![nop(); 40],
        lds(18, SPDR).to_vec(),
        lds(20, SPSR).to_vec(),
    ]
    .concat();
    let mut avr = spi(&[(DDRB, 0x2c), (SPCR, SPE | MSTR), (SPDR, 0x96)], &tail);
    run_to(&mut avr, 60);
    assert_eq!([19, 20].map(|r| avr.data(r)), [0, SPIF]);
}

#[test]
fn a_master_whose_ss_input_is_driven_low_becomes_a_slave() {
    // DDRB = MOSI | SCK (SS an input, held high); at fosc/128 from 9, SCK's first edge at
    // 73. SS low at 100 is seen at 101: MSTR clears, SPIF sets, the clock stops, and
    // MOSI and SCK become inputs.
    let mut avr = spi(&[(DDRB, 0x28), (SPCR, SPE | MSTR | 3), (SPDR, 0x96)], &[]);
    drive(&mut avr, SS, 100, false);
    assert_eq!(
        reads(&mut avr, SPCR, &[100, 101]),
        [SPE | MSTR | 3, SPE | 3]
    );
    assert_eq!(avr.data(SPSR), SPIF);
    run_to(&mut avr, 2000);
    let all = avr.take_changes();
    assert_eq!(of(&all, SCK), [(3, LOW), (73, HIGH), (101, INPUT)]);
    assert_eq!(of(&all, MOSI), [(3, LOW), (9, HIGH), (101, INPUT)]);
    assert_eq!(events(&mut avr), []);
}

#[test]
fn clearing_spe_stops_a_transfer_without_spif() {
    // At fosc/128 from 9; SPE cleared at 203: no SPIF, and SCK and MOSI are the port's
    // again (outputs driving PORTB's 0). MOSI took 0x96's second bit, 0, at 137.
    let tail = [vec![nop(); 191], stores(&[(SPCR, 0)])].concat();
    let mut avr = spi(&[(DDRB, 0x2c), (SPCR, SPE | MSTR | 3), (SPDR, 0x96)], &tail);
    run_to(&mut avr, 2000);
    let all = avr.take_changes();
    assert_eq!(
        of(&all, SCK),
        [(3, LOW), (73, HIGH), (137, LOW), (201, HIGH), (203, LOW)]
    );
    assert_eq!(of(&all, MOSI), [(3, LOW), (9, HIGH), (137, LOW)]);
    assert_eq!(avr.data(SPSR), 0);
    assert_eq!(events(&mut avr), []);
}

#[test]
fn a_change_of_rate_or_mode_during_a_transfer_warns() {
    let tail = [vec![nop(); 50], stores(&[(SPCR, SPE | MSTR | 1)])].concat();
    let mut avr = spi(&[(DDRB, 0x2c), (SPCR, SPE | MSTR | 3), (SPDR, 0x96)], &tail);
    run_to(&mut avr, 3000);
    let warnings: Vec<String> = avr
        .take_warnings()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("SPCR") && warnings[0].contains("during a transfer"));
}

#[test]
fn the_registers_keep_what_the_datasheet_lets_a_write_leave() {
    // SPSR: only SPI2X is writable, its bits 5:1 read 0 (§19.5.2).
    let mut avr = spi(&[(SPCR, 0xff), (SPSR, 0xff)], &[]);
    run_to(&mut avr, 10);
    assert_eq!([SPCR, SPSR].map(|a| avr.data(a)), [0xff, 0x01]);
}

// --- Slave ---

/// Drives a master's side for a slave: SS low at 100 and high at `release`; SCK in mode
/// 0, its leading (rising) edges at 110 + 20j and trailing at 120 + 20j for each bit j
/// of `bytes` (MSB first), MOSI taking bit j at 100 + 20j.
fn master_side(avr: &mut Avr, bytes: &[u8], release: u64) {
    drive(avr, SCK, 0, false);
    drive(avr, SS, 100, false);
    for (b, &byte) in bytes.iter().enumerate() {
        for j in 0..8 {
            let at = 100 + 20 * (8 * b as u64 + j);
            drive(avr, MOSI, at, bit(byte, j, false));
            drive(avr, SCK, at + 10, true);
            drive(avr, SCK, at + 20, false);
        }
    }
    drive(avr, SS, release, true);
}

#[test]
fn a_slave_shifts_on_the_edges_it_sees_and_echoes_the_byte_it_received() {
    // SPCR = SPE (a slave, mode 0) at 3, SPDR = 0xA5 at 6, DDRB = MISO at 9. Two bytes
    // from the master, 0x3C and 0x81; SPDR is not written again, so the slave sends
    // back 0x3C. Each edge acts a cycle after it: SPIF at 110 + 140 + 1 and at
    // 110 + 300 + 1. MISO drives from SS low (101), each bit from a falling edge seen,
    // and floats again from SS high (seen at 451).
    let mut avr = spi(&[(SPCR, SPE), (SPDR, 0xa5), (DDRB, 0x10)], &[]);
    master_side(&mut avr, &[0x3c, 0x81], 450);
    run_to(&mut avr, 600);
    assert_eq!(
        events(&mut avr),
        [
            (251, "SPI slave sent 0xa5, received 0x3c".to_string()),
            (411, "SPI slave sent 0x3c, received 0x81".to_string())
        ]
    );
    assert_eq!(avr.data(SPDR), 0x81);
    // The ring: shifted in at each rising edge, its top bit on MISO from each falling.
    let mut shift: u8 = 0xa5;
    let mut steps = vec![(101, shift >> 7 != 0)];
    for (b, byte) in [0x3cu8, 0x81].into_iter().enumerate() {
        for j in 0..8 {
            shift = shift << 1 | u8::from(bit(byte, j, false));
            let falling = 120 + 20 * (8 * b as u64 + j) + 1;
            steps.push((falling, shift >> 7 != 0));
        }
    }
    let mut expected = vec![];
    let changes = line(false, &steps);
    // MISO floats until SS low: a change from INPUT to its first level at 101.
    expected.push((101, if steps[0].1 { HIGH } else { LOW }));
    expected.extend(changes.into_iter().filter(|&(at, _)| at > 101));
    expected.push((451, INPUT));
    assert_eq!(of(&avr.take_changes(), MISO), expected);
}

#[test]
fn ss_rising_in_the_middle_of_a_byte_drops_it() {
    // Three bits, then SS high at 170 (seen at 171): no SPIF. SS low again at 300 and a
    // whole byte 0x5A: the slave sends 0xA5 still, and receives 0x5A.
    let mut avr = spi(&[(SPCR, SPE), (SPDR, 0xa5)], &[]);
    drive(&mut avr, SCK, 0, false);
    drive(&mut avr, SS, 100, false);
    for j in 0..3 {
        drive(&mut avr, SCK, 110 + 20 * j, true);
        drive(&mut avr, SCK, 120 + 20 * j, false);
    }
    drive(&mut avr, SS, 170, true);
    drive(&mut avr, SS, 300, false);
    for j in 0..8 {
        let at = 300 + 20 * j;
        drive(&mut avr, MOSI, at, bit(0x5a, j, false));
        drive(&mut avr, SCK, at + 10, true);
        drive(&mut avr, SCK, at + 20, false);
    }
    run_to(&mut avr, 600);
    assert_eq!(
        events(&mut avr),
        [(451, "SPI slave sent 0xa5, received 0x5a".to_string())]
    );
}

#[test]
fn a_slave_clock_high_or_low_for_under_two_cycles_is_an_error() {
    for (high, fails) in [(2u64, false), (1, true)] {
        let mut avr = spi(&[(SPCR, SPE)], &[]);
        drive(&mut avr, SCK, 0, false);
        drive(&mut avr, SS, 100, false);
        for j in 0..8 {
            drive(&mut avr, SCK, 110 + 10 * j, true);
            drive(&mut avr, SCK, 110 + 10 * j + high, false);
        }
        let error = (0..300).find_map(|_| avr.step().err());
        match (fails, error) {
            (false, None) => {}
            (true, Some(AvrError::Forbidden { what, .. })) => {
                assert!(what.contains("SCK"), "{what}")
            }
            (_, other) => panic!("high for {high}: {other:?}"),
        }
    }
}

#[test]
fn spdr_written_by_a_slave_in_the_middle_of_a_byte_sets_wcol() {
    // The first rising edge is seen at 111; SPDR written at 200 (in the byte): WCOL, and
    // the slave sends 0xA5.
    let tail = [vec![nop(); 191], stores(&[(SPDR, 0x11)])].concat();
    let mut avr = spi(&[(SPCR, SPE), (SPDR, 0xa5)], &tail);
    master_side(&mut avr, &[0x3c], 300);
    run_to(&mut avr, 400);
    assert_eq!(avr.data(SPSR), SPIF | WCOL);
    assert_eq!(
        events(&mut avr),
        [(251, "SPI slave sent 0xa5, received 0x3c".to_string())]
    );
}
