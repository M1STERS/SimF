//! Waking from WFI (10c2's G3): the timers' events run at their own ticks whether the
//! core runs or waits; `next_step` gives the tick an interrupt becomes due, looking
//! through events that raise none; and running in steps of any size gives what running
//! at once gives.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::{Mcu, Ticks};
use simf_riscv::StepKind;

const TIMG0: u32 = 0x6001_F000;
const SYSTIMER: u32 = 0x6002_3000;
const INTMTX: u32 = 0x600C_2000;
const UART0_FIFO: u32 = 0x6000_0000;

const CYCLE: Ticks = 24;
const LATENCY: Ticks = 4 * CYCLE;

/// TIMG0's T0: XTAL_CLK / 40 (1 MHz), alarm at `alarm` counts, routed to CPU interrupt 1.
fn timg_alarm(alarm: u32) -> Vec<(u32, u32)> {
    vec![
        (INTMTX + 4 * 32, 1),
        (INTMTX + 0x114 + 4, 1),
        (INTMTX + 0x104, 1 << 1),
        (TIMG0 + 0x70, 1),
        (TIMG0 + 0x10, alarm),
        (TIMG0, 1 << 31 | 1 << 30 | 40 << 13 | 1 << 10 | 1 << 9),
    ]
}

/// SYSTIMER comparator 0 in period mode every 16 counts (1 µs), not routed: an event
/// every microsecond that raises no interrupt.
fn systimer_noise() -> Vec<(u32, u32)> {
    vec![
        (SYSTIMER + 0x34, 1 << 30 | 16),
        (SYSTIMER, 0x4600_0000 | 1 << 24),
        (SYSTIMER + 0x50, 1),
    ]
}

/// Code for `writes` (5 instructions each), then `after`.
fn program(writes: &[(u32, u32)], after: &[u32]) -> Vec<u32> {
    let mut code = Vec::new();
    for &(a, v) in writes {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(asm::sw(6, 5, 0));
    }
    code.extend_from_slice(after);
    code.extend((0..16).map(|_| asm::addi(0, 0, 0)));
    code
}

fn store_time(k: usize) -> Ticks {
    (5 * k as Ticks + 4) * CYCLE
}

/// MIE set: `csrsi mstatus, 8`.
fn enable() -> u32 {
    asm::csrrsi(0, u32::from(simf_riscv::csr::MSTATUS), 8)
}

/// The tick T0's alarm at `alarm` counts fires, started at `start`.
fn alarm_tick(start: Ticks, alarm: u64) -> Ticks {
    12 * (start / 12 + 40 * alarm)
}

/// Steps as a scheduler would: to `next_step` while waiting, until the core takes an
/// interrupt; gives when (the step's start) and which.
fn until_interrupt(c: &mut Esp32c3) -> (Ticks, u32) {
    for _ in 0..100_000 {
        if let Some(t) = c.next_step()
            && t > c.now()
        {
            c.run(t).unwrap();
        }
        let at = c.now();
        if let StepKind::Interrupt(n) = step(c).kind {
            return (at, n);
        }
    }
    panic!("no interrupt");
}

#[test]
fn an_alarm_wakes_the_core_and_its_interrupt_is_taken_at_the_first_cycle_it_is_due() {
    let writes = timg_alarm(10);
    let start = store_time(writes.len() - 1);
    let mut code = vec![enable()];
    code.extend(program(&writes, &[asm::WFI]));
    let mut c = chip(&code, Boot::Bare);
    let start = start + CYCLE; // the csrsi before the writes
    let due = alarm_tick(start, 10) + LATENCY;
    let (at, n) = until_interrupt(&mut c);
    assert_eq!(n, 1);
    assert_eq!(at, due.next_multiple_of(CYCLE));
    assert_eq!(c.hart().pc(), HANDLER + 4);
}

#[test]
fn next_step_looks_through_events_that_raise_no_interrupt() {
    // A thousand SYSTIMER events before TIMG0's alarm at 1 ms: next_step may stop at an
    // event on the way, but the interrupt comes at its tick.
    let mut writes = systimer_noise();
    writes.extend(timg_alarm(1000));
    let mut code = vec![enable()];
    code.extend(program(&writes, &[asm::WFI]));
    let start = store_time(writes.len() - 1) + CYCLE;
    let mut c = chip(&code, Boot::Bare);
    let (at, _) = until_interrupt(&mut c);
    assert_eq!(
        at,
        (alarm_tick(start, 1000) + LATENCY).next_multiple_of(CYCLE)
    );
}

#[test]
fn with_few_events_next_step_gives_the_wake_at_once() {
    let mut code = vec![enable()];
    let writes = timg_alarm(1000);
    code.extend(program(&writes, &[asm::WFI]));
    let start = store_time(writes.len() - 1) + CYCLE;
    let mut c = chip(&code, Boot::Bare);
    while !c.hart().waiting() {
        step(&mut c);
    }
    assert_eq!(c.next_step(), Some(alarm_tick(start, 1000) + LATENCY));
}

#[test]
fn running_in_steps_of_any_size_gives_what_running_at_once_gives() {
    // MIE clear: each wake runs on to print a byte, and the next WFI waits for the next
    // alarm, which the auto-reloading T0 (reload 0, re-enabled after each) gives.
    let mut writes = systimer_noise();
    writes.extend(timg_alarm(50));
    let last = writes.len() - 1;
    writes[last].1 |= 1 << 29; // AUTORELOAD
    let mut after = Vec::new();
    for b in *b"abc" {
        after.push(asm::WFI);
        for &(a, v) in &[
            (TIMG0 + 0x7C, 1),
            (UART0_FIFO, u32::from(b)),
            (
                TIMG0,
                1 << 31 | 1 << 30 | 1 << 29 | 40 << 13 | 1 << 10 | 1 << 9,
            ),
        ] {
            after.extend(li(5, a));
            after.extend(li(6, v));
            after.push(asm::sw(6, 5, 0));
        }
    }
    after.push(asm::WFI);
    let code = program(&writes, &after);
    let mut a = chip(&code, Boot::Bare);
    while !a.hart().waiting() {
        step(&mut a);
    }
    let mut b = a.clone();
    // 25 ms: the bytes go out at the reset baud (347 µs a frame), each transfer followed
    // by TX_IDLE_NUM's 256 bit times (8.9 ms). A run stops at each change of a pin.
    let end: Ticks = 480_000 * 25;
    while a.now() < end {
        a.run(end).unwrap();
    }
    let mut t = b.now();
    while t < end {
        t = (t + 1013).min(end);
        while b.now() < t {
            b.run(t).unwrap();
        }
    }
    assert_eq!(a.now(), b.now());
    assert_eq!(a.hart().pc(), b.hart().pc());
    let (mut ea, mut eb) = (Vec::new(), Vec::new());
    a.take_events(&mut ea);
    b.take_events(&mut eb);
    // Three bytes, and how they are sent.
    assert_eq!(ea.len(), 4, "{ea:?}");
    assert_eq!(ea, eb);
}
