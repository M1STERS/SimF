//! The cycles each step reports. The ESP32-C3 TRM gives no instruction timing, so the
//! core takes a table of penalties from whoever configures it; by default every
//! instruction takes one cycle.

mod common;

use common::asm::*;
use common::{Prog, li, machine, machine_with};
use simf_riscv::{Config, StepKind, Timing};

fn cycles(config: Config, words: &[u32]) -> Vec<u32> {
    let (mut h, mut bus) = machine_with(config, &Prog::new().all(words));
    (0..words.len())
        .map(|_| h.step(&mut bus).unwrap().cycles)
        .collect()
}

#[test]
fn by_default_every_instruction_takes_one_cycle() {
    let mut words = li(5, 0x100).to_vec();
    words.extend([
        lw(6, 5, 0),
        add(7, 6, 6),
        mul(8, 7, 7),
        div(9, 8, 7),
        beq(0, 0, 4),
        jal(0, 4),
    ]);
    assert_eq!(cycles(Config::default(), &words), vec![1; words.len()]);
}

fn penalties() -> Config {
    Config {
        timing: Timing {
            instruction: 1,
            taken_branch: 2,
            jump: 3,
            load_use: 1,
            mul: 4,
            div: 30,
            trap: 5,
        },
        ..Config::default()
    }
}

#[test]
fn configured_penalties_are_added() {
    let mut words = li(5, 0x100).to_vec();
    words.extend([
        lw(6, 5, 0),
        add(7, 6, 0), // uses the loaded x6 at once: load-use
        lw(6, 5, 0),
        add(7, 5, 0), // does not use it
        mul(8, 7, 7),
        mulhu(8, 7, 7),
        div(9, 8, 7),
        remu(9, 8, 7),
        beq(0, 5, 8), // not taken
        beq(0, 0, 4), // taken
        jal(0, 4),
    ]);
    let got = cycles(penalties(), &words);
    assert_eq!(got, vec![1, 1, 1, 2, 1, 1, 5, 5, 31, 31, 1, 3, 4]);
}

#[test]
fn a_load_into_x0_has_no_load_use_penalty() {
    let mut words = li(5, 0x100).to_vec();
    words.extend([lw(0, 5, 0), add(7, 0, 0)]);
    assert_eq!(cycles(penalties(), &words), vec![1, 1, 1, 1]);
}

#[test]
fn traps_take_the_trap_cycles_and_jalr_counts_as_a_jump() {
    let words = [jalr(0, 0, 8), NOP, ECALL];
    let (mut h, mut bus) = machine_with(penalties(), &Prog::new().all(&words));
    let jalr_step = h.step(&mut bus).unwrap();
    assert_eq!(jalr_step.cycles, 4);
    let ecall = h.step(&mut bus).unwrap();
    assert!(matches!(ecall.kind, StepKind::Exception(_)));
    assert_eq!(ecall.cycles, 5);
    // An interrupt too.
    let (mut h, mut bus) = machine_with(penalties(), &Prog::new().i(NOP));
    h.set_csr(simf_riscv::csr::MSTATUS, simf_riscv::csr::STATUS_MIE);
    bus.interrupt = Some(1);
    let step = h.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Interrupt(1));
    assert_eq!(step.cycles, 5);
}

#[test]
fn steps_report_their_class_for_performance_counters() {
    let mut words = li(5, 0x100).to_vec();
    words.extend([
        lw(6, 5, 0),
        sw(6, 5, 0),
        beq(0, 5, 8),
        beq(0, 0, 4),
        jal(0, 4),
    ]);
    let prog = Prog::new().all(&words).c(c_nop());
    let (mut h, mut bus) = machine(&prog);
    let classes: Vec<_> = (0..words.len() + 1)
        .map(|_| h.step(&mut bus).unwrap().class)
        .collect();
    let c = |k: usize| classes[k + 2];
    assert!(c(0).load && !c(0).store);
    assert!(c(1).store && !c(1).load);
    assert!(c(2).branch && !c(2).taken);
    assert!(c(3).branch && c(3).taken);
    assert!(c(4).jump && !c(4).branch);
    assert!(c(5).compressed);
    assert!(!c(4).compressed);
}
