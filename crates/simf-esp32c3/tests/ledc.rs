//! The LED PWM controller (TRM v1.4 chapter 32): its timers' counters from their clock
//! source and fractional divider, each channel's output high at Hpoint and low at
//! Lpoint = Hpoint + DUTY[18:4] on its matrix signal (45–50), the dither of DUTY[3:0],
//! PARA_UP, fades, the overflow counter, the interrupts and their source (23).
//!
//! The rulings where the TRM is silent (each in the module's docs): the divider's
//! A + 1 periods fall at ⌊k·(256·A + B)/256⌋ clock cycles, a dither's longer periods at
//! ⌊(p + 1)·f/16⌋ − ⌊p·f/16⌋ = 1; a timer counts from 0 at the store that clears RST,
//! with the CONF it has then, and that start latches its channels as an overflow does;
//! a channel's PARA_UP acts at once while its timer does not count; at Hpoint =
//! Lpoint the output stays low; a fade's first step comes DUTY_CYCLE overflows after
//! it starts.

mod common;

use common::*;
use simf_esp32c3::Esp32c3;
use simf_mcu::Ticks;

const LEDC: u32 = 0x6001_9000;
const CONF0: u32 = 0x00;
const HPOINT: u32 = 0x04;
const DUTY: u32 = 0x08;
const CONF1: u32 = 0x0C;
const DUTY_R: u32 = 0x10;
const TCONF: u32 = 0x00;
const TVALUE: u32 = 0x04;
const INT_RAW: u32 = LEDC + 0xC0;
const INT_ST: u32 = LEDC + 0xC4;
const INT_ENA: u32 = LEDC + 0xC8;
const INT_CLR: u32 = LEDC + 0xCC;
const CONF: u32 = LEDC + 0xD0;
const DATE: u32 = LEDC + 0xFC;

// CHn_CONF0's bits (Register 32.1).
const SIG_OUT_EN: u32 = 1 << 2;
const IDLE_LV: u32 = 1 << 3;
const PARA_UP: u32 = 1 << 4;
const fn ovf_num(n: u32) -> u32 {
    n << 5
}
const OVF_CNT_EN: u32 = 1 << 15;

// TIMERx_CONF's bits (Register 32.7).
const PAUSE: u32 = 1 << 22;
const RST: u32 = 1 << 23;
const TIMER_PARA_UP: u32 = 1 << 25;

/// INT_RAW's bits (Register 32.9).
const TIMER0_OVF: u32 = 1 << 0;
const DUTY_CHNG_END_CH0: u32 = 1 << 4;
const OVF_CNT_CH0: u32 = 1 << 10;

/// The interrupt matrix's INTR_STATUS_0: the sources' levels, 0–31.
const INTR_STATUS_0: u32 = 0x600C_20F8;
const LEDC_SOURCE: u32 = 23;

const GPIO: u32 = 0x6000_4000;
const IO_MUX: u32 = 0x6000_9000;
fn out_sel(n: u32) -> u32 {
    GPIO + 0x554 + 4 * n
}

/// GPIO4 to the matrix: IO MUX function 1, drive 2.
const GPIO4_MATRIX: Op = Op::Write(IO_MUX + 0x04 + 4 * 4, 1 << 12 | 2 << 10);

/// A CPU cycle from reset (Bare, 20 MHz): a GPIO register's store changes the pad at
/// its end.
const CYCLE: Ticks = 24;

/// The crystal, 40 MHz: 12 ticks.
const XTAL: Ticks = 12;
/// The APB clock from reset (Bare), 20 MHz: 24 ticks.
const APB: Ticks = 24;

fn ch(n: u32, offset: u32) -> u32 {
    LEDC + 0x14 * n + offset
}

fn timer(x: u32, offset: u32) -> u32 {
    LEDC + 0xA0 + 8 * x + offset
}

/// TIMERx_CONF counting: DUTY_RES `res`, the divider `a` + `b`/256, RST and PAUSE clear.
const fn tconf(res: u32, a: u32, b: u32) -> u32 {
    res | (a << 8 | b) << 4
}

/// CHn_CONF1: a fade of `num` steps of `scale` every `cycle` overflows, up if `inc`.
const fn conf1(scale: u32, cycle: u32, num: u32, inc: bool) -> u32 {
    1 << 31 | (inc as u32) << 30 | num << 20 | cycle << 10 | scale
}

/// Channel 0 on GPIO4 through the matrix, from timer 0 on clock source `sel`, with
/// `hpoint` and `duty` (DUTY's 19 bits) and CONF0 `conf0` latched at once (the timer
/// does not count yet); then timer 0 released with `timer_conf`, the last store.
fn pwm(sel: u32, hpoint: u32, duty: u32, conf0: u32, timer_conf: u32) -> Vec<Op> {
    vec![
        GPIO4_MATRIX,
        Op::Write(out_sel(4), 45),
        Op::Write(CONF, sel),
        Op::Write(ch(0, HPOINT), hpoint),
        Op::Write(ch(0, DUTY), duty),
        Op::Write(ch(0, CONF0), conf0 | SIG_OUT_EN | PARA_UP),
        Op::Write(timer(0, TCONF), timer_conf),
    ]
}

/// The store that released the timer in [`pwm`]'s operations.
const RELEASE: usize = 6;

/// When GPIO4 starts driving channel 0's signal, low: the end of [`pwm`]'s store to
/// OUT_SEL.
fn routed(p: &Program) -> Ticks {
    p.stores[1] + CYCLE
}

/// The level changes of `periods` periods from `t0`: period `m` starting at
/// `start(m)`, high at `start(m) + high(m)` and low at `start(m) + low(m)` (None: no
/// such edge), after the output's first change to low at `first`.
fn edges(
    first: Ticks,
    periods: u64,
    start: impl Fn(u64) -> Ticks,
    high: impl Fn(u64) -> Option<Ticks>,
    low: impl Fn(u64) -> Option<Ticks>,
) -> Vec<(Ticks, Option<bool>)> {
    let mut out = vec![(first, Some(false))];
    let mut level = false;
    for m in 0..periods {
        let s = start(m);
        for (at, l) in [(high(m), true), (low(m), false)] {
            if let Some(at) = at
                && l != level
            {
                out.push((s + at, Some(l)));
                level = l;
            }
        }
    }
    out
}

/// GPIO4's changes before `until`.
fn gpio4(chip: &mut Esp32c3, until: Ticks) -> Vec<(Ticks, Option<bool>)> {
    outs(chip, 4).into_iter().filter(|c| c.0 < until).collect()
}

#[test]
fn the_registers_reset_as_the_trm_says() {
    let offsets = [
        ch(0, CONF0),
        ch(5, HPOINT),
        ch(3, DUTY),
        ch(0, CONF1),
        ch(5, CONF1),
        ch(2, DUTY_R),
        timer(0, TCONF),
        timer(3, TCONF),
        timer(1, TVALUE),
        INT_RAW,
        INT_ST,
        INT_ENA,
        CONF,
        DATE,
    ];
    let ops: Vec<Op> = offsets.iter().map(|&a| Op::Read(a)).collect();
    let p = run_program(&ops, &[], End::Spin, 0);
    let values: Vec<u32> = p.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        values,
        [
            0,
            0,
            0,
            0x4000_0000,
            0x4000_0000,
            0,
            0x0080_0000,
            0x0080_0000,
            0,
            0,
            0,
            0,
            0,
            0x1906_1700
        ]
    );
}

#[test]
fn a_channel_goes_high_at_hpoint_and_low_at_hpoint_plus_duty() {
    // The crystal divided by 2: a count every 24 ticks; 4 bits: a period of 16 counts,
    // 384 ticks (104.17 kHz, fPWM = 40 MHz / (2 · 2^4)). High at count 2, low at 2 + 5.
    let ops = pwm(3, 2, 5 << 4, 0, tconf(4, 2, 0));
    let mut p = run_program(&ops, &[], End::Spin, 50_000);
    let t0 = p.stores[RELEASE];
    let count = 2 * XTAL;
    let expected = edges(
        routed(&p),
        10,
        |m| t0 + 16 * count * m,
        |_| Some(2 * count),
        |_| Some(7 * count),
    );
    assert_eq!(gpio4(&mut p.chip, t0 + 10 * 16 * count), expected);
}

#[test]
fn a_fractional_divider_spreads_its_longer_counts_evenly() {
    // A = 2, B = 128: 2.5 cycles a count, count k at ⌊2.5·k⌋ crystal cycles; a period
    // of 16 counts is 40 cycles.
    let ops = pwm(3, 2, 5 << 4, 0, tconf(4, 2, 128));
    let mut p = run_program(&ops, &[], End::Spin, 50_000);
    let t0 = p.stores[RELEASE];
    let at = |k: u64| k * 640 / 256 * XTAL;
    let expected = edges(
        routed(&p),
        6,
        |_| t0,
        |m| Some(at(16 * m + 2)),
        |m| Some(at(16 * m + 7)),
    );
    assert_eq!(gpio4(&mut p.chip, t0 + at(96)), expected);
}

#[test]
fn rc_fast_counts_whole_ticks_of_its_fraction() {
    // RC_FAST at 17.5 MHz: 192/7 ticks a cycle; A = 1. High at count 1, low at 3.
    let ops = pwm(2, 1, 2 << 4, 0, tconf(4, 1, 0));
    let mut p = run_program(&ops, &[], End::Spin, 50_000);
    let t0 = p.stores[RELEASE];
    let at = |k: u64| k * 192 / 7;
    let expected = edges(
        routed(&p),
        4,
        |_| t0,
        |m| Some(at(16 * m + 1)),
        |m| Some(at(16 * m + 3)),
    );
    assert_eq!(gpio4(&mut p.chip, t0 + at(64)), expected);
}

#[test]
fn the_apb_clock_counts_at_its_own_rate() {
    let ops = pwm(1, 0, 3 << 4, 0, tconf(3, 1, 0));
    let mut p = run_program(&ops, &[], End::Spin, 50_000);
    let t0 = p.stores[RELEASE];
    let expected = edges(
        routed(&p),
        5,
        |m| t0 + 8 * APB * m,
        |_| Some(0),
        |_| Some(3 * APB),
    );
    assert_eq!(gpio4(&mut p.chip, t0 + 5 * 8 * APB), expected);
}

#[test]
fn dither_lengthens_duty_3_0_of_every_16_periods_spread_evenly() {
    // DUTY = 5 + 4/16: periods 3, 7, 11 and 15 of each 16 go low a count later.
    let ops = pwm(3, 2, 5 << 4 | 4, 0, tconf(4, 2, 0));
    let mut p = run_program(&ops, &[], End::Spin, 50_000);
    let t0 = p.stores[RELEASE];
    let count = 2 * XTAL;
    let expected = edges(
        routed(&p),
        32,
        |m| t0 + 16 * count * m,
        |_| Some(2 * count),
        |m| Some((7 + u64::from(m % 4 == 3)) * count),
    );
    assert_eq!(gpio4(&mut p.chip, t0 + 32 * 16 * count), expected);
}

#[test]
fn duty_0_stays_low_and_a_whole_period_stays_high() {
    let ops = pwm(3, 0, 0, 0, tconf(4, 2, 0));
    let mut p = run_program(&ops, &[], End::Spin, 20_000);
    assert_eq!(gpio4(&mut p.chip, 20_000), [(routed(&p), Some(false))]);

    // DUTY = 2^4 from Hpoint 0: Lpoint 16 is never counted. High from the release,
    // where the counter reads 0 = Hpoint.
    let ops = pwm(3, 0, 16 << 4, 0, tconf(4, 2, 0));
    let mut p = run_program(&ops, &[], End::Spin, 20_000);
    assert_eq!(
        gpio4(&mut p.chip, 20_000),
        [(routed(&p), Some(false)), (p.stores[RELEASE], Some(true))]
    );
}

#[test]
fn without_sig_out_en_the_output_is_idle_lv_at_once() {
    // A store to the LEDC changes its signal at the store's tick, as a UART's does.
    let ops = [
        GPIO4_MATRIX,
        Op::Write(out_sel(4), 45),
        Op::Write(ch(0, CONF0), IDLE_LV),
        Op::Write(ch(0, CONF0), 0),
    ];
    let mut p = run_program(&ops, &[], End::Spin, 2_000);
    assert_eq!(
        gpio4(&mut p.chip, 2_000),
        [
            (routed(&p), Some(false)),
            (p.stores[2], Some(true)),
            (p.stores[3], Some(false)),
        ]
    );
}

#[test]
fn a_new_duty_takes_effect_at_the_overflow_after_para_up() {
    // Res 6: a period of 64 counts, 1536 ticks. DUTY 9 written in period 0 waits; its
    // PARA_UP, stores later, applies at the next overflow.
    let mut ops = pwm(3, 0, 5 << 4, 0, tconf(6, 2, 0));
    ops.push(Op::Write(ch(0, DUTY), 9 << 4));
    ops.push(Op::Nop(100));
    ops.push(Op::Write(ch(0, CONF0), SIG_OUT_EN | PARA_UP));
    let mut p = run_program(&ops, &[], End::Spin, 30_000);
    let t0 = p.stores[RELEASE];
    let period = 64 * 2 * XTAL;
    let up = p.stores[RELEASE + 2];
    // The first period after the PARA_UP's store.
    let from = (up - t0) / period + 1;
    assert!(from >= 2, "the PARA_UP came {} ticks in", up - t0);
    let expected = edges(
        routed(&p),
        12,
        |m| t0 + period * m,
        |_| Some(0),
        |m| Some(if m < from { 5 } else { 9 } * 2 * XTAL),
    );
    assert_eq!(gpio4(&mut p.chip, t0 + 12 * period), expected);
}

#[test]
fn a_new_resolution_takes_effect_at_the_next_overflow() {
    // 4 bits, then 5 from the overflow after the timer's PARA_UP.
    let mut ops = pwm(3, 0, 3 << 4, 0, tconf(4, 2, 0));
    ops.push(Op::Write(timer(0, TCONF), tconf(5, 2, 0)));
    ops.push(Op::Write(timer(0, TCONF), tconf(5, 2, 0) | TIMER_PARA_UP));
    let mut p = run_program(&ops, &[], End::Spin, 30_000);
    let t0 = p.stores[RELEASE];
    let count = 2 * XTAL;
    let up = p.stores[RELEASE + 2];
    let from = (up - t0) / (16 * count) + 1;
    let start = |m: u64| {
        if m <= from {
            t0 + 16 * count * m
        } else {
            t0 + 16 * count * from + 32 * count * (m - from)
        }
    };
    let expected = edges(routed(&p), 8, start, |_| Some(0), |_| Some(3 * count));
    assert_eq!(gpio4(&mut p.chip, start(8)), expected);
}

#[test]
fn the_counter_reads_its_count_holds_0_in_rst_and_stops_in_pause() {
    let count = 2 * XTAL;
    let ops = [
        Op::Write(CONF, 3),
        Op::Read(timer(0, TVALUE)),
        Op::Write(timer(0, TCONF), tconf(4, 2, 0)),
        Op::Nop(7),
        Op::Read(timer(0, TVALUE)),
        Op::Nop(20),
        Op::Read(timer(0, TVALUE)),
        Op::Write(timer(0, TCONF), tconf(4, 2, 0) | PAUSE),
        Op::Read(timer(0, TVALUE)),
        Op::Nop(30),
        Op::Read(timer(0, TVALUE)),
        Op::Write(timer(0, TCONF), tconf(4, 2, 0) | RST),
        Op::Read(timer(0, TVALUE)),
    ];
    let p = run_program(&ops, &[], End::Spin, 0);
    let t0 = p.stores[1];
    let value = |t: Ticks| ((t - t0) / count % 16) as u32;
    assert_eq!(p.reads[0].1, 0, "held in RST from reset");
    assert_eq!(p.reads[1].1, value(p.reads[1].0));
    assert_eq!(p.reads[2].1, value(p.reads[2].0));
    let paused = value(p.stores[2]);
    assert_eq!(p.reads[3].1, paused);
    assert_eq!(p.reads[4].1, paused);
    assert_eq!(p.reads[5].1, 0);
}

#[test]
fn an_overflow_sets_its_raw_bit_and_drives_source_23_when_enabled() {
    // Res 8: a period of 256 counts, 6144 ticks.
    let period = 256 * 2 * XTAL;
    let ops = [
        Op::Write(CONF, 3),
        Op::Write(INT_ENA, TIMER0_OVF),
        Op::Write(timer(0, TCONF), tconf(8, 2, 0)),
        Op::Read(INT_RAW),
        Op::Read(INTR_STATUS_0),
        Op::Nop(260),
        Op::Read(INT_RAW),
        Op::Read(INT_ST),
        Op::Read(INTR_STATUS_0),
        Op::Write(INT_CLR, TIMER0_OVF),
        Op::Read(INT_RAW),
        Op::Read(INTR_STATUS_0),
    ];
    let p = run_program(&ops, &[], End::Spin, 0);
    let t0 = p.stores[2];
    assert!(p.reads[0].0 < t0 + period && p.reads[5].0 < t0 + 2 * period);
    assert!(p.reads[2].0 >= t0 + period);
    let r: Vec<u32> = p.reads.iter().map(|r| r.1).collect();
    assert_eq!(r[0] & TIMER0_OVF, 0);
    assert_eq!(r[1] >> LEDC_SOURCE & 1, 0);
    assert_eq!(r[2] & TIMER0_OVF, TIMER0_OVF);
    assert_eq!(r[3], TIMER0_OVF);
    assert_eq!(r[4] >> LEDC_SOURCE & 1, 1);
    assert_eq!(r[5] & TIMER0_OVF, 0);
    assert_eq!(r[6] >> LEDC_SOURCE & 1, 0);
}

#[test]
fn a_fade_steps_scale_every_cycle_overflows_num_times_then_ends() {
    // From 2, +1 every 2 overflows, 3 times: periods 0–1 at 2, 2–3 at 3, 4–5 at 4, 5
    // from period 6; DUTY_CHNG_END at the overflow that starts period 6.
    let count = 2 * XTAL;
    let period = 16 * count;
    let mut ops = pwm(3, 0, 2 << 4, 0, tconf(4, 2, 0));
    ops.insert(5, Op::Write(ch(0, CONF1), conf1(1, 2, 3, true)));
    ops.push(Op::Read(INT_RAW));
    ops.push(Op::Nop(100));
    ops.push(Op::Read(INT_RAW));
    ops.push(Op::Read(ch(0, DUTY_R)));
    ops.push(Op::Read(ch(0, CONF1)));
    let mut p = run_program(&ops, &[], End::Spin, 20_000);
    let t0 = p.stores[RELEASE + 1];
    let duty = [2, 2, 3, 3, 4, 4, 5, 5, 5, 5];
    let expected = edges(
        routed(&p),
        10,
        |m| t0 + period * m,
        |_| Some(0),
        |m| Some(duty[m as usize] * count),
    );
    assert_eq!(gpio4(&mut p.chip, t0 + 10 * period), expected);
    assert!(p.reads[0].0 < t0 + 6 * period && p.reads[1].0 >= t0 + 6 * period);
    assert_eq!(p.reads[0].1 & DUTY_CHNG_END_CH0, 0);
    assert_eq!(p.reads[1].1 & DUTY_CHNG_END_CH0, DUTY_CHNG_END_CH0);
    assert_eq!(p.reads[2].1, 5 << 4);
    assert_eq!(p.reads[3].1 >> 31, 0, "DUTY_START clears itself");
}

#[test]
fn the_overflow_counter_interrupts_after_ovf_num_plus_1_overflows() {
    let period = 16 * 2 * XTAL;
    let mut ops = pwm(3, 0, 2 << 4, ovf_num(2) | OVF_CNT_EN, tconf(4, 2, 0));
    ops.push(Op::Nop(8));
    ops.push(Op::Read(INT_RAW));
    ops.push(Op::Nop(40));
    ops.push(Op::Read(INT_RAW));
    let p = run_program(&ops, &[], End::Spin, 0);
    let t0 = p.stores[RELEASE];
    for &(t, v) in &p.reads {
        let overflows = (t - t0) / period;
        assert_eq!(
            v & OVF_CNT_CH0 != 0,
            overflows >= 3,
            "{overflows} overflows at {t}"
        );
    }
    assert!((p.reads[0].0 - t0) / period < 3 && (p.reads[1].0 - t0) / period >= 3);
}

#[test]
fn apb_clk_sel_0_counts_nothing_and_is_warned_of() {
    let ops = pwm(0, 2, 5 << 4, 0, tconf(4, 2, 0));
    let mut p = run_program(&ops, &[], End::Spin, 20_000);
    assert_eq!(gpio4(&mut p.chip, 20_000), [(routed(&p), Some(false))]);
    let w = warnings(&mut p.chip);
    assert!(
        w.iter().any(|w| w.contains("APB_CLK_SEL")),
        "warnings: {w:?}"
    );
}
