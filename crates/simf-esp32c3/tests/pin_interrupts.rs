//! The pins' interrupts (TRM v1.4 Register 5.14, GPIO_STATUS and GPIO_PCPU_INT): each
//! pin's INT_TYPE sets its STATUS bit at an edge, or while a level holds, of the input
//! GPIO_IN sees; PCPU_INT is STATUS gated by INT_ENA's bit 13; source 16
//! (GPIO_PROCPU_INTR) is high while PCPU_INT is not 0, and the controller takes it 4
//! cycles later, also from WFI.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::{Mcu, Ticks};
use simf_riscv::{StepKind, csr};

const GPIO: u32 = 0x6000_4000;
const STATUS: u32 = GPIO + 0x44;
const STATUS_W1TS: u32 = GPIO + 0x48;
const STATUS_W1TC: u32 = GPIO + 0x4C;
const PCPU_INT: u32 = GPIO + 0x5C;
const STATUS_NEXT: u32 = GPIO + 0x14C;
const IO_MUX: u32 = 0x6000_9000;

const INTMTX: u32 = 0x600C_2000;
const CPU_INT_ENABLE: u32 = INTMTX + 0x104;
/// GPIO_PROCPU_INTR (Table 8.3-1).
const GPIO_SOURCE: u32 = 16;

fn pin(n: u32) -> u32 {
    GPIO + 0x74 + 4 * n
}
fn mux(n: u32) -> u32 {
    IO_MUX + 0x04 + 4 * n
}
fn map(s: u32) -> u32 {
    INTMTX + 4 * s
}
fn pri(n: u32) -> u32 {
    INTMTX + 0x114 + 4 * n
}

const fn int_type(t: u32) -> u32 {
    t << 7
}
const INT_CPU: u32 = 1 << 13;
const INT_NMI: u32 = 1 << 14;
const fn sync1(v: u32) -> u32 {
    v << 3
}

const RISING: u32 = 1;
const FALLING: u32 = 2;
const ANY: u32 = 3;
const LOW: u32 = 4;
const HIGH: u32 = 5;

/// 20 MHz from reset: 24 ticks a cycle.
const CYCLE: Ticks = 24;
const WRITE: Ticks = 5 * CYCLE;

/// Runs `ops` on a bare chip whose pins read low from before the start but as `initial`
/// says, then `inputs`: the reads' values.
fn reads(ops: &[Op], initial: &[(usize, bool)], inputs: &[(usize, bool, Ticks)]) -> Vec<u32> {
    exec_on(ops, |f| {
        let mut chip = Esp32c3::new(f, Boot::Bare).unwrap();
        for p in 0..simf_esp32c3::GPIOS {
            chip.set_initial_input(p, false);
        }
        for &(p, high) in initial {
            chip.set_initial_input(p, high);
        }
        for &(p, high, at) in inputs {
            chip.set_input(p, high, at);
        }
        chip
    })
    .reads
    .iter()
    .map(|r| r.1)
    .collect()
}

#[test]
fn each_edge_type_sets_status_at_its_edge() {
    // GPIO5 (input after reset) set to `t` by the store at 96; the pin rises at 200 and
    // falls at 400. STATUS is read at 288, cleared by the store at 408, read at 600.
    let status_after = |t: u32| {
        let ops = [
            Op::Write(pin(5), int_type(t)),
            Op::Nop(5),
            Op::Read(STATUS),
            Op::Write(STATUS_W1TC, 0x3F_FFFF),
            Op::Nop(5),
            Op::Read(STATUS),
        ];
        reads(&ops, &[], &[(5, true, 200), (5, false, 400)])
    };
    // The fall at 400 comes before the clear: the second read finds nothing.
    assert_eq!(status_after(RISING), [1 << 5, 0]);
    assert_eq!(status_after(FALLING), [0, 0]);
    assert_eq!(status_after(ANY), [1 << 5, 0]);
    assert_eq!(status_after(0), [0, 0]);
}

#[test]
fn an_edge_after_the_clear_sets_status_again() {
    // Falling type; the fall at 700, after the clear's store (504).
    let ops = [
        Op::Write(pin(5), int_type(FALLING)),
        Op::Nop(5),
        Op::Read(STATUS),
        Op::Write(STATUS_W1TC, 0x3F_FFFF),
        Op::Nop(10),
        Op::Read(STATUS),
    ];
    assert_eq!(reads(&ops, &[(5, true)], &[(5, false, 700)]), [0, 1 << 5]);
}

#[test]
fn status_is_set_at_the_edge_itself_not_before() {
    // The read starts at 288: an edge there is counted, one a tick later is not.
    let ops = [
        Op::Write(pin(5), int_type(RISING)),
        Op::Nop(5),
        Op::Read(STATUS),
    ];
    assert_eq!(reads(&ops, &[], &[(5, true, 288)]), [1 << 5]);
    assert_eq!(reads(&ops, &[], &[(5, true, 289)]), [0]);
}

#[test]
fn a_level_before_the_type_is_set_is_no_edge() {
    let ops = [Op::Write(pin(5), int_type(RISING)), Op::Read(STATUS)];
    assert_eq!(reads(&ops, &[(5, true)], &[]), [0]);
    assert_eq!(reads(&ops, &[], &[(5, true, 10)]), [0]);
}

#[test]
fn a_pin_without_fun_ie_raises_nothing() {
    // GPIO0 reads nothing after reset (IE 0).
    let ops = [
        Op::Write(pin(0), int_type(ANY)),
        Op::Nop(5),
        Op::Read(STATUS),
    ];
    assert_eq!(reads(&ops, &[], &[(0, true, 200)]), [0]);
}

#[test]
fn a_level_type_holds_status_while_its_level_holds() {
    // High-level type on GPIO5, high from 200 to 800.
    let ops = [
        Op::Write(pin(5), int_type(HIGH)),
        Op::Nop(5),
        Op::Read(STATUS),
        Op::Read(STATUS_NEXT),
        Op::Write(STATUS_W1TC, 1 << 5),
        Op::Read(STATUS),
        Op::Nop(20),
        Op::Write(STATUS_W1TC, 1 << 5),
        Op::Read(STATUS),
        Op::Read(STATUS_NEXT),
    ];
    assert_eq!(
        reads(&ops, &[], &[(5, true, 200), (5, false, 800)]),
        [1 << 5, 1 << 5, 1 << 5, 0, 0],
        "W1TC does not clear it while the level holds"
    );
    // A low-level type is set at once while the pin is low.
    let ops = [Op::Write(pin(5), int_type(LOW)), Op::Read(STATUS)];
    assert_eq!(reads(&ops, &[], &[]), [1 << 5]);
}

#[test]
fn status_is_set_whatever_int_ena_and_pcpu_int_is_it_gated_by_bit_13() {
    let ops = [
        Op::Write(pin(5), int_type(RISING)),
        Op::Write(pin(6), int_type(RISING) | INT_CPU),
        Op::Write(STATUS_W1TS, 1 << 3),
        Op::Nop(5),
        Op::Read(STATUS),
        Op::Read(PCPU_INT),
    ];
    assert_eq!(
        reads(&ops, &[], &[(5, true, 400), (6, true, 400)]),
        [1 << 6 | 1 << 5 | 1 << 3, 1 << 6]
    );
}

/// Source 16 to CPU interrupt 1 at priority 1, GPIO5 rising with INT_ENA's CPU bit,
/// then `nops` no-ops (and 100 more), on a bare chip with interrupts enabled; the pin
/// rises at `at`.
fn interrupting(nops: u32, at: Ticks, sync: u32) -> (Esp32c3, Ticks) {
    let ops = [
        Op::Write(map(GPIO_SOURCE), 1),
        Op::Write(pri(1), 1),
        Op::Write(CPU_INT_ENABLE, 1 << 1),
        Op::Write(pin(5), int_type(RISING) | INT_CPU | sync),
        Op::Nop(nops + 100),
    ];
    let (code, _, _) = ops_code(&ops, End::Spin);
    let mut chip = chip(&code, Boot::Bare);
    chip.hart_mut().set_csr(csr::MSTATUS, 1 << 3);
    chip.set_input(5, true, at);
    (chip, 4 * WRITE)
}

/// Steps to the first interrupt: its number and the step's start.
fn first_interrupt(chip: &mut Esp32c3) -> (u32, Ticks) {
    for _ in 0..10_000 {
        let at = chip.now();
        if let StepKind::Interrupt(n) = step(chip).kind {
            return (n, at);
        }
    }
    panic!("no interrupt");
}

#[test]
fn a_pin_interrupt_is_taken_4_cycles_after_its_edge() {
    // The edge on a cycle boundary after the setup (4 writes, 480).
    let (mut chip, setup) = interrupting(20, 600, 0);
    assert!(setup <= 600);
    assert_eq!(first_interrupt(&mut chip), (1, 600 + 4 * CYCLE));
    // Between boundaries: the edge is seen where it is, the 4 cycles counted from it,
    // and the interrupt taken at the first step that starts after.
    let (mut chip, _) = interrupting(20, 610, 0);
    assert_eq!(first_interrupt(&mut chip), (1, 624 + 4 * CYCLE));
}

#[test]
fn a_synchronized_input_interrupts_from_its_latched_edge() {
    // SYNC1 on rising APB edges (every 24 ticks): a rise at 601 is latched at the edge
    // at 624, the first whose tick before sees it.
    let (mut chip, _) = interrupting(20, 601, sync1(2));
    assert_eq!(first_interrupt(&mut chip), (1, 624 + 4 * CYCLE));
}

#[test]
fn a_pin_wakes_the_core_from_wfi() {
    let ops = [
        Op::Write(map(GPIO_SOURCE), 1),
        Op::Write(pri(1), 1),
        Op::Write(CPU_INT_ENABLE, 1 << 1),
        Op::Write(pin(5), int_type(FALLING) | INT_CPU),
    ];
    let (code, _, _) = ops_code(&ops, End::Wfi);
    let mut chip = chip(&code, Boot::Bare);
    chip.hart_mut().set_csr(csr::MSTATUS, 1 << 3);
    chip.set_initial_input(5, true);
    chip.run(1_000).unwrap();
    assert!(chip.hart().waiting());
    assert_eq!(chip.next_step(), None, "nothing wakes it yet");
    // A fall given ahead of it: next_step names the wake-up, the edge + 4 cycles.
    chip.set_input(5, false, 5_000);
    assert_eq!(chip.next_step(), Some(5_000 + 4 * CYCLE));
    // The wait ends at the first cycle at or after 5 096, 5 112, where the interrupt is
    // taken.
    chip.run(5_097).unwrap();
    assert_eq!(chip.now(), 5_112);
    let at = chip.now();
    assert_eq!(step(&mut chip).kind, StepKind::Interrupt(1));
    assert_eq!(at, 5_112);
}

#[test]
fn a_copy_taken_before_an_edge_runs_the_same() {
    let (mut chip, _) = interrupting(200, 3_000, 0);
    chip.run(1_000).unwrap();
    let mut copy = chip.clone();
    let a = first_interrupt(&mut chip);
    let b = first_interrupt(&mut copy);
    assert_eq!(a, b);
}

#[test]
fn the_nmi_enable_is_warned_of() {
    let ops = [Op::Write(pin(5), int_type(RISING) | INT_NMI)];
    let mut chip = exec(&ops, Boot::Bare).chip;
    let w = warnings(&mut chip);
    assert!(
        w.iter()
            .any(|w| w.contains("GPIO5") && w.contains("non-maskable")),
        "{w:?}"
    );
}

#[test]
fn routing_source_16_is_no_longer_warned_of() {
    let ops = [
        Op::Write(map(GPIO_SOURCE), 1),
        Op::Write(pri(1), 1),
        Op::Write(CPU_INT_ENABLE, 1 << 1),
    ];
    let mut chip = exec(&ops, Boot::Bare).chip;
    let w = warnings(&mut chip);
    assert!(!w.iter().any(|w| w.contains("source 16")), "{w:?}");
}

#[test]
fn turning_fun_ie_on_while_the_pad_is_high_is_an_edge() {
    // GPIO0 has no input after reset; high all along. Its signal rises when FUN_IE is
    // set (SimF's assumption: the TRM does not say).
    let ops = [
        Op::Write(pin(0), int_type(RISING)),
        Op::Read(STATUS),
        Op::Write(mux(0), 1 << 12 | 2 << 10 | 1 << 9),
        Op::Read(STATUS),
    ];
    assert_eq!(reads(&ops, &[(0, true)], &[]), [0, 1]);
}

/// The first interrupt's start on a bare chip with source 16 enabled and pad `p` at `initial`
/// before the start, then at `inputs`, running `ops` and no-ops; `None` if none comes.
fn interrupted_at(ops: &[Op], p: usize, initial: bool, inputs: &[(bool, Ticks)]) -> Option<Ticks> {
    let mut all = vec![
        Op::Write(map(GPIO_SOURCE), 1),
        Op::Write(pri(1), 1),
        Op::Write(CPU_INT_ENABLE, 1 << 1),
    ];
    all.extend_from_slice(ops);
    all.push(Op::Nop(100));
    let (code, _, _) = ops_code(&all, End::Spin);
    let mut chip = chip(&code, Boot::Bare);
    chip.hart_mut().set_csr(csr::MSTATUS, 1 << 3);
    chip.set_initial_input(p, initial);
    for &(high, at) in inputs {
        chip.set_input(p, high, at);
    }
    while chip.now() < 3_000 {
        let at = chip.now();
        if let StepKind::Interrupt(1) = step(&mut chip).kind {
            return Some(at);
        }
    }
    None
}

#[test]
fn an_edge_an_io_mux_store_makes_is_at_the_stores_end() {
    // As every pad change (D4). GPIO0, high all along: its signal rises where the store
    // that sets FUN_IE ends, the fifth write's end, and falls where the sixth clears it.
    const IE: u32 = 1 << 12 | 2 << 10 | 1 << 9;
    const OFF: u32 = 1 << 12 | 2 << 10;
    const FILTER: u32 = 1 << 15;
    let on = [
        Op::Write(pin(0), int_type(RISING) | INT_CPU),
        Op::Write(mux(0), IE),
    ];
    assert_eq!(
        interrupted_at(&on, 0, true, &[]),
        Some(5 * WRITE + 4 * CYCLE)
    );
    let off = [
        Op::Write(mux(0), IE),
        Op::Write(pin(0), int_type(FALLING) | INT_CPU),
        Op::Write(mux(0), OFF),
    ];
    assert_eq!(
        interrupted_at(&off, 0, true, &[]),
        Some(6 * WRITE + 4 * CYCLE)
    );
    // GPIO5 rises at 690: the filter holds it back to 738 (2 APB_CLK cycles). Turned
    // off by the store that ends at 720, it lets the level through there.
    let filter = [
        Op::Write(mux(5), IE | FILTER),
        Op::Write(pin(5), int_type(RISING) | INT_CPU),
        Op::Write(mux(5), IE),
    ];
    assert_eq!(
        interrupted_at(&filter, 5, false, &[(true, 690)]),
        Some(6 * WRITE + 4 * CYCLE)
    );
}

#[test]
fn an_edge_during_an_io_mux_store_is_seen_with_the_input_as_it_was() {
    // GPIO5 rises at 588, inside the store (576 to 600) that clears FUN_IE: seen there.
    let ops = [
        Op::Write(pin(5), int_type(RISING) | INT_CPU),
        Op::Write(mux(5), 1 << 12 | 2 << 10),
    ];
    // The first instruction that starts 4 cycles after 588.
    assert_eq!(
        interrupted_at(&ops, 5, false, &[(true, 588)]),
        Some(5 * WRITE + 4 * CYCLE)
    );
    // Nothing after its end.
    assert_eq!(interrupted_at(&ops, 5, false, &[(true, 600)]), None);
}

#[test]
fn an_edge_long_before_the_type_is_set_is_none_in_batches_either() {
    // GPIO5 rises in the middle of 400 instructions that run as one batch.
    let ops = [
        Op::Nop(400),
        Op::Write(pin(5), int_type(RISING)),
        Op::Nop(50),
    ];
    let (code, _, _) = ops_code(&ops, End::Spin);
    for batches in [false, true] {
        let mut chip = chip(&code, Boot::Bare);
        chip.set_fast(batches);
        chip.set_initial_input(5, false);
        chip.set_input(5, true, 200 * 24);
        while chip.now() < 20_000 {
            chip.run(20_000).unwrap();
        }
        // The core reads the register.
        chip.poke(CODE, &asm::lw(7, 5, 0).to_le_bytes());
        chip.hart_mut().set_pc(CODE);
        chip.hart_mut().set_x(5, STATUS);
        chip.step().unwrap();
        assert_eq!(chip.hart().x(7), 0, "batches {batches}");
    }
}
