//! Loading an ELF: segments where the bootloader puts them, the app descriptor, and
//! clear refusals.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, Firmware, LoadError};
use simf_riscv::Elf;

fn refused(elf: &Elf) -> String {
    Firmware::from_elf(elf).unwrap_err().reason
}

#[test]
fn segments_go_to_their_memories_and_the_rest_is_zero() {
    let elf = elf(
        CODE,
        vec![
            segment(CODE, words(&[0x13]), 4, 5),
            // .data with .bss after it: 2 bytes from the file, 6 zero.
            segment(DATA, vec![7, 8], 8, 6),
            segment(RTC + 4, vec![9], 1, 6),
            segment(IROM + 0x20, vec![1, 2, 3, 4], 4, 5),
            app_descriptor(),
        ],
        vec![],
    );
    let firmware = Firmware::from_elf(&elf).unwrap();
    assert_eq!(firmware.entry(), CODE);
    let chip = Esp32c3::new(&firmware, Boot::Bootloader).unwrap();
    let peek = |a: u32| chip.peek(a).unwrap();
    assert_eq!((peek(DATA), peek(DATA + 1), peek(DATA + 2)), (7, 8, 0));
    assert_eq!(
        peek(DATA - DRAM + IRAM),
        7,
        "the same SRAM on the instruction bus"
    );
    assert_eq!(peek(RTC + 4), 9);
    assert_eq!(peek(IROM + 0x21), 2);
    assert_eq!(
        peek(DROM + 0x20),
        0x32,
        "the app descriptor's magic, low byte"
    );
    assert_eq!(chip.peek(0x1000), None, "nothing there");
}

#[test]
fn a_segment_outside_the_chips_memories_is_refused() {
    let reason = refused(&elf(
        CODE,
        vec![
            segment(CODE, vec![0; 4], 4, 5),
            segment(0x1000_0000, vec![1], 1, 6),
        ],
        vec![],
    ));
    assert!(reason.contains("0x10000000"), "{reason}");
    assert!(reason.contains("outside"), "{reason}");
}

#[test]
fn a_segment_past_the_end_of_its_memory_is_refused() {
    // SRAM1 ends at 0x3FCE_0000; this one ends a byte past it.
    let reason = refused(&elf(
        CODE,
        vec![segment(0x3FCD_FFF0, vec![0; 4], 0x11, 6)],
        vec![],
    ));
    assert!(reason.contains("0x3fcdfff0"), "{reason}");
}

#[test]
fn sram0_cannot_hold_a_segment() {
    // The bootloader leaves SRAM0 as the instruction cache (TRM §3.3.2).
    let reason = refused(&elf(
        CODE,
        vec![segment(0x4037_C000, vec![0; 4], 4, 5)],
        vec![],
    ));
    assert!(reason.contains("cache"), "{reason}");
}

#[test]
fn the_entry_must_be_in_memory_that_runs_code() {
    let reason = refused(&elf(
        DATA,
        vec![
            segment(CODE, vec![0; 4], 4, 5),
            segment(DATA, vec![0; 4], 4, 6),
        ],
        vec![],
    ));
    assert!(reason.contains("entry"), "{reason}");
    assert!(reason.contains("0x3fc90000"), "{reason}");
}

#[test]
fn the_bootloader_wants_an_app_descriptor() {
    let firmware =
        Firmware::from_elf(&elf(CODE, vec![segment(CODE, vec![0; 4], 4, 5)], vec![])).unwrap();
    assert!(!firmware.has_app_descriptor());
    let err: LoadError = Esp32c3::new(&firmware, Boot::Bootloader).unwrap_err();
    assert!(err.reason.contains("esp_app_desc!()"), "{}", err.reason);
    // A bare start runs it.
    assert!(Esp32c3::new(&firmware, Boot::Bare).is_ok());
    assert!(firmware_with_descriptor().has_app_descriptor());
}

fn firmware_with_descriptor() -> Firmware {
    firmware(&[0x13])
}

#[test]
fn a_missing_file_names_itself() {
    let err = Firmware::read(std::path::Path::new("no/such/firmware.elf")).unwrap_err();
    assert!(err.to_string().contains("firmware.elf"), "{err}");
}

#[test]
fn the_roms_function_names_come_from_the_elf() {
    let elf = elf(
        CODE,
        vec![segment(CODE, vec![0; 4], 4, 5), app_descriptor()],
        vec![
            rom_symbol("ets_printf", 0x4000_0028),
            rom_symbol("not_rom", 0x4200_0000),
        ],
    );
    let firmware = Firmware::from_elf(&elf).unwrap();
    assert_eq!(firmware.rom_name(0x4000_0028), Some("ets_printf"));
    assert_eq!(firmware.rom_name(0x4200_0000), None, "outside the ROM");
}

/// An ELF file for RISC-V with one executable segment, `code` at `address`, its entry.
fn elf_file(address: u32, code: &[u8]) -> Vec<u8> {
    let mut file = b"\x7fELF\x01\x01\x01".to_vec();
    file.resize(16, 0);
    // Executable, RISC-V (243), version 1.
    file.extend([2, 0, 243, 0, 1, 0, 0, 0]);
    // The entry, the program header after this one (52 bytes), no sections, flags 0.
    for word in [address, 52, 0, 0] {
        file.extend(word.to_le_bytes());
    }
    // Sizes: this header, a program header and their number; a section header, none.
    for half in [52u16, 32, 1, 40, 0, 0] {
        file.extend(half.to_le_bytes());
    }
    // PT_LOAD: offset, addresses, sizes, read and execute, alignment.
    let size = code.len() as u32;
    for word in [1, 84, address, address, size, size, 5, 4] {
        file.extend(word.to_le_bytes());
    }
    file.extend(code);
    file
}

#[test]
fn the_bootloaders_refusal_names_the_file_read() {
    // A program with no app descriptor: the error from Esp32c3::new names its file.
    let path = std::env::temp_dir().join(format!("simf-bare-{}.elf", std::process::id()));
    std::fs::write(&path, elf_file(CODE, &[0; 4])).unwrap();
    let firmware = Firmware::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let err = simf_esp32c3::Esp32c3::new(&firmware, simf_esp32c3::Boot::Bootloader).unwrap_err();
    assert_eq!(err.path.as_deref(), Some(path.as_path()));
    assert!(err.to_string().contains("simf-bare-"), "{err}");
}
