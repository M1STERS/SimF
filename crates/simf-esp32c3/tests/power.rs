//! Power and the chip's reset (10d plan, Q5 and D7): EN (pin and input 22) and VDD's
//! 2.7 V level (input 23). The chip is held in reset while either is low and runs its
//! first instruction when both are up (D10); EN low for tRST, 50 µs, resets the chip; a
//! drop of VDD below 2.7 V resets it as RTC_CNTL_BROWN_OUT_REG (Register 9.48) says. A
//! chip reset loses the RAM and latches the strapping pins again; the pads drive their
//! reset state while it is held.

mod common;

use common::asm::*;
use common::*;
use simf_esp32c3::{Boot, EN, Esp32c3, GPIOS, INPUTS, PINS, Serial, VDD_INPUT};
use simf_mcu::{Change, Drive, Mcu, Ticks};
use simf_riscv::StepKind;

/// tRST, 50 µs, in ticks of 480 MHz.
const T_RST: Ticks = 24_000;
/// 20 MHz (Bare) and 80 MHz (after the bootloader): ticks a cycle.
const BARE: Ticks = 24;
const BOOTED: Ticks = 6;

const UART0: u32 = 0x6000_0000;
const RESET_STATE: u32 = 0x6000_8038;
const STRAP: u32 = 0x6000_4038;
const BROWN_OUT: u32 = 0x6000_80D8;
const RTC_INT_ENA: u32 = 0x6000_8040;
const ENABLE_W1TS: u32 = 0x6000_4024;
const OUT_W1TS: u32 = 0x6000_4008;
/// IO_MUX_GPIO4_REG: MCU_SEL 1 (the GPIO, through the matrix) and FUN_DRV 2, as esp-hal
/// writes it for an output.
const IO_MUX_GPIO4: u32 = 0x6000_9000 + 0x04 + 4 * 4;
const GPIO4_OUTPUT: u32 = 1 << 12 | 2 << 10;
/// GPIO4 an output, driven high.
const GPIO4_HIGH: [(u32, u32); 3] = [
    (IO_MUX_GPIO4, GPIO4_OUTPUT),
    (ENABLE_W1TS, 1 << 4),
    (OUT_W1TS, 1 << 4),
];

// RTC_CNTL_BROWN_OUT_REG's bits (Register 9.48).
const ENA: u32 = 1 << 30;
const ANA_RST_EN: u32 = 1 << 28;
const RST_SEL: u32 = 1 << 27;
const RST_ENA: u32 = 1 << 26;
const DET: u32 = 1 << 31;
const BROWN_OUT_RESET: u32 = 0x43FF_0010;

/// UART0 at 2 MHz (CLKDIV 2 of the undivided crystal): a frame takes 240 ticks, so that
/// the report's bytes are out a few cycles after their stores.
const UART0_FAST: [(u32, u32); 2] = [(UART0 + 0x78, 0x0370_0000), (UART0 + 0x14, 2)];

/// `prefix`'s stores, then a report on UART0 (made fast) of how the program started: a
/// counter in RAM, which only a chip reset sets back to 0, plus 1; RESET_STATE's cause;
/// and GPIO_STRAPPING. Then it spins, or waits in WFI.
fn report(prefix: &[(u32, u32)], wfi: bool) -> Vec<u32> {
    let mut code = Vec::new();
    for &(a, v) in prefix.iter().chain(&UART0_FAST) {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(sw(6, 5, 0));
    }
    code.extend(li(5, DATA));
    code.push(lw(6, 5, 0));
    code.push(addi(6, 6, 1));
    code.push(sw(6, 5, 0));
    code.extend(li(7, UART0));
    code.push(sw(6, 7, 0));
    code.extend(li(8, RESET_STATE));
    code.push(lw(9, 8, 0));
    code.push(andi(9, 9, 0x3f));
    code.push(sw(9, 7, 0));
    code.extend(li(8, STRAP));
    code.push(lw(9, 8, 0));
    code.push(sw(9, 7, 0));
    if wfi {
        code.extend([WFI, jal(0, -4)]);
    } else {
        code.push(jal(0, 0));
    }
    code
}

/// Runs the chip to `until`, past the pads' changes, at which `run` returns.
fn run_to(chip: &mut Esp32c3, until: Ticks) {
    while Mcu::now(chip) < until {
        chip.run(until).unwrap();
    }
}

fn uart(chip: &mut Esp32c3) -> Vec<u8> {
    let mut out = Vec::new();
    chip.take_serial(Serial::Uart0, &mut out);
    out
}

/// The times of the bytes sent on UART0.
fn sent(chip: &mut Esp32c3) -> Vec<Ticks> {
    events(chip)
        .into_iter()
        .filter(|(_, e)| e.starts_with("UART0 sent"))
        .map(|(t, _)| t)
        .collect()
}

fn changes(chip: &mut Esp32c3) -> Vec<Change> {
    let mut out = Vec::new();
    chip.take_changes(&mut out);
    out
}

/// A chip running `code`, started as `boot` says, with the strapping pins high (an SPI
/// boot) and EN pulsed low from `low` to `high`.
fn pulsed(code: &[u32], boot: Boot, low: Ticks, high: Ticks) -> Esp32c3 {
    let mut chip = chip(code, boot);
    chip.set_initial_input(9, true);
    chip.set_input(EN, false, low);
    chip.set_input(EN, true, high);
    chip
}

#[test]
fn the_pins_are_the_gpios_then_en_and_the_inputs_add_vdds_level() {
    let chip = chip(&report(&[], false), Boot::Bare);
    assert_eq!(
        (EN, PINS, VDD_INPUT, INPUTS),
        (GPIOS, GPIOS + 1, GPIOS + 1, GPIOS + 2)
    );
    assert_eq!(chip.pins(), PINS);
    assert_eq!(chip.inputs(), INPUTS);
    // EN is an input only, with no pull (the datasheet: CHIP_EN has no internal pull).
    assert_eq!(chip.drive(EN), Drive::Input { pull_up: false });
}

#[test]
fn a_chip_with_en_low_from_the_start_runs_its_first_instruction_at_ens_rise() {
    let mut chip = chip(&report(&[], false), Boot::Bare);
    chip.set_initial_input(EN, false);
    chip.set_input(EN, true, 100_000);
    assert_eq!(chip.next_step(), Some(100_000));
    run_to(&mut chip, 50_000);
    assert_eq!(Mcu::now(&chip), 50_000);
    assert_eq!(chip.step().unwrap().kind, StepKind::Waiting, "held");
    assert_eq!(Mcu::now(&chip), 50_000);
    run_to(&mut chip, 100_000);
    assert_eq!(Mcu::now(&chip), 100_000, "the release, exactly");
    assert!(uart(&mut chip).is_empty());
    assert_eq!(chip.step().unwrap().kind, StepKind::Retired);
    run_to(&mut chip, 200_000);
    assert_eq!(uart(&mut chip)[..2], [1, 1], "first run, power-on cause");
    // Against a chip that ran from 0: the same program, 100 000 ticks later.
    let mut from_0 = common::chip(&report(&[], false), Boot::Bare);
    run_to(&mut from_0, 100_000);
    let mut held = common::chip(&report(&[], false), Boot::Bare);
    held.set_initial_input(EN, false);
    held.set_input(EN, true, 100_000);
    run_to(&mut held, 200_000);
    let at_0 = sent(&mut from_0);
    assert_eq!(at_0.len(), 3);
    assert_eq!(
        sent(&mut held),
        at_0.iter().map(|t| t + 100_000).collect::<Vec<_>>()
    );
}

#[test]
fn vdd_below_its_level_holds_the_chip_as_en_does_and_both_must_be_up() {
    let mut chip = chip(&report(&[], false), Boot::Bare);
    chip.set_initial_input(VDD_INPUT, false);
    chip.set_input(VDD_INPUT, true, 3_000);
    assert_eq!(chip.next_step(), Some(3_000));
    let mut chip = common::chip(&report(&[], false), Boot::Bare);
    chip.set_initial_input(VDD_INPUT, false);
    chip.set_initial_input(EN, false);
    chip.set_input(EN, true, 1_000);
    chip.set_input(VDD_INPUT, true, 3_000);
    assert_eq!(chip.next_step(), Some(3_000));
    run_to(&mut chip, 2_999);
    assert_eq!(Mcu::now(&chip), 2_999);
    run_to(&mut chip, 3_000);
    assert_eq!(Mcu::now(&chip), 3_000);
    run_to(&mut chip, 100_000);
    assert_eq!(uart(&mut chip)[..2], [1, 1]);
}

#[test]
fn a_held_chip_with_no_rise_given_never_steps() {
    let mut chip = chip(&report(&[], false), Boot::Bare);
    chip.set_initial_input(EN, false);
    assert_eq!(chip.next_step(), None);
    run_to(&mut chip, 1_000_000);
    assert_eq!(Mcu::now(&chip), 1_000_000);
    assert!(uart(&mut chip).is_empty());
    assert!(events(&mut chip).is_empty());
    assert!(changes(&mut chip).is_empty());
}

#[test]
fn en_low_for_40_us_is_no_reset() {
    let mut chip = pulsed(&report(&[], false), Boot::Bare, 100_000, 100_000 + 19_200);
    run_to(&mut chip, 300_000);
    assert!(resets(&mut chip).is_empty());
    assert_eq!(uart(&mut chip).len(), 3, "one start");
}

#[test]
fn en_low_for_60_us_resets_the_chip_after_50_us_and_it_restarts_at_ens_rise() {
    let code = report(&[], false);
    let (low, high) = (100_000, 100_000 + 28_800);
    let mut chip = pulsed(&code, Boot::Bare, low, high);
    run_to(&mut chip, 300_000);
    let got = resets(&mut chip);
    assert_eq!(got.len(), 1, "{got:?}");
    // At the end of the instruction the 50 µs end in (the spin's `jal`).
    let (at, event) = &got[0];
    assert!((low + T_RST..low + T_RST + 2 * BARE).contains(at), "{at}");
    assert_eq!(event, "reset: chip reset, EN low (cause 0x01)");
    // The RAM was lost: the counter starts again; the cause is a chip reset's.
    let bytes = uart(&mut chip);
    assert_eq!(bytes.len(), 6);
    assert_eq!(bytes[..2], [1, 1]);
    assert_eq!(bytes[3..5], [1, 1]);
    // The second start is the first moved to EN's rise.
    let mut chip = pulsed(&code, Boot::Bare, low, high);
    run_to(&mut chip, 300_000);
    let times = sent(&mut chip);
    assert_eq!(
        times[3..],
        times[..3].iter().map(|t| t + high).collect::<Vec<_>>()
    );
}

#[test]
fn the_strapping_pins_are_latched_again_when_the_reset_lets_go() {
    let mut chip = pulsed(&report(&[], false), Boot::Bare, 100_000, 130_000);
    chip.set_initial_input(2, true);
    chip.set_initial_input(8, true);
    chip.set_input(9, false, 110_000);
    run_to(&mut chip, 300_000);
    let bytes = uart(&mut chip);
    assert_eq!(bytes[2], 0b1101, "GPIO2, GPIO8, GPIO9");
    assert_eq!(bytes[5], 0b0101, "GPIO9 low at the release");
}

#[test]
fn the_pads_drive_their_reset_state_while_the_reset_holds() {
    let code = report(&GPIO4_HIGH, false);
    let fresh = common::chip(&code, Boot::Bare).drive(4);
    let mut chip = pulsed(&code, Boot::Bare, 100_000, 130_000);
    run_to(&mut chip, 300_000);
    let reset_at = resets(&mut chip)[0].0;
    let gpio4: Vec<(Ticks, Drive)> = changes(&mut chip)
        .into_iter()
        .filter(|c| c.pin == 4)
        .map(|c| (c.ticks, c.drive))
        .collect();
    // Enabled (low), then high (the mux's write changes nothing it drives); its reset
    // drive at the reset; the same two again, 130 000 ticks after the first time, from
    // the release.
    assert_eq!(gpio4.len(), 5, "{gpio4:?}");
    assert!(matches!(
        gpio4[0].1,
        Drive::Pad {
            out: Some(false),
            ..
        }
    ));
    assert!(matches!(
        gpio4[1].1,
        Drive::Pad {
            out: Some(true),
            ..
        }
    ));
    assert_eq!(gpio4[2], (reset_at, fresh), "back to its reset drive");
    for k in 0..2 {
        assert_eq!(gpio4[3 + k], (gpio4[k].0 + 130_000, gpio4[k].1));
    }
}

#[test]
fn an_en_reset_lets_a_board_out_of_download_mode() {
    let code = report(&[], false);
    let mut chip = chip(&code, Boot::Bootloader);
    chip.set_initial_input(9, false);
    run_to(&mut chip, 1_000_000);
    assert!(uart(&mut chip).is_empty(), "downloading");
    assert_eq!(chip.next_step(), None);
    chip.set_input(9, true, 1_050_000);
    chip.set_input(EN, false, 1_100_000);
    chip.set_input(EN, true, 1_200_000);
    assert_eq!(
        chip.next_step(),
        Some(1_100_000 + T_RST),
        "the reset wakes it"
    );
    run_to(&mut chip, 2_000_000);
    let got = resets(&mut chip);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!((1_124_000..1_124_000 + BOOTED).contains(&got[0].0));
    let bytes = uart(&mut chip);
    assert_eq!(bytes[..2], [1, 1]);
    assert_eq!(bytes[2] & 0b1000, 0b1000, "GPIO9 high, latched again");
}

#[test]
fn a_vdd_dip_with_the_reset_values_sets_det_only_and_is_warned_of() {
    let ops = [
        Op::Read(BROWN_OUT),
        Op::Nop(20),
        Op::Read(BROWN_OUT),
        Op::Nop(20),
        Op::Read(BROWN_OUT),
        // DET is read-only and CNT_CLR reads 0; bits 3:0 are reserved (Register 9.48:
        // bit 14 CLOSE_FLASH_ENA and bit 15 PD_RF_ENA are R/W).
        Op::Write(BROWN_OUT, 0xFFFF_FFFF),
        Op::Read(BROWN_OUT),
    ];
    let mut done = exec_on(&ops, |f| {
        let mut chip = Esp32c3::new(f, Boot::Bare).unwrap();
        chip.set_input(VDD_INPUT, false, 300);
        chip.set_input(VDD_INPUT, true, 900);
        chip
    });
    let values: Vec<u32> = done.reads.iter().map(|r| r.1).collect();
    assert!(
        done.reads[1].0 > 300 && done.reads[1].0 < 900,
        "{:?}",
        done.reads
    );
    assert_eq!(
        values,
        [
            BROWN_OUT_RESET,
            BROWN_OUT_RESET | DET,
            BROWN_OUT_RESET,
            0x5FFF_FFF0
        ]
    );
    assert!(resets(&mut done.chip).is_empty());
    let w = warnings(&mut done.chip);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("VDD fell below 2.7 V"), "{w:?}");
}

#[test]
fn the_bootloader_turns_the_analog_brown_out_reset_on() {
    let done = exec(&[Op::Read(BROWN_OUT)], Boot::Bootloader);
    assert_eq!(done.reads[0].1, BROWN_OUT_RESET | ANA_RST_EN);
}

#[test]
fn after_the_bootloader_a_vdd_dip_resets_the_chip_until_vdd_is_up() {
    let code = report(&[], false);
    let mut chip = chip(&code, Boot::Bootloader);
    chip.set_initial_input(9, true);
    chip.set_input(VDD_INPUT, false, 200_000);
    chip.set_input(VDD_INPUT, true, 300_000);
    run_to(&mut chip, 500_000);
    let all = events(&mut chip);
    let got: Vec<_> = all.iter().filter(|(_, e)| e.starts_with("reset")).collect();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        (200_000..200_000 + 2 * BOOTED).contains(&got[0].0),
        "{got:?}"
    );
    assert_eq!(got[0].1, "reset: brown-out chip reset (cause 0x01)");
    let bytes = uart(&mut chip);
    assert_eq!(bytes.len(), 6);
    assert_eq!(bytes[3..5], [1, 1], "RAM lost; Table 6.1-1's 0x01");
    let fourth = all
        .iter()
        .filter(|(_, e)| e.starts_with("UART0 sent"))
        .nth(3);
    assert!(fourth.unwrap().0 > 300_000, "held until VDD is up");
}

#[test]
fn the_brown_out_reset_follows_ena_ana_rst_en_rst_ena_and_rst_sel() {
    // (BROWN_OUT written, the second start's counter and cause, or no second start.)
    let cases = [
        (ENA | ANA_RST_EN, Some((1, 0x01))),
        (ENA | RST_ENA | RST_SEL, Some((1, 0x01))),
        // RST_SEL 0: a system reset (Register 9.48), which keeps the RAM.
        (ENA | RST_ENA, Some((2, 0x0F))),
        (ANA_RST_EN | RST_ENA, None),
        (ENA, None),
    ];
    for (config, second) in cases {
        let code = report(&[(BROWN_OUT, config)], false);
        let mut chip = chip(&code, Boot::Bare);
        chip.set_input(VDD_INPUT, false, 200_000);
        chip.set_input(VDD_INPUT, true, 300_000);
        run_to(&mut chip, 500_000);
        let bytes = uart(&mut chip);
        match second {
            Some((count, cause)) => {
                assert_eq!(bytes.len(), 6, "0x{config:08x}: {bytes:?}");
                assert_eq!(bytes[3..5], [count, cause], "0x{config:08x}");
            }
            None => assert_eq!(bytes.len(), 3, "0x{config:08x}: {bytes:?}"),
        }
    }
    // The system reset's event.
    let mut chip = chip(&report(&[(BROWN_OUT, ENA | RST_ENA)], false), Boot::Bare);
    chip.set_input(VDD_INPUT, false, 200_000);
    run_to(&mut chip, 250_000);
    let got = resets(&mut chip);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1, "reset: brown-out system reset (cause 0x0f)");
    assert_eq!(chip.next_step(), None, "held while VDD is low");
}

#[test]
fn the_brown_out_interrupt_is_warned_of() {
    let mut done = exec(&[Op::Write(RTC_INT_ENA, 1 << 9)], Boot::Bare);
    let w = warnings(&mut done.chip);
    assert!(w.iter().any(|w| w.contains("brown-out interrupt")), "{w:?}");
}

#[test]
fn a_core_waiting_in_wfi_wakes_for_an_en_reset() {
    let code = report(&[], true);
    let (low, high) = (100_000, 130_000);
    let mut chip = pulsed(&code, Boot::Bare, low, high);
    run_to(&mut chip, 50_000);
    assert!(chip.hart().waiting());
    assert_eq!(chip.next_step(), Some(low + T_RST));
    run_to(&mut chip, 300_000);
    let got = resets(&mut chip);
    assert_eq!(got.len(), 1);
    assert!(
        (low + T_RST..low + T_RST + BARE).contains(&got[0].0),
        "{got:?}"
    );
    assert_eq!(uart(&mut chip).len(), 6);
}

#[test]
fn an_en_pulse_given_to_a_snapshot_behind_the_run_gives_the_run_that_knew_it() {
    let code = report(&GPIO4_HIGH, false);
    let (low, high) = (100_000, 130_000);
    let mut ahead = chip(&code, Boot::Bare);
    ahead.set_initial_input(9, true);
    run_to(&mut ahead, 50_000);
    let mut out = Vec::new();
    ahead.take_events(&mut out);
    let first_changes = changes(&mut ahead);
    let first_bytes = uart(&mut ahead);
    let mut snapshot = ahead.clone();
    run_to(&mut ahead, 300_000);
    snapshot.set_input(EN, false, low);
    snapshot.set_input(EN, true, high);
    run_to(&mut snapshot, 300_000);
    let mut knew = pulsed(&code, Boot::Bare, low, high);
    run_to(&mut knew, 300_000);
    let mut all = first_changes;
    all.extend(changes(&mut snapshot));
    assert_eq!(all.iter().filter(|c| c.pin == 4).count(), 5, "{all:?}");
    assert_eq!(all, changes(&mut knew));
    let mut bytes = first_bytes;
    bytes.extend(uart(&mut snapshot));
    assert_eq!(bytes, uart(&mut knew));
    assert_eq!(resets(&mut snapshot), resets(&mut knew));
}

#[test]
fn en_low_for_50_us_while_a_system_reset_holds_makes_it_a_chip_reset() {
    // A brown-out system reset (RST_ENA, RST_SEL 0) holds the chip while VDD is low;
    // EN low for 60 µs meanwhile: the start at VDD's return is a chip reset's.
    let code = report(&[(BROWN_OUT, ENA | RST_ENA)], false);
    let mut chip = chip(&code, Boot::Bare);
    chip.set_input(VDD_INPUT, false, 200_000);
    chip.set_input(EN, false, 220_000);
    chip.set_input(EN, true, 220_000 + 28_800);
    chip.set_input(VDD_INPUT, true, 300_000);
    run_to(&mut chip, 500_000);
    let bytes = uart(&mut chip);
    assert_eq!(bytes.len(), 6, "{bytes:?}");
    assert_eq!(bytes[3..5], [1, 0x01], "RAM lost, a chip reset's cause");
}

#[test]
fn an_en_reset_due_at_an_instructions_start_holds_the_chip_there() {
    let code = report(&[], false);
    // Where the instructions start, the chip running alone.
    let mut alone = chip(&code, Boot::Bare);
    alone.set_initial_input(9, true);
    let mut starts = Vec::new();
    while Mcu::now(&alone) < 140_000 {
        starts.push(Mcu::now(&alone));
        step(&mut alone);
    }
    let due = *starts.iter().find(|&&t| t >= 130_000).unwrap();
    let mut chip = pulsed(&code, Boot::Bare, due - T_RST, due + 10_000);
    run_to(&mut chip, 200_000);
    let got = resets(&mut chip);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        got[0].0, due,
        "the reset at the instruction's start, not after it"
    );
}

#[test]
fn of_an_en_reset_and_a_brown_out_both_coming_the_first_acts() {
    // EN low from 150 000 (a reset due at 174 000); VDD below 2.7 V at 160 000.
    let code = report(&[(BROWN_OUT, ENA | ANA_RST_EN)], false);
    let mut chip = pulsed(&code, Boot::Bare, 150_000, 400_000);
    chip.set_input(VDD_INPUT, false, 160_000);
    chip.set_input(VDD_INPUT, true, 300_000);
    run_to(&mut chip, 200_000);
    let got = resets(&mut chip);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!((160_000..160_000 + 2 * BARE).contains(&got[0].0), "{got:?}");
    assert_eq!(got[0].1, "reset: brown-out chip reset (cause 0x01)");
}

#[test]
fn a_short_en_pulse_while_a_system_reset_holds_leaves_it_a_system_reset() {
    // EN low for 20 µs while a brown-out system reset holds, the chip run in pieces
    // (as a circuit runs it): the start at VDD's return keeps the RAM and 0x0F.
    let code = report(&[(BROWN_OUT, ENA | RST_ENA)], false);
    let mut chip = chip(&code, Boot::Bare);
    chip.set_input(VDD_INPUT, false, 200_000);
    chip.set_input(EN, false, 220_000);
    chip.set_input(EN, true, 220_000 + 9_600);
    chip.set_input(VDD_INPUT, true, 300_000);
    for until in [210_000, 225_000, 240_000, 280_000, 500_000] {
        run_to(&mut chip, until);
    }
    let bytes = uart(&mut chip);
    assert_eq!(bytes.len(), 6, "{bytes:?}");
    assert_eq!(bytes[3..5], [2, 0x0F], "RAM kept, a system reset's cause");
}

#[test]
fn an_en_reset_given_ahead_after_a_system_reset_lets_go_comes_at_its_time() {
    // A system reset held to 300 000; EN low from 400 000 for 60 µs, known ahead: the
    // restart at 300 000 is still the system reset's, the EN reset a chip reset later.
    let code = report(&[(BROWN_OUT, ENA | RST_ENA)], false);
    let mut chip = chip(&code, Boot::Bare);
    chip.set_input(VDD_INPUT, false, 200_000);
    chip.set_input(VDD_INPUT, true, 300_000);
    chip.set_input(EN, false, 400_000);
    chip.set_input(EN, true, 400_000 + 28_800);
    run_to(&mut chip, 600_000);
    let bytes = uart(&mut chip);
    assert_eq!(bytes.len(), 9, "{bytes:?}");
    assert_eq!(bytes[3..5], [2, 0x0F], "the system reset's start");
    assert_eq!(bytes[6..8], [1, 0x01], "the EN reset's start");
}

#[test]
fn a_long_en_pulse_then_a_short_one_while_a_system_reset_holds_make_a_chip_reset() {
    // 62.5 µs low (a reset), then 10 µs low, both while VDD is low, the chip run in
    // pieces past both: the first still counts at the release.
    let code = report(&[(BROWN_OUT, ENA | RST_ENA)], false);
    let mut chip = chip(&code, Boot::Bare);
    chip.set_input(VDD_INPUT, false, 200_000);
    chip.set_input(EN, false, 210_000);
    chip.set_input(EN, true, 240_000);
    chip.set_input(EN, false, 250_000);
    chip.set_input(EN, true, 255_000);
    chip.set_input(VDD_INPUT, true, 300_000);
    for until in [205_000, 270_000, 280_000, 500_000] {
        run_to(&mut chip, until);
    }
    let bytes = uart(&mut chip);
    assert_eq!(bytes.len(), 6, "{bytes:?}");
    assert_eq!(bytes[3..5], [1, 0x01], "RAM lost, a chip reset's cause");
}
