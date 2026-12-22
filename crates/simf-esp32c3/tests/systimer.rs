//! SYSTIMER's counters (TRM v1.4 chapter 10): 52 bits, one count per CNT_CLK edge, which
//! is XTAL_CLK divided by 3 and by 2 in turn (16 MHz on average, §10.3); a read is an
//! UPDATE, then VALUE_HI and VALUE_LO once VALUE_VALID is set. The alarms: alarms.rs.

mod common;

use common::*;
use simf_esp32c3::Boot;

const BASE: u32 = 0x6002_3000;
const CONF: u32 = BASE;
const UNIT0_OP: u32 = BASE + 0x04;
const UNIT1_OP: u32 = BASE + 0x08;
const UNIT0_LOAD_HI: u32 = BASE + 0x0C;
const UNIT0_LOAD_LO: u32 = BASE + 0x10;
const UNIT0_VALUE_HI: u32 = BASE + 0x40;
const UNIT0_VALUE_LO: u32 = BASE + 0x44;
const UNIT1_VALUE_LO: u32 = BASE + 0x4C;
const UNIT0_LOAD: u32 = BASE + 0x5C;
const DATE: u32 = BASE + 0xFC;

const UPDATE: u32 = 1 << 30;
const VALID: u32 = 1 << 29;
const UNIT0_WORK_EN: u32 = 1 << 30;
const UNIT1_WORK_EN: u32 = 1 << 29;
/// 20 MHz from reset: 24 ticks a cycle.
const CYCLE: u64 = 24;

/// CNT_CLK's edges by `t` (ticks of 480 MHz): 12 ticks an XTAL_CLK cycle, and an edge
/// after 3 cycles, then 2, then 3... (the TRM gives no phase: SimF's starts with the 3).
fn edges(t: u64) -> u64 {
    let x = t / 12;
    2 * (x / 5) + u64::from(x % 5 >= 3)
}

/// An UPDATE of unit 0 and its low word: (time of the update's `sw`, value read).
fn update_and_read() -> [Op; 2] {
    [Op::Write(UNIT0_OP, UPDATE), Op::Read(UNIT0_VALUE_LO)]
}

/// The `sw` of an UPDATE ran 3 cycles before the `lw` that follows it (li, li).
fn update_time(read_at: u64) -> u64 {
    read_at - 3 * CYCLE
}

#[test]
fn unit_0_counts_cnt_clks_edges_from_reset() {
    let mut ops = update_and_read().to_vec();
    ops.push(Op::Delay(1000));
    ops.extend(update_and_read());
    ops.push(Op::Delay(7));
    ops.extend(update_and_read());
    let mut e = exec(&ops, Boot::Bare);
    for (at, value) in &e.reads {
        assert_eq!(u64::from(*value), edges(update_time(*at)), "at {at}");
    }
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn the_count_is_16_mhz_on_average() {
    let mut ops = update_and_read().to_vec();
    ops.push(Op::Delay(10_000));
    ops.extend(update_and_read());
    let e = exec(&ops, Boot::Bare);
    let (t0, v0) = e.reads[0];
    let (t1, v1) = e.reads[1];
    let expected = (t1 - t0) as f64 * 16e6 / 480e6;
    assert!(
        (f64::from(v1 - v0) - expected).abs() <= 1.0,
        "{} counts in {} ticks",
        v1 - v0,
        t1 - t0
    );
}

#[test]
fn the_value_is_what_the_last_update_latched() {
    let ops = [
        Op::Read(UNIT0_OP),
        Op::Write(UNIT0_OP, UPDATE),
        Op::Read(UNIT0_OP),
        Op::Read(UNIT0_VALUE_LO),
        Op::Delay(100),
        Op::Read(UNIT0_VALUE_LO),
    ];
    let e = exec(&ops, Boot::Bare);
    assert_eq!(e.reads[0].1 & VALID, 0, "nothing latched yet");
    assert_eq!(e.reads[1].1 & VALID, VALID);
    assert_ne!(e.reads[2].1, 0);
    assert_eq!(e.reads[3].1, e.reads[2].1, "no update since");
}

#[test]
fn unit_1_waits_for_its_work_enable() {
    // SYSTIMER_CONF's reset (Register 10.1): unit 0 works, unit 1 does not.
    let ops = [
        Op::Read(CONF),
        Op::Delay(10),
        Op::Write(UNIT1_OP, UPDATE),
        Op::Read(UNIT1_VALUE_LO),
        Op::Write(CONF, 0x4600_0000 | UNIT1_WORK_EN),
        Op::Delay(10),
        Op::Write(UNIT1_OP, UPDATE),
        Op::Read(UNIT1_VALUE_LO),
    ];
    let e = exec(&ops, Boot::Bare);
    assert_eq!(e.reads[0].1, 0x4600_0000);
    assert_eq!(e.reads[1].1, 0);
    // From the enabling sw to the UPDATE's: the sw, 5 instructions and the delay's 200
    // cycles, 4 more: 210 cycles of 50 ns, 10.5 µs, 168 counts.
    assert_eq!(e.reads[2].1, 168);
}

#[test]
fn a_stopped_unit_keeps_its_value_and_goes_on_from_it() {
    let ops = [
        Op::Delay(10),
        Op::Write(CONF, 0x4600_0000 & !UNIT0_WORK_EN),
        Op::Write(UNIT0_OP, UPDATE),
        Op::Read(UNIT0_VALUE_LO),
        Op::Delay(100),
        Op::Write(UNIT0_OP, UPDATE),
        Op::Read(UNIT0_VALUE_LO),
        Op::Write(CONF, 0x4600_0000),
        Op::Delay(10),
        Op::Write(UNIT0_OP, UPDATE),
        Op::Read(UNIT0_VALUE_LO),
    ];
    let e = exec(&ops, Boot::Bare);
    let stopped = e.reads[0].1;
    assert_eq!(e.reads[1].1, stopped, "stopped for 100 µs");
    // 10.5 µs again (as in unit_1_waits_for_its_work_enable).
    assert_eq!(e.reads[2].1 - stopped, 168);
}

#[test]
fn load_sets_the_count() {
    let ops = [
        Op::Write(UNIT0_LOAD_HI, 0x12),
        Op::Write(UNIT0_LOAD_LO, 0x3456_789A),
        Op::Write(UNIT0_LOAD, 1),
        Op::Write(UNIT0_OP, UPDATE),
        Op::Read(UNIT0_VALUE_HI),
        Op::Read(UNIT0_VALUE_LO),
    ];
    let e = exec(&ops, Boot::Bare);
    assert_eq!(e.reads[0].1, 0x12);
    // 5 cycles from the load's sw to the update's: 120 ticks, 10 XTAL cycles, 4 edges.
    let since = e.reads[1].1 - 0x3456_789A;
    assert!(since <= 4, "{since}");
}

#[test]
fn the_count_has_52_bits() {
    // 256 counts before the end; 4 counts pass from the load to the first UPDATE.
    let ops = [
        Op::Write(UNIT0_LOAD_HI, 0xffff_ffff),
        Op::Write(UNIT0_LOAD_LO, 0xffff_ff00),
        Op::Write(UNIT0_LOAD, 1),
        Op::Write(UNIT0_OP, UPDATE),
        Op::Read(UNIT0_VALUE_HI),
        Op::Delay(20),
        Op::Write(UNIT0_OP, UPDATE),
        Op::Read(UNIT0_VALUE_HI),
        Op::Read(UNIT0_VALUE_LO),
    ];
    let e = exec(&ops, Boot::Bare);
    assert_eq!(e.reads[0].1, 0xf_ffff, "VALUE_HI holds bits 51:32");
    assert_eq!(e.reads[1].1, 0, "wrapped after 256 counts");
    assert!(e.reads[2].1 < 100, "{}", e.reads[2].1);
}

#[test]
fn its_date_is_the_trms() {
    let e = exec(&[Op::Read(DATE)], Boot::Bare);
    assert_eq!(e.reads[0].1, 0x0200_6171);
}

#[test]
fn the_first_cnt_clk_edge_comes_after_three_xtal_cycles() {
    // A nop is 2 XTAL_CLK cycles at 20 MHz: 0 to 4 nops before the update put it at
    // each of the five phases of the 3-then-2 pattern.
    let mut phases = Vec::new();
    for nops in 0..5 {
        let mut ops = vec![Op::Delay(3), Op::Nop(nops)];
        ops.extend(update_and_read());
        let e = exec(&ops, Boot::Bare);
        let (at, value) = e.reads[0];
        let t = update_time(at);
        phases.push(t / 12 % 5);
        assert_eq!(u64::from(value), edges(t), "{nops} nops, at {t}");
    }
    phases.sort();
    assert_eq!(phases, [0, 1, 2, 3, 4]);
}
