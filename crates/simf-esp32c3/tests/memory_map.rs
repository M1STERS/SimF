//! The memory map (ESP32-C3 TRM v1.4 §3.3): SRAM1 on both buses, SRAM0 as cache, RTC
//! FAST memory, the flash-mapped windows, the ROM, peripherals, and the reserved rest.
//! These run in `Boot::Bare` (no PMP), so what is checked is the bus itself.

mod common;

use common::asm::*;
use common::*;
use simf_esp32c3::{Boot, Esp32c3, Esp32c3Error, Firmware, Serial};
use simf_riscv::{Exception, StepKind};

/// Runs `li x5, address` then `access`, returning the last step's kind.
fn access(address: u32, access: u32) -> StepKind {
    let mut code = li(5, address).to_vec();
    code.push(access);
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, 2);
    step(&mut chip).kind
}

fn load_fault(address: u32) -> StepKind {
    StepKind::Exception(Exception::LoadAccess { address })
}

fn store_fault(address: u32) -> StepKind {
    StepKind::Exception(Exception::StoreAccess { address })
}

#[test]
fn sram1_is_one_memory_seen_on_both_buses() {
    // Store through the data bus, read back as a word through the instruction bus.
    let mut code = li(5, DATA).to_vec();
    code.extend(li(6, 0x1234_5678));
    code.push(sw(6, 5, 0));
    code.extend(li(7, DATA - DRAM + IRAM));
    code.push(lw(8, 7, 0));
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len());
    assert_eq!(chip.hart().x(8), 0x1234_5678);
}

#[test]
fn code_written_through_the_data_bus_runs_from_the_instruction_bus() {
    // At CODE + 0x100 (instruction bus) lies what was stored at DRAM + 0x100.
    let mut code = li(5, DRAM + 0x100).to_vec();
    code.extend(li(6, addi(9, 0, 42)));
    code.push(sw(6, 5, 0));
    code.extend(li(7, CODE + 0x100));
    code.push(jalr(0, 7, 0));
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len() + 1);
    assert_eq!(chip.hart().x(9), 42);
}

#[test]
fn the_data_bus_cannot_fetch() {
    let mut code = li(5, DATA).to_vec();
    code.push(jalr(0, 5, 0));
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, 3);
    assert_eq!(
        step(&mut chip).kind,
        StepKind::Exception(Exception::InstructionAccess { address: DATA })
    );
}

#[test]
fn the_instruction_bus_reads_bytes_of_sram1_and_says_nothing() {
    // TRM §3.3.1 says the instruction bus takes data "only in 4-byte aligned manner", but
    // esp-hal reads its interrupt tables in `.rwtext` a byte at a time, on the chip: a
    // warning would come with every program that takes an interrupt.
    let mut code = li(5, DATA).to_vec();
    code.extend(li(6, 0x8877_6655));
    code.push(sw(6, 5, 0));
    code.extend(li(5, IRAM + (DATA - DRAM)));
    code.extend([lbu(7, 5, 1), lhu(8, 5, 2), lb(9, 5, 3)]);
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len());
    assert_eq!(chip.hart().x(7), 0x66);
    assert_eq!(chip.hart().x(8), 0x8877);
    assert_eq!(chip.hart().x(9), 0xFFFF_FF88);
    assert_eq!(warnings(&mut chip), [""; 0]);
}

#[test]
fn the_instruction_bus_takes_stores_and_flash_loads_only_as_aligned_words() {
    // What a narrower store does is not stated, nor a narrower load from the flash
    // image: SimF stops.
    let address = IRAM + 0x1000;
    for (insn, bytes, write) in [(sb(6, 5, 0), 1, true), (sh(6, 5, 0), 2, true)] {
        let mut code = li(5, address).to_vec();
        code.push(insn);
        let mut chip = chip(&code, Boot::Bare);
        retire(&mut chip, 2);
        let pc = chip.hart().pc();
        let at = address + if bytes == 2 && !write { 2 } else { 0 };
        assert_eq!(
            chip.step().unwrap_err(),
            Esp32c3Error::InstructionBus {
                pc,
                address: at,
                bytes,
                write
            }
        );
    }
    assert_eq!(access(IRAM + 0x1000, lw(6, 5, 0)), StepKind::Retired);
    assert_eq!(access(IRAM + 0x1000, sw(6, 5, 0)), StepKind::Retired);
}

#[test]
fn sram0_is_the_cache_and_not_for_the_cpu() {
    // TRM §3.3.2: used as the instruction cache, "the memory cannot be accessed by the CPU".
    assert_eq!(access(0x4037_C000, lw(6, 5, 0)), load_fault(0x4037_C000));
    assert_eq!(access(0x4037_FFFC, sw(6, 5, 0)), store_fault(0x4037_FFFC));
}

#[test]
fn rtc_fast_memory_is_on_both_buses() {
    let mut code = li(5, RTC + 0x10).to_vec();
    code.extend(li(6, 0xa5));
    code.extend([sb(6, 5, 1), lbu(7, 5, 1), lw(8, 5, 0)]);
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len());
    assert_eq!(chip.hart().x(7), 0xa5);
    assert_eq!(chip.hart().x(8), 0xa500);
    assert_eq!(access(RTC + 0x2000, lw(6, 5, 0)), load_fault(RTC + 0x2000));
}

#[test]
fn the_rom_has_no_contents_to_read() {
    for address in [0x4000_0000, 0x4005_FFFC, 0x3FF0_0000, 0x3FF1_FFFC] {
        let mut code = li(5, address).to_vec();
        code.push(lw(6, 5, 0));
        let mut chip = chip(&code, Boot::Bare);
        retire(&mut chip, 2);
        let pc = chip.hart().pc();
        assert_eq!(
            chip.step().unwrap_err(),
            Esp32c3Error::RomData { pc, address },
            "0x{address:x}"
        );
    }
}

#[test]
fn reserved_addresses_fault() {
    for address in [
        0x0000_0000,
        0x2000_0000,
        0x3C80_0000,
        0x3FCE_0000,
        0x3FF2_0000,
        0x4006_0000,
        0x403E_0000,
        0x4280_0000,
        0x5000_2000,
        0x600D_1000,
        0xFFFF_FFFC,
    ] {
        assert_eq!(
            access(address, lw(6, 5, 0)),
            load_fault(address),
            "0x{address:x}"
        );
        assert_eq!(
            access(address, sw(6, 5, 0)),
            store_fault(address),
            "0x{address:x}"
        );
    }
}

#[test]
fn flash_windows_hold_the_image_read_only() {
    // Code in IROM, rodata in DROM; past the image's end nothing is mapped.
    let rodata = vec![0x11, 0x22, 0x33, 0x44, 0x55];
    let mut code = li(5, DROM + 0x100).to_vec();
    code.extend([lbu(6, 5, 4), lw(7, 5, 0), sw(7, 5, 0)]);
    let text = words(&code);
    let elf = elf(
        IROM + 0x20,
        vec![
            app_descriptor(),
            segment(DROM + 0x100, rodata, 5, 4),
            segment(IROM + 0x20, text.clone(), text.len() as u32, 5),
        ],
        vec![],
    );
    let mut chip = Esp32c3::new(&Firmware::from_elf(&elf).unwrap(), Boot::Bare).unwrap();
    retire(&mut chip, 4);
    assert_eq!(chip.hart().x(6), 0x55);
    assert_eq!(chip.hart().x(7), 0x4433_2211);
    assert_eq!(step(&mut chip).kind, store_fault(DROM + 0x100));
    assert_eq!(
        access(DROM + 0x10_0000, lw(6, 5, 0)),
        load_fault(DROM + 0x10_0000)
    );
}

#[test]
fn a_byte_of_the_flash_image_through_the_instruction_bus_stops_the_run() {
    let mut code = li(5, IROM + 0x20).to_vec();
    code.push(lbu(6, 5, 1));
    let text = words(&code);
    let elf = elf(
        IROM + 0x20,
        vec![
            app_descriptor(),
            segment(IROM + 0x20, text.clone(), text.len() as u32, 5),
        ],
        vec![],
    );
    let mut chip = Esp32c3::new(&Firmware::from_elf(&elf).unwrap(), Boot::Bare).unwrap();
    retire(&mut chip, 2);
    assert_eq!(
        chip.step().unwrap_err(),
        Esp32c3Error::InstructionBus {
            pc: IROM + 0x28,
            address: IROM + 0x21,
            bytes: 1,
            write: false
        }
    );
}

#[test]
fn an_unmodeled_peripheral_register_keeps_its_value_and_warns_once() {
    // RMT_CH0DATA at 0x6001_6000 (TRM Table 3.3-3): the RMT is not on the roadmap.
    let reg = 0x6001_6000;
    let mut code = li(5, reg).to_vec();
    code.extend(li(6, 0x50d8_3aa1));
    code.extend([sw(6, 5, 0), lw(7, 5, 0), sw(6, 5, 0)]);
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len());
    assert_eq!(chip.hart().x(7), 0x50d8_3aa1);
    let mut warnings = Vec::new();
    simf_mcu::Mcu::take_warnings(&mut chip, &mut warnings);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].1.contains("Remote Control (RMT)") && warnings[0].1.contains("0x60016000"),
        "{}",
        warnings[0].1
    );
}

#[test]
fn a_reserved_peripheral_slot_warns_as_reserved() {
    let mut chip = chip(
        &[li(5, 0x6000_1000)[0], li(5, 0x6000_1000)[1], lw(6, 5, 0)],
        Boot::Bare,
    );
    retire(&mut chip, 3);
    let mut warnings = Vec::new();
    simf_mcu::Mcu::take_warnings(&mut chip, &mut warnings);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].1.contains("reserved"), "{}", warnings[0].1);
}

#[test]
fn a_byte_written_to_uart0s_fifo_is_sent_at_once() {
    // UART_FIFO_REG at UART0's base (TRM §26.7, Register 26.1): in 10c1 a byte written
    // is sent when written (frames at the baud rate come with the pins, in 10e1).
    let mut code = li(5, 0x6000_0000).to_vec();
    code.push(addi(6, 0, 0x48));
    code.push(sw(6, 5, 0));
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, 4);
    let mut events = Vec::new();
    simf_mcu::Mcu::take_events(&mut chip, &mut events);
    assert_eq!(events.len(), 2);
    // (The reset baud from the 40 MHz crystal: 40 MHz / 1388.)
    assert_eq!(events[0].1, "UART0 sends at 28818 baud, 8N1");
    assert_eq!(events[1].1, "UART0 sent 0x48 'H'");
    // Bare start: the CPU runs from the crystal divided by 2 (20 MHz, TRM §6.2.4.1), 24
    // ticks a cycle; the store is
    // the fourth instruction, starting after three.
    assert_eq!(events[0].0, 3 * 24);
    let mut bytes = Vec::new();
    chip.take_serial(Serial::Uart0, &mut bytes);
    assert_eq!(bytes, b"H");
}

#[test]
fn only_a_write_to_the_fifo_registers_low_byte_sends() {
    // The FIFO's data is bits 7:0 (Register 26.1): a byte or half-word store at offset
    // 1–3 writes only reserved bits and sends nothing.
    let mut code = li(5, 0x6000_0000).to_vec();
    code.push(addi(6, 0, 0x48));
    code.extend([sb(6, 5, 1), sb(6, 5, 3), sh(6, 5, 2), sb(6, 5, 0)]);
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, code.len());
    let mut bytes = Vec::new();
    chip.take_serial(Serial::Uart0, &mut bytes);
    assert_eq!(bytes, b"H", "only the sb at offset 0 sends");
}
