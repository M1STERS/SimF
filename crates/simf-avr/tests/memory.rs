//! Loads, stores, the stack, program memory, and what the core refuses.

mod common;

use common::*;
use simf_avr::{Avr, AvrError};

fn set_pointer(avr: &mut Avr, p: P, v: u16) {
    let low = match p {
        P::X => 26,
        P::Y => 28,
        P::Z => 30,
    };
    avr.set_register(low, v as u8);
    avr.set_register(low + 1, (v >> 8) as u8);
}

fn pointer(avr: &Avr, p: P) -> u16 {
    let low = match p {
        P::X => 26,
        P::Y => 28,
        P::Z => 30,
    };
    u16::from(avr.register(low)) | u16::from(avr.register(low + 1)) << 8
}

#[test]
fn every_pointer_mode_loads_and_stores_and_moves_its_pointer() {
    for p in [P::X, P::Y, P::Z] {
        for (m, before, address, after) in [
            (M::Plain, 0x200u16, 0x200u16, 0x200u16),
            (M::Inc, 0x200, 0x200, 0x201),
            (M::Dec, 0x200, 0x1ff, 0x1ff),
        ] {
            let mut avr = avr(&[ld(5, p, m)]);
            avr.set_data(address, 0xa5);
            set_pointer(&mut avr, p, before);
            avr.step().unwrap();
            assert_eq!(avr.register(5), 0xa5);
            assert_eq!(pointer(&avr, p), after);

            let mut avr = common::avr(&[st(p, m, 6)]);
            avr.set_register(6, 0x3c);
            set_pointer(&mut avr, p, before);
            avr.step().unwrap();
            assert_eq!(avr.data(address), 0x3c);
            assert_eq!(pointer(&avr, p), after);
        }
    }
}

#[test]
fn displacements_reach_up_to_63_bytes() {
    for p in [P::Y, P::Z] {
        for q in [0u8, 1, 33, 63] {
            let mut avr = avr(&[ldd(7, p, q), std(p, q, 8)]);
            set_pointer(&mut avr, p, 0x300);
            avr.set_data(0x300 + u16::from(q), 0x77);
            avr.step().unwrap();
            assert_eq!(avr.register(7), 0x77, "LDD +{q}");
            avr.set_register(8, 0x88);
            avr.step().unwrap();
            assert_eq!(avr.data(0x300 + u16::from(q)), 0x88, "STD +{q}");
            assert_eq!(pointer(&avr, p), 0x300, "the pointer stays");
        }
    }
}

#[test]
fn lds_sts_push_pop() {
    let mut avr = avr(&[
        lds(3, 0x0456)[0],
        lds(3, 0x0456)[1],
        sts(0x0457, 4)[0],
        sts(0x0457, 4)[1],
        push(3),
        pop(9),
    ]);
    avr.set_data(0x0456, 0x42);
    avr.set_register(4, 0x24);
    avr.step().unwrap();
    assert_eq!(avr.register(3), 0x42);
    assert_eq!(avr.pc(), 2);
    avr.step().unwrap();
    assert_eq!(avr.data(0x0457), 0x24);
    avr.step().unwrap();
    assert_eq!((avr.sp(), avr.data(0x08ff)), (0x08fe, 0x42), "PUSH");
    avr.step().unwrap();
    assert_eq!((avr.sp(), avr.register(9)), (0x08ff, 0x42), "POP");
}

#[test]
fn the_register_file_and_io_space_are_in_the_data_space() {
    // LD from address 5 reads r5; ST to 0x3e writes GPIOR0 (I/O 0x1e); IN and OUT reach
    // the same I/O registers 0x20 lower; SREG is I/O 0x3f, SP 0x3d-0x3e.
    let mut avr = avr(&[
        ld(1, P::X, M::Plain),
        st(P::Y, M::Plain, 2),
        in_(3, 0x1e),
        out(0x3f, 4),
        in_(5, 0x3d),
        in_(6, 0x3e),
    ]);
    avr.set_register(5, 0x55);
    set_pointer(&mut avr, P::X, 5);
    avr.step().unwrap();
    assert_eq!(avr.register(1), 0x55);
    set_pointer(&mut avr, P::Y, 0x3e);
    avr.set_register(2, 0x99);
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(avr.register(3), 0x99);
    avr.set_register(4, 0x81);
    avr.step().unwrap();
    assert_eq!(avr.sreg(), 0x81);
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(
        (avr.register(5), avr.register(6)),
        (0xff, 0x08),
        "SP is RAMEND"
    );
}

#[test]
fn lpm_reads_program_bytes_low_byte_first() {
    // The words at 0x10 and 0x11: 0xbeef, 0xcafe; Z = 0x20 is the low byte of 0x10.
    let mut words = vec![lpm(), lpm_z(7, false), lpm_z(8, true), lpm_z(9, true)];
    words.resize(0x10, nop());
    words.extend([0xbeef, 0xcafe]);
    let mut avr = avr(&words);
    set_pointer(&mut avr, P::Z, 0x20);
    avr.step().unwrap();
    assert_eq!(avr.register(0), 0xef, "LPM: r0 ← (Z)");
    avr.step().unwrap();
    assert_eq!(avr.register(7), 0xef);
    avr.step().unwrap();
    assert_eq!((avr.register(8), pointer(&avr, P::Z)), (0xef, 0x21));
    avr.step().unwrap();
    assert_eq!((avr.register(9), pointer(&avr, P::Z)), (0xbe, 0x22));
}

#[test]
fn instructions_of_other_cores_are_refused_with_their_names() {
    let cases: [(u16, &str); 7] = [
        (0x95d8, "ELPM"),
        (0x9006, "ELPM"),
        (0x9419, "EIJMP"),
        (0x9519, "EICALL"),
        (0x940b, "DES"),
        (0x9204, "XCH"),
        (0x95f8, "SPM Z+"),
    ];
    for (opcode, name) in cases {
        let mut avr = avr(&[nop(), opcode]);
        avr.step().unwrap();
        match avr.step() {
            Err(AvrError::InvalidOpcode {
                address,
                opcode: o,
                note,
            }) => {
                assert_eq!((address, o), (2, opcode), "{name}");
                assert!(note.contains(name), "{name}: {note}");
            }
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn unassigned_opcodes_are_refused() {
    for opcode in [
        0x0001u16, 0x9003, 0x9008, 0x9203, 0x9404, 0x9528, 0x9529, 0x950b, 0xf808, 0xfe0f,
    ] {
        let mut avr = avr(&[opcode]);
        assert!(
            matches!(avr.step(), Err(AvrError::InvalidOpcode { opcode: o, .. }) if o == opcode),
            "0x{opcode:04x}"
        );
    }
}

#[test]
fn undefined_forms_are_refused() {
    for (opcode, what) in [
        (ld(26, P::X, M::Inc), "LD r26, X+"),
        (ld(27, P::X, M::Dec), "LD r27, -X"),
        (ld(29, P::Y, M::Inc), "LD r29, Y+"),
        (ld(30, P::Z, M::Dec), "LD r30, -Z"),
        (st(P::X, M::Inc, 26), "ST X+, r26"),
        (st(P::Z, M::Dec, 31), "ST -Z, r31"),
        (lpm_z(30, true), "LPM r30, Z+"),
    ] {
        let mut avr = avr(&[opcode]);
        assert!(
            matches!(avr.step(), Err(AvrError::Undefined { address: 0, .. })),
            "{what}"
        );
    }
    // Loads into an unrelated register through the same pointer are fine.
    let mut avr = avr(&[ld(25, P::X, M::Inc)]);
    set_pointer(&mut avr, P::X, 0x200);
    assert!(avr.step().is_ok());
}

#[test]
fn data_addresses_past_sram_are_refused() {
    let mut avr = avr(&[ld(1, P::X, M::Plain)]);
    set_pointer(&mut avr, P::X, 0x0900);
    assert_eq!(
        avr.step(),
        Err(AvrError::DataAddress {
            address: 0,
            data: 0x0900
        })
    );
    let mut avr = common::avr(&[sts(0xffff, 1)[0], sts(0xffff, 1)[1]]);
    assert!(matches!(
        avr.step(),
        Err(AvrError::DataAddress { data: 0xffff, .. })
    ));
}

#[test]
fn spm_is_not_modeled() {
    let mut avr = avr(&[spm()]);
    assert!(matches!(
        avr.step(),
        Err(AvrError::NotModeled { address: 0, .. })
    ));
}

#[test]
fn interrupt_flags_clear_by_writing_one_and_sbi_cbi_touch_one_bit() {
    // PCIFR (I/O 0x1b, data 0x3b) with PCIF0, PCIF1 and PCIF2 set; GPIOR0 (I/O 0x1e) a
    // plain register; then PCIFR again, all set, written by STS. (The timers' TIFRn
    // behave the same: see `timers.rs`; ADCSRA's ADIF: `adc.rs`; WDTCSR's WDIF:
    // `watchdog.rs`.)
    let mut avr = avr(&[
        sbi(0x1b, 2),
        cbi(0x1b, 0),
        ldi(16, 0x01),
        out(0x1b, 16),
        sbi(0x1e, 1),
        cbi(0x1e, 7),
        sts(0x3b, 16)[0],
        sts(0x3b, 16)[1],
        ldi(17, 0x06),
        sts(0x3b, 17)[0],
        sts(0x3b, 17)[1],
    ]);
    avr.set_data(0x3b, 0b111);
    avr.set_data(0x3e, 0x80);
    avr.step().unwrap();
    assert_eq!(avr.data(0x3b), 0b011, "SBI PCIFR, PCIF2 clears PCIF2 alone");
    avr.step().unwrap();
    assert_eq!(avr.data(0x3b), 0b011, "CBI PCIFR, PCIF0 leaves the flags");
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(avr.data(0x3b), 0b010, "OUT PCIFR, 0x01 clears PCIF0");
    avr.step().unwrap();
    assert_eq!(avr.data(0x3e), 0x82, "SBI sets one bit of a plain register");
    avr.step().unwrap();
    assert_eq!(avr.data(0x3e), 0x02, "CBI clears one bit");
    avr.set_data(0x3b, 0b111);
    avr.step().unwrap();
    assert_eq!(
        avr.data(0x3b),
        0b110,
        "STS PCIFR, 0x01 clears PCIF0 and keeps the others"
    );
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!(
        avr.data(0x3b),
        0x00,
        "STS PCIFR, 0x06 clears PCIF1 and PCIF2"
    );
}

#[test]
fn erased_flash_says_the_program_ran_past_its_end() {
    let mut avr = avr(&[]);
    match avr.step() {
        Err(AvrError::InvalidOpcode {
            opcode: 0xffff,
            note,
            ..
        }) => assert!(note.contains("erased"), "{note}"),
        other => panic!("{other:?}"),
    }
}
