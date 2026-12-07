//! The fuses (DS40002061B §28.2, Tables 28-6, 28-8, 28-9): the clock source and its
//! start-up from reset (§9, Tables 9-4 to 9-16), the brown-out levels (the 25 °C plots,
//! Figs 31-362 to 31-364), the RESET pin, the reset vector (Tables 12-7 and 27-13), and
//! the settings SimF does not model, which are errors.

mod common;

use common::circuit::*;
use common::*;
use simf_avr::{Atmega328p, ClockSource, Config, ConfigError, Fuses, Pin, Program, Setup, StartUp};
use simf_core::{Circuit, NodeId};
use simf_mcu::{Drive, Input, Mcu};

/// A low fuse byte: CKDIV8 and CKOUT programmed or not, SUT1:0, CKSEL3:0.
fn low(ckdiv8: bool, ckout: bool, sut: u8, cksel: u8) -> u8 {
    u8::from(!ckdiv8) << 7 | u8::from(!ckout) << 6 | (sut & 3) << 4 | cksel & 0xf
}

fn decoded(low: u8, high: u8) -> Result<Setup, ConfigError> {
    Fuses {
        low,
        high,
        extended: 0xff,
    }
    .decode()
}

/// A start-up of `from_power_down` CK (the column "Start-up Time from Power-down and
/// Power-save"), `extra` CK more from reset, after the time-out.
fn start_up(from_power_down: u32, extra: u32, time_out: f64) -> StartUp {
    StartUp {
        clock_cycles: from_power_down + extra,
        time_out,
        from_power_down,
    }
}

#[test]
fn the_uno_fuses_are_a_crystal_with_the_bod_at_2_7_v() {
    let s = Fuses::UNO.decode().unwrap();
    assert_eq!(s.source, ClockSource::LowPowerCrystal);
    // Table 9-4, CKSEL0 = 1, SUT = 11: 16K CK, then 14 CK + 65 ms from reset.
    assert_eq!(s.start_up, start_up(16384, 14, 65e-3));
    assert!(!s.ckdiv8);
    assert_eq!(s.bod, Some((2.760, 2.688)));
    assert!(s.reset_pin);
    assert_eq!(s.reset_vector, 0);
    assert_eq!(
        Fuses::UNO,
        Fuses {
            low: 0xff,
            high: 0xdf,
            extended: 0xfd
        }
    );
}

#[test]
fn the_factory_fuses_are_the_rc_oscillator_divided_by_8() {
    let s = Fuses::FACTORY.decode().unwrap();
    assert_eq!(s.source, ClockSource::InternalRc);
    // Table 9-12, SUT = 10: 6 CK, then 14 CK + 65 ms.
    assert_eq!(s.start_up, start_up(6, 14, 65e-3));
    assert!(s.ckdiv8);
    assert_eq!(s.bod, None);
    assert_eq!(
        Fuses::FACTORY,
        Fuses {
            low: 0x62,
            high: 0xd9,
            extended: 0xff
        }
    );
}

/// Tables 9-4 and 9-6, by CKSEL0 and SUT1:0: the start-up from power-down (in CK) and
/// the time-out from reset; 14 CK follow from reset in every row.
const CRYSTAL_ROWS: [(u8, u8, u32, f64); 8] = [
    (0, 0b00, 258, 4.1e-3),
    (0, 0b01, 258, 65e-3),
    (0, 0b10, 1024, 0.0),
    (0, 0b11, 1024, 4.1e-3),
    (1, 0b00, 1024, 65e-3),
    (1, 0b01, 16384, 0.0),
    (1, 0b10, 16384, 4.1e-3),
    (1, 0b11, 16384, 65e-3),
];

#[test]
fn every_row_of_the_crystal_tables() {
    for (cksel31, source) in [
        (0b100, ClockSource::LowPowerCrystal),
        (0b101, ClockSource::LowPowerCrystal),
        (0b110, ClockSource::LowPowerCrystal),
        (0b111, ClockSource::LowPowerCrystal),
        (0b011, ClockSource::FullSwingCrystal),
    ] {
        for (cksel0, sut, ck, time_out) in CRYSTAL_ROWS {
            let cksel = cksel31 << 1 | cksel0;
            let s = decoded(low(false, false, sut, cksel), 0xdf).unwrap();
            assert_eq!(s.source, source, "CKSEL {cksel:04b}");
            assert_eq!(
                s.start_up,
                start_up(ck, 14, time_out),
                "CKSEL {cksel:04b}, SUT {sut:02b}"
            );
            assert_eq!(s.source.pins(), 0xc0, "a crystal takes PB6 and PB7");
            assert_eq!(s.source.nominal(), None);
        }
    }
}

#[test]
fn the_low_frequency_crystal() {
    // Table 9-10 by CKSEL (1K CK, 32K CK); Table 9-9 by SUT: 4 CK, + 4.1 ms, + 65 ms.
    for (cksel, ck) in [(0b0100, 1024), (0b0101, 32768)] {
        for (sut, time_out) in [(0b00, 0.0), (0b01, 4.1e-3), (0b10, 65e-3)] {
            let s = decoded(low(false, false, sut, cksel), 0xdf).unwrap();
            assert_eq!(s.source, ClockSource::LowFrequencyCrystal);
            assert_eq!(
                s.start_up,
                start_up(ck, 4, time_out),
                "{cksel:04b} {sut:02b}"
            );
        }
        assert!(matches!(
            decoded(low(false, false, 0b11, cksel), 0xdf),
            Err(ConfigError::Reserved(_))
        ));
    }
}

#[test]
fn the_internal_oscillators_and_the_external_clock() {
    // Tables 9-12 (8 MHz RC), 9-14 (128 kHz, which prints 4 ms and 64 ms) and 9-16
    // (external): 6 CK from power-down, then 14 CK and the time-out by SUT.
    for (cksel, source, short, long) in [
        (0b0010, ClockSource::InternalRc, 4.1e-3, 65e-3),
        (0b0011, ClockSource::Internal128k, 4e-3, 64e-3),
        (0b0000, ClockSource::External, 4.1e-3, 65e-3),
    ] {
        for (sut, time_out) in [(0b00, 0.0), (0b01, short), (0b10, long)] {
            let s = decoded(low(false, false, sut, cksel), 0xdf).unwrap();
            assert_eq!(s.source, source);
            assert_eq!(
                s.start_up,
                start_up(6, 14, time_out),
                "{cksel:04b} {sut:02b}"
            );
        }
        assert!(matches!(
            decoded(low(false, false, 0b11, cksel), 0xdf),
            Err(ConfigError::Reserved(_))
        ));
    }
    assert_eq!(ClockSource::InternalRc.nominal(), Some(8e6));
    assert_eq!(ClockSource::Internal128k.nominal(), Some(128e3));
    assert_eq!(ClockSource::External.nominal(), None);
    assert_eq!(ClockSource::InternalRc.pins(), 0);
    assert_eq!(ClockSource::Internal128k.pins(), 0);
    assert_eq!(ClockSource::External.pins(), 0x40, "XTAL1 is PB6");
    assert_eq!(ClockSource::LowFrequencyCrystal.pins(), 0xc0);
}

#[test]
fn with_rstdisbl_programmed_the_bod_enabled_row_of_the_rc_oscillators_adds_4_1_ms() {
    // Notes to Tables 9-12 and 9-14; Table 9-16 has none.
    for (cksel, time_out) in [(0b0010, 4.1e-3), (0b0011, 4.1e-3), (0b0000, 0.0)] {
        let s = decoded(low(false, false, 0b00, cksel), 0x5f).unwrap();
        assert_eq!(s.start_up, start_up(6, 14, time_out), "CKSEL {cksel:04b}");
        assert!(!s.reset_pin, "RSTDISBL programmed: PC6 is an I/O pin");
    }
}

#[test]
fn reserved_clock_sources_and_bod_levels_are_errors() {
    assert!(matches!(
        decoded(low(false, false, 0b10, 0b0001), 0xdf),
        Err(ConfigError::Reserved(_))
    ));
    for extended in [0xf8, 0xf9, 0xfa, 0xfb] {
        let fuses = Fuses {
            extended,
            ..Fuses::UNO
        };
        assert!(
            matches!(fuses.decode(), Err(ConfigError::Reserved(_))),
            "{extended:#x}"
        );
    }
}

#[test]
fn the_bod_levels_are_the_25_c_plots() {
    // Figs 31-362 to 31-364 (pp.517-518): rising and falling levels.
    for (extended, bod) in [
        (0xff, None),
        (0xfe, Some((1.829, 1.797))),
        (0xfd, Some((2.760, 2.688))),
        (0xfc, Some((4.350, 4.274))),
        // The unused bits 7:3 do not matter.
        (0x05, Some((2.760, 2.688))),
    ] {
        let fuses = Fuses {
            extended,
            ..Fuses::UNO
        };
        assert_eq!(fuses.decode().unwrap().bod, bod, "{extended:#x}");
    }
}

#[test]
fn settings_simf_does_not_model_are_errors() {
    // CKOUT (the clock on PB0), DWEN (debugWIRE on RESET).
    for (fuses, what) in [
        (
            Fuses {
                low: 0xbf,
                ..Fuses::UNO
            },
            "CKOUT",
        ),
        (
            Fuses {
                high: 0x9f,
                ..Fuses::UNO
            },
            "DWEN",
        ),
    ] {
        match fuses.decode() {
            Err(ConfigError::NotModeled(message)) => {
                assert!(message.contains(what), "{what}: {message}");
            }
            other => panic!("{what}: {other:?}"),
        }
    }
}

#[test]
fn wdton_is_hfuse_bit_4() {
    // Table 28-8: WDTON is bit 4 of the high byte, programmed when 0; EESAVE (bit 3)
    // matters only to a chip erase, which SimF does not do.
    for (high, wdton) in [(0xdf, false), (0xcf, true), (0xd7, false), (0xc7, true)] {
        let fuses = Fuses { high, ..Fuses::UNO };
        assert_eq!(fuses.decode().unwrap().wdton, wdton, "{high:#x}");
    }
}

#[test]
fn bootrst_starts_the_program_at_the_boot_section() {
    // Table 27-13 (words), BOOTSZ1:0 in hfuse bits 2:1, BOOTRST bit 0 programmed.
    for (high, vector) in [
        (0xdf, 0),
        (0xde, 0x3f00),
        (0xdc, 0x3e00),
        (0xda, 0x3c00),
        (0xd8, 0x3800),
    ] {
        let s = decoded(0xc0, high).unwrap();
        assert_eq!(s.reset_vector, vector, "hfuse {high:#x}");
    }
    // The program at 0x3f00 makes PB5 an output; the one at 0 makes PB4 one.
    let mut words = vec![nop(); 0x3f04];
    for (at, bit) in [(0, 4), (0x3f00, 5)] {
        words[at] = sbi(DDRB, bit);
        words[at + 1..at + 4].copy_from_slice(&sleep_idle());
    }
    let program = Program::from_words(&words);
    for (high, pin) in [(0xdf, Pin::b(4)), (0xde, Pin::b(5))] {
        let fuses = Fuses { high, ..FAST };
        let mut chip = powered(&program, fuses, MHZ16);
        let made = run_to(&mut chip, FAST_START + 10);
        assert_eq!(made, [change(FAST_START + 4, pin, Drive::Low)], "{high:#x}");
    }
}

#[test]
fn an_internal_oscillator_runs_at_its_own_frequency() {
    let program = Program::from_words(&[nop()]);
    let config = |clock, low| Config {
        clock,
        fuses: Fuses { low, ..Fuses::UNO },
        tosc: Config::TOSC,
    };
    // 0xe2: the RC oscillator at 8 MHz; 0xe3: the 128 kHz one.
    assert!(Atmega328p::new(&program, config(8e6, 0xe2)).is_ok());
    assert!(Atmega328p::new(&program, config(128e3, 0xe3)).is_ok());
    for (clock, low) in [(16e6, 0xe2), (1e6, 0xe3)] {
        assert!(
            matches!(
                Atmega328p::new(&program, config(clock, low)),
                Err(ConfigError::Clock { .. })
            ),
            "{clock} with {low:#x}"
        );
    }
    for clock in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            Atmega328p::new(&program, config(clock, 0xff)),
            Err(ConfigError::Frequency(_))
        ));
    }
    let chip = Atmega328p::new(&program, config(8e6, 0xe2)).unwrap();
    assert_eq!(chip.tick(), 0.5 / 8e6);
}

#[test]
fn the_timer_crystal_is_a_positive_frequency() {
    let program = Program::from_words(&[nop()]);
    assert_eq!(Config::uno().tosc, 32768.0);
    for tosc in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let config = Config {
            tosc,
            ..Config::uno()
        };
        match Atmega328p::new(&program, config) {
            Err(e @ ConfigError::TimerCrystal(_)) => {
                assert!(e.to_string().contains("tosc"), "{e}")
            }
            other => panic!("tosc = {tosc}: {other:?}"),
        }
    }
    // Any positive frequency, used or not.
    for tosc in [1.0, 32768.0, 1e6] {
        let config = Config {
            tosc,
            ..Config::uno()
        };
        assert!(Atmega328p::new(&program, config).is_ok(), "{tosc}");
    }
}

/// Writes 0xff to DDRx and PORTx, then reads DDRx, PORTx and PINx into r17, r18, r19.
fn write_and_read(ddr: u8, port: u8, pin: u8) -> Program {
    program(&[
        &put(ddr, 0xff),
        &put(port, 0xff),
        &[in_(17, ddr), in_(18, port), nop(), in_(19, pin)],
        &sleep_idle(),
    ])
}

#[test]
fn the_oscillator_takes_pb6_and_pb7() {
    // With every pin high from outside: the taken pins read 0 in DDRB, PORTB and PINB,
    // and float.
    let program = write_and_read(DDRB, PORTB, PINB);
    for (low, mask, clock) in [
        (0xc0, 0xbf, MHZ16), // external clock: XTAL1 is PB6
        (0xff, 0x3f, MHZ16), // crystal
        (0xe2, 0xff, 8e6),   // RC oscillator: both are I/O
    ] {
        let fuses = Fuses { low, ..FAST };
        let mut chip = powered(&program, fuses, clock);
        for k in 0..23 {
            chip.set_initial_input(k, true);
        }
        let start = chip.next_step().unwrap();
        run_to(&mut chip, start + 100);
        let core = chip.core();
        assert_eq!(
            (core.register(17), core.register(18), core.register(19)),
            (mask, mask, mask),
            "lfuse {low:#x}"
        );
        for bit in [6, 7] {
            let k = index(Pin::b(bit));
            let expected = if mask & 1 << bit != 0 {
                Drive::High
            } else {
                FLOATS
            };
            assert_eq!(chip.drive(k), expected, "PB{bit}, lfuse {low:#x}");
        }
    }
}

#[test]
fn pc6_is_reset_unless_rstdisbl_is_programmed() {
    let program = write_and_read(DDRC, PORTC, PINC);
    for (high, mask) in [(0xdf, 0x3f), (0x5f, 0x7f)] {
        let fuses = Fuses { high, ..FAST };
        let mut chip = powered(&program, fuses, MHZ16);
        for k in 0..23 {
            chip.set_initial_input(k, true);
        }
        run_to(&mut chip, FAST_START + 100);
        let core = chip.core();
        assert_eq!(
            (core.register(17), core.register(18), core.register(19)),
            (mask, mask, mask),
            "hfuse {high:#x}"
        );
        // As RESET, the pin is its pull-up, whatever DDRC and PORTC say.
        let expected = if high == 0xdf {
            Drive::Input { pull_up: true }
        } else {
            Drive::High
        };
        assert_eq!(chip.drive(index(Pin::c(6))), expected, "hfuse {high:#x}");
    }
}

#[test]
fn as_reset_pc6_never_sets_pcif1() {
    // PCINT14 enabled; PC6 low for 0.5 µs (16 ticks, shorter than tRST): no reset, and
    // PCIF1 only where PC6 is an I/O pin.
    let program = program(&[
        &store(PCMSK1, 0x40),
        &[nop(); 40],
        &[in_(17, PCIFR)],
        &sleep_idle(),
    ]);
    for (high, pcif1) in [(0xdf, 0), (0x5f, 2)] {
        let fuses = Fuses { high, ..FAST };
        let mut chip = powered(&program, fuses, MHZ16);
        let pc6 = index(Pin::c(6));
        chip.set_input(pc6, false, FAST_START + 20);
        chip.set_input(pc6, true, FAST_START + 36);
        run_to(&mut chip, FAST_START + 200);
        assert_eq!(chip.core().register(17), pcif1, "hfuse {high:#x}");
        assert_eq!(chip.core().data(0x54), 1, "MCUSR: only PORF, no reset");
    }
}

#[test]
fn the_wiring_follows_the_fuses() {
    let program = Program::from_words(&[nop()]);
    let mut c = Circuit::new();
    let (vcc, avcc) = (c.node("vcc"), c.node("avcc"));
    let pins: [NodeId; 23] = std::array::from_fn(|k| c.node(&format!("p{k}")));
    let nodes = simf_avr::Nodes {
        vcc,
        avcc,
        aref: c.node("aref"),
        ground: NodeId::GROUND,
        pins,
    };
    let chip = Atmega328p::new(&program, Config::uno()).unwrap();
    let w = chip.wiring("U1", &nodes);
    assert_eq!(w.name, "U1");
    assert_eq!(w.domains.len(), 3, "VCC, AVCC and the RESET pin");
    assert_eq!(
        (
            w.domains[0].supply,
            w.domains[1].supply,
            w.domains[2].supply
        ),
        (vcc, avcc, vcc)
    );
    // PC6 (DIP 1) is the RESET pin; PC0-PC3 (DIP 23-26) are on AVCC.
    assert_eq!(w.pins[0], (pins[0], 2));
    for pin in [Pin::c(0), Pin::c(1), Pin::c(2), Pin::c(3)] {
        assert_eq!(w.pins[index(pin)].1, 1, "{pin}");
    }
    for pin in [Pin::c(4), Pin::c(5), Pin::b(0), Pin::d(7)] {
        assert_eq!(w.pins[index(pin)].1, 0, "{pin}");
    }
    // The crystal's pins read nothing; POR and BOD read VCC; then the comparator's 14
    // comparisons: AIN0 (PD6) or the bandgap against AIN1 (PD7) or ADC0 to ADC5, each
    // with tACID on VCC. The ADC samples PC0 to PC5, AREF and AVCC.
    assert_eq!(w.inputs.len(), 39);
    let delay = Some(simf_mcu::Delay {
        domain: 0,
        points: [(2.7, 750e-9), (4.0, 500e-9)],
    });
    let node = |pin: Pin| pins[index(pin)];
    assert_eq!(
        w.inputs[25],
        Some(Input::Compare {
            plus: simf_mcu::Probe::Node(node(Pin::d(6))),
            minus: simf_mcu::Probe::Node(node(Pin::d(7))),
            delay
        })
    );
    assert_eq!(
        w.inputs[25 + 7 + 4],
        Some(Input::Compare {
            plus: simf_mcu::Probe::Volts(1.1),
            minus: simf_mcu::Probe::Node(node(Pin::c(3))),
            delay
        })
    );
    let adc: Vec<NodeId> = (0..6).map(|b| node(Pin::c(b))).collect();
    assert_eq!(w.analog[..6], adc[..]);
    assert_eq!(w.analog[6..], [nodes.aref, avcc]);
    assert_eq!(w.inputs[index(Pin::b(6))], None);
    assert_eq!(w.inputs[index(Pin::b(7))], None);
    assert_eq!(w.inputs[3], Some(Input::Pin(3)));
    assert_eq!(
        w.inputs[23],
        Some(Input::Level {
            node: vcc,
            rising: 1.4,
            falling: 1.3
        })
    );
    assert_eq!(
        w.inputs[24],
        Some(Input::Level {
            node: vcc,
            rising: 2.760,
            falling: 2.688
        })
    );
    // With the BOD off, RSTDISBL programmed and the RC oscillator: no BOD input, PC6 on
    // VCC, PB6 and PB7 read.
    let config = Config {
        clock: 8e6,
        fuses: Fuses {
            low: 0xe2,
            high: 0x5f,
            extended: 0xff,
        },
        tosc: Config::TOSC,
    };
    let chip = Atmega328p::new(&program, config).unwrap();
    let w = chip.wiring("U2", &nodes);
    assert_eq!(w.domains.len(), 2);
    assert_eq!(w.pins[0], (pins[0], 0));
    assert_eq!(w.inputs[24], None);
    assert_eq!(w.inputs[index(Pin::b(6))], Some(Input::Pin(6)));
}
