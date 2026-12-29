//! The remote control peripheral, RMT (TRM v1.4 chapter 33): two transmitters turning
//! the codes of the shared RAM into levels on their matrix signals (51 and 52), two
//! receivers measuring theirs, the clock and its two dividers, wrap and continuous
//! modes, the carrier, the receivers' filter, CONF_UPDATE, the interrupts and their
//! source (28), and SYSTEM's reset of it.
//!
//! The rulings where the TRM is silent are in the module's docs; those the ticks here
//! rest on: a transmitter's first code starts at the store that sets TX_START, and a
//! receiver's cycles are counted from the first edge it sees.

mod common;

use common::*;
use simf_esp32c3::Esp32c3;
use simf_mcu::{Mcu, Ticks};

const RMT: u32 = 0x6001_6000;
const RAM: u32 = RMT + 0x400;
const INT_RAW: u32 = RMT + 0x38;
const INT_ST: u32 = RMT + 0x3C;
const INT_ENA: u32 = RMT + 0x40;
const INT_CLR: u32 = RMT + 0x44;
const SYS_CONF: u32 = RMT + 0x68;
const TX_SIM: u32 = RMT + 0x6C;
const DATE: u32 = RMT + 0xCC;

fn tx_conf(n: u32) -> u32 {
    RMT + 0x10 + 4 * n
}
fn tx_status(n: u32) -> u32 {
    RMT + 0x28 + 4 * n
}
fn duty(n: u32) -> u32 {
    RMT + 0x48 + 4 * n
}
fn tx_lim(n: u32) -> u32 {
    RMT + 0x58 + 4 * n
}
/// Receiver `m`, 0 or 1: channel 2 or 3.
fn rx_conf0(m: u32) -> u32 {
    RMT + 0x18 + 8 * m
}
fn rx_conf1(m: u32) -> u32 {
    RMT + 0x1C + 8 * m
}
fn rx_status(m: u32) -> u32 {
    RMT + 0x30 + 4 * m
}
fn rx_lim(m: u32) -> u32 {
    RMT + 0x60 + 4 * m
}
fn block(ch: u32) -> u32 {
    RAM + 4 * 48 * ch
}

// CHnCONF0's bits (Register 33.3).
const START: u32 = 1 << 0;
const RD_RST: u32 = 1 << 1;
const APB_RST: u32 = 1 << 2;
const CONTI: u32 = 1 << 3;
const WRAP: u32 = 1 << 4;
const IDLE_LV: u32 = 1 << 5;
const IDLE_EN: u32 = 1 << 6;
const STOP: u32 = 1 << 7;
const EFF_EN: u32 = 1 << 20;
const CARRIER_EN: u32 = 1 << 21;
const CARRIER_HIGH: u32 = 1 << 22;
const UPDATE: u32 = 1 << 24;
const fn div(n: u32) -> u32 {
    n << 8
}
const fn blocks(n: u32) -> u32 {
    n << 16
}

// CHmCONF0's and CHmCONF1's (Registers 33.4, 33.5).
const fn rx0(div: u32, idle: u32) -> u32 {
    div | idle << 8 | 1 << 23
}
const RX_EN: u32 = 1 << 0;
const WR_RST: u32 = 1 << 1;
const OWNER: u32 = 1 << 3;
const FILTER_EN: u32 = 1 << 4;
const RX_WRAP: u32 = 1 << 13;
const RX_UPDATE: u32 = 1 << 15;
const RX_START: u32 = RX_EN | WR_RST | APB_RST | OWNER | RX_UPDATE;

// CHn_TX_LIM's (Register 33.16).
const LOOP_CNT_EN: u32 = 1 << 19;
const LOOP_RESET: u32 = 1 << 20;

/// INT_RAW's bits (Register 33.10): channel 0's, 1's, 2's and 3's are one apart.
const TX_END: u32 = 1 << 0;
const RX_END: u32 = 1 << 2;
const TX_ERR: u32 = 1 << 4;
const RX_ERR: u32 = 1 << 6;
const TX_THR: u32 = 1 << 8;
const RX_THR: u32 = 1 << 10;
const TX_LOOP: u32 = 1 << 12;

const INTR_STATUS_0: u32 = 0x600C_20F8;
const PERIP_RST_EN0: u32 = 0x600C_0018;
const GPIO: u32 = 0x6000_4000;
const IO_MUX: u32 = 0x6000_9000;

const XTAL: Ticks = 12;

/// SYS_CONF: direct access to the RAM, clock `sel` (1 APB, 2 RC_FAST, 3 XTAL) divided by
/// `num` + 1 + `a`/`b`, running.
const fn sys(sel: u32, num: u32, a: u32, b: u32) -> u32 {
    1 | num << 4 | a << 12 | b << 18 | sel << 24 | 1 << 26
}

/// A word of the RAM: the level and the period of its two codes, the low one first.
const fn word(l0: u32, p0: u32, l1: u32, p1: u32) -> u32 {
    l0 << 15 | p0 | l1 << 31 | p1 << 16
}

/// Pad `n` to the matrix, its input on.
fn pad(n: u32) -> Op {
    Op::Write(IO_MUX + 0x04 + 4 * n, 1 << 12 | 2 << 10 | 1 << 9)
}
fn out_sel(n: u32, signal: u32) -> Op {
    Op::Write(GPIO + 0x554 + 4 * n, signal)
}
/// Input signal `y` from pad `n` through the matrix.
fn in_sel(y: u32, n: u32) -> Op {
    Op::Write(GPIO + 0x154 + 4 * y, 1 << 6 | n)
}

/// Channel `n` on GPIO4 + n, `codes` at its block, `conf` latched; then the start, the
/// last store.
fn send(n: u32, sys_conf: u32, codes: &[u32], conf: u32) -> Vec<Op> {
    let mut ops = vec![
        pad(4 + n),
        out_sel(4 + n, 51 + n),
        Op::Write(SYS_CONF, sys_conf),
    ];
    for (k, &w) in codes.iter().enumerate() {
        ops.push(Op::Write(block(n) + 4 * k as u32, w));
    }
    ops.push(Op::Write(tx_conf(n), conf | UPDATE));
    ops.push(Op::Write(tx_conf(n), conf | START | RD_RST | APB_RST));
    ops
}

/// The last store's time.
fn started(p: &Program) -> Ticks {
    *p.stores.last().unwrap()
}

/// Pin `n`'s changes from `from` on.
fn changes(chip: &mut Esp32c3, n: usize, from: Ticks) -> Vec<(Ticks, bool)> {
    outs(chip, n)
        .into_iter()
        .filter(|c| c.0 >= from)
        .map(|c| (c.0, c.1.expect("the pad drives")))
        .collect()
}

/// What the program's loads read.
fn values(p: &Program) -> Vec<u32> {
    p.reads.iter().map(|r| r.1).collect()
}

#[test]
fn the_registers_reset_as_the_trm_says() {
    let offsets = [
        tx_conf(0),
        tx_conf(1),
        rx_conf0(0),
        rx_conf1(0),
        rx_conf0(1),
        rx_conf1(1),
        INT_RAW,
        INT_ST,
        INT_ENA,
        INT_CLR,
        duty(0),
        duty(1),
        RMT + 0x50,
        tx_lim(1),
        rx_lim(1),
        SYS_CONF,
        TX_SIM,
        DATE,
    ];
    let ops: Vec<Op> = offsets.iter().map(|&a| Op::Read(a)).collect();
    let mut p = run_program(&ops, &[], End::Spin, 0);
    assert_eq!(
        values(&p),
        [
            0x0071_0200,
            0x0071_0200,
            0x30FF_FF02,
            0x0000_01E8,
            0x30FF_FF02,
            0x0000_01E8,
            0,
            0,
            0,
            0,
            0x0040_0040,
            0x0040_0040,
            0,
            0x80,
            0x80,
            0x0500_0010,
            0,
            0x0200_6231,
        ]
    );
    assert_eq!(warnings(&mut p.chip), Vec::<String>::new());
}

#[test]
fn each_code_lasts_its_period_of_the_divided_clock() {
    // (SYS_CONF, DIV_CNT, the tick of clk_div cycle k).
    type At = fn(u64) -> Ticks;
    let cases: [(u32, u32, At); 6] = [
        (sys(3, 0, 0, 0), 1, |k| k * XTAL),
        (sys(3, 1, 0, 0), 3, |k| k * 6 * XTAL),
        // DIV_CNT 0 is 256.
        (sys(3, 0, 0, 0), 0, |k| k * 256 * XTAL),
        // The APB clock of a bare boot, 20 MHz.
        (sys(1, 1, 0, 0), 2, |k| k * 4 * 24),
        // 1 + 1 + 3/8 cycles: rmt_sclk edge k at ⌊19k/8⌋.
        (sys(3, 1, 3, 8), 1, |k| k * 19 / 8 * XTAL),
        // RC_FAST at 17.5 MHz: 192/7 ticks.
        (sys(2, 0, 0, 0), 4, |k| k * 4 * 192 / 7),
    ];
    for (sys_conf, d, at) in cases {
        let codes = [word(1, 7, 0, 11), word(1, 3, 1, 2), word(0, 20, 1, 0)];
        let ops = send(0, sys_conf, &codes, div(d) | blocks(1));
        let mut p = run_program(&ops, &[], End::Spin, 300_000);
        let t0 = started(&p);
        let what = format!("SYS_CONF 0x{sys_conf:x}, DIV_CNT {d}");
        assert_eq!(
            changes(&mut p.chip, 4, t0),
            [
                (t0, true),
                (t0 + at(7), false),
                (t0 + at(18), true),
                (t0 + at(23), false),
                // The end marker's level is the idle one (IDLE_OUT_EN 0).
                (t0 + at(43), true),
            ],
            "{what}"
        );
    }
}

#[test]
fn the_end_marker_ends_with_its_level_or_idle_out_lv() {
    let level = |marker: u32, idle: u32| {
        let ops = send(
            0,
            sys(3, 0, 0, 0),
            &[word(1, 5, 0, 5), word(marker, 0, 0, 0)],
            div(1) | blocks(1) | idle,
        );
        let mut p = run_program(&ops, &[], End::Spin, 50_000);
        let t0 = started(&p);
        let last = *changes(&mut p.chip, 4, t0 + 1).last().unwrap();
        (last.0 - t0, last.1)
    };
    let (low, high) = ((5 * XTAL, false), (10 * XTAL, true));
    assert_eq!(level(0, 0), low);
    assert_eq!(level(1, 0), high);
    assert_eq!(level(1, IDLE_EN), low);
    assert_eq!(level(0, IDLE_EN | IDLE_LV), high);
}

#[test]
fn the_end_raises_its_interrupt_on_source_28() {
    let mut ops = vec![Op::Write(INT_ENA, TX_END)];
    ops.extend(send(
        0,
        sys(3, 0, 0, 0),
        &[word(1, 100, 0, 0)],
        div(1) | blocks(1),
    ));
    ops.extend([
        Op::Read(INT_RAW),
        Op::Read(INTR_STATUS_0),
        Op::Nop(60),
        Op::Read(INT_ST),
        Op::Read(INTR_STATUS_0),
        Op::Write(INT_CLR, TX_END),
        Op::Read(INT_RAW),
        Op::Read(INTR_STATUS_0),
    ]);
    let p = run_program(&ops, &[], End::Spin, 0);
    assert_eq!(values(&p), [0, 0, TX_END, 1 << 28, 0, 0]);
}

/// Runs the chip on to `until`.
fn run_to(chip: &mut Esp32c3, until: Ticks) {
    while chip.now() < until {
        chip.run(until).unwrap();
    }
}

#[test]
fn a_frame_of_100_leds_goes_through_wrap_mode_without_a_gap() {
    // 10 MHz, 1.2 µs a bit: high 0.3 µs for a 0 and 0.6 µs for a 1; a bit is a word.
    let bit = |k: u32| k.wrapping_mul(2_654_435_761) >> 31;
    let high = |k: u32| if bit(k) == 1 { 6 } else { 3 };
    let code = |k: u32| match k {
        2400.. => 0,
        _ => word(1, high(k), 0, 12 - high(k)),
    };
    let first: Vec<u32> = (0..48).map(code).collect();
    let ops = send(0, sys(3, 0, 0, 0), &first, div(4) | blocks(1) | WRAP);
    let mut p = run_program(&ops, &[], End::Spin, 0);
    let t0 = started(&p);
    let bit_ticks = 12 * 4 * XTAL;
    // Each time a half of the block is sent, the half just sent is written anew.
    for half in 0..100u32 {
        run_to(
            &mut p.chip,
            t0 + Ticks::from(24 * (half + 1)) * bit_ticks + 100,
        );
        for k in 0..24 {
            let at = block(0) + 4 * (half % 2 * 24 + k);
            assert!(p.chip.store_word(at, code(48 + 24 * half + k)));
        }
    }
    run_to(&mut p.chip, t0 + 2500 * bit_ticks);
    let mut expected = Vec::new();
    for k in 0..2400u32 {
        let start = t0 + Ticks::from(k) * bit_ticks;
        expected.push((start, true));
        expected.push((start + Ticks::from(high(k)) * 4 * XTAL, false));
    }
    assert_eq!(changes(&mut p.chip, 4, t0), expected);
}

/// The first of the program's reads of INT_RAW that has `bit`: (its time, the time of
/// the read before it), from the last store.
fn raised(p: &Program, bit: u32) -> (Ticks, Ticks) {
    let k = p.reads.iter().position(|r| r.1 & bit != 0).expect("raised");
    let from = started(p);
    (
        p.reads[k - 1].0.saturating_sub(from),
        p.reads[k].0.saturating_sub(from),
    )
}

#[test]
fn the_threshold_comes_when_its_words_are_sent_and_again_each_time() {
    // Words of 200 cycles of 12 ticks, 2 400; the threshold at 3 words, 7 200 ticks.
    let mut ops = vec![Op::Write(tx_lim(0), 3)];
    let codes = [word(1, 100, 0, 100); 48];
    ops.extend(send(0, sys(3, 0, 0, 0), &codes, div(1) | blocks(1)));
    ops.extend([Op::Read(INT_RAW); 160]);
    let p = run_program(&ops, &[], End::Spin, 0);
    let (before, after) = raised(&p, TX_THR);
    assert!(before < 7_200 && 7_200 <= after, "{before} to {after}");
    // Cleared, it comes again after 3 words more.
    let n = ops.len() - 160;
    ops.truncate(n);
    ops.extend([Op::Nop(400), Op::Write(INT_CLR, TX_THR)]);
    ops.extend([Op::Read(INT_RAW); 160]);
    let p = run_program(&ops, &[], End::Spin, 0);
    let t0 = p.stores[p.stores.len() - 2];
    let k = p.reads.iter().position(|r| r.1 & TX_THR != 0).unwrap();
    assert!(k > 0 && p.reads[k - 1].0 < t0 + 14_400 && t0 + 14_400 <= p.reads[k].0);
}

#[test]
fn a_threshold_lowered_past_the_words_sent_comes_at_the_next_word() {
    // Words of 200 cycles of 12 ticks, 2 400: at 40 words first, then, some 10 sent, at 3
    // (§33.3.4.2: when the count is larger than the limit too).
    let codes = [word(1, 100, 0, 100); 48];
    let conf = div(1) | blocks(1) | WRAP;
    let mut ops = vec![Op::Write(tx_lim(0), 40)];
    ops.extend(send(0, sys(3, 0, 0, 0), &codes, conf));
    ops.extend([
        Op::Nop(1000),
        Op::Write(tx_lim(0), 3),
        Op::Write(tx_conf(0), conf | UPDATE),
        Op::Nop(300),
        Op::Read(INT_RAW),
    ]);
    let p = run_program(&ops, &[], End::Spin, 0);
    assert_eq!(p.reads[0].1 & TX_THR, TX_THR);
    // A limit of 0 is none.
    ops[0] = Op::Write(tx_lim(0), 0);
    let n = ops.len();
    ops[n - 4] = Op::Write(tx_lim(0), 0);
    let p = run_program(&ops, &[], End::Spin, 0);
    assert_eq!(p.reads[0].1 & TX_THR, 0);
}

#[test]
fn a_receivers_threshold_lowered_past_its_words_comes_at_the_next_word() {
    // 40 codes of 240 ticks, 20 words by 21 600; the limit from 24 to 3 after about 8.
    let lengths = [240; 40];
    let run = |first: u32, then: u32| {
        let mut ops = vec![Op::Write(rx_lim(0), first)];
        let conf1 = OWNER | RX_EN | RX_UPDATE;
        ops.extend(receive(
            rx0(10, 50),
            0,
            &[
                Op::Nop(620),
                Op::Read(rx_status(0)),
                Op::Write(rx_lim(0), then),
                Op::Write(rx_conf1(0), conf1),
                Op::Nop(500),
                Op::Read(INT_RAW),
            ],
        ));
        let v = values(&run_program(&ops, &pulses(12_000, &lengths), End::Spin, 0));
        let words = (v[0] & 0x1FF) - 96;
        assert!((4..16).contains(&words), "{words} words at the change");
        v[1] & RX_THR
    };
    assert_eq!(run(24, 24), 0);
    assert_eq!(run(24, 3), RX_THR);
    assert_eq!(run(0, 0), 0);
}

#[test]
fn without_wrap_the_end_of_the_block_is_an_error() {
    let codes = [word(1, 1, 0, 1); 48];
    let run = |conf: u32, nops: u32| {
        let mut ops = send(0, sys(3, 0, 0, 0), &codes, conf);
        ops.extend([Op::Nop(nops), Op::Read(INT_RAW), Op::Read(tx_status(0))]);
        run_program(&ops, &[], End::Spin, 0)
    };
    // 96 codes of 12 ticks: 1 152, 48 cycles of the CPU.
    let mut p = run(div(1) | blocks(1), 60);
    assert_eq!(p.reads[0].1, TX_ERR);
    assert_eq!(p.reads[1].1 >> 22 & 1, 1, "MEM_EMPTY");
    let t0 = started(&p);
    assert_eq!(changes(&mut p.chip, 4, t0).len(), 96);
    // Two blocks: channel 1's words (0) follow, and the first is an end marker.
    let p = run(div(1) | blocks(2), 60);
    assert_eq!(p.reads[0].1, TX_END);
    assert_eq!(p.reads[1].1 & 0x1FF, 48, "MEM_RADDR_EX");
}

#[test]
fn continuous_mode_sends_again_from_the_first_code_and_counts_its_loops() {
    let codes = [word(1, 20, 0, 30), 0];
    let mut ops = vec![Op::Write(tx_lim(0), 5 << 9 | LOOP_CNT_EN | LOOP_RESET)];
    let conf = div(1) | blocks(1) | CONTI;
    ops.extend(send(0, sys(3, 0, 0, 0), &codes, conf));
    ops.extend([Op::Read(INT_RAW); 60]);
    let mut p = run_program(&ops, &[], End::Spin, 0);
    let t0 = started(&p);
    let (before, after) = raised(&p, TX_LOOP);
    assert!(
        before < 5 * 600 && 5 * 600 <= after,
        "the fifth loop ends at 3000: {before} to {after}"
    );
    assert!(p.reads.iter().all(|r| r.1 & TX_END == 0), "no end");
    // It goes on: 50 cycles of 12 ticks a loop.
    let now = p.chip.now();
    let loops = (now - t0) / 600;
    let expected: Vec<_> = (0..loops)
        .flat_map(|k| [(t0 + k * 600, true), (t0 + k * 600 + 240, false)])
        .collect();
    let mut got = changes(&mut p.chip, 4, t0);
    got.truncate(expected.len());
    assert_eq!(got, expected);
    // CONTI_MODE off, latched: it ends at the next end marker, with the interrupt.
    assert!(p.chip.store_word(tx_conf(0), div(1) | blocks(1) | UPDATE));
    let end = t0 + (now - t0).div_ceil(600) * 600;
    run_to(&mut p.chip, end + 5_000);
    assert!(changes(&mut p.chip, 4, now).iter().all(|c| c.0 < end));
}

#[test]
fn tx_stop_ends_at_once_when_it_is_latched() {
    let codes = [word(1, 500, 0, 500), 0];
    let conf = div(1) | blocks(1) | IDLE_EN;
    let mut ops = send(0, sys(3, 0, 0, 0), &codes, conf);
    ops.extend([
        Op::Write(tx_conf(0), conf | STOP),
        Op::Nop(20),
        Op::Write(tx_conf(0), conf | STOP | UPDATE),
        Op::Read(tx_conf(0)),
        Op::Read(INT_RAW),
    ]);
    let mut p = run_program(&ops, &[], End::Spin, 30_000);
    let [.., t0, _, stop] = p.stores[..] else {
        panic!()
    };
    assert_eq!(changes(&mut p.chip, 4, t0), [(t0, true), (stop, false)]);
    // TX_STOP clears itself; no end is raised.
    assert_eq!(values(&p), [conf, 0]);
}

#[test]
fn the_configuration_waits_for_conf_update() {
    let codes = [word(1, 10, 0, 10), word(1, 10, 0, 0)];
    let conf = div(1) | blocks(1);
    let mut ops = send(0, sys(3, 0, 0, 0), &codes, conf);
    // Another divider and idle level, written but not latched before the second start.
    let other = div(3) | blocks(1) | IDLE_EN | IDLE_LV;
    ops.extend([
        Op::Nop(40),
        Op::Write(tx_conf(0), other),
        Op::Nop(5),
        Op::Write(tx_conf(0), other | START | RD_RST),
        Op::Nop(40),
        Op::Write(tx_conf(0), other | UPDATE),
        Op::Nop(5),
        Op::Write(tx_conf(0), other | START | RD_RST),
    ]);
    let mut p = run_program(&ops, &[], End::Spin, 60_000);
    let [.., first, _, second, update, third] = p.stores[..] else {
        panic!()
    };
    let frame = |t0: Ticks, d: Ticks, idle: bool| {
        let mut out = vec![(t0, true), (t0 + 10 * d, false), (t0 + 20 * d, true)];
        if !idle {
            out.push((t0 + 30 * d, false));
        }
        out
    };
    let mut expected = frame(first, XTAL, false);
    expected.extend(frame(second, XTAL, false));
    expected.push((update, true));
    // Already high at the third start.
    expected.extend(frame(third, 3 * XTAL, true).split_off(1));
    assert_eq!(changes(&mut p.chip, 4, first), expected);
}

#[test]
fn the_carrier_is_on_the_chosen_level_from_its_first_high_part() {
    // High 3 + 1 and low 5 + 1 cycles of rmt_sclk; codes of 25 cycles of 12 ticks.
    let run = |bits: u32| {
        let mut ops = vec![Op::Write(duty(0), 3 << 16 | 5)];
        let codes = [word(1, 25, 0, 25), 0];
        let conf = div(1) | blocks(1) | CARRIER_EN | bits;
        ops.extend(send(0, sys(3, 0, 0, 0), &codes, conf));
        let mut p = run_program(&ops, &[], End::Spin, 40_000);
        let t0 = started(&p);
        changes(&mut p.chip, 4, t0)
            .into_iter()
            .map(|c| ((c.0 - t0) / XTAL, c.1))
            .take(9)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        run(EFF_EN | CARRIER_HIGH),
        [
            (0, true),
            (4, false),
            (10, true),
            (14, false),
            (20, true),
            (24, false)
        ]
    );
    assert_eq!(
        run(EFF_EN),
        [
            (0, true),
            (29, false),
            (35, true),
            (39, false),
            (45, true),
            (49, false)
        ]
    );
    // Without EFF_EN on the idle level too: before the start and after the end.
    let idle = run(0);
    assert_eq!(idle[6..], [(55, true), (59, false), (65, true)]);
}

#[test]
fn two_channels_send_at_once_each_on_its_signal() {
    let mut ops = send(
        1,
        sys(3, 0, 0, 0),
        &[word(1, 40, 0, 7), 0],
        div(2) | blocks(1),
    );
    ops.pop();
    ops.extend(send(
        0,
        sys(3, 0, 0, 0),
        &[word(1, 100, 0, 9), 0],
        div(1) | blocks(1),
    ));
    ops.push(Op::Write(tx_conf(1), div(2) | blocks(1) | START));
    let mut p = run_program(&ops, &[], End::Spin, 60_000);
    let [.., a, b] = p.stores[..] else { panic!() };
    let mut both = Vec::new();
    p.chip.take_changes(&mut both);
    let edges = |pin: usize, from: Ticks| -> Vec<Ticks> {
        both.iter()
            .filter(|c| c.pin == pin && c.ticks >= from)
            .map(|c| c.ticks - from)
            .collect()
    };
    assert_eq!(edges(4, a), [0, 1200]);
    assert_eq!(edges(5, b), [0, 960]);
}

#[test]
fn simultaneous_mode_waits_for_the_last_channels_start() {
    let codes = [word(1, 100, 0, 0)];
    let conf = div(1) | blocks(1);
    let mut ops = vec![Op::Write(TX_SIM, 0b111)];
    ops.extend(send(0, sys(3, 0, 0, 0), &codes, conf));
    ops.extend(send(1, sys(3, 0, 0, 0), &codes, conf));
    let mut p = run_program(&ops, &[], End::Spin, 60_000);
    let t0 = started(&p);
    let mut both = Vec::new();
    p.chip.take_changes(&mut both);
    for pin in [4, 5] {
        let high = Some(true);
        let rise = both.iter().find(|c| {
            c.pin == pin && matches!(c.drive, simf_mcu::Drive::Pad { out, .. } if out == high)
        });
        assert_eq!(rise.map(|c| c.ticks), Some(t0), "GPIO{pin}");
    }
}

#[test]
fn the_fifo_writes_the_block_word_by_word() {
    // RMT_APB_FIFO_MASK 0: CH0DATA.
    let fifo = sys(3, 0, 0, 0) & !1;
    let conf = div(1) | blocks(1);
    let ops = [
        Op::Write(SYS_CONF, fifo),
        Op::Write(tx_conf(0), conf | APB_RST),
        Op::Write(RMT, 0x1234_5678),
        Op::Write(RMT, 0x9ABC_DEF0),
        Op::Read(tx_status(0)),
        Op::Write(SYS_CONF, fifo | 1),
        Op::Read(block(0)),
        Op::Read(block(0) + 4),
        Op::Read(block(0) + 8),
        // Read back through it.
        Op::Write(SYS_CONF, fifo),
        Op::Read(RMT),
        Op::Read(RMT),
        Op::Write(tx_conf(0), conf | APB_RST),
        Op::Read(RMT),
    ];
    let p = run_program(&ops, &[], End::Spin, 0);
    let (a, b) = (0x1234_5678, 0x9ABC_DEF0);
    assert_eq!(p.reads[0].1 >> 12 & 0x1FF, 2, "APB_MEM_WADDR");
    assert_eq!(values(&p)[1..], [a, b, 0, a, b, a]);
}

#[test]
fn a_transmitter_whose_clock_is_off_sends_nothing_and_says_so() {
    for off in [sys(3, 0, 0, 0) & !(1 << 26), sys(0, 0, 0, 0)] {
        let ops = send(0, off, &[word(1, 5, 0, 5), 0], div(1) | blocks(1));
        let mut p = run_program(&ops, &[], End::Spin, 30_000);
        let t0 = started(&p);
        // The first code's level, held.
        assert_eq!(changes(&mut p.chip, 4, t0), [(t0, true)]);
        let w = warnings(&mut p.chip);
        assert!(w.iter().any(|w| w.contains("rmt_sclk")), "{w:?}");
    }
}

#[test]
fn a_new_clock_goes_on_from_the_cycles_already_sent() {
    let conf = div(1) | blocks(1);
    let mut ops = send(0, sys(3, 0, 0, 0), &[word(1, 100, 0, 100), 0], conf);
    // Halved while the first code is sent.
    ops.push(Op::Write(SYS_CONF, sys(3, 1, 0, 0)));
    let mut p = run_program(&ops, &[], End::Spin, 30_000);
    let [.., t0, change] = p.stores[..] else {
        panic!()
    };
    let done = (change - t0) / XTAL;
    let fall = change + (100 - done) * 2 * XTAL;
    assert_eq!(changes(&mut p.chip, 4, t0), [(t0, true), (fall, false)]);
}

#[test]
fn systems_reset_bit_resets_it_and_holds_it() {
    let conf = div(1) | blocks(1);
    let mut ops = send(0, sys(3, 0, 0, 0), &[word(1, 1000, 0, 0)], conf);
    ops.extend([
        Op::Write(PERIP_RST_EN0, 1 << 9),
        Op::Read(PERIP_RST_EN0),
        Op::Write(SYS_CONF, sys(3, 7, 0, 0)),
        Op::Write(PERIP_RST_EN0, 0),
        Op::Read(SYS_CONF),
        Op::Read(tx_conf(0)),
        Op::Read(INT_RAW),
    ]);
    let mut p = run_program(&ops, &[], End::Spin, 30_000);
    assert_eq!(values(&p), [1 << 9, 0x0500_0010, 0x0071_0200, 0]);
    let [.., t0, reset, _, _] = p.stores[..] else {
        panic!()
    };
    assert_eq!(changes(&mut p.chip, 4, t0), [(t0, true), (reset, false)]);
    assert_eq!(warnings(&mut p.chip), Vec::<String>::new());
}

#[test]
fn a_copy_made_in_a_frame_sends_the_same_edges() {
    let codes: Vec<u32> = (0..47)
        .map(|k| word(1, 5 + k, 0, 60 - k))
        .chain([0])
        .collect();
    let mut ops = vec![Op::Write(duty(0), 3 << 16 | 5)];
    let conf = div(2) | blocks(1) | CARRIER_EN | EFF_EN | CARRIER_HIGH;
    ops.extend(send(0, sys(2, 0, 1, 3), &codes, conf));
    let mut p = run_program(&ops, &[], End::Spin, 0);
    let t0 = started(&p);
    run_to(&mut p.chip, t0 + 70_001);
    p.chip.take_changes(&mut Vec::new());
    let mut copy = p.chip.clone();
    run_to(&mut p.chip, t0 + 400_000);
    let edges = changes(&mut p.chip, 4, t0);
    assert!(edges.len() > 100);
    // The copy in short steps.
    while copy.now() < t0 + 400_000 {
        let next = copy.now() + 777;
        run_to(&mut copy, next.min(t0 + 400_000));
    }
    assert_eq!(changes(&mut copy, 4, t0), edges);
}

#[test]
fn light_sleep_holds_a_frame_until_the_wake_up() {
    const RTC: u32 = 0x6000_8000;
    // A sleep ended by GPIO9 low (level type 4, WAKEUP_ENABLE) in the first code.
    let conf = div(1) | blocks(1);
    let mut ops = vec![
        Op::Write(IO_MUX + 0x04 + 4 * 9, 1 << 12 | 1 << 9),
        Op::Write(GPIO + 0x74 + 4 * 9, 4 << 7 | 1 << 10),
        Op::Write(RTC + 0x3C, (1 << 2) << 15),
    ];
    ops.extend(send(0, sys(3, 0, 0, 0), &[word(1, 4000, 0, 0)], conf));
    ops.push(Op::Write(RTC + 0x18, 1 << 31));
    let inputs = [(9, true, 1), (9, false, 200_000)];
    let mut p = run_program(&ops, &inputs, End::Spin, 400_000);
    let [.., t0, slept] = p.stores[..] else {
        panic!()
    };
    let changes = changes(&mut p.chip, 4, t0);
    assert_eq!(changes.len(), 2, "{changes:?}");
    let fall = changes[1].0;
    // Woken at 200 000 within the pad's few APB cycles, the whole cycles sent kept.
    let left = 4000 * XTAL - (slept - t0) / XTAL * XTAL;
    let woke = fall - left;
    assert!((200_000..200_000 + 5 * 24).contains(&woke), "{woke}");
}

// The receivers.

/// Receiver 0 (channel 2) from GPIO6, `conf0` and `conf1`'s other bits latched with
/// RX_EN; then `after`.
fn receive(conf0: u32, conf1: u32, after: &[Op]) -> Vec<Op> {
    let mut ops = vec![
        pad(6),
        in_sel(51, 6),
        Op::Write(SYS_CONF, sys(3, 0, 0, 0)),
        Op::Write(rx_conf0(0), conf0),
        Op::Write(rx_conf1(0), RX_START | conf1),
    ];
    ops.extend(after);
    ops
}

/// GPIO6's levels: from `t`, high and low in turn, each for so many ticks.
fn pulses(t: Ticks, lengths: &[Ticks]) -> Vec<(usize, bool, Ticks)> {
    let mut at = t;
    let mut out = Vec::new();
    for (k, len) in lengths.iter().enumerate() {
        out.push((6, k % 2 == 0, at));
        at += len;
    }
    out.push((6, lengths.len().is_multiple_of(2), at));
    out
}

#[test]
fn a_receiver_stores_each_levels_time_and_ends_on_an_idle_line() {
    // clk_div 10 crystal cycles, 120 ticks: 4, 6, 2 cycles, then idle.
    let u = 240;
    let read = [
        Op::Nop(1200),
        Op::Read(block(2)),
        Op::Read(block(2) + 4),
        Op::Read(INT_RAW),
        Op::Read(rx_status(0)),
    ];
    let ops = receive(rx0(10, 50), 0, &read);
    let p = run_program(&ops, &pulses(12_000, &[2 * u, 3 * u, u]), End::Spin, 0);
    let v = values(&p);
    assert_eq!(v[0], word(1, 4, 0, 6));
    assert_eq!(v[1], word(1, 2, 0, 0));
    assert_eq!(v[2], RX_END);
    assert_eq!(
        v[3] & 0x1FF,
        96 + 2,
        "MEM_WADDR_EX: two words past the block's start"
    );
    // Ending on a word's low code: the marker takes it.
    let p = run_program(&ops, &pulses(12_000, &[2 * u, 3 * u]), End::Spin, 0);
    let v = values(&p);
    assert_eq!(v[..3], [word(1, 4, 0, 6), word(1, 0, 0, 0), RX_END]);
    assert_eq!(v[3] & 0x1FF, 98);
}

#[test]
fn a_reception_ends_one_cycle_past_idle_thres() {
    // clk_div 200 crystal cycles, 2 400 ticks; IDLE_THRES 3: the end at the fourth.
    let ops = receive(rx0(200, 3), 0, &[Op::Read(INT_RAW); 400]);
    let edge = 9_600;
    let p = run_program(&ops, &[(6, true, edge)], End::Spin, 0);
    let k = p.reads.iter().position(|r| r.1 & RX_END != 0).unwrap();
    let end = edge + 4 * 2_400;
    // The pad's synchronizer delays the edge by a few APB cycles.
    let window = end..end + 5 * 24 + 100;
    assert!(window.contains(&p.reads[k].0), "{}", p.reads[k].0);
}

#[test]
fn a_line_that_never_changes_ends_nothing() {
    let ops = receive(rx0(1, 1), 0, &[Op::Nop(500), Op::Read(INT_RAW)]);
    let p = run_program(&ops, &[], End::Spin, 0);
    assert_eq!(values(&p), [0]);
}

#[test]
fn a_full_block_is_an_error_without_wrap_and_goes_on_with_it() {
    // 100 pulses of 240 ticks, 2 cycles of 120: 100 codes and the marker, 51 words.
    let lengths: Vec<Ticks> = (0..100).map(|k| if k < 98 { 240 } else { 480 }).collect();
    let read = [
        Op::Nop(1800),
        Op::Read(INT_RAW),
        Op::Read(rx_status(0)),
        Op::Read(block(2)),
        Op::Read(block(2) + 4),
        Op::Read(block(2) + 8),
        Op::Read(block(2) + 12),
        Op::Read(block(3)),
    ];
    let run = |conf1: u32| {
        let mut ops = vec![Op::Write(rx_lim(0), 24)];
        ops.extend(receive(rx0(10, 50), conf1, &read));
        values(&run_program(&ops, &pulses(12_000, &lengths), End::Spin, 0))
    };
    let (two, four) = (word(1, 2, 0, 2), word(1, 4, 0, 4));
    let v = run(0);
    assert_eq!(v[0], RX_ERR | RX_THR);
    assert_eq!(v[1] >> 26 & 1, 1, "MEM_FULL");
    assert_eq!(v[2..], [two, two, two, two, 0]);
    let v = run(RX_WRAP);
    assert_eq!(v[0], RX_END | RX_THR);
    assert_eq!(v[1] & 0x1FF, 96 + 3);
    assert_eq!(v[2..], [two, four, word(1, 0, 0, 0), two, 0]);
}

#[test]
fn a_block_the_apb_owns_is_not_written() {
    let read = [
        Op::Nop(800),
        Op::Read(INT_RAW),
        Op::Read(rx_status(0)),
        Op::Read(block(2)),
    ];
    let mut ops = receive(rx0(10, 20), 0, &read);
    ops[4] = Op::Write(rx_conf1(0), RX_START & !OWNER);
    let p = run_program(&ops, &pulses(12_000, &[240, 240]), End::Spin, 0);
    let v = values(&p);
    assert_eq!(v[0], RX_ERR);
    assert_eq!(v[1] >> 25 & 1, 1, "MEM_OWNER_ERR");
    assert_eq!(v[2], 0);
}

#[test]
fn the_filter_drops_pulses_shorter_than_its_threshold() {
    // 100 rmt_sclk cycles of 12 ticks: 1 200. A pulse of 1 176 goes, one of 1 200 stays.
    let read = [
        Op::Nop(1700),
        Op::Read(block(2)),
        Op::Read(block(2) + 4),
        Op::Read(INT_RAW),
    ];
    let glitch = [2_400, 1_176, 2_400, 1_200, 4_800];
    let run = |conf1: u32| {
        let ops = receive(rx0(1, 1000), conf1, &read);
        values(&run_program(&ops, &pulses(12_000, &glitch), End::Spin, 0))
    };
    let v = run(FILTER_EN | 100 << 5);
    // The first pulse, its glitch and the next are one: 5 976 ticks, 498 cycles.
    assert_eq!(v, [word(1, 498, 0, 100), word(1, 400, 0, 0), RX_END]);
    // Off, the threshold does nothing.
    let v = run(100 << 5);
    assert_eq!(v[..2], [word(1, 200, 0, 98), word(1, 200, 0, 100)]);
}

#[test]
fn rx_en_waits_for_conf_update_and_stops_with_it() {
    let read = [Op::Nop(700), Op::Read(INT_RAW), Op::Read(block(2))];
    let line = pulses(12_000, &[240, 240]);
    let mut ops = receive(rx0(10, 20), 0, &read);
    ops[4] = Op::Write(rx_conf1(0), RX_START & !RX_UPDATE);
    let p = run_program(&ops, &line, End::Spin, 0);
    assert_eq!(values(&p), [0, 0]);
    // Cleared and latched before the line changes: nothing is received.
    let mut ops = receive(rx0(10, 20), 0, &read);
    ops.insert(5, Op::Write(rx_conf1(0), OWNER | RX_UPDATE));
    let p = run_program(&ops, &line, End::Spin, 0);
    assert_eq!(values(&p), [0, 0]);
}

#[test]
fn a_receiver_told_to_remove_a_carrier_says_simf_does_not() {
    let warned = |thresholds: u32, conf0: u32| {
        let mut ops = vec![Op::Write(RMT + 0x50, thresholds)];
        ops.extend(receive(rx0(10, 20) | conf0, 0, &[]));
        let mut p = run_program(&ops, &[], End::Spin, 0);
        warnings(&mut p.chip).iter().any(|w| w.contains("carrier"))
    };
    assert!(warned(100 << 16 | 100, 1 << 28));
    // Off, or on with thresholds of 0 as the registers reset, there is none to remove.
    assert!(!warned(100 << 16 | 100, 0));
    assert!(!warned(0, 1 << 28));
}

// Cases the first mutation list showed untested.

#[test]
fn continuous_mode_goes_round_a_block_with_no_end_marker() {
    let codes = [word(1, 1, 0, 1); 48];
    let conf = div(1) | blocks(1) | CONTI;
    let mut ops = send(0, sys(3, 0, 0, 0), &codes, conf);
    ops.extend([Op::Nop(120), Op::Read(INT_RAW)]);
    let mut p = run_program(&ops, &[], End::Spin, 0);
    assert_eq!(p.reads[0].1 & (TX_ERR | TX_END), 0);
    let t0 = started(&p);
    // 122 cycles of 24 ticks: over two rounds of 96 codes of 12.
    assert!(changes(&mut p.chip, 4, t0).len() > 200);
}

#[test]
fn a_continuous_transmission_of_nothing_ends_and_says_so() {
    let conf = div(1) | blocks(1) | CONTI;
    let ops = send(0, sys(3, 0, 0, 0), &[0], conf);
    let mut p = run_program(&ops, &[], End::Spin, 10_000);
    let w = warnings(&mut p.chip);
    assert_eq!(w.len(), 1, "{w:?}");
}

#[test]
fn loop_count_reset_counts_the_loops_anew() {
    let codes = [word(1, 20, 0, 30), 0];
    let lim = 5 << 9 | LOOP_CNT_EN;
    let mut ops = vec![Op::Write(tx_lim(0), lim | LOOP_RESET)];
    ops.extend(send(0, sys(3, 0, 0, 0), &codes, div(1) | blocks(1) | CONTI));
    // A loop is 600 ticks, 25 cycles: the count starts anew after three or four.
    ops.extend([Op::Nop(85), Op::Write(tx_lim(0), lim | LOOP_RESET)]);
    ops.extend([
        Op::Nop(60),
        Op::Read(INT_RAW),
        Op::Nop(75),
        Op::Read(INT_RAW),
    ]);
    let p = run_program(&ops, &[], End::Spin, 0);
    let [.., t0, reset] = p.stores[..] else {
        panic!()
    };
    let fifth = t0 + ((reset - t0) / 600 + 5) * 600;
    assert!(p.reads[0].0 > t0 + 3000 && p.reads[0].0 < fifth);
    assert_eq!(p.reads[0].1 & TX_LOOP, 0);
    assert!(p.reads[1].0 >= fifth);
    assert_eq!(p.reads[1].1 & TX_LOOP, TX_LOOP);
}

#[test]
fn a_word_past_the_blocks_end_is_a_write_error() {
    let fifo = sys(3, 0, 0, 0) & !1;
    let mut ops = vec![
        Op::Write(SYS_CONF, fifo),
        Op::Write(tx_conf(0), div(1) | blocks(1) | APB_RST),
    ];
    ops.extend([Op::Write(RMT, 0x1234); 48]);
    ops.push(Op::Read(tx_status(0)));
    ops.push(Op::Write(RMT, 0x5678));
    ops.push(Op::Read(tx_status(0)));
    ops.push(Op::Write(SYS_CONF, fifo | 1));
    ops.push(Op::Read(block(1)));
    let p = run_program(&ops, &[], End::Spin, 0);
    assert_eq!(p.reads[0].1 >> 23 & 1, 0);
    assert_eq!(p.reads[1].1 >> 23 & 1, 1, "APB_MEM_WR_ERR");
    assert_eq!(p.reads[2].1, 0, "the next block is not written");
}

#[test]
fn the_ram_written_in_fifo_mode_is_told_of() {
    let ops = [
        Op::Write(SYS_CONF, sys(3, 0, 0, 0) & !1),
        Op::Write(block(0), 7),
    ];
    let mut p = run_program(&ops, &[], End::Spin, 0);
    let w = warnings(&mut p.chip);
    assert!(w.iter().any(|w| w.contains("RMT_APB_FIFO_MASK")), "{w:?}");
}

#[test]
fn systems_reset_keeps_the_ram() {
    let ops = [
        Op::Write(SYS_CONF, sys(3, 0, 0, 0)),
        Op::Write(block(1) + 8, 0x1234_5678),
        Op::Write(PERIP_RST_EN0, 1 << 9),
        Op::Write(PERIP_RST_EN0, 0),
        Op::Read(block(1) + 8),
    ];
    let p = run_program(&ops, &[], End::Spin, 0);
    assert_eq!(values(&p), [0x1234_5678]);
}

#[test]
fn a_level_shorter_than_a_cycle_is_stored_as_one() {
    // clk_div 200 crystal cycles, 2 400 ticks: a low of 100 ticks. A 0 would be read as
    // the end marker.
    let read = [Op::Nop(4000), Op::Read(block(2)), Op::Read(INT_RAW)];
    let ops = receive(rx0(200, 5), 0, &read);
    let p = run_program(&ops, &pulses(12_000, &[4_800, 100, 4_800]), End::Spin, 0);
    let v = values(&p);
    assert_eq!(v[0], word(1, 2, 0, 1));
    assert_eq!(v[1], RX_END);
}

#[test]
fn the_cpus_new_clock_changes_a_frame_sent_by_apb_clk() {
    // APB_CLK is the CPU's 20 MHz from the crystal, 24 ticks, then 80 MHz, 6 ticks.
    const SYSCLK_CONF: u32 = 0x600C_0058;
    let conf = div(1) | blocks(1);
    let mut ops = send(0, sys(1, 0, 0, 0), &[word(1, 100, 0, 100), 0], conf);
    ops.push(Op::Write(SYSCLK_CONF, 1 << 10 | 1));
    ops.push(Op::Nop(1));
    let mut p = run_program(&ops, &[], End::Spin, 30_000);
    let [.., t0, change] = p.stores[..] else {
        panic!()
    };
    // The new clock runs from the end of the store.
    let at = change + 24;
    let done = (at - t0) / 24;
    let fall = at + (100 - done) * 6;
    assert_eq!(changes(&mut p.chip, 4, t0), [(t0, true), (fall, false)]);
}

#[test]
fn an_edge_given_at_the_tick_of_the_receivers_last_look_is_stored() {
    // A transmitter's code ends every 960 ticks: the receiver looks at its line then too, and
    // the waiting chip stops there. A pulse given from that very tick lasts 480 ticks, 4
    // periods of 120, as any other.
    let mut ops = send(
        0,
        sys(3, 0, 0, 0),
        &[word(1, 80, 0, 80)],
        div(1) | blocks(1) | CONTI,
    );
    ops.extend(receive(rx0(10, 50), 0, &[]));
    let mut chip = run_program(&ops, &[], End::Wfi, 0).chip;
    changes(&mut chip, 4, 0);
    let mut stopped = 0;
    while stopped < 3 {
        assert!(chip.now() < 900_000, "the transmitter sends");
        chip.run(1_000_000).unwrap();
        stopped += usize::from(!changes(&mut chip, 4, 0).is_empty());
    }
    let start = chip.now();
    chip.set_input(6, true, start);
    chip.set_input(6, false, start + 480);
    run_to(&mut chip, start + 12_000);
    // The core reads the word: the pulse, then the end.
    chip.poke(CODE, &asm::lw(7, 5, 0).to_le_bytes());
    chip.hart_mut().set_pc(CODE);
    chip.hart_mut().set_x(5, block(2));
    chip.step().unwrap();
    assert_eq!(chip.hart().x(7), word(1, 4, 0, 0));
}

#[test]
fn a_receiver_routed_to_a_high_pad_sees_the_edge_at_the_store() {
    // GPIO7 has been high since long before IN_SEL gives the receiver its line.
    let route = [
        pad(7),
        Op::Nop(400),
        in_sel(51, 7),
        Op::Nop(600),
        Op::Read(block(2)),
    ];
    let ops = receive(rx0(10, 50), 0, &route);
    let routed = run_program(&ops, &[(7, true, 6_000)], End::Spin, 0).stores[6];
    let inputs = [(7, true, 6_000), (7, false, routed + 1_260)];
    let p = run_program(&ops, &inputs, End::Spin, 0);
    assert_eq!(p.stores[6], routed);
    // 1 260 ticks: 10 periods of 120, and a half.
    assert_eq!(values(&p), [word(1, 10, 0, 0)]);
}

#[test]
fn a_slower_apb_clock_adds_no_edge_to_a_reception() {
    // The pad's synchronizer runs on APB_CLK, the receiver on the crystal. The CPU goes from
    // 80 MHz to 20 MHz, and APB_CLK with it (6 to 24 ticks), 588 ticks into a pulse: between two of the
    // slower clock's edges.
    const SYSCLK_CONF: u32 = 0x600C_0058;
    let mut ops = vec![
        Op::Write(SYSCLK_CONF, 1 << 10 | 1),
        Op::Write(GPIO + 0x74 + 4 * 6, 2),
    ];
    ops.extend(receive(
        rx0(10, 50),
        0,
        &[
            Op::Nop(1000),
            Op::Write(SYSCLK_CONF, 1),
            Op::Nop(500),
            Op::Read(block(2)),
        ],
    ));
    let slowed = started(&run_program(&ops, &[], End::Spin, 0));
    // 2 430 ticks: 20 periods of 120 and 30 more, or up to 72 more with the synchronizer's
    // cycles, longer at its end.
    let inputs = pulses(slowed - 588, &[2_430]);
    let p = run_program(&ops, &inputs, End::Spin, 0);
    assert_eq!(started(&p), slowed);
    assert_eq!(values(&p), [word(1, 20, 0, 0)]);
}
