//! The ESP32-C3's own CSRs (TRM v1.4 §1.4, Registers 1.12–1.17): the performance
//! counter (mpcer, mpcmr, mpccr) and the CPU GPIO registers.

mod common;

use common::asm::*;
use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::Mcu;
use simf_riscv::{Exception, StepKind};

const MPCER: u32 = 0x7E0;
const MPCMR: u32 = 0x7E1;
const MPCCR: u32 = 0x7E2;
/// Where the same three answer in user mode too: the TRM does not list them; the ROM and
/// esp-hal 1.2.3 (`src/rng/ll.rs`) read the count at 0x802.
const USER_MPCER: u32 = 0x800;
const USER_MPCMR: u32 = 0x801;
const USER_MPCCR: u32 = 0x802;
const GPIO_OEN: u32 = 0x803;
const GPIO_IN: u32 = 0x804;
const GPIO_OUT: u32 = 0x805;

// mpcer's events (Register 1.12).
const CYCLE: u32 = 1 << 0;
const INST: u32 = 1 << 1;
const LD_HAZARD: u32 = 1 << 2;
const JMP_HAZARD: u32 = 1 << 3;
const IDLE: u32 = 1 << 4;
const LOAD: u32 = 1 << 5;
const STORE: u32 = 1 << 6;
const JMP_UNCOND: u32 = 1 << 7;
const BRANCH: u32 = 1 << 8;
const BRANCH_TAKEN: u32 = 1 << 9;
const INST_COMP: u32 = 1 << 10;

/// `csrrs rd, csr, x0`: reads without writing.
fn read(rd: u32, csr: u32) -> u32 {
    csrrs(rd, csr, 0)
}

/// Selects `events`, clears the count, then runs `body`, then reads the count into x31.
/// Returns the count.
fn count(events: u32, body: &[u32]) -> u32 {
    let mut code = li(8, DATA).to_vec();
    code.extend(li(5, events));
    code.push(csrrw(0, MPCER, 5));
    code.push(csrrw(0, MPCCR, 0));
    code.extend_from_slice(body);
    code.push(read(31, MPCCR));
    let mut chip = chip(&code, Boot::Bare);
    // To the end: a word may hold two compressed instructions.
    let end = CODE + 4 * code.len() as u32;
    while chip.hart().pc() != end {
        assert_eq!(step(&mut chip).kind, StepKind::Retired);
    }
    chip.hart().x(31)
}

#[test]
fn the_counter_and_gpio_csrs_start_as_the_trm_says() {
    let code = [
        read(10, MPCER),
        read(11, MPCMR),
        read(12, MPCCR),
        read(13, GPIO_OEN),
        read(14, GPIO_IN),
        read(15, GPIO_OUT),
    ];
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len());
    let x = |r| chip.hart().x(r);
    // mpcmr resets to COUNT_EN | COUNT_SAT; the rest to 0.
    assert_eq!(
        [x(10), x(11), x(12), x(13), x(14), x(15)],
        [0, 3, 0, 0, 0, 0]
    );
}

#[test]
fn only_the_defined_bits_are_written() {
    let code = [
        addi(5, 0, -1),
        csrrw(0, MPCER, 5),
        csrrw(0, MPCMR, 5),
        csrrw(0, GPIO_OEN, 5),
        csrrw(0, GPIO_OUT, 5),
        read(10, MPCER),
        read(11, MPCMR),
        read(13, GPIO_OEN),
        read(15, GPIO_OUT),
        // mpccr holds all 32 bits.
        csrrw(0, MPCCR, 5),
        read(12, MPCCR),
    ];
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len());
    let x = |r| chip.hart().x(r);
    assert_eq!([x(10), x(11), x(13), x(15)], [0x7ff, 3, 0xff, 0xff]);
    assert_eq!(x(12), 0xffff_ffff);
}

#[test]
fn writing_the_read_only_gpio_input_is_an_illegal_instruction() {
    // TRM v1.4 §1.4: a write to a read-only CSR raises an illegal instruction exception.
    let code = [read(5, GPIO_IN), csrrw(0, GPIO_IN, 5)];
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, 1);
    assert_eq!(
        step(&mut chip).kind,
        StepKind::Exception(Exception::Illegal {
            bits: csrrw(0, GPIO_IN, 5)
        })
    );
}

#[test]
fn inst_counts_instructions_from_after_the_write_that_cleared_it() {
    // The csrrw that writes mpccr does not count; the read sees the count before it.
    assert_eq!(count(INST, &[addi(6, 6, 1); 5]), 5);
    assert_eq!(count(INST, &[]), 0);
}

#[test]
fn several_events_in_one_cycle_count_once() {
    // A load is an instruction, a load and a cycle: one cycle, one count.
    assert_eq!(count(CYCLE | INST | LOAD, &[lw(6, 8, 0)]), 1);
}

#[test]
fn each_instruction_event_counts_its_own_kind() {
    let body = [
        lw(6, 8, 0),
        sw(6, 8, 4),
        beq(0, 0, 4),                            // taken, to the next instruction
        bne(0, 0, 4),                            // not taken
        jal(0, 4),                               // to the next instruction
        c_nop() as u32 | (c_nop() as u32) << 16, // two compressed instructions
        lw(7, 8, 8),
    ];
    assert_eq!(count(LOAD, &body), 2);
    assert_eq!(count(STORE, &body), 1);
    assert_eq!(count(BRANCH, &body), 2);
    assert_eq!(count(BRANCH_TAKEN, &body), 1);
    assert_eq!(count(JMP_UNCOND, &body), 1);
    assert_eq!(count(INST_COMP, &body), 2);
    assert_eq!(count(INST, &body), 8);
    assert_eq!(count(CYCLE, &body), 8);
}

#[test]
fn cycle_counts_every_cycle_of_a_long_step_and_inst_counts_it_once() {
    // memset(_, _, 0) in the ROM: one step of 8 cycles, counted as one instruction.
    let mut body = vec![addi(12, 0, 0)];
    body.extend(li(5, 0x4000_0354));
    body.push(jalr(1, 5, 0));
    assert_eq!(count(CYCLE, &body), 4 + 8);
    assert_eq!(count(INST, &body), 5);
}

#[test]
fn hazards_never_count_while_they_cost_nothing() {
    // A load whose result the next instruction uses, a taken branch: no penalty cycles
    // (the TRM gives none), so no hazard.
    let body = [lw(6, 8, 0), addi(7, 6, 1), beq(0, 0, 4), jal(0, 4)];
    assert_eq!(count(LD_HAZARD | JMP_HAZARD, &body), 0);
}

#[test]
fn cycle_counts_a_trap_but_inst_does_not() {
    // An illegal instruction (all zeros) traps to the handler; the handler reads the
    // count. Trap: 1 cycle, no instruction retired.
    for (events, expect) in [(CYCLE, 1), (INST, 0)] {
        let mut code = li(5, events).to_vec();
        code.push(csrrw(0, MPCER, 5));
        code.push(csrrw(0, MPCCR, 0));
        code.push(0);
        let mut chip = chip(&code, Boot::Bare);
        retire(&mut chip, code.len() - 1);
        assert!(matches!(step(&mut chip).kind, StepKind::Exception(_)));
        // The handler: write the read as the next instruction at the handler's
        // address.
        chip.poke(HANDLER, &read(31, MPCCR).to_le_bytes());
        retire(&mut chip, 1);
        assert_eq!(chip.hart().x(31), expect, "events {events:#x}");
    }
}

/// Selects `events`, clears the count, waits in WFI for 100 cycles of the 20 MHz clock,
/// then reads the count.
fn count_around_a_wait(events: u32) -> u32 {
    let mut code = li(5, events).to_vec();
    code.push(csrrw(0, MPCER, 5));
    code.push(csrrw(0, MPCCR, 0));
    code.push(WFI);
    code.push(read(31, MPCCR));
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len() - 1);
    assert!(chip.hart().waiting());
    let until = chip.now() + 100 * chip.cycle_ticks();
    chip.run(until).unwrap();
    assert_eq!(chip.now(), until);
    // No interrupt is enabled, so nothing wakes it: move on by hand.
    let next = chip.hart().pc();
    chip.hart_mut().set_pc(next);
    retire(&mut chip, 1);
    chip.hart().x(31)
}

#[test]
fn idle_counts_the_cycles_waiting_in_wfi_and_cycle_does_not() {
    // The WFI instruction itself is a cycle and an instruction, not idle.
    assert_eq!(count_around_a_wait(IDLE), 100);
    assert_eq!(count_around_a_wait(CYCLE), 1);
    assert_eq!(count_around_a_wait(CYCLE | IDLE), 101);
}

#[test]
fn the_counter_stops_when_disabled() {
    let mut body = vec![csrrwi(0, MPCMR, 2)]; // COUNT_EN off
    body.extend([addi(6, 6, 1); 4]);
    body.push(csrrwi(0, MPCMR, 3)); // on again
    body.extend([addi(6, 6, 1); 2]);
    // The two mpcmr writes do not count (they write the counter's CSRs).
    assert_eq!(count(INST, &body), 2);
}

#[test]
fn the_counter_halts_or_wraps_at_its_maximum() {
    // Start 2 below the maximum and run 4 instructions.
    for (mode, expect) in [(3, 0xffff_ffff), (1, 1)] {
        let mut code = li(5, INST).to_vec();
        code.push(csrrw(0, MPCER, 5));
        code.push(csrrwi(0, MPCMR, mode));
        code.push(addi(6, 0, -3));
        code.push(csrrw(0, MPCCR, 6));
        code.extend([addi(7, 7, 1); 4]);
        code.push(read(31, MPCCR));
        let mut chip = chip(&code, Boot::Bare);
        retire(&mut chip, code.len());
        assert_eq!(chip.hart().x(31), expect, "mpcmr {mode}");
    }
}

/// A chip whose program drops to user mode, with everything allowed there, and reads
/// `csr` into x6: four instructions, then the read.
fn reads_in_user_mode(csr: u32) -> Esp32c3 {
    let mut code = li(5, CODE + 4 * 5).to_vec();
    code.push(csrrw(0, simf_riscv::csr::MEPC as u32, 5));
    code.push(MRET); // MPP = 0
    code.push(0); // skipped: mepc points past it
    code.push(read(6, csr));
    let mut chip = chip(&code, Boot::Bare);
    // One PMP entry over everything, so that user mode may run code.
    chip.hart_mut().set_csr(simf_riscv::csr::PMPADDR0, u32::MAX);
    chip.hart_mut().set_csr(simf_riscv::csr::PMPCFG0, 0x1f);
    retire(&mut chip, 4);
    chip
}

#[test]
fn user_mode_reads_the_count_at_its_own_address_only() {
    // 0x7E0–0x7E2 are machine-level CSRs (bits 9:8 = 11), 0x800–0x802 user-level ones.
    assert_eq!(
        step(&mut reads_in_user_mode(MPCCR)).kind,
        StepKind::Exception(Exception::Illegal {
            bits: read(6, MPCCR)
        })
    );
    let mut chip = reads_in_user_mode(USER_MPCCR);
    assert_eq!(step(&mut chip).kind, StepKind::Retired);
}

#[test]
fn after_the_bootloader_the_counter_counts_cycles_and_wraps() {
    // The ROM's reset code writes 1 (CYCLE) to 0x800 and 1 (COUNT_EN without COUNT_SAT)
    // to 0x801 before any program (Espressif's ROM ELF for the chip's revision 3, the
    // instructions after its reset vector).
    let code = [
        read(10, MPCER),
        read(11, MPCMR),
        read(12, MPCCR),
        NOP,
        NOP,
        read(13, MPCCR),
    ];
    let mut chip = chip(&code, Boot::Bootloader);
    retire(&mut chip, code.len());
    let x = |r| chip.hart().x(r);
    assert_eq!([x(10), x(11)], [1, 1]);
    // From one read to the next: three instructions of one cycle.
    assert_eq!(x(13) - x(12), 3);
}

#[test]
fn a_reset_starts_the_counter_again_as_the_boot_does() {
    // RTC_CNTL_OPTIONS0 (Register 9.1), its reset value with SW_PROCPU_RST, bit 5.
    let mut code = vec![
        read(10, MPCER),
        read(11, MPCMR),
        csrrwi(0, MPCER, 2),
        csrrwi(0, MPCMR, 2),
    ];
    code.extend(li(5, 0x6000_8000));
    code.extend(li(6, 0x1C00_A020));
    code.push(sw(6, 5, 0));
    for (boot, start) in [(Boot::Bootloader, [1, 1]), (Boot::Bare, [0, 3])] {
        let mut chip = chip(&code, boot);
        retire(&mut chip, code.len());
        chip.hart_mut().set_x(10, 99);
        chip.hart_mut().set_x(11, 99);
        // From the entry again, over the two reads.
        let again = (0..10).any(|_| {
            step(&mut chip);
            chip.hart().pc() == CODE + 8
        });
        assert!(again, "{boot:?}: no reset");
        assert_eq!([chip.hart().x(10), chip.hart().x(11)], start, "{boot:?}");
    }
}

#[test]
fn the_user_copies_are_the_same_three_registers() {
    let code = [
        csrrwi(0, USER_MPCER, 2),
        csrrwi(0, USER_MPCMR, 1),
        csrrwi(0, USER_MPCCR, 20),
        read(10, MPCER),
        read(11, MPCMR),
        read(12, MPCCR),
        read(13, USER_MPCER),
        read(14, USER_MPCMR),
        read(15, USER_MPCCR),
    ];
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len());
    let x = |r| chip.hart().x(r);
    assert_eq!([x(10), x(11), x(13), x(14)], [2, 1, 2, 1]);
    // INST: the write does not count, each instruction after it does.
    assert_eq!([x(12), x(15)], [22, 25]);
}
