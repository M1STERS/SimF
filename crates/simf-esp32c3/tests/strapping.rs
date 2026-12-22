//! The strapping pins (TRM v1.4 §7.1 and §7.2): GPIO_STRAPPING latched at the chip's
//! reset from GPIO2, GPIO8 and GPIO9 and kept, and the boot modes of Table 7.2-1. A board
//! (`Boot::Bootloader`) with GPIO9 low at reset enters a download mode and does not run
//! the program (10d plan, Q2); `Boot::Bare`, which has no ROM before the program, latches
//! the pins and runs.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::{Mcu, Ticks};
use simf_riscv::{StepKind, asm};

const GPIO: u32 = 0x6000_4000;
const STRAP: u32 = GPIO + 0x38;
const IN: u32 = GPIO + 0x3C;
/// IO_MUX_GPIO21_REG, and its FUN_WPU and FUN_IE bits.
const IO_MUX_GPIO21: u32 = 0x6000_9000 + 0x04 + 4 * 21;
const FUN_WPU: u32 = 1 << 8;
const FUN_IE: u32 = 1 << 9;

/// 20 MHz from reset (Bare): 24 ticks a cycle.
const CYCLE: Ticks = 24;

/// GPIO_STRAPPING's bits (GPIO_STRAP_REG, Register 5.8): bit 0 GPIO2, bit 2 GPIO8, bit 3 GPIO9.
const S2: u32 = 1 << 0;
const S8: u32 = 1 << 2;
const S9: u32 = 1 << 3;

/// GPIO_STRAPPING read by a bare program whose pads read `levels` from before the start,
/// then `later` (pin, level, from tick).
fn strap_read(levels: &[(usize, bool)], later: &[(usize, bool, Ticks)]) -> Vec<(Ticks, u32)> {
    let ops = [Op::Read(STRAP), Op::Nop(20), Op::Read(STRAP)];
    exec_on(&ops, |f| {
        let mut chip = Esp32c3::new(f, Boot::Bare).unwrap();
        for &(p, high) in levels {
            chip.set_initial_input(p, high);
        }
        for &(p, high, at) in later {
            chip.set_input(p, high, at);
        }
        chip
    })
    .reads
}

#[test]
fn gpio_strapping_latches_gpio2_gpio8_and_gpio9_at_power_on() {
    for (l2, l8, l9) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (true, true, true),
    ] {
        let want = if l2 { S2 } else { 0 } | if l8 { S8 } else { 0 } | if l9 { S9 } else { 0 };
        let reads = strap_read(&[(2, l2), (8, l8), (9, l9)], &[]);
        assert_eq!(
            reads.iter().map(|r| r.1).collect::<Vec<_>>(),
            [want, want],
            "GPIO2 {l2}, GPIO8 {l8}, GPIO9 {l9}"
        );
    }
}

#[test]
fn gpio_strapping_has_no_bit_for_the_other_pins() {
    // GPIO3 takes part in the boot mode (Table 7.2-1), but the register lists only bits
    // 0, 2 and 3: bit 1 stays 0, as every other pin's level.
    let all: Vec<(usize, bool)> = (0..22).map(|p| (p, true)).collect();
    let reads = strap_read(&all, &[]);
    assert_eq!(reads[0].1, S2 | S8 | S9);
}

#[test]
fn gpio_strapping_keeps_its_latch_when_the_pins_change_after_the_reset() {
    let reads = strap_read(
        &[(2, true), (8, true), (9, true)],
        &[(2, false, CYCLE), (8, false, CYCLE), (9, false, CYCLE)],
    );
    assert_eq!(
        reads.iter().map(|r| r.1).collect::<Vec<_>>(),
        [S2 | S8 | S9; 2]
    );
}

#[test]
fn a_level_given_at_tick_0_is_latched() {
    // A change at the reset's own tick is the level at the reset.
    let reads = strap_read(&[(8, false)], &[(8, true, 0)]);
    assert_eq!(reads[0].1 & S8, S8);
}

#[test]
fn a_pad_given_no_level_reads_what_its_own_reset_state_drives() {
    // With no circuit: GPIO9 reads its pull-up (Table 5.12-1: IE and WPU), so it latches
    // high and the board boots from flash; GPIO2 and GPIO8 have no pull and read low.
    let e = exec(&[Op::Read(STRAP), Op::Read(IN)], Boot::Bare);
    assert_eq!(e.reads[0].1, S9);
    // GPIO_IN at reset: the pads with IE and the pull-up (6, 9, 12–17, 20) read 1; those
    // with IE and no pull (2–5, 7, 8, 10) read 0; those without IE read 0 whatever they
    // drive (0, 1, 11, 18, 19, and 21, which drives U0TXD high).
    let want = [6, 9, 12, 13, 14, 15, 16, 17, 20]
        .iter()
        .fold(0, |bits, n| bits | 1 << n);
    assert_eq!(e.reads[1].1, want);
    // GPIO21, given IE and keeping its function 0 (U0TXD, idle high), reads its own
    // output; GPIO2 with IE and no pull reads low.
    let ops = [Op::Write(IO_MUX_GPIO21, FUN_IE | FUN_WPU), Op::Read(IN)];
    let e = exec(&ops, Boot::Bare);
    assert_eq!(e.reads[0].1 & (1 << 21 | 1 << 2), 1 << 21);
}

#[test]
fn a_board_in_download_mode_waits_past_the_bootloaders_watchdog() {
    // The bootloader's RTC watchdog would reset a running board at 9 s; in download
    // mode nothing runs, and 20 s pass in one wait.
    let mut chip = board(&[(9, false), (8, true)], 20 * 480_000_000);
    assert_eq!(Mcu::now(&chip), 20 * 480_000_000);
    assert_eq!(events(&mut chip).len(), 1, "the boot's event only");
    assert_eq!(chip.hart().x(8), 0);
}

#[test]
fn a_core_or_system_reset_keeps_the_latch() {
    // GPIO8 high at power-on, low from tick 1; SW_SYS_RST (a system reset) is written,
    // and after the restart the program reads GPIO_STRAPPING: still GPIO8's bit.
    const OPTIONS0: u32 = 0x6000_8000;
    let mut code = li(5, STRAP).to_vec();
    code.push(asm::lw(7, 5, 0));
    code.extend(li(5, OPTIONS0));
    code.extend(li(6, 1 << 31));
    code.push(asm::sw(6, 5, 0));
    code.push(asm::jal(0, 0));
    let mut chip = chip(&code, Boot::Bare);
    chip.set_initial_input(8, true);
    chip.set_input(8, false, 1);
    while resets(&mut chip).is_empty() {
        step(&mut chip);
    }
    // The restart, then li and lw.
    retire(&mut chip, 3);
    assert_eq!(chip.hart().x(7), S8 | S9);
}

/// A board with `levels` at power-on, run to `until`.
fn board(levels: &[(usize, bool)], until: Ticks) -> Esp32c3 {
    let code = [asm::addi(8, 0, 1), asm::jal(0, 0)];
    let mut chip = chip(&code, Boot::Bootloader);
    for &(p, high) in levels {
        chip.set_initial_input(p, high);
    }
    chip.run(until).unwrap();
    chip
}

#[test]
fn a_board_with_gpio9_high_runs_the_program() {
    let chip = board(&[(9, true), (8, false), (2, false)], 1_000);
    assert_eq!(chip.hart().x(8), 1);
}

#[test]
fn gpio9_low_and_gpio8_high_enter_joint_download_mode_and_the_program_does_not_run() {
    let mut chip = board(&[(9, false), (8, true)], 1_000_000);
    assert_eq!(chip.hart().x(8), 0, "the program never ran");
    assert_eq!(chip.hart().pc(), chip.firmware().entry());
    // Time passes, to the first CPU cycle (80 MHz: 6 ticks) at or after `until`, and
    // nothing wakes the chip.
    assert_eq!(Mcu::now(&chip), 1_000_002);
    assert_eq!(chip.next_step(), None);
    assert_eq!(
        events(&mut chip),
        [(
            0,
            "boot: joint download mode, GPIO9 low at reset".to_string()
        )]
    );
    let w = warnings(&mut chip);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("GPIO9") && w[0].contains("download") && w[0].contains("does not run"),
        "{w:?}"
    );
    // The pads stay as the reset leaves them.
    let mut changes = Vec::new();
    chip.take_changes(&mut changes);
    assert!(changes.is_empty(), "{changes:?}");
    // Running on gives nothing more.
    chip.run(2_000_000).unwrap();
    assert!(events(&mut chip).is_empty());
    assert!(warnings(&mut chip).is_empty());
    assert_eq!(chip.hart().x(8), 0);
}

#[test]
fn before_its_first_step_a_board_in_download_mode_has_no_next_step() {
    let code = [asm::addi(8, 0, 1), asm::jal(0, 0)];
    let mut chip = chip(&code, Boot::Bootloader);
    assert_eq!(
        chip.next_step(),
        Some(0),
        "GPIO9 reads its pull-up: it will run"
    );
    chip.set_initial_input(9, false);
    chip.set_initial_input(8, true);
    assert_eq!(chip.next_step(), None);
}

#[test]
fn gpio9_and_gpio8_low_with_gpio3_low_and_gpio2_high_enter_spi_download_mode() {
    let mut chip = board(&[(9, false), (8, false), (3, false), (2, true)], 10_000);
    assert_eq!(chip.hart().x(8), 0);
    assert_eq!(
        events(&mut chip),
        [(
            0,
            "boot: SPI download mode, GPIO9, GPIO8 and GPIO3 low and GPIO2 high at reset"
                .to_string()
        )]
    );
    let w = warnings(&mut chip);
    assert!(w.len() == 1 && w[0].contains("SPI download"), "{w:?}");
}

#[test]
fn gpio9_gpio8_and_gpio2_low_is_the_invalid_combination_warned_of_and_the_chip_waits() {
    for l3 in [false, true] {
        let mut chip = board(&[(9, false), (8, false), (3, l3), (2, false)], 10_000);
        assert_eq!(chip.hart().x(8), 0);
        assert_eq!(
            events(&mut chip),
            [(
                0,
                "boot: invalid strapping, GPIO9, GPIO8 and GPIO2 low at reset".to_string()
            )]
        );
        let w = warnings(&mut chip);
        assert!(w.len() == 1 && w[0].contains("invalid"), "{w:?}");
    }
}

#[test]
fn gpio9_and_gpio8_low_with_gpio3_and_gpio2_high_is_a_pattern_the_table_does_not_list() {
    // Table 7.2-1 lists 0001 (SPI download) and 00x0 (invalid), not 0011: the chip
    // waits, and the words name the levels as they were.
    let mut chip = board(&[(9, false), (8, false), (3, true), (2, true)], 10_000);
    assert_eq!(chip.hart().x(8), 0);
    assert_eq!(
        events(&mut chip),
        [(
            0,
            "boot: undocumented strapping, GPIO9 and GPIO8 low, GPIO3 and GPIO2 high at reset"
                .to_string()
        )]
    );
    let w = warnings(&mut chip);
    assert!(w.len() == 1 && w[0].contains("does not list"), "{w:?}");
}

#[test]
fn gpio9_low_and_gpio8_high_with_gpio3_high_and_gpio2_high_is_still_joint_download() {
    // GPIO3 and GPIO2 matter only when GPIO8 is low.
    let mut chip = board(&[(9, false), (8, true), (3, true), (2, true)], 10_000);
    assert_eq!(chip.hart().x(8), 0);
    assert_eq!(
        events(&mut chip)[0].1,
        "boot: joint download mode, GPIO9 low at reset"
    );
}

#[test]
fn a_bare_chip_with_gpio9_low_latches_it_and_runs_with_no_warning() {
    let code = [asm::addi(8, 0, 1), asm::jal(0, 0)];
    let mut chip = chip(&code, Boot::Bare);
    chip.set_initial_input(9, false);
    chip.set_initial_input(8, true);
    let s = step(&mut chip);
    assert_eq!(s.kind, StepKind::Retired);
    assert_eq!(chip.hart().x(8), 1);
    assert!(events(&mut chip).is_empty());
    assert!(warnings(&mut chip).is_empty());
}

#[test]
fn a_copy_of_a_board_in_download_mode_waits_too() {
    let mut chip = board(&[(9, false), (8, true)], 100);
    assert_eq!(events(&mut chip).len(), 1);
    let mut copy = chip.clone();
    copy.run(10_000).unwrap();
    assert_eq!(copy.hart().x(8), 0);
    assert!(
        events(&mut copy).is_empty(),
        "the event was given before the copy"
    );
}
