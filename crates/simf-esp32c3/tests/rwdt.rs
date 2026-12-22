//! The RTC watchdog, RWDT (TRM v1.4 §12.2, Registers 9.31–9.37): four stages counted in
//! RTC_SLOW_CLK's cycles (RC_SLOW_CLK at 136 kHz: cycle k ends ⌈k · 60000/17⌉ ticks from
//! power-on), stage 0's hold shifted left by EFUSE_WDT_DELAY_SEL + 1, actions an
//! interrupt (source 27), a CPU, core or system reset. The bootloader leaves it armed for
//! 9 s (the 10c2 plan's Q1).

mod common;

use common::*;
use simf_esp32c3::Boot;
use simf_mcu::Ticks;

const RTC_CNTL: u32 = 0x6000_8000;
const CONFIG0: u32 = RTC_CNTL + 0x90;
const HOLD: [u32; 4] = [
    RTC_CNTL + 0x94,
    RTC_CNTL + 0x98,
    RTC_CNTL + 0x9C,
    RTC_CNTL + 0xA0,
];
const FEED: u32 = RTC_CNTL + 0xA4;
const WPROTECT: u32 = RTC_CNTL + 0xA8;
const INT_ENA: u32 = RTC_CNTL + 0x40;
const INT_RAW: u32 = RTC_CNTL + 0x44;
const INT_ST: u32 = RTC_CNTL + 0x48;
const INT_CLR: u32 = RTC_CNTL + 0x4C;
const INT_ENA_W1TS: u32 = RTC_CNTL + 0x100;
const INT_ENA_W1TC: u32 = RTC_CNTL + 0x104;
const STATUS_0: u32 = 0x600C_2000 + 0xF8;
const KEY: u32 = 0x50D8_3AA1;

const EN: u32 = 1 << 31;
const WDT_INT: u32 = 1 << 3;

/// What the bootloader leaves in WDTCONFIG0.
const BOOT_CONFIG0: u32 = 0xC007_EA00;

/// WDTCONFIG0 with the stages' actions, enabled.
fn stages(actions: [u32; 4]) -> u32 {
    EN | actions[0] << 28 | actions[1] << 25 | actions[2] << 22 | actions[3] << 19
}

/// The tick RC_SLOW_CLK's cycle `k` ends at.
fn slow_time(k: u64) -> Ticks {
    (k * 60_000).div_ceil(17)
}

/// RC_SLOW_CLK's cycle `n` cycles after the last one ended by `t`.
fn slow_after(t: Ticks, n: u64) -> Ticks {
    slow_time(t * 17 / 60_000 + n)
}

/// The writes that open the key, set the holds, then CONFIG0 (the last).
fn setup(actions: [u32; 4], holds: [u32; 4]) -> Vec<Op> {
    let mut ops = vec![Op::Write(WPROTECT, KEY)];
    for (h, r) in holds.iter().zip(HOLD) {
        ops.push(Op::Write(r, *h));
    }
    ops.push(Op::Write(CONFIG0, stages(actions)));
    ops
}

#[test]
fn after_the_bootloader_a_waiting_program_resets_at_9_000_s_and_again_9_s_on() {
    let (mut chip, _) = run_ops(&[], Boot::Bootloader, End::Wfi, 9_000_000_000);
    let r = resets(&mut chip);
    assert_eq!(
        r,
        [
            (
                4_320_000_000,
                "reset: RTC watchdog system reset (cause 0x10)".to_string()
            ),
            (
                8_640_000_000,
                "reset: RTC watchdog system reset (cause 0x10)".to_string()
            ),
        ]
    );
}

#[test]
fn esp_hals_disable_stops_it() {
    // Rwdt::disable: the key, EN and FLASHBOOT_MOD_EN cleared, locked again.
    let ops = [
        Op::Write(WPROTECT, KEY),
        Op::Write(CONFIG0, BOOT_CONFIG0 & !EN),
        Op::Write(WPROTECT, 0),
    ];
    let (mut chip, _) = run_ops(&ops, Boot::Bootloader, End::Wfi, 10_000_000_000);
    assert_eq!(resets(&mut chip), vec![]);
}

#[test]
fn stage_0_is_its_hold_shifted_left_once_in_rc_slow_clk_cycles() {
    // EFUSE_WDT_DELAY_SEL is 0 in SimF's eFuse image.
    let ops = setup([3, 0, 0, 0], [100, 1, 1, 1]);
    let (mut chip, t) = run_ops(&ops, Boot::Bare, End::Spin, 10_000_000);
    let r = resets(&mut chip);
    assert_eq!(r[0].0, slow_after(t[5], 200));
    assert_eq!(r[0].1, "reset: RTC watchdog core reset (cause 0x09)");
}

#[test]
fn the_stages_run_in_turn_each_with_its_action() {
    // 20 + 30 + 40 cycles, then a CPU reset; a CPU reset leaves the RWDT counting and
    // the restarted program's writes (the same values) do not feed it: stage 0 again.
    let ops = setup([1, 0, 0, 2], [10, 30, 40, 50]);
    let (mut chip, t) = run_ops(&ops, Boot::Bare, End::Spin, 300 * 3530);
    let r = resets(&mut chip);
    assert_eq!(r[0].0, slow_after(t[5], 140));
    assert_eq!(r[0].1, "reset: RTC watchdog CPU reset (cause 0x0d)");
    assert_eq!(r[1].0, slow_after(t[5], 280));
}

#[test]
fn action_4_is_a_system_reset() {
    let ops = setup([4, 0, 0, 0], [10, 1, 1, 1]);
    let (mut chip, t) = run_ops(&ops, Boot::Bare, End::Spin, 30 * 3530);
    let r = resets(&mut chip);
    assert_eq!(r[0].0, slow_after(t[5], 20));
    assert_eq!(r[0].1, "reset: RTC watchdog system reset (cause 0x10)");
}

#[test]
fn a_feed_takes_bit_31_and_the_key() {
    let feed = |value: u32, lock: bool| {
        let mut ops = setup([3, 0, 0, 0], [50, 1, 1, 1]);
        if lock {
            ops.push(Op::Write(WPROTECT, 0));
        }
        ops.push(Op::Nop(2000));
        ops.push(Op::Write(FEED, value));
        let (mut chip, t) = run_ops(&ops, Boot::Bare, End::Spin, 300 * 3530);
        let r = resets(&mut chip);
        (r[0].0, t)
    };
    let (at, t) = feed(1 << 31, false);
    assert!(t[6] > slow_after(t[5], 10));
    assert_eq!(at, slow_after(t[6], 100), "fed");
    let (at, t) = feed(1 << 30, false);
    assert_eq!(at, slow_after(t[5], 100), "bit 30 does not feed");
    let (at, t) = feed(1 << 31, true);
    assert_eq!(at, slow_after(t[5], 100), "locked");
}

#[test]
fn the_interrupt_stage_sets_int_raw_bit_3_which_drives_source_27() {
    let mut ops = vec![Op::Write(INT_ENA_W1TS, WDT_INT)];
    ops.extend(setup([1, 0, 0, 0], [2, 1000, 1000, 1000]));
    ops.extend([
        Op::Read(INT_RAW),
        Op::Delay(50),
        Op::Read(INT_RAW),
        Op::Read(INT_ST),
        Op::Read(STATUS_0),
        Op::Write(INT_ENA_W1TC, WDT_INT),
        Op::Read(INT_ST),
        Op::Read(STATUS_0),
        Op::Read(INT_ENA),
        Op::Write(INT_CLR, WDT_INT),
        Op::Read(INT_RAW),
    ]);
    let e = exec(&ops, Boot::Bare);
    let r: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
    assert_eq!(r, [0, WDT_INT, WDT_INT, 1 << 27, 0, 0, 0, 0]);
}

#[test]
fn a_hold_written_takes_effect_at_once() {
    // No CONF_UPDATE_EN in the RTC watchdog: a hold written while its stage runs holds
    // it to the new value.
    let mut ops = setup([3, 0, 0, 0], [5000, 1, 1, 1]);
    ops.push(Op::Write(HOLD[0], 100));
    let (mut chip, t) = run_ops(&ops, Boot::Bare, End::Spin, 300 * 3530);
    assert_eq!(resets(&mut chip)[0].0, slow_after(t[5], 200));
}

const SWD_CONF: u32 = RTC_CNTL + 0xAC;
const SWD_WPROTECT: u32 = RTC_CNTL + 0xB0;
const SWD_KEY: u32 = 0x8F1D_312A;

#[test]
fn the_super_watchdog_left_to_count_is_warned_of_once() {
    // AUTO_FEED_EN (bit 31) cleared without DISABLE (bit 30): SimF does not count it.
    let warned = |values: &[u32]| {
        let mut ops = vec![Op::Write(SWD_WPROTECT, SWD_KEY)];
        ops.extend(values.iter().map(|v| Op::Write(SWD_CONF, *v)));
        let mut e = exec(&ops, Boot::Bootloader);
        warnings(&mut e.chip)
    };
    let w = warned(&[0x04B0_0000, 0x04B0_0000]);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("super watchdog"), "{}", w[0]);
    assert_eq!(warned(&[0x84B0_0000, 0x44B0_0000]), Vec::<String>::new());
}

#[test]
fn on_one_tick_the_rtc_watchdogs_system_reset_wins_over_mwdt0s_cpu_reset() {
    // RC_SLOW_CLK's cycle 17·j ends at 60 000·j ticks, on an XTAL_CLK edge: the RWDT's
    // stage 0 (a system reset) and MWDT0's (a CPU reset) are set to end there together;
    // the stronger reset is the one carried out.
    let build = |h: u32, h2: u32| {
        let mut ops = setup([4, 0, 0, 0], [h, 1, 1, 1]);
        ops.extend([
            Op::Write(0x6001_F04C, 1 << 16),
            Op::Write(0x6001_F050, h2),
            Op::Write(0x6001_F048, 1 << 31 | 1 << 22 | 1 << 21 | 2 << 29),
        ]);
        ops
    };
    let (_, t) = run_ops(&build(17, 10_000), Boot::Bare, End::Spin, 1);
    let e = t[5] * 17 / 60_000;
    let k = (1..)
        .map(|j| 17 * j)
        .find(|k| *k > e + 20 && (k - e) % 2 == 0)
        .unwrap();
    let end = slow_time(k);
    assert_eq!(end % 12, 0);
    let (h, h2) = (((k - e) / 2) as u32, (end / 12 - t[8] / 12) as u32);
    let (mut chip, again) = run_ops(&build(h, h2), Boot::Bare, End::Spin, end + 100_000);
    assert_eq!(again[..9], t[..9]);
    let r = resets(&mut chip);
    assert_eq!(r[0].0, end);
    assert_eq!(r[0].1, "reset: RTC watchdog system reset (cause 0x10)");
}
