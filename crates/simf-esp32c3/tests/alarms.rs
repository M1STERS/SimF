//! SYSTIMER's alarms (TRM v1.4 §10.4.2–10.4.4, Registers 10.13–10.22): three comparators
//! that compare a unit's 52-bit count with a target, or with the count at their start
//! plus n periods; an alarm sets the comparator's raw interrupt bit, which stays set
//! until cleared (a level source, 37–39). The tests read the exact tick of an alarm from
//! when it wakes the core from WFI: the interrupt it raises becomes due 4 CPU cycles
//! after it (§1.5.3.1), and `next_step` gives that tick.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::{Mcu, Ticks};
use simf_riscv::StepKind;

const BASE: u32 = 0x6002_3000;
const CONF: u32 = BASE;
const UNIT0_LOAD_HI: u32 = BASE + 0x0C;
const UNIT0_LOAD_LO: u32 = BASE + 0x10;
const UNIT0_LOAD: u32 = BASE + 0x5C;
const INT_ENA: u32 = BASE + 0x64;
const INT_RAW: u32 = BASE + 0x68;
const INT_CLR: u32 = BASE + 0x6C;
const INT_ST: u32 = BASE + 0x70;

fn target_hi(x: u32) -> u32 {
    BASE + 0x1C + 8 * x
}
fn target_lo(x: u32) -> u32 {
    BASE + 0x20 + 8 * x
}
fn target_conf(x: u32) -> u32 {
    BASE + 0x34 + 4 * x
}
fn comp_load(x: u32) -> u32 {
    BASE + 0x50 + 4 * x
}

/// CONF: UNIT0_WORK_EN and the bits set at reset (0x4600_0000), with TARGETx_WORK_EN.
const CONF_RESET: u32 = 0x4600_0000;
fn work(x: u32) -> u32 {
    CONF_RESET | 1 << (24 - x)
}
const UNIT1_WORK_EN: u32 = 1 << 29;
const PERIOD_MODE: u32 = 1 << 30;
const UNIT1_SEL: u32 = 1 << 31;

/// The interrupt matrix: SYSTIMER_TARGETx_INTR (source 37 + x) to CPU interrupt 1.
const INTMTX: u32 = 0x600C_2000;
fn route(x: u32) -> Vec<(u32, u32)> {
    vec![
        (INTMTX + 4 * (37 + x), 1),
        (INTMTX + 0x114 + 4, 1),
        (INTMTX + 0x104, 1 << 1),
    ]
}

/// 20 MHz from reset: 24 ticks a cycle, and the controller's latency of 4 cycles.
const CYCLE: Ticks = 24;
const LATENCY: Ticks = 4 * CYCLE;

/// CNT_CLK's edges by `t` (as tests/systimer.rs).
fn edges(t: Ticks) -> u64 {
    let x = t / 12;
    2 * (x / 5) + u64::from(x % 5 >= 3)
}

/// The tick of CNT_CLK's `e`-th edge (1 = the first): the inverse of [`edges`].
fn edge_time(e: u64) -> Ticks {
    if e == 0 {
        return 0;
    }
    let j = (e - 1) / 2;
    let x = if (e - 1).is_multiple_of(2) {
        5 * j + 3
    } else {
        5 * j + 5
    };
    12 * x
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

/// The start time of the `sw` of write `k` (0-based) in [`program`].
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

/// The 52-bit count's halves.
fn hi(v: u64) -> u32 {
    (v >> 32) as u32
}
fn lo(v: u64) -> u32 {
    v as u32
}

fn with(writes: &[(u32, u32)], route_x: Option<u32>) -> Vec<(u32, u32)> {
    let mut all = Vec::new();
    if let Some(x) = route_x {
        all.extend(route(x));
        all.push((INT_ENA, 1 << x));
    }
    all.extend_from_slice(writes);
    all
}

#[test]
fn a_target_alarm_fires_at_the_edge_that_brings_the_count_to_the_target() {
    let writes = with(
        &[
            (target_hi(0), 0),
            (target_lo(0), 1000),
            (comp_load(0), 1),
            (CONF, work(0)),
        ],
        Some(0),
    );
    let c = waiting(&program(&writes));
    assert_eq!(c.next_step(), Some(edge_time(1000) + LATENCY));
}

#[test]
fn each_comparator_raises_its_own_source() {
    for x in 0..3 {
        let writes = with(
            &[(target_lo(x), 800), (comp_load(x), 1), (CONF, work(x))],
            Some(x),
        );
        let c = waiting(&program(&writes));
        assert_eq!(
            c.next_step(),
            Some(edge_time(800) + LATENCY),
            "comparator {x}"
        );
    }
}

#[test]
fn a_target_already_passed_fires_at_once() {
    // Target 5: the count is past it by the time the comparator works.
    let mut e = exec(
        &[
            Op::Write(target_lo(0), 5),
            Op::Write(comp_load(0), 1),
            Op::Write(CONF, work(0)),
            Op::Read(INT_RAW),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, 1);
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn a_target_takes_effect_only_at_comp_load() {
    let writes = with(
        &[
            (target_lo(0), 1000),
            (comp_load(0), 1),
            (target_lo(0), 4000),
            (CONF, work(0)),
        ],
        Some(0),
    );
    let c = waiting(&program(&writes));
    assert_eq!(c.next_step(), Some(edge_time(1000) + LATENCY));
}

#[test]
fn a_comparator_that_does_not_work_never_fires() {
    let writes = with(&[(target_lo(0), 1000), (comp_load(0), 1)], Some(0));
    let c = waiting(&program(&writes));
    assert_eq!(c.next_step(), None);
}

#[test]
fn period_mode_fires_at_its_start_plus_each_period() {
    // Period 160 counts (10 µs); the comparator starts at the last of COMPx_LOAD,
    // PERIOD_MODE set and TARGETx_WORK_EN: here COMPx_LOAD, write 4.
    let mut writes = with(
        &[
            (target_conf(0), PERIOD_MODE | 160),
            (CONF, work(0)),
            (comp_load(0), 1),
        ],
        Some(0),
    );
    let start = edges(store_time(writes.len() - 1));
    // After the first wake, clear the interrupt and wait again.
    let mut code = program(&writes);
    code.truncate(code.len() - 16);
    writes.clear();
    code.extend(program(&[(INT_CLR, 1)]));
    let mut c = chip(&code, Boot::Bare);
    let mut wakes = Vec::new();
    for _ in 0..code.len() * 4 {
        if wakes.len() == 2 {
            break;
        }
        let s = step(&mut c);
        if s.kind == StepKind::Waiting {
            wakes.push(c.next_step().unwrap());
            c.run(c.next_step().unwrap() + 1).unwrap();
        }
    }
    assert_eq!(wakes[0], edge_time(start + 160) + LATENCY);
    assert_eq!(wakes[1], edge_time(start + 320) + LATENCY);
}

#[test]
fn the_interrupt_stays_raised_until_cleared_and_st_is_raw_and_ena() {
    let e = exec(
        &[
            Op::Write(target_lo(1), 3),
            Op::Write(comp_load(1), 1),
            Op::Write(CONF, work(1)),
            Op::Read(INT_RAW),
            Op::Read(INT_ST),
            Op::Write(INT_ENA, 1 << 1),
            Op::Read(INT_ST),
            Op::Nop(50),
            Op::Read(INT_RAW),
            Op::Write(INT_CLR, 1 << 1),
            Op::Read(INT_RAW),
            Op::Read(INT_ST),
        ],
        Boot::Bare,
    );
    let r: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
    assert_eq!(r, [1 << 1, 0, 1 << 1, 1 << 1, 0, 0]);
}

#[test]
fn a_target_alarm_fires_once() {
    let e = exec(
        &[
            Op::Write(target_lo(0), 3),
            Op::Write(comp_load(0), 1),
            Op::Write(CONF, work(0)),
            Op::Write(INT_CLR, 1),
            Op::Nop(40),
            Op::Read(INT_RAW),
        ],
        Boot::Bare,
    );
    assert_eq!(
        e.reads[0].1, 0,
        "not again while the count stays past the target"
    );
}

#[test]
fn unit_1_selected_counts_only_once_it_works() {
    // Unit 1 is stopped at reset: a comparator on it waits until it works, and counts
    // from there (unit 1 starts at 0 when its WORK_EN is set).
    let base = [
        (target_conf(2), UNIT1_SEL),
        (target_lo(2), 400),
        (comp_load(2), 1),
    ];
    let stopped = with(&[base[0], base[1], base[2], (CONF, work(2))], Some(2));
    assert_eq!(waiting(&program(&stopped)).next_step(), None);

    let running = with(
        &[base[0], base[1], base[2], (CONF, work(2) | UNIT1_WORK_EN)],
        Some(2),
    );
    let n = running.len();
    let since = edges(store_time(n - 1));
    let c = waiting(&program(&running));
    assert_eq!(c.next_step(), Some(edge_time(since + 400) + LATENCY));
}

#[test]
fn a_target_passed_by_2_pow_51_or_more_waits_for_the_count_to_wrap() {
    const TOP: u64 = 1 << 52;
    // Count loaded to 2^52 - 100: target 2^51 - 100 lies 2^51 behind it, so it is
    // reached after the wrap, 2^51 + ... counts ahead (in years): not at once.
    let far = with(
        &[
            (UNIT0_LOAD_HI, hi(TOP - 100)),
            (UNIT0_LOAD_LO, lo(TOP - 100)),
            (UNIT0_LOAD, 1),
            (target_hi(0), hi((1 << 51) - 100)),
            (target_lo(0), lo((1 << 51) - 100)),
            (comp_load(0), 1),
            (CONF, work(0)),
        ],
        Some(0),
    );
    let c = waiting(&program(&far));
    assert!(
        c.next_step().unwrap() > 1_000_000 * Esp32c3::TICK_HZ,
        "{:?}",
        c.next_step()
    );

    // Target 30 after a count of 2^52 - 100: reached 130 counts after the load (the
    // count is loaded before the comparator starts, so 30 is ahead of it, past the wrap).
    let wrap = with(
        &[
            (UNIT0_LOAD_HI, hi(TOP - 100)),
            (UNIT0_LOAD_LO, lo(TOP - 100)),
            (UNIT0_LOAD, 1),
            (target_lo(0), 30),
            (comp_load(0), 1),
            (CONF, work(0)),
        ],
        Some(0),
    );
    // UNIT0_LOAD is the 3rd write after the 4 routing writes.
    let load = edges(store_time(4 + 2));
    let c = waiting(&program(&wrap));
    assert_eq!(c.next_step(), Some(edge_time(load + 130) + LATENCY));
}

#[test]
fn passed_by_less_than_2_pow_51_minus_1_fires_at_once() {
    const TOP: u64 = 1 << 52;
    // Behind by a margin below the TRM's bound, for the few counts between the load
    // and the comparator's start.
    let behind = (1u64 << 51) - 1000;
    // Count 2^52 - 100 at the load; the target that far behind it fires at once.
    let e = exec(
        &[
            Op::Write(UNIT0_LOAD_HI, hi(TOP - 100)),
            Op::Write(UNIT0_LOAD_LO, lo(TOP - 100)),
            Op::Write(UNIT0_LOAD, 1),
            Op::Write(target_hi(0), hi(TOP - 100 - behind)),
            Op::Write(target_lo(0), lo(TOP - 100 - behind)),
            Op::Write(comp_load(0), 1),
            Op::Write(CONF, work(0)),
            Op::Read(INT_RAW),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, 1);
}

#[test]
fn the_alarm_registers_read_back() {
    let e = exec(
        &[
            Op::Write(target_hi(1), 0xFFFF_FFFF),
            Op::Write(target_lo(1), 0x1234_5678),
            Op::Write(target_conf(1), 0xFFFF_FFFF),
            Op::Read(target_hi(1)),
            Op::Read(target_lo(1)),
            Op::Read(target_conf(1)),
            Op::Read(comp_load(1)),
        ],
        Boot::Bare,
    );
    let r: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
    // TARGETx_HI is 20 bits; TARGETx_CONF has bits 31, 30 and 25:0; COMPx_LOAD reads 0.
    assert_eq!(r, [0xF_FFFF, 0x1234_5678, 0xC3FF_FFFF, 0]);
}

#[test]
fn enabling_an_alarm_is_no_longer_warned_of() {
    let mut e = exec(
        &[
            Op::Write(target_lo(0), 9000),
            Op::Write(comp_load(0), 1),
            Op::Write(CONF, work(0)),
        ],
        Boot::Bare,
    );
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn a_period_of_0_never_fires() {
    // PERIOD_MODE set while the period COMPx_LOAD took is still 0: no alarm, and none
    // after COMPx_LOAD loads a period of 0 either (an assumption: the TRM does not say).
    let writes = with(
        &[
            (target_conf(0), PERIOD_MODE),
            (CONF, work(0)),
            (comp_load(0), 1),
        ],
        Some(0),
    );
    let c = waiting(&program(&writes));
    assert_eq!(c.next_step(), None);
}
