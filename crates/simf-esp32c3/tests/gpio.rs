//! The GPIO and IO MUX registers (TRM v1.4 chapter 5) seen through the `Mcu` interface:
//! what each pin drives and when, what GPIO_IN reads and when, the matrix's output and
//! input routing, the CPU's dedicated GPIO CSRs, and the warnings.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, GPIOS};
use simf_mcu::{Change, Drive, Mcu, Ticks};
use simf_riscv::{StepKind, asm};

const GPIO: u32 = 0x6000_4000;
const OUT: u32 = GPIO + 0x04;
const OUT_W1TS: u32 = GPIO + 0x08;
const OUT_W1TC: u32 = GPIO + 0x0C;
const ENABLE: u32 = GPIO + 0x20;
const ENABLE_W1TS: u32 = GPIO + 0x24;
const ENABLE_W1TC: u32 = GPIO + 0x28;
const IN: u32 = GPIO + 0x3C;
const CLOCK_GATE: u32 = GPIO + 0x62C;
const GPIO_DATE: u32 = GPIO + 0x6FC;

const IO_MUX: u32 = 0x6000_9000;
const PIN_CTRL: u32 = IO_MUX;
const MUX_DATE: u32 = IO_MUX + 0xFC;

/// USB_SERIAL_JTAG_CONF0_REG (Register 30.2): reset 0x4200, USB_PAD_ENABLE and DP_PULLUP.
const USB_CONF0: u32 = 0x6004_3018;

/// GPIO_PINn_REG.
fn pin(n: u32) -> u32 {
    GPIO + 0x74 + 4 * n
}
/// GPIO_FUNCy_IN_SEL_CFG_REG.
fn in_sel(y: u32) -> u32 {
    GPIO + 0x154 + 4 * y
}
/// GPIO_FUNCn_OUT_SEL_CFG_REG.
fn out_sel(n: u32) -> u32 {
    GPIO + 0x554 + 4 * n
}
/// IO_MUX_GPIOn_REG.
fn mux(n: u32) -> u32 {
    IO_MUX + 0x04 + 4 * n
}

// IO_MUX_GPIOn_REG's fields.
const FUN_WPD: u32 = 1 << 7;
const FUN_WPU: u32 = 1 << 8;
const FUN_IE: u32 = 1 << 9;
const fn fun_drv(code: u32) -> u32 {
    code << 10
}
const fn mcu_sel(f: u32) -> u32 {
    f << 12
}
const FILTER_EN: u32 = 1 << 15;

// GPIO_PINn_REG's fields.
const PAD_DRIVER: u32 = 1 << 2;
const fn sync2(v: u32) -> u32 {
    v
}
const fn sync1(v: u32) -> u32 {
    v << 3
}

// GPIO_FUNCn_OUT_SEL_CFG_REG's fields.
const SIMPLE: u32 = 0x80;
const OUT_INV: u32 = 1 << 8;
const OEN_SEL: u32 = 1 << 9;
const OEN_INV: u32 = 1 << 10;

/// 20 MHz from reset (Bare): 24 ticks a cycle, and APB_CLK is the CPU's clock.
const CYCLE: Ticks = 24;
/// A `Write` op is 5 instructions; its store is the 5th.
const WRITE: Ticks = 5 * CYCLE;

fn changes(chip: &mut Esp32c3) -> Vec<Change> {
    let mut out = Vec::new();
    chip.take_changes(&mut out);
    out
}

fn pad(out: Option<bool>, strength: u8, pull_up: bool, pull_down: bool) -> Drive {
    Drive::Pad {
        out,
        strength,
        pull_up,
        pull_down,
        strong_pull_up: None,
    }
}

/// A USB pad's drive: as [`pad`], with the USB pull-up of PULLUP_VALUE `value` (0:
/// 2.2 kΩ, 1: 1.1 kΩ) on, if any.
fn usb(out: Option<bool>, strength: u8, pull_down: bool, value: Option<u8>) -> Drive {
    Drive::Pad {
        out,
        strength,
        pull_up: false,
        pull_down,
        strong_pull_up: value,
    }
}

/// What esp-hal's `Output::new` writes for GPIO `n` (`init_gpio`, then the output's
/// configuration and its level), with IO_MUX's FUN_DRV code `drv`.
fn esp_hal_output(n: u32, drv: u32, high: bool) -> Vec<Op> {
    vec![
        Op::Write(ENABLE_W1TC, 1 << n),
        Op::Write(out_sel(n), SIMPLE),
        Op::Write(mux(n), mcu_sel(1) | fun_drv(drv)),
        Op::Write(pin(n), 0),
        Op::Write(if high { OUT_W1TS } else { OUT_W1TC }, 1 << n),
        Op::Write(ENABLE_W1TS, 1 << n),
    ]
}

/// Runs `ops` on a bare chip whose pins read low from before the start, then `inputs`
/// (pin, level, from tick).
fn exec_with(ops: &[Op], inputs: &[(usize, bool, Ticks)]) -> Exec {
    exec_on(ops, |f| {
        let mut chip = Esp32c3::new(f, Boot::Bare).unwrap();
        for p in 0..GPIOS {
            chip.set_initial_input(p, false);
        }
        for &(p, high, at) in inputs {
            chip.set_input(p, high, at);
        }
        chip
    })
}

/// Pin `n`'s drives, in order, from the chip's changes.
fn drives_of(chip: &mut Esp32c3, n: usize) -> Vec<(Ticks, Drive)> {
    changes(chip)
        .into_iter()
        .filter(|c| c.pin == n)
        .map(|c| (c.ticks, c.drive))
        .collect()
}

#[test]
fn the_pins_are_the_mcus_inputs() {
    let chip = chip(&[asm::jal(0, 0)], Boot::Bare);
    // The GPIOs, then EN (tests/power.rs); the inputs add VDD's level.
    assert_eq!(chip.pins(), GPIOS + 1);
    assert_eq!(chip.inputs(), GPIOS + 2, "each pin is read");
}

#[test]
fn the_dates_and_resets_of_the_registers_without_pins() {
    let ops = [
        Op::Read(GPIO_DATE),
        Op::Read(MUX_DATE),
        Op::Read(PIN_CTRL),
        Op::Read(out_sel(0)),
        Op::Read(out_sel(21)),
        Op::Read(OUT),
        Op::Read(ENABLE),
        Op::Read(CLOCK_GATE),
        Op::Read(pin(4)),
        Op::Read(in_sel(6)),
        Op::Read(USB_CONF0),
    ];
    let got: Vec<u32> = exec(&ops, Boot::Bare).reads.iter().map(|r| r.1).collect();
    assert_eq!(
        got,
        [
            0x0200_6130,
            0x0200_6050,
            0x7FF,
            0x80,
            0x80,
            0,
            0,
            1,
            0,
            0,
            0x4200
        ]
    );
}

#[test]
fn io_mux_resets_each_pin_as_table_5_12_1_says() {
    // FUN_DRV 2 but on the USB pins (3); IE and the pulls by the table's reset codes:
    // 0 none, 1 IE, 3 IE and WPU, 4 (GPIO21) WPU with U0TXD's output; GPIO6 (MTCK) has
    // its pull-up while EFUSE_DIS_PAD_JTAG is 0, as in SimF's blank eFuse.
    let ie = 0x0A00;
    let ie_wpu = 0x0B00;
    let none = 0x0800;
    let expected = [
        none, none, ie, ie, ie, ie, ie_wpu, ie, ie, ie_wpu, ie, none, ie_wpu, ie_wpu, ie_wpu,
        ie_wpu, ie_wpu, ie_wpu, 0x0C00, 0x0C00, ie_wpu, 0x0900,
    ];
    let ops: Vec<Op> = (0..GPIOS as u32).map(|n| Op::Read(mux(n))).collect();
    for boot in [Boot::Bare, Boot::Bootloader] {
        let got: Vec<u32> = exec(&ops, boot).reads.iter().map(|r| r.1).collect();
        assert_eq!(got, expected, "{boot:?}");
    }
}

#[test]
fn the_pins_drive_after_reset_as_table_5_12_1_says() {
    let chip = chip(&[asm::jal(0, 0)], Boot::Bare);
    let floating = |s| pad(None, s, false, false);
    let pulled = |s| pad(None, s, true, false);
    let mut expected = vec![floating(2); GPIOS];
    for n in [2, 3, 4, 5] {
        // 10 mA: FUN_DRV code 2 on these pins.
        expected[n] = floating(1);
    }
    for n in [6, 9, 12, 13, 14, 15, 16, 17, 20] {
        expected[n] = pulled(2);
    }
    // The USB pads at 40 mA; D+ (GPIO19) with the USB pull-up of 2.2 kΩ.
    expected[18] = floating(3);
    expected[19] = usb(None, 3, false, Some(0));
    // U0TXD idles high.
    expected[21] = pad(Some(true), 2, true, false);
    let got: Vec<Drive> = (0..GPIOS).map(|n| chip.drive(n)).collect();
    assert_eq!(got, expected);
}

#[test]
fn w1ts_and_w1tc_set_and_clear_out_and_enable() {
    let ops = [
        Op::Write(OUT, 0x0F),
        Op::Write(OUT_W1TS, 0x30),
        Op::Write(OUT_W1TC, 0x03),
        Op::Read(OUT),
        Op::Write(ENABLE_W1TS, 0x0020_0001),
        Op::Write(ENABLE_W1TC, 0x1),
        Op::Read(ENABLE),
        Op::Read(OUT_W1TS),
        // Only the 22 pins' bits are kept.
        Op::Write(OUT, 0xFFFF_FFFF),
        Op::Read(OUT),
    ];
    let got: Vec<u32> = exec(&ops, Boot::Bare).reads.iter().map(|r| r.1).collect();
    assert_eq!(got, [0x3C, 0x0020_0000, 0, 0x003F_FFFF]);
}

#[test]
fn an_output_drives_from_the_end_of_the_store_that_enables_it() {
    // GPIO7: FUN_DRV code 2 is 20 mA there, strength 2.
    let ops = esp_hal_output(7, 2, true);
    let mut chip = exec(&ops, Boot::Bare).chip;
    // The 6th write's store ends at 6 × WRITE.
    assert_eq!(
        changes(&mut chip),
        [Change {
            ticks: 6 * WRITE,
            pin: 7,
            drive: pad(Some(true), 2, false, false),
        }]
    );
    assert_eq!(chip.drive(7), pad(Some(true), 2, false, false));
    assert!(changes(&mut chip).is_empty(), "taken once");
}

#[test]
fn fun_drv_codes_map_to_currents_by_pin() {
    // TRM Table 5.12-1's note: on GPIO2–5, 18 and 19, code 1 is 20 mA and 2 is 10 mA;
    // elsewhere 0, 1, 2, 3 are 5, 10, 20, 40 mA. The strength is the current's index.
    for (n, code, strength) in [
        (4, 0, 0),
        (4, 1, 2),
        (4, 2, 1),
        (4, 3, 3),
        (7, 0, 0),
        (7, 1, 1),
        (7, 2, 2),
        (7, 3, 3),
        (18, 1, 2),
        (19, 2, 1),
        (2, 1, 2),
        (5, 2, 1),
        (21, 1, 1),
    ] {
        let mut ops = esp_hal_output(n, code, false);
        // GPIO18/19: esp-hal takes them from the USB pads first.
        ops.insert(0, Op::Write(USB_CONF0, 0));
        let chip = exec(&ops, Boot::Bare).chip;
        assert_eq!(
            chip.drive(n as usize),
            pad(Some(false), strength, false, false),
            "GPIO{n} code {code}"
        );
    }
}

#[test]
fn the_usb_pads_follow_conf0() {
    // USB_PAD_ENABLE keeps the GPIO matrix off the pads; the D+/D− pull bits pull them.
    let mut ops = esp_hal_output(19, 2, true);
    ops.push(Op::Write(USB_CONF0, 1 << 14 | 1 << 12));
    ops.push(Op::Write(USB_CONF0, 0));
    let mut chip = exec(&ops, Boot::Bare).chip;
    assert_eq!(
        drives_of(&mut chip, 19),
        [
            // esp_hal_output's mux write: FUN_DRV 2 is 10 mA here; D+'s USB pull-up.
            (3 * WRITE, usb(None, 1, false, Some(0))),
            // DP_PULLUP cleared, D−'s pull-down set: GPIO19 is not pulled.
            (7 * WRITE, pad(None, 1, false, false)),
            // The pads are GPIOs: the output drives.
            (8 * WRITE, pad(Some(true), 1, false, false)),
        ]
    );
    // GPIO18 (D−) took DM_PULLDOWN while the pads were USB's.
    let mut chip = exec(&[Op::Write(USB_CONF0, 1 << 14 | 1 << 12)], Boot::Bare).chip;
    assert_eq!(
        drives_of(&mut chip, 18),
        [(WRITE, pad(None, 3, false, true))]
    );
}

#[test]
fn the_usb_pull_ups_are_strong_pull_ups_of_pullup_value_whatever_the_pad_function() {
    // USB_SERIAL_JTAG_CONF0 (Register 30.2): DP_PULLUP (bit 9) on D+ = GPIO19, DM_PULLUP
    // (bit 11) on D− = GPIO18, PULLUP_VALUE (bit 13) 0: 2.2 kΩ, 1: 1.1 kΩ; USB_PAD_ENABLE
    // (bit 14). The pads' own FUN_WPU pulls beside it.
    const DP_PULLUP: u32 = 1 << 9;
    const DM_PULLUP: u32 = 1 << 11;
    const PULLUP_VALUE: u32 = 1 << 13;
    const PAD_ENABLE: u32 = 1 << 14;
    let ops = [
        Op::Write(USB_CONF0, PAD_ENABLE | DP_PULLUP | DM_PULLUP | PULLUP_VALUE),
        Op::Write(USB_CONF0, DP_PULLUP),
        Op::Write(mux(19), mcu_sel(1) | fun_drv(3) | FUN_WPU),
    ];
    let mut chip = exec(&ops, Boot::Bare).chip;
    let mut all = changes(&mut chip);
    let of = |n: usize, all: &mut Vec<Change>| -> Vec<(Ticks, Drive)> {
        all.iter()
            .filter(|c| c.pin == n)
            .map(|c| (c.ticks, c.drive))
            .collect()
    };
    assert_eq!(
        of(19, &mut all),
        [
            (WRITE, usb(None, 3, false, Some(1))),
            // The pad no longer USB's: the pull-up stays, at 2.2 kΩ again.
            (2 * WRITE, usb(None, 3, false, Some(0))),
            // Its own pull-up on too.
            (
                3 * WRITE,
                Drive::Pad {
                    out: None,
                    strength: 3,
                    pull_up: true,
                    pull_down: false,
                    strong_pull_up: Some(0),
                }
            ),
        ]
    );
    assert_eq!(
        of(18, &mut all),
        [
            (WRITE, usb(None, 3, false, Some(1))),
            (2 * WRITE, usb(None, 3, false, None)),
        ]
    );
}

#[test]
fn the_pulls_and_the_strength_change_the_drive_as_written() {
    let mut ops = esp_hal_output(7, 2, true);
    ops.push(Op::Write(mux(7), mcu_sel(1) | fun_drv(0) | FUN_WPU));
    ops.push(Op::Write(
        mux(7),
        mcu_sel(1) | fun_drv(3) | FUN_WPD | FUN_WPU,
    ));
    // Output off: the pulls alone.
    ops.push(Op::Write(ENABLE_W1TC, 1 << 7));
    let mut chip = exec(&ops, Boot::Bare).chip;
    assert_eq!(
        drives_of(&mut chip, 7),
        [
            (6 * WRITE, pad(Some(true), 2, false, false)),
            (7 * WRITE, pad(Some(true), 0, true, false)),
            (8 * WRITE, pad(Some(true), 3, true, true)),
            (9 * WRITE, pad(None, 3, true, true)),
        ]
    );
}

#[test]
fn open_drain_drives_low_or_nothing() {
    let mut ops = esp_hal_output(7, 2, true);
    ops.push(Op::Write(pin(7), PAD_DRIVER));
    ops.push(Op::Write(OUT_W1TC, 1 << 7));
    ops.push(Op::Write(OUT_W1TS, 1 << 7));
    let mut chip = exec(&ops, Boot::Bare).chip;
    let got: Vec<Drive> = drives_of(&mut chip, 7).into_iter().map(|c| c.1).collect();
    assert_eq!(
        got,
        [
            pad(Some(true), 2, false, false),
            pad(None, 2, false, false),
            pad(Some(false), 2, false, false),
            pad(None, 2, false, false),
        ]
    );
}

#[test]
fn the_matrix_inverts_the_value_and_the_enable() {
    let mut ops = esp_hal_output(7, 2, true);
    ops.push(Op::Write(out_sel(7), SIMPLE | OUT_INV));
    ops.push(Op::Write(out_sel(7), SIMPLE | OUT_INV | OEN_SEL | OEN_INV));
    let mut chip = exec(&ops, Boot::Bare).chip;
    let got: Vec<Drive> = drives_of(&mut chip, 7).into_iter().map(|c| c.1).collect();
    assert_eq!(
        got,
        [
            pad(Some(true), 2, false, false),
            pad(Some(false), 2, false, false),
            pad(None, 2, false, false),
        ]
    );
}

#[test]
fn a_gpio_function_0_pin_drives_through_the_matrix() {
    // GPIO8's function 0 is GPIO8 as well (Table 5.12-1): from reset (MCU_SEL 0) the
    // matrix drives it.
    let ops = [Op::Write(OUT_W1TS, 1 << 8), Op::Write(ENABLE_W1TS, 1 << 8)];
    let mut chip = exec(&ops, Boot::Bare).chip;
    assert_eq!(
        drives_of(&mut chip, 8),
        [(2 * WRITE, pad(Some(true), 2, false, false))]
    );
    // GPIO7's function 0 is MTDO (JTAG): the matrix does not reach it.
    let ops = [Op::Write(OUT_W1TS, 1 << 7), Op::Write(ENABLE_W1TS, 1 << 7)];
    let mut chip = exec(&ops, Boot::Bare).chip;
    assert!(drives_of(&mut chip, 7).is_empty());
}

#[test]
fn a_store_that_changes_nothing_is_no_change() {
    let mut ops = esp_hal_output(7, 2, true);
    ops.push(Op::Write(OUT_W1TS, 1 << 7));
    ops.push(Op::Write(mux(7), mcu_sel(1) | fun_drv(2) | FUN_IE));
    let mut chip = exec(&ops, Boot::Bare).chip;
    assert_eq!(drives_of(&mut chip, 7).len(), 1);
}

#[test]
fn a_run_stops_at_a_pins_change() {
    let (code, _, _) = ops_code(&esp_hal_output(7, 2, true), End::Spin);
    let mut chip = chip(&code, Boot::Bare);
    chip.run(1_000_000).unwrap();
    assert_eq!(Mcu::now(&chip), 6 * WRITE, "stopped at the store's end");
    assert_eq!(changes(&mut chip).len(), 1);
}

#[test]
fn gpio_in_reads_a_pin_only_with_fun_ie() {
    // GPIO6 reads after reset (IE set); GPIO0 does not until FUN_IE is set.
    let ops = [
        Op::Read(IN),
        Op::Write(mux(0), mcu_sel(1) | fun_drv(2) | FUN_IE),
        Op::Write(mux(6), mcu_sel(1) | fun_drv(2)),
        Op::Read(IN),
    ];
    let got: Vec<u32> = exec_with(&ops, &[(0, true, 0), (6, true, 0)])
        .reads
        .iter()
        .map(|r| r.1)
        .collect();
    assert_eq!(got, [1 << 6, 1]);
}

#[test]
fn gpio_in_reads_the_level_at_the_start_of_the_load() {
    // The first load starts at 2 cycles (after `li`): a change at its start is read, one
    // a tick later is not.
    let ops = [Op::Read(IN)];
    let read = |at| exec_with(&ops, &[(6, true, at)]).reads[0];
    assert_eq!(read(2 * CYCLE), (2 * CYCLE, 1 << 6));
    assert_eq!(read(2 * CYCLE + 1), (2 * CYCLE, 0));
}

#[test]
fn the_sync_stages_read_the_level_at_apb_edges() {
    // APB is the 20 MHz CPU clock (24 ticks): rising edges at multiples of 24, falling
    // ones 12 later. A stage latches the level a tick before its edge. The load starts
    // at 3 × WRITE + 2 cycles = 408, a rising edge.
    let start = 3 * WRITE + 2 * CYCLE;
    assert_eq!(start % CYCLE, 0);
    let read = |sync: u32, at: Ticks| {
        // 1 write (120) + 10 nops (240) + the load's `li` (48): the load at 408.
        let ops = [Op::Write(pin(6), sync), Op::Nop(10), Op::Read(IN)];
        let e = exec_with(&ops, &[(6, true, at)]);
        assert_eq!(e.reads[0].0, start);
        e.reads[0].1 >> 6 & 1
    };
    // No synchronization: the level at the load's start.
    assert_eq!(read(0, start), 1);
    // One stage on rising edges: the edge at `start` latched the level at start − 1.
    assert_eq!(read(sync1(2), start - 1), 1);
    assert_eq!(read(sync1(2), start), 0);
    // One stage on falling edges: the last falling edge was start − 12.
    assert_eq!(read(sync1(1), start - 13), 1);
    assert_eq!(read(sync1(1), start - 12), 0);
    // The second stage alone, as the first.
    assert_eq!(read(sync2(3), start - 1), 1);
    assert_eq!(read(sync2(3), start), 0);
    // Both on rising edges: the level at the edge before last, start − 24, less a tick.
    assert_eq!(read(sync1(2) | sync2(2), start - 25), 1);
    assert_eq!(read(sync1(2) | sync2(2), start - 24), 0);
    // First on falling, second on rising: the falling edge before start, start − 12.
    assert_eq!(read(sync1(1) | sync2(2), start - 13), 1);
    assert_eq!(read(sync1(1) | sync2(2), start - 12), 0);
}

#[test]
fn the_filter_drops_pulses_of_two_apb_cycles_or_less() {
    // The load at 3 × WRITE + 2 cycles. With FILTER_EN a level is seen once it has
    // held for more than 2 APB cycles (48 ticks): from its start + 48 on.
    let start = 3 * WRITE + 2 * CYCLE;
    let read = |inputs: &[(usize, bool, Ticks)]| {
        let ops = [
            Op::Write(mux(6), FUN_IE | fun_drv(2) | FILTER_EN),
            Op::Nop(10),
            Op::Read(IN),
        ];
        exec_with(&ops, inputs).reads[0].1 >> 6 & 1
    };
    assert_eq!(read(&[(6, true, start - 48)]), 1);
    assert_eq!(read(&[(6, true, start - 47)]), 0);
    // A pulse of 48 ticks is dropped, one of 49 passes (the low after it is not seen
    // yet: it has held only 11 ticks).
    assert_eq!(read(&[(6, true, start - 60), (6, false, start - 12)]), 0);
    assert_eq!(read(&[(6, true, start - 60), (6, false, start - 11)]), 1);
    // A glitch low inside a long high is dropped.
    assert_eq!(
        read(&[
            (6, true, start - 300),
            (6, false, start - 40),
            (6, true, start - 10)
        ]),
        1
    );
}

#[test]
fn the_cpu_gpio_csrs_drive_pins_through_the_matrix() {
    // cpu_gpio_out0 (output signal 28) to GPIO7, its enable from cpu_gpio_oen.
    let mut ops = esp_hal_output(7, 2, false);
    ops.push(Op::Write(out_sel(7), 28));
    let (mut code, _, _) = ops_code(&ops, End::Spin);
    code.pop();
    code.extend([
        asm::addi(5, 0, 1),
        asm::csrrw(0, 0x803, 5), // cpu_gpio_oen bit 0
        asm::csrrw(0, 0x805, 5), // cpu_gpio_out bit 0
        asm::csrrw(0, 0x805, 0),
        asm::jal(0, 0),
    ]);
    let mut chip = chip(&code, Boot::Bare);
    // Each run stops at a change.
    while Mcu::now(&chip) <= 7 * WRITE + 4 * CYCLE {
        chip.run(7 * WRITE + 4 * CYCLE + 1).unwrap();
    }
    assert_eq!(
        drives_of(&mut chip, 7),
        [
            // The ENABLE_W1TS of `esp_hal_output` drives it low...
            (6 * WRITE, pad(Some(false), 2, false, false)),
            // ... the matrix gives it signal 28, whose enable is off...
            (7 * WRITE, pad(None, 2, false, false)),
            // ... on, low; then high; then low.
            (7 * WRITE + 2 * CYCLE, pad(Some(false), 2, false, false)),
            (7 * WRITE + 3 * CYCLE, pad(Some(true), 2, false, false)),
            (7 * WRITE + 4 * CYCLE, pad(Some(false), 2, false, false)),
        ]
    );
}

#[test]
fn cpu_gpio_in_reads_pins_through_the_matrix_and_cannot_be_written() {
    // cpu_gpio_in1 (input signal 29) from GPIO6, cpu_gpio_in2 from GPIO7 inverted,
    // cpu_gpio_in3 the constant 1; cpu_gpio_in0 left to the IO MUX, which has no such
    // function: 0.
    let ops = [
        Op::Write(in_sel(29), 1 << 6 | 6),
        Op::Write(in_sel(30), 1 << 6 | 1 << 5 | 7),
        Op::Write(in_sel(31), 1 << 6 | 0x1E),
    ];
    let (mut code, _, _) = ops_code(&ops, End::Spin);
    code.pop();
    code.extend([
        asm::csrrs(7, 0x804, 0),
        asm::csrrw(0, 0x804, 7), // read only: an illegal instruction
    ]);
    let mut chip = chip(&code, Boot::Bare);
    chip.set_input(6, true, 0);
    chip.set_input(7, true, 0);
    retire(&mut chip, 3 * 5 + 1);
    assert_eq!(chip.hart().x(7), 0b1010);
    assert_eq!(
        step(&mut chip).kind,
        StepKind::Exception(simf_riscv::Exception::Illegal {
            bits: asm::csrrw(0, 0x804, 7)
        })
    );
}

#[test]
fn configuring_a_flash_pin_is_warned_of_once() {
    let mut ops = esp_hal_output(12, 2, true);
    ops.extend(esp_hal_output(12, 2, false));
    let mut chip = exec(&ops, Boot::Bare).chip;
    let w = warnings(&mut chip);
    let flash: Vec<&String> = w.iter().filter(|w| w.contains("GPIO12")).collect();
    assert_eq!(flash.len(), 1, "{w:?}");
    assert!(flash[0].contains("SPI flash"), "{}", flash[0]);
}

#[test]
fn a_peripheral_signal_simf_does_not_drive_is_warned_of_and_drives_nothing() {
    // Output signal 51 is rmt_sig_out0 (the RMT, not on SimF's roadmap): routed to
    // GPIO7.
    let mut ops = esp_hal_output(7, 2, true);
    ops.push(Op::Write(out_sel(7), 51));
    let mut chip = exec(&ops, Boot::Bare).chip;
    assert_eq!(chip.drive(7), pad(None, 2, false, false));
    let w = warnings(&mut chip);
    assert!(
        w.iter()
            .any(|w| w.contains("GPIO7") && w.contains("rmt_sig_out0") && !w.contains("comes in")),
        "{w:?}"
    );
}

#[test]
fn an_io_mux_function_simf_does_not_model_is_warned_of() {
    // GPIO2's function 2 is FSPIQ: SPI2's direct pins are not modeled (it runs through
    // the GPIO matrix, as esp-hal routes it).
    let mut chip = exec(&[Op::Write(mux(2), mcu_sel(2) | FUN_IE)], Boot::Bare).chip;
    let w = warnings(&mut chip);
    assert!(
        w.iter().any(|w| w.contains("GPIO2")
            && w.contains("FSPIQ")
            && w.contains("does not model")
            && !w.contains("comes in")),
        "{w:?}"
    );
}

#[test]
fn a_core_or_system_reset_rebuilds_the_pads_and_a_cpu_reset_keeps_them() {
    // RTC_CNTL_OPTIONS0's SW_SYS_RST (a system reset) and SW_PROCPU_RST (a CPU reset),
    // written after GPIO7 drives high; the reset is carried out at the next step, 7 ×
    // WRITE, and the program starts again.
    const OPTIONS0: u32 = 0x6000_8000;
    for (reset, kept) in [(1 << 31, false), (1 << 5, true)] {
        let mut ops = esp_hal_output(7, 2, true);
        ops.push(Op::Write(OPTIONS0, reset));
        let (code, _, _) = ops_code(&ops, End::Spin);
        let mut chip = chip(&code, Boot::Bare);
        while Mcu::now(&chip) < 7 * WRITE + CYCLE {
            step(&mut chip);
        }
        let high = pad(Some(true), 2, false, false);
        let after_reset = pad(None, 2, false, false);
        if kept {
            assert_eq!(chip.drive(7), high);
            assert_eq!(drives_of(&mut chip, 7), [(6 * WRITE, high)]);
        } else {
            assert_eq!(chip.drive(7), after_reset);
            assert_eq!(
                drives_of(&mut chip, 7),
                [(6 * WRITE, high), (7 * WRITE, after_reset)]
            );
        }
    }
}

#[test]
fn gpio19_reads_its_usb_pull_up_after_the_reset_with_nothing_on_the_pin() {
    // GPIO19's input turned on (FUN_IE, its reset drive kept), then GPIO_IN: the pad
    // holds the level of its USB pull-up (DP_PULLUP at reset), no circuit giving one.
    let ops = [
        Op::Write(mux(19), mcu_sel(1) | fun_drv(3) | FUN_IE),
        Op::Nop(4),
        Op::Read(IN),
    ];
    let done = exec(&ops, Boot::Bare);
    let value = done.reads[0].1;
    assert_ne!(value & 1 << 19, 0, "GPIO19 high: 0x{value:08x}");
}
