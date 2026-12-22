//! How the chip starts: as the second-stage bootloader leaves it, or bare.

mod common;

use common::asm::*;
use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_riscv::{Exception, Mode, StepKind, csr};

const MSTATUS_MIE: u32 = 1 << 3;

/// The locked TOR regions ESP-IDF's bootloader sets (v5.5.1,
/// components/esp_hw_support/port/esp32c3/cpu_region_protect.c, addresses from
/// soc/esp32c3/include/soc/soc.h): (top of the region, permissions R=1 W=2 X=4).
const REGIONS: [(u32, u32); 15] = [
    (0x2000_0000, 0), // below the debug region
    (0x2800_0000, 7), // debug
    (0x3C00_0000, 0), // gap
    (0x3FC8_0000, 1), // DROM and the gap after it
    (0x3FCE_0000, 3), // DRAM
    (0x3FF2_0000, 1), // gap and the mask DROM
    (0x4006_0000, 5), // gap and the mask IROM
    (0x4037_C000, 0), // gap
    (0x403E_0000, 7), // IRAM
    (0x4280_0000, 5), // gap and IROM
    (0x5000_0000, 0), // gap
    (0x5000_2000, 7), // RTC fast memory
    (0x6000_0000, 0), // gap
    (0x6010_0000, 3), // peripherals
    (0xFFFF_FFFF, 0), // the rest but the last 4 bytes (pmpaddr 0x3fff_ffff)
];

#[test]
fn the_bootloader_leaves_all_sixteen_pmp_entries_locked() {
    let chip = chip(&[], Boot::Bootloader);
    let h = chip.hart();
    for (n, (top, perms)) in REGIONS.iter().enumerate() {
        assert_eq!(
            h.csr(csr::PMPADDR0 + n as u16),
            Some(top >> 2),
            "pmpaddr{n}"
        );
        let cfg = h.csr(csr::PMPCFG0 + (n / 4) as u16).unwrap() >> (8 * (n % 4)) & 0xff;
        assert_eq!(cfg, 0x80 | 1 << 3 | perms, "pmpcfg of entry {n}"); // L, TOR
    }
    assert_eq!(h.csr(csr::PMPADDR0 + 15), Some(0x3fff_ffff));
    assert_eq!(
        h.csr(csr::PMPCFG0 + 3).unwrap() >> 24,
        0x80 | 2 << 3,
        "L, NA4, none"
    );
}

#[test]
fn with_the_bootloaders_pmp_data_does_not_run_and_code_is_not_written() {
    // A jump into DRAM: an instruction access fault (DRAM is RW, not X).
    let mut code = li(5, DATA).to_vec();
    code.push(jalr(0, 5, 0));
    let mut c = chip(&code, Boot::Bootloader);
    retire(&mut c, 3);
    assert_eq!(
        step(&mut c).kind,
        StepKind::Exception(Exception::InstructionAccess { address: DATA })
    );
    // A store into IROM (RX) and into DROM (R): store access faults, from the PMP.
    for address in [IROM + 0x100, DROM + 0x100] {
        let mut code = li(5, address).to_vec();
        code.push(sw(0, 5, 0));
        let mut c = chip(&code, Boot::Bootloader);
        retire(&mut c, 2);
        assert_eq!(
            step(&mut c).kind,
            StepKind::Exception(Exception::StoreAccess { address })
        );
    }
}

#[test]
fn a_misaligned_load_off_the_end_of_dram_faults_at_the_bus_not_the_pmp() {
    // DRAM (RW) ends where the R region up to the mask DROM begins: both allow a load
    // (O7, part by part). 0x3FCD_FFFE is DRAM; its next two bytes are reserved, so the
    // bus refuses them: the load faults there, not at the PMP.
    let mut code = li(5, 0x3FCD_FFFE).to_vec();
    code.push(lw(6, 5, 0));
    let mut c = chip(&code, Boot::Bootloader);
    retire(&mut c, 2);
    assert_eq!(
        step(&mut c).kind,
        StepKind::Exception(Exception::LoadAccess {
            address: 0x3FCE_0000
        })
    );
}

#[test]
fn the_bootloader_starts_the_program_at_its_entry_in_machine_mode_at_80_mhz() {
    let chip = chip(&[], Boot::Bootloader);
    assert_eq!(chip.hart().pc(), CODE);
    assert_eq!(chip.hart().mode(), Mode::Machine);
    // Interrupts enabled, as the ROM and bootloader leave them; every source starts disabled in the controller.
    assert_eq!(chip.hart().csr(csr::MSTATUS), Some(MSTATUS_MIE));
    assert_eq!(chip.cpu_hz(), 80_000_000);
    assert_eq!(chip.cycle_ticks(), 6);
}

#[test]
fn the_roms_variables_and_the_clock_registers_are_as_the_bootloader_leaves_them() {
    let chip = chip(&[], Boot::Bootloader);
    assert_eq!(chip.peek(0x3FCD_FFD0), Some(1), "g_usb_print");
    assert_eq!(chip.peek(0x3FCD_FFD1), Some(1), "g_uart_print");
    let e = exec(
        &[Op::Read(0x600C_0058), Op::Read(0x6000_80BC)],
        Boot::Bootloader,
    );
    assert_eq!(
        e.reads[0].1, 0x000A_8401,
        "SYSCLK_CONF: PLL, PRE_DIV_CNT 1, CLK_XTAL_FREQ 40"
    );
    assert_eq!(
        e.reads[1].1, 0x4C4B_4C4B,
        "RTC_CNTL_STORE5: APB_CLK, 80 MHz >> 12, twice"
    );
}

#[test]
fn the_watchdogs_are_as_the_bootloader_leaves_them() {
    // ESP-IDF's bootloader (bootloader_init.c, bootloader_config_wdt; esp32c3's
    // bootloader_super_wdt_auto_feed): the RTC watchdog armed for 9 s (wdt_hal_init,
    // then stage 0 an RTC reset of 1 224 000 RC_SLOW_CLK cycles, written >> 1: EN, STG0
    // 4, both reset lengths 7, PROCPU_RESET_EN, PAUSE_IN_SLP; FLASHBOOT_MOD_EN, bit 12,
    // cleared) and TIMG0's FLASHBOOT_MOD_EN (bit 14) cleared, both locked again; the
    // super watchdog fed by itself (AUTO_FEED_EN, bit 31), locked. TIMG1 untouched:
    // unlocked.
    let ops = [
        Op::Read(0x6000_8090),
        Op::Read(0x6000_8094),
        Op::Read(0x6000_80A8),
        Op::Read(0x6000_80AC),
        Op::Read(0x6000_80B0),
        Op::Read(0x6001_F048),
        Op::Read(0x6001_F064),
        Op::Write(0x6001_F048, 0),
        Op::Read(0x6001_F048),
        Op::Read(0x6002_0048),
        Op::Read(0x6002_0064),
    ];
    let e = exec(&ops, Boot::Bootloader);
    let reads: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        reads,
        [
            0xC007_EA00,
            612_000,
            0,
            0x84B0_0000,
            0,
            0x0004_8000,
            0,
            0x0004_8000,
            0x0004_C000,
            0x50D8_3AA1
        ]
    );
    let e = exec(&ops, Boot::Bare);
    assert_eq!(e.reads[0].1, 0x0001_3200);
    assert_eq!(e.reads[1].1, 200_000, "Register 9.32's reset");
    assert_eq!(e.reads[5].1, 0x0004_C000);
}

#[test]
fn a_bare_start_leaves_the_roms_variables_and_the_clocks_at_reset() {
    let chip = chip(&[], Boot::Bare);
    assert_eq!(chip.hart().csr(csr::MSTATUS), Some(0));
    assert_eq!(chip.peek(0x3FCD_FFD0), Some(0));
    assert_eq!(chip.peek(0x3FCD_FFD1), Some(0));
}

#[test]
fn a_bare_start_has_no_pmp_and_runs_from_the_crystal_divided_by_2() {
    let chip = chip(&[], Boot::Bare);
    let h = chip.hart();
    for n in 0..16u16 {
        assert_eq!(h.csr(csr::PMPADDR0 + n), Some(0));
    }
    for n in 0..4u16 {
        assert_eq!(h.csr(csr::PMPCFG0 + n), Some(0));
    }
    assert_eq!(chip.hart().pc(), CODE);
    // TRM v1.4 §6.2.4.1 (p.195): "By default, the CPU clock is sourced from XTAL_CLK
    // with a divider of 2, i.e. the CPU clock is 20 MHz."
    assert_eq!(chip.cpu_hz(), 20_000_000);
    assert_eq!(chip.cycle_ticks(), 24);
}

#[test]
fn the_core_is_the_c3s() {
    let config = simf_esp32c3::core_config();
    assert!(config.user_mode);
    assert_eq!(config.pmp_entries, 16);
    assert_eq!(config.triggers, 8);
    assert_eq!(
        config.trap_vector,
        simf_riscv::TrapVector::VectoredOnly { align: 256 }
    );
    assert_eq!(config.misaligned, simf_riscv::Misaligned::Split);
    assert_eq!(config.machine_csrs, simf_riscv::MachineCsrs::Esp32c3);
    let chip = chip(&[], Boot::Bare);
    assert_eq!(chip.hart().csr(csr::MISA), Some(0x4010_1104));
    assert_eq!(chip.hart().csr(csr::MVENDORID), Some(0x612));
    assert_eq!(chip.hart().csr(csr::MARCHID), Some(0x8000_0001));
    assert_eq!(chip.hart().csr(csr::MIMPID), Some(1));
}

#[test]
fn time_advances_by_each_steps_cycles() {
    let mut c = chip(&[addi(5, 0, 1), addi(5, 5, 1)], Boot::Bootloader);
    retire(&mut c, 2);
    assert_eq!(c.now(), 2 * 6);
    let _ = Esp32c3::TICK_HZ;
}
