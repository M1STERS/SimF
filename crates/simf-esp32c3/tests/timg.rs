//! The timer groups' RTC slow clock calibration (TRM v1.4 §11.2.5, §11.3.4, Registers
//! 11.18–11.20) and the watchdogs' write protection (§12.2.2.3), TIMG's and RTC_CNTL's.
//! The watchdogs' counting is tested in `mwdt.rs` and `rwdt.rs`.

mod common;

use common::*;
use simf_esp32c3::Boot;

const TIMG0: u32 = 0x6001_F000;
const TIMG1: u32 = 0x6002_0000;
const RTCCALICFG: u32 = TIMG0 + 0x68;
const RTCCALICFG1: u32 = TIMG0 + 0x6C;
const RTCCALICFG2: u32 = TIMG0 + 0x80;

const START: u32 = 1 << 31;
const RDY: u32 = 1 << 15;
const START_CYCLING: u32 = 1 << 12;
const TIMEOUT: u32 = 1;
const VLD: u32 = 1;
/// CLK_SEL (bits 14:13).
const RC_SLOW: u32 = 0 << 13;
const RC_FAST_DIV: u32 = 1 << 13;
const XTAL32K: u32 = 2 << 13;

fn max(cycles: u32) -> u32 {
    cycles << 16
}

/// The tick of 480 MHz RC_SLOW_CLK's cycle `k` ends at: 480e6 / 136e3 = 60000/17 ticks
/// a cycle, from power-on.
fn rc_slow_edge(k: u64) -> u64 {
    (60_000 * k).div_ceil(17)
}

/// A measurement of `cycles` of RC_SLOW_CLK started at tick `start`: the tick it ends
/// at, and the crystal's edges (every 12 ticks) counted from RC_SLOW_CLK's first edge
/// after the start to its `cycles`-th after that.
fn rc_slow_measured(start: u64, cycles: u64) -> (u64, u32) {
    let first = (0..).find(|&k| rc_slow_edge(k) > start).unwrap();
    let (from, to) = (rc_slow_edge(first), rc_slow_edge(first + cycles));
    let counted = (from + 1..=to).filter(|t| t % 12 == 0).count();
    (to, counted as u32)
}

/// A one-shot measurement of `cycles` of `clock`, then a delay, then RTCCALICFG and
/// RTCCALICFG1.
fn one_shot(clock: u32, cycles: u32, delay_us: u32) -> (u32, u32) {
    let cfg = clock | max(cycles);
    let e = exec(
        &[
            Op::Write(RTCCALICFG, cfg),
            Op::Write(RTCCALICFG, cfg | START),
            Op::Delay(delay_us),
            Op::Read(RTCCALICFG),
            Op::Read(RTCCALICFG1),
        ],
        Boot::Bare,
    );
    (e.reads[0].1, e.reads[1].1)
}

#[test]
fn at_reset_the_unit_measures_rc_fast_div_clk_over_and_over() {
    // Register 11.18's reset: MAX 1, CLK_SEL 1 (RC_FAST_DIV_CLK), START_CYCLING 1.
    // RC_FAST_DIV_CLK is 17.5 MHz / 256 (§6.2.3): a cycle is 585.14 XTAL_CLK cycles,
    // 14.6 µs. The first starts at the clock's first edge, tick 7022, and ends at its
    // second, 14044 (29.3 µs): the crystal's edges 586 to 1170 are between them.
    let mut e = exec(
        &[
            Op::Read(RTCCALICFG),
            Op::Read(RTCCALICFG1),
            Op::Read(RTCCALICFG2),
            Op::Delay(28),
            Op::Read(RTCCALICFG1),
            Op::Delay(1),
            Op::Read(RTCCALICFG1),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, max(1) | RC_FAST_DIV | START_CYCLING);
    assert_eq!(e.reads[1].1, 0, "no measurement done yet");
    assert_eq!(
        e.reads[2].1,
        0x1ff_ffff << 7 | 3 << 3,
        "Register 11.20's reset"
    );
    assert_eq!(e.reads[3].1, 0, "at tick {}", e.reads[3].0);
    assert!(e.reads[3].0 < 14_044 && e.reads[4].0 >= 14_044);
    assert_eq!(e.reads[4].1, 585 << 7 | VLD);
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn a_one_shot_of_rc_slow_clk_counts_the_crystal_and_is_ready_after_it() {
    // 16 cycles of 136 kHz: 117.65 µs, 4705.88 cycles of the 40 MHz crystal. Started
    // within the first cycle, from its end (tick 3530, after 294 crystal edges) to the
    // 17th's (60000, 125 µs, the 5000th): 4706.
    let (cfg, _) = one_shot(RC_SLOW, 16, 124);
    assert_eq!(cfg & RDY, 0);
    let (cfg, value) = one_shot(RC_SLOW, 16, 125);
    assert_eq!(cfg & RDY, RDY);
    assert_eq!(value, 4706 << 7);
}

/// One-shot measurements of `cycles` of RC_SLOW_CLK one after another, `delay_us` for
/// each: each one's count and the one [`rc_slow_measured`] gives for its start.
fn many_one_shots(cycles: u32, delay_us: u32, times: usize) -> Vec<(u32, u32)> {
    let cfg = RC_SLOW | max(cycles);
    let each = [
        Op::Write(RTCCALICFG, cfg),
        Op::Write(RTCCALICFG, cfg | START),
        Op::Read(RTCCALICFG),
        Op::Delay(delay_us),
        Op::Read(RTCCALICFG),
        Op::Read(RTCCALICFG1),
    ];
    let ops: Vec<Op> = (0..times).flat_map(|_| each).collect();
    let e = exec(&ops, Boot::Bare);
    e.reads
        .chunks(3)
        .map(|r| {
            // The START's sw ran 3 cycles of 24 ticks before the read (li, li).
            let (end, counted) = rc_slow_measured(r[0].0 - 3 * 24, u64::from(cycles));
            assert!(r[1].0 >= end, "the delay is too short");
            assert_eq!(r[1].1 & RDY, RDY);
            (r[2].1 >> 7, counted)
        })
        .collect()
}

#[test]
fn the_count_of_rc_slow_clk_depends_on_where_the_measurement_starts() {
    // 60000/17 ticks a cycle against 12 a crystal cycle: the count is 4706 from 15 of 17
    // edges and 4705 from the other two, 4705.88 on average.
    let counts = many_one_shots(16, 133, 170);
    for &(value, counted) in &counts {
        assert_eq!(value, counted);
        assert!(value == 4705 || value == 4706, "{value}");
    }
    let mean = counts.iter().map(|&(v, _)| f64::from(v)).sum::<f64>() / counts.len() as f64;
    assert!((mean - 4705.88).abs() < 0.02, "{mean}");
    // ESP-IDF's 1024 cycles: 301176.47 crystal cycles.
    let counts = many_one_shots(1024, 7543, 17);
    for &(value, counted) in &counts {
        assert_eq!(value, counted);
        assert!(value == 301_176 || value == 301_177, "{value}");
    }
    assert!(counts.iter().any(|c| c.0 == 301_176) && counts.iter().any(|c| c.0 == 301_177));
}

#[test]
fn a_measurement_of_no_cycles_ends_at_the_first_edge_with_0() {
    for (mode, ready) in [(START, RTCCALICFG), (START_CYCLING, RTCCALICFG1)] {
        let e = exec(
            &[
                Op::Write(RTCCALICFG, RC_SLOW),
                Op::Write(RTCCALICFG, RC_SLOW | mode),
                Op::Read(ready),
                Op::Delay(8),
                Op::Read(ready),
                Op::Read(RTCCALICFG1),
            ],
            Boot::Bare,
        );
        let bit = if mode == START { RDY } else { VLD };
        assert_eq!([e.reads[0].1 & bit, e.reads[1].1 & bit], [0, bit]);
        assert_eq!(e.reads[2].1 >> 7, 0);
    }
}

#[test]
fn a_one_shot_of_rc_fast_div_clk_is_ready_after_its_cycles() {
    // 128 cycles: 74898.3 crystal cycles, from the clock's first edge (tick 7022) to its
    // 129th (905802, 1887.1 µs).
    let (cfg, _) = one_shot(RC_FAST_DIV, 128, 1886);
    assert_eq!(cfg & RDY, 0);
    let (cfg, value) = one_shot(RC_FAST_DIV, 128, 1887);
    assert_eq!(cfg & RDY, RDY);
    assert_eq!(value, 74898 << 7);
}

#[test]
fn a_board_without_a_32k_crystal_never_finishes_and_times_out() {
    let cfg = XTAL32K | max(16);
    let e = exec(
        &[
            Op::Write(RTCCALICFG2, 100 << 7),
            Op::Write(RTCCALICFG, cfg),
            Op::Write(RTCCALICFG, cfg | START),
            Op::Read(RTCCALICFG2),
            Op::Delay(10),
            Op::Read(RTCCALICFG),
            Op::Read(RTCCALICFG2),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1 & TIMEOUT, 0, "3 cycles: 6 crystal cycles");
    assert_eq!(e.reads[1].1 & RDY, 0);
    assert_eq!(e.reads[2].1 & TIMEOUT, TIMEOUT, "over 100 crystal cycles");
}

#[test]
fn esp_hals_wait_for_the_measurement_running_at_reset_times_out() {
    // esp-hal (clock/mod.rs measure_rtc_clock) finds START_CYCLING set, sets the
    // timeout's threshold to 1 and waits for RDY or TIMEOUT.
    let e = exec(
        &[
            Op::Write(RTCCALICFG2, 1 << 7 | 3 << 3),
            Op::Read(RTCCALICFG2),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1 & TIMEOUT, TIMEOUT);
}

#[test]
fn clearing_start_clears_rdy_and_the_read_only_bits_ignore_writes() {
    let cfg = RC_SLOW | max(1);
    let e = exec(
        &[
            Op::Write(RTCCALICFG, cfg),
            Op::Write(RTCCALICFG, cfg | START),
            Op::Delay(20),
            Op::Read(RTCCALICFG),
            Op::Write(RTCCALICFG, cfg),
            Op::Read(RTCCALICFG),
            Op::Write(RTCCALICFG1, 0xffff_ffff),
            Op::Read(RTCCALICFG1),
            Op::Write(RTCCALICFG, cfg | RDY),
            Op::Read(RTCCALICFG),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1 & RDY, RDY);
    assert_eq!(e.reads[1].1 & RDY, 0);
    assert_eq!(e.reads[2].1, 294 << 7, "the last measurement's value stays");
    assert_eq!(e.reads[3].1 & RDY, 0);
}

const WDTCONFIG0: u32 = 0x48;
const WDTWPROTECT: u32 = 0x64;
const WDT_KEY: u32 = 0x50D8_3AA1;

#[test]
fn a_timg_watchdog_is_unprotected_at_reset_and_protected_by_another_key() {
    for base in [TIMG0, TIMG1] {
        let mut e = exec(
            &[
                Op::Read(base + WDTCONFIG0),
                Op::Read(base + WDTWPROTECT),
                Op::Write(base + WDTCONFIG0, 0x0004_C000 | 1 << 20),
                Op::Read(base + WDTCONFIG0),
                Op::Write(base + WDTWPROTECT, 0),
                Op::Write(base + WDTCONFIG0, 0x0004_C000),
                Op::Read(base + WDTCONFIG0),
                Op::Write(base + WDTWPROTECT, WDT_KEY),
                Op::Write(base + WDTCONFIG0, 0x0004_C000),
                Op::Read(base + WDTCONFIG0),
            ],
            Boot::Bare,
        );
        assert_eq!(e.reads[0].1, 0x0004_C000, "Register 11.10's reset");
        assert_eq!(e.reads[1].1, WDT_KEY, "Register 11.17's reset");
        assert_eq!(e.reads[2].1, 0x0004_C000 | 1 << 20);
        assert_eq!(
            e.reads[3].1,
            0x0004_C000 | 1 << 20,
            "ignored while protected"
        );
        assert_eq!(e.reads[4].1, 0x0004_C000);
        assert!(warnings(&mut e.chip).is_empty());
    }
}

const RTC_CNTL: u32 = 0x6000_8000;
const RWDT_CONFIG0: u32 = RTC_CNTL + 0x90;
const RWDT_WPROTECT: u32 = RTC_CNTL + 0xA8;
const SWD_CONF: u32 = RTC_CNTL + 0xAC;
const SWD_WPROTECT: u32 = RTC_CNTL + 0xB0;
const SWD_KEY: u32 = 0x8F1D_312A;

#[test]
fn the_rtc_watchdog_is_protected_at_reset() {
    let mut e = exec(
        &[
            Op::Read(RWDT_CONFIG0),
            Op::Write(RWDT_CONFIG0, 0),
            Op::Read(RWDT_CONFIG0),
            Op::Write(RWDT_WPROTECT, WDT_KEY),
            Op::Write(RWDT_CONFIG0, 0),
            Op::Read(RWDT_CONFIG0),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, 0x0001_3200, "Register 9.31's reset");
    assert_eq!(e.reads[1].1, 0x0001_3200);
    assert_eq!(e.reads[2].1, 0);
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn the_super_watchdog_takes_its_own_key() {
    let disable = 0x04B0_0000 | 1 << 30;
    let e = exec(
        &[
            Op::Read(SWD_CONF),
            Op::Write(SWD_WPROTECT, WDT_KEY),
            Op::Write(SWD_CONF, disable),
            Op::Read(SWD_CONF),
            Op::Write(SWD_WPROTECT, SWD_KEY),
            Op::Write(SWD_CONF, disable),
            Op::Read(SWD_CONF),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, 0x04B0_0000);
    assert_eq!(e.reads[1].1, 0x04B0_0000, "not the RWDT's key");
    assert_eq!(e.reads[2].1, disable);
}

#[test]
fn the_timeout_is_more_than_thres_crystal_cycles() {
    // As above: 3 cycles from START to the read, 6 crystal cycles.
    let reads = |thres: u32| {
        let cfg = XTAL32K | max(16);
        let e = exec(
            &[
                Op::Write(RTCCALICFG2, thres << 7),
                Op::Write(RTCCALICFG, cfg),
                Op::Write(RTCCALICFG, cfg | START),
                Op::Read(RTCCALICFG2),
            ],
            Boot::Bare,
        );
        e.reads[0].1 & TIMEOUT
    };
    assert_eq!(reads(6), 0);
    assert_eq!(reads(5), TIMEOUT);
}

#[test]
fn a_periodic_measurements_timeout_counts_from_each_period() {
    // RC_SLOW_CLK, MAX 1: a period of 480e6 / 136e3 = 3529.4 ticks, 294 crystal cycles;
    // the threshold 200 crystal cycles (2400 ticks) in. The first counts from the START
    // (while the unit waits for the clock's edge), the next ones from the edge the one
    // before ended at.
    let cfg = RC_SLOW | max(1);
    let e = exec(
        &[
            Op::Write(RTCCALICFG2, 200 << 7),
            Op::Write(RTCCALICFG, cfg),
            Op::Write(RTCCALICFG, cfg | START_CYCLING),
            Op::Delay(6),
            Op::Read(RTCCALICFG2),
            Op::Delay(8),
            Op::Read(RTCCALICFG2),
            Op::Delay(4),
            Op::Read(RTCCALICFG2),
        ],
        Boot::Bare,
    );
    let (ends, _) = rc_slow_measured(0, 1);
    assert_eq!(ends, 7059);
    // Before the clock's first edge, over 2400 ticks from the START.
    assert!((2700..3530).contains(&e.reads[0].0), "{}", e.reads[0].0);
    assert_eq!(e.reads[0].1 & TIMEOUT, TIMEOUT);
    // In the second period, under 2400 ticks from its start, then over.
    assert!(
        (ends..ends + 2400).contains(&e.reads[1].0),
        "{}",
        e.reads[1].0
    );
    assert_eq!(e.reads[1].1 & TIMEOUT, 0);
    assert!(
        (ends + 2412..10_589).contains(&e.reads[2].0),
        "{}",
        e.reads[2].0
    );
    assert_eq!(e.reads[2].1 & TIMEOUT, TIMEOUT);
}

#[test]
fn a_measurement_is_ready_at_its_last_edge() {
    // At 80 MHz (6 ticks a cycle), 13 cycles of RC_SLOW_CLK from its first edge after
    // the START: not ready at the last cycle before the edge that ends them, ready at
    // the next.
    let cfg = RC_SLOW | max(13);
    let ready = |nops: u32| {
        let e = exec(
            &[
                Op::Write(RTCCALICFG, cfg),
                Op::Write(RTCCALICFG, cfg | START),
                Op::Read(RTCCALICFG),
                Op::Nop(nops),
                Op::Read(RTCCALICFG),
            ],
            Boot::Bootloader,
        );
        // The START's sw ran 3 cycles before the first read (li, li).
        let start = e.reads[0].0 - 3 * 6;
        (start, e.reads[1].0, e.reads[1].1 & RDY)
    };
    let (start, read, _) = ready(0);
    let (end, _) = rc_slow_measured(start, 13);
    let nops = (end - read).div_ceil(6) as u32;
    let (_, at, rdy) = ready(nops - 1);
    assert!(at < end && end - at <= 6, "{at} {end}");
    assert_eq!(rdy, 0);
    let (_, at, rdy) = ready(nops);
    assert!(at >= end && at - end < 6, "{at} {end}");
    assert_eq!(rdy, RDY);
}

#[test]
fn the_watchdogs_keep_only_their_writable_bits() {
    // TIMG's WDTCONFIG0 (Register 11.10): bits 11:0 reserved, CONF_UPDATE_EN (bit 22)
    // write-only. RTC_CNTL's (Register 9.31): bits 10 and 8:0 reserved, as the TRM gives
    // them (esp32c3's PAC 0.33 has chip-reset fields there).
    let e = exec(
        &[
            Op::Write(TIMG0 + WDTCONFIG0, !0),
            Op::Read(TIMG0 + WDTCONFIG0),
            Op::Write(RWDT_WPROTECT, WDT_KEY),
            Op::Write(RWDT_CONFIG0, !0),
            Op::Read(RWDT_CONFIG0),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, 0xFFBF_F000);
    assert_eq!(e.reads[1].1, 0xFFFF_FA00);
}
