//! The CPU's clock, as SYSTEM's registers select it (TRM v1.4 §6.2, Table 6.2-2): its
//! frequency after each write, and when the new rate starts.

mod common;

use common::*;
use simf_esp32c3::Boot;

const CPU_PER_CONF: u32 = 0x600C_0008;
const SYSCLK_CONF: u32 = 0x600C_0058;
/// SOC_CLK_SEL values (bits 11:10).
const XTAL: u32 = 0 << 10;
const PLL: u32 = 1 << 10;
const RC_FAST: u32 = 2 << 10;
/// CPU_PER_CONF: PLL_FREQ_SEL (bit 2, 480 MHz when set) and WAIT_MODE_FORCE_ON (bit 3),
/// as at reset.
const PLL_480: u32 = 0xC;
const PLL_320: u32 = 0x8;

fn cpu_mhz(ops: &[Op]) -> u64 {
    exec(ops, Boot::Bare).chip.cpu_hz() / 1_000_000
}

#[test]
fn from_reset_the_cpu_runs_from_the_crystal_divided_by_2() {
    let mut e = exec(&[Op::Read(CPU_PER_CONF), Op::Read(SYSCLK_CONF)], Boot::Bare);
    assert_eq!(e.reads[0].1, 0xC, "CPU_PER_CONF's reset (Register 16.8)");
    assert_eq!(
        e.reads[1].1 & 0xfff,
        1,
        "PRE_DIV_CNT 1, SOC_CLK_SEL 0 (Register 16.10)"
    );
    assert_eq!(e.chip.cpu_hz(), 20_000_000);
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn esp_hals_80_and_160_mhz_take_the_pll_divided_by_6_and_3() {
    // Table 6.2-2: PLL_CLK 480 MHz, CPUPERIOD_SEL 0 → /6, 1 → /3.
    assert_eq!(cpu_mhz(&[Op::Write(SYSCLK_CONF, PLL)]), 80);
    assert_eq!(
        cpu_mhz(&[
            Op::Write(CPU_PER_CONF, PLL_480 | 1),
            Op::Write(SYSCLK_CONF, PLL)
        ]),
        160
    );
}

#[test]
fn the_320_mhz_pll_gives_the_same_two_rates() {
    // Table 6.2-2: PLL_CLK 320 MHz, CPUPERIOD_SEL 0 → /4, 1 → /2.
    assert_eq!(
        cpu_mhz(&[
            Op::Write(CPU_PER_CONF, PLL_320),
            Op::Write(SYSCLK_CONF, PLL)
        ]),
        80
    );
    assert_eq!(
        cpu_mhz(&[
            Op::Write(CPU_PER_CONF, PLL_320 | 1),
            Op::Write(SYSCLK_CONF, PLL)
        ]),
        160
    );
}

#[test]
fn the_crystal_is_divided_by_pre_div_cnt_plus_1() {
    let e = exec(&[Op::Write(SYSCLK_CONF, XTAL)], Boot::Bare);
    assert_eq!((e.chip.cpu_hz(), e.chip.cycle_ticks()), (40_000_000, 12));
    let e = exec(&[Op::Write(SYSCLK_CONF, XTAL | 3)], Boot::Bare);
    assert_eq!((e.chip.cpu_hz(), e.chip.cycle_ticks()), (10_000_000, 48));
}

#[test]
fn the_new_rate_starts_with_the_next_instruction() {
    // li, li, sw at 20 MHz (24 ticks), then li and lw at 80 MHz (6 ticks).
    let e = exec(
        &[Op::Write(SYSCLK_CONF, PLL), Op::Read(CPU_PER_CONF)],
        Boot::Bare,
    );
    assert_eq!(e.chip.now(), 5 * 24 + 3 * 6);
}

#[test]
fn rc_fast_runs_at_the_nearest_whole_number_of_ticks_with_a_warning() {
    // RC_FAST_CLK is 17.5 MHz (§6.2.3): 27.43 ticks a cycle, run at 27 (17.78 MHz).
    let mut e = exec(&[Op::Write(SYSCLK_CONF, RC_FAST)], Boot::Bare);
    assert_eq!(e.chip.cycle_ticks(), 27);
    let w = warnings(&mut e.chip);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("RC_FAST_CLK") && w[0].contains("17.5 MHz") && w[0].contains("17.78 MHz"),
        "{}",
        w[0]
    );
    let e = exec(&[Op::Write(SYSCLK_CONF, RC_FAST | 1)], Boot::Bare);
    assert_eq!(e.chip.cycle_ticks(), 55, "8.75 MHz: 54.86 ticks");
}

#[test]
fn a_reserved_selection_keeps_the_clock_and_warns() {
    let mut e = exec(&[Op::Write(SYSCLK_CONF, 3 << 10 | 1)], Boot::Bare);
    assert_eq!(e.chip.cpu_hz(), 20_000_000);
    let w = warnings(&mut e.chip);
    assert!(w.len() == 1 && w[0].contains("SOC_CLK_SEL"), "{w:?}");
    let mut e = exec(
        &[
            Op::Write(SYSCLK_CONF, PLL),
            Op::Write(CPU_PER_CONF, PLL_480 | 2),
        ],
        Boot::Bare,
    );
    assert_eq!(
        e.chip.cpu_hz(),
        80_000_000,
        "CPUPERIOD_SEL 2 is not in Table 6.2-2"
    );
    let w = warnings(&mut e.chip);
    assert!(w.len() == 1 && w[0].contains("CPUPERIOD_SEL"), "{w:?}");
}

#[test]
fn the_registers_keep_their_writable_bits() {
    let e = exec(
        &[
            Op::Write(SYSCLK_CONF, 0xffff_f000 | PLL | 0x3ff),
            Op::Read(SYSCLK_CONF),
            Op::Write(CPU_PER_CONF, 0xffff_ff04),
            Op::Read(CPU_PER_CONF),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1 & 0xfff, PLL | 0x3ff);
    assert_eq!(e.reads[0].1 >> 20, 0, "bits 31:20 are reserved");
    assert_eq!(e.reads[1].1, 0x04, "bits 31:8 are reserved");
}

#[test]
fn the_bootloader_leaves_the_cpu_at_80_mhz_from_the_pll() {
    let e = exec(
        &[Op::Read(SYSCLK_CONF), Op::Read(CPU_PER_CONF)],
        Boot::Bootloader,
    );
    assert_eq!(e.reads[0].1 >> 10 & 3, 1, "SOC_CLK_SEL: PLL");
    assert_eq!(e.reads[1].1 & 7, 4, "PLL 480 MHz, CPUPERIOD_SEL 0");
    assert_eq!(e.chip.cpu_hz(), 80_000_000);
}

#[test]
fn a_write_keeps_the_read_only_clk_xtal_freq_and_clk_div_en() {
    // The bootloader's 0x000A_8401: CLK_XTAL_FREQ 40 (bits 18:12) and CLK_DIV_EN
    // (bit 19, read only in esp32c3's PAC 0.33; the TRM shows it reserved). esp-hal
    // writes PRE_DIV_CNT 0 with the PLL.
    let e = exec(
        &[Op::Write(SYSCLK_CONF, PLL), Op::Read(SYSCLK_CONF)],
        Boot::Bootloader,
    );
    assert_eq!(e.reads[0].1, 0x000A_8000 | PLL);
}
