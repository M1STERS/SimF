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
const RTC_INT_RAW: u32 = 0x6000_8044;
const RTC_INT_CLR: u32 = 0x6000_804C;
/// INT_*_RTC's brown-out bit (Registers 9.14–9.17).
const BROWN_OUT_INT: u32 = 1 << 9;
const INTMTX: u32 = 0x600C_2000;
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
        // RST_SEL 0: a chip reset; 1: a system reset, which keeps the RAM (§9.3.4.3 and
        // ESP-IDF's BROWNOUT_RESET_LEVEL_CHIP 0 and _SYSTEM 1; Register 9.48 has them
        // the other way round).
        (ENA | RST_ENA, Some((1, 0x01))),
        (ENA | RST_ENA | RST_SEL, Some((2, 0x0F))),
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
    let mut chip = chip(
        &report(&[(BROWN_OUT, ENA | RST_ENA | RST_SEL)], false),
        Boot::Bare,
    );
    chip.set_input(VDD_INPUT, false, 200_000);
    run_to(&mut chip, 250_000);
    let got = resets(&mut chip);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1, "reset: brown-out system reset (cause 0x0f)");
    assert_eq!(chip.next_step(), None, "held while VDD is low");
}

/// INT_RAW's brown-out bit at each read of `ops`, with the read's time, on a bare chip
/// whose VDD falls below 2.7 V and comes back as `vdd` says.
fn brown_out_raw(ops: &[Op], vdd: &[(bool, Ticks)]) -> Vec<(Ticks, bool)> {
    let mut done = exec_on(ops, |f| {
        let mut chip = Esp32c3::new(f, Boot::Bare).unwrap();
        for &(up, at) in vdd {
            chip.set_input(VDD_INPUT, up, at);
        }
        chip
    });
    assert!(resets(&mut done.chip).is_empty());
    let w = warnings(&mut done.chip);
    assert!(!w.iter().any(|w| w.contains("interrupt")), "{w:?}");
    done.reads
        .iter()
        .map(|&(t, v)| (t, v & BROWN_OUT_INT != 0))
        .collect()
}

#[test]
fn a_fall_of_vdd_sets_the_brown_out_interrupts_raw_bit_whatever_int_ena_is() {
    // SimF's ruling (the TRM does not say what sets INT_RAW bit 9): VDD falling below
    // 2.7 V with ENA set. The resets are off; INT_ENA is 0.
    let reads = || (0..60).map(|_| Op::Read(RTC_INT_RAW));
    let vdd = [(false, 2_000), (true, 3_000)];
    let mut ops = vec![Op::Write(BROWN_OUT, ENA)];
    ops.extend(reads());
    let raw = brown_out_raw(&ops, &vdd);
    for &(t, set) in &raw {
        assert_eq!(set, t >= 2_000, "at {t}");
    }
    assert!(
        raw[0].0 < 2_000 && raw[59].0 > 3_000,
        "VDD's return clears nothing"
    );
    // With ENA clear, nothing.
    ops[0] = Op::Write(BROWN_OUT, 0);
    assert!(brown_out_raw(&ops, &vdd).iter().all(|r| !r.1));
}

#[test]
fn int_clr_clears_the_brown_out_interrupt_until_the_next_fall() {
    // Low from 500 to 3 000 and again from 5 000. Cleared while VDD is still low, the bit
    // stays clear until the second fall.
    let mut ops = vec![
        Op::Write(BROWN_OUT, ENA),
        Op::Nop(30),
        Op::Read(RTC_INT_RAW),
        Op::Write(RTC_INT_CLR, BROWN_OUT_INT),
    ];
    ops.extend((0..80).map(|_| Op::Read(RTC_INT_RAW)));
    let raw = brown_out_raw(&ops, &[(false, 500), (true, 3_000), (false, 5_000)]);
    assert!(raw[0].1 && raw[0].0 < 1_500, "{:?}", raw[0]);
    for &(t, set) in &raw[1..] {
        assert_eq!(set, t >= 5_000, "at {t}");
    }
    assert!(raw[1].0 < 3_000 && raw[80].0 > 5_000);
}

#[test]
fn turning_the_detector_on_with_vdd_already_low_sets_the_brown_out_interrupt() {
    let ops = [
        Op::Write(BROWN_OUT, 0),
        Op::Nop(30),
        Op::Read(RTC_INT_RAW),
        Op::Write(BROWN_OUT, ENA),
        Op::Read(RTC_INT_RAW),
    ];
    let raw = brown_out_raw(&ops, &[(false, 500)]);
    assert_eq!([raw[0].1, raw[1].1], [false, true]);
}

/// UART0 sends a byte, whose events come while `nop`s pass.
const SEND: [Op; 4] = [
    Op::Write(UART0 + 0x78, 0x0370_0000),
    Op::Write(UART0 + 0x14, 2),
    Op::Write(UART0, 0x55),
    Op::Nop(40),
];

#[test]
fn another_peripherals_events_set_no_brown_out_interrupt() {
    // VDD low from 500. The detector on, its bit cleared: not set again.
    let mut ops = vec![
        Op::Write(BROWN_OUT, ENA),
        Op::Nop(30),
        Op::Read(RTC_INT_RAW),
        Op::Write(RTC_INT_CLR, BROWN_OUT_INT),
    ];
    ops.extend(SEND);
    ops.push(Op::Read(RTC_INT_RAW));
    let raw = brown_out_raw(&ops, &[(false, 500)]);
    assert_eq!([raw[0].1, raw[1].1], [true, false]);
    // The detector off: never set.
    let mut ops = vec![Op::Write(BROWN_OUT, 0)];
    ops.extend(SEND);
    ops.push(Op::Read(RTC_INT_RAW));
    assert!(!brown_out_raw(&ops, &[(false, 500)])[0].1);
}

#[test]
fn the_detector_turned_off_and_on_again_sees_vdd_afresh() {
    // Still low when it is turned on again: set again.
    let ops = [
        Op::Write(BROWN_OUT, ENA),
        Op::Nop(30),
        Op::Write(BROWN_OUT, 0),
        Op::Write(RTC_INT_CLR, BROWN_OUT_INT),
        Op::Read(RTC_INT_RAW),
        Op::Write(BROWN_OUT, ENA),
        Op::Read(RTC_INT_RAW),
    ];
    let raw = brown_out_raw(&ops, &[(false, 500)]);
    assert_eq!([raw[0].1, raw[1].1], [false, true]);
    // A dip while it is off, over when it is turned on: not seen.
    let mut ops = vec![
        Op::Write(BROWN_OUT, 0),
        Op::Nop(60),
        Op::Write(BROWN_OUT, ENA),
    ];
    ops.extend(SEND);
    ops.push(Op::Read(RTC_INT_RAW));
    assert!(!brown_out_raw(&ops, &[(false, 500), (true, 900)])[0].1);
}

/// Two starts with VDD low from 500 on. The first (cause 1) sees it fall, clears the
/// interrupt's bit and lets the RTC watchdog's stage 0 (2 << 1 cycles of RC_SLOW_CLK)
/// reset the chip by `action`; the second reads INT_RAW. The register's reset has the
/// detector on, its resets off. The second start's cause, and whether the bit is set.
fn raw_after_a_reset(action: u32) -> (u32, bool) {
    let mut code = vec![addi(0, 0, 0); 40];
    code.extend(li(5, RTC_INT_RAW));
    code.push(lw(7, 5, 0));
    code.extend(li(5, RESET_STATE));
    code.push(lw(9, 5, 0));
    code.push(andi(9, 9, 0x3f));
    code.extend(li(8, 1));
    code.push(beq(9, 8, 8));
    code.push(jal(0, 0));
    for (a, v) in [
        (RTC_INT_CLR, BROWN_OUT_INT),
        (0x6000_80A8, 0x50D8_3AA1),
        (0x6000_8094, 2),
        (0x6000_8090, 1 << 31 | action << 28),
    ] {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(sw(6, 5, 0));
    }
    code.push(jal(0, 0));
    let mut chip = chip(&code, Boot::Bare);
    chip.set_input(VDD_INPUT, false, 500);
    run_to(&mut chip, 18_000);
    assert_eq!(resets(&mut chip).len(), 1);
    (chip.hart().x(9), chip.hart().x(7) & BROWN_OUT_INT != 0)
}

#[test]
fn a_reset_of_rtc_cntl_restarts_the_detector_and_a_core_reset_does_not() {
    assert_eq!(raw_after_a_reset(4), (0x10, true), "system reset");
    assert_eq!(raw_after_a_reset(3), (0x09, false), "core reset");
}

/// The brown-out interrupt through source 27 to CPU interrupt 1, the resets off, then a
/// wait in WFI, on a bare chip with interrupts enabled.
fn waiting_for_a_brown_out() -> Esp32c3 {
    let ops = [
        Op::Write(INTMTX + 4 * 27, 1),
        Op::Write(INTMTX + 0x114 + 4, 1),
        Op::Write(INTMTX + 0x104, 1 << 1),
        Op::Write(BROWN_OUT, ENA),
        Op::Write(RTC_INT_ENA, BROWN_OUT_INT),
    ];
    let (code, _, _) = ops_code(&ops, End::Wfi);
    let mut chip = chip(&code, Boot::Bare);
    chip.hart_mut().set_csr(simf_riscv::csr::MSTATUS, 1 << 3);
    chip
}

#[test]
fn a_brown_out_interrupts_through_source_27_also_from_wfi() {
    let mut chip = waiting_for_a_brown_out();
    chip.set_input(VDD_INPUT, false, 5_000);
    run_to(&mut chip, 4_000);
    assert!(chip.hart().waiting());
    // The controller's 4 cycles after the fall; the core looks at its next cycle.
    assert_eq!(chip.next_step(), Some(5_000 + 4 * BARE));
    run_to(&mut chip, 5_000 + 4 * BARE);
    let at = Mcu::now(&chip);
    assert_eq!(step(&mut chip).kind, StepKind::Interrupt(1));
    assert_eq!(at, (5_000u64 + 4 * BARE).div_ceil(BARE) * BARE);
}

#[test]
fn a_fall_of_vdd_given_to_a_snapshot_behind_the_run_interrupts_as_if_it_was_known() {
    let mut ahead = waiting_for_a_brown_out();
    run_to(&mut ahead, 3_000);
    let mut snapshot = ahead.clone();
    run_to(&mut ahead, 20_000);
    snapshot.set_input(VDD_INPUT, false, 5_000);
    let mut knew = waiting_for_a_brown_out();
    knew.set_input(VDD_INPUT, false, 5_000);
    for chip in [&mut snapshot, &mut knew] {
        run_to(chip, 5_000 + 4 * BARE);
        assert_eq!(step(chip).kind, StepKind::Interrupt(1));
    }
    assert_eq!(Mcu::now(&snapshot), Mcu::now(&knew));
}

#[test]
fn a_fall_that_resets_the_chip_leaves_no_brown_out_interrupt_after_it() {
    // After the bootloader a fall resets the chip, held until VDD is up: its detector
    // starts afresh there.
    let mut code = li(5, RTC_INT_RAW).to_vec();
    code.push(lw(7, 5, 0));
    code.push(jal(0, 0));
    let mut chip = chip(&code, Boot::Bootloader);
    chip.set_initial_input(9, true);
    chip.set_input(VDD_INPUT, false, 200_000);
    chip.set_input(VDD_INPUT, true, 300_000);
    run_to(&mut chip, 400_000);
    assert_eq!(resets(&mut chip).len(), 1);
    assert_eq!(chip.hart().x(7) & BROWN_OUT_INT, 0);
}

#[test]
fn a_brown_out_reset_that_would_wait_rst_wait_is_warned_of_once() {
    // RST_ENA's reset waits RST_WAIT cycles, of a clock the TRM does not name: SimF
    // resets at once. The analog reset (ANA_RST_EN), as the bootloader sets it, does not
    // wait.
    let warned = |config: u32| {
        // Again with another wait.
        let other = config & !(1 << 16);
        let ops = [Op::Write(BROWN_OUT, config), Op::Write(BROWN_OUT, other)];
        let mut done = exec(&ops, Boot::Bare);
        warnings(&mut done.chip)
            .iter()
            .filter(|w| w.contains("RST_WAIT"))
            .count()
    };
    const WAIT: u32 = 0x3FF << 16;
    assert_eq!(warned(ENA | RST_ENA | WAIT), 1);
    assert_eq!(warned(ENA | RST_ENA), 0, "no wait asked for");
    assert_eq!(warned(ENA | RST_ENA | ANA_RST_EN | WAIT), 0);
    assert_eq!(warned(ENA | WAIT), 0);
    assert_eq!(warned(RST_ENA | WAIT), 0);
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
    // A brown-out system reset (RST_ENA, RST_SEL 1) holds the chip while VDD is low;
    // EN low for 60 µs meanwhile: the start at VDD's return is a chip reset's.
    let code = report(&[(BROWN_OUT, ENA | RST_ENA | RST_SEL)], false);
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
    let code = report(&[(BROWN_OUT, ENA | RST_ENA | RST_SEL)], false);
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
    let code = report(&[(BROWN_OUT, ENA | RST_ENA | RST_SEL)], false);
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
    let code = report(&[(BROWN_OUT, ENA | RST_ENA | RST_SEL)], false);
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

// A reset while the ROM's `ets_delay_us` runs (12c): the delay is cut there.

const ETS_DELAY_US: u32 = 0x4000_0050;
const UART_TX_ONE_CHAR: u32 = 0x4000_0068;
/// 100 ms, in microseconds and in ticks.
const DELAY_US: u32 = 100_000;
const DELAY: Ticks = 48_000_000;

/// `prefix`'s stores, then 40 bytes on UART0 at its rate from reset or the bootloader (3
/// ms and more of them), then `ets_delay_us(100 000)` and a spin; and the number of steps
/// before the delay's.
fn delaying(prefix: &[(u32, u32)]) -> (Vec<u32>, usize) {
    let mut code = Vec::new();
    let fifo = (UART0, 0x55);
    for &(a, v) in prefix.iter().chain([&fifo; 40]) {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(sw(6, 5, 0));
    }
    code.extend(li(10, DELAY_US));
    code.extend(li(5, ETS_DELAY_US));
    code.push(jalr(1, 5, 0));
    let steps = code.len();
    code.push(jal(0, 0));
    (code, steps)
}

/// Runs a chip on `delaying`'s program into the delay and through its step: the delay's
/// start and the step's end.
fn through_the_delay(chip: &mut Esp32c3, steps: usize) -> (Ticks, Ticks) {
    retire(chip, steps);
    let start = Mcu::now(chip);
    step(chip);
    (start, Mcu::now(chip))
}

/// The last change of UART0's TXD.
fn last_txd(chip: &mut Esp32c3) -> Ticks {
    let all = changes(chip);
    all.iter().rfind(|c| c.pin == 21).unwrap().ticks
}

#[test]
fn an_en_reset_ends_a_rom_delay_at_its_tick() {
    // EN low from 1.25 ms, for good: the reset 50 µs later, in the delay, UART0 sending.
    let (code, steps) = delaying(&[]);
    let low = 600_000;
    let mut chip = common::chip(&code, Boot::Bare);
    chip.set_input(EN, false, low);
    let (start, end) = through_the_delay(&mut chip, steps);
    assert!(start < low, "{start}");
    assert_eq!(end, (low + T_RST).div_ceil(BARE) * BARE);
    run_to(&mut chip, 2 * DELAY);
    let got = resets(&mut chip);
    assert_eq!(
        got,
        [(end, "reset: chip reset, EN low (cause 0x01)".into())]
    );
    // TXD changes no more after it.
    assert!(last_txd(&mut chip) <= end);
    // Without the reset the delay lasts its time, and UART0 sends on.
    let mut chip = common::chip(&code, Boot::Bare);
    let (start, end) = through_the_delay(&mut chip, steps);
    assert_eq!(end - start, DELAY);
    assert!(last_txd(&mut chip) > low + T_RST);
}

#[test]
fn an_en_pulse_during_a_rom_delay_resets_the_chip_in_a_circuit() {
    // The chip runs the whole delay ahead of the solver, which then meets EN's pulse (60
    // µs, at 1.25 ms): it goes back, and the delay ends at the reset.
    use simf_core::elements::{Resistor, VoltageSource};
    use simf_core::waveform::{PiecewiseLinear, SourceValue, Waveform};
    use simf_core::{Circuit, NodeId, Simulator, Transient};
    use simf_esp32c3::electrical::{Nodes, wiring};
    use simf_mcu::McuSystem;
    let (code, _) = delaying(&[]);
    let (low, high) = (1.25e-3, 1.31e-3);
    let mut c = Circuit::new();
    let (vdd, en) = (c.node("vdd"), c.node("en"));
    let pulse = [
        (0.0, 3.3),
        (low, 3.3),
        (low + 1e-9, 0.0),
        (high, 0.0),
        (high + 1e-9, 3.3),
    ];
    let pulse = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: pulse.to_vec(),
    }));
    for (name, node, value) in [("VDD", vdd, SourceValue::dc(3.3)), ("VEN", en, pulse)] {
        c.add_device(VoltageSource::with_value(name, node, NodeId::GROUND, value).unwrap())
            .unwrap();
    }
    let gpio: Vec<NodeId> = (0..GPIOS).map(|k| c.node(&format!("gpio{k}"))).collect();
    for (k, &node) in gpio.iter().enumerate() {
        c.add_device(Resistor::new(format!("R{k}"), node, NodeId::GROUND, 1e6).unwrap())
            .unwrap();
    }
    let nodes = Nodes {
        gpio: gpio.try_into().unwrap(),
        en,
        vdd,
        ground: NodeId::GROUND,
    };
    let system = McuSystem::new(chip(&code, Boot::Bare), wiring("U1", &nodes)).unwrap();
    for device in system.devices().unwrap() {
        c.add_device(device).unwrap();
    }
    c.add_subsystem(Box::new(system));
    let data = Simulator::new(c)
        .unwrap()
        .transient(&Transient::new(0.0, 2e-3))
        .unwrap();
    let resets: Vec<f64> = data
        .events
        .iter()
        .filter(|e| e.what.contains("reset: chip reset, EN low"))
        .map(|e| e.time)
        .collect();
    assert_eq!(resets.len(), 1, "{resets:?}");
    // EN crosses 0.25 VDD 0.75 ns into its fall; tRST later, to the CPU's cycle.
    let late = resets[0] - (low + 0.75e-9 + 50e-6);
    assert!((-3e-9..60e-9).contains(&late), "{late:e} s late");
    // It starts again: UART0 sends on after EN's rise.
    assert!(
        data.events
            .iter()
            .any(|e| e.time > high && e.what.contains("UART0 sent")),
        "{:?}",
        data.events.last()
    );
}

#[test]
fn an_en_reset_ends_uart_tx_flush_at_its_tick() {
    // 40 bytes at UART0's rate from reset: over 3 ms to wait for.
    let mut code = Vec::new();
    for _ in 0..40 {
        code.extend(li(5, UART0));
        code.extend(li(6, 0x55));
        code.push(sw(6, 5, 0));
    }
    code.extend(li(10, 0));
    code.extend(li(5, 0x4000_0080));
    code.push(jalr(1, 5, 0));
    let steps = code.len();
    code.push(jal(0, 0));
    let low = 600_000;
    let mut chip = common::chip(&code, Boot::Bare);
    let mut whole = chip.clone();
    chip.set_input(EN, false, low);
    let (start, end) = through_the_delay(&mut chip, steps);
    assert!(start < low, "{start}");
    assert_eq!(end, (low + T_RST).div_ceil(BARE) * BARE);
    let (_, end) = through_the_delay(&mut whole, steps);
    assert!(end > 1_440_000, "{end}");
}

#[test]
fn an_en_reset_ends_uart_tx_one_chars_wait_for_room() {
    // UART0's FIFO (128 bytes) filled at its slowest divider, then one character more.
    let mut code = Vec::new();
    code.extend(li(5, UART0 + 0x14));
    code.extend(li(6, 0xFFF));
    code.push(sw(6, 5, 0));
    code.extend(li(5, UART0));
    code.extend(li(6, 0x55));
    code.extend([sw(6, 5, 0); 129]);
    code.extend(li(10, 0x55));
    code.extend(li(5, UART_TX_ONE_CHAR));
    code.push(jalr(1, 5, 0));
    let steps = code.len();
    code.push(jal(0, 0));
    let low = 20_000;
    let mut chip = common::chip(&code, Boot::Bare);
    let mut whole = chip.clone();
    chip.set_input(EN, false, low);
    let reset = (low + T_RST).div_ceil(BARE) * BARE;
    let (start, end) = through_the_delay(&mut chip, steps);
    assert!(start < low, "{start}");
    assert_eq!(end, reset);
    run_to(&mut chip, 2 * reset);
    assert_eq!(resets(&mut chip).len(), 1);
    let (_, end) = through_the_delay(&mut whole, steps);
    assert!(end > reset, "{end}");
}

#[test]
fn a_brown_out_ends_a_rom_delay_at_its_tick() {
    let (code, steps) = delaying(&[]);
    let mut chip = common::chip(&code, Boot::Bootloader);
    chip.set_initial_input(9, true);
    chip.set_input(VDD_INPUT, false, 700_001);
    chip.set_input(VDD_INPUT, true, 900_000);
    let (_, end) = through_the_delay(&mut chip, steps);
    assert_eq!(end, 700_001u64.div_ceil(BOOTED) * BOOTED);
    run_to(&mut chip, 1_000_000);
    let got = resets(&mut chip);
    assert_eq!(
        got,
        [(end, "reset: brown-out chip reset (cause 0x01)".into())]
    );
    // It starts again at VDD's return, its first instruction there.
    assert!(Mcu::now(&chip) < 1_000_000 + DELAY);
}

#[test]
fn a_brown_out_with_no_reset_does_not_shorten_a_rom_delay() {
    let (code, steps) = delaying(&[(BROWN_OUT, ENA)]);
    let mut chip = common::chip(&code, Boot::Bare);
    chip.set_input(VDD_INPUT, false, 700_000);
    let (start, end) = through_the_delay(&mut chip, steps);
    assert_eq!(end - start, DELAY);
}

#[test]
fn the_rtc_watchdogs_reset_ends_a_rom_delay_at_its_tick() {
    // Stage 0 a system reset (action 4) after 200 << 1 cycles of RC_SLOW_CLK, 2.9 ms.
    let (code, steps) = delaying(&[
        (0x6000_80A8, 0x50D8_3AA1),
        (0x6000_8094, 200),
        (0x6000_8090, 1 << 31 | 4 << 28),
    ]);
    let mut chip = common::chip(&code, Boot::Bare);
    let (_, end) = through_the_delay(&mut chip, steps);
    let got = resets(&mut chip);
    assert_eq!(got.len(), 1, "{got:?}");
    let at = got[0].0;
    assert!(at > 1_400_000 && at < 1_450_000, "{at}");
    assert_eq!(end, at.div_ceil(BARE) * BARE);
    assert!(last_txd(&mut chip) <= at);
    // The program starts again from there: its first instruction is the next step.
    step(&mut chip);
    assert_eq!(chip.hart().pc(), CODE + 4);
}

#[test]
fn an_en_pulse_given_to_a_snapshot_before_a_rom_delay_gives_the_run_that_knew_it() {
    let (code, steps) = delaying(&[]);
    let (low, high) = (600_000, 700_000);
    let mut ahead = common::chip(&code, Boot::Bare);
    ahead.set_initial_input(9, true);
    retire(&mut ahead, steps);
    let mut snapshot = ahead.clone();
    step(&mut ahead);
    assert!(Mcu::now(&ahead) > DELAY);
    snapshot.set_input(EN, false, low);
    snapshot.set_input(EN, true, high);
    let mut knew = pulsed(&code, Boot::Bare, low, high);
    run_to(&mut snapshot, 1_000_000);
    run_to(&mut knew, 1_000_000);
    assert_eq!(events(&mut snapshot), events(&mut knew));
    assert_eq!(changes(&mut snapshot), changes(&mut knew));
}
