//! The registers of the peripherals SimF does not model yet: their reset values and
//! writable bits (DS40002061B), and the warnings a program's writes to them give, and
//! those to reserved addresses.

mod common;

use common::*;
use simf_avr::registers::{self, Peripheral, UNMODELED};
use simf_avr::{Avr, Config, Fuses, Warning};

/// `ldi r16, value` and `sts address, r16`, for each write in order.
fn writes(list: &[(u16, u8)]) -> Vec<u16> {
    let mut words = Vec::new();
    for &(address, value) in list {
        words.push(ldi(16, value));
        words.extend(sts(address, 16));
    }
    words
}

fn run(avr: &mut Avr, instructions: usize) {
    for _ in 0..instructions {
        avr.step().unwrap();
    }
}

/// The register a warning is about, or the reserved address.
fn about(warning: &Warning) -> String {
    match warning {
        Warning::Unmodeled { register, .. } => register.name.to_string(),
        Warning::Reserved { address, .. } => format!("{address:#06x}"),
        Warning::As2Changed { .. } => "ASSR".to_string(),
        Warning::Frozen { register, .. }
        | Warning::Serial { register, .. }
        | Warning::Analog { register, .. }
        | Warning::Eeprom { register, .. } => register.to_string(),
        Warning::AdcClock { .. } => "the ADC clock".to_string(),
        Warning::Asleep { unit, .. } => unit.to_string(),
    }
}

#[test]
fn a_write_that_sets_bits_of_an_unmodeled_register_warns_once_per_peripheral() {
    // SPMCSR by STS, then again with another bit set: one warning.
    let mut avr = avr(&[
        ldi(16, 0x01),
        sts(0x57, 16)[0],
        sts(0x57, 16)[1],
        ldi(16, 0x03),
        sts(0x57, 16)[0],
        sts(0x57, 16)[1],
    ]);
    run(&mut avr, 4);
    let warnings = avr.take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let Warning::Unmodeled { ticks, register } = warnings[0] else {
        panic!("expected a warning about a register, got {:?}", warnings[0]);
    };
    // The STS starts at cycle 1, tick 2 (two ticks a cycle).
    assert_eq!(ticks, 2);
    assert_eq!(warnings[0].ticks(), 2);
    assert_eq!(register.name, "SPMCSR");
    assert_eq!(register.address, 0x57);
    assert_eq!(register.peripheral, Peripheral::SelfProgramming);
    assert_eq!(
        warnings[0].to_string(),
        "set bits of SPMCSR (self-programming), which SimF does not model yet: the register \
         keeps them and nothing else happens"
    );
    assert!(avr.take_warnings().is_empty(), "taken once");
}

#[test]
fn writing_zero_clearing_flags_reset_values_and_gpior_give_nothing() {
    let mut avr = avr(&writes(&[
        (0x57, 0x40), // SPMCSR: RWWSB is read-only
        (0x3e, 0xff), // GPIOR0
        (0x4a, 0xff), // GPIOR1
        (0x4b, 0xff), // GPIOR2
        (0x66, 0x00), // OSCCAL to its reset value
    ]));
    run(&mut avr, 10);
    assert_eq!(avr.take_warnings(), Vec::new());
}

#[test]
fn every_unmodeled_peripheral_warns_under_its_own_name() {
    for (address, name, peripheral, text) in [
        (
            0x66,
            "OSCCAL",
            Peripheral::Oscillator,
            "the oscillator's calibration",
        ),
        (
            0x57,
            "SPMCSR",
            Peripheral::SelfProgramming,
            "self-programming",
        ),
    ] {
        let mut avr = avr(&writes(&[(address, 0x01)]));
        run(&mut avr, 2);
        let warnings = avr.take_warnings();
        assert_eq!(warnings.len(), 1, "{name}: {warnings:?}");
        let Warning::Unmodeled { register, .. } = warnings[0] else {
            panic!("{name}: {:?}", warnings[0]);
        };
        assert_eq!(
            (register.name, register.peripheral),
            (name, peripheral),
            "{address:#04x}"
        );
        assert_eq!(peripheral.to_string(), text);
        assert!(
            warnings[0]
                .to_string()
                .contains(&format!("{name} ({text})"))
        );
    }
}

#[test]
fn the_table_has_the_datasheets_registers_and_reserved_addresses() {
    // DS40002061B §36: 87 registers in 0x20-0xFF, all modeled but SPMCSR and OSCCAL
    // (since 7g2a the EEPROM's and WDTCSR too), and 137 reserved addresses.
    assert_eq!(UNMODELED.len(), 2);
    let count = |peripheral: Peripheral| {
        UNMODELED
            .iter()
            .filter(|r| r.peripheral == peripheral)
            .count()
    };
    for (peripheral, n) in [
        (Peripheral::Oscillator, 1),
        (Peripheral::SelfProgramming, 1),
    ] {
        assert_eq!(count(peripheral), n, "{peripheral}");
    }
    let reserved: Vec<u16> = (0x20..0x100)
        .filter(|&a| registers::is_reserved(a))
        .collect();
    let ranges: [(u16, u16); 21] = [
        (0x20, 0x22),
        (0x2c, 0x34),
        (0x38, 0x3a),
        (0x49, 0x49),
        (0x4f, 0x4f),
        (0x51, 0x52),
        (0x56, 0x56),
        (0x58, 0x5c),
        (0x62, 0x63),
        (0x65, 0x65),
        (0x67, 0x67),
        (0x6a, 0x6a),
        (0x71, 0x77),
        (0x7d, 0x7d),
        (0x83, 0x83),
        (0x8c, 0xaf),
        (0xb5, 0xb5),
        (0xb7, 0xb7),
        (0xbe, 0xbf),
        (0xc3, 0xc3),
        (0xc7, 0xff),
    ];
    let expected: Vec<u16> = ranges.iter().flat_map(|&(a, b)| a..=b).collect();
    assert_eq!(reserved, expected);
    assert_eq!(reserved.len(), 137);
    for register in &UNMODELED {
        assert!(
            !registers::is_reserved(register.address),
            "{}",
            register.name
        );
        assert_eq!(
            registers::unmodeled(register.address).map(|r| r.name),
            Some(register.name)
        );
    }
    // Modeled registers are not in the table: among them the three timers', GTCCR, ASSR,
    // USART0's, since 7g1 the ADC's and DIDR0/DIDR1, since 7g2a the EEPROM's and WDTCSR.
    for modeled in [
        0x3f, 0x40, 0x41, 0x42, 0x60, 0x50, 0x78, 0x79, 0x7a, 0x7b, 0x7c, 0x7e, 0x7f, 0x23, 0x2b,
        0x3b, 0x3d, 0x3e, 0x53, 0x55, 0x5d, 0x5f, 0x61, 0x69, 0x35, 0x36, 0x37, 0x43, 0x44, 0x45,
        0x46, 0x47, 0x48, 0x6e, 0x6f, 0x70, 0x80, 0x81, 0x82, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
        0x8a, 0x8b, 0xb0, 0xb1, 0xb2, 0xb3, 0xb4, 0xb6, 0xc0, 0xc1, 0xc2, 0xc4, 0xc5, 0xc6,
    ] {
        assert!(registers::unmodeled(modeled).is_none(), "{modeled:#04x}");
        assert!(!registers::is_reserved(modeled), "{modeled:#04x}");
    }
}

#[test]
fn unmodeled_registers_have_the_datasheets_reset_values_and_read_only_bits() {
    let mut avr = avr(&writes(&[
        (0xbd, 0xff), // TWAMR: bit 0 reserved
        (0xb9, 0xff), // TWSR: only TWPS1:0 are written
        (0x57, 0xff), // SPMCSR: RWWSB is read-only
    ]));
    for (address, reset) in [
        (0xbd, 0x00),
        (0xb9, 0xf8),
        (0xba, 0xfe),
        (0xbb, 0xff),
        (0x66, 0x00),
    ] {
        assert_eq!(avr.data(address), reset, "{address:#04x} at reset");
    }
    run(&mut avr, 6);
    for (address, value) in [(0xbd, 0xfe), (0xb9, 0xfb), (0x57, 0xbf)] {
        assert_eq!(avr.data(address), value, "{address:#04x} after writing");
    }
    avr.reset();
    assert_eq!(avr.data(0xbd), 0x00, "TWAMR after a reset");
    assert_eq!(avr.data(0xb9), 0xf8, "TWSR after a reset");
}

#[test]
fn a_write_to_a_reserved_address_warns_once_per_address() {
    let mut words = writes(&[(0x49, 0x00), (0x49, 0x12), (0xff, 0x00)]);
    // SBI on I/O 0x00, data 0x20, reserved too.
    words.push(sbi(0x00, 3));
    let mut avr = avr(&words);
    run(&mut avr, 7);
    let warnings = avr.take_warnings();
    assert_eq!(
        warnings.iter().map(about).collect::<Vec<_>>(),
        ["0x0049", "0x00ff", "0x0020"]
    );
    assert_eq!(
        warnings[0].to_string(),
        "wrote to 0x0049, a reserved address that the datasheet says must never be \
         written: SimF keeps the byte"
    );
    // The byte is kept, as before.
    assert_eq!(avr.data(0x49), 0x12);
}

#[test]
fn a_snapshot_remembers_what_was_warned_and_a_reset_forgets_it() {
    let program = [
        ldi(16, 0x03),
        out(0x37, 16), // SPMCSR
        out(0x37, 16), // SPMCSR again
    ];
    let mut avr = avr(&program);
    run(&mut avr, 2);
    assert_eq!(avr.take_warnings().len(), 1);
    let mut copy = avr.clone();
    copy.step().unwrap();
    assert_eq!(
        copy.take_warnings(),
        Vec::new(),
        "self-programming was warned"
    );

    // A copy taken before the warning was taken has it still.
    let mut avr = common::avr(&program);
    run(&mut avr, 2);
    let mut copy = avr.clone();
    assert_eq!(copy.take_warnings().len(), 1);

    // After a reset (a new run), the first write warns again.
    avr.reset();
    assert!(
        avr.take_warnings().is_empty(),
        "a reset drops what was not taken"
    );
    run(&mut avr, 2);
    assert_eq!(
        avr.take_warnings().iter().map(about).collect::<Vec<_>>(),
        ["SPMCSR"]
    );
}

#[test]
fn the_cpu_clock_is_divided_by_8_with_ckdiv8() {
    assert_eq!(Config::uno().cpu_clock(), 16e6);
    let factory = Config {
        clock: 8e6,
        fuses: Fuses::FACTORY,
        tosc: Config::TOSC,
    };
    assert_eq!(factory.cpu_clock(), 1e6);
}

#[test]
fn the_chip_gives_its_warnings_to_the_scheduler_with_their_ticks() {
    use common::circuit::{FAST, FAST_START, MHZ16, powered, run_to};
    use simf_avr::Program;
    use simf_mcu::Mcu;

    // From tick 40: LDI, then OUT SPMCSR at tick 42, then a loop.
    let program = Program::from_words(&[ldi(16, 3), out(0x37, 16), rjmp(-1)]);
    let mut chip = powered(&program, FAST, MHZ16);
    run_to(&mut chip, FAST_START + 20);
    let mut out = Vec::new();
    chip.take_warnings(&mut out);
    assert_eq!(
        out,
        [(
            FAST_START + 2,
            "the program set bits of SPMCSR (self-programming), which SimF does not model \
             yet: the register keeps them and nothing else happens"
                .to_string()
        )]
    );
    chip.take_warnings(&mut out);
    assert_eq!(out.len(), 1, "taken once");
}

#[test]
fn the_chip_starts_with_the_reset_values() {
    use common::circuit::{FAST, MHZ16, powered};
    use simf_avr::Program;
    let chip = powered(&Program::from_words(&[rjmp(-1)]), FAST, MHZ16);
    assert_eq!(chip.core().data(0xc0), 0x20, "UCSR0A");
    assert_eq!(chip.core().data(0xb9), 0xf8, "TWSR");
    assert_eq!(chip.core().data(0xbb), 0xff, "TWDR");
}

#[test]
fn each_peripheral_warns_once_in_the_same_program() {
    // Self-programming twice, then the oscillator's calibration: two warnings.
    let mut avr = avr(&writes(&[(0x57, 0x01), (0x57, 0x02), (0x66, 0x08)]));
    run(&mut avr, 6);
    let warnings = avr.take_warnings();
    assert_eq!(
        warnings.iter().map(about).collect::<Vec<_>>(),
        ["SPMCSR", "OSCCAL"]
    );
}

#[test]
fn every_unmodeled_register_reads_back_what_the_datasheet_lets_a_write_leave() {
    // Each register after writing 0xFF, then after writing 0x00, typed from the
    // datasheet's descriptions (scratchpad 7d_registers.md): its R/W bits take the
    // write, read-only and reserved bits keep their reset value, and a flag cleared by
    // writing 1 stays clear.
    // (PRR is modeled since 7e3: see `power_reduction.rs`; USART0, SPI and TWI since 7f:
    // `usart.rs`, `spi.rs`, `twi.rs`.)
    // (DIDR0 and DIDR1 since 7g1: `ports.rs`; the ADC's: `adc.rs`; ACSR:
    // `comparator.rs`; the EEPROM's and WDTCSR since 7g2a: `eeprom.rs`, `watchdog.rs`.)
    let expected: [(u16, u8, u8); 2] = [
        (0x57, 0xbf, 0x00), // SPMCSR: RWWSB read-only
        (0x66, 0xff, 0x00), // OSCCAL
    ];
    let addresses: Vec<u16> = expected.iter().map(|e| e.0).collect();
    let table: Vec<u16> = UNMODELED.iter().map(|r| r.address).collect();
    assert_eq!(addresses, table);
    for (address, ones, zeros) in expected {
        let mut avr = avr(&writes(&[(address, 0xff), (address, 0x00)]));
        run(&mut avr, 2);
        assert_eq!(avr.data(address), ones, "{address:#04x} after 0xFF");
        run(&mut avr, 2);
        assert_eq!(avr.data(address), zeros, "{address:#04x} after 0x00");
    }
}
