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
    // 14.6 µs.
    let mut e = exec(
        &[
            Op::Read(RTCCALICFG),
            Op::Read(RTCCALICFG1),
            Op::Read(RTCCALICFG2),
            Op::Delay(20),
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
    assert_eq!(e.reads[3].1, 585 << 7 | VLD);
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn a_one_shot_of_rc_slow_clk_counts_the_crystal_and_is_ready_after_it() {
    // 16 cycles of 136 kHz: 117.65 µs, 4705.9 cycles of the 40 MHz crystal (whole ones
    // counted). From the START's sw to the reads: the delay, and 8 cycles of 24 ticks;
    // ready after 16 × 480e6 / 136e3 = 56470.6 ticks.
    let (cfg, _) = one_shot(RC_SLOW, 16, 117);
    assert_eq!(cfg & RDY, 0, "56352 ticks");
    let (cfg, value) = one_shot(RC_SLOW, 16, 118);
    assert_eq!(cfg & RDY, RDY, "56832 ticks");
    assert_eq!(value, 4705 << 7);
}

#[test]
fn a_one_shot_of_rc_fast_div_clk_is_ready_after_its_cycles() {
    // 128 cycles: 74898.3 crystal cycles, ready after 898779.4 ticks (1872.5 µs).
    let (cfg, _) = one_shot(RC_FAST_DIV, 128, 1872);
    assert_eq!(cfg & RDY, 0);
    let (cfg, value) = one_shot(RC_FAST_DIV, 128, 1873);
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
    // the threshold 200 crystal cycles (2400 ticks) in.
    let cfg = RC_SLOW | max(1);
    let e = exec(
        &[
            Op::Write(RTCCALICFG2, 200 << 7),
            Op::Write(RTCCALICFG, cfg),
            Op::Write(RTCCALICFG, cfg | START_CYCLING),
            Op::Delay(6),
            Op::Read(RTCCALICFG2),
            Op::Write(RTCCALICFG, cfg),
            Op::Write(RTCCALICFG, cfg | START_CYCLING),
            Op::Delay(8),
            Op::Read(RTCCALICFG2),
        ],
        Boot::Bare,
    );
    // About 3260 ticks in: past the threshold in the first period.
    assert_eq!(e.reads[0].1 & TIMEOUT, TIMEOUT);
    // About 4160 ticks in: 630 into the second period.
    assert_eq!(e.reads[1].1 & TIMEOUT, 0);
}

#[test]
fn a_measurement_is_ready_at_its_length_rounded_up_to_a_tick() {
    // At 80 MHz (6 ticks a cycle), 13 cycles of RC_SLOW_CLK: 13 × 480e6 / 136e3 =
    // 45882.35 ticks, so not ready at 45882 (7647 cycles) and ready at 45888.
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
        (e.reads[1].0 - start, e.reads[1].1 & RDY)
    };
    // From the first read to the second: lw, li, li and the nops.
    assert_eq!(ready(7641), (45882, 0));
    assert_eq!(ready(7642), (45888, RDY));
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
