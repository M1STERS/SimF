//! The timer groups' watchdogs, MWDT0 and MWDT1 (TRM v1.4 §12.2, Registers 11.10–11.17):
//! four stages counted in the cycles of APB_CLK or XTAL_CLK after a 16-bit prescaler,
//! each ending after its hold with its action (off, an interrupt, a CPU reset, a core
//! reset), looping from stage 3 to stage 0; a feed returns to stage 0. Every register is
//! guarded by the key (§12.2.2.3). EN takes effect at once; the stages, the holds, the
//! prescaler and the clock only at CONF_UPDATE_EN (the 10c2 plan's G6).
//!
//! A write's time is the start of its store's step. XTAL_CLK's edges come every 12 ticks
//! from 0, so a stage of `n` cycles started by a write at `s` ends at 12·(s/12 + n).

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::Ticks;

const TIMG: [u32; 2] = [0x6001_F000, 0x6002_0000];
const CONFIG0: u32 = 0x48;
const CONFIG1: u32 = 0x4C;
const HOLD: [u32; 4] = [0x50, 0x54, 0x58, 0x5C];
const FEED: u32 = 0x60;
const WPROTECT: u32 = 0x64;
const INT_ENA: u32 = 0x70;
const INT_RAW: u32 = 0x74;
const INT_ST: u32 = 0x78;
const INT_CLR: u32 = 0x7C;
const REGCLK: u32 = 0xFC;
const KEY: u32 = 0x50D8_3AA1;
const STATUS_1: u32 = 0x600C_2000 + 0xFC;

const EN: u32 = 1 << 31;
const CONF_UPDATE_EN: u32 = 1 << 22;
const USE_XTAL: u32 = 1 << 21;
const DIVCNT_RST: u32 = 1;
/// REGCLK at reset, and WDT_CLK_IS_ACTIVE.
const REGCLK_RESET: u32 = 3 << 29;
const WDT_CLK_IS_ACTIVE: u32 = 1 << 29;

const OFF: u32 = 0;
const INTERRUPT: u32 = 1;
const CPU: u32 = 2;
const CORE: u32 = 3;

const XTAL: Ticks = 12;

/// WDTCONFIG0 with the stages' actions.
fn stages(actions: [u32; 4]) -> u32 {
    actions[0] << 29 | actions[1] << 27 | actions[2] << 25 | actions[3] << 23
}

/// WDTCONFIG1 with a prescaler.
fn prescale(p: u32) -> u32 {
    p << 16
}

fn reg(group: usize, offset: u32) -> u32 {
    TIMG[group] + offset
}

/// The writes that set a watchdog up on XTAL_CLK and enable it: prescaler, holds, then
/// CONFIG0 (the last write, whose time starts stage 0).
fn setup(group: usize, actions: [u32; 4], holds: [u32; 4], p: u32) -> Vec<Op> {
    let mut ops = vec![Op::Write(reg(group, CONFIG1), prescale(p))];
    for (h, offset) in holds.iter().zip(HOLD) {
        ops.push(Op::Write(reg(group, offset), *h));
    }
    ops.push(Op::Write(
        reg(group, CONFIG0),
        EN | CONF_UPDATE_EN | USE_XTAL | stages(actions),
    ));
    ops
}

/// Runs `ops` once from a start as `boot` says, then the chip on to `until` (the
/// program then loops on itself).
fn run(ops: &[Op], boot: Boot, until: Ticks) -> (Esp32c3, Vec<Ticks>) {
    run_ops(ops, boot, End::Spin, until)
}

/// XTAL_CLK's edge `n` cycles after the one by `t`.
fn xtal_after(t: Ticks, n: u64) -> Ticks {
    XTAL * (t / XTAL + n)
}

#[test]
fn a_stage_ends_after_its_hold_times_the_prescaler_in_xtal_clk_cycles() {
    let ops = setup(0, [CORE, OFF, OFF, OFF], [100, 1, 1, 1], 4);
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    let r = resets(&mut chip);
    assert_eq!(r[0].0, xtal_after(t[5], 400));
    assert_eq!(r[0].1, "reset: MWDT0 core reset (cause 0x07)");
}

#[test]
fn on_apb_clk_after_the_bootloader_it_counts_80_mhz_cycles() {
    // The bootloader locks TIMG0's watchdog: the key opens it.
    let mut ops = vec![Op::Write(reg(0, WPROTECT), KEY)];
    ops.extend(setup(0, [CORE, OFF, OFF, OFF], [1000, 1, 1, 1], 3));
    let last = ops.len() - 1;
    ops[last] = Op::Write(
        reg(0, CONFIG0),
        EN | CONF_UPDATE_EN | stages([CORE, 0, 0, 0]),
    );
    let (mut chip, t) = run(&ops, Boot::Bootloader, 600_000);
    let r = resets(&mut chip);
    assert_eq!(r[0].0, 6 * (t[6] / 6 + 3000));
}

#[test]
fn the_stages_run_in_turn_and_an_off_stage_counts_its_hold_too() {
    let ops = setup(0, [INTERRUPT, OFF, INTERRUPT, CORE], [10, 20, 30, 40], 1);
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    let r = resets(&mut chip);
    assert_eq!(r[0].0, xtal_after(t[5], 100));
}

#[test]
fn after_stage_3_stage_0_runs_again() {
    // A CPU reset leaves the watchdog counting; the program, restarted, writes the same
    // configuration again, which neither feeds nor restarts it.
    let ops = setup(1, [OFF, OFF, OFF, CPU], [10, 10, 10, 10], 1);
    let (mut chip, t) = run(&ops, Boot::Bare, 100_000);
    let r = resets(&mut chip);
    assert_eq!(r[0].0, xtal_after(t[5], 40));
    assert_eq!(r[1].0, xtal_after(t[5], 80));
    assert_eq!(r[0].1, "reset: MWDT1 CPU reset (cause 0x11)");
}

#[test]
fn a_feed_returns_to_stage_0_from_0() {
    let mut ops = setup(0, [INTERRUPT, CORE, OFF, OFF], [50, 50, 1, 1], 1);
    // 40 CPU cycles are 80 XTAL_CLK cycles: the feed comes in stage 1.
    ops.push(Op::Nop(40));
    ops.push(Op::Write(reg(0, FEED), 0));
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    let r = resets(&mut chip);
    assert!(t[6] > xtal_after(t[5], 50) && t[6] < xtal_after(t[5], 100));
    assert_eq!(r[0].0, xtal_after(t[6], 100));
}

#[test]
fn a_feed_is_ignored_without_the_key() {
    let mut ops = setup(0, [INTERRUPT, CORE, OFF, OFF], [50, 50, 1, 1], 1);
    ops.push(Op::Write(reg(0, WPROTECT), 0));
    ops.push(Op::Nop(30));
    ops.push(Op::Write(reg(0, FEED), 0));
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    assert_eq!(resets(&mut chip)[0].0, xtal_after(t[5], 100));
}

#[test]
fn without_the_key_a_configuration_is_ignored() {
    let mut ops = vec![Op::Write(reg(0, WPROTECT), 0)];
    ops.extend(setup(0, [CORE, OFF, OFF, OFF], [10, 1, 1, 1], 1));
    let (mut chip, _) = run(&ops, Boot::Bare, 600_000);
    assert_eq!(resets(&mut chip), vec![]);
    let e = exec(
        &[
            Op::Write(reg(1, WPROTECT), 1),
            Op::Write(reg(1, HOLD[0]), 5),
            Op::Read(reg(1, HOLD[0])),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, 26_000_000, "Register 11.12's reset");
}

#[test]
fn stages_holds_and_the_clock_change_only_at_conf_update_en() {
    // EN alone starts stage 0 at once with what is in effect (reset: every stage off,
    // stage 0 26 000 000 APB_CLK cycles); the update then makes stage 0 a core reset of
    // 1000 XTAL_CLK cycles, the count made so far (in APB_CLK cycles, 24 ticks from
    // reset) kept.
    let ops = [
        Op::Write(reg(0, HOLD[0]), 1000),
        Op::Write(reg(0, CONFIG0), EN | USE_XTAL | stages([CORE, 0, 0, 0])),
        Op::Nop(100),
        Op::Write(
            reg(0, CONFIG0),
            EN | CONF_UPDATE_EN | USE_XTAL | stages([CORE, 0, 0, 0]),
        ),
    ];
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    let counted = t[2] / 24 - t[1] / 24;
    assert!(counted > 100);
    let r = resets(&mut chip);
    assert_eq!(r[0].0, xtal_after(t[2], 1000 - counted));
}

#[test]
fn en_cleared_stops_it_at_once() {
    let mut ops = setup(0, [CORE, OFF, OFF, OFF], [100, 1, 1, 1], 1);
    ops.push(Op::Write(
        reg(0, CONFIG0),
        USE_XTAL | stages([CORE, 0, 0, 0]),
    ));
    let (mut chip, _) = run(&ops, Boot::Bare, 600_000);
    assert_eq!(resets(&mut chip), vec![]);
}

#[test]
fn the_interrupt_stage_sets_raw_bit_1_which_drives_sources_33_and_35() {
    for group in 0..2 {
        let mut ops = vec![Op::Write(reg(group, INT_ENA), 2)];
        ops.extend(setup(
            group,
            [INTERRUPT, OFF, OFF, OFF],
            [10, 1000, 1000, 1000],
            1,
        ));
        ops.extend([
            Op::Read(reg(group, INT_RAW)),
            Op::Nop(20),
            Op::Read(reg(group, INT_RAW)),
            Op::Read(reg(group, INT_ST)),
            Op::Read(STATUS_1),
            Op::Write(reg(group, INT_CLR), 2),
            Op::Read(reg(group, INT_RAW)),
            Op::Read(STATUS_1),
        ]);
        let e = exec(&ops, Boot::Bare);
        let r: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
        let source = 1 << (2 * group + 1);
        assert_eq!(r, [0, 2, 2, source, 0, 0], "TIMG{group}");
    }
}

#[test]
fn each_group_gives_its_own_causes() {
    let cases = [
        (0, CORE, "reset: MWDT0 core reset (cause 0x07)"),
        (1, CORE, "reset: MWDT1 core reset (cause 0x08)"),
        (0, CPU, "reset: MWDT0 CPU reset (cause 0x0b)"),
        (1, CPU, "reset: MWDT1 CPU reset (cause 0x11)"),
    ];
    for (group, action, event) in cases {
        let ops = setup(group, [action, OFF, OFF, OFF], [10, 1000, 1000, 1000], 1);
        let (mut chip, _) = run(&ops, Boot::Bare, 2000);
        assert_eq!(resets(&mut chip)[0].1, event);
    }
}

#[test]
fn divcnt_rst_clears_the_prescalers_count() {
    let mut ops = setup(0, [CORE, OFF, OFF, OFF], [1, 1, 1, 1], 100);
    ops.push(Op::Nop(10));
    ops.push(Op::Write(reg(0, CONFIG1), prescale(100) | DIVCNT_RST));
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    assert_eq!(resets(&mut chip)[0].0, xtal_after(t[6], 100));
}

#[test]
fn a_prescaler_of_0_divides_by_65536() {
    let ops = setup(0, [CORE, OFF, OFF, OFF], [2, 1, 1, 1], 0);
    let (mut chip, t) = run(&ops, Boot::Bare, 2_000_000);
    assert_eq!(resets(&mut chip)[0].0, xtal_after(t[5], 2 * 65536));
}

#[test]
fn wdt_clk_is_active_cleared_pauses_the_count() {
    let mut ops = setup(0, [CORE, OFF, OFF, OFF], [100, 1, 1, 1], 1);
    ops.push(Op::Write(reg(0, REGCLK), REGCLK_RESET & !WDT_CLK_IS_ACTIVE));
    ops.push(Op::Nop(200));
    ops.push(Op::Write(reg(0, REGCLK), REGCLK_RESET));
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    let before = t[6] / XTAL - t[5] / XTAL;
    assert_eq!(resets(&mut chip)[0].0, xtal_after(t[7], 100 - before));
}

#[test]
fn a_hold_set_below_the_count_made_is_not_reached_until_a_feed() {
    let mut ops = setup(0, [CORE, OFF, OFF, OFF], [1000, 1, 1, 1], 1);
    ops.push(Op::Nop(100));
    ops.push(Op::Write(reg(0, HOLD[0]), 10));
    ops.push(Op::Write(
        reg(0, CONFIG0),
        EN | CONF_UPDATE_EN | USE_XTAL | stages([CORE, 0, 0, 0]),
    ));
    ops.push(Op::Nop(1000));
    ops.push(Op::Write(reg(0, FEED), 0));
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    assert_eq!(resets(&mut chip)[0].0, xtal_after(t[8], 10));
}

#[test]
fn a_watchdog_counting_gives_no_warning() {
    let ops = setup(0, [INTERRUPT, OFF, OFF, OFF], [10, 1000, 1000, 1000], 1);
    let (mut chip, _) = run(&ops, Boot::Bare, 2000);
    assert_eq!(warnings(&mut chip), Vec::<String>::new());
}

#[test]
fn a_hold_of_0_counts_as_1() {
    let ops = setup(0, [CORE, OFF, OFF, OFF], [0, 1, 1, 1], 1);
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    assert_eq!(resets(&mut chip)[0].0, xtal_after(t[5], 1));
}

#[test]
fn en_set_again_starts_stage_0_from_0() {
    let mut ops = setup(0, [CORE, OFF, OFF, OFF], [100, 1, 1, 1], 1);
    ops.push(Op::Nop(20));
    ops.push(Op::Write(
        reg(0, CONFIG0),
        USE_XTAL | stages([CORE, 0, 0, 0]),
    ));
    ops.push(Op::Write(
        reg(0, CONFIG0),
        EN | USE_XTAL | stages([CORE, 0, 0, 0]),
    ));
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    assert_eq!(resets(&mut chip)[0].0, xtal_after(t[7], 100));
}

#[test]
fn a_hold_set_to_the_count_made_is_not_reached_until_a_feed() {
    // The count at the update is found by a first run, whose hold (1500) the feed comes
    // before; the same program with that hold takes the same time (both holds one `li`
    // instruction).
    let build = |hold: u32| {
        let mut ops = setup(0, [CORE, OFF, OFF, OFF], [1000, 1, 1, 1], 1);
        ops.push(Op::Nop(100));
        ops.push(Op::Write(reg(0, HOLD[0]), hold));
        ops.push(Op::Write(
            reg(0, CONFIG0),
            EN | CONF_UPDATE_EN | USE_XTAL | stages([CORE, 0, 0, 0]),
        ));
        ops.push(Op::Nop(500));
        ops.push(Op::Write(reg(0, FEED), 0));
        ops
    };
    let (_, t) = run(&build(1500), Boot::Bare, 600_000);
    let counted = (t[7] / XTAL - t[5] / XTAL) as u32;
    assert!((100..1000).contains(&counted), "{counted}");
    let (mut chip, again) = run(&build(counted), Boot::Bare, 600_000);
    assert_eq!(again[..9], t[..9]);
    assert_eq!(resets(&mut chip)[0].0, xtal_after(t[8], u64::from(counted)));
}

#[test]
fn a_feed_keeps_the_prescalers_count() {
    // Only DIVCNT_RST clears it (an assumption, as T0's): stage 0 from 0 at the feed,
    // the prescaler's next output where it would have come.
    let mut ops = setup(0, [CORE, OFF, OFF, OFF], [2, 1, 1, 1], 100);
    ops.push(Op::Nop(10));
    ops.push(Op::Write(reg(0, FEED), 0));
    let (mut chip, t) = run(&ops, Boot::Bare, 600_000);
    let pre = (t[6] / XTAL - t[5] / XTAL) % 100;
    assert!(pre > 0);
    assert_eq!(resets(&mut chip)[0].0, xtal_after(t[6], 2 * 100 - pre));
}

#[test]
fn a_second_watchdogs_reset_in_the_step_after_a_cpu_reset_still_comes() {
    // MWDT0 and MWDT1, stage 0 a CPU reset each, set to end one XTAL_CLK cycle apart:
    // the core restarts at the first; the second, which a CPU reset does not stop,
    // resets it again. MWDT0's hold takes four values, so that in some the two ends fall
    // in one step of the core.
    for h0 in 1000..1004 {
        let build = |h1: u32| {
            let mut ops = setup(0, [CPU, OFF, OFF, OFF], [h0, 1_000_000, 1, 1], 1);
            ops.extend(setup(1, [CPU, OFF, OFF, OFF], [h1, 1_000_000, 1, 1], 1));
            ops
        };
        let (_, t) = run(&build(1000), Boot::Bare, 100_000);
        let end0 = xtal_after(t[5], u64::from(h0));
        let h1 = (end0 / XTAL + 1 - t[11] / XTAL) as u32;
        let (mut chip, again) = run(&build(h1), Boot::Bare, 100_000);
        assert_eq!(again[..12], t[..12]);
        let r = resets(&mut chip);
        assert_eq!(r[0].0, end0, "{h0}");
        assert_eq!(r[0].1, "reset: MWDT0 CPU reset (cause 0x0b)");
        assert_eq!(r[1].0, end0 + XTAL, "{h0}");
        assert_eq!(r[1].1, "reset: MWDT1 CPU reset (cause 0x11)");
    }
}
