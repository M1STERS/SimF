//! Two ATmega328Ps talking over their serial interfaces in circuits built in Rust:
//! USART0 both ways, SPI master to slave, USART0 in Master SPI mode to an SPI slave,
//! TWI master to slave on a bus with pull-ups and capacitance, and two TWI masters
//! arbitrating. Each runs with the scheduler running ahead and in lockstep, which must
//! give the same events. Running ahead, an input that a serial interface reacts to
//! inside an instruction rolls the chip back and is taken at its time; in lockstep,
//! which never rolls back, it is read at the end of the instruction running when it
//! comes (as Timer0's T0 pin is), so lockstep may be later by up to an instruction
//! for each input, which adds up over a TWI byte, whose halves count from SCL's edges.

mod common;

use std::sync::{Arc, Mutex};

use common::circuit::*;
use common::*;
use simf_avr::{Atmega328p, Config, Pin, Program};
use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::{Circuit, NodeId, Simulator, Transient};
use simf_mcu::{Activity, Drive, Speculation};

// I/O addresses (IN, OUT).
const SPCR: u8 = 0x2c;
const SPSR: u8 = 0x2d;
const SPDR: u8 = 0x2e;
// Data addresses (LDS, STS).
const UCSR0A: u16 = 0xc0;
const UCSR0B: u16 = 0xc1;
const UCSR0C: u16 = 0xc2;
const UBRR0L: u16 = 0xc4;
const UDR0: u16 = 0xc6;
const TWBR: u16 = 0xb8;
const TWAR: u16 = 0xba;
const TWDR: u16 = 0xbb;
const TWCR: u16 = 0xbc;

const TWINT: u8 = 0x80;
const TWEA: u8 = 0x40;
const TWSTA: u8 = 0x20;
const TWSTO: u8 = 0x10;
const TWEN: u8 = 0x04;

/// A tick at 16 MHz, in seconds.
const TICK: f64 = 0.5 / MHZ16;

/// How much later lockstep may be: an instruction (up to 4 cycles here) for each
/// input; for a TWI byte, over its nine bits (2 µs).
const ONE_INPUT: f64 = 8.0 * TICK;
const TWI_BYTES: f64 = 64.0 * TICK;

/// Two chips, U1 (nodes `a_…`) and U2 (`b_…`), on a 5 V supply, with `wires` (100 Ω
/// from a pin of U1 to a pin of U2, or the other way) and what `extra` adds.
fn two_chips(
    programs: [&Program; 2],
    wires: &[(Pin, Pin, bool)],
    extra: impl FnOnce(&mut Circuit),
    speculation: Speculation,
) -> (Simulator, [Arc<Mutex<Activity>>; 2]) {
    let mut c = Circuit::new();
    let vcc = c.node("vcc");
    c.add_device(VoltageSource::new("VCC", vcc, NodeId::GROUND, 5.0).unwrap())
        .unwrap();
    let config = Config {
        clock: MHZ16,
        fuses: FAST,
        tosc: Config::TOSC,
    };
    let mut activity = Vec::new();
    for (name, prefix, program) in [("U1", "a_", programs[0]), ("U2", "b_", programs[1])] {
        let chip = Atmega328p::new(program, config).unwrap();
        activity.push(add_chip(
            &mut c,
            name,
            prefix,
            chip,
            (vcc, vcc),
            Some(speculation),
        ));
    }
    for (k, &(a, b, a_drives)) in wires.iter().enumerate() {
        let (from, to) = if a_drives {
            (node("a_", a), node("b_", b))
        } else {
            (node("b_", b), node("a_", a))
        };
        let (from, to) = (c.node(&from), c.node(&to));
        c.add_device(Resistor::new(format!("RW{k}"), from, to, 100.0).unwrap())
            .unwrap();
    }
    extra(&mut c);
    let [a, b] = activity.try_into().unwrap();
    (Simulator::new(c).unwrap(), [a, b])
}

/// Adds `ohms` from node `name` to VCC.
fn pull_up(c: &mut Circuit, name: &str, ohms: f64, tag: &str) {
    let (node, vcc) = (c.node(name), c.node("vcc"));
    c.add_device(Resistor::new(format!("RP{tag}"), node, vcc, ohms).unwrap())
        .unwrap();
}

/// The events of a transient to `tstop`: (time, words).
fn events(sim: &mut Simulator, tstop: f64) -> Vec<(f64, String)> {
    let tran = sim.transient(&Transient::new(0.0, tstop)).unwrap();
    tran.events
        .iter()
        .map(|e| (e.time, e.what.clone()))
        .collect()
}

/// The words of `events` that start with `prefix`.
fn words(events: &[(f64, String)], prefix: &str) -> Vec<String> {
    events
        .iter()
        .filter(|(_, w)| w.starts_with(prefix))
        .map(|(_, w)| w.clone())
        .collect()
}

/// Runs `build` ahead and in lockstep: the events must be the same, at times within
/// `slack` seconds (0: equal).
fn ahead_and_lockstep(
    build: impl Fn(Speculation) -> (Simulator, [Arc<Mutex<Activity>>; 2]),
    tstop: f64,
    slack: f64,
) -> Vec<(f64, String)> {
    let (mut sim, _) = build(Speculation::default_for(2));
    let ahead = events(&mut sim, tstop);
    let (mut sim, _) = build(Speculation::Off);
    let lockstep = events(&mut sim, tstop);
    assert_eq!(ahead.len(), lockstep.len(), "{ahead:#?}\n{lockstep:#?}");
    for ((ta, wa), (tl, wl)) in ahead.iter().zip(&lockstep) {
        assert_eq!(wa, wl);
        assert!(
            (ta - tl).abs() <= slack,
            "{wa}: {ta} ahead, {tl} in lockstep"
        );
    }
    ahead
}

/// A chip sending `byte` and receiving at 117.6 kBd (U2X0, UBRR0 = 16).
fn usart_program(byte: u8) -> Program {
    program(&[
        &store(UBRR0L, 16),
        &store(UCSR0A, 0x02),
        &store(UCSR0B, 0x18),
        &store(UDR0, byte),
        &[rjmp(-1)],
    ])
}

#[test]
fn two_chips_talk_over_usart0_both_ways() {
    let (a, b) = (usart_program(b'A'), usart_program(b'B'));
    let build = |speculation| {
        two_chips(
            [&a, &b],
            &[(Pin::d(1), Pin::d(0), true), (Pin::d(0), Pin::d(1), false)],
            |c| {
                pull_up(c, "a_pd0", 10e3, "1");
                pull_up(c, "b_pd0", 10e3, "2");
            },
            speculation,
        )
    };
    let all = ahead_and_lockstep(build, 200e-6, 0.0);
    assert_eq!(
        words(&all, "U1"),
        [
            "U1 USART0 received 0x42 'B'",
            "U1 USART0 sends at 117647 baud, 8N1",
            "U1 USART0 sent 0x41 'A'"
        ]
    );
    assert_eq!(
        words(&all, "U2"),
        [
            "U2 USART0 received 0x41 'A'",
            "U2 USART0 sends at 117647 baud, 8N1",
            "U2 USART0 sent 0x42 'B'"
        ]
    );
}

/// A wait while `bit` of I/O register `address` is clear: IN, SBRS, RJMP back.
fn wait_io(address: u8, bit: u8) -> [u16; 3] {
    [in_(17, address), sbrs(17, bit), rjmp(-3)]
}

#[test]
fn an_spi_master_and_slave_swap_bytes_and_the_slave_echoes() {
    // U1, a master at fosc/16 with SS (PB2) an output, selects U2 and sends 0x3C, then
    // 0x11. U2 has 0xA5 to send, then nothing new: it sends back 0x3C.
    let master = program(&[
        &put(DDRB, 0x2c),
        &put(PORTB, 0x04),
        &put(SPCR, 0x51),
        &[cbi(PORTB, 2)],
        &put(SPDR, 0x3c),
        &wait_io(SPSR, 7),
        &[in_(18, SPDR)],
        &put(SPDR, 0x11),
        &wait_io(SPSR, 7),
        &[in_(19, SPDR), sbi(PORTB, 2), rjmp(-1)],
    ]);
    let slave = program(&[
        &put(DDRB, 0x10),
        &put(SPCR, 0x40),
        &put(SPDR, 0xa5),
        &[rjmp(-1)],
    ]);
    let build = |speculation| {
        two_chips(
            [&master, &slave],
            &[
                (Pin::b(3), Pin::b(3), true),
                (Pin::b(4), Pin::b(4), false),
                (Pin::b(5), Pin::b(5), true),
                (Pin::b(2), Pin::b(2), true),
            ],
            |_| {},
            speculation,
        )
    };
    let all = ahead_and_lockstep(build, 40e-6, ONE_INPUT);
    assert_eq!(
        words(&all, "U1"),
        [
            "U1 SPI master sent 0x3c, received 0xa5",
            "U1 SPI master sent 0x11, received 0x3c"
        ]
    );
    assert_eq!(
        words(&all, "U2"),
        [
            "U2 SPI slave sent 0xa5, received 0x3c",
            "U2 SPI slave sent 0x3c, received 0x11"
        ]
    );
}

#[test]
fn usart0_in_master_spi_mode_talks_to_an_spi_slave() {
    // U1: XCK (PD4) and TXD outputs, MSPIM mode 0 MSB first, UBRR0 = 7 (XCK = fosc/16),
    // sends 0x5A. U2: an SPI slave, SS held low, with 0xC3 to send.
    let master = program(&[
        &put(DDRD, 0x12),
        &store(UCSR0C, 0xc0),
        &store(UCSR0B, 0x18),
        &store(UBRR0L, 7),
        &store(UDR0, 0x5a),
        &[rjmp(-1)],
    ]);
    let slave = program(&[
        &put(DDRB, 0x10),
        &put(SPCR, 0x40),
        &put(SPDR, 0xc3),
        &[rjmp(-1)],
    ]);
    let build = |speculation| {
        two_chips(
            [&master, &slave],
            &[
                (Pin::d(4), Pin::b(5), true),
                (Pin::d(1), Pin::b(3), true),
                (Pin::d(0), Pin::b(4), false),
            ],
            |c| {
                let ss = c.node("b_pb2");
                c.add_device(Resistor::new("RSS", ss, NodeId::GROUND, 1e3).unwrap())
                    .unwrap();
            },
            speculation,
        )
    };
    let all = ahead_and_lockstep(build, 40e-6, ONE_INPUT);
    assert_eq!(
        words(&all, "U1"),
        ["U1 USART0 received 0xc3", "U1 USART0 sent 0x5a 'Z'"]
    );
    assert_eq!(words(&all, "U2"), ["U2 SPI slave sent 0xc3, received 0x5a"]);
}

/// A wait while TWINT is clear: LDS TWCR, SBRS, RJMP back.
fn wait_twint() -> Vec<u16> {
    [lds(17, TWCR).to_vec(), vec![sbrs(17, 7), rjmp(-4)]].concat()
}

/// A TWI master (TWBR = 12: a period of 40 cycles, 400 kHz) writing 0x42 to the slave
/// at 0x10, then a STOP.
fn twi_master() -> Program {
    program(&[
        &store(TWBR, 12),
        &store(TWCR, TWINT | TWSTA | TWEN),
        &wait_twint(),
        &store(TWDR, 0x20),
        &store(TWCR, TWINT | TWEN),
        &wait_twint(),
        &store(TWDR, 0x42),
        &store(TWCR, TWINT | TWEN),
        &wait_twint(),
        &store(TWCR, TWINT | TWSTO | TWEN),
        &[rjmp(-1)],
    ])
}

/// A TWI slave at 0x10 that clears TWINT, with TWEA, each time it sets.
fn twi_slave() -> Program {
    program(&[
        &store(TWAR, 0x20),
        &store(TWCR, TWEA | TWEN),
        &wait_twint(),
        &store(TWCR, TWINT | TWEA | TWEN),
        &[rjmp(-8)],
    ])
}

/// The bus: SDA and SCL of both chips joined, each with 4.7 kΩ to VCC and `farads` to
/// ground.
fn twi_bus(farads: f64) -> impl Fn(&mut Circuit) {
    move |c: &mut Circuit| {
        for (k, line) in ["pc4", "pc5"].into_iter().enumerate() {
            pull_up(c, &format!("a_{line}"), 4.7e3, &format!("{k}"));
            let node = c.node(&format!("a_{line}"));
            c.add_device(Capacitor::new(format!("CB{k}"), node, NodeId::GROUND, farads).unwrap())
                .unwrap();
        }
    }
}

/// The times (in ticks) at which a chip pulled SCL low, from what it recorded.
fn scl_falls(activity: &Arc<Mutex<Activity>>) -> Vec<u64> {
    changes_of(&snapshot(activity), Pin::c(5))
        .into_iter()
        .filter(|&(_, d)| d == Drive::Low)
        .map(|(t, _)| t)
        .collect()
}

#[test]
fn a_twi_master_writes_to_a_slave_and_the_bus_rc_slows_its_clock() {
    let (master, slave) = (twi_master(), twi_slave());
    let (master, slave) = (&master, &slave);
    let build = |farads: f64| {
        move |speculation| {
            two_chips(
                [master, slave],
                &[(Pin::c(4), Pin::c(4), true), (Pin::c(5), Pin::c(5), true)],
                twi_bus(farads),
                speculation,
            )
        }
    };
    let all = ahead_and_lockstep(build(10e-12), 100e-6, TWI_BYTES);
    assert_eq!(
        words(&all, "U1"),
        [
            "U1 TWI 0x08: A START condition has been transmitted",
            "U1 TWI 0x18: SLA+W has been transmitted; ACK has been received (address 0x10 write)",
            "U1 TWI 0x28: Data byte has been transmitted; ACK has been received (data 0x42)",
        ]
    );
    assert_eq!(
        words(&all, "U2")
            .iter()
            .map(|w| w[..11].to_string())
            .collect::<Vec<_>>(),
        ["U2 TWI 0x60", "U2 TWI 0x80", "U2 TWI 0xa0"]
    );
    // The master's SCL period: 40 cycles (80 ticks) and a little with 10 pF; longer with
    // 400 pF (4.7 kΩ · 400 pF = 1.9 µs to rise).
    let period = |farads: f64| {
        let (mut sim, [a, _]) = build(farads)(Speculation::Off);
        sim.transient(&Transient::new(0.0, 100e-6)).unwrap();
        let falls = scl_falls(&a);
        falls[3] - falls[2]
    };
    let (fast, slow) = (period(10e-12), period(400e-12));
    assert!((80..90).contains(&fast), "{fast} ticks with 10 pF");
    assert!(
        slow > fast + 20,
        "{slow} ticks with 400 pF, {fast} with 10 pF"
    );
}

#[test]
fn two_twi_masters_arbitrate_and_the_loser_is_addressed() {
    // Both start at once. U1 sends 0x50's address byte (0xA0), U2 0x10's (0x20): U1's
    // first bit, 1, loses to U2's 0. U1 is 0x10 (TWAR = 0x20): it ACKs, 0x68; U2 gets
    // its ACK, 0x18.
    let contender = |own: u8, sla: u8| {
        program(&[
            &store(TWBR, 12),
            &store(TWAR, own),
            &store(TWCR, TWINT | TWSTA | TWEN | TWEA),
            &wait_twint(),
            &store(TWDR, sla),
            &store(TWCR, TWINT | TWEN | TWEA),
            &wait_twint(),
            &[rjmp(-1)],
        ])
    };
    let (a, b) = (contender(0x20, 0xa0), contender(0x00, 0x20));
    let build = |speculation| {
        two_chips(
            [&a, &b],
            &[(Pin::c(4), Pin::c(4), true), (Pin::c(5), Pin::c(5), true)],
            twi_bus(10e-12),
            speculation,
        )
    };
    let all = ahead_and_lockstep(build, 60e-6, TWI_BYTES);
    let codes = |prefix| {
        words(&all, prefix)
            .iter()
            .map(|w| w[..11].to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(codes("U1"), ["U1 TWI 0x08", "U1 TWI 0x68"]);
    assert_eq!(codes("U2"), ["U2 TWI 0x08", "U2 TWI 0x18"]);
}
