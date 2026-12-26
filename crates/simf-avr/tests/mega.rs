//! The ATmega2560 against its datasheet (DS40002211A): what it has that the ATmega328P
//! has not, and where its registers, vectors and pins are. The numbers here are typed
//! from the datasheet's tables, not taken from the emulator's.

mod common;

use common::*;
use simf_avr::{
    Atmega2560, Avr2560, AvrError, Config, Drive, FLASH_BYTES_2560, Fuses, Pin, PortId, Program,
    Step,
};

/// The chip with `main` at word 0x100, where it starts, and NOPs elsewhere.
fn mega(main: &[u16]) -> Avr2560 {
    placed(&[(0x100, main)])
}

/// The chip with each piece of program at its word address, NOPs elsewhere, starting at
/// the first piece.
fn placed(pieces: &[(usize, &[u16])]) -> Avr2560 {
    let mut words = vec![nop(); FLASH_BYTES_2560 / 2];
    for &(at, piece) in pieces {
        words[at..at + piece.len()].copy_from_slice(piece);
    }
    let mut avr = Avr2560::new(&Program::from_words_in(&words, FLASH_BYTES_2560));
    avr.set_pc(pieces[0].0 as u32);
    avr
}

fn cycles_of(avr: &mut Avr2560) -> u64 {
    let start = avr.cycle();
    avr.step().unwrap();
    avr.cycle() - start
}

/// `ldi r16` and `sts` of each (address, value).
fn stores(writes: &[(u16, u8)]) -> Vec<u16> {
    let mut words = Vec::new();
    for &(address, value) in writes {
        words.push(ldi(16, value));
        words.extend(sts(address, 16));
    }
    words
}

/// The pin of a name such as `B7`.
fn pin(name: &str) -> Pin {
    let port = PORTS.iter().map(|p| p.0);
    let port = port.into_iter().find(|p| format!("{p:?}") == name[..1]);
    Pin::new(port.unwrap(), name[1..].parse().unwrap())
}

/// Runs until the next instruction starts at or after cycle `cycle` (undivided).
fn run_to(avr: &mut Avr2560, cycle: u64) {
    while avr.cycle() < cycle {
        avr.step().unwrap();
    }
}

/// The vector of the first interrupt entered within `steps` steps.
fn entered(avr: &mut Avr2560, steps: usize) -> Option<usize> {
    (0..steps).find_map(|_| match avr.step().unwrap() {
        Step::Interrupt(vector) => Some(vector),
        _ => None,
    })
}

/// EICALL, EIJMP and ELPM's words (the Instruction Set Manual's encodings).
const EIJMP: u16 = 0x9419;
const EICALL: u16 = 0x9519;
const ELPM: u16 = 0x95d8;
fn elpm(d: u8, increment: bool) -> u16 {
    0x9006 | u16::from(d) << 4 | u16::from(increment)
}

const RAMPZ: u16 = 0x5b;
const EIND: u16 = 0x5c;

#[test]
fn calls_and_returns_take_a_cycle_more_and_three_bytes_of_stack() {
    // The Instruction Set Manual's cycles for a 22-bit PC. CALL to word 0x12345: the bit
    // 16 of its address is the opcode's bit 0.
    let mut avr = placed(&[
        (0x100, &[0x940f, 0x2345]),
        // RCALL +15, to 0x12355.
        (0x12345, &[0xd00f]),
        (0x12355, &[icall()]),
        (0x0ab0, &[ret()]),
        (0x12356, &[reti()]),
    ]);
    avr.set_register(30, 0xb0);
    avr.set_register(31, 0x0a);
    let above = |avr: &Avr2560| [1, 2, 3].map(|k| avr.data(avr.sp() + k));
    assert_eq!(avr.sp(), 0x21ff);
    assert_eq!(cycles_of(&mut avr), 5, "CALL");
    assert_eq!(avr.pc(), 0x12345);
    // The return address, 0x000102, its low byte at the highest address.
    assert_eq!((avr.sp(), above(&avr)), (0x21fc, [0x00, 0x01, 0x02]));
    assert_eq!(cycles_of(&mut avr), 4, "RCALL");
    assert_eq!(avr.pc(), 0x12355);
    assert_eq!(above(&avr), [0x01, 0x23, 0x46]);
    assert_eq!(cycles_of(&mut avr), 4, "ICALL");
    assert_eq!(avr.pc(), 0x0ab0, "ICALL reaches the first 64K words only");
    assert_eq!(cycles_of(&mut avr), 5, "RET");
    assert_eq!(avr.pc(), 0x12356);
    assert_eq!(cycles_of(&mut avr), 5, "RETI");
    assert_eq!(avr.pc(), 0x12346);
    assert_ne!(avr.sreg() & 1 << I, 0);
}

#[test]
fn eind_takes_the_extended_jumps_past_64k_words() {
    let mut avr = placed(&[(0x100, &[EICALL]), (0x1abcd, &[EIJMP]), (0x0abcd, &[nop()])]);
    avr.set_register(30, 0xcd);
    avr.set_register(31, 0xab);
    avr.set_data(EIND, 1);
    assert_eq!(cycles_of(&mut avr), 4, "EICALL");
    assert_eq!((avr.pc(), avr.sp()), (0x1abcd, 0x21fc));
    avr.set_data(EIND, 0);
    assert_eq!(cycles_of(&mut avr), 2, "EIJMP");
    assert_eq!(avr.pc(), 0x0abcd);
}

#[test]
fn the_program_counter_wraps_past_the_last_of_128k_words() {
    let mut avr = mega(&[]);
    avr.set_pc(0x1ffff);
    avr.step().unwrap();
    assert_eq!(avr.pc(), 0);
    let mut avr = placed(&[(0, &[rjmp(-2)])]);
    avr.step().unwrap();
    assert_eq!(avr.pc(), 0x1ffff);
}

#[test]
fn elpm_reads_the_whole_flash_and_lpm_its_first_64_kbytes() {
    // LPM r7, Z is 0x9004 with the register in bits 8 to 4.
    let main = [elpm(4, true), elpm(5, true), elpm(6, false), ELPM, 0x9074];
    let mut avr = placed(&[
        (0x100, &main),
        // Bytes 0x1fffe, 0x1ffff, 0x20000; and bytes 0 and 1.
        (0xffff, &[0xbbaa]),
        (0x10000, &[0xddcc]),
        (0, &[0x1122]),
    ]);
    avr.set_data(RAMPZ, 1);
    avr.set_register(30, 0xfe);
    avr.set_register(31, 0xff);
    assert_eq!(cycles_of(&mut avr), 3);
    avr.step().unwrap();
    assert_eq!((avr.register(4), avr.register(5)), (0xaa, 0xbb));
    // The increment carries from Z into RAMPZ.
    let z = [avr.register(30), avr.register(31), avr.data(RAMPZ)];
    assert_eq!(z, [0, 0, 2]);
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!((avr.register(6), avr.register(0)), (0xcc, 0xcc));
    avr.step().unwrap();
    assert_eq!(avr.register(7), 0x22, "LPM does not use RAMPZ");
}

#[test]
fn sram_is_from_0x200_to_0x21ff() {
    let mut avr = mega(&[sts(0x200, 16), sts(0x21ff, 16), sts(0x2200, 16)].concat());
    avr.set_register(16, 0x5a);
    avr.step().unwrap();
    avr.step().unwrap();
    assert_eq!((avr.data(0x200), avr.data(0x21ff)), (0x5a, 0x5a));
    let error = avr.step().unwrap_err();
    assert!(
        matches!(error, AvrError::DataAddress { data: 0x2200, .. }),
        "{error}"
    );
}

/// Each port's PINx address (Register Summary §33) and its pins.
const PORTS: [(PortId, u16, u8); 11] = [
    (PortId::A, 0x20, 0xff),
    (PortId::B, 0x23, 0xff),
    (PortId::C, 0x26, 0xff),
    (PortId::D, 0x29, 0xff),
    (PortId::E, 0x2c, 0xff),
    (PortId::F, 0x2f, 0xff),
    (PortId::G, 0x32, 0x3f),
    (PortId::H, 0x100, 0xff),
    (PortId::J, 0x103, 0xff),
    (PortId::K, 0x106, 0xff),
    (PortId::L, 0x109, 0xff),
];

#[test]
fn every_port_has_its_registers_and_its_pins() {
    for (port, pin_register, pins) in PORTS {
        let (ddr, out) = (pin_register + 1, pin_register + 2);
        let mut avr = mega(&stores(&[(ddr, 0xa5), (out, 0x3c), (pin_register, 0x81)]));
        let own = |bit: &u8| pins & 1 << bit != 0;
        for bit in (0..8u8).filter(own) {
            avr.set_input(Pin::new(port, bit), bit % 2 == 0, 0);
        }
        for _ in 0..6 {
            avr.step().unwrap();
        }
        // A 1 written to PINx toggles PORTx's bit.
        assert_eq!(avr.data(ddr), 0xa5 & pins, "DDR{port:?}");
        assert_eq!(avr.data(out), 0xbd & pins, "PORT{port:?}");
        for bit in (0..8u8).filter(own) {
            let high = 0xbd & 1 << bit != 0;
            let wanted = if 0xa5 & 1 << bit != 0 {
                if high { Drive::High } else { Drive::Low }
            } else {
                Drive::Input { pull_up: high }
            };
            assert_eq!(avr.drive(Pin::new(port, bit)), wanted, "P{port:?}{bit}");
        }
        // PINx reads the inputs as given (0x55, of them those DDRx leaves as inputs).
        assert_eq!(avr.data(pin_register) & !0xa5, 0x50 & pins, "PIN{port:?}");
    }
}

/// Table 14-1: the timers' interrupts as (TIMSKn, its bit, the vector's word address).
const TIMER_VECTORS: [(u16, u8, u32); 26] = [
    // Timer/Counter2: compare A, compare B, overflow.
    (0x70, 1, 0x1a),
    (0x70, 2, 0x1c),
    (0x70, 0, 0x1e),
    // Timer/Counter1: capture, compare A, B, C, overflow.
    (0x6f, 5, 0x20),
    (0x6f, 1, 0x22),
    (0x6f, 2, 0x24),
    (0x6f, 3, 0x26),
    (0x6f, 0, 0x28),
    // Timer/Counter0.
    (0x6e, 1, 0x2a),
    (0x6e, 2, 0x2c),
    (0x6e, 0, 0x2e),
    // Timer/Counter3.
    (0x71, 5, 0x3e),
    (0x71, 1, 0x40),
    (0x71, 2, 0x42),
    (0x71, 3, 0x44),
    (0x71, 0, 0x46),
    // Timer/Counter4.
    (0x72, 5, 0x52),
    (0x72, 1, 0x54),
    (0x72, 2, 0x56),
    (0x72, 3, 0x58),
    (0x72, 0, 0x5a),
    // Timer/Counter5.
    (0x73, 5, 0x5c),
    (0x73, 1, 0x5e),
    (0x73, 2, 0x60),
    (0x73, 3, 0x62),
    (0x73, 0, 0x64),
];

/// Each timer's TCCRnA (its other registers follow it), its TIMSKn and TIFRn, whether it
/// has 16 bits, and its input capture pin.
const TIMERS: [(u16, u16, u16, bool, &str); 6] = [
    (0x44, 0x6e, 0x35, false, ""),
    (0x80, 0x6f, 0x36, true, "D4"),
    (0xb0, 0x70, 0x37, false, ""),
    (0x90, 0x71, 0x38, true, "E7"),
    (0xa0, 0x72, 0x39, true, "L0"),
    (0x120, 0x73, 0x3a, true, "L1"),
];

#[test]
fn every_timer_interrupt_enters_its_vector_of_table_14_1() {
    for (timsk, bit, address) in TIMER_VECTORS {
        let &(base, _, tifr, wide, capture) = TIMERS.iter().find(|t| t.1 == timsk).unwrap();
        // TCNTn a little below its maximum, the compare units on the way there, the clock
        // undivided (and ICESn: a rising edge), then I on.
        let mut writes = vec![(timsk, 1 << bit)];
        if wide {
            for unit in 0..3 {
                writes.extend([(base + 9 + 2 * unit, 0xff), (base + 8 + 2 * unit, 0xe0)]);
            }
            writes.extend([(base + 5, 0xff), (base + 4, 0xc0), (base + 1, 0x41)]);
        } else {
            writes.extend([(base + 3, 0xe0), (base + 4, 0xe0)]);
            writes.extend([(base + 2, 0xc0), (base + 1, 0x01)]);
        }
        let mut program = stores(&writes);
        program.push(sei());
        let mut avr = mega(&program);
        if bit == 5 {
            avr.set_input(pin(capture), false, 0);
            avr.set_input(pin(capture), true, 200);
        }
        let vector = entered(&mut avr, 200);
        let name = format!("TIMSK {timsk:#x} bit {bit}");
        assert_eq!(vector.map(|v| 2 * v as u32), Some(address), "{name}");
        assert_eq!(avr.pc(), address);
        assert_eq!(avr.data(tifr) & 1 << bit, 0, "{name}: the entry clears it");
    }
}

#[test]
fn an_interrupt_takes_five_cycles_to_enter() {
    // §7.8.1; and five to return.
    let mut avr = placed(&[(0x100, &[nop()]), (0x2e, &[reti()])]);
    avr.set_sreg(1 << I);
    avr.raise_interrupt(23);
    assert_eq!(cycles_of(&mut avr), 5);
    assert_eq!((avr.pc(), avr.sp()), (0x2e, 0x21fc));
    assert_eq!(cycles_of(&mut avr), 5);
    assert_eq!((avr.pc(), avr.sp()), (0x100, 0x21ff));
}

/// The compare outputs: the pin, TCCRnA, COMnx's shift there, OCRnx's address (its low
/// byte), whether the timer has 16 bits (§13.3's alternate functions).
const OUTPUTS: [(&str, u16, u8, u16, bool); 16] = [
    ("B7", 0x44, 6, 0x47, false),
    ("G5", 0x44, 4, 0x48, false),
    ("B5", 0x80, 6, 0x88, true),
    ("B6", 0x80, 4, 0x8a, true),
    ("B7", 0x80, 2, 0x8c, true),
    ("B4", 0xb0, 6, 0xb3, false),
    ("H6", 0xb0, 4, 0xb4, false),
    ("E3", 0x90, 6, 0x98, true),
    ("E4", 0x90, 4, 0x9a, true),
    ("E5", 0x90, 2, 0x9c, true),
    ("H3", 0xa0, 6, 0xa8, true),
    ("H4", 0xa0, 4, 0xaa, true),
    ("H5", 0xa0, 2, 0xac, true),
    ("L3", 0x120, 6, 0x128, true),
    ("L4", 0x120, 4, 0x12a, true),
    ("L5", 0x120, 2, 0x12c, true),
];

/// The four writes that put a fast PWM of 8 bits on an output, high for `ocr` + 1 of its
/// 256 cycles.
fn fast_pwm(output: usize, ocr: u8) -> Vec<(u16, u8)> {
    let (name, tccra, shift, address, wide) = OUTPUTS[output];
    let p = pin(name);
    let ddr = PORTS.iter().find(|port| port.0 == p.port).unwrap().1 + 1;
    // Mode 3 and, of the 16-bit timers, 5: fast PWM, 8 bits. No prescaler.
    let (a, b) = if wide { (0b01, 0b1001) } else { (0b11, 0b0001) };
    vec![
        (ddr, 1 << p.bit),
        (address, ocr),
        (tccra, 0b10 << shift | a),
        (tccra + 1, b),
    ]
}

/// The changes of `p`'s output from cycle `from` to `to`: (cycle, level).
fn levels(avr: &mut Avr2560, p: Pin, from: u64, to: u64) -> Vec<(u64, bool)> {
    run_to(avr, to);
    avr.take_changes()
        .iter()
        .filter(|c| c.pin == p && c.ticks / 2 >= from)
        .map(|c| (c.ticks / 2, matches!(c.drive, Drive::High)))
        .collect()
}

#[test]
fn every_compare_output_makes_its_pwm_on_its_pin() {
    for (k, output) in OUTPUTS.iter().enumerate() {
        let ocr = 40 + 10 * k as u8;
        let mut avr = mega(&stores(&fast_pwm(k, ocr)));
        let changes = levels(&mut avr, pin(output.0), 600, 1700);
        assert!(changes.len() >= 8, "{output:?}: {changes:?}");
        for pair in changes.windows(2) {
            let ((at, high), (next, _)) = (pair[0], pair[1]);
            let lasts = if high {
                u64::from(ocr) + 1
            } else {
                255 - u64::from(ocr)
            };
            assert_eq!(next - at, lasts, "{output:?}");
        }
    }
}

#[test]
fn pb7_joins_its_two_timers_with_and_or_or() {
    // §19: with OC0A and OC1C both connected, PORTB7 = 0 gives their AND and 1 their OR.
    // Both count undivided, 256 cycles a period, high for 100 and 60 cycles of it.
    let high = |portb: u8, which: &[(usize, u8)]| -> (usize, Vec<bool>) {
        let mut writes = vec![(0x25, portb)];
        for &(k, ocr) in which {
            writes.extend(fast_pwm(k, ocr));
        }
        let mut avr = mega(&stores(&writes));
        let changes = levels(&mut avr, pin("B7"), 0, 1000);
        let at = |cycle: u64| {
            changes
                .iter()
                .take_while(|c| c.0 <= cycle)
                .last()
                .unwrap()
                .1
        };
        let period: Vec<bool> = (600..856).map(at).collect();
        (period.iter().filter(|&&h| h).count(), period)
    };
    let (oc0a, oc1c) = ((0, 99), (4, 59));
    let (and, anded) = high(0x00, &[oc0a, oc1c]);
    let (or, ored) = high(0x80, &[oc0a, oc1c]);
    // Timer1 starts 12 cycles after Timer0 (four stores of three cycles): its 60 cycles
    // are inside Timer0's 100.
    assert_eq!((and, or), (60, 100));
    assert!(anded.iter().zip(&ored).all(|(&a, &o)| !a || o));
    // One alone is itself, whatever PORTB7.
    for portb in [0x00, 0x80] {
        assert_eq!(high(portb, &[oc0a]).0, 100);
        assert_eq!(high(portb, &[oc1c]).0, 60);
    }
}

#[test]
fn portb7_changes_the_modulator_as_it_runs() {
    // OC0A high for the first 100 cycles of its period, OC1C inverted (COM1C1:0 = 11):
    // high for the last 56 of its own, which starts 12 cycles later. They overlap for 12
    // cycles: the AND's pulse; the OR's is 100 + 56 − 12.
    let mut writes = fast_pwm(0, 99);
    writes.extend(fast_pwm(4, 199));
    writes[6].1 |= 0b11 << 2;
    let mut program = stores(&writes);
    program.extend(vec![nop(); 600]);
    program.extend(stores(&[(0x25, 0x80)]));
    let mut avr = mega(&program);
    let pulses = |changes: Vec<(u64, bool)>| -> Vec<u64> {
        changes
            .windows(2)
            .filter(|pair| pair[0].1)
            .map(|pair| pair[1].0 - pair[0].0)
            .collect()
    };
    // The stores end at cycle 24, the NOPs at 624.
    assert_eq!(pulses(levels(&mut avr, pin("B7"), 280, 620)), [12]);
    let ored = pulses(levels(&mut avr, pin("B7"), 720, 1400));
    assert!(
        ored.len() >= 2 && ored.iter().all(|&p| p == 144),
        "{ored:?}"
    );
}

#[test]
fn the_eight_external_interrupts_have_their_pins_and_senses() {
    // INT3:0 on PD3:0 by EICRA, INT7:4 on PE7:4 by EICRB; words 0x02 to 0x10 of Table 14-1.
    let pins = ["D0", "D1", "D2", "D3", "E4", "E5", "E6", "E7"];
    for (n, name) in pins.into_iter().enumerate() {
        let eicr = if n < 4 { 0x69 } else { 0x6a };
        for (sense, rising, fires) in [
            (0b10, false, true),
            (0b10, true, false),
            (0b11, true, true),
            (0b11, false, false),
            (0b01, true, true),
            (0b01, false, true),
        ] {
            let mut program = stores(&[(eicr, sense << (2 * (n % 4))), (0x3d, 1 << n)]);
            program.push(sei());
            let mut avr = mega(&program);
            for p in pins {
                avr.set_input(pin(p), p != name || !rising, 0);
            }
            avr.set_input(pin(name), rising, 60);
            assert_eq!(
                entered(&mut avr, 60),
                fires.then_some(n + 1),
                "INT{n}, ISC {sense:02b}, rising {rising}"
            );
        }
    }
}

#[test]
fn the_pin_change_interrupts_have_their_pins() {
    // PCINT7:0 PB7:0; PCINT8 PE0 and PCINT15:9 PJ6:0; PCINT23:16 PK7:0 (§15.2). Words
    // 0x12 to 0x16 of Table 14-1.
    let name = |k: u8| match k {
        0..=7 => format!("B{k}"),
        8 => "E0".into(),
        9..=15 => format!("J{}", k - 9),
        _ => format!("K{}", k - 16),
    };
    for k in 0..24u8 {
        let (group, bit) = (k / 8, k % 8);
        let mut program = stores(&[(0x68, 1 << group), (0x6b + u16::from(group), 1 << bit)]);
        program.push(sei());
        let mut avr = mega(&program);
        for other in 0..24 {
            // The others change first: they are not enabled.
            avr.set_input(pin(&name(other)), false, 0);
            let at = if other == k { 100 } else { 40 };
            avr.set_input(pin(&name(other)), true, at);
        }
        let vector = entered(&mut avr, 80);
        let wanted = 9 + usize::from(group);
        assert_eq!(vector, Some(wanted), "PCINT{k} ({})", name(k));
        assert!(avr.ticks() > 100, "PCINT{k}: only its own pin");
    }
}

#[test]
fn int4_to_int7_need_the_clock_for_an_edge_but_not_for_a_level() {
    // §15: a low level and INT3:0's edges are detected asynchronously; INT7:4's edges need
    // the I/O clock, stopped in Power-down.
    let wakes = |n: usize, name: &str, sense: u8| {
        let eicr = if n < 4 { 0x69 } else { 0x6a };
        // SMCR (0x53): Power-down, SE.
        let mut program = stores(&[
            (eicr, sense << (2 * (n % 4))),
            (0x3d, 1 << n),
            (0x53, 0b101),
        ]);
        program.extend([sei(), sleep(), nop(), nop()]);
        let mut avr = mega(&program);
        avr.set_input(pin(name), true, 0);
        avr.set_input(pin(name), false, 100_000);
        entered(&mut avr, 60) == Some(n + 1)
    };
    assert!(wakes(0, "D0", 0b10), "INT0, a falling edge");
    assert!(!wakes(4, "E4", 0b10), "INT4, a falling edge");
    assert!(wakes(4, "E4", 0b00), "INT4, a low level");
}

#[test]
fn an_external_interrupt_is_faster_than_a_pin_change() {
    // Measured on a board (an Arduino Mega 2560, the datasheet gives no figure): from the
    // SBI that changes the pin to the interrupt, INT0 takes a cycle less than a pin
    // change on PCINT4 and INT4 and INT5 two less, on either edge.
    let flag_at = |port: u8, bit: u8, register: u8, flag: u8, rising: bool| {
        // PCMSK0 and EICRA, EICRB: any change. Then the pin, and its flag's register read
        // each cycle.
        let mut program = stores(&[(0x6b, 0x10), (0x69, 0x01), (0x6a, 0x05)]);
        if !rising {
            program.push(sbi(port, bit));
        }
        program.extend([sbi(port - 1, bit), nop(), nop(), nop(), nop(), nop()]);
        // Clears what the set-up raised (EIFR 0x1c, PCIFR 0x1b).
        program.extend([ldi(16, 0xff), out(0x1c, 16), out(0x1b, 16)]);
        let edge = if rising { sbi } else { cbi };
        program.push(edge(port, bit));
        program.extend((17..25).map(|r| in_(r, register)));
        let count = program.len();
        let mut avr = mega(&program);
        for _ in 0..count {
            avr.step().unwrap();
        }
        (17..25)
            .position(|r| avr.register(r) & 1 << flag != 0)
            .unwrap()
    };
    for rising in [true, false] {
        let pin_change = flag_at(0x05, 4, 0x1b, 0, rising);
        assert_eq!(flag_at(0x0b, 0, 0x1c, 0, rising), pin_change - 1, "INT0");
        assert_eq!(flag_at(0x0e, 4, 0x1c, 4, rising), pin_change - 2, "INT4");
        assert_eq!(flag_at(0x0e, 5, 0x1c, 5, rising), pin_change - 2, "INT5");
    }
}

#[test]
fn prr1_stops_its_timers() {
    // §11.10.3: PRTIM5 bit 5, PRTIM4 bit 4, PRTIM3 bit 3.
    for (base, bit) in [(0x90u16, 3u8), (0xa0, 4), (0x120, 5)] {
        let counts = |prr1: u8| {
            let mut avr = mega(&stores(&[(base + 1, 0x01), (0x65, prr1)]));
            // OCRnA as a mark that writes reach the timer or not; TCNTn read by the CPU.
            run_to(&mut avr, 60);
            let before = avr.data(base + 4);
            run_to(&mut avr, 90);
            avr.data(base + 4) != before
        };
        assert!(counts(0x38 & !(1 << bit)), "{base:#x} on");
        assert!(!counts(1 << bit), "{base:#x} stopped");
    }
}

#[test]
fn each_usart_sends_on_its_own_pin_and_names_itself() {
    // UCSRnA of USART0 to 3 and their TXD (§22, §13.3).
    let usarts = [(0xc0u16, "E1"), (0xc8, "D3"), (0xd0, "H1"), (0x130, "J1")];
    for (k, (base, txd)) in usarts.into_iter().enumerate() {
        // UBRRn = 0 at double speed: 8 cycles a bit. TXENn, 8N1 from reset, then UDRn.
        let mut avr = mega(&stores(&[(base, 0x02), (base + 1, 0x08), (base + 6, 0x53)]));
        let changes = levels(&mut avr, pin(txd), 0, 200);
        let first = changes.iter().position(|c| !c.1).expect("a start bit");
        let at: Vec<(u64, bool)> = changes[first..]
            .iter()
            .map(|&(t, high)| ((t - changes[first].0) / 8, high))
            .collect();
        // Start, 0x53 from its lowest bit (1100 1010), stop: where the level changes.
        let highs = [
            false, true, true, false, false, true, false, true, false, true,
        ];
        let wanted: Vec<(u64, bool)> = (0..highs.len())
            .filter(|&k| k == 0 || highs[k] != highs[k - 1])
            .map(|k| (k as u64, highs[k]))
            .collect();
        assert_eq!(at, wanted, "USART{k}");
        let events = avr.take_events();
        let unit = format!("USART{k}");
        let sent = events
            .iter()
            .find_map(|(_, e)| simf_avr::usart_sent_by(e, &unit));
        assert_eq!(sent, Some(("", 0x53)), "{events:?}");
    }
}

#[test]
fn an_idle_usart_starts_a_frame_at_the_next_tick_of_its_counter() {
    // Measured on a board (an Arduino Mega 2560; the datasheet does not say): whenever
    // UDRn is written, the start bit comes within a tick, UBRRn + 1 cycles, and the frame
    // lasts its 10 bits from there. (At UBRRn 16 and 3, 18 and 12 of 48 bytes were seen one
    // step of the board's polling loop, 3 cycles, later than here: a start a cycle later
    // would explain it. At 8 none was.) UBRR0L's write ends at cycle 6; a tick every 17
    // cycles from there; UDR0's write ends at 12 + n.
    for n in 0..40 {
        let mut program = stores(&[(0xc0, 0x02), (0xc4, 16), (0xc1, 0x08)]);
        program.extend(vec![nop(); n]);
        program.extend(stores(&[(0xc6, 0x55)]));
        let mut avr = mega(&program);
        let changes = levels(&mut avr, pin("E1"), 10, 1600);
        let written = 12 + n as u64;
        let start = 6 + ((written - 6) / 17 + 1) * 17;
        // 0x55 changes the line at every bit, up to the stop bit.
        let wanted: Vec<_> = (0..10).map(|k| (start + 136 * k, k % 2 == 1)).collect();
        assert_eq!(changes, wanted, "written at {written}");
    }
    // A byte that waits follows with no gap; one written later has its own start.
    let mut program = stores(&[(0xc0, 0x02), (0xc4, 16), (0xc1, 0x08), (0xc6, 0x55)]);
    program.extend(vec![nop(); 100]);
    program.extend(stores(&[(0xc6, 0x55)]));
    program.extend(vec![nop(); 3000]);
    program.extend(stores(&[(0xc6, 0x55)]));
    let mut avr = mega(&program);
    let falls: Vec<u64> = levels(&mut avr, pin("E1"), 10, 5000)
        .iter()
        .filter(|c| !c.1)
        .map(|c| c.0)
        .step_by(5)
        .collect();
    // The third's write ends at 12 + 103 + 3003 = 3118, between the ticks 183 and 184.
    assert_eq!(falls, [23, 23 + 1360, 6 + 184 * 17]);
}

#[test]
fn each_usart_receives_on_its_own_pin_and_enters_its_vector() {
    // RXCn's words of Table 14-1: 0x32, 0x48, 0x66 and 0x6c.
    for (base, rxd, address) in [
        (0xc0u16, "E0", 0x32),
        (0xc8, "D2", 0x48),
        (0xd0, "H0", 0x66),
        (0x130, "J0", 0x6c),
    ] {
        let mut program = stores(&[(base, 0x02), (base + 1, 0x90)]);
        program.push(sei());
        let mut avr = mega(&program);
        // 0xa6 at 8 cycles (16 ticks) a bit from tick 200.
        let bits = [
            false, false, true, true, false, false, true, false, true, true,
        ];
        avr.set_input(pin(rxd), true, 0);
        for (k, high) in bits.into_iter().enumerate() {
            avr.set_input(pin(rxd), high, 200 + 16 * k as u64);
        }
        assert_eq!(entered(&mut avr, 300), Some(address / 2), "{rxd}");
        assert_eq!(avr.data(base + 6), 0xa6, "{rxd}");
    }
}

#[test]
fn spi_is_on_port_b() {
    // Master, clock/4, 0xa5: MOSI PB2, SCK PB1; SS PB0 an output.
    let mut avr = mega(&stores(&[(0x24, 0x07), (0x4c, 0x50), (0x4e, 0xa5)]));
    run_to(&mut avr, 80);
    let changes = avr.take_changes();
    let of = |name: &str| -> Vec<(u64, bool)> {
        let changes = changes.iter().filter(|c| c.pin == pin(name));
        changes
            .map(|c| (c.ticks, matches!(c.drive, Drive::High)))
            .collect()
    };
    let (sck, mosi) = (of("B1"), of("B2"));
    let rises: Vec<u64> = sck.iter().filter(|c| c.1).map(|c| c.0).collect();
    let byte = rises.iter().fold(0u8, |byte, &at| {
        let level = mosi.iter().take_while(|c| c.0 <= at).last().unwrap().1;
        byte << 1 | u8::from(level)
    });
    assert_eq!((rises.len(), byte), (8, 0xa5));
}

/// Converts with `admux` and MUX5 as given, ADC0 to ADC15 at 0.1 V to 1.6 V, AREF at 4 V
/// and AVCC at 5 V: the code, or the error that stopped the program.
fn convert(admux: u8, mux5: bool) -> Result<u16, AvrError> {
    let mut avr = mega(&stores(&[
        (0x7b, u8::from(mux5) << 3),
        (0x7c, admux),
        // ADEN, ADSC, clock/2.
        (0x7a, 0xc1),
    ]));
    avr.set_analog_source(|_| {
        let mut volts = [0.0; 18];
        for (k, v) in volts.iter_mut().take(16).enumerate() {
            *v = 0.1 * (k + 1) as f64;
        }
        volts[16] = 4.0;
        volts[17] = 5.0;
        volts
    });
    while avr.cycle() < 100 {
        avr.step()?;
    }
    Ok(u16::from_le_bytes([avr.data(0x78), avr.data(0x79)]))
}

#[test]
fn the_adc_reads_its_sixteen_inputs() {
    // §26.7: ADC = VIN · 1024 / VREF, against AVCC. (To a step either way: which code a
    // voltage near a step gives is not this test's.)
    for k in 0..16u8 {
        let code = convert(0x40 | (k % 8), k >= 8).unwrap();
        let ideal = 0.1 * f64::from(k + 1) * 1024.0 / 5.0;
        assert!((f64::from(code) - ideal).abs() <= 1.0, "ADC{k}: {code}");
    }
}

#[test]
fn the_adc_has_two_references_of_its_own() {
    // Table 26-3: REFS1:0 = 10 is 1.1 V and 11 is 2.56 V; 00 is AREF.
    for (refs, volts) in [(0b00, 4.0), (0b10, 1.1), (0b11, 2.56)] {
        let code = convert(refs << 6 | 4, false).unwrap();
        let ideal = 0.5 * 1024.0 / volts;
        assert!((f64::from(code) - ideal).abs() <= 1.0, "{refs:02b}: {code}");
    }
    // The bandgap and ground, MUX4:0 = 11110 and 11111.
    let code = convert(0x40 | 0x1e, false).unwrap();
    assert!((f64::from(code) - 1.1 * 1024.0 / 5.0).abs() <= 1.0);
    assert_eq!(convert(0x40 | 0x1f, false), Ok(0));
}

#[test]
fn a_differential_input_is_told_as_not_modeled() {
    // MUX5:0 = 010000: ADC0 − ADC1; 101000: ADC8 − ADC8 with a gain of 10.
    for (admux, mux5) in [(0x40 | 0x10, false), (0x40 | 0x08, true)] {
        let error = convert(admux, mux5).unwrap_err();
        assert!(matches!(error, AvrError::NotModeled { .. }), "{error}");
        assert!(error.to_string().contains("differential"), "{error}");
    }
}

#[test]
fn the_megas_fuses_choose_its_boot_section_and_refuse_jtag() {
    let with = |high| Fuses {
        high,
        ..Fuses::MEGA
    };
    let setup = Fuses::MEGA.decode_2560().unwrap();
    assert_eq!(setup.reset_vector, 0);
    assert!(setup.reset_pin);
    // Table 29-13, by BOOTSZ1:0 with BOOTRST programmed.
    for (bootsz, start) in [
        (0b00, 0x1f000),
        (0b01, 0x1f800),
        (0b10, 0x1fc00),
        (0b11, 0x1fe00),
    ] {
        let setup = with(0xd8 | bootsz << 1).decode_2560().unwrap();
        assert_eq!(setup.reset_vector, start);
    }
    let refused = |high| with(high).decode_2560().unwrap_err().to_string();
    assert!(refused(0x99).contains("JTAGEN"));
    assert!(refused(0x59).contains("OCDEN"));
    assert!(refused(0x7f).contains("OCDEN"));
}

#[test]
fn an_error_in_the_chip_names_it_and_its_sram() {
    use simf_mcu::Mcu;
    let run = |words: &[u16]| {
        let program = Program::from_words_in(words, FLASH_BYTES_2560);
        let mut chip = Atmega2560::new(&program, Config::mega()).unwrap();
        // VCC up and RESET high.
        for input in 0..chip.inputs() {
            chip.set_initial_input(input, true);
        }
        chip.run(10_000_000).unwrap_err().to_string()
    };
    let message = run(&sts(0x2200, 16));
    assert!(
        message.contains("0x2200, past the end of SRAM (0x21ff)"),
        "{message}"
    );
    let message = run(&[0xff08]);
    assert!(message.contains("ATmega2560"), "{message}");
    // Its words do not cite the ATmega328P's datasheet: CLKPR's reserved division.
    let message = run(&stores(&[(0x61, 0x80), (0x61, 0x0f)]));
    assert!(
        !message.contains('§') && !message.contains("Table"),
        "{message}"
    );
    // Nor "(Tables 15-3, ...": COM0B1:0 = 01 is reserved in fast PWM.
    let message = run(&stores(&[(0x44, 0x13), (0x45, 0x01)]));
    assert!(message.contains("COMnB1:0 = 01"), "{message}");
    assert!(!message.contains("Table"), "{message}");
}

/// Table 14-1's other interrupts: the pins held high, what the program writes, and the
/// vector's word address.
#[test]
fn every_other_interrupt_enters_its_vector_of_table_14_1() {
    type Case = (&'static str, &'static [&'static str], Vec<(u16, u8)>, u32);
    let mut cases: Vec<Case> = vec![
        // WDTCSR: WDIE, 16 ms.
        ("WDT", &[], vec![(0x60, 0x40)], 0x18),
        // SPCR: SPIE, SPE, MSTR; SPDR.
        (
            "SPI",
            &[],
            vec![(0x24, 0x07), (0x4c, 0xd0), (0x4e, 0x00)],
            0x30,
        ),
        // ACSR: ACIE, on either edge (the comparator's output rises below).
        ("ANALOG COMP", &[], vec![(0x50, 0x08)], 0x38),
        // ADCSRA: ADEN, ADSC, ADIE.
        ("ADC", &[], vec![(0x7a, 0xc9)], 0x3a),
        // EECR: EERIE.
        ("EE READY", &[], vec![(0x3f, 0x08)], 0x3c),
        // TWCR: TWINT, TWSTA, TWEN, TWIE, both lines high.
        ("TWI", &["D0", "D1"], vec![(0xbc, 0xa5)], 0x4e),
    ];
    for (base, udre, tx) in [
        (0xc0u16, 0x34, 0x36),
        (0xc8, 0x4a, 0x4c),
        (0xd0, 0x68, 0x6a),
        (0x130, 0x6e, 0x70),
    ] {
        // UCSRnB: UDRIEn and TXENn; TXCIEn and TXENn with a byte sent at UBRRn = 0.
        cases.push(("USART UDRE", &[], vec![(base + 1, 0x28)], udre));
        let sent = vec![(base, 0x02), (base + 1, 0x48), (base + 6, 0x55)];
        cases.push(("USART TX", &[], sent, tx));
    }
    for (name, high, writes, address) in cases {
        let mut program = stores(&writes);
        program.push(sei());
        let mut avr = mega(&program);
        avr.set_analog_source(|_| [1.0; 18]);
        for &p in high {
            avr.set_input(pin(p), true, 0);
        }
        avr.set_compare(0, true, 100);
        let vector = entered(&mut avr, 300_000);
        assert_eq!(vector.map(|v| 2 * v as u32), Some(address), "{name}");
    }
}

#[test]
fn twi_is_on_pd1_and_pd0() {
    // §13.3.4: SDA PD1, SCL PD0. A START: SDA falls with SCL high, then SCL.
    let mut avr = mega(&stores(&[(0xb8, 2), (0xbc, 0xa4)]));
    avr.set_input(pin("D0"), true, 0);
    avr.set_input(pin("D1"), true, 0);
    run_to(&mut avr, 400);
    let low = |p: &str, changes: &[simf_avr::PinChange]| {
        let mut falls = changes
            .iter()
            .filter(|c| c.pin == pin(p) && matches!(c.drive, Drive::Low));
        falls.next().map(|c| c.ticks)
    };
    let changes = avr.take_changes();
    let (sda, scl) = (low("D1", &changes), low("D0", &changes));
    assert!(sda.is_some() && sda < scl, "SDA {sda:?}, SCL {scl:?}");
}

#[test]
fn spi_reads_miso_on_pb3_and_leaves_master_mode_at_ss_on_pb0() {
    // Table 13-6. Only PB3 high: a master reads ones. (SS an output, so it is not read.)
    let transfer = |high: &str| {
        let mut avr = mega(&stores(&[(0x24, 0x07), (0x4c, 0x50), (0x4e, 0x00)]));
        avr.set_input(pin(high), true, 0);
        run_to(&mut avr, 100);
        avr.data(0x4e)
    };
    assert_eq!((transfer("B3"), transfer("B4")), (0xff, 0x00));
    // SS an input, driven low at cycle 50: MSTR clears and SPIF is set (§21.1.2).
    let mut avr = mega(&stores(&[(0x24, 0x06), (0x4c, 0x50)]));
    avr.set_input(pin("B0"), true, 0);
    avr.set_input(pin("B0"), false, 100);
    run_to(&mut avr, 40);
    assert_eq!((avr.data(0x4c), avr.data(0x4d) & 0x80), (0x50, 0));
    run_to(&mut avr, 70);
    assert_eq!((avr.data(0x4c), avr.data(0x4d) & 0x80), (0x40, 0x80));
}

#[test]
fn each_usart_has_its_clock_pin_and_its_warning_does_not_name_another_chips() {
    // XCK0 PE2, XCK1 PD5, XCK2 PH2, XCK3 PJ2 (§13.3), with their DDRx.
    for (base, xck, ddr) in [
        (0xc0u16, "E2", 0x2du16),
        (0xc8, "D5", 0x2a),
        (0xd0, "H2", 0x101),
        (0x130, "J2", 0x104),
    ] {
        // Synchronous master, UBRRn = 4: a clock of 10 cycles, a byte sent.
        let writes = [
            (ddr, 1 << pin(xck).bit),
            (base + 4, 4),
            (base + 2, 0x46),
            (base + 1, 0x08),
            (base + 6, 0x55),
        ];
        let mut avr = mega(&stores(&writes));
        let clock = levels(&mut avr, pin(xck), 15, 170);
        assert!(clock.len() >= 19, "{xck}: {clock:?}");
        assert!(clock.windows(2).all(|w| w[1].0 - w[0].0 == 5), "{clock:?}");
        // Master SPI mode with the pin an input: a warning, for any USART of any chip.
        let writes = [(base + 2, 0xc0), (base + 1, 0x08), (base + 6, 0x55)];
        let mut avr = mega(&stores(&writes));
        run_to(&mut avr, 100);
        let warnings = format!("{:?}", avr.take_warnings());
        assert!(warnings.contains("Master SPI mode"), "{warnings}");
        assert!(!warnings.contains("D4"), "{warnings}");
    }
}

#[test]
fn each_timer_counts_the_edges_of_its_own_clock_pin() {
    // T0 PD7, T1 PD6, T3 PE6, T4 PH7, T5 PL2 (§13.3); CSn2:0 = 111, rising edges.
    for (tn, tccrb, tcnt) in [
        ("D7", 0x45u16, 0x46u16),
        ("D6", 0x81, 0x84),
        ("E6", 0x91, 0x94),
        ("H7", 0xa1, 0xa4),
        ("L2", 0x121, 0x124),
    ] {
        let mut avr = mega(&stores(&[(tccrb, 0x07)]));
        for k in 0..6 {
            avr.set_input(pin(tn), k % 2 == 1, 100 + 40 * k);
        }
        run_to(&mut avr, 300);
        assert_eq!(avr.data(tcnt), 3, "{tn}");
    }
}

#[test]
fn a_crystal_takes_pg4_and_pg3_and_leaves_pg5() {
    // §13.3.7: TOSC1 is PG4 and TOSC2 PG3. PG5 (OC0B, the Mega's D4) stays the port's.
    let writes = [(0x33u16, 0x38u8), (0x34, 0x38), (0xb6, 0x20)];
    let mut avr = mega(&stores(&writes));
    // Its crystal: 32.768 kHz against 16 MHz.
    avr.set_timer_oscillator(2.0 * 16e6 / 32_768.0);
    run_to(&mut avr, 6);
    for p in ["G3", "G4", "G5"] {
        assert_eq!(avr.drive(pin(p)), Drive::High, "{p} before AS2");
    }
    run_to(&mut avr, 40);
    for p in ["G3", "G4"] {
        assert_ne!(avr.drive(pin(p)), Drive::High, "{p} with AS2");
    }
    assert_eq!(avr.drive(pin("G5")), Drive::High, "PG5 with AS2");
}

#[test]
fn the_digital_input_disable_registers_have_their_pins() {
    // §26.8.7 and .8, §25.2.3: DIDR2 is port K, DIDR0 port F, DIDR1's bits 1:0 PE3:2.
    for (didr, port, pin_register, written, low) in [
        (0x7du16, "K", 0x106u16, 0x81u8, 0x81u8),
        (0x7e, "F", 0x2f, 0x42, 0x42),
        (0x7f, "E", 0x2c, 0x01, 0x04),
        (0x7f, "E", 0x2c, 0x02, 0x08),
    ] {
        let mut avr = mega(&stores(&[(didr, written)]));
        for k in 0..8 {
            avr.set_input(pin(&format!("{port}{k}")), true, 0);
        }
        run_to(&mut avr, 20);
        assert_eq!(avr.data(pin_register), !low, "DIDR {didr:#x}");
    }
}

#[test]
fn the_power_reduction_registers_stop_each_usart() {
    // §11.10.2 and .3: PRUSART0 is PRR0's bit 1; PRUSART3:1 are PRR1's bits 2:0.
    for (base, txd, prr, bit) in [
        (0xc0u16, "E1", 0x64u16, 1u8),
        (0xc8, "D3", 0x65, 0),
        (0xd0, "H1", 0x65, 1),
        (0x130, "J1", 0x65, 2),
    ] {
        let sends = |value: u8| {
            let writes = [
                (prr, value),
                (base, 0x02),
                (base + 1, 0x08),
                (base + 6, 0x00),
            ];
            let mut avr = mega(&stores(&writes));
            levels(&mut avr, pin(txd), 0, 200).iter().any(|c| !c.1)
        };
        let all = if prr == 0x64 { 0x02 } else { 0x07 };
        assert!(sends(all & !(1 << bit)), "{txd} on");
        assert!(!sends(1 << bit), "{txd} stopped");
    }
}

#[test]
fn the_eeprom_has_4_kbytes() {
    // §8.3: EEARH:L = 0x0fff, its last byte; EEMPE, then EEPE.
    let mut program = stores(&[(0x42, 0x0f), (0x41, 0xff), (0x40, 0x5a)]);
    program.extend([sbi(0x1f, 2), sbi(0x1f, 1)]);
    let mut avr = mega(&program);
    run_to(&mut avr, 60_000);
    assert_eq!((avr.eeprom().len(), avr.eeprom()[0xfff]), (4096, 0x5a));
    // Read back (EERE).
    let mut program = stores(&[(0x42, 0x0f), (0x41, 0xfe)]);
    program.push(sbi(0x1f, 0));
    let mut avr = mega(&program);
    let mut bytes = vec![0xff; 4096];
    bytes[0xffe] = 0xc3;
    avr.load_eeprom(&bytes);
    run_to(&mut avr, 40);
    assert_eq!(avr.data(0x40), 0xc3);
}

#[test]
fn an_interrupt_from_idle_takes_ten_cycles_to_enter() {
    // §7.8.1: five cycles, and five more from a sleep mode; Idle has no start-up time.
    let mut avr = mega(&[stores(&[(0x53, 0x01)]), vec![sei(), sleep()]].concat());
    while !avr.is_sleeping() {
        avr.step().unwrap();
    }
    avr.raise_interrupt(23);
    let before = avr.cycle();
    assert_eq!(entered(&mut avr, 3), Some(23));
    assert_eq!(avr.cycle() - before, 10);
}

#[test]
fn mcucr_has_jtd_and_no_brown_out_sleep_bits() {
    // §28.6.2: JTD changes when it is written twice within four cycles.
    let twice = |gap: usize| {
        let mut program = vec![ldi(16, 0x80), out(0x35, 16)];
        program.extend(vec![nop(); gap]);
        program.push(out(0x35, 16));
        let mut avr = mega(&program);
        run_to(&mut avr, 20);
        avr.data(0x55)
    };
    assert_eq!((twice(0), twice(3), twice(4)), (0x80, 0x80, 0x00));
    // Once is not enough, and the other bits do not wait.
    let mut avr = mega(&stores(&[(0x55, 0x90)]));
    run_to(&mut avr, 20);
    assert_eq!(avr.data(0x55), 0x10);
    // Bits 6 and 5, the ATmega328P's BODS and BODSE, are not this chip's: they read 0
    // right after its timed sequence.
    let mut avr = mega(&stores(&[(0x55, 0x60), (0x55, 0x40)]));
    for _ in 0..4 {
        avr.step().unwrap();
        assert_eq!(avr.data(0x55), 0);
    }
}

#[test]
fn the_mega_in_a_circuit_has_port_f_on_avcc_and_its_comparator_on_port_e() {
    use simf_avr::{PackageNodes, TQFP100};
    use simf_core::{Circuit, NodeId};
    use simf_mcu::{Input, Probe};
    let program = Program::from_words_in(&[nop()], FLASH_BYTES_2560);
    let chip = Atmega2560::new(&program, Config::mega()).unwrap();
    // A node a pin, RESET after them.
    let count = TQFP100.mcu_pins();
    let mut circuit = Circuit::new();
    let nodes = PackageNodes {
        vcc: circuit.node("vcc"),
        avcc: circuit.node("avcc"),
        aref: circuit.node("aref"),
        ground: NodeId::GROUND,
        pins: (0..count).map(|k| circuit.node(&format!("p{k}"))).collect(),
        analog: Vec::new(),
    };
    let node = |name: &str| nodes.pins[TQFP100.index(pin(name)).unwrap()];
    let wiring = chip.wiring_at("X1", &nodes);
    // §13: port F is powered from AVCC (§26.2 gives AVCC to the ADC's port F alone).
    for (port, _, _) in PORTS {
        for bit in 0..8 {
            let Some(k) = TQFP100.index(Pin::new(port, bit)) else {
                assert!(port == PortId::G && bit > 5, "P{port:?}{bit}");
                continue;
            };
            let supply = wiring.domains[wiring.pins[k].1].supply;
            let wanted = if port == PortId::F {
                nodes.avcc
            } else {
                nodes.vcc
            };
            assert_eq!(supply, wanted, "P{port:?}{bit}");
        }
    }
    // §12.2: the BOD monitors AVCC (its thresholds at BODLEVEL 101 are about 2.7 V).
    let levels: Vec<(NodeId, bool)> = wiring
        .inputs
        .iter()
        .flatten()
        .filter_map(|input| match input {
            Input::Level { node, falling, .. } => Some((*node, *falling > 2.0)),
            _ => None,
        })
        .collect();
    assert_eq!(levels, [(nodes.vcc, false), (nodes.avcc, true)]);
    // §25: AIN0 (PE2) or the bandgap against AIN1 (PE3), then ADC0 to ADC15 (PF, PK).
    let mut against = vec!["E3".to_string()];
    against.extend((0..8).map(|k| format!("F{k}")));
    against.extend((0..8).map(|k| format!("K{k}")));
    let mut wanted = Vec::new();
    for plus in [Probe::Node(node("E2")), Probe::Volts(1.1)] {
        wanted.extend(against.iter().map(|p| (plus, Probe::Node(node(p)))));
    }
    let compared: Vec<(Probe, Probe)> = wiring
        .inputs
        .iter()
        .flatten()
        .filter_map(|input| match input {
            Input::Compare { plus, minus, .. } => Some((*plus, *minus)),
            _ => None,
        })
        .collect();
    assert_eq!(compared, wanted);
}

#[test]
fn the_comparator_takes_an_adc_input_with_mux5() {
    // Table 25-1 (ACME = 1, ADEN = 0): MUX5 = 1 and MUX2:0 = 010 is ADC10, with ADC2 at
    // MUX5 = 0. The comparisons are AIN0 against AIN1, then against ADC0 to ADC15.
    for (adcsrb, k) in [(0x40u8, 1 + 2), (0x48, 1 + 10)] {
        let mut avr = mega(&stores(&[(0x7b, adcsrb), (0x7c, 0x02)]));
        run_to(&mut avr, 20);
        assert_eq!(avr.data(0x50) & 0x20, 0, "ACO before");
        avr.set_compare(k, true, 60);
        run_to(&mut avr, 40);
        assert_eq!(avr.data(0x50) & 0x20, 0x20, "ADCSRB {adcsrb:#x}");
    }
}
