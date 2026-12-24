//! The chip's resets (TRM v1.4 §6.1, Table 6.1-1; the 10c2 plan's G9 and Q2): one path
//! for every cause. A CPU reset restarts the core only; a core reset every digital part
//! but RTC_CNTL; a system reset RTC_CNTL too. The memory keeps what it held, the
//! program's segments are loaded again, the cause goes into RESET_STATE and the ROM's
//! `rtc_get_reset_reason`, and after the bootloader its state is applied again.
//!
//! The programs here log at each start: they count their starts in SRAM1 that no segment
//! loads (kept across resets) and record what they read, then, until a number of starts,
//! start a reset.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, Esp32c3Error};
use simf_mcu::{Mcu, Ticks};
use simf_riscv::{StepKind, csr};

const RTC_CNTL: u32 = 0x6000_8000;
const OPTIONS0: u32 = RTC_CNTL;
const RESET_STATE: u32 = RTC_CNTL + 0x38;
const STORE0: u32 = RTC_CNTL + 0x50;
/// Registers SimF does not model (they keep what was written): RTC_CNTL's
/// RTC_CNTL_SLP_TIMER1_REG, LEDC's first, and eFuse's CONF, in RTC_CNTL's 4 KB.
const RTC_UNMODELED: u32 = RTC_CNTL + 0x08;
const LEDC_UNMODELED: u32 = 0x6001_9000;
const EFUSE_UNMODELED: u32 = 0x6000_89CC;
const RWDT_CONFIG0: u32 = RTC_CNTL + 0x90;
const RWDT_HOLD0: u32 = RTC_CNTL + 0x94;
const RWDT_WPROTECT: u32 = RTC_CNTL + 0xA8;
const TIMG0_WPROTECT: u32 = 0x6001_F064;
const TIMG1_INT_ENA: u32 = 0x6002_0070;
const SYSCLK_CONF: u32 = 0x600C_0058;
const UNIT0_OP: u32 = 0x6002_3004;
const UNIT0_VALUE_LO: u32 = 0x6002_3044;
const KEY: u32 = 0x50D8_3AA1;
const SW_SYS_RST: u32 = 1 << 31;
const SW_PROCPU_RST: u32 = 1 << 5;
const UPDATE: u32 = 1 << 30;
/// SOC_CLK_SEL 1 (PLL_CLK), PRE_DIV_CNT 1: the CPU at 80 MHz.
const PLL: u32 = 1 << 10 | 1;
/// The ROM's functions.
const RTC_GET_RESET_REASON: u32 = 0x4000_0018;
const SOFTWARE_RESET: u32 = 0x4000_0090;
const SOFTWARE_RESET_CPU: u32 = 0x4000_0094;
/// The ROM's print flag for USB-Serial-JTAG, which the bootloader leaves set.
const G_USB_PRINT: u32 = 0x3FCD_FFD0;

/// Where the log is: the starts, then 64 bytes a start.
const LOG: u32 = DATA;

/// An operation of a logging program.
#[derive(Debug, Clone, Copy)]
enum L {
    /// Reads a word into the log.
    Read(u32),
    /// Writes a word.
    Write(u32, u32),
    /// Calls a ROM function with a0; its result goes into the log.
    Call(u32, u32),
    Nop(u32),
}

fn code_of(ops: &[L], code: &mut Vec<u32>) {
    let mut k = 0;
    for op in ops {
        match *op {
            L::Read(a) => {
                code.extend(li(5, a));
                code.push(asm::lw(7, 5, 0));
                code.push(asm::sw(7, 22, 4 * k));
                k += 1;
            }
            L::Write(a, v) => {
                code.extend(li(5, a));
                code.extend(li(6, v));
                code.push(asm::sw(6, 5, 0));
            }
            L::Call(f, a0) => {
                code.extend(li(10, a0));
                code.extend(li(5, f));
                code.push(asm::jalr(1, 5, 0));
                code.push(asm::sw(10, 22, 4 * k));
                k += 1;
            }
            L::Nop(n) => code.extend((0..n).map(|_| asm::NOP)),
        }
    }
}

/// A program that at each start logs `log`, counts the start, and until `starts` starts
/// does `trigger`; then it waits in WFI.
fn logger(log: &[L], trigger: &[L], starts: u32) -> Vec<u32> {
    let mut code = Vec::new();
    code.extend(li(20, LOG));
    code.push(asm::lw(21, 20, 0));
    code.push(asm::slli(22, 21, 6));
    code.push(asm::add(22, 22, 20));
    code.push(asm::addi(22, 22, 64));
    code_of(log, &mut code);
    code.push(asm::addi(21, 21, 1));
    code.push(asm::sw(21, 20, 0));
    code.extend(li(23, starts));
    let branch = code.len();
    code.push(0);
    code_of(trigger, &mut code);
    let offset = 4 * (code.len() - branch) as i32;
    code[branch] = asm::bge(21, 23, offset);
    code.extend([asm::WFI, asm::jal(0, -4)]);
    code
}

/// The log of each start: `n` words.
fn log(chip: &Esp32c3, n: usize) -> Vec<Vec<u32>> {
    let word = |a: u32| u32::from_le_bytes([0, 1, 2, 3].map(|k| chip.peek(a + k).unwrap()));
    (0..word(LOG))
        .map(|s| {
            (0..n)
                .map(|k| word(LOG + 64 + 64 * s + 4 * k as u32))
                .collect()
        })
        .collect()
}

/// Runs a logging program from a start as `boot` says, to `until`.
fn run_logger(log: &[L], trigger: &[L], starts: u32, boot: Boot, until: Ticks) -> Esp32c3 {
    let mut chip = chip(&logger(log, trigger, starts), boot);
    chip.run(until).unwrap();
    chip
}

const CAUSE: [L; 2] = [L::Read(RESET_STATE), L::Call(RTC_GET_RESET_REASON, 0)];

#[test]
fn reset_state_and_the_roms_reason_give_each_starts_cause() {
    let cases = [
        (
            L::Write(OPTIONS0, SW_SYS_RST),
            0x03,
            "software system reset",
        ),
        (
            L::Write(OPTIONS0, SW_PROCPU_RST),
            0x0C,
            "software CPU reset",
        ),
        (L::Call(SOFTWARE_RESET, 0), 0x03, "software system reset"),
        (L::Call(SOFTWARE_RESET_CPU, 0), 0x0C, "software CPU reset"),
    ];
    for (trigger, cause, name) in cases {
        let mut chip = run_logger(&CAUSE, &[trigger], 3, Boot::Bare, 100_000);
        let l = log(&chip, 2);
        assert_eq!(
            l,
            [
                vec![0x3001, 1],
                vec![0x3000 | cause, cause],
                vec![0x3000 | cause, cause]
            ],
            "{name}"
        );
        let r = resets(&mut chip);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].1, format!("reset: {name} (cause 0x{cause:02x})"));
    }
}

#[test]
fn a_cpu_reset_keeps_the_peripherals_a_core_reset_keeps_rtc_cntl_a_system_reset_nothing() {
    // RTC_CNTL's registers SimF does not model go on through a core reset as its modeled
    // ones do; other peripherals' do not.
    let reads = [
        L::Read(TIMG1_INT_ENA),
        L::Read(STORE0),
        L::Read(RTC_UNMODELED),
        L::Read(LEDC_UNMODELED),
        L::Read(EFUSE_UNMODELED),
    ];
    let set = [
        L::Write(TIMG1_INT_ENA, 1),
        L::Write(STORE0, 0x1234),
        L::Write(RTC_UNMODELED, 0x55),
        L::Write(LEDC_UNMODELED, 0x66),
        L::Write(EFUSE_UNMODELED, 0x77),
    ];
    let system = [
        L::Write(RWDT_WPROTECT, KEY),
        L::Write(RWDT_HOLD0, 1),
        L::Write(RWDT_CONFIG0, 1 << 31 | 4 << 28),
    ];
    let cases: [(&[L], [u32; 5]); 3] = [
        (
            &[L::Write(OPTIONS0, SW_PROCPU_RST)],
            [1, 0x1234, 0x55, 0x66, 0x77],
        ),
        (&[L::Write(OPTIONS0, SW_SYS_RST)], [0, 0x1234, 0x55, 0, 0]),
        (&system, [0, 0, 0, 0, 0]),
    ];
    for (reset, after) in cases {
        let trigger = [&set[..], reset].concat();
        let chip = run_logger(&reads, &trigger, 2, Boot::Bare, 100_000);
        assert_eq!(log(&chip, 5), [vec![0; 5], after.to_vec()], "{reset:?}");
    }
}

#[test]
fn the_memory_keeps_what_it_held_and_the_segments_load_again() {
    // A data segment of 0x5A at DATA + 0x100; the program writes 0xA5 there and at
    // DATA + 0x200, which no segment loads, then resets.
    let at = DATA + 0x100;
    let mut code = Vec::new();
    for a in [at, DATA + 0x200] {
        code.extend(li(5, a));
        code.extend(li(6, 0xA5));
        code.push(asm::sb(6, 5, 0));
    }
    code.extend(li(5, OPTIONS0));
    code.extend(li(6, SW_SYS_RST));
    code.push(asm::sw(6, 5, 0));
    code.push(asm::jal(0, 0));
    let bytes = words(&code);
    let len = bytes.len() as u32;
    let elf = elf(
        CODE,
        vec![
            segment(CODE, bytes, len, 5),
            segment(at, vec![0x5A], 1, 6),
            app_descriptor(),
        ],
        vec![],
    );
    let firmware = simf_esp32c3::Firmware::from_elf(&elf).unwrap();
    let mut chip = Esp32c3::new(&firmware, Boot::Bare).unwrap();
    // To the reset, and its restart's first step (an li).
    while resets(&mut chip).is_empty() {
        step(&mut chip);
    }
    step(&mut chip);
    assert_eq!(chip.peek(at), Some(0x5A));
    assert_eq!(chip.peek(DATA + 0x200), Some(0xA5));
    assert_eq!(chip.hart().pc(), CODE + 4);
}

#[test]
fn after_the_bootloader_a_reset_applies_its_state_again() {
    // The program opens TIMG0's watchdog, turns the RTC watchdog off, clears the ROM's
    // print flag and drops the CPU to 20 MHz (XTAL_CLK / 2), then resets: the bootloader
    // locks, arms and sets them again, and the RTC watchdog resets the chip 9 s after
    // the restart; so after a CPU reset, which the ROM and the bootloader follow too.
    let reads = [L::Read(TIMG0_WPROTECT), L::Read(RWDT_CONFIG0)];
    for reset in [SW_SYS_RST, SW_PROCPU_RST] {
        let trigger = [
            L::Write(TIMG0_WPROTECT, KEY),
            L::Write(RWDT_WPROTECT, KEY),
            L::Write(RWDT_CONFIG0, 0),
            L::Write(G_USB_PRINT, 0),
            L::Write(SYSCLK_CONF, 1),
            L::Write(OPTIONS0, reset),
        ];
        let mut chip = run_logger(&reads, &trigger, 2, Boot::Bootloader, 5_000_000_000);
        // The third start is the RTC watchdog's reset.
        assert_eq!(log(&chip, 2), vec![vec![0, 0xC007_EA00]; 3], "{reset:#x}");
        let r = resets(&mut chip);
        assert_eq!(r.len(), 2, "{r:?}");
        // The restart comes at the step after the store's (a few 20 MHz cycles), and
        // the watchdog's 1 224 000 cycles from the last RC_SLOW_CLK edge before it.
        let nine_s = r[1].0 - r[0].0;
        assert!(
            (4_320_000_000 - 3530..=4_320_000_000 + 240).contains(&nine_s),
            "{nine_s}"
        );
        assert_eq!(r[1].1, "reset: RTC watchdog system reset (cause 0x10)");
        assert_eq!(chip.cpu_hz(), 80_000_000);
        assert_eq!(chip.peek(G_USB_PRINT), Some(1));
        assert_eq!(chip.hart().csr(csr::MSTATUS).unwrap() & 1 << 3, 1 << 3);
        assert_ne!(chip.hart().csr(csr::PMPCFG0), Some(0));
    }
}

#[test]
fn a_bare_core_reset_restarts_from_reset_values_and_a_cpu_reset_keeps_the_clock() {
    for (reset, hz) in [(SW_SYS_RST, 20_000_000), (SW_PROCPU_RST, 80_000_000)] {
        let trigger = [L::Write(SYSCLK_CONF, PLL), L::Write(OPTIONS0, reset)];
        let chip = run_logger(&[], &trigger, 2, Boot::Bare, 100_000);
        assert_eq!(chip.cpu_hz(), hz);
        assert_eq!(chip.hart().csr(csr::MSTATUS), Some(0));
    }
}

#[test]
fn systimer_counts_from_0_again_after_a_core_reset_and_on_after_a_cpu_reset() {
    let reads = [L::Write(UNIT0_OP, UPDATE), L::Read(UNIT0_VALUE_LO)];
    for (reset, from_0) in [(SW_SYS_RST, true), (SW_PROCPU_RST, false)] {
        let trigger = [L::Nop(5000), L::Write(OPTIONS0, reset)];
        let chip = run_logger(&reads, &trigger, 2, Boot::Bare, 1_000_000);
        let l = log(&chip, 1);
        // 5000 cycles of 20 MHz are 4000 counts of 16 MHz.
        assert!(l[0][0] < 100, "{l:?}");
        if from_0 {
            assert!(l[1][0] < 100, "{l:?}");
        } else {
            assert!(l[1][0] > 4000, "{l:?}");
        }
    }
}

#[test]
fn a_waiting_core_looks_again_when_a_reset_comes() {
    let mut chip = chip(&[asm::WFI, asm::jal(0, -4)], Boot::Bootloader);
    step(&mut chip);
    assert!(chip.hart().waiting());
    assert_eq!(chip.next_step(), Some(4_320_000_000));
}

#[test]
fn each_watchdog_cause_resets_at_its_level() {
    // As a_cpu_reset_keeps_the_peripherals_…: TIMG1's INT_ENA goes at a core reset,
    // STORE0 at a system reset. Each watchdog's stage 0 ends in a few µs, the next
    // stages long after the run.
    const TIMG: [u32; 2] = [0x6001_F000, 0x6002_0000];
    let mwdt = |g: usize, action: u32| {
        vec![
            L::Write(TIMG[g] + 0x4C, 1 << 16),
            L::Write(TIMG[g] + 0x50, 10),
            L::Write(TIMG[g] + 0x48, 1 << 31 | 1 << 22 | 1 << 21 | action << 29),
        ]
    };
    let rwdt = |action: u32| {
        vec![
            L::Write(RWDT_WPROTECT, KEY),
            L::Write(RWDT_HOLD0, 1),
            L::Write(RWDT_CONFIG0, 1 << 31 | action << 28),
        ]
    };
    let cases = [
        (mwdt(0, 3), 0x07, [0, 0x1234]),
        (mwdt(1, 3), 0x08, [0, 0x1234]),
        (mwdt(0, 2), 0x0B, [1, 0x1234]),
        (mwdt(1, 2), 0x11, [1, 0x1234]),
        (rwdt(2), 0x0D, [1, 0x1234]),
        (rwdt(3), 0x09, [0, 0x1234]),
        (rwdt(4), 0x10, [0, 0]),
    ];
    let reads = [
        L::Read(TIMG1_INT_ENA),
        L::Read(STORE0),
        L::Read(RESET_STATE),
    ];
    for (watchdog, cause, after) in cases {
        let set = [L::Write(TIMG1_INT_ENA, 1), L::Write(STORE0, 0x1234)];
        let trigger = [&set[..], &watchdog[..]].concat();
        let chip = run_logger(&reads, &trigger, 2, Boot::Bare, 100_000);
        let l = log(&chip, 3);
        assert_eq!(l.len(), 2, "{cause:#x}: {l:?}");
        assert_eq!(l[1], [after[0], after[1], 0x3000 | cause], "{cause:#x}");
    }
}

// R1 of 10c2's review (the user's answer (b)): after the bootloader, SimF has neither
// the ROM's nor the bootloader's trap vector. A CPU reset keeps the interrupt matrix
// and SYSTEM's FROM_CPU registers, and the restart sets mstatus.MIE as the bootloader
// leaves it, so a source enabled before the reset interrupts at once, while mtvec
// still holds its reset value: the run stops with an error naming the source.

const INTMTX: u32 = 0x600C_2000;
/// FROM_CPU_INTR0 (SYSTEM_CPU_INTR_FROM_CPU_0_REG), source 50.
const FROM_CPU_0: u32 = 0x600C_0028;

/// Code for register writes.
fn writes(list: &[(u32, u32)]) -> Vec<u32> {
    let mut code = Vec::new();
    for &(a, v) in list {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(asm::sw(6, 5, 0));
    }
    code
}

/// Sources 50 and 51 to CPU interrupt 1 at priority 1, enabled; source 50 raised.
const RAISE: [(u32, u32); 5] = [
    (INTMTX + 4 * 50, 1),
    (INTMTX + 4 * 51, 1),
    (INTMTX + 0x114 + 4, 1),
    (INTMTX + 0x104, 1 << 1),
    (FROM_CPU_0, 1),
];

fn raise_from_cpu_0() -> Vec<u32> {
    writes(&RAISE)
}

/// With interrupts off: `list` written, then a CPU reset.
fn then_cpu_reset(list: &[(u32, u32)]) -> Vec<u32> {
    let mut code = vec![asm::csrrci(0, u32::from(csr::MSTATUS), 1 << 3)];
    code.extend(writes(list));
    code.extend(writes(&[(OPTIONS0, SW_PROCPU_RST)]));
    code.extend([asm::NOP; 20]);
    code
}

/// With interrupts off: source 50 raised on CPU interrupt 1, then a CPU reset.
fn raise_then_cpu_reset() -> Vec<u32> {
    then_cpu_reset(&RAISE)
}

#[test]
fn after_the_bootloader_an_interrupt_kept_across_a_cpu_reset_stops_the_run_naming_its_source() {
    let mut c = chip(&raise_then_cpu_reset(), Boot::Bootloader);
    let error = c.run(1_000_000).expect_err("stops");
    assert_eq!(
        error,
        Esp32c3Error::InterruptWithoutVector {
            pc: CODE,
            interrupt: 1,
            sources: vec![50],
        }
    );
    let text = error.to_string();
    for part in [
        "CPU interrupt 1",
        "source 50",
        "FROM_CPU_INTR0",
        "mtvec",
        "0x40380000",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    // The run stopped before the interrupt's step took any time or moved on.
    assert_eq!(c.hart().csr(csr::MTVEC), Some(1));
}

#[test]
fn an_edge_interrupt_whose_source_fell_names_every_source_routed_to_it() {
    // Edge type: the edge latched before the reset is still pending after it.
    let mut list = RAISE.to_vec();
    list.insert(3, (INTMTX + 0x108, 1 << 1));
    list.push((FROM_CPU_0, 0));
    let mut c = chip(&then_cpu_reset(&list), Boot::Bootloader);
    let error = c.run(1_000_000).expect_err("stops");
    assert!(
        matches!(
            error,
            Esp32c3Error::InterruptWithoutVector { interrupt: 1, ref sources, .. }
                if *sources == [50, 51]
        ),
        "{error:?}"
    );
    assert!(
        error.to_string().contains("source 51, FROM_CPU_INTR1"),
        "{error}"
    );
}

#[test]
fn after_a_bare_start_the_same_cpu_reset_leaves_interrupts_off() {
    let mut c = chip(&raise_then_cpu_reset(), Boot::Bare);
    c.run(1_000_000)
        .expect("no interrupt: mstatus.MIE is 0 after the reset");
}

#[test]
fn after_the_bootloader_an_interrupt_with_mtvec_at_its_reset_value_stops_even_at_the_first_start() {
    let mut code = raise_from_cpu_0();
    code.extend([asm::NOP; 20]);
    let mut c = chip(&code, Boot::Bootloader);
    c.hart_mut().set_csr(csr::MTVEC, 1);
    let error = c.run(1_000_000).expect_err("stops");
    assert!(
        matches!(
            error,
            Esp32c3Error::InterruptWithoutVector { interrupt: 1, ref sources, .. }
                if *sources == [50]
        ),
        "{error:?}"
    );
}

#[test]
fn after_the_bootloader_a_program_that_set_mtvec_takes_the_interrupt() {
    let mut code = raise_from_cpu_0();
    code.extend([asm::NOP; 20]);
    // chip() points mtvec at HANDLER, as a program's start-up does.
    let mut c = chip(&code, Boot::Bootloader);
    loop {
        let s = c.step().expect("no error");
        if s.kind == StepKind::Interrupt(1) {
            break;
        }
        assert_eq!(s.kind, StepKind::Retired);
    }
    assert_eq!(c.hart().pc(), HANDLER + 4);
    assert_eq!(c.hart().csr(csr::MCAUSE), Some(0x8000_0001));
}

#[test]
fn a_bare_start_takes_an_interrupt_with_mtvec_at_its_reset_value() {
    // A bare start has no ROM to stand in for: the core goes to mtvec's base, 0.
    let mut code = raise_from_cpu_0();
    code.extend([asm::NOP; 20]);
    let mut c = chip(&code, Boot::Bare);
    c.hart_mut().set_csr(csr::MTVEC, 1);
    c.hart_mut().set_csr(csr::MSTATUS, 1 << 3);
    loop {
        let s = c.step().expect("no error");
        if s.kind == StepKind::Interrupt(1) {
            break;
        }
        assert_eq!(s.kind, StepKind::Retired);
    }
    assert_eq!(c.hart().pc(), 4);
}
