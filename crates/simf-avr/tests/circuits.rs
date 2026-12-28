//! ATmega328Ps in circuits built in Rust: an LED blinking, buttons through an RC into
//! an interrupt, two chips talking, the scheduler with and without speculation, and the
//! chip at DC, in AC and with `uic`.

mod common;

use common::circuit::*;
use common::*;
use simf_avr::{Atmega328p, BOD_INPUT, Config, Fuses, POR_INPUT, Pin, Program};
use simf_core::elements::{Resistor, VoltageSource};
use simf_core::waveform::{Pulse, SourceValue, Waveform};
use simf_core::{AcScale, AcSweep, Circuit, DcSweep, NodeId, SimOptions, Simulator, Transient};
use simf_mcu::{Activity, Drive, Mcu, Speculation, Ticks};

const TICK: f64 = 0.5 / MHZ16;

/// The Uno's fuses with the crystal's "BOD enabled" start-up: 16K CK + 14 CK.
const QUICK_UNO: Fuses = Fuses {
    low: 0xdf,
    ..Fuses::UNO
};

/// Toggles PB5 every 4n + 5 cycles: SBI PINB, a delay loop of n SBIW/BRNE, RJMP.
fn blink(n: u16) -> Program {
    program(&[&[
        sbi(DDRB, 5),
        sbi(PINB, 5),
        ldi(24, n as u8),
        ldi(25, (n >> 8) as u8),
        sbiw(24, 1),
        brne(-2),
        rjmp(-6),
    ]])
}

#[test]
fn an_led_blinks_at_the_cycle_exact_period() {
    // n = 1000: a toggle every 4005 cycles, 8010 ticks (250.3125 µs), from T0 + 8.
    let t0: Ticks = 2 * (16384 + 14);
    let mut bench = bench(
        &blink(1000),
        Config {
            clock: MHZ16,
            fuses: QUICK_UNO,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        None,
        &[(Pin::b(5), Load::Led(220.0))],
        None,
    );
    let tran = bench.sim.transient(&Transient::new(0.0, 3.6e-3)).unwrap();
    let a = snapshot(&bench.activity);
    let made = changes_of(&a, Pin::b(5));
    assert_eq!(made[0], (t0 + 4, Drive::Low));
    assert!(made.len() > 8, "{made:?}");
    for (k, &(t, drive)) in made[1..].iter().enumerate() {
        assert_eq!(t, t0 + 8 + 8010 * k as Ticks, "toggle {k}");
        let high = k % 2 == 0;
        assert_eq!(drive, if high { Drive::High } else { Drive::Low });
    }
    // The node follows: each toggle crosses 2.5 V at its time, within a nanosecond.
    let (time, v) = (times(&tran), values(&tran, "V(pb5)"));
    let crossings: Vec<f64> = (1..time.len())
        .filter(|&k| (v[k - 1] - 2.5) * (v[k] - 2.5) < 0.0)
        .map(|k| time[k])
        .collect();
    assert_eq!(crossings.len(), made.len() - 1, "{crossings:?}");
    for (c, &(t, _)) in crossings.iter().zip(&made[1..]) {
        assert!((c - t as f64 * TICK).abs() < 1e-9, "{c} against {t}");
    }
    // The LED is on while PB5 is high: about 12 mA through 220 Ω.
    let on = (made[1].0 + 100) as f64 * TICK;
    let i = (at(&tran, "V(pb5)", on) - at(&tran, "V(a0)", on)) / 220.0;
    assert!((8e-3..16e-3).contains(&i), "{i} A");
}

/// Asleep from tick 70 with `enable`d interrupts; the handler at `vector` toggles PB5.
fn sleeper(enable: &[[u16; 3]], vector: usize) -> Program {
    let mut main = vec![sbi(DDRB, 5)];
    for words in enable {
        main.extend(words);
    }
    main.extend(put(SMCR, 1));
    main.extend([nop(), sei(), sleep(), rjmp(-2)]);
    layout(&main, &[(vector, &[sbi(PINB, 5), reti()])])
}

/// A button on `pin`: 5 V falling to 0 at 2 ms, through 10 kΩ, with 100 nF on the pin
/// (1 ms). Returns the activity.
fn button(program: &Program, pin: Pin) -> Activity {
    let source = Load::Source {
        value: pwl(&[(0.0, 5.0), (2e-3, 5.0), (2.000001e-3, 0.0)]),
        ohms: 10e3,
        farads: 100e-9,
    };
    let mut bench = bench(
        program,
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        None,
        &[(pin, source)],
        None,
    );
    bench.sim.transient(&Transient::new(0.0, 4e-3)).unwrap();
    snapshot(&bench.activity)
}

/// Where an interrupt from a change of input `input` at tick `x` toggles PB5, the chip
/// asleep: latched at the next falling edge (odd ticks), the flag 5 ticks later, where
/// it wakes; 16 ticks to wake and enter, SBI PINB 4.
fn handled(x: Ticks) -> Ticks {
    (x | 1) + 5 + 16 + 4
}

#[test]
fn a_button_through_an_rc_interrupts_on_int0_and_on_a_pin_change() {
    // The pin falls through VIL (2.09 V at 5 V) at 2 ms + 1 ms·ln(5/2.09).
    let crossing = 2e-3 + 1e-3 * (5.0f64 / 2.09).ln();
    for (program, pin) in [
        (
            sleeper(
                &[store(EICRA, 0b10), [ldi(16, 1), out(EIMSK, 16), nop()]],
                1,
            ),
            Pin::d(2),
        ),
        (sleeper(&[store(PCICR, 1), store(PCMSK0, 1)], 3), Pin::b(0)),
    ] {
        let a = button(&program, pin);
        let seen = inputs_of(&a, index(pin));
        assert_eq!(seen.len(), 1, "{pin}: {seen:?}");
        let (x, high) = seen[0];
        assert!(!high);
        // The RC is integrated to about a millivolt: half a microsecond here.
        assert!((x as f64 * TICK - crossing).abs() < 5e-6, "{pin}: {x}");
        assert_eq!(
            changes_of(&a, Pin::b(5)),
            [(50, Drive::Low), (handled(x), Drive::High)],
            "{pin}"
        );
    }
}

#[test]
fn two_chips_one_interrupting_the_other() {
    // A at 16 MHz toggles PB0 every 205 cycles; B at 8 MHz (ticks of 62.5 ns) has INT0
    // on any change from A's PB0 through 1 Ω, and toggles its PB5 in the handler.
    let mut c = Circuit::new();
    let vcc = c.node("vcc");
    c.add_device(VoltageSource::new("VCC", vcc, NodeId::GROUND, 5.0).unwrap())
        .unwrap();
    let a_words = program(&[&[
        sbi(DDRB, 0),
        sbi(PINB, 0),
        ldi(24, 50),
        ldi(25, 0),
        sbiw(24, 1),
        brne(-2),
        rjmp(-6),
    ]]);
    let b_words = sleeper(
        &[store(EICRA, 0b01), [ldi(16, 1), out(EIMSK, 16), nop()]],
        1,
    );
    let a = Atmega328p::new(
        &a_words,
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
    )
    .unwrap();
    let b = Atmega328p::new(
        &b_words,
        Config {
            clock: 8e6,
            fuses: FAST,
            tosc: Config::TOSC,
        },
    )
    .unwrap();
    let ra = add_chip(&mut c, "A", "a_", a, (vcc, vcc), None);
    let rb = add_chip(&mut c, "B", "b_", b, (vcc, vcc), None);
    let (from, to) = (
        c.node(&node("a_", Pin::b(0))),
        c.node(&node("b_", Pin::d(2))),
    );
    c.add_device(Resistor::new("RAB", from, to, 1.0).unwrap())
        .unwrap();
    let mut sim = Simulator::new(c).unwrap();
    sim.transient(&Transient::new(0.0, 200e-6)).unwrap();
    let (ra, rb) = (snapshot(&ra), snapshot(&rb));
    let sent: Vec<Ticks> = changes_of(&ra, Pin::b(0)).iter().map(|c| c.0).collect();
    let got: Vec<Ticks> = inputs_of(&rb, index(Pin::d(2)))
        .iter()
        .map(|c| c.0)
        .collect();
    // A's first edges come before B has started (B's T0 is tick 40, 2.5 µs).
    let late: Vec<Ticks> = got.iter().copied().filter(|&x| x > 100).collect();
    assert!(late.len() > 10, "{got:?}");
    for &x in &late {
        // Within a tick of B of an edge of A (A's ticks are half of B's).
        assert!(
            sent.iter()
                .any(|&s| x == s.div_ceil(2) || x == s.div_ceil(2) + 1),
            "B saw an edge at {x} that A did not make: {sent:?}"
        );
    }
    let toggles: Vec<Ticks> = changes_of(&rb, Pin::b(5)).iter().map(|c| c.0).collect();
    let expected: Vec<Ticks> = std::iter::once(50)
        .chain(late.iter().map(|&x| handled(x)))
        .collect();
    assert_eq!(toggles, expected);
}

/// Polls PD2 into PB5, sleeps until PB0 changes (whose handler toggles PB4), and
/// divides its clock by 2 first; PD2 and PB0 follow pulse trains with 1 µs edges (through
/// `ohms` and `farads`), and RESET is pulled low for 4 µs at 150 µs.
fn busy(speculation: Speculation, ohms: f64, farads: f64) -> Activity {
    let mut main = vec![sbi(DDRB, 5), sbi(DDRB, 4)];
    main.extend(store(CLKPR, 0x80));
    main.extend(store(CLKPR, 0x01));
    main.extend(store(PCICR, 1));
    main.extend(store(PCMSK0, 1));
    main.extend(put(SMCR, 1));
    main.push(sei());
    // The loop: copy PD2 to PB5 three times, a delay, then sleep.
    let start = main.len() as i16;
    for _ in 0..3 {
        main.extend([sbic(PIND, 2), sbi(PORTB, 5), sbis(PIND, 2), cbi(PORTB, 5)]);
        main.extend([ldi(24, 20), dec(24), brne(-2)]);
    }
    main.push(sleep());
    let here = main.len() as i16;
    main.push(rjmp(start - here - 1));
    let program = layout(&main, &[(3, &[sbi(PINB, 4), reti()])]);
    let pulses = |delay: f64, width: f64, period: f64| Load::Source {
        value: SourceValue::waveform(Waveform::Pulse(Pulse {
            v1: 0.0,
            v2: 5.0,
            delay,
            rise: 1e-6,
            fall: 1e-6,
            width,
            period,
            cycles: None,
        })),
        ohms,
        farads,
    };
    let reset = Load::Source {
        value: pwl(&[
            (0.0, 5.0),
            (150e-6, 5.0),
            (150.01e-6, 0.0),
            (154e-6, 0.0),
            (154.01e-6, 5.0),
        ]),
        ohms: 0.0,
        farads: 0.0,
    };
    let mut bench = bench(
        &program,
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        None,
        &[
            (Pin::d(2), pulses(10e-6, 20e-6, 50e-6)),
            (Pin::b(0), pulses(25e-6, 15e-6, 40e-6)),
            (Pin::c(6), reset),
            (Pin::b(5), Load::Resistor(1e3)),
            (Pin::b(4), Load::Resistor(1e3)),
        ],
        Some(speculation),
    );
    bench.sim.transient(&Transient::new(0.0, 400e-6)).unwrap();
    snapshot(&bench.activity)
}

#[test]
fn running_ahead_gives_what_running_in_step_gives() {
    // The inputs on the sources themselves: their edges are straight lines the solver
    // follows exactly, whatever its steps, so their crossings are the same ticks.
    let off = busy(Speculation::Off, 0.0, 0.0);
    let short = busy(
        Speculation::Ahead {
            snapshot: 16,
            horizon: 64,
        },
        0.0,
        0.0,
    );
    let default = busy(Speculation::default_for(2), 0.0, 0.0);
    assert!(changes_of(&off, Pin::b(5)).len() > 6, "{off:?}");
    assert!(changes_of(&off, Pin::b(4)).len() > 6, "{off:?}");
    // The reset at 150 µs: every pin floats.
    assert!(
        changes_of(&off, Pin::b(5))
            .iter()
            .any(|&(_, d)| d == FLOATS),
        "{off:?}"
    );
    for (what, a) in [("short", &short), ("default", &default)] {
        assert_eq!(a.changes, off.changes, "{what}");
        assert_eq!(a.inputs, off.inputs, "{what}");
        assert_eq!(a.late_changes, 0, "{what}");
    }
    assert_eq!(off.late_changes, 0);
    assert!(short.rollbacks_to_snapshot > 0, "{short:?}");
    assert!(short.inputs_ahead > 0, "{short:?}");
    assert!(short.horizon_stops > 0, "{short:?}");
    assert!(
        default.rollbacks_to_base + default.rollbacks_to_snapshot > 0,
        "{default:?}"
    );
}

#[test]
fn at_dc_and_in_ac_it_is_held_in_reset() {
    // PD2 on a source through 1 kΩ: the pin floats, at DC and in AC. PC6, the RESET
    // pin, on an AC source through its own pull-up's value: half.
    let r = simf_avr::electrical::reset_pin(5.0).pull_up;
    let mut bench = bench(
        &blink(10),
        Config::uno(),
        SourceValue::dc(5.0),
        None,
        &[
            (
                Pin::d(2),
                Load::Source {
                    value: SourceValue::dc(2.0).with_ac(1.0, 0.0),
                    ohms: 1e3,
                    farads: 0.0,
                },
            ),
            (
                Pin::c(6),
                Load::Source {
                    value: SourceValue::dc(0.0).with_ac(1.0, 0.0),
                    ohms: r,
                    farads: 0.0,
                },
            ),
        ],
        None,
    );
    let op = bench.sim.op().unwrap();
    assert!((values(&op, "V(pd2)")[0] - 2.0).abs() < 1e-6);
    assert!((values(&op, "V(pc6)")[0] - 2.5).abs() < 1e-6);
    let dc = bench
        .sim
        .dc_sweep(&DcSweep {
            source: "V0".into(),
            start: 0.0,
            stop: 5.0,
            step: 1.0,
        })
        .unwrap();
    let swept = values(&dc, "V(pd2)");
    for (k, v) in swept.iter().enumerate() {
        assert!((v - k as f64).abs() < 1e-6, "{swept:?}");
    }
    let ac = bench
        .sim
        .ac(&AcSweep {
            scale: AcScale::Decade,
            points: 1,
            start: 1e3,
            stop: 1e4,
        })
        .unwrap();
    let (pd2, pc6) = (ac.signal("V(pd2)").unwrap(), ac.signal("V(pc6)").unwrap());
    for k in 0..ac.len() {
        assert!((pd2.complex(k).norm() - 1.0).abs() < 1e-6);
        assert!((pc6.complex(k).norm() - 0.5).abs() < 1e-6);
    }
    assert!(snapshot(&bench.activity).changes.is_empty());
}

#[test]
fn with_uic_it_starts_when_its_supply_comes_up() {
    // Every node at 0 V at the start: VCC comes up in the first step, and the program
    // starts 40 ticks after the last of POR, BOD and RESET lets go.
    let mut bench = bench(
        &program(&[&[sbi(DDRB, 5)], &sleep_idle()]),
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        None,
        &[],
        None,
    );
    let spec = Transient {
        uic: true,
        ..Transient::new(0.0, 20e-6)
    };
    bench.sim.transient(&spec).unwrap();
    let a = snapshot(&bench.activity);
    let rises: Vec<Ticks> = [POR_INPUT, BOD_INPUT, 0]
        .iter()
        .map(|&k| {
            let seen = inputs_of(&a, k);
            assert_eq!(seen.len(), 1, "input {k}: {seen:?}");
            assert!(seen[0].1);
            seen[0].0
        })
        .collect();
    let release = *rises.iter().max().unwrap();
    assert_eq!(
        changes_of(&a, Pin::b(5)),
        [(edge(release) + FAST_START + 4, Drive::Low)]
    );
}

#[test]
fn an_output_pulled_the_other_way_reads_its_node() {
    // PB5 drives high into 10 Ω to ground: its node sits near 1.4 V, below VIL, and PINB5
    // reads it low (Figure 14-2 reads the pin, not PORTB). The program makes PB4 high if
    // PINB5 reads high: it stays low.
    let program = program(&[
        &[sbi(DDRB, 4), sbi(DDRB, 5), sbi(PORTB, 5), nop(), nop()],
        &[sbic(PINB, 5), sbi(PORTB, 4)],
        &sleep_idle(),
    ]);
    let mut bench = bench(
        &program,
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        None,
        &[
            (Pin::b(5), Load::Resistor(10.0)),
            (Pin::b(4), Load::Resistor(1e3)),
        ],
        None,
    );
    let tran = bench.sim.transient(&Transient::new(0.0, 10e-6)).unwrap();
    let v = *values(&tran, "V(pb5)").last().unwrap();
    assert!((1.0..2.0).contains(&v), "{v}");
    let a = snapshot(&bench.activity);
    assert_eq!(changes_of(&a, Pin::b(4)), [(44, Drive::Low)]);
}

/// Timer0's fast PWM on PD6, undivided, OCR0A = 63: a 256-cycle period (16 µs), high
/// for 64 cycles.
fn pwm_into_rc(speculation: Speculation) -> (simf_core::Dataset, Activity) {
    let program = program(&[
        &put(DDRD, 0x40),
        &put(0x27, 63),   // OCR0A
        &put(0x24, 0x83), // TCCR0A: COM0A1, fast PWM
        &put(0x25, 0x01), // TCCR0B: clk_I/O
        &[rjmp(-1)],
    ]);
    let mut bench = bench(
        &program,
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        None,
        &[(
            Pin::d(6),
            Load::Rc {
                ohms: 1e3,
                farads: 200e-9,
            },
        )],
        Some(speculation),
    );
    let tran = bench.sim.transient(&Transient::new(0.0, 2e-3)).unwrap();
    (tran, snapshot(&bench.activity))
}

#[test]
fn pwm_into_an_rc_filter_averages_to_its_duty() {
    let (tran, a) = pwm_into_rc(Speculation::default_for(2));
    let made = changes_of(&a, Pin::d(6));
    // After DDRD's low: rises every 512 ticks, each fall 128 ticks after.
    let edges = &made[1..];
    assert!(edges.len() > 200, "{}", edges.len());
    for pair in edges.chunks(2).take(100) {
        assert_eq!(pair[0].1, Drive::High);
        assert_eq!(pair[1], (pair[0].0 + 128, Drive::Low));
    }
    for k in 2..200 {
        assert_eq!(edges[k].0 - edges[k - 2].0, 512, "edge {k}");
    }
    // The filter (τ = 0.2 ms) has settled by 1.5 ms: its average over the last 0.5 ms is
    // the duty, 64/256, of 5 V (the pin's high and low resistances, about 26 and 23 Ω,
    // shift it by under 3 mV against 1 kΩ).
    let (time, v) = (times(&tran), values(&tran, "V(c0)"));
    let mut area = 0.0;
    for k in 1..time.len() {
        if time[k - 1] >= 1.5e-3 {
            area += 0.5 * (v[k] + v[k - 1]) * (time[k] - time[k - 1]);
        }
    }
    let start = time[time.iter().position(|&t| t >= 1.5e-3).unwrap()];
    let average = area / (time[time.len() - 1] - start);
    assert!((average - 1.25).abs() < 0.02, "{average} V");
    // Running in step gives the same edges.
    let (_, off) = pwm_into_rc(Speculation::Off);
    assert_eq!(off.changes, a.changes);
}

#[test]
fn asleep_its_timer_still_drives_a_pin_in_a_circuit() {
    // CTC toggling PD6 every 100 cycles (200 ticks), then Idle with interrupts off: the
    // chip waits only for its timer's changes, each at its tick.
    let program = program(&[
        &put(DDRD, 0x40),
        &put(0x27, 99),   // OCR0A
        &put(0x24, 0x42), // TCCR0A: COM0A0, CTC
        &put(0x25, 0x01), // TCCR0B: clk_I/O
        &sleep_idle(),
        &[rjmp(-1)],
    ]);
    let mut chip = powered(&program, FAST, MHZ16);
    let made = run_to(&mut chip, FAST_START + 2000);
    assert!(chip.core().is_sleeping());
    let toggles: Vec<Ticks> = made
        .iter()
        .filter(|c| c.pin == index(Pin::d(6)))
        .skip(1)
        .map(|c| c.ticks)
        .collect();
    // TCCR0B is written at the end of cycle 8: the first toggle 100 cycles after it.
    let first = FAST_START + 2 * (8 + 100);
    assert_eq!(toggles, (0..9).map(|k| first + 200 * k).collect::<Vec<_>>());
    // What it does next, asleep: the next toggle.
    assert_eq!(chip.next_step(), Some(first + 200 * 9));
    // A reset is coming (RESET low much later): a run still stops at the next toggle,
    // with that one change.
    chip.set_input(index(Pin::c(6)), false, FAST_START + 20_000);
    chip.run(FAST_START + 40_000).unwrap();
    let mut next = Vec::new();
    chip.take_changes(&mut next);
    assert_eq!(next, [change(first + 200 * 9, Pin::d(6), Drive::Low)]);
}

#[test]
fn asleep_with_a_timer_nothing_sees_it_has_nothing_next() {
    // CTC running with OC0A disconnected, then Idle with interrupts off: nothing will
    // ever happen, and next_step says so (and returns).
    let program = program(&[
        &put(0x27, 9),    // OCR0A
        &put(0x24, 0x02), // TCCR0A: CTC
        &put(0x25, 0x01), // TCCR0B: clk_I/O
        &sleep_idle(),
        &[rjmp(-1)],
    ]);
    let mut chip = powered(&program, FAST, MHZ16);
    run_to(&mut chip, FAST_START + 100);
    assert!(chip.core().is_sleeping());
    assert_eq!(chip.next_step(), None);
}

/// Pulses 0 to 5 V with 1 µs edges, straight from a source: their crossings are the same
/// ticks whatever the solver's steps.
fn pulses(delay: f64, width: f64, period: f64) -> Load {
    Load::Source {
        value: SourceValue::waveform(Waveform::Pulse(Pulse {
            v1: 0.0,
            v2: 5.0,
            delay,
            rise: 1e-6,
            fall: 1e-6,
            width,
            period,
            cycles: None,
        })),
        ohms: 0.0,
        farads: 0.0,
    }
}

/// A loop of RCALL and RET (3 and 4 cycles) and RJMP: most edges come inside a long
/// instruction.
fn call_loop() -> [u16; 4] {
    [rcall(1), rjmp(-2), nop(), ret()]
}

/// The ticks at which input `pin` rose, as the scheduler gave them.
fn rises(a: &Activity, pin: Pin) -> Vec<Ticks> {
    inputs_of(a, index(pin))
        .into_iter()
        .filter(|&(_, high)| high)
        .map(|(t, _)| t)
        .collect()
}

#[test]
fn timer1_counts_t1_from_the_circuit_inside_long_instructions() {
    // CTC with OCR1A = 4, T1 rising (CS = 7), OC1A toggling: every fifth rise of PD5
    // toggles PB1. Each rise at tick x is latched at the falling edge x | 1 and counted 5
    // ticks later. The program spends its time in RCALL and RET, so the counts fall
    // inside them, where the chip reads T1 ahead of the instruction's start: running
    // ahead, it rolls back when the solver finds a crossing there, and the toggles are
    // where the rises say.
    let mut main = vec![sbi(DDRB, 1)];
    main.extend(store(0x89, 0));
    main.extend(store(0x88, 4));
    main.extend(store(0x80, 0x40));
    main.extend(store(0x81, 0x0f));
    main.extend(call_loop());
    let program = layout(&main, &[]);
    let run = |speculation: Speculation| {
        let mut bench = bench(
            &program,
            Config {
                clock: MHZ16,
                fuses: FAST,
                tosc: Config::TOSC,
            },
            SourceValue::dc(5.0),
            None,
            &[
                (Pin::d(5), pulses(10e-6, 3e-6, 7e-6)),
                (Pin::b(1), Load::Resistor(10e3)),
            ],
            Some(speculation),
        );
        bench.sim.transient(&Transient::new(0.0, 400e-6)).unwrap();
        snapshot(&bench.activity)
    };
    let short = run(Speculation::Ahead {
        snapshot: 16,
        horizon: 64,
    });
    let default = run(Speculation::default_for(2));
    let off = run(Speculation::Off);
    for (what, a) in [("short", &short), ("default", &default)] {
        let counts: Vec<Ticks> = rises(a, Pin::d(5)).iter().map(|&x| (x | 1) + 5).collect();
        assert!(counts.len() > 50, "{what}: {counts:?}");
        let made = changes_of(a, Pin::b(1));
        let toggles: Vec<Ticks> = made[1..].iter().map(|&(t, _)| t).collect();
        let expected: Vec<Ticks> = counts.iter().copied().skip(4).step_by(5).collect();
        assert_eq!(toggles, expected, "{what}");
        assert_eq!(a.late_changes, 0, "{what}");
    }
    assert_eq!(short.changes, default.changes);
    assert!(short.rollbacks_to_snapshot + short.rollbacks_to_base > 0);
    // In lockstep a crossing inside the last cycles of a long instruction is read late
    // (the documented price of reading T1 ahead); here that moves no count.
    assert!(off.late_inputs > 0, "{off:?}");
    assert_eq!(off.changes, short.changes);
}

#[test]
fn an_icp1_capture_inside_long_instructions_is_the_same_in_lockstep() {
    // N = 1, ICES1, the capture interrupt copying ICR1L to PORTD. ICP1 (PB0) is not read
    // ahead: a capture inside RCALL or RET takes TCNT1 from where the pins were last
    // sampled, so lockstep and running ahead give the same captures, and successive
    // ones differ by the cycles between their rises (latched at x | 1).
    let mut main = vec![ldi(16, 0xff), out(DDRD, 16)];
    main.extend(store(0x6f, 0x20)); // TIMSK1: ICIE1
    main.extend(store(0x81, 0x41)); // TCCR1B: ICES1, clk_I/O
    main.push(sei());
    main.extend(call_loop());
    let handler = [
        lds(16, 0x86)[0],
        lds(16, 0x86)[1],
        out(PORTD, 16),
        lds(17, 0x87)[0],
        lds(17, 0x87)[1],
        reti(),
    ];
    let program = layout(&main, &[(10, &handler)]);
    let run = |speculation: Speculation| {
        let mut bench = bench(
            &program,
            Config {
                clock: MHZ16,
                fuses: FAST,
                tosc: Config::TOSC,
            },
            SourceValue::dc(5.0),
            None,
            &[(Pin::b(0), pulses(10e-6, 5e-6, 13e-6))],
            Some(speculation),
        );
        bench.sim.transient(&Transient::new(0.0, 300e-6)).unwrap();
        snapshot(&bench.activity)
    };
    let off = run(Speculation::Off);
    let short = run(Speculation::Ahead {
        snapshot: 16,
        horizon: 64,
    });
    let default = run(Speculation::default_for(2));
    assert_eq!(short.changes, off.changes, "short");
    assert_eq!(default.changes, off.changes, "default");
    assert_eq!(off.late_inputs, 0);
    // PORTD's value after each write by the handler.
    let mut byte = 0u8;
    let mut written: Vec<u8> = Vec::new();
    let mut changes = off.changes.clone();
    changes.sort_by_key(|c| c.ticks);
    let mut last = None;
    for c in &changes {
        let Some(bit) = (0..8).find(|&b| index(Pin::d(b)) == c.pin) else {
            continue;
        };
        let high = c.drive == Drive::High;
        byte = byte & !(1 << bit) | u8::from(high) << bit;
        if last != Some(c.ticks) {
            written.push(byte);
        } else {
            *written.last_mut().unwrap() = byte;
        }
        last = Some(c.ticks);
    }
    // The first change is DDRD's (every pin low); then one value per capture.
    let captured = &written[1..];
    let rises = rises(&off, Pin::b(0));
    assert!(captured.len() >= 10, "{captured:?}");
    for (k, w) in captured.windows(2).enumerate() {
        let cycles = ((rises[k + 1] | 1) - (rises[k] | 1)) / 2;
        assert_eq!(w[1].wrapping_sub(w[0]), cycles as u8, "capture {k}");
    }
}

#[test]
fn a_reset_gives_the_pins_back_to_their_ports() {
    // PD6 an output, OC0A connected and set high by FOC0A. RESET low at tick 400 for 200
    // ticks: every pin floats; the program starts again, and its first write, DDRD,
    // makes PD6 low (PORTD6), not the OC0A of before the reset.
    let program = program(&[
        &put(DDRD, 0x40),
        &put(0x24, 0x40), // TCCR0A: COM0A0
        &put(0x25, 0x80), // TCCR0B: FOC0A
        &[rjmp(-1)],
    ]);
    let mut chip = powered(&program, FAST, MHZ16);
    chip.set_input(index(Pin::c(6)), false, 400);
    chip.set_input(index(Pin::c(6)), true, 600);
    let made: Vec<(Ticks, Drive)> = run_to(&mut chip, 2000)
        .iter()
        .filter(|c| c.pin == index(Pin::d(6)))
        .map(|c| (c.ticks, c.drive))
        .collect();
    let drives: Vec<Drive> = made.iter().map(|&(_, d)| d).collect();
    assert_eq!(
        drives,
        [Drive::Low, Drive::High, FLOATS, Drive::Low, Drive::High],
        "{made:?}"
    );
}

// --- Timer2's asynchronous clock (§18.9) ---

/// The calibrated RC oscillator at 8 MHz (CKSEL 0010) with the shortest start-up (SUT
/// 00: 6 CK + 14 CK, Table 9-12): the only clock source with which the timer oscillator
/// runs (§9.10).
const RC_FAST: Fuses = Fuses { low: 0xC2, ..FAST };

/// Timer2 asynchronous in CTC, toggling OC2A (PB3) every `ocr` + 1 timer clocks, with
/// the clock select `cs`, then `tail`.
fn async_ctc(assr: u8, ocr: u8, cs: u8, tail: &[u16]) -> Program {
    let mut main = vec![sbi(DDRB, 3)];
    main.extend(store(0xb6, assr)); // ASSR
    main.extend(store(0xb3, ocr)); // OCR2A
    main.extend(store(0xb0, 0x42)); // TCCR2A: COM2A0, CTC
    main.extend(store(0xb1, cs)); // TCCR2B
    main.extend(tail);
    layout(&main, &[])
}

#[test]
fn with_the_rc_oscillator_timer2_runs_from_its_32768_hz_crystal() {
    // 8 MHz: a tick is 62.5 ns and the crystal's period 488.28125 ticks. OCR2A = 127: a
    // toggle every 128 periods, 62 500 ticks (3.90625 ms), each at an edge of the
    // crystal, rounded up to its tick: the first tick at or after k · 488.28125.
    let program = async_ctc(0x20, 127, 1, &[rjmp(-1)]);
    let mut chip = powered(&program, RC_FAST, 8e6);
    let made: Vec<Ticks> = run_to(&mut chip, 400_000)
        .iter()
        .filter(|c| c.pin == index(Pin::b(3)))
        .map(|c| c.ticks)
        .collect();
    // DDRB, then the toggles.
    let toggles = &made[1..];
    assert!(toggles.len() >= 5, "{made:?}");
    for w in toggles.windows(2) {
        assert_eq!(w[1] - w[0], 62_500, "{toggles:?}");
    }
    // Edge k is at the tick t with k·P ≤ t < k·P + 1: k = floor(t / P).
    let k = toggles[0] * 32 / 15625;
    assert_eq!(
        (k * 15625).div_ceil(32),
        toggles[0],
        "an edge of the crystal"
    );
}

#[test]
fn a_reset_gives_tosc1_and_tosc2_back_to_port_b() {
    // PB6 an output, high, then AS2 takes it (it floats). RESET low at tick 400 for 200
    // ticks: the program starts again with Timer2 synchronous and PB6 back in port B,
    // which its first writes drive again before AS2 takes it once more.
    let mut main = vec![sbi(DDRB, 6), sbi(PORTB, 6)];
    main.extend(store(0xb6, 0x20)); // ASSR: AS2
    main.push(rjmp(-1));
    let mut chip = powered(&layout(&main, &[]), RC_FAST, 8e6);
    chip.set_input(index(Pin::c(6)), false, 400);
    chip.set_input(index(Pin::c(6)), true, 600);
    let made: Vec<(Ticks, Drive)> = run_to(&mut chip, 2000)
        .iter()
        .filter(|c| c.pin == index(Pin::b(6)))
        .map(|c| (c.ticks, c.drive))
        .collect();
    let drives: Vec<Drive> = made.iter().map(|&(_, d)| d).collect();
    assert_eq!(
        drives,
        [
            Drive::Low,
            Drive::High,
            FLOATS,
            Drive::Low,
            Drive::High,
            FLOATS
        ],
        "{made:?}"
    );
}

#[test]
fn with_exclk_a_timer2_write_reads_tosc1_through_its_end() {
    // AS2 and EXCLK (ending at tick 52), then TCCR2B = 1 in an STS ending at tick 58:
    // Timer2 is brought up to that tick, reading TOSC1 through it, so an input there is
    // one it has read.
    let mut main = store(0xb6, 0x60).to_vec(); // ASSR: AS2, EXCLK
    main.extend(store(0xb1, 1)); // TCCR2B
    main.push(rjmp(-1));
    let mut chip = powered(&layout(&main, &[]), RC_FAST, 8e6);
    run_to(&mut chip, 58);
    assert_eq!(chip.now(), 58);
    assert_eq!(chip.earliest_input(), 59);
}

#[test]
fn asleep_an_exclk_clock_too_fast_is_an_error_all_the_same() {
    // AS2 and EXCLK, then Idle with nothing to wake it. TOSC1 rises every 4 ticks (two
    // cycles at 8 MHz) from tick 200: the run returns the error as the chip sleeps.
    let mut main = store(0xb6, 0x60).to_vec(); // ASSR: AS2, EXCLK
    main.extend(sleep_idle());
    let mut chip = powered(&layout(&main, &[]), RC_FAST, 8e6);
    for k in 0..20 {
        chip.set_input(index(Pin::b(6)), true, 200 + 4 * k);
        chip.set_input(index(Pin::b(6)), false, 202 + 4 * k);
    }
    let error = (0..100).find_map(|_| chip.run(1000).err());
    let message = error.expect("an error").to_string();
    assert!(message.contains("four"), "{message}");
}

#[test]
fn timer2_has_no_asynchronous_clock_with_another_clock_source() {
    // An external clock (FAST): the timer oscillator's pins are XTAL1 and XTAL2's, and
    // it "can only be used when the Calibrated Internal RC Oscillator is selected".
    let program = async_ctc(0x20, 127, 1, &[rjmp(-1)]);
    let mut chip = powered(&program, FAST, MHZ16);
    let error = (0..1000).find_map(|_| chip.run(10_000).err());
    let message = error.expect("AS2 runs").to_string();
    assert!(message.contains("Calibrated Internal RC"), "{message}");
}

#[test]
fn with_exclk_timer2_counts_the_circuits_edges_inside_long_instructions() {
    // EXCLK: Timer2 counts the rises on TOSC1 (PB6) at their ticks, with no synchronizer:
    // OCR2A = 4, so OC2A toggles at every fifth rise, at its very tick. The program
    // spends its time in RCALL and RET, where the chip reads TOSC1 ahead of the
    // instruction's start: running ahead, it rolls back when the solver finds a rise
    // there. In lockstep a rise is read after the processor passed it, so what it
    // toggles is made late, at the same ticks.
    let program = async_ctc(0x60, 4, 1, &call_loop());
    let run = |speculation: Speculation| {
        let mut bench = bench(
            &program,
            Config {
                clock: 8e6,
                fuses: RC_FAST,
                tosc: Config::TOSC,
            },
            SourceValue::dc(5.0),
            None,
            &[
                (Pin::b(6), pulses(10e-6, 3e-6, 7e-6)),
                (Pin::b(3), Load::Resistor(10e3)),
            ],
            Some(speculation),
        );
        bench.sim.transient(&Transient::new(0.0, 400e-6)).unwrap();
        snapshot(&bench.activity)
    };
    let short = run(Speculation::Ahead {
        snapshot: 16,
        horizon: 64,
    });
    let default = run(Speculation::default_for(2));
    let off = run(Speculation::Off);
    for (what, a) in [("short", &short), ("default", &default)] {
        let rises = rises(a, Pin::b(6));
        assert!(rises.len() > 50, "{what}: {rises:?}");
        let made = changes_of(a, Pin::b(3));
        let toggles: Vec<Ticks> = made[1..].iter().map(|&(t, _)| t).collect();
        assert!(toggles.len() > 8, "{what}: {made:?}");
        // Each toggle at a rise, five rises after the one before.
        let at: Vec<usize> = toggles
            .iter()
            .map(|t| {
                rises
                    .iter()
                    .position(|r| r == t)
                    .expect("a toggle at a rise")
            })
            .collect();
        for w in at.windows(2) {
            assert_eq!(w[1] - w[0], 5, "{what}: {at:?}");
        }
        assert_eq!(a.late_changes, 0, "{what}");
    }
    assert_eq!(short.changes, default.changes);
    assert!(short.rollbacks_to_snapshot + short.rollbacks_to_base > 0);
    assert_eq!(off.changes, short.changes);
    assert!(off.late_changes > 0, "{}", off.late_changes);
}

// The ADC and the analog comparator in circuits (7g1).

const ADCL: u16 = 0x78;
const ADCSRA: u16 = 0x7a;
const ADMUX: u16 = 0x7c;
const ACSR: u16 = 0x50;
/// The ADC's and the comparator's vectors (Table 12-6: words 0x002A and 0x002E).
const ADC_VECTOR: usize = 0x2a / 2;
const COMPARATOR_VECTOR: usize = 0x2e / 2;

/// A chip (FAST fuses, 16 MHz) converting free running with `admux` (d = 16), its ADC
/// interrupt copying ADCL to PORTD, with `loads` on its pins and `aref` on AREF; VCC
/// at 5 V.
///
/// Edges from the program's start (tick 40 + 2e): the JMP to main ends at 3, ADMUX at 6,
/// ADEN at 9 (the ADC's prescaler from there), DDRD at 11, ADSC with ADATE and ADIE at
/// 14: the first conversion starts at S = 25, samples at 241 and ends at 425; then one
/// every 208 edges, sampling 24 edges after its start. `asleep`: instead, the noise
/// canceler's way (§24.6): no ADSC nor ADATE, d = 2, and the main loop is Idle sleep
/// (SMCR, SEI, SLEEP, a jump back to it), each SLEEP starting a conversion.
fn converting(
    admux: u8,
    loads: &[(Pin, Load)],
    aref: Option<Load>,
    speculation: Speculation,
    asleep: bool,
) -> (Activity, Vec<f64>) {
    let mut main = Vec::new();
    main.extend(store(ADMUX, admux));
    main.extend(store(ADCSRA, 0x84));
    main.extend(put(DDRD, 0xff));
    main.extend(store(ADCSRA, if asleep { 0x89 } else { 0xec }));
    if asleep {
        main.extend(put(SMCR, 0x01));
        main.push(sei());
        main.push(sleep());
        main.push(rjmp(-2));
    } else {
        main.push(sei());
        main.push(rjmp(-1));
    }
    // ADCH read after ADCL: reading ADCL alone would lock the data registers (§24.9.3).
    let [l0, l1] = lds(17, ADCL);
    let [h0, h1] = lds(18, ADCL + 1);
    let handler = [l0, l1, h0, h1, out(PORTD, 17), reti()];
    let program = layout(&main, &[(ADC_VECTOR, &handler)]);
    let mut c = Circuit::new();
    let supply = c.node("vcc");
    c.add_device(VoltageSource::new("VCC", supply, NodeId::GROUND, 5.0).unwrap())
        .unwrap();
    for (k, (pin, load)) in loads.iter().enumerate() {
        add_load(&mut c, &node("", *pin), load, &format!("{k}"));
    }
    if let Some(load) = aref {
        add_load(&mut c, "aref", &load, "aref");
    }
    let config = Config {
        clock: MHZ16,
        fuses: FAST,
        tosc: Config::TOSC,
    };
    let chip = Atmega328p::new(&program, config).unwrap();
    let activity = add_chip(&mut c, "U1", "", chip, (supply, supply), Some(speculation));
    let mut sim = Simulator::new(c).unwrap();
    // Four conversions: the fourth ends at edge 1049, 66.8 µs.
    let tran = sim.transient(&Transient::new(0.0, 80e-6)).unwrap();
    (snapshot(&activity), times(&tran).to_vec())
}

/// The edge of conversion `k`'s sample (from 1), and of its end, as [`converting`]'s.
fn conversion(k: u64) -> (u64, u64) {
    if k == 1 {
        (241, 425)
    } else {
        (425 + 208 * (k - 2) + 24, 425 + 208 * (k - 1))
    }
}

/// PORTD as the changes leave it at tick `t`.
fn portd_at(a: &Activity, t: Ticks) -> u8 {
    (0..8).fold(0, |byte, bit| {
        let high = changes_of(a, Pin::d(bit))
            .iter()
            .rfind(|&&(at, _)| at <= t)
            .is_some_and(|&(_, d)| d == Drive::High);
        byte | u8::from(high) << bit
    })
}

#[test]
fn the_adc_samples_the_circuit_at_its_sample_instants() {
    // A sine (2.5 V ± 2 V, 5 kHz) on ADC0 (PC0), AVCC = 5 V: each result is the sine's
    // value at its sample's instant, where the solver puts a time point; ahead and in
    // lockstep alike, and no sample is read late.
    let sine = |t: f64| 2.5 + 2.0 * (2.0 * std::f64::consts::PI * 5e3 * t).sin();
    let load = Load::Source {
        value: SourceValue::waveform(Waveform::Sine(simf_core::waveform::Sine {
            offset: 2.5,
            amplitude: 2.0,
            frequency: 5e3,
            delay: 0.0,
            damping: 0.0,
            phase: 0.0,
            cycles: None,
        })),
        ohms: 0.0,
        farads: 0.0,
    };
    let tick = |e: u64| 40 + 2 * e;
    let run =
        |speculation| converting(0x40, &[(Pin::c(0), load.clone())], None, speculation, false);
    let (off, off_times) = run(Speculation::Off);
    let (short, short_times) = run(Speculation::Ahead {
        snapshot: 16,
        horizon: 64,
    });
    let (default, _) = run(Speculation::default_for(2));
    for k in 1..=4 {
        let (hold, _) = conversion(k);
        let t = tick(hold) as f64 * TICK;
        for (what, times) in [("off", &off_times), ("short", &short_times)] {
            assert!(
                times.iter().any(|&x| (x - t).abs() < 1e-15),
                "{what}: no time point at the sample {k}, {t} s"
            );
        }
        let code = ((sine(t) * 1024.0 / 5.0 + 0.5).floor() as u16).min(1023);
        let (_, next_end) = conversion(k + 1);
        assert_eq!(
            portd_at(&off, tick(next_end)),
            code as u8,
            "conversion {k}: {} V",
            sine(t)
        );
    }
    for (what, a) in [("short", &short), ("default", &default)] {
        assert_eq!(a.changes, off.changes, "{what}");
        assert_eq!(a.late_samples, 0, "{what}");
        assert!(a.samples >= 4, "{what}: {}", a.samples);
    }
    assert_eq!(off.late_samples, 0);
}

#[test]
fn asleep_the_adc_samples_at_its_instants_in_lockstep_too() {
    // The noise canceler's way: each SLEEP into Idle starts a conversion (d = 2: its
    // sample 1.5 ADC clocks after its start), whose interrupt wakes the chip. With a DC
    // input the solver's steps are long; in lockstep too it puts a time point at each
    // sample's instant (none is read late), and the changes are those running ahead
    // gives.
    let load = Load::Source {
        value: SourceValue::dc(1.0001),
        ohms: 0.0,
        farads: 0.0,
    };
    let run = |speculation| converting(0x40, &[(Pin::c(0), load.clone())], None, speculation, true);
    let (off, _) = run(Speculation::Off);
    let (ahead, _) = run(Speculation::default_for(2));
    assert_eq!(off.late_samples, 0);
    assert_eq!(ahead.late_samples, 0);
    assert!(off.samples >= 3, "{}", off.samples);
    assert_eq!(ahead.changes, off.changes);
}

#[test]
fn with_refs_00_the_adc_reads_aref() {
    // ADC0 at 1.0001 V, AREF at 2 V: 512 (0x200: ADCL 0x00); AVCC as the reference:
    // 204.82 LSB, the nearest code 205 (0xCD).
    let adc0 = || {
        (
            Pin::c(0),
            Load::Source {
                value: SourceValue::dc(1.0001),
                ohms: 0.0,
                farads: 0.0,
            },
        )
    };
    let aref = || Load::Source {
        value: SourceValue::dc(2.0),
        ohms: 0.0,
        farads: 0.0,
    };
    let (_, next) = conversion(2);
    for (admux, low) in [(0x00, 0x00), (0x40, 0xcd)] {
        let (a, _) = converting(admux, &[adc0()], Some(aref()), Speculation::Off, false);
        assert_eq!(portd_at(&a, 40 + 2 * next), low, "ADMUX {admux:#04x}");
    }
}

/// A chip at VCC `vcc` whose comparator interrupt (rising edges) toggles PB0, with AIN0
/// (PD6) ramping from 0 V to VCC over 100 µs and AIN1 (PD7) at VCC/2: the ticks PB0
/// toggles at.
fn comparing(vcc: f64, speculation: Speculation) -> Vec<Ticks> {
    let mut main = Vec::new();
    main.extend(put(DDRB, 0x01));
    main.extend(store(ACSR, 0x0b));
    main.push(sei());
    main.push(rjmp(-1));
    let handler = [sbi(PINB, 0), reti()];
    let program = layout(&main, &[(COMPARATOR_VECTOR, &handler)]);
    let source = |value: SourceValue| Load::Source {
        value,
        ohms: 0.0,
        farads: 0.0,
    };
    let mut c = Circuit::new();
    let supply = c.node("vcc");
    c.add_device(VoltageSource::new("VCC", supply, NodeId::GROUND, vcc).unwrap())
        .unwrap();
    add_load(
        &mut c,
        &node("", Pin::d(6)),
        &source(pwl(&[(0.0, 0.0), (100e-6, vcc)])),
        "ain0",
    );
    add_load(
        &mut c,
        &node("", Pin::d(7)),
        &source(SourceValue::dc(vcc / 2.0)),
        "ain1",
    );
    add_load(&mut c, &node("", Pin::b(0)), &Load::Resistor(1e4), "pb0");
    let config = Config {
        clock: MHZ16,
        fuses: FAST,
        tosc: Config::TOSC,
    };
    let chip = Atmega328p::new(&program, config).unwrap();
    let activity = add_chip(&mut c, "U1", "", chip, (supply, supply), Some(speculation));
    let mut sim = Simulator::new(c).unwrap();
    sim.transient(&Transient::new(0.0, 80e-6)).unwrap();
    changes_of(&snapshot(&activity), Pin::b(0))
        .into_iter()
        .filter(|&(_, d)| d != FLOATS)
        .map(|(t, _)| t)
        .collect()
}

#[test]
fn the_comparators_interrupt_follows_the_crossing_after_its_delay() {
    // AIN0 crosses AIN1 at 50 µs. The comparison changes tACID later (500 ns at 5 V;
    // 634.6 ns at 3.3 V: between Table 30-1's 750 ns at 2.7 V and 500 ns at 4.0 V); ACI
    // rises 1.5 to 2.5 cycles after (the synchronizer), the loop's RJMP ends within 1
    // more, the entry takes 4 and the SBI 2: PB0 toggles 7.5 to 10.5 cycles after the
    // comparison changed (62.5 ns each). Ahead and in lockstep alike.
    for (vcc, delay) in [(5.0, 500e-9), (3.3, 750e-9 - 0.6 / 1.3 * 250e-9)] {
        let off = comparing(vcc, Speculation::Off);
        let ahead = comparing(vcc, Speculation::default_for(2));
        assert_eq!(off, ahead, "VCC {vcc}");
        // The first change is DDRB0 making PB0 an output (low); the toggle is next.
        let toggle = off[1] as f64 * TICK;
        let after = toggle - 50e-6 - delay;
        assert!(
            (7.5 * 62.5e-9 - 1e-12..=10.5 * 62.5e-9 + 1e-12).contains(&after),
            "VCC {vcc}: PB0 toggles {after} s after the comparison changed"
        );
    }
}

// The chip by hand, through its `Mcu` methods: what the scheduler relies on.

/// The voltages a sample gives by hand: 2.5 V on ADC0, AREF and AVCC at 5 V.
const VOLTS: [f64; 8] = [2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 5.0];

/// Runs `chip` towards `until` as the scheduler would without giving samples: it stops
/// where it waits for one.
fn run_blocked(chip: &mut Atmega328p, until: Ticks) {
    let mut changes = Vec::new();
    for _ in 0..1000 {
        chip.run(until).unwrap();
        chip.take_changes(&mut changes);
        if chip.now() >= until {
            return;
        }
    }
}

/// The program starts at tick 40 (FAST); edges from there: the JMP to main ends at 3,
/// ADMUX at 6, ADEN (d = 16) at 9, so a conversion asked for at 12 or 13 starts at 25 and
/// samples at 241: tick 40 + 482.
const HOLD: Ticks = FAST_START + 2 * 241;

#[test]
fn joined_the_chip_stops_at_its_samples_tick_until_it_has_its_voltages() {
    // ADSC at 12: the conversion samples at HOLD. Run without the voltages, the chip
    // stops there (an instruction starts at that very tick), and takes the voltages of
    // that tick only; given them, it runs on.
    let mut main = Vec::new();
    main.extend(store(ADMUX, 0x40));
    main.extend(store(ADCSRA, 0x84));
    main.extend(store(ADCSRA, 0xc4));
    main.extend(vec![nop(); 1000]);
    let mut chip = powered(&layout(&main, &[]), FAST, MHZ16);
    run_blocked(&mut chip, 2000);
    assert_eq!(chip.sample_needed(), Some(HOLD));
    assert_eq!(chip.now(), HOLD, "it stops at its sample's tick");
    chip.set_sample(HOLD - 2, &VOLTS);
    assert_eq!(
        chip.sample_needed(),
        Some(HOLD),
        "another tick's voltages are not taken"
    );
    chip.set_sample(HOLD, &VOLTS);
    assert_eq!(chip.sample_needed(), None);
    run_blocked(&mut chip, 2000);
    assert!(chip.now() >= 2000, "it runs on: {}", chip.now());
}

#[test]
fn joined_and_asleep_the_chip_stops_at_its_samples_tick() {
    // Idle sleep entered at 13 starts the conversion (ADEN and ADIE set at 9): asleep,
    // the chip waits at HOLD for the voltages. Asleep before its start (edge 25), it
    // already names HOLD as its next step, so the scheduler in lockstep puts a time
    // point there.
    let mut main = Vec::new();
    main.extend(store(ADMUX, 0x40));
    main.extend(store(ADCSRA, 0x8c));
    main.extend(put(SMCR, 0x01));
    main.push(sei());
    main.push(sleep());
    main.push(rjmp(-1));
    let mut chip = powered(&layout(&main, &[(ADC_VECTOR, &[reti()])]), FAST, MHZ16);
    run_blocked(&mut chip, FAST_START + 2 * 20);
    assert_eq!(chip.sample_needed(), None, "not started yet");
    assert_eq!(chip.next_step(), Some(HOLD));
    run_blocked(&mut chip, 2000);
    assert_eq!(chip.sample_needed(), Some(HOLD));
    assert_eq!(chip.now(), HOLD, "it stops at its sample's tick");
    chip.set_sample(HOLD, &VOLTS);
    run_blocked(&mut chip, 2000);
    assert!(chip.now() >= 2000, "it runs on: {}", chip.now());
}

#[test]
fn stopped_by_pradc_the_chip_asks_for_no_sample_until_it_is_let_go() {
    // ADSC at 12: the conversion would sample at edge 241. PRADC from 100 to 300 stops
    // it for 200 edges: in between the chip asks for no sample (and does not stop for
    // one); let go, it asks for edge 441's.
    let mut main = Vec::new();
    main.extend(store(ADMUX, 0x40));
    main.extend(store(ADCSRA, 0x84));
    main.extend(store(ADCSRA, 0xc4));
    main.extend(vec![nop(); 85]);
    main.extend(store(0x64, 0x01)); // PRR: PRADC, ends at 100
    main.extend(vec![nop(); 197]);
    main.extend(store(0x64, 0x00)); // ends at 300
    main.extend(vec![nop(); 500]);
    let mut chip = powered(&layout(&main, &[]), FAST, MHZ16);
    let stopped = FAST_START + 2 * 260;
    run_blocked(&mut chip, stopped);
    assert_eq!(chip.sample_needed(), None);
    assert!(chip.now() >= stopped, "it stopped at {}", chip.now());
    run_blocked(&mut chip, 2000);
    assert_eq!(chip.sample_needed(), Some(FAST_START + 2 * 441));
}

#[test]
fn a_sample_given_before_clkpr_moves_its_tick_is_asked_for_again() {
    // The conversion (ADSC at 12) samples at edge 241, HOLD as the clock runs now. The
    // scheduler gives that tick's voltages early; then CLKPR divides the clock by 2 (its
    // two stores end at edges 36 and 38): edge 241 comes later, so the voltages given
    // are not that instant's, and the chip names its new tick at once.
    let mut main = Vec::new();
    main.extend(store(ADMUX, 0x40));
    main.extend(store(ADCSRA, 0x84));
    main.extend(store(ADCSRA, 0xc4));
    main.extend(vec![nop(); 20]);
    main.extend([ldi(16, 0x80), ldi(17, 0x01)]);
    main.extend(sts(CLKPR, 16));
    main.extend(sts(CLKPR, 17));
    main.extend(vec![nop(); 1000]);
    let mut chip = powered(&layout(&main, &[]), FAST, MHZ16);
    run_blocked(&mut chip, 100);
    assert_eq!(
        chip.sample_needed(),
        Some(HOLD),
        "the conversion is under way"
    );
    chip.set_sample(HOLD, &VOLTS);
    assert_eq!(chip.sample_needed(), None);
    run_blocked(&mut chip, 200);
    let moved = chip.sample_needed();
    assert!(
        moved.is_some_and(|t| t > HOLD),
        "the sample's new tick: {moved:?}"
    );
}

#[test]
fn a_sample_taken_before_power_down_is_the_result_after_it() {
    // Free of the scheduler's hands: 1 V at the sample, 4 V after the wake. Power-down comes
    // between the sample and the conversion's end (the first conversion: 25 ADC clocks of 128
    // cycles, sampled after 13.5, table 24-1), and a pin change ends it. ADC = 1 V · 1024 / 5 V.
    let mut main = Vec::new();
    for (address, value) in [(ADMUX, 0x40), (0x68, 1), (0x6b, 1)] {
        main.extend(store(address, value)); // PCICR and PCMSK0: PCINT0
    }
    main.extend(put(SMCR, 5));
    main.push(sei());
    main.extend(store(ADCSRA, 0xc7));
    // About 2300 cycles.
    main.extend([ldi(25, 3), ldi(24, 0), dec(24), brne(-2), dec(25), brne(-5)]);
    main.push(sleep());
    main.extend(lds(24, ADCSRA));
    main.extend([sbrc(24, 6), rjmp(-4)]);
    main.extend(lds(20, 0x78));
    main.extend(lds(21, 0x79));
    main.push(rjmp(-1));
    let program = layout(&main, &[(3, &[reti()])]);
    for fast in [true, false] {
        let mut chip = powered(&program, FAST, MHZ16);
        chip.set_fast(fast);
        chip.set_input(index(Pin::b(0)), true, 100_000);
        let mut samples = 0;
        while chip.now() < 200_000 {
            run_blocked(&mut chip, 200_000);
            if let Some(at) = chip.sample_needed() {
                let volts = if chip.now() < 50_000 { 1.0 } else { 4.0 };
                chip.set_sample(at, &[volts, 0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 5.0]);
                samples += 1;
            }
        }
        let result = u16::from_le_bytes([20, 21].map(|r| chip.core().data(r)));
        assert!((204..=205).contains(&result), "{result}, fast {fast}");
        assert_eq!(samples, 1);
    }
}

#[test]
fn a_comparator_that_changes_in_a_reset_out_of_power_down_waits_for_the_clock() {
    let mut main = put(SMCR, 5).to_vec();
    main.extend([sleep(), rjmp(-1)]);
    let mut chip = powered(&layout(&main, &[]), FAST, MHZ16);
    // The input of the comparison of AIN0 with AIN1, after BOD_INPUT.
    let comparison = BOD_INPUT + 1;
    chip.set_initial_input(comparison, true);
    chip.run(1000).unwrap();
    assert!(chip.core().is_sleeping());
    let reset = index(Pin::c(6));
    chip.set_input(reset, false, 2000);
    chip.set_input(reset, true, 3000);
    chip.run(2500).unwrap();
    assert!(chip.is_in_reset());
    // AIN0 against AIN1, with no clock that could see it.
    chip.set_input(comparison, false, 2600);
    chip.set_input(comparison, true, 2700);
    chip.run(10_000).unwrap();
    assert!(chip.now() >= 10_000);
}

#[test]
fn a_capture_on_its_way_as_timer1_stops_does_not_hold_the_sleep_up() {
    // Timer1 on, with its capture's interrupt; then ADC Noise Reduction, which stops it. The
    // edge of ICP1 comes up to 8 ticks before the sleep.
    let mut main = Vec::new();
    main.extend(store(0x81, 0x41));
    main.extend(store(0x6f, 0x21));
    main.extend(put(SMCR, 3));
    main.extend(vec![nop(); 20]);
    main.extend([sei(), sleep(), rjmp(-1)]);
    let program = layout(&main, &[]);
    let mut chip = powered(&program, FAST, MHZ16);
    let mut asleep = chip.now();
    while !chip.core().is_sleeping() {
        asleep += 1;
        chip.run(asleep).unwrap();
    }
    for before in 0..=8 {
        let mut chip = powered(&program, FAST, MHZ16);
        chip.set_input(index(Pin::b(0)), true, asleep - before);
        chip.run(10_000).unwrap();
        assert!(chip.now() >= 10_000, "{before}");
    }
}

#[test]
fn a_reset_makes_the_comparator_read_ain0_against_ain1_again() {
    // Out of power-on reset the program sets ACBG (the bandgap against AIN1: high);
    // out of an external reset (EXTRF) it leaves ACSR as the reset made it, AIN0 against
    // AIN1 (low). A loop copies ACSR to PORTD: PD5 is ACO.
    let program = program(&[
        &put(DDRD, 0xff),
        &[ldi(16, 0x40), in_(17, MCUSR), sbrs(17, 1), out(0x30, 16)],
        &[in_(18, 0x30), out(PORTD, 18), rjmp(-3)],
    ]);
    let mut chip = powered(&program, FAST, MHZ16);
    // Inputs 25 + 7·p + m: the comparisons (AIN0/AIN1 is 25, the bandgap/AIN1 32).
    chip.set_initial_input(25, false);
    chip.set_initial_input(32, true);
    chip.set_input(index(Pin::c(6)), false, 1000);
    chip.set_input(index(Pin::c(6)), true, 1200);
    let pd5: Vec<(Ticks, Drive)> = run_to(&mut chip, 3000)
        .iter()
        .filter(|c| c.pin == index(Pin::d(5)))
        .map(|c| (c.ticks, c.drive))
        .collect();
    let before = pd5.iter().rfind(|&&(t, _)| t < 1000).map(|&(_, d)| d);
    let after = pd5.last().map(|&(_, d)| d);
    assert_eq!(before, Some(Drive::High), "ACBG: ACO high, {pd5:?}");
    assert_eq!(after, Some(Drive::Low), "after the reset: ACO low, {pd5:?}");
}

// EEPROM I/O addresses (§8.6).
const EECR: u8 = 0x1f;
const EEDR: u8 = 0x20;
const EEARL: u8 = 0x21;

#[test]
fn the_chip_reads_the_eeprom_it_was_loaded_with() {
    // EEAR = 7, EERE (SBI ends at 48, then the 4-cycle halt: 56), IN EEDR, OUT DDRD at
    // 60: byte 7 (0x81) makes PD0 and PD7 outputs, low.
    let program = program(&[
        &put(EEARL, 7),
        &[sbi(EECR, 0), in_(16, EEDR), out(DDRD, 16)],
        &sleep_idle(),
    ]);
    let mut chip = powered(&program, FAST, MHZ16);
    let mut bytes = vec![0xff; simf_avr::EEPROM_BYTES];
    bytes[7] = 0x81;
    chip.load_eeprom(&bytes);
    assert_eq!(chip.core().eeprom()[7], 0x81);
    assert_eq!(
        run_to(&mut chip, 200),
        [
            change(60, Pin::d(0), Drive::Low),
            change(60, Pin::d(7), Drive::Low)
        ]
    );
}

/// Starts an EEPROM write of 0x5A to byte 0 at T0 + 24 = 64 (3.4 ms, 108 800 ticks: it
/// ends at 108 864), waits for PD2 to go high, then for the write's end; reads the byte
/// back into DDRD (0x5A: PD1, PD3, PD4, PD6 outputs, low), then sets PB5 high.
fn writes_the_eeprom_across_an_input() -> Program {
    program(&[
        &[sbi(DDRB, 5)],
        &put(EEARL, 0),
        &put(0x22, 0),
        &put(EEDR, 0x5a),
        &[sbi(EECR, 2), sbi(EECR, 1)],
        &[sbis(PIND, 2), rjmp(-2)],
        &[sbic(EECR, 1), rjmp(-2)],
        &[sbi(EECR, 0), in_(16, EEDR), out(DDRD, 16), sbi(PORTB, 5)],
        &sleep_idle(),
    ])
}

fn eeprom_bench(speculation: Speculation, waveforms: bool) -> Activity {
    // PD2 rises at 1 ms, inside the write: a run ahead past it rolls back.
    let pd2 = Load::Source {
        value: pwl(&[(0.0, 0.0), (1e-3, 0.0), (1.00001e-3, 5.0)]),
        ohms: 0.0,
        farads: 0.0,
    };
    let mut bench = bench_with(
        &writes_the_eeprom_across_an_input(),
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        None,
        &[(Pin::d(2), pd2), (Pin::b(5), Load::Resistor(1e3))],
        Some(speculation),
        SimOptions {
            waveforms,
            ..SimOptions::default()
        },
    );
    bench.sim.transient(&Transient::new(0.0, 4e-3)).unwrap();
    snapshot(&bench.activity)
}

#[test]
fn an_eeprom_write_across_a_rollback_gives_what_running_in_step_gives() {
    let off = eeprom_bench(Speculation::Off, false);
    let end: Ticks = 64 + 108_800;
    let pb5 = changes_of(&off, Pin::b(5));
    assert_eq!(pb5.len(), 2, "{off:?}");
    assert!(
        pb5[1].1 == Drive::High && (end..end + 40).contains(&pb5[1].0),
        "PB5 high just after the write's end: {pb5:?}"
    );
    for bit in [1, 3, 4, 6] {
        let d = changes_of(&off, Pin::d(bit));
        assert!(
            d.len() == 1 && d[0].1 == Drive::Low && (end..pb5[1].0).contains(&d[0].0),
            "0x5A read back: PD{bit} {d:?}"
        );
    }
    for bit in [0, 5, 7] {
        assert!(changes_of(&off, Pin::d(bit)).is_empty(), "PD{bit}");
    }
    let ahead = Speculation::Ahead {
        snapshot: 1 << 12,
        horizon: 1 << 16,
    };
    let short = eeprom_bench(ahead, false);
    let default = eeprom_bench(Speculation::default_for(2), false);
    // Played from waveforms, the run knows PD2's rise before the chip gets there: nothing
    // has to go back.
    let played = eeprom_bench(ahead, true);
    for (what, a, goes_back) in [
        ("short", &short, true),
        ("default", &default, true),
        ("played", &played, false),
    ] {
        assert_eq!(a.changes, off.changes, "{what}");
        assert_eq!(a.inputs, off.inputs, "{what}");
        assert_eq!(a.late_changes, 0, "{what}");
        assert_eq!(
            a.rollbacks_to_base + a.rollbacks_to_snapshot > 0,
            goes_back,
            "{what}: {a:?}"
        );
    }
    // Short snapshots (every 4096 ticks): the one the run rolls back to, at or before the
    // solver's time near PD2's rise, was taken while the write runs.
    assert!(short.snapshots > 20, "{short:?}");
}

/// Sleeps in Power-down until INT0's falling edge, toggles PB5, and sleeps again.
fn toggles_on_int0_from_power_down() -> Program {
    layout(
        &[
            &[sbi(DDRB, 5)][..],
            &store(EICRA, 0b10),
            &put(EIMSK, 1),
            &put(SMCR, 0b101),
            &[sei(), sleep(), sbi(PINB, 5), rjmp(-3)],
        ]
        .concat(),
        &[(1, &[reti()])],
    )
}

fn power_down_bench(speculation: Speculation) -> Activity {
    // PD2 falls at 100 µs and 250 µs (ticks 3200 and 8000), rising between.
    let pd2 = Load::Source {
        value: pwl(&[
            (0.0, 5.0),
            (100e-6, 5.0),
            (100.01e-6, 0.0),
            (150e-6, 0.0),
            (150.01e-6, 5.0),
            (250e-6, 5.0),
            (250.01e-6, 0.0),
            (300e-6, 0.0),
            (300.01e-6, 5.0),
        ]),
        ohms: 0.0,
        farads: 0.0,
    };
    let mut bench = bench(
        &toggles_on_int0_from_power_down(),
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        None,
        &[(Pin::d(2), pd2), (Pin::b(5), Load::Resistor(1e3))],
        Some(speculation),
    );
    bench.sim.transient(&Transient::new(0.0, 400e-6)).unwrap();
    snapshot(&bench.activity)
}

#[test]
fn int0_wakes_the_chip_from_power_down_alike_ahead_and_in_step() {
    // Each fall wakes it at its own tick (no clock runs to latch it): the 6 CK of the
    // external clock's start-up, the 4-cycle halt and the entry, RETI, then SBI. The
    // rises wake nothing.
    let off = power_down_bench(Speculation::Off);
    let pb5 = changes_of(&off, Pin::b(5));
    // PD2 crosses at 3201 and 8001: the oscillator's next edge, +12 ticks of start-up,
    // +16 (halt and entry), +8 (RETI), +4 (SBI).
    let ticks: Vec<Ticks> = pb5.iter().map(|&(t, _)| t).collect();
    assert_eq!(ticks[1..], [3242, 8042], "{pb5:?}");
    let short = power_down_bench(Speculation::Ahead {
        snapshot: 16,
        horizon: 64,
    });
    let default = power_down_bench(Speculation::default_for(2));
    for (what, a) in [("short", &short), ("default", &default)] {
        assert_eq!(a.changes, off.changes, "{what}");
        assert_eq!(a.inputs, off.inputs, "{what}");
        assert_eq!(a.late_changes, 0, "{what}");
    }
}
