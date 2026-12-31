//! SimF's versions of the ROM functions: what each does, the time it takes, and the
//! stops when a program calls one SimF lacks or one of them meets a fault.

mod common;

use common::asm::*;
use common::*;
use simf_esp32c3::{Boot, Esp32c3, Esp32c3Error, Firmware};
use simf_riscv::{StepKind, csr};

const A0: u32 = 10;
const A1: u32 = 11;
const A2: u32 = 12;
const A3: u32 = 13;

/// A chip that calls the ROM function at `function` with these argument registers
/// (`jalr ra, 0(t0)`), started as `boot` says. Returns the chip at the call and the
/// return address.
fn calling(function: u32, args: &[(u32, u32)], boot: Boot) -> (Esp32c3, u32) {
    let mut code = Vec::new();
    for (r, v) in args {
        code.extend(li(*r, *v));
    }
    code.extend(li(5, function));
    code.push(jalr(1, 5, 0));
    let mut chip = chip(&code, boot);
    retire(&mut chip, code.len());
    assert_eq!(chip.hart().pc(), function);
    (chip, CODE + 4 * code.len() as u32)
}

/// Calls `function` and returns the chip after the call, with the call's cycles.
fn call(function: u32, args: &[(u32, u32)], boot: Boot) -> (Esp32c3, u32) {
    let (mut chip, back) = calling(function, args, boot);
    let s = chip.step().unwrap();
    assert_eq!(s.kind, StepKind::Retired);
    assert_eq!(chip.hart().pc(), back, "returns to ra");
    (chip, s.cycles)
}

fn fill(chip: &mut Esp32c3, at: u32, bytes: &[u8]) {
    // Through the core, as a program would: sb one byte at a time is long; tests write
    // memory directly instead.
    chip.poke(at, bytes);
}

fn bytes(chip: &Esp32c3, at: u32, n: u32) -> Vec<u8> {
    (0..n).map(|k| chip.peek(at + k).unwrap()).collect()
}

/// The ROM's addresses (esp-rom-sys 0.1.5, ld/esp32c3/rom/: esp32c3.rom.ld,
/// esp32c3.rom.libgcc.ld, additional.ld, esp32c3.rom.api.ld).
const MEMSET: u32 = 0x4000_0354;
const MEMCPY: u32 = 0x4000_0358;
const MEMMOVE: u32 = 0x4000_035c;
const MEMCMP: u32 = 0x4000_0360;
const DIVDI3: u32 = 0x4000_07b4;
const MODDI3: u32 = 0x4000_083c;
const MULDI3: u32 = 0x4000_084c;
const UDIVDI3: u32 = 0x4000_08ac;
const UMODDI3: u32 = 0x4000_08bc;
const ETS_DELAY_US: u32 = 0x4000_0050;
const ETS_GET_CPU_FREQUENCY: u32 = 0x4000_0584;
const ETS_UPDATE_CPU_FREQUENCY: u32 = 0x4000_0588;

#[test]
fn memcpy_copies_and_returns_the_destination() {
    let (mut chip, back) = calling(
        MEMCPY,
        &[(A0, DATA + 0x100), (A1, DATA), (A2, 7)],
        Boot::Bare,
    );
    fill(&mut chip, DATA, b"abcdefghij");
    let s = chip.step().unwrap();
    assert_eq!(chip.hart().pc(), back);
    assert_eq!(bytes(&chip, DATA + 0x100, 8), b"abcdefg\0");
    assert_eq!(chip.hart().x(A0 as usize), DATA + 0x100);
    // 8 cycles of call, 2 a word (or part of one): 7 bytes = 2 words.
    assert_eq!(s.cycles, 8 + 2 * 2);
}

#[test]
fn memcpy_of_nothing_touches_nothing() {
    // n = 0 with pointers that would fault: nothing is read or written.
    let (chip, cycles) = call(MEMCPY, &[(A0, 0), (A1, 0), (A2, 0)], Boot::Bootloader);
    assert_eq!(chip.hart().x(A0 as usize), 0);
    assert_eq!(cycles, 8);
}

#[test]
fn memset_fills_with_the_low_byte() {
    let (chip, cycles) = call(MEMSET, &[(A0, DATA), (A1, 0x1a5), (A2, 9)], Boot::Bare);
    assert_eq!(
        bytes(&chip, DATA, 10),
        [0xa5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5, 0xa5, 0]
    );
    assert_eq!(chip.hart().x(A0 as usize), DATA);
    assert_eq!(cycles, 8 + 3);
}

#[test]
fn memmove_handles_overlap_both_ways() {
    for (dst, src, expect) in [
        (DATA + 2, DATA, b"ababcdefij"),
        (DATA, DATA + 2, b"cdefghghij"),
    ] {
        let (mut chip, _) = calling(MEMMOVE, &[(A0, dst), (A1, src), (A2, 6)], Boot::Bare);
        fill(&mut chip, DATA, b"abcdefghij");
        chip.step().unwrap();
        assert_eq!(bytes(&chip, DATA, 10), expect);
        assert_eq!(chip.hart().x(A0 as usize), dst);
    }
}

#[test]
fn memcmp_gives_the_difference_of_the_first_unequal_bytes() {
    // As newlib's memcmp: the difference of the first unequal bytes, as unsigned chars.
    for (a, b, n, expect) in [
        (&b"abcd"[..], &b"abce"[..], 4, -1i32),
        (b"abcz", b"abca", 4, 25),
        (b"ab\xffd", b"ab\x01d", 4, 0xfe),
        (b"abcd", b"abce", 3, 0),
        (b"abcd", b"zzzz", 0, 0),
    ] {
        let (mut chip, _) = calling(
            MEMCMP,
            &[(A0, DATA), (A1, DATA + 0x10), (A2, n)],
            Boot::Bare,
        );
        fill(&mut chip, DATA, a);
        fill(&mut chip, DATA + 0x10, b);
        chip.step().unwrap();
        assert_eq!(chip.hart().x(A0 as usize) as i32, expect, "{a:?} {b:?} {n}");
    }
}

/// A 64-bit function of two 64-bit arguments: (a0, a1) and (a2, a3), result in (a0, a1).
fn wide(function: u32, a: u64, b: u64) -> u64 {
    let args = [
        (A0, a as u32),
        (A1, (a >> 32) as u32),
        (A2, b as u32),
        (A3, (b >> 32) as u32),
    ];
    let (chip, _) = call(function, &args, Boot::Bare);
    u64::from(chip.hart().x(A0 as usize)) | u64::from(chip.hart().x(A1 as usize)) << 32
}

#[test]
fn the_64_bit_helpers_divide_and_multiply() {
    let (a, b) = (0x1234_5678_9abc_def0u64, 0x1_0000_0001u64);
    assert_eq!(wide(UDIVDI3, a, b), a / b);
    assert_eq!(wide(UMODDI3, a, b), a % b);
    let (x, y) = (-123_456_789_012_345i64, 1_000_003i64);
    assert_eq!(wide(DIVDI3, x as u64, y as u64) as i64, x / y);
    assert_eq!(wide(MODDI3, x as u64, y as u64) as i64, x % y);
    assert_eq!(wide(MULDI3, a, b), a.wrapping_mul(b));
}

#[test]
fn division_by_zero_and_overflow_follow_the_m_extensions_rules() {
    // C leaves them undefined; SimF extends RV32M's results (Unprivileged ISA, "Division
    // Operations" table) to 64 bits: x / 0 is all ones, x % 0 is x, MIN / -1 is MIN and
    // MIN % -1 is 0.
    let x = 0x0123_4567_89ab_cdefu64;
    assert_eq!(wide(UDIVDI3, x, 0), u64::MAX);
    assert_eq!(wide(UMODDI3, x, 0), x);
    assert_eq!(wide(DIVDI3, x, 0) as i64, -1);
    assert_eq!(wide(MODDI3, x, 0), x);
    let min = i64::MIN as u64;
    assert_eq!(wide(DIVDI3, min, -1i64 as u64), min);
    assert_eq!(wide(MODDI3, min, -1i64 as u64), 0);
}

#[test]
fn ets_delay_us_lasts_exactly_that_long_at_the_frequency_set() {
    // The bootloader leaves the ROM's ticks-per-µs at 80 (the CPU at 80 MHz): 10 µs is
    // 800 cycles, exactly 10 µs of the chip's time.
    let (mut chip, back) = calling(ETS_DELAY_US, &[(A0, 10)], Boot::Bootloader);
    let before = chip.now();
    assert_eq!(chip.step().unwrap().cycles, 800);
    assert_eq!(chip.hart().pc(), back);
    assert_eq!(chip.now() - before, 10 * Esp32c3::TICK_HZ / 1_000_000);
}

#[test]
fn ets_update_cpu_frequency_sets_what_ets_delay_us_counts() {
    // ets_update_cpu_frequency(160); ets_get_cpu_frequency(); ets_delay_us(10): 1600
    // cycles, whatever the CPU's real clock (as the ROM counts its own cycles).
    let mut code = li(A0, 160).to_vec();
    code.extend(li(5, ETS_UPDATE_CPU_FREQUENCY));
    code.push(jalr(1, 5, 0));
    code.extend(li(5, ETS_GET_CPU_FREQUENCY));
    code.push(jalr(1, 5, 0));
    code.push(addi(9, A0, 0));
    code.extend(li(A0, 10));
    code.extend(li(5, ETS_DELAY_US));
    code.push(jalr(1, 5, 0));
    let mut chip = chip(&code, Boot::Bootloader);
    let mut cycles = Vec::new();
    for _ in 0..code.len() + 3 {
        cycles.push(chip.step().unwrap().cycles);
    }
    assert_eq!(chip.hart().x(9), 160);
    assert_eq!(*cycles.last().unwrap(), 1600);
}

#[test]
fn a_call_to_a_rom_function_simf_lacks_stops_naming_it() {
    let mut code = li(5, 0x4000_0028).to_vec();
    code.push(jalr(1, 5, 0));
    let text = words(&code);
    let elf = elf(
        CODE,
        vec![
            segment(CODE, text.clone(), text.len() as u32, 5),
            app_descriptor(),
        ],
        vec![rom_symbol("ets_printf", 0x4000_0028)],
    );
    let mut chip = Esp32c3::new(&Firmware::from_elf(&elf).unwrap(), Boot::Bootloader).unwrap();
    retire(&mut chip, 3);
    let err = chip.step().unwrap_err();
    assert_eq!(
        err,
        Esp32c3Error::RomFunction {
            pc: 0x4000_0028,
            name: Some("ets_printf".into())
        }
    );
    assert_eq!(
        err.to_string(),
        "the program called the ROM function `ets_printf` (0x40000028), which SimF does not have"
    );
    assert_eq!(chip.hart().pc(), 0x4000_0028, "stopped at the call");
}

#[test]
fn a_jump_into_the_rom_where_no_function_is_named_stops_too() {
    // (The program has symbols, one of another address: `wifi.rs` has one with none.)
    let mut code = li(5, 0x4003_0000).to_vec();
    code.push(jalr(1, 5, 0));
    let text = words(&code);
    let elf = elf(
        CODE,
        vec![segment(CODE, text.clone(), text.len() as u32, 5)],
        vec![rom_symbol("ets_printf", 0x4000_0028)],
    );
    let mut chip = Esp32c3::new(&Firmware::from_elf(&elf).unwrap(), Boot::Bare).unwrap();
    retire(&mut chip, 3);
    assert_eq!(
        chip.step().unwrap_err(),
        Esp32c3Error::RomFunction {
            pc: 0x4003_0000,
            name: None
        }
    );
}

#[test]
fn a_rom_function_meeting_a_fault_stops_naming_it() {
    // memcpy into IROM: the bootloader's PMP makes IROM read-and-execute only.
    let (mut chip, _) = calling(
        MEMCPY,
        &[(A0, IROM + 0x100), (A1, DATA), (A2, 4)],
        Boot::Bootloader,
    );
    assert_eq!(
        chip.step().unwrap_err(),
        Esp32c3Error::RomFault {
            function: "memcpy",
            address: IROM + 0x100,
            write: true
        }
    );
    // memset over the end of SRAM1 into reserved space: the bus refuses.
    let (mut chip, _) = calling(MEMSET, &[(A0, 0x3FCD_FFFE), (A1, 0), (A2, 4)], Boot::Bare);
    assert_eq!(
        chip.step().unwrap_err(),
        Esp32c3Error::RomFault {
            function: "memset",
            address: 0x3FCE_0000,
            write: true
        }
    );
}

#[test]
fn a_rom_functions_accesses_are_checked_by_the_pmp_where_the_bus_would_allow_them() {
    // A locked NA4 entry on DATA + 8, read-only (L | NA4 | R): machine mode is bound.
    // memset writing there is refused by the PMP, though the bus takes it; memcpy
    // reading from a locked no-permission word is refused too.
    for (cfg, function, args, write) in [
        (0x91, MEMSET, [(A0, DATA + 4), (A1, 0), (A2, 8)], true),
        (
            0x90,
            MEMCPY,
            [(A0, DATA + 0x100), (A1, DATA + 4), (A2, 8)],
            false,
        ),
    ] {
        let (mut chip, _) = calling(function, &args, Boot::Bare);
        chip.hart_mut().set_csr(csr::PMPADDR0, (DATA + 8) >> 2);
        chip.hart_mut().set_csr(csr::PMPCFG0, cfg);
        let name = if write { "memset" } else { "memcpy" };
        assert_eq!(
            chip.step().unwrap_err(),
            Esp32c3Error::RomFault {
                function: name,
                address: DATA + 8,
                write
            }
        );
    }
}

#[test]
fn from_reset_the_roms_rate_is_the_20_mhz_clocks() {
    // Boot::Bare: no bootloader has called ets_update_cpu_frequency, so the rate is the
    // reset clock's 20 ticks a microsecond: 10 µs is 200 cycles, 10 µs of time.
    let (chip, _) = call(ETS_GET_CPU_FREQUENCY, &[], Boot::Bare);
    assert_eq!(chip.hart().x(A0 as usize), 20);
    let (mut chip, _) = calling(ETS_DELAY_US, &[(A0, 10)], Boot::Bare);
    let before = chip.now();
    assert_eq!(chip.step().unwrap().cycles, 200);
    assert_eq!(chip.now() - before, 10 * Esp32c3::TICK_HZ / 1_000_000);
}

#[test]
fn rom_functions_run_in_the_callers_mode_with_mtvec_untouched() {
    let (chip, _) = call(MEMSET, &[(A0, DATA), (A1, 1), (A2, 1)], Boot::Bare);
    assert_eq!(chip.hart().csr(csr::MTVEC), Some(HANDLER | 1));
    assert_eq!(chip.hart().csr(csr::MCAUSE), Some(0));
}

#[test]
fn simfs_rom_addresses_agree_with_esp_rom_sys() {
    // esp-rom-sys's linker scripts, from cargo's registry when the firmware has been
    // built (10c1b's workspace pins 0.1.5); the addresses are facts, the files are not
    // copied.
    let Some(dir) = esp_rom_sys_ld() else {
        eprintln!("skipped: esp-rom-sys 0.1.5 is not in cargo's registry");
        return;
    };
    let mut text = String::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "ld") {
            text.push_str(&std::fs::read_to_string(path).unwrap());
        }
    }
    for (name, address) in simf_esp32c3::rom_functions() {
        let found = text.lines().find_map(|line| {
            let line = line.trim().trim_start_matches("PROVIDE").trim();
            let line = line.trim_start_matches('(').trim();
            let (n, rest) = line.split_once('=')?;
            if n.trim() != *name {
                return None;
            }
            let v = rest
                .trim()
                .trim_end_matches(';')
                .trim()
                .trim_end_matches(')')
                .trim();
            u32::from_str_radix(v.trim_start_matches("0x"), 16).ok()
        });
        assert_eq!(found, Some(*address), "{name}");
    }
}

fn esp_rom_sys_ld() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|h| std::path::Path::new(&h).join(".cargo"))
        })
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".cargo")))?;
    let src = home.join("registry").join("src");
    for index in std::fs::read_dir(src).ok()? {
        let dir = index.ok()?.path().join("esp-rom-sys-0.1.5/ld/esp32c3/rom");
        if dir.is_dir() {
            return Some(dir);
        }
    }
    None
}

#[test]
fn a_huge_memset_faults_at_the_end_of_memory_without_filling_the_host() {
    // memset(DATA, 0x55, -1): it writes up to SRAM1's end and faults there, byte by byte,
    // with no 4 GiB buffer on the host.
    let (mut chip, _) = calling(
        MEMSET,
        &[(A0, DATA), (A1, 0x55), (A2, u32::MAX)],
        Boot::Bare,
    );
    assert_eq!(
        chip.step().unwrap_err(),
        Esp32c3Error::RomFault {
            function: "memset",
            address: 0x3FCE_0000,
            write: true
        }
    );
    assert_eq!(chip.peek(0x3FCD_FFFF), Some(0x55));
}

#[test]
fn strncpy_fills_the_rest_with_zeros_and_faults_at_the_end_of_memory() {
    // C17 7.24.2.4: "null characters are appended ... until n characters in all have been
    // written". With n = -1, past the memory's end, and no 4 GiB buffer on the host.
    let run = |n: u32| {
        let args = [(A0, DATA), (A1, DATA + 0x100), (A2, n)];
        let (mut chip, _) = calling(0x4000_0368, &args, Boot::Bare);
        fill(&mut chip, DATA, &[0x55; 8]);
        fill(&mut chip, DATA + 0x100, b"hey\0you");
        let end = chip.step().map(|_| ());
        (bytes(&chip, DATA, 8), end)
    };
    assert_eq!(run(6), (b"hey\0\0\0UU".to_vec(), Ok(())));
    assert_eq!(run(2), (b"heUUUUUU".to_vec(), Ok(())));
    let (_, end) = run(u32::MAX);
    let fault = Esp32c3Error::RomFault {
        function: "strncpy",
        address: 0x3FCE_0000,
        write: true,
    };
    assert_eq!(end, Err(fault));
}

#[test]
fn rom_functions_reach_sram1_through_the_instruction_bus_too() {
    // memcpy into SRAM1's instruction-bus alias and back out of it: the ROM's own
    // accesses are not the program's data accesses the bus refuses below a word.
    let iram = IRAM + 0x2001; // DRAM + 0x2001 seen from the instruction bus; odd on purpose
    let (mut chip, _) = calling(MEMCPY, &[(A0, iram), (A1, DATA), (A2, 5)], Boot::Bare);
    fill(&mut chip, DATA, b"hello");
    chip.step().unwrap();
    assert_eq!(bytes(&chip, DRAM + 0x2001, 5), b"hello");
    let (mut chip, _) = calling(
        MEMCPY,
        &[(A0, DATA), (A1, IRAM + 0x100), (A2, 3)],
        Boot::Bare,
    );
    fill(&mut chip, DRAM + 0x100, b"abc");
    chip.step().unwrap();
    assert_eq!(bytes(&chip, DATA, 3), b"abc");
}

#[test]
fn the_arithmetic_helpers_and_memcmp_take_their_stated_cycles() {
    let call_cycles = |function, args: &[(u32, u32)]| call(function, args, Boot::Bare).1;
    assert_eq!(call_cycles(MULDI3, &[]), 8 + 12);
    for function in [UDIVDI3, UMODDI3, DIVDI3, MODDI3] {
        assert_eq!(call_cycles(function, &[(A2, 3)]), 8 + 72);
    }
    // memcmp counts the words it compared: 8 equal bytes are 2 words; a difference in
    // the second byte stops after 1.
    for (b, expect) in [(&b"abcdefgh"[..], 8 + 2 * 2), (b"azcdefgh", 8 + 2)] {
        let (mut chip, _) = calling(
            MEMCMP,
            &[(A0, DATA), (A1, DATA + 0x10), (A2, 8)],
            Boot::Bare,
        );
        fill(&mut chip, DATA, b"abcdefgh");
        fill(&mut chip, DATA + 0x10, b);
        assert_eq!(chip.step().unwrap().cycles, expect);
    }
}

#[test]
fn ets_delay_us_of_nothing_still_takes_a_cycle() {
    // Else a program whose ra is ets_delay_us itself would spin with no time passing.
    let (_, cycles) = call(ETS_DELAY_US, &[(A0, 0)], Boot::Bare);
    assert_eq!(cycles, 1);
}

#[test]
fn an_absurd_delay_does_not_overflow_time() {
    let mut code = li(A0, u32::MAX).to_vec();
    code.extend(li(5, ETS_UPDATE_CPU_FREQUENCY));
    code.push(jalr(1, 5, 0));
    code.extend(li(A0, u32::MAX));
    code.extend(li(5, ETS_DELAY_US));
    code.push(jalr(1, 5, 0));
    let mut chip = chip(&code, Boot::Bare);
    for _ in 0..code.len() + 2 {
        chip.step().unwrap();
    }
    // (2^32 - 1)^2 cycles of 24 ticks is past a u64 of ticks: time stops at its end
    // rather than wrapping (or panicking), and the step's u32 count saturates.
    assert_eq!(chip.now(), u64::MAX);
}

// 10c1b: what esp-hal's init and esp-println call (esp-rom-sys 0.1.5, esp32c3.rom.ld).
const RTC_GET_RESET_REASON: u32 = 0x4000_0018;
const UART_TX_ONE_CHAR: u32 = 0x4000_0068;
const UART_TX_FLUSH: u32 = 0x4000_0080;
const ETS_GET_PRINTF_CHANNEL: u32 = 0x4000_058c;
const ROM_I2C_READ_REG: u32 = 0x4000_1954;
const ROM_I2C_WRITE_REG: u32 = 0x4000_195c;

/// A chip that makes these calls one after the other, run past the last; a0 is the last
/// call's result.
fn calls(list: &[(u32, &[(u32, u32)])]) -> Esp32c3 {
    let mut code = Vec::new();
    for (function, args) in list {
        for (r, v) in *args {
            code.extend(li(*r, *v));
        }
        code.extend(li(5, *function));
        code.push(jalr(1, 5, 0));
    }
    let mut chip = chip(&code, Boot::Bare);
    for _ in 0..code.len() + list.len() {
        assert_eq!(chip.step().unwrap().kind, StepKind::Retired);
    }
    assert_eq!(chip.hart().pc(), CODE + 4 * code.len() as u32);
    chip
}

#[test]
fn rtc_get_reset_reason_reports_a_power_on_reset() {
    // SimF's chip starts from power-on: code 0x01, chip reset (TRM v1.4 Table 6.1-1).
    let (chip, cycles) = call(RTC_GET_RESET_REASON, &[(A0, 0)], Boot::Bare);
    assert_eq!(chip.hart().x(A0 as usize), 1);
    assert_eq!(cycles, 8);
}

#[test]
fn the_analog_registers_keep_what_was_written() {
    // esp-hal sets the BBPLL (block 0x66, host 0) this way: I2C_BBPLL_REG4 = 0x6b.
    let chip = calls(&[
        (
            ROM_I2C_WRITE_REG,
            &[(A0, 0x66), (A1, 0), (A2, 4), (A3, 0x6b)],
        ),
        (ROM_I2C_READ_REG, &[(A0, 0x66), (A1, 0), (A2, 4)]),
    ]);
    assert_eq!(chip.hart().x(A0 as usize), 0x6b);
}

#[test]
fn each_analog_register_is_its_own_by_block_host_and_address() {
    let write = [(A0, 0x66), (A1, 0), (A2, 4), (A3, 0x6b)];
    for read in [
        [(A0, 0x66), (A1, 0), (A2, 5)],
        [(A0, 0x66), (A1, 1), (A2, 4)],
        [(A0, 0x67), (A1, 0), (A2, 4)],
    ] {
        let chip = calls(&[(ROM_I2C_WRITE_REG, &write), (ROM_I2C_READ_REG, &read)]);
        assert_eq!(chip.hart().x(A0 as usize), 0, "{read:x?} was never written");
    }
}

#[test]
fn the_analog_functions_take_their_arguments_low_bytes() {
    // Their arguments are uint8_t: the bits above the byte are not the register's.
    let chip = calls(&[
        (
            ROM_I2C_WRITE_REG,
            &[(A0, 0x166), (A1, 0x100), (A2, 0x104), (A3, 0x1ff)],
        ),
        (ROM_I2C_READ_REG, &[(A0, 0x66), (A1, 0), (A2, 4)]),
    ]);
    assert_eq!(chip.hart().x(A0 as usize), 0xff);
}

#[test]
fn the_analog_functions_take_a_call_each() {
    let (_, cycles) = call(
        ROM_I2C_READ_REG,
        &[(A0, 0x66), (A1, 0), (A2, 4)],
        Boot::Bare,
    );
    assert_eq!(cycles, 8);
    let (_, cycles) = call(
        ROM_I2C_WRITE_REG,
        &[(A0, 0x66), (A1, 0), (A2, 4), (A3, 1)],
        Boot::Bare,
    );
    assert_eq!(cycles, 8);
}

#[test]
fn uart_tx_one_char_sends_the_byte_on_uart0() {
    let (mut chip, back) = calling(UART_TX_ONE_CHAR, &[(A0, 0x148)], Boot::Bare);
    let at = chip.now();
    let s = chip.step().unwrap();
    assert_eq!(chip.hart().pc(), back);
    assert_eq!(s.cycles, 8);
    assert_eq!(chip.hart().x(A0 as usize), 0, "OK");
    let mut bytes = Vec::new();
    chip.take_serial(simf_esp32c3::Serial::Uart0, &mut bytes);
    assert_eq!(bytes, b"H", "the low byte");
    let mut events = Vec::new();
    simf_mcu::Mcu::take_events(&mut chip, &mut events);
    assert_eq!(
        events,
        vec![
            (at, "UART0 sends at 28818 baud, 8N1".to_string()),
            (at, "UART0 sent 0x48 'H'".to_string())
        ]
    );
}

#[test]
fn uart_tx_one_chars_store_is_checked_by_the_pmp() {
    // Its store to UART0's FIFO is checked as the memory functions' accesses are.
    // ESP-IDF's entries let the peripherals be written, so the test locks its own entry
    // over the FIFO: NA4, no permissions, locked (machine mode is denied too).
    let mut code = Vec::new();
    code.extend(li(6, 0x6000_0000 >> 2));
    code.push(csrrw(0, u32::from(csr::PMPADDR0), 6));
    code.extend(li(6, 0x90));
    code.push(csrrw(0, u32::from(csr::PMPCFG0), 6));
    code.extend(li(A0, b'H' as u32));
    code.extend(li(5, UART_TX_ONE_CHAR));
    code.push(jalr(1, 5, 0));
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len());
    assert_eq!(
        chip.step().unwrap_err(),
        Esp32c3Error::RomFault {
            function: "uart_tx_one_char",
            address: 0x6000_0000,
            write: true
        }
    );
    let mut bytes = Vec::new();
    chip.take_serial(simf_esp32c3::Serial::Uart0, &mut bytes);
    assert!(bytes.is_empty());
}

#[test]
fn uart_tx_flush_returns_with_everything_already_sent() {
    // A byte is sent at once in 10c1: there is nothing to wait for.
    let (mut chip, cycles) = call(UART_TX_FLUSH, &[(A0, 0)], Boot::Bare);
    assert_eq!(cycles, 8);
    let mut bytes = Vec::new();
    chip.take_serial(simf_esp32c3::Serial::Uart0, &mut bytes);
    assert!(bytes.is_empty());
}

#[test]
fn the_printf_channel_is_uart0() {
    let (chip, cycles) = call(ETS_GET_PRINTF_CHANNEL, &[(A0, 7)], Boot::Bare);
    assert_eq!(chip.hart().x(A0 as usize), 0);
    assert_eq!(cycles, 8);
}
