//! Light sleep (10e4): the RTC main timer and its alarm, SLEEP_EN, the wake-up sources
//! (the alarm, a pad at its level, the UART's RX edges), a rejected sleep, and the
//! clocks stopped while the chip sleeps.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, GPIOS};
use simf_mcu::{Mcu, Ticks};
use simf_riscv::StepKind;

const RTC_CNTL: u32 = 0x6000_8000;
const SLP_TIMER0: u32 = RTC_CNTL + 0x04;
const SLP_TIMER1: u32 = RTC_CNTL + 0x08;
const TIME_UPDATE: u32 = RTC_CNTL + 0x0C;
const TIME_LOW0: u32 = RTC_CNTL + 0x10;
const TIME_HIGH0: u32 = RTC_CNTL + 0x14;
const STATE0: u32 = RTC_CNTL + 0x18;
const WAKEUP_STATE: u32 = RTC_CNTL + 0x3C;
const INT_RAW: u32 = RTC_CNTL + 0x44;
const INT_CLR: u32 = RTC_CNTL + 0x4C;
const SLP_REJECT_CONF: u32 = RTC_CNTL + 0x68;
const SLP_REJECT_CAUSE: u32 = RTC_CNTL + 0xF0;
const SLP_WAKEUP_CAUSE: u32 = RTC_CNTL + 0xF8;

const SLEEP_EN: u32 = 1 << 31;
const ALARM_EN: u32 = 1 << 16;
const UPDATE: u32 = 1 << 31;
const LIGHT_SLP_REJECT_EN: u32 = 1 << 30;
/// STATE0's SLP_REJECT_CAUSE_CLR (bit 1, write-only).
const SLP_REJECT_CAUSE_CLR: u32 = 1 << 1;
/// INT_RAW's sleep bits and the main timer's.
const SLP_WAKEUP: u32 = 1 << 0;
const SLP_REJECT: u32 = 1 << 1;
const MAIN_TIMER: u32 = 1 << 10;

/// The wake-up sources' bits (esp-hal's metadata for the C3: GPIO 2, timer 3, UART0 6).
const GPIO_SOURCE: u32 = 1 << 2;
const TIMER_SOURCE: u32 = 1 << 3;
const UART0_SOURCE: u32 = 1 << 6;

/// WAKEUP_ENA is WAKEUP_STATE's bits 31:15; SLEEP_REJECT_ENA SLP_REJECT_CONF's 29:12.
const fn wake_ena(sources: u32) -> u32 {
    sources << 15
}
const fn reject_ena(sources: u32) -> u32 {
    sources << 12
}

const GPIO: u32 = 0x6000_4000;
const OUT_W1TS: u32 = GPIO + 0x08;
const ENABLE_W1TS: u32 = GPIO + 0x24;
const IO_MUX: u32 = 0x6000_9000;
const fn pin(n: u32) -> u32 {
    GPIO + 0x74 + 4 * n
}
const fn mux(n: u32) -> u32 {
    IO_MUX + 0x04 + 4 * n
}
const FUN_IE: u32 = 1 << 9;
const MCU_SEL_GPIO: u32 = 1 << 12;
const LOW_LEVEL: u32 = 4 << 7;
const RISING: u32 = 1 << 7;
const WAKEUP_ENABLE: u32 = 1 << 10;

const TIMG0: u32 = 0x6001_F000;
const SYSTIMER: u32 = 0x6002_3000;
const UART0: u32 = 0x6000_0000;
const UART_INT_RAW: u32 = UART0 + 0x04;
const UART_STATUS: u32 = UART0 + 0x1C;
/// UART_INT_RAW's WAKEUP (bit 19).
const UART_WAKEUP: u32 = 1 << 19;
const UART_SLEEP_CONF: u32 = UART0 + 0x38;

const CYCLE: Ticks = 24;
/// The marker pad: GPIO2, an output.
const MARK: usize = 2;

/// The tick RC_SLOW_CLK's cycle `k` ends at (136 kHz nominal, 60000/17 ticks a cycle).
fn slow(k: u64) -> Ticks {
    (k * 60_000).div_ceil(17)
}

/// RC_SLOW_CLK's cycles ended by `t`.
fn slow_count(t: Ticks) -> u32 {
    (t * 17 / 60_000) as u32
}

/// The first CPU cycle's start at or after `t`.
fn on_cycle(t: Ticks) -> Ticks {
    t.div_ceil(CYCLE) * CYCLE
}

/// GPIO2 as a plain output, low.
fn marker() -> Vec<Op> {
    vec![
        Op::Write(GPIO + 0x554 + 4 * MARK as u32, 0x80),
        Op::Write(mux(MARK as u32), MCU_SEL_GPIO),
        Op::Write(ENABLE_W1TS, 1 << MARK),
    ]
}

/// The marker set high: a store 5 instructions on.
const MARK_HIGH: Op = Op::Write(OUT_W1TS, 1 << MARK);

/// What [`run`] gave: the chip, the values the reads stored, in order, each store's time
/// (the start of its step) up to the first sleep, and the marker's rises.
struct Run {
    chip: Esp32c3,
    reads: Vec<u32>,
    stores: Vec<Ticks>,
    marks: Vec<Ticks>,
}

/// Runs `ops` on a bare chip whose pads read low but GPIO20 (an idle UART line) and
/// those in `high`, then `inputs` (pad, level, from tick), to `until`. Each read's value
/// is stored in memory, which is how the test sees what a read after a sleep got.
fn run(ops: &[Op], high: &[usize], inputs: &[(usize, bool, Ticks)], until: Ticks) -> Run {
    let mut program = Code::default();
    program.ops(ops);
    program.run(high, inputs, until)
}

/// A program being written: its code, its stores' addresses and its reads' slots.
#[derive(Default)]
struct Code {
    code: Vec<u32>,
    store_pcs: Vec<u32>,
    slots: u32,
}

impl Code {
    /// Appends `ops`.
    fn ops(&mut self, ops: &[Op]) {
        let Code {
            code,
            store_pcs,
            slots,
        } = self;
        for op in ops {
            match *op {
                Op::Write(a, v) => {
                    code.extend(li(5, a));
                    code.extend(li(6, v));
                    store_pcs.push(CODE + 4 * code.len() as u32);
                    code.push(asm::sw(6, 5, 0));
                }
                Op::Read(a) => {
                    code.extend(li(5, a));
                    code.push(asm::lw(7, 5, 0));
                    code.extend(li(5, DATA + 4 * *slots));
                    code.push(asm::sw(7, 5, 0));
                    *slots += 1;
                }
                Op::Nop(n) => code.extend((0..n).map(|_| asm::addi(0, 0, 0))),
                _ => unreachable!("writes, reads and nops only"),
            }
        }
    }

    /// Appends a read of CSR `csr`, stored in the next slot.
    fn read_csr(&mut self, csr: u32) {
        self.code.push(asm::csrrs(7, csr, 0));
        self.code.extend(li(5, DATA + 4 * self.slots));
        self.code.push(asm::sw(7, 5, 0));
        self.slots += 1;
    }

    /// Runs the program, then a spin, as [`run`] does.
    fn run(self, high: &[usize], inputs: &[(usize, bool, Ticks)], until: Ticks) -> Run {
        let Code {
            mut code,
            store_pcs,
            slots,
        } = self;
        code.push(asm::jal(0, 0));
        let mut chip = Esp32c3::new(&firmware(&code), Boot::Bare).unwrap();
        chip.hart_mut().set_csr(simf_riscv::csr::MTVEC, HANDLER | 1);
        for p in 0..GPIOS {
            chip.set_initial_input(p, p == 20 || high.contains(&p));
        }
        for &(p, level, t) in inputs {
            chip.set_input(p, level, t);
        }
        // Step to the first sleep, noting the stores' times; then run.
        let mut stores = Vec::new();
        for _ in 0..1_000_000 {
            let pc = chip.hart().pc();
            let t = chip.now();
            let s = chip.step().unwrap();
            if store_pcs.contains(&pc) {
                stores.push(t);
            }
            if s.kind == StepKind::Waiting || chip.now() >= until {
                break;
            }
        }
        let mut marks = Vec::new();
        let mut take = |chip: &mut Esp32c3| {
            let mut changes = Vec::new();
            chip.take_changes(&mut changes);
            for c in changes.into_iter().filter(|c| c.pin == MARK) {
                if let simf_mcu::Drive::Pad {
                    out: Some(true), ..
                } = c.drive
                {
                    marks.push(c.ticks);
                }
            }
        };
        take(&mut chip);
        while chip.now() < until {
            chip.run(until).unwrap();
            take(&mut chip);
        }
        let reads = (0..slots)
            .map(|k| {
                let b: Vec<u8> = (0..4)
                    .map(|i| chip.peek(DATA + 4 * k + i).unwrap())
                    .collect();
                u32::from_le_bytes(b.try_into().unwrap())
            })
            .collect();
        Run {
            chip,
            reads,
            stores,
            marks,
        }
    }
}

#[test]
fn the_rtc_timer_counts_rc_slow_cycles_and_time_update_latches_them() {
    let ops = [
        Op::Read(TIME_LOW0),
        Op::Nop(3000),
        Op::Write(TIME_UPDATE, UPDATE),
        Op::Read(TIME_LOW0),
        Op::Read(TIME_HIGH0),
        Op::Read(TIME_UPDATE),
    ];
    let mut p = run_program(&ops, &[], End::Spin, 0);
    let got: Vec<u32> = p.reads.iter().map(|r| r.1).collect();
    // Nothing latched before the first update; then the cycles ended by the store.
    assert_eq!(got, [0, slow_count(p.stores[0]), 0, 0]);
    assert!(got[1] > 0);
    assert!(
        warnings(&mut p.chip).is_empty(),
        "{:?}",
        warnings(&mut p.chip)
    );
}

#[test]
fn the_alarm_sets_main_timer_at_its_rc_slow_cycle_while_the_chip_runs() {
    // Armed for cycle 20 (147 µs): INT_RAW's bit 10 comes at its end, not before.
    let ops = [
        Op::Write(SLP_TIMER0, 20),
        Op::Write(SLP_TIMER1, ALARM_EN),
        Op::Read(INT_RAW),
        Op::Read(SLP_TIMER0),
        Op::Read(SLP_TIMER1),
        Op::Nop(3000),
        Op::Read(INT_RAW),
        Op::Write(INT_CLR, MAIN_TIMER),
        Op::Nop(3000),
        Op::Read(INT_RAW),
    ];
    let p = run_program(&ops, &[], End::Spin, 0);
    assert!(p.reads[2].0 < slow(20) && p.reads[3].0 > slow(20));
    let got: Vec<u32> = p.reads.iter().map(|r| r.1).collect();
    // ALARM_EN is write-only; the alarm fires once, so a clear stays cleared.
    assert_eq!(got, [0, 20, 0, MAIN_TIMER, 0]);
}

/// The registers esp-hal writes to sleep until RC_SLOW_CLK's cycle `k`.
fn timer_sleep(k: u32) -> Vec<Op> {
    vec![
        Op::Write(SLP_TIMER0, k),
        Op::Write(SLP_TIMER1, ALARM_EN),
        Op::Write(WAKEUP_STATE, wake_ena(TIMER_SOURCE)),
        Op::Write(
            SLP_REJECT_CONF,
            LIGHT_SLP_REJECT_EN | reject_ena(TIMER_SOURCE),
        ),
        Op::Write(STATE0, SLEEP_EN),
    ]
}

#[test]
fn the_alarm_ends_a_light_sleep_at_its_rc_slow_cycle() {
    let mut ops = marker();
    ops.extend(timer_sleep(136));
    ops.extend([
        MARK_HIGH,
        Op::Read(INT_RAW),
        Op::Read(SLP_WAKEUP_CAUSE),
        Op::Read(SLP_REJECT_CAUSE),
        Op::Read(STATE0),
        Op::Write(TIME_UPDATE, UPDATE),
        Op::Read(TIME_LOW0),
    ]);
    let mut p = run(&ops, &[], &[], 2_000_000);
    // The core sleeps from the store; it runs again at its first cycle from the alarm,
    // and the marker's store is the fifth instruction on.
    let wake = slow(136);
    assert_eq!(p.marks, [on_cycle(wake) + 5 * CYCLE]);
    assert_eq!(p.reads[..4], [SLP_WAKEUP | MAIN_TIMER, TIMER_SOURCE, 0, 0]);
    // The RTC timer counted on through the sleep.
    assert!(p.reads[4] >= 136 && p.reads[4] < 140, "{}", p.reads[4]);
    assert!(
        warnings(&mut p.chip).is_empty(),
        "{:?}",
        warnings(&mut p.chip)
    );
}

#[test]
fn the_cores_cycles_and_the_crystals_timers_stop_while_the_chip_sleeps() {
    // TIMG0's T0 at XTAL_CLK / 40 (1 MHz) with an alarm at 300 µs, inside the 1 ms sleep;
    // SYSTIMER's unit 0 at 16 MHz.
    let mut ops = vec![
        Op::Write(TIMG0 + 0x10, 300),
        Op::Write(TIMG0, 1 << 31 | 1 << 30 | 40 << 13 | 1 << 10 | 1 << 9),
        Op::Write(TIMG0 + 0x0C, 1),
        Op::Read(TIMG0 + 0x04),
        Op::Write(SYSTIMER + 0x04, 1 << 30),
        Op::Read(SYSTIMER + 0x44),
    ];
    ops.extend(timer_sleep(136));
    ops.extend([
        Op::Read(TIMG0 + 0x74),
        Op::Write(TIMG0 + 0x0C, 1),
        Op::Read(TIMG0 + 0x04),
        Op::Write(SYSTIMER + 0x04, 1 << 30),
        Op::Read(SYSTIMER + 0x44),
        Op::Nop(8000),
        Op::Read(TIMG0 + 0x74),
    ]);
    let p = run(&ops, &[], &[], 3_000_000);
    let r = &p.reads;
    // No alarm while asleep: none at the wake, the alarm only once 300 µs have been
    // counted awake.
    assert_eq!(r[2], 0, "TIMG0's alarm fired in the sleep");
    assert_eq!(r[5], 1, "TIMG0's alarm did not fire after the sleep");
    // Only the time awake between the reads is counted: tens of µs, not the 1 ms slept.
    let t0 = r[3] - r[0];
    assert!(t0 > 0 && t0 < 60, "T0 counted {t0} µs");
    let st = r[4] - r[1];
    assert!(st > 0 && st < 60 * 16, "SYSTIMER counted {st}");
}

#[test]
fn a_pad_at_its_wake_level_ends_a_light_sleep() {
    // GPIO5 low-level with WAKEUP_ENABLE; it falls at 500 µs.
    let fall = 240_000;
    let mut ops = marker();
    ops.extend([
        Op::Write(mux(5), MCU_SEL_GPIO | FUN_IE),
        Op::Write(pin(5), LOW_LEVEL | WAKEUP_ENABLE),
        Op::Write(WAKEUP_STATE, wake_ena(GPIO_SOURCE)),
        Op::Write(
            SLP_REJECT_CONF,
            LIGHT_SLP_REJECT_EN | reject_ena(GPIO_SOURCE),
        ),
        Op::Write(STATE0, SLEEP_EN),
        MARK_HIGH,
        Op::Read(INT_RAW),
        Op::Read(SLP_WAKEUP_CAUSE),
    ]);
    let p = run(&ops, &[5], &[(5, false, fall)], 1_000_000);
    assert_eq!(p.marks, [on_cycle(fall) + 5 * CYCLE]);
    assert_eq!(p.reads, [SLP_WAKEUP, GPIO_SOURCE]);
}

#[test]
fn an_edge_type_does_not_wake_the_chip_and_is_warned_of() {
    let mut ops = marker();
    ops.extend([
        Op::Write(mux(5), MCU_SEL_GPIO | FUN_IE),
        Op::Write(pin(5), RISING | WAKEUP_ENABLE),
        Op::Write(WAKEUP_STATE, wake_ena(GPIO_SOURCE)),
        Op::Write(STATE0, SLEEP_EN),
        MARK_HIGH,
    ]);
    let mut p = run(&ops, &[], &[(5, true, 240_000)], 1_000_000);
    assert!(p.marks.is_empty(), "woke at {:?}", p.marks);
    let w = warnings(&mut p.chip);
    assert!(
        w.iter()
            .any(|w| w.contains("GPIO5") && w.contains("light sleep")),
        "{w:?}"
    );
}

#[test]
fn the_uarts_rx_edges_end_a_light_sleep_and_its_bytes_are_lost() {
    // ACTIVE_THRESHOLD 1: the 4th rising edge on U0RXD (GPIO20) wakes the chip.
    let mut inputs = Vec::new();
    for k in 0..6 {
        let t = 100_000 + k * 4_800;
        inputs.push((20, false, t));
        inputs.push((20, true, t + 2_400));
    }
    let fourth = 100_000 + 3 * 4_800 + 2_400;
    let mut ops = marker();
    ops.extend([
        Op::Write(UART_SLEEP_CONF, 1),
        Op::Write(WAKEUP_STATE, wake_ena(UART0_SOURCE)),
        Op::Write(SLP_REJECT_CONF, LIGHT_SLP_REJECT_EN),
        Op::Write(STATE0, SLEEP_EN),
        MARK_HIGH,
        Op::Read(INT_RAW),
        Op::Read(SLP_WAKEUP_CAUSE),
        Op::Nop(4000),
        Op::Read(UART_STATUS),
        Op::Read(UART_INT_RAW),
    ]);
    let p = run(&ops, &[], &inputs, 1_000_000);
    assert_eq!(p.marks, [on_cycle(fourth) + 5 * CYCLE]);
    assert_eq!(p.reads[..2], [SLP_WAKEUP, UART0_SOURCE]);
    // The frames during the sleep were not received.
    assert_eq!(p.reads[2] & 0x3FF, 0, "RXFIFO_CNT");
    assert_eq!(
        p.reads[3] & UART_WAKEUP,
        UART_WAKEUP,
        "the UART's WAKEUP interrupt"
    );
}

#[test]
fn a_source_already_asserted_rejects_the_sleep() {
    // The alarm armed for a cycle passed fires at once; the sleep is then rejected and
    // the core runs straight on.
    let mut ops = marker();
    ops.push(Op::Nop(2000));
    ops.extend(timer_sleep(1));
    ops.extend([
        MARK_HIGH,
        Op::Read(INT_RAW),
        Op::Read(SLP_REJECT_CAUSE),
        Op::Read(SLP_WAKEUP_CAUSE),
        Op::Read(STATE0),
        Op::Write(STATE0, SLP_REJECT_CAUSE_CLR),
        Op::Read(SLP_REJECT_CAUSE),
    ]);
    let p = run(&ops, &[], &[], 400_000);
    // The SLEEP_EN store; the marker's is the one after.
    let sleep_store = p.stores[p.stores.len() - 3];
    assert_eq!(p.marks, [sleep_store + 6 * CYCLE]);
    // SLP_REJECT_CAUSE_CLR clears the cause.
    assert_eq!(p.reads, [SLP_REJECT | MAIN_TIMER, TIMER_SOURCE, 0, 0, 0]);
}

#[test]
fn without_light_slp_reject_en_an_asserted_source_wakes_the_chip_at_once() {
    let mut ops = marker();
    ops.push(Op::Nop(2000));
    ops.extend([
        Op::Write(SLP_TIMER0, 1),
        Op::Write(SLP_TIMER1, ALARM_EN),
        Op::Write(WAKEUP_STATE, wake_ena(TIMER_SOURCE)),
        Op::Write(SLP_REJECT_CONF, reject_ena(TIMER_SOURCE)),
        Op::Write(STATE0, SLEEP_EN),
        MARK_HIGH,
        Op::Read(INT_RAW),
        Op::Read(SLP_WAKEUP_CAUSE),
    ]);
    let p = run(&ops, &[], &[], 400_000);
    // The SLEEP_EN store; the marker's is the last.
    let sleep_store = p.stores[p.stores.len() - 2];
    assert_eq!(p.marks, [sleep_store + 6 * CYCLE]);
    assert_eq!(p.reads, [SLP_WAKEUP | MAIN_TIMER, TIMER_SOURCE]);
}

#[test]
fn a_sleep_with_no_wake_up_source_lasts_and_is_warned_of() {
    // WAKEUP_ENA resets to GPIO and timer (0x0006_0000, esp32c3 PAC 0.33): cleared here.
    let mut ops = vec![Op::Read(WAKEUP_STATE)];
    ops.extend(marker());
    ops.extend([
        Op::Write(WAKEUP_STATE, 0),
        Op::Write(STATE0, SLEEP_EN),
        MARK_HIGH,
    ]);
    let mut p = run(&ops, &[], &[], 1_000_000);
    assert_eq!(p.reads, [0x0006_0000]);
    assert!(p.marks.is_empty());
    let w = warnings(&mut p.chip);
    assert!(w.iter().any(|w| w.contains("no wake-up source")), "{w:?}");
}

#[test]
fn a_pad_without_wakeup_enable_does_not_wake_the_chip() {
    // As the pad test above, but GPIO5's WAKEUP_ENABLE is clear.
    let mut ops = marker();
    ops.extend([
        Op::Write(mux(5), MCU_SEL_GPIO | FUN_IE),
        Op::Write(pin(5), LOW_LEVEL),
        Op::Write(WAKEUP_STATE, wake_ena(GPIO_SOURCE)),
        Op::Write(
            SLP_REJECT_CONF,
            LIGHT_SLP_REJECT_EN | reject_ena(GPIO_SOURCE),
        ),
        Op::Write(STATE0, SLEEP_EN),
        MARK_HIGH,
    ]);
    let p = run(&ops, &[5], &[(5, false, 240_000)], 1_000_000);
    assert!(p.marks.is_empty(), "woke at {:?}", p.marks);
}

#[test]
fn slp_timer1_without_alarm_en_disarms_the_alarm() {
    let ops = [
        Op::Write(SLP_TIMER0, 20),
        Op::Write(SLP_TIMER1, ALARM_EN),
        Op::Write(SLP_TIMER1, 0),
        Op::Nop(3000),
        Op::Read(INT_RAW),
    ];
    let p = run_program(&ops, &[], End::Spin, 0);
    assert!(p.reads[0].0 > slow(20));
    assert_eq!(p.reads[0].1, 0);
}

#[test]
fn an_led_pwm_timer_on_the_crystal_holds_its_count_while_the_chip_sleeps() {
    // Timer 0 on XTAL_CLK (LEDC_CONF 3) divided by 1000: 40 kHz, 25 µs a count, 14 bits.
    const LEDC: u32 = 0x6001_9000;
    const TIMER0_CONF: u32 = LEDC + 0xA0;
    const TIMER0_VALUE: u32 = LEDC + 0xA4;
    let mut ops = vec![
        Op::Write(LEDC + 0xD0, 3),
        Op::Write(TIMER0_CONF, 14 | 1000 << 12),
        Op::Nop(2000),
        Op::Read(TIMER0_VALUE),
    ];
    ops.extend(timer_sleep(136));
    ops.push(Op::Read(TIMER0_VALUE));
    let mut p = run(&ops, &[], &[], 2_000_000);
    assert!(p.reads[0] > 0, "the timer did not count");
    // A 1 ms sleep would be 40 counts; only the few µs awake between the reads count.
    let counted = p.reads[1] - p.reads[0];
    assert!(counted < 3, "counted {counted} in the sleep");
    assert!(
        warnings(&mut p.chip).is_empty(),
        "{:?}",
        warnings(&mut p.chip)
    );
}

#[test]
fn a_transfer_running_at_a_sleep_runs_on_and_is_warned_of() {
    // UART0 sending a byte (87 µs at 115200) and I2C0 starting a write when the chip
    // sleeps.
    const I2C: u32 = 0x6001_3000;
    const I2C_CTR: u32 = I2C + 0x04;
    let master = 1 << 4 | 3;
    let mut ops = vec![
        Op::Write(UART0, 0x55),
        Op::Write(I2C + 0x1C, 0xA0),
        Op::Write(I2C + 0x58, 6 << 11),
        Op::Write(I2C + 0x5C, 1 << 11 | 1 << 8 | 1),
        Op::Write(I2C + 0x60, 2 << 11),
        Op::Write(I2C_CTR, master | 1 << 11),
        Op::Write(I2C_CTR, master | 1 << 5),
    ];
    ops.extend(timer_sleep(136));
    let mut p = run(&ops, &[], &[], 1_000_000);
    let w = warnings(&mut p.chip);
    for what in ["UART0 was sending", "I2C0 was in a transfer"] {
        assert!(w.iter().any(|w| w.contains(what)), "{what}: {w:?}");
    }
}

#[test]
fn the_idle_count_does_not_count_the_cycles_slept() {
    // mpcer = IDLE, the counter on and cleared; a 1 ms sleep; then mpccr.
    const MPCER: u32 = 0x7E0;
    const MPCMR: u32 = 0x7E1;
    const MPCCR: u32 = 0x7E2;
    let mut program = Code::default();
    program.code.extend([
        asm::csrrwi(0, MPCER, 1 << 4),
        asm::csrrwi(0, MPCMR, 1),
        asm::csrrwi(0, MPCCR, 0),
    ]);
    program.ops(&timer_sleep(136));
    program.read_csr(MPCCR);
    let p = program.run(&[], &[], 2_000_000);
    assert_eq!(p.reads, [0]);
}

#[test]
fn slp_timer0_written_while_armed_moves_the_alarm() {
    // Armed for cycle 20, then moved to 40: nothing at 20, MAIN_TIMER after 40.
    let ops = [
        Op::Write(SLP_TIMER0, 20),
        Op::Write(SLP_TIMER1, ALARM_EN),
        Op::Write(SLP_TIMER0, 40),
        Op::Nop(3000),
        Op::Read(INT_RAW),
        Op::Nop(3000),
        Op::Read(INT_RAW),
    ];
    let p = run_program(&ops, &[], End::Spin, 0);
    assert!(p.reads[0].0 > slow(20) && p.reads[0].0 < slow(40));
    assert!(p.reads[1].0 > slow(40));
    assert_eq!([p.reads[0].1, p.reads[1].1], [0, MAIN_TIMER]);
}

// The RTC watchdog (Registers 9.31–9.37).
const RWDT_CONFIG0: u32 = RTC_CNTL + 0x90;
const RWDT_HOLD0: u32 = RTC_CNTL + 0x94;
const RWDT_WPROTECT: u32 = RTC_CNTL + 0xA8;
const RWDT_KEY: u32 = 0x50D8_3AA1;
/// WDTCONFIG0's EN and PAUSE_IN_SLP (bit 9).
const RWDT_EN: u32 = 1 << 31;
const PAUSE_IN_SLP: u32 = 1 << 9;

/// The RTC watchdog with stage 0 of 100 cycles (a hold of 50, shifted left once) and
/// `action`, the other stages off, then a sleep to cycle 136.
fn watched_sleep(action: u32, config0: u32) -> Vec<Op> {
    let mut ops = marker();
    ops.extend([
        Op::Write(RWDT_WPROTECT, RWDT_KEY),
        Op::Write(RWDT_HOLD0, 50),
        Op::Write(RWDT_CONFIG0, RWDT_EN | action << 28 | config0),
    ]);
    ops.extend(timer_sleep(136));
    ops.push(MARK_HIGH);
    ops
}

#[test]
fn the_rtc_watchdog_with_pause_in_slp_holds_its_count_while_the_chip_sleeps() {
    // Stage 0 would end at about cycle 101, in the sleep; paused, it ends about 100
    // cycles awake after the wake at 136, so no reset by cycle 150.
    let ops = watched_sleep(4, PAUSE_IN_SLP);
    let mut p = run(&ops, &[], &[], slow(150));
    assert_eq!(p.marks, [on_cycle(slow(136)) + 5 * CYCLE]);
    assert!(resets(&mut p.chip).is_empty(), "{:?}", resets(&mut p.chip));
}

#[test]
fn the_rtc_watchdog_without_pause_in_slp_counts_on_and_its_reset_ends_the_sleep() {
    // Not paused, stage 0 ends in the sleep with a CPU reset: the core starts again at
    // once, the program runs from its start and sleeps again until the alarm (still at
    // 136, re-armed by the restarted program).
    let ops = watched_sleep(2, 0);
    let mut p = run(&ops, &[], &[], slow(150));
    let r = resets(&mut p.chip);
    assert_eq!(r.len(), 1, "{r:?}");
    assert!(r[0].0 < slow(110), "{r:?}");
    assert_eq!(r[0].1, "reset: RTC watchdog CPU reset (cause 0x0d)");
    assert_eq!(p.marks, [on_cycle(slow(136)) + 5 * CYCLE]);
}

// UART0 at 120 ticks a bit: CLK_CONF from the undivided crystal, CLKDIV 10.
const UART_CLK_CONF: u32 = UART0 + 0x78;
const UART_CLKDIV: u32 = UART0 + 0x14;
const UART_CONF1: u32 = UART0 + 0x24;
const UART_MEM_CONF: u32 = UART0 + 0x60;
const XTAL_UNDIVIDED: u32 = 0x0370_0000;
/// UART_INT_RAW's RXFIFO_TOUT (bit 8); CONF1's RX_TOUT_EN (bit 21).
const RXFIFO_TOUT: u32 = 1 << 8;
const RX_TOUT_EN: u32 = 1 << 21;

#[test]
fn a_uart_in_its_idle_gap_after_sending_is_not_warned_of() {
    // The frame ends 1 200 ticks after the store; TX_IDLE_NUM's 256 bit times follow,
    // with nothing on the line: the chip sleeps in them.
    let mut ops = vec![
        Op::Write(UART_CLK_CONF, XTAL_UNDIVIDED),
        Op::Write(UART_CLKDIV, 10),
        Op::Write(UART0, 0x55),
        Op::Nop(100),
    ];
    ops.extend(timer_sleep(136));
    let mut p = run(&ops, &[], &[], 600_000);
    let w = warnings(&mut p.chip);
    assert!(!w.iter().any(|w| w.contains("UART0 was sending")), "{w:?}");
}

#[test]
fn a_run_of_at_cmd_characters_does_not_go_on_across_a_sleep() {
    // AT_CMD: three `+`, their gaps as long as the sleep and more allowed. Two arrive
    // before the sleep (from about 20 000 to cycle 136, 480 000): one after the wake
    // is not a third (SimF's ruling: the receiver starts afresh at the wake; the TRM does
    // not say), three after it are a run of their own.
    const PLUS: u32 = 0x2B;
    for (after, detected) in [(1, false), (3, true)] {
        let starts = [10_000, 11_320]
            .into_iter()
            .chain((0..after).map(|k| 500_000 + 1_320 * k));
        let inputs: Vec<(usize, bool, Ticks)> = starts
            .flat_map(|t| {
                // Start bit, 8 data bits LSB first, stop bit: 120 ticks each.
                (0..10).map(move |k| (20, (PLUS << 1 | 1 << 9) >> k & 1 != 0, t + 120 * k))
            })
            .collect();
        let mut ops = vec![
            Op::Write(UART_CLK_CONF, XTAL_UNDIVIDED),
            Op::Write(UART_CLKDIV, 10),
            Op::Write(UART0 + 0x50, 2),
            Op::Write(UART0 + 0x54, 2),
            Op::Write(UART0 + 0x58, 0xFFFF),
            Op::Write(UART0 + 0x5C, 3 << 8 | PLUS),
            Op::Nop(800),
            Op::Read(UART_STATUS),
        ];
        ops.extend(timer_sleep(136));
        ops.extend([Op::Nop(3000), Op::Read(UART_STATUS), Op::Read(UART_INT_RAW)]);
        let p = run(&ops, &[], &inputs, 1_000_000);
        assert_eq!(p.reads[0] & 0x3FF, 2, "received before the sleep");
        assert_eq!(p.reads[1] & 0x3FF, 2 + after as u32, "and after it");
        // AT_CMD_CHAR_DET, INT_RAW's bit 18.
        assert_eq!(
            p.reads[2] >> 18 & 1 != 0,
            detected,
            "{after} after the wake"
        );
    }
}

#[test]
fn the_rx_timeout_holds_through_a_sleep() {
    // 0x33 received from 10 000; RX_TOUT_THRHD 200: the timeout 210 bit times from the
    // start bit, at 35 200. The chip sleeps from about 20 000 to cycle 136 (480 000),
    // the receiver's clock with it: the timeout comes the rest, about 15 000 ticks,
    // after the wake.
    let inputs = [
        (20, false, 10_000),
        (20, true, 10_120),
        (20, false, 10_360),
        (20, true, 10_600),
        (20, false, 10_840),
        (20, true, 11_080),
    ];
    let mut ops = vec![
        Op::Write(UART_CLK_CONF, XTAL_UNDIVIDED),
        Op::Write(UART_CLKDIV, 10),
        Op::Write(UART_MEM_CONF, 200 << 16 | 0x12),
        Op::Write(UART_CONF1, 0xC060 | RX_TOUT_EN),
        Op::Nop(800),
    ];
    ops.extend(timer_sleep(136));
    ops.extend([
        Op::Read(UART_INT_RAW),
        Op::Nop(1000),
        Op::Read(UART_INT_RAW),
    ]);
    let p = run(&ops, &[], &inputs, 1_000_000);
    let sleep_store = p.stores[p.stores.len() - 1];
    assert!(
        sleep_store > 12_000 && sleep_store < 30_000,
        "{sleep_store}"
    );
    assert_eq!(p.reads[0] & RXFIFO_TOUT, 0, "the timeout came in the sleep");
    assert_eq!(
        p.reads[1] & RXFIFO_TOUT,
        RXFIFO_TOUT,
        "no timeout after the wake"
    );
}
