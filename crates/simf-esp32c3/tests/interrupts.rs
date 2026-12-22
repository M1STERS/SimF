//! The interrupt matrix and the CPU's interrupt controller (TRM v1.4 chapter 8, §1.5):
//! 62 sources mapped to CPU interrupts 1–31, each enabled, level or edge, with a
//! priority 1–15; an interrupt is taken when its priority is not 0 and at least THRESH,
//! the highest priority first and then the lowest ID, 4 cycles after it became
//! deliverable (§1.5.3.1). SYSTEM's FROM_CPU_INTR0–3 registers (sources 50–53) drive the
//! sources here: a source is high while its register's bit 0 is set (§16.3.3).

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::Ticks;
use simf_riscv::{StepKind, csr};

const INTMTX: u32 = 0x600C_2000;
const ENABLE: u32 = INTMTX + 0x104;
const TYPE: u32 = INTMTX + 0x108;
const CLEAR: u32 = INTMTX + 0x10C;
const EIP_STATUS: u32 = INTMTX + 0x110;
const THRESH: u32 = INTMTX + 0x194;
const STATUS_1: u32 = INTMTX + 0xFC;

/// Source `s`'s map register (offset 4·s, Table 8.3-1 / §8.4).
fn map(s: u32) -> u32 {
    INTMTX + 4 * s
}

/// CPU interrupt `n`'s priority register: 0x114 + 4n (the register summary and the PAC;
/// Register 8.59's heading, 0x118 + 4n, collides with THRESH).
fn pri(n: u32) -> u32 {
    INTMTX + 0x114 + 4 * n
}

/// SYSTEM_CPU_INTR_FROM_CPU_k_REG (Registers 16.13–16.16), source 50 + k.
fn from_cpu(k: u32) -> u32 {
    0x600C_0028 + 4 * k
}
const FROM_CPU_SOURCE: u32 = 50;

/// 20 MHz from reset: 24 ticks a cycle.
const CYCLE: Ticks = 24;

/// Code for register writes, then `nops` no-ops.
fn program(writes: &[(u32, u32)], nops: usize) -> Vec<u32> {
    let mut code = Vec::new();
    for &(a, v) in writes {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(asm::sw(6, 5, 0));
    }
    // 100 more than asked, so that no test runs off the end of its code.
    code.extend((0..nops + 100).map(|_| asm::addi(0, 0, 0)));
    code
}

/// A bare chip running `code` with mstatus.MIE set.
fn enabled(code: &[u32]) -> Esp32c3 {
    let mut c = chip(code, Boot::Bare);
    c.hart_mut().set_csr(csr::MSTATUS, 1 << 3);
    c
}

/// Steps until an interrupt is taken (or `max` steps): its ID, the step's start time,
/// and the instructions retired before it.
fn until_interrupt(chip: &mut Esp32c3, max: usize) -> Option<(u32, Ticks, usize)> {
    let mut retired = 0;
    for _ in 0..max {
        let at = chip.now();
        match step(chip).kind {
            StepKind::Interrupt(n) => return Some((n, at, retired)),
            StepKind::Retired => retired += 1,
            other => panic!("{other:?} at 0x{:x}", chip.hart().pc()),
        }
    }
    None
}

/// Source 50 (FROM_CPU 0) to CPU interrupt `n` at priority `p`, enabled, raised.
fn raise_on(n: u32, p: u32) -> Vec<(u32, u32)> {
    vec![
        (map(FROM_CPU_SOURCE), n),
        (pri(n), p),
        (ENABLE, 1 << n),
        (from_cpu(0), 1),
    ]
}

#[test]
fn a_mapped_enabled_source_enters_at_mtvec_plus_4_times_its_id() {
    let mut c = enabled(&program(&raise_on(5, 3), 20));
    let (n, _, _) = until_interrupt(&mut c, 100).expect("taken");
    assert_eq!(n, 5);
    assert_eq!(c.hart().pc(), HANDLER + 4 * 5);
    assert_eq!(c.hart().csr(csr::MCAUSE).unwrap(), 0x8000_0005);
    assert_eq!(
        c.hart().csr(csr::MSTATUS).unwrap() & (1 << 3),
        0,
        "MIE cleared"
    );
}

#[test]
fn priority_zero_never_interrupts_even_at_threshold_zero() {
    let mut c = enabled(&program(&raise_on(5, 0), 40));
    assert_eq!(until_interrupt(&mut c, 70), None);
}

#[test]
fn a_priority_below_the_threshold_is_masked_and_one_equal_to_it_is_taken() {
    let mut writes = vec![(THRESH, 4)];
    writes.extend(raise_on(5, 3));
    let mut c = enabled(&program(&writes, 30));
    assert_eq!(until_interrupt(&mut c, 70), None, "3 < 4");

    let mut writes = vec![(THRESH, 3)];
    writes.extend(raise_on(5, 3));
    let mut c = enabled(&program(&writes, 30));
    assert_eq!(until_interrupt(&mut c, 70).map(|t| t.0), Some(5), "3 = 3");
}

#[test]
fn lowering_the_threshold_releases_a_masked_interrupt() {
    let mut writes = vec![(THRESH, 9)];
    writes.extend(raise_on(7, 2));
    writes.push((THRESH, 2));
    let mut c = enabled(&program(&writes, 30));
    let (n, at, _) = until_interrupt(&mut c, 100).expect("taken");
    assert_eq!(n, 7);
    // Each write is 5 instructions (li, li, sw): taken 4 cycles after the last `sw`,
    // the one that lowered the threshold.
    let last_sw = 5 * writes.len() as Ticks - 1;
    assert_eq!(at, (last_sw + 4) * CYCLE);
}

#[test]
fn of_two_at_one_priority_the_lower_id_goes_first() {
    let writes = vec![
        (map(FROM_CPU_SOURCE), 9),
        (map(FROM_CPU_SOURCE + 1), 4),
        (pri(9), 6),
        (pri(4), 6),
        (from_cpu(0), 1),
        (from_cpu(1), 1),
        // Both become deliverable at this store.
        (ENABLE, 1 << 9 | 1 << 4),
    ];
    let mut c = enabled(&program(&writes, 20));
    assert_eq!(until_interrupt(&mut c, 100).map(|t| t.0), Some(4));
}

#[test]
fn the_higher_priority_goes_first_whatever_the_ids() {
    let writes = vec![
        (map(FROM_CPU_SOURCE), 3),
        (map(FROM_CPU_SOURCE + 1), 12),
        (pri(3), 2),
        (pri(12), 9),
        (from_cpu(0), 1),
        (from_cpu(1), 1),
        // Both become deliverable at this store.
        (ENABLE, 1 << 3 | 1 << 12),
    ];
    let mut c = enabled(&program(&writes, 20));
    assert_eq!(until_interrupt(&mut c, 100).map(|t| t.0), Some(12));
}

#[test]
fn an_interrupt_is_taken_4_cycles_after_it_became_deliverable() {
    // The FROM_CPU write is the last `sw`: it makes the interrupt deliverable at its own
    // start; the core takes it at the first boundary 4 cycles later (§1.5.3.1), after
    // the `sw` and 3 more one-cycle instructions.
    let writes = raise_on(5, 3);
    let code = program(&writes, 20);
    let sw_index = 5 * writes.len() - 1;
    let mut c = enabled(&code);
    let (n, at, retired) = until_interrupt(&mut c, 100).expect("taken");
    assert_eq!(n, 5);
    let sw_at = sw_index as Ticks * CYCLE;
    assert_eq!(at, sw_at + 4 * CYCLE);
    assert_eq!(retired, sw_index + 1 + 3);
}

#[test]
fn a_disabled_interrupt_is_not_taken() {
    let writes = vec![(map(FROM_CPU_SOURCE), 5), (pri(5), 3), (from_cpu(0), 1)];
    let mut c = enabled(&program(&writes, 30));
    assert_eq!(until_interrupt(&mut c, 70), None);
}

#[test]
fn map_zero_disconnects_a_source() {
    let mut writes = raise_on(5, 3);
    writes.insert(3, (map(FROM_CPU_SOURCE), 0));
    let mut c = enabled(&program(&writes, 30));
    assert_eq!(until_interrupt(&mut c, 80), None);
}

#[test]
fn without_mie_machine_mode_is_not_interrupted() {
    let mut c = chip(&program(&raise_on(5, 3), 30), Boot::Bare);
    assert_eq!(until_interrupt(&mut c, 60), None);
}

#[test]
fn a_level_interrupt_ends_when_its_source_is_cleared() {
    let r = exec_ops(
        &raise_on(5, 3),
        &[
            Op::Read(EIP_STATUS),
            Op::Write(from_cpu(0), 0),
            Op::Read(EIP_STATUS),
        ],
    );
    assert_eq!(r[0] & (1 << 5), 1 << 5, "pending while the source is high");
    assert_eq!(r[1] & (1 << 5), 0, "level: pending follows the source");
}

#[test]
fn an_edge_interrupt_stays_pending_until_clear_is_toggled() {
    let mut writes = vec![(TYPE, 1 << 5)];
    writes.extend(raise_on(5, 3));
    writes.push((from_cpu(0), 0));
    let pending = exec_ops(
        &writes,
        &[
            Op::Read(EIP_STATUS),
            Op::Write(CLEAR, 1 << 5),
            Op::Read(EIP_STATUS),
            Op::Write(CLEAR, 0),
            Op::Read(EIP_STATUS),
        ],
    );
    assert_eq!(pending[0] & (1 << 5), 1 << 5, "latched on the rising edge");
    assert_eq!(pending[1] & (1 << 5), 0, "cleared by CLEAR");
    assert_eq!(pending[2] & (1 << 5), 0, "and stays clear");
}

#[test]
fn while_clear_is_held_an_edge_is_not_latched() {
    let mut writes = vec![(TYPE, 1 << 5), (CLEAR, 1 << 5)];
    writes.extend(raise_on(5, 3));
    let pending = exec_ops(
        &writes,
        &[
            Op::Read(EIP_STATUS),
            Op::Write(CLEAR, 0),
            Op::Read(EIP_STATUS),
        ],
    );
    assert_eq!(pending[0] & (1 << 5), 0);
    assert_eq!(
        pending[1] & (1 << 5),
        0,
        "the edge came while CLEAR was held"
    );
}

#[test]
fn eip_status_shows_only_unmasked_pending_interrupts() {
    let mut writes = vec![(THRESH, 5)];
    writes.extend(raise_on(5, 3));
    writes.extend([
        (map(FROM_CPU_SOURCE + 1), 6),
        (pri(6), 7),
        (ENABLE, 1 << 5 | 1 << 6),
    ]);
    writes.push((from_cpu(1), 1));
    let r = exec_ops(&writes, &[Op::Read(EIP_STATUS)]);
    assert_eq!(r[0], 1 << 6);
}

#[test]
fn intr_status_shows_the_sources_by_number() {
    let r = exec_ops(
        &[(from_cpu(0), 1), (from_cpu(3), 1)],
        &[
            Op::Read(STATUS_1),
            Op::Write(from_cpu(0), 0),
            Op::Read(STATUS_1),
        ],
    );
    assert_eq!(r[0], 1 << (50 - 32) | 1 << (53 - 32));
    assert_eq!(r[1], 1 << (53 - 32));
}

#[test]
fn from_cpu_registers_read_back_bit_0_only() {
    let r = exec_ops(&[(from_cpu(2), 0xFFFF_FFFF)], &[Op::Read(from_cpu(2))]);
    assert_eq!(r[0], 1);
}

#[test]
fn wfi_wakes_for_a_deliverable_interrupt_even_with_mie_clear() {
    let mut code = program(&raise_on(5, 3), 0);
    code.push(asm::WFI);
    code.extend(program(&[], 4));
    let mut c = chip(&code, Boot::Bare);
    let mut kinds = Vec::new();
    for _ in 0..code.len() - 50 {
        kinds.push(step(&mut c).kind);
    }
    // Woken at once (the interrupt is already deliverable), not taken (MIE clear).
    assert!(kinds.iter().all(|k| *k == StepKind::Retired), "{kinds:?}");
}

#[test]
fn wfi_keeps_waiting_while_the_interrupt_is_masked() {
    let mut writes = vec![(THRESH, 8)];
    writes.extend(raise_on(5, 3));
    let mut code = program(&writes, 0);
    code.push(asm::WFI);
    let mut c = chip(&code, Boot::Bare);
    for _ in 0..code.len() {
        step(&mut c);
    }
    assert_eq!(step(&mut c).kind, StepKind::Waiting);
    assert_eq!(simf_mcu::Mcu::next_step(&c), None, "nothing will wake it");
}

#[test]
fn mapping_a_source_simf_does_not_drive_is_warned_once() {
    // TWAI_INTR, source 25 (Table 8.3-1), to an enabled CPU interrupt (the TWAI is not
    // on SimF's roadmap).
    let writes = vec![(map(25), 3), (pri(3), 1), (ENABLE, 1 << 3), (map(25), 3)];
    let mut c = chip(&program(&writes, 2), Boot::Bare);
    retire(&mut c, 5 * writes.len() + 2);
    let w = warnings(&mut c);
    assert_eq!(
        w.iter().filter(|w| w.contains("TWAI_INTR")).count(),
        1,
        "{w:?}"
    );
    assert!(
        w.iter()
            .any(|w| w.contains("interrupt source 25") && w.contains("never")),
        "{w:?}"
    );
}

/// Runs `writes`, then `ops`, with MIE clear, and gives the values the `Read`s got.
fn exec_ops(writes: &[(u32, u32)], ops: &[Op]) -> Vec<u32> {
    let mut all: Vec<Op> = writes.iter().map(|&(a, v)| Op::Write(a, v)).collect();
    all.extend_from_slice(ops);
    exec(&all, Boot::Bare)
        .reads
        .into_iter()
        .map(|(_, v)| v)
        .collect()
}
