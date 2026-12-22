//! The timer groups' timer T0 (TRM v1.4 §11.2, Registers 11.1–11.9, 11.24–11.28): a 54-bit
//! up-down counter clocked by XTAL_CLK or APB_CLK through a 16-bit prescaler, with an
//! alarm (Tables 11.2-1 and 11.2-2), auto-reload, and a level interrupt (sources 32, 34).
//!
//! A store's time is read from a marker: a read right after it starts 3 cycles later
//! (its `li` is two one-cycle instructions after the one-cycle `sw`).

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::{Mcu, Ticks};
use simf_riscv::StepKind;

const TIMG0: u32 = 0x6001_F000;
const TIMG1: u32 = 0x6002_0000;
const T0CONFIG: u32 = 0x00;
const T0LO: u32 = 0x04;
const T0HI: u32 = 0x08;
const T0UPDATE: u32 = 0x0C;
const T0ALARMLO: u32 = 0x10;
const T0ALARMHI: u32 = 0x14;
const T0LOADLO: u32 = 0x18;
const T0LOADHI: u32 = 0x1C;
const T0LOAD: u32 = 0x20;
const INT_ENA: u32 = 0x70;
const INT_RAW: u32 = 0x74;
const INT_ST: u32 = 0x78;
const INT_CLR: u32 = 0x7C;
const NTIMERS_DATE: u32 = 0xF8;
const REGCLK: u32 = 0xFC;

const EN: u32 = 1 << 31;
const INCREASE: u32 = 1 << 30;
const AUTORELOAD: u32 = 1 << 29;
const DIVIDER_RST: u32 = 1 << 12;
const ALARM_EN: u32 = 1 << 10;
const USE_XTAL: u32 = 1 << 9;
fn div(n: u32) -> u32 {
    n << 13
}

/// A register of TIMG0.
fn t0(offset: u32) -> u32 {
    TIMG0 + offset
}

/// SYSTEM_SYSCLK_CONF_REG: SOC_CLK_SEL 1 (PLL_CLK), PRE_DIV_CNT 1; the CPU at 80 MHz
/// (CPUPERIOD_SEL 0 from reset).
const SYSCLK_CONF: u32 = 0x600C_0058;
const PLL: u32 = 1 << 10 | 1;

/// 20 MHz from reset: 24 ticks a cycle; XTAL_CLK 12 ticks.
const CYCLE: Ticks = 24;
const XTAL: Ticks = 12;
const LATENCY: Ticks = 4 * CYCLE;

/// XTAL_CLK's edges by `t`: one every 12 ticks.
fn x(t: Ticks) -> u64 {
    t / XTAL
}

/// The store before a marker read at `r`, `cycle` ticks a cycle.
fn store(r: Ticks, cycle: Ticks) -> Ticks {
    r - 3 * cycle
}

/// A marker: a read of NTIMERS_DATE, which has no side effect.
const MARK: Op = Op::Read(TIMG0 + NTIMERS_DATE);

/// Latches the count and reads it: a store (UPDATE), then LO (the UPDATE's marker) and
/// HI.
fn latch(ops: &mut Vec<Op>, base: u32) {
    ops.push(Op::Write(base + T0UPDATE, 0));
    ops.push(Op::Read(base + T0LO));
    ops.push(Op::Read(base + T0HI));
}

fn value(e: &Exec, lo: usize) -> u64 {
    u64::from(e.reads[lo + 1].1) << 32 | u64::from(e.reads[lo].1)
}

#[test]
fn on_xtal_clk_it_counts_once_every_divider_cycles() {
    let mut ops = vec![
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(40)),
        MARK,
        Op::Nop(1000),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let u = store(e.reads[1].0, CYCLE);
    assert_eq!(value(&e, 1), (x(u) - x(s)) / 40);
    assert!(value(&e, 1) > 20);
}

#[test]
fn on_apb_clk_it_counts_at_the_cpus_clock_from_reset() {
    // APB_CLK is the CPU's clock when it is not on PLL_CLK (Table 6.2-4): 20 MHz.
    let mut ops = vec![
        Op::Write(t0(T0CONFIG), EN | INCREASE | div(2)),
        MARK,
        Op::Nop(1000),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let u = store(e.reads[1].0, CYCLE);
    assert_eq!(value(&e, 1), (u / CYCLE - s / CYCLE) / 2);
}

#[test]
fn on_apb_clk_after_the_bootloader_it_counts_at_80_mhz() {
    let mut ops = vec![
        Op::Write(t0(T0CONFIG), EN | INCREASE | div(2)),
        MARK,
        Op::Nop(1000),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bootloader);
    let s = store(e.reads[0].0, 6);
    let u = store(e.reads[1].0, 6);
    assert_eq!(value(&e, 1), (u / 6 - s / 6) / 2);
}

#[test]
fn apb_clk_changing_with_the_cpus_clock_rebases_the_count() {
    // From 20 MHz to PLL_CLK's 80 MHz: the store's step ends at the old rate, and from
    // its end the timer counts APB_CLK at 6 ticks, keeping its prescaler's count.
    let mut ops = vec![
        Op::Write(t0(T0CONFIG), EN | INCREASE | div(3)),
        MARK,
        Op::Nop(101),
        Op::Write(SYSCLK_CONF, PLL),
        MARK,
        Op::Nop(1000),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    // The marker after the clock store runs at 6 ticks: its li's two cycles.
    let switched = e.reads[1].0 - 2 * 6;
    let u = store(e.reads[2].0, 6);
    let before = (switched - s) / CYCLE;
    let after = (u - switched) / 6;
    assert_eq!(value(&e, 2), (before + after) / 3);
    assert_ne!(before % 3, 0, "the prescaler's count is carried across");
}

#[test]
fn a_divider_of_1_divides_by_2_and_0_by_65536() {
    let run = |d: u32, delay: u32| {
        let mut ops = vec![
            Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(d)),
            MARK,
            Op::Delay(delay),
        ];
        latch(&mut ops, TIMG0);
        let e = exec(&ops, Boot::Bare);
        let s = store(e.reads[0].0, CYCLE);
        let u = store(e.reads[1].0, CYCLE);
        (value(&e, 1), x(u) - x(s))
    };
    let (v, edges) = run(1, 10);
    assert_eq!(v, edges / 2);
    let (v, edges) = run(0, 3500);
    assert_eq!(v, edges / 65536);
    assert_eq!(v, 2);
}

#[test]
fn counting_down_from_a_loaded_value() {
    let mut ops = vec![
        Op::Write(t0(T0LOADLO), 1000),
        Op::Write(t0(T0LOAD), 1),
        Op::Write(t0(T0CONFIG), EN | USE_XTAL | div(2)),
        MARK,
        Op::Nop(200),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let u = store(e.reads[1].0, CYCLE);
    assert_eq!(value(&e, 1), 1000 - (x(u) - x(s)) / 2);
}

#[test]
fn counting_down_past_0_wraps_to_the_54_bit_maximum() {
    let mut ops = vec![
        Op::Write(t0(T0LOADLO), 3),
        Op::Write(t0(T0LOAD), 1),
        Op::Write(t0(T0CONFIG), EN | USE_XTAL | div(2)),
        MARK,
        Op::Nop(200),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let u = store(e.reads[1].0, CYCLE);
    let counted = (x(u) - x(s)) / 2;
    assert_eq!(value(&e, 1), (1 << 54) + 3 - counted);
}

#[test]
fn increase_changed_while_counting_turns_it_at_once() {
    let mut ops = vec![
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(2)),
        MARK,
        Op::Nop(300),
        Op::Write(t0(T0CONFIG), EN | USE_XTAL | div(2)),
        MARK,
        Op::Nop(100),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let turn = store(e.reads[1].0, CYCLE);
    let u = store(e.reads[2].0, CYCLE);
    // The prescaler counts on through the turn.
    let up = (x(turn) - x(s)) / 2;
    let all = (x(u) - x(s)) / 2;
    assert_eq!(value(&e, 2), up - (all - up));
}

#[test]
fn load_lo_and_hi_alone_change_nothing_and_load_reloads_at_once() {
    let mut ops = vec![
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(2)),
        MARK,
        Op::Write(t0(T0LOADLO), 5000),
        Op::Write(t0(T0LOADHI), 0x40_0001),
        Op::Nop(50),
    ];
    latch(&mut ops, TIMG0);
    ops.extend([Op::Write(t0(T0LOAD), 0), MARK, Op::Nop(50)]);
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let u1 = store(e.reads[1].0, CYCLE);
    let load = store(e.reads[3].0, CYCLE);
    let u2 = store(e.reads[4].0, CYCLE);
    assert_eq!(value(&e, 1), (x(u1) - x(s)) / 2);
    // LOADHI keeps 22 bits: 0x40_0001 is 1. The prescaler's count goes on (an
    // assumption: the TRM does not say a reload resets it).
    let reloaded = (1 << 32 | 5000) + (x(u2) - x(s)) / 2 - (x(load) - x(s)) / 2;
    assert_eq!(value(&e, 4), reloaded);
}

#[test]
fn update_clears_at_once_and_the_latched_value_holds() {
    let ops = vec![
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(2)),
        Op::Nop(40),
        Op::Write(t0(T0UPDATE), 1 << 31),
        Op::Read(t0(T0UPDATE)),
        Op::Read(t0(T0LO)),
        Op::Nop(100),
        Op::Read(t0(T0LO)),
    ];
    let e = exec(&ops, Boot::Bare);
    assert_eq!(e.reads[0].1, 0);
    assert_eq!(e.reads[1].1, e.reads[2].1);
    assert!(e.reads[1].1 > 0);
}

#[test]
fn divider_rst_restarts_the_prescaler() {
    let mut ops = vec![
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(7)),
        MARK,
        Op::Nop(30),
        Op::Write(
            t0(T0CONFIG),
            EN | INCREASE | USE_XTAL | div(7) | DIVIDER_RST,
        ),
        MARK,
        Op::Read(t0(T0CONFIG)),
        Op::Nop(100),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let r = store(e.reads[1].0, CYCLE);
    let u = store(e.reads[3].0, CYCLE);
    assert_ne!((x(r) - x(s)) % 7, 0, "the reset drops a part-count");
    assert_eq!(value(&e, 3), (x(r) - x(s)) / 7 + (x(u) - x(r)) / 7);
    assert_eq!(
        e.reads[2].1 & DIVIDER_RST,
        0,
        "DIVIDER_RST is write-only (WT)"
    );
}

#[test]
fn a_divider_changed_while_counting_is_warned_of_once() {
    let ops = [
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(4)),
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(8)),
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(4)),
        // Changed while stopped: no warning.
        Op::Write(t0(T0CONFIG), INCREASE | USE_XTAL | div(4)),
        Op::Write(t0(T0CONFIG), INCREASE | USE_XTAL | div(9)),
    ];
    let mut e = exec(&ops, Boot::Bare);
    let w = warnings(&mut e.chip);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("TIMG0") && w[0].contains("unpredictable"),
        "{}",
        w[0]
    );
}

#[test]
fn timer_clk_is_active_cleared_freezes_the_count() {
    let mut ops = vec![
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(2)),
        MARK,
        Op::Nop(20),
        Op::Write(t0(REGCLK), 1 << 29),
        MARK,
        Op::Nop(500),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let off = store(e.reads[1].0, CYCLE);
    assert_eq!(value(&e, 2), (x(off) - x(s)) / 2);
}

#[test]
fn the_registers_read_back() {
    let e = exec(
        &[
            Op::Read(t0(T0CONFIG)),
            Op::Read(t0(REGCLK)),
            Op::Read(t0(NTIMERS_DATE)),
            Op::Write(t0(T0ALARMHI), 0xFFFF_FFFF),
            Op::Write(t0(T0ALARMLO), 0x1234_5678),
            Op::Write(t0(T0LOADHI), 0xFFFF_FFFF),
            Op::Write(t0(T0LOADLO), 0x9ABC_DEF0),
            Op::Read(t0(T0ALARMHI)),
            Op::Read(t0(T0ALARMLO)),
            Op::Read(t0(T0LOADHI)),
            Op::Read(t0(T0LOADLO)),
            Op::Read(t0(T0LOAD)),
            Op::Read(t0(INT_CLR)),
            Op::Read(TIMG1 + T0CONFIG),
        ],
        Boot::Bare,
    );
    let r: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        r,
        [
            0x6000_2000,
            0x6000_0000,
            0x0200_6191,
            0x3F_FFFF,
            0x1234_5678,
            0x3F_FFFF,
            0x9ABC_DEF0,
            0,
            0,
            0x6000_2000,
        ]
    );
}

// The alarm: wake-ups from WFI give its exact tick.

/// The interrupt matrix: `source` to CPU interrupt 1, priority 1, enabled.
const INTMTX: u32 = 0x600C_2000;
fn route(source: u32) -> Vec<(u32, u32)> {
    vec![
        (INTMTX + 4 * source, 1),
        (INTMTX + 0x114 + 4, 1),
        (INTMTX + 0x104, 1 << 1),
    ]
}

/// Code for `writes` (5 instructions each: li, li, sw), then a WFI.
fn program(writes: &[(u32, u32)]) -> Vec<u32> {
    let mut code = Vec::new();
    for &(a, v) in writes {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(asm::sw(6, 5, 0));
    }
    code.push(asm::WFI);
    code.extend((0..16).map(|_| asm::addi(0, 0, 0)));
    code
}

/// The time of the `sw` of write `k` (0-based) in [`program`].
fn store_time(k: usize) -> Ticks {
    (5 * k as Ticks + 4) * CYCLE
}

/// Runs to the WFI and gives the chip waiting there.
fn waiting(code: &[u32]) -> Esp32c3 {
    let mut c = chip(code, Boot::Bare);
    for _ in 0..code.len() {
        if step(&mut c).kind == StepKind::Waiting {
            return c;
        }
    }
    panic!("never waited: the WFI woke at once");
}

/// TIMG0's interrupt routed and enabled, then `writes`; the last one starts the timer.
fn alarm_program(base: u32, source: u32, writes: &[(u32, u32)]) -> (Vec<u32>, Ticks) {
    let mut all = route(source);
    all.push((base + INT_ENA, 1));
    all.extend(writes.iter().map(|&(o, v)| (base + o, v)));
    let start = store_time(all.len() - 1);
    (program(&all), start)
}

#[test]
fn the_alarm_fires_at_the_tb_clk_edge_that_brings_the_count_to_it() {
    let (code, s) = alarm_program(
        TIMG0,
        32,
        &[
            (T0ALARMLO, 10),
            (T0CONFIG, EN | INCREASE | USE_XTAL | div(40) | ALARM_EN),
        ],
    );
    let c = waiting(&code);
    assert_eq!(c.next_step(), Some(XTAL * (x(s) + 400) + LATENCY));
}

#[test]
fn timg1s_timer_raises_source_34() {
    let (code, s) = alarm_program(
        TIMG1,
        34,
        &[
            (T0ALARMLO, 10),
            (T0CONFIG, EN | INCREASE | USE_XTAL | div(40) | ALARM_EN),
        ],
    );
    let c = waiting(&code);
    assert_eq!(c.next_step(), Some(XTAL * (x(s) + 400) + LATENCY));
}

#[test]
fn counting_down_the_alarm_fires_when_the_count_comes_down_to_it() {
    // Table 11.2-2, scenario 6.
    let (code, s) = alarm_program(
        TIMG0,
        32,
        &[
            (T0LOADLO, 100),
            (T0LOAD, 1),
            (T0ALARMLO, 40),
            (T0CONFIG, EN | USE_XTAL | div(2) | ALARM_EN),
        ],
    );
    let c = waiting(&code);
    assert_eq!(c.next_step(), Some(XTAL * (x(s) + 2 * 60) + LATENCY));
}

/// Whether an alarm set as `writes` say fires at once: at the last store, so that its
/// interrupt is due 4 cycles later.
fn fires_at_once(writes: &[(u32, u32)]) -> bool {
    let (code, s) = alarm_program(TIMG0, 32, writes);
    waiting(&code).next_step() == Some(s + LATENCY)
}

#[test]
fn an_alarm_already_passed_fires_at_once_by_the_tables() {
    let up = EN | INCREASE | USE_XTAL | div(2) | ALARM_EN;
    let down = EN | USE_XTAL | div(2) | ALARM_EN;
    let load = |v: u64| {
        [
            (T0LOADHI, (v >> 32) as u32),
            (T0LOADLO, v as u32),
            (T0LOAD, 1),
        ]
    };
    let case = |v: u64, alarm: u64, conf: u32| {
        let mut w = load(v).to_vec();
        w.push((T0ALARMHI, (alarm >> 32) as u32));
        w.push((T0ALARMLO, alarm as u32));
        w.push((T0CONFIG, conf));
        fires_at_once(&w)
    };
    let max = (1u64 << 54) - 1;
    // Scenario 3: 0 ≤ count − alarm < 2^53, counting up.
    assert!(case(100, 5, up));
    assert!(case(100, 100, up));
    assert!(case((1 << 53) + 4, 5, up));
    // Scenario 1: alarm − count > 2^53.
    assert!(case(0, max - 4, up));
    // Scenario 4: count − alarm ≥ 2^53: it waits for the count to wrap.
    assert!(!case((1 << 53) + 5, 5, up));
    // Scenario 2: 0 < alarm − count ≤ 2^53.
    assert!(!case(0, 1 << 53, up));
    // Counting down: scenarios 7 and 5 fire at once, 6 and 8 wait.
    assert!(case(100, 150, down));
    assert!(case(100, 100, down));
    assert!(case(max - 4, 0, down));
    assert!(!case(100, 40, down));
    assert!(!case(5, (1 << 53) + 5, down));
}

#[test]
fn scenario_4_fires_after_the_count_wraps() {
    let v: u64 = (1 << 53) + 10;
    let (code, s) = alarm_program(
        TIMG0,
        32,
        &[
            (T0LOADHI, (v >> 32) as u32),
            (T0LOADLO, v as u32),
            (T0LOAD, 1),
            (T0ALARMLO, 5),
            (T0CONFIG, EN | INCREASE | USE_XTAL | div(2) | ALARM_EN),
        ],
    );
    let c = waiting(&code);
    let counts = (1u64 << 54) - v + 5;
    assert_eq!(c.next_step(), Some(XTAL * (x(s) + 2 * counts) + LATENCY));
}

#[test]
fn the_alarm_is_ineffective_until_alarm_en() {
    let (code, _) = alarm_program(
        TIMG0,
        32,
        &[
            (T0ALARMLO, 10),
            (T0CONFIG, EN | INCREASE | USE_XTAL | div(2)),
        ],
    );
    let c = waiting(&code);
    assert_eq!(c.next_step(), None);
}

#[test]
fn an_alarm_clears_alarm_en_and_sets_raw_whatever_ena_is() {
    let e = exec(
        &[
            Op::Write(t0(T0ALARMLO), 3),
            Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(2) | ALARM_EN),
            Op::Nop(20),
            Op::Read(t0(T0CONFIG)),
            Op::Read(t0(INT_RAW)),
            Op::Read(t0(INT_ST)),
            Op::Write(t0(INT_ENA), 1),
            Op::Read(t0(INT_ST)),
            Op::Write(t0(INT_CLR), 1),
            Op::Read(t0(INT_RAW)),
            Op::Read(t0(INT_ST)),
        ],
        Boot::Bare,
    );
    let r: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
    assert_eq!(r[0] & ALARM_EN, 0);
    assert_eq!(r[1..], [1, 0, 1, 0, 0]);
}

#[test]
fn an_alarm_fires_once_until_alarm_en_is_set_again() {
    let (mut code, s) = alarm_program(
        TIMG0,
        32,
        &[
            (T0ALARMLO, 10),
            (T0CONFIG, EN | INCREASE | USE_XTAL | div(2) | ALARM_EN),
        ],
    );
    // After the first wake: clear the interrupt, wait again: nothing more comes.
    code.truncate(code.len() - 16);
    code.extend(program(&[(t0(INT_CLR), 1)]));
    let mut c = chip(&code, Boot::Bare);
    let mut wakes = Vec::new();
    for _ in 0..code.len() * 4 {
        if step(&mut c).kind == StepKind::Waiting {
            match c.next_step() {
                Some(t) => {
                    wakes.push(t);
                    c.run(t + 1).unwrap();
                }
                None => break,
            }
        }
    }
    assert_eq!(wakes, [XTAL * (x(s) + 20) + LATENCY]);
}

#[test]
fn auto_reload_loads_the_count_at_the_alarm() {
    // Alarm at 100, reload 0: the count is 0 at the alarm's edge and counts on.
    let mut ops = vec![
        Op::Write(t0(T0ALARMLO), 100),
        Op::Write(
            t0(T0CONFIG),
            EN | INCREASE | AUTORELOAD | USE_XTAL | div(2) | ALARM_EN,
        ),
        MARK,
        Op::Nop(300),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let u = store(e.reads[1].0, CYCLE);
    assert!(x(u) - x(s) > 200);
    assert_eq!(value(&e, 1), (x(u) - x(s) - 200) / 2);
}

#[test]
fn without_auto_reload_the_count_runs_past_the_alarm() {
    let mut ops = vec![
        Op::Write(t0(T0ALARMLO), 100),
        Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(2) | ALARM_EN),
        MARK,
        Op::Nop(300),
    ];
    latch(&mut ops, TIMG0);
    let e = exec(&ops, Boot::Bare);
    let s = store(e.reads[0].0, CYCLE);
    let u = store(e.reads[1].0, CYCLE);
    assert_eq!(value(&e, 1), (x(u) - x(s)) / 2);
}

#[test]
fn t0config_is_no_longer_warned_of() {
    let mut e = exec(
        &[
            Op::Write(t0(T0CONFIG), EN | INCREASE | USE_XTAL | div(2)),
            Op::Read(t0(T0CONFIG)),
            Op::Write(TIMG1 + T0UPDATE, 0),
            Op::Read(TIMG1 + T0LO),
        ],
        Boot::Bare,
    );
    assert_eq!(warnings(&mut e.chip), Vec::<String>::new());
}

#[test]
fn a_stopped_timer_compares_nothing_until_en() {
    // esp-hal's one-shot sets ALARM_EN with the timer stopped at 0 and the alarm at 0
    // (OneShotTimer::schedule through clear_interrupt, AUTORELOAD set at reset): no
    // alarm; enabling the counter then fires the passed alarm at once.
    let stopped = [(T0CONFIG, INCREASE | AUTORELOAD | div(1) | ALARM_EN)];
    let (code, _) = alarm_program(TIMG0, 32, &stopped);
    assert_eq!(waiting(&code).next_step(), None);
    assert!(fires_at_once(&[
        (T0CONFIG, INCREASE | AUTORELOAD | div(1) | ALARM_EN),
        (T0CONFIG, EN | INCREASE | AUTORELOAD | div(1) | ALARM_EN),
    ]));
}

#[test]
fn with_a_divider_of_0_the_alarm_at_1_comes_65536_xtal_clk_cycles_on() {
    let (code, s) = alarm_program(
        TIMG0,
        32,
        &[
            (T0ALARMLO, 1),
            (T0CONFIG, EN | INCREASE | USE_XTAL | div(0) | ALARM_EN),
        ],
    );
    let c = waiting(&code);
    assert_eq!(c.next_step(), Some(XTAL * (x(s) + 65536) + LATENCY));
}
