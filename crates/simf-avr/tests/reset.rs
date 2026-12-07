//! Reset and supply (DS40002061B §11): the power-on reset, the brown-out detector, the
//! RESET pin with its minimum pulse, MCUSR, and the start-up the fuses select (§9),
//! counted from when the last reset source lets go.
//!
//! The rulings tested here: POR acts one tick after its crossing, BOD after VCC has
//! stayed low for tBOD (2 µs), RESET after its pin has stayed low for tRST (2.5 µs); a
//! reset that comes during an instruction acts at its end; the registers and SRAM are
//! cleared by a power-on reset and kept through the others; a power-up shows PORF only.

mod common;

use common::circuit::*;
use common::*;
use simf_avr::{BOD_INPUT, Config, Fuses, POR_INPUT, Pin, Program};
use simf_core::Transient;
use simf_core::waveform::SourceValue;
use simf_mcu::{Drive, Mcu, Speculation, Ticks};

/// The Uno's start-up at 16 MHz: 65 ms (2 080 000 ticks) + 16K CK + 14 CK.
const UNO_START: Ticks = 2_080_000 + 2 * (16384 + 14);

/// PB5 an output, low, then asleep.
fn pb5_low() -> Program {
    program(&[&[sbi(DDRB, 5)], &sleep_idle()])
}

#[test]
fn the_program_starts_after_the_start_up_the_fuses_select() {
    for (low, clock, t0, first) in [
        (0xff, MHZ16, UNO_START, 4),
        // Table 9-4, "BOD enabled": 16K CK + 14 CK.
        (0xdf, MHZ16, 2 * (16384 + 14), 4),
        // The RC oscillator: 6 CK + 14 CK + 65 ms at 8 MHz.
        (0xe2, 8e6, 1_040_000 + 40, 4),
        // The same, divided by 8 (CKDIV8): SBI takes 32 ticks.
        (0x62, 8e6, 1_040_000 + 40, 32),
    ] {
        let fuses = Fuses { low, ..Fuses::UNO };
        let mut chip = powered(&pb5_low(), fuses, clock);
        assert_eq!(chip.next_step(), Some(t0), "lfuse {low:#x}");
        assert_eq!(chip.earliest_input(), 0);
        // Held in reset, time passes, and it has read every input up to then.
        assert!(run_to(&mut chip, t0 - 10).is_empty());
        assert_eq!(chip.now(), t0 - 10);
        assert_eq!(chip.earliest_input(), t0 - 10);
        assert_eq!(chip.next_step(), Some(t0));
        let made = run_to(&mut chip, t0 + 100);
        assert_eq!(
            made,
            [change(t0 + first, Pin::b(5), Drive::Low)],
            "lfuse {low:#x}"
        );
    }
}

/// Reads MCUSR into DDRD: each flag makes its pin of port D an output, low.
fn mcusr_on_portd() -> Program {
    program(&[&[in_(16, MCUSR), out(DDRD, 16)], &sleep_idle()])
}

#[test]
fn the_start_up_counts_from_the_last_source_to_let_go() {
    let pd0 = Pin::d(0);
    // RESET held low from before the start, released at tick 1000.
    let mut chip = powered(&mcusr_on_portd(), FAST, MHZ16);
    chip.set_initial_input(0, false);
    chip.set_input(0, true, 1000);
    let t0 = 1000 + FAST_START;
    assert_eq!(chip.next_step(), Some(t0));
    // A power-up: PORF only.
    assert_eq!(
        run_to(&mut chip, t0 + 10),
        [change(t0 + 4, pd0, Drive::Low)]
    );

    // VCC through VPOT at tick 500 and through VBOT+ at 2000: the BOD lets go last.
    let mut chip = powered(&mcusr_on_portd(), FAST, MHZ16);
    chip.set_initial_input(POR_INPUT, false);
    chip.set_initial_input(BOD_INPUT, false);
    chip.set_input(POR_INPUT, true, 500);
    chip.set_input(BOD_INPUT, true, 2000);
    let t0 = 2000 + FAST_START;
    assert_eq!(chip.next_step(), Some(t0));
    assert_eq!(
        run_to(&mut chip, t0 + 10),
        [change(t0 + 4, pd0, Drive::Low)]
    );

    // With the BOD off it starts from VPOT.
    let mut chip = powered(&mcusr_on_portd(), FAST_NO_BOD, MHZ16);
    chip.set_initial_input(POR_INPUT, false);
    chip.set_input(POR_INPUT, true, 500);
    let t0 = 500 + FAST_START;
    assert_eq!(
        run_to(&mut chip, t0 + 10),
        [change(t0 + 4, pd0, Drive::Low)]
    );
}

#[test]
fn a_reset_during_the_count_starts_it_again() {
    // lfuse 0xdf: 32 796 ticks from VPOT (tick 500) would start it at 33 296; RESET low
    // from 1000 to 2000 resets it from 1080 (tRST, 80 ticks) and lets go at 2000.
    let fuses = Fuses {
        low: 0xdf,
        extended: 0xff,
        ..Fuses::UNO
    };
    let mut chip = powered(&mcusr_on_portd(), fuses, MHZ16);
    chip.set_initial_input(POR_INPUT, false);
    chip.set_input(POR_INPUT, true, 500);
    chip.set_input(0, false, 1000);
    chip.set_input(0, true, 2000);
    let t0 = 2000 + 32_796;
    assert_eq!(chip.next_step(), Some(t0));
    // MCUSR: PORF and EXTRF.
    assert_eq!(
        run_to(&mut chip, t0 + 10),
        [
            change(t0 + 4, Pin::d(0), Drive::Low),
            change(t0 + 4, Pin::d(1), Drive::Low)
        ]
    );
}

/// Counts its starts in SRAM at 0x100, shown on DDRB (PB0 low on the first, PB1 on the
/// second), then MCUSR on DDRD, then PB5 high; then asleep. From the start, T0: PB0 or
/// PB1 at T0 + 12, port D at T0 + 16, PB5 at T0 + 20 and T0 + 24.
fn counts_its_starts() -> Program {
    let [lds_a, lds_b] = lds(16, 0x100);
    let [sts_a, sts_b] = sts(0x100, 16);
    program(&[
        &[lds_a, lds_b, inc(16), sts_a, sts_b, out(DDRB, 16)],
        &[in_(17, MCUSR), out(DDRD, 17)],
        &[sbi(DDRB, 5), sbi(PORTB, 5)],
        &sleep_idle(),
    ])
}

/// What [`counts_its_starts`] does from `t0`, its `n`-th start, with MCUSR `mcusr`.
fn start(t0: Ticks, n: u8, mcusr: u8) -> Vec<(Ticks, Pin, Drive)> {
    let mut made = vec![(t0 + 12, Pin::b(n - 1), Drive::Low)];
    for bit in 0..4 {
        if mcusr & 1 << bit != 0 {
            made.push((t0 + 16, Pin::d(bit), Drive::Low));
        }
    }
    made.extend([
        (t0 + 20, Pin::b(5), Drive::Low),
        (t0 + 24, Pin::b(5), Drive::High),
    ]);
    made
}

/// Every pin those changes made floats at `at`.
fn floated(at: Ticks, before: &[(Ticks, Pin, Drive)]) -> Vec<(Ticks, Pin, Drive)> {
    let mut pins: Vec<Pin> = before.iter().map(|&(_, p, _)| p).collect();
    pins.sort_by_key(|&p| index(p));
    pins.dedup();
    pins.into_iter().map(|p| (at, p, FLOATS)).collect()
}

fn made(a: &simf_mcu::Activity) -> Vec<(Ticks, Pin, Drive)> {
    a.changes
        .iter()
        .map(|c| (c.ticks, simf_avr::PINOUT[c.pin].1, c.drive))
        .collect()
}

/// Sorts changes at one tick by pin, as the chip reports them.
fn in_order(mut changes: Vec<(Ticks, Pin, Drive)>) -> Vec<(Ticks, Pin, Drive)> {
    changes.sort_by_key(|&(t, p, _)| (t, index(p)));
    changes
}

fn fast_bench(fuses: Fuses, vcc: SourceValue, loads: &[(Pin, Load)]) -> Bench {
    bench(
        &counts_its_starts(),
        Config {
            clock: MHZ16,
            fuses,
            tosc: Config::TOSC,
        },
        vcc,
        None,
        loads,
        None,
    )
}

#[test]
fn the_reset_pin_needs_a_low_of_2_5_us() {
    // RESET low for 2 µs at 50 µs (ignored), then for 3 µs at 100 µs (a reset 80 ticks
    // after it falls through VIL, EXTRF); it starts again 40 ticks after RESET rises
    // through VIH, with SRAM kept (its second start).
    let reset = Load::Source {
        value: pwl(&[
            (0.0, 5.0),
            (50e-6, 5.0),
            (50.01e-6, 0.0),
            (52e-6, 0.0),
            (52.01e-6, 5.0),
            (100e-6, 5.0),
            (100.01e-6, 0.0),
            (103e-6, 0.0),
            (103.01e-6, 5.0),
        ]),
        ohms: 0.0,
        farads: 0.0,
    };
    let mut bench = fast_bench(FAST, SourceValue::dc(5.0), &[(Pin::c(6), reset)]);
    bench.sim.transient(&Transient::new(0.0, 150e-6)).unwrap();
    let a = snapshot(&bench.activity);
    let rst = inputs_of(&a, 0);
    assert_eq!(rst.len(), 4, "{rst:?}");
    let (fall, rise) = (rst[2].0, rst[3].0);
    assert!(rst[1].0 - rst[0].0 < 80 && rise - fall > 80, "{rst:?}");
    let first = start(FAST_START, 1, 0b0001);
    let mut expected = first.clone();
    expected.extend(floated(fall + 80, &first));
    expected.extend(start(edge(rise) + FAST_START, 2, 0b0011));
    assert_eq!(made(&a), in_order(expected));
}

#[test]
fn a_brown_out_longer_than_tbod_resets_and_the_program_starts_again() {
    // Two dips to 2.5 V, below VBOT- (2.688 V): about 0.9 µs (ignored) and 4.9 µs (a
    // reset 64 ticks after VCC falls through VBOT-, BORF). It starts again 40 ticks
    // after VCC rises through VBOT+, with SRAM kept.
    let vcc = pwl(&[
        (0.0, 5.0),
        (100e-6, 5.0),
        (100.1e-6, 2.5),
        (101e-6, 2.5),
        (101.1e-6, 5.0),
        (200e-6, 5.0),
        (200.1e-6, 2.5),
        (205e-6, 2.5),
        (205.1e-6, 5.0),
    ]);
    let mut bench = fast_bench(FAST, vcc, &[]);
    bench.sim.transient(&Transient::new(0.0, 300e-6)).unwrap();
    let a = snapshot(&bench.activity);
    let bod = inputs_of(&a, BOD_INPUT);
    assert_eq!(bod.len(), 4, "{bod:?}");
    assert!(inputs_of(&a, POR_INPUT).is_empty());
    let (fall, rise) = (bod[2].0, bod[3].0);
    assert!(bod[1].0 - bod[0].0 < 64 && rise - fall > 64, "{bod:?}");
    let first = start(FAST_START, 1, 0b0001);
    let mut expected = first.clone();
    expected.extend(floated(fall + 64, &first));
    expected.extend(start(edge(rise) + FAST_START, 2, 0b0101));
    assert_eq!(made(&a), in_order(expected));
}

#[test]
fn a_power_on_reset_clears_sram_and_the_other_flags() {
    // The BOD off; VCC down to 1 V (through 1.3 V at about 100.9 µs) and back (through
    // 1.4 V at 150.1 µs): pins float a tick after the fall, and it starts again 40 ticks
    // after the rise as from a power-up, SRAM cleared, MCUSR PORF only.
    let vcc = pwl(&[
        (0.0, 5.0),
        (100e-6, 5.0),
        (101e-6, 1.0),
        (150e-6, 1.0),
        (151e-6, 5.0),
    ]);
    let mut bench = fast_bench(FAST_NO_BOD, vcc, &[]);
    bench.sim.transient(&Transient::new(0.0, 250e-6)).unwrap();
    let a = snapshot(&bench.activity);
    let por = inputs_of(&a, POR_INPUT);
    assert_eq!(por.len(), 2, "{por:?}");
    let tick = 0.5 / MHZ16;
    assert!(
        (por[0].0 as f64 * tick - 100.925e-6).abs() < 2.0 * tick,
        "{por:?}"
    );
    assert!(
        (por[1].0 as f64 * tick - 150.1e-6).abs() < 2.0 * tick,
        "{por:?}"
    );
    let first = start(FAST_START, 1, 0b0001);
    let mut expected = first.clone();
    expected.extend(floated(por[0].0 + 1, &first));
    expected.extend(start(edge(por[1].0) + FAST_START, 1, 0b0001));
    assert_eq!(made(&a), in_order(expected));
}

#[test]
fn on_a_rising_supply_the_program_starts_after_vbot_plus_and_the_time_out() {
    // VCC from 0 to 5 V in 10 ms: through VPOT (1.4 V) at 2.8 ms, through VBOT+
    // (2.760 V) at 5.52 ms. With the Uno's fuses the program starts 66.025 ms after
    // VBOT+; with the BOD off, after VPOT. A power-up: MCUSR shows PORF only.
    let program = program(&[
        &[in_(16, MCUSR), out(DDRD, 16), sbi(DDRB, 5)],
        &sleep_idle(),
    ]);
    let tick = 0.5 / MHZ16;
    for (extended, input, crossing) in [(0xfd, BOD_INPUT, 5.52e-3), (0xff, POR_INPUT, 2.8e-3)] {
        let fuses = Fuses {
            extended,
            ..Fuses::UNO
        };
        let config = Config {
            clock: MHZ16,
            fuses,
            tosc: Config::TOSC,
        };
        let vcc = pwl(&[(0.0, 0.0), (10e-3, 5.0)]);
        let mut bench = bench(&program, config, vcc, None, &[], None);
        bench.sim.transient(&Transient::new(0.0, 75e-3)).unwrap();
        let a = snapshot(&bench.activity);
        let rise = inputs_of(&a, input);
        assert_eq!(rise.len(), 1, "{rise:?}");
        assert!(
            (rise[0].0 as f64 * tick - crossing).abs() < 2.0 * tick,
            "{rise:?}"
        );
        let t0 = edge(rise[0].0) + UNO_START;
        assert_eq!(
            made(&a),
            [
                (t0 + 4, Pin::d(0), Drive::Low),
                (t0 + 8, Pin::b(5), Drive::Low)
            ],
            "efuse {extended:#x}"
        );
        assert_eq!(a.late_changes, 0);
    }
}

#[test]
fn a_reset_during_an_instruction_acts_at_its_end() {
    // PB5 high at tick 48, then LDS (4 ticks each) from 48. RESET low from tick 49
    // resets at 129, inside the LDS from 128 to 132: PB5 floats at 132. From tick 48 it
    // would reset at 128, between two of them. RESET rises at 300: a start at 340.
    let [a, b] = lds(16, 0x100);
    let mut words = vec![sbi(DDRB, 5), sbi(PORTB, 5)];
    for _ in 0..100 {
        words.extend([a, b]);
    }
    words.extend(sleep_idle());
    let program = Program::from_words(&words);
    for (low, reset) in [(49, 132), (48, 128)] {
        let mut chip = powered(&program, FAST, MHZ16);
        chip.set_input(0, false, low);
        chip.set_input(0, true, 300);
        let pb5 = Pin::b(5);
        assert_eq!(
            run_to(&mut chip, 360),
            [
                change(44, pb5, Drive::Low),
                change(48, pb5, Drive::High),
                change(reset, pb5, FLOATS),
                change(344, pb5, Drive::Low),
                change(348, pb5, Drive::High),
            ],
            "RESET low from {low}"
        );
        assert_eq!(chip.core().data(0x54), 0b0011, "PORF and EXTRF");
    }
}

#[test]
fn a_level_from_before_the_start_is_no_edge() {
    // PD2 high from before the start. PCINT18 and INT0 (any change) enabled first; PIND
    // read at tick 52 shows it high; PCIFR and EIFR read 0 at 74 and 76. A fall at tick
    // 80 sets both flags (latched at 81, set at 86), read at 118 and 120.
    let program = program(&[
        &store(PCMSK2, 1 << 2),
        &store(EICRA, 1),
        &[in_(17, PIND)],
        &[nop(); 10],
        &[in_(18, PCIFR), in_(19, EIFR)],
        &[nop(); 20],
        &[in_(20, PCIFR), in_(21, EIFR)],
        &sleep_idle(),
    ]);
    let pd2 = index(Pin::d(2));
    for fall in [None, Some(80)] {
        let mut chip = powered(&program, FAST, MHZ16);
        chip.set_initial_input(pd2, true);
        if let Some(at) = fall {
            chip.set_input(pd2, false, at);
        }
        run_to(&mut chip, 200);
        let r = |k| chip.core().register(k);
        assert_eq!((r(17) & 4, r(18), r(19)), (4, 0, 0), "fall {fall:?}");
        let flags = if fall.is_some() { (4, 1) } else { (0, 0) };
        assert_eq!((r(20), r(21)), flags, "fall {fall:?}");
    }
}

#[test]
fn while_running_it_has_read_up_to_its_last_instructions_start() {
    // NOPs from tick 40: after running to 50, the last NOP started at 48.
    let program = program(&[&[nop(); 20]]);
    let mut chip = powered(&program, FAST, MHZ16);
    run_to(&mut chip, 50);
    assert_eq!(chip.now(), 50);
    assert_eq!(chip.earliest_input(), 48);
    assert_eq!(chip.next_step(), Some(50));
}

#[test]
fn mcusr_holds_four_flags_and_writing_zero_clears_them() {
    // After a power-up MCUSR is PORF. Written 0xff it reads 0x0f (bits 7:4 read 0);
    // written 0, it is clear.
    let program = program(&[
        &put(MCUSR, 0xff),
        &[in_(17, MCUSR)],
        &put(MCUSR, 0),
        &[in_(18, MCUSR)],
        &sleep_idle(),
    ]);
    let mut chip = powered(&program, FAST, MHZ16);
    assert_eq!(chip.core().data(0x54), 1);
    run_to(&mut chip, 200);
    assert_eq!(
        (chip.core().register(17), chip.core().register(18)),
        (0x0f, 0)
    );
}

#[test]
fn long_steps_while_it_waits_make_no_horizon_stops() {
    // The Uno's start-up (66 ms, just over 2^20 cycles at 16 MHz), then asleep, in steps
    // of up to 100 ms: while it waits it runs to each step's end, so the horizon (2^20
    // cycles past the solver) makes no breakpoints.
    let mut bench = bench(
        &pb5_low(),
        Config::uno(),
        SourceValue::dc(5.0),
        None,
        &[],
        None,
    );
    let spec = Transient {
        tmax: Some(100e-3),
        ..Transient::new(0.0, 500e-3)
    };
    let tran = bench.sim.transient(&spec).unwrap();
    let a = snapshot(&bench.activity);
    assert_eq!(made(&a), [(UNO_START + 4, Pin::b(5), Drive::Low)]);
    assert_eq!(a.horizon_stops, 0, "{a:?}");
    assert!(times(&tran).len() < 60, "{} points", times(&tran).len());
}

#[test]
fn a_reset_while_the_power_on_reset_holds_sets_no_flag() {
    // VCC below VPOT from before the start, through it at 500; RESET low from 100 to 300
    // (a reset from 180, while the power-on reset holds): a power-up, PORF only.
    let mut chip = powered(&mcusr_on_portd(), FAST_NO_BOD, MHZ16);
    chip.set_initial_input(POR_INPUT, false);
    chip.set_input(POR_INPUT, true, 500);
    chip.set_input(0, false, 100);
    chip.set_input(0, true, 300);
    let t0 = 500 + FAST_START;
    assert_eq!(
        run_to(&mut chip, t0 + 10),
        [change(t0 + 4, Pin::d(0), Drive::Low)]
    );
}

#[test]
fn after_a_long_wait_the_horizon_counts_from_its_end() {
    // A horizon of 64 ticks (2 µs), far shorter than the Uno's start-up: once the program
    // starts it runs on from there, not from the solver's time 66 ms before.
    let mut bench = bench(
        &pb5_low(),
        Config::uno(),
        SourceValue::dc(5.0),
        None,
        &[],
        Some(simf_mcu::Speculation::Ahead {
            snapshot: 1 << 16,
            horizon: 64,
        }),
    );
    bench.sim.transient(&Transient::new(0.0, 100e-3)).unwrap();
    let a = snapshot(&bench.activity);
    assert_eq!(made(&a), [(UNO_START + 4, Pin::b(5), Drive::Low)]);
    assert_eq!(a.horizon_stops, 0, "{a:?}");
}

#[test]
fn a_reset_clears_the_io_registers_and_keeps_the_others() {
    // First start (its count in SRAM is 1): r20 = 0x5a, INT0 on rising edges enabled,
    // PCICR set, I set, the clock divided by 8, then a loop. RESET low from 500 to 700
    // resets it; the second start (T0 740) reads SREG, EIMSK, PCICR, EICRA and CLKPR,
    // all 0 again, keeps r20, and its SBI DDRB ends 36 ticks in: 2 ticks a cycle.
    let [lds_a, lds_b] = lds(16, 0x100);
    let [sts_a, sts_b] = sts(0x100, 16);
    let mut words = vec![lds_a, lds_b, inc(16), sts_a, sts_b, cpi(16, 2), breq(17)];
    words.push(ldi(20, 0x5a));
    words.extend(store(EICRA, 0b11));
    words.extend(put(EIMSK, 1));
    words.extend(store(PCICR, 0b111));
    words.push(sei());
    words.extend(store(CLKPR, 0x80));
    words.extend(store(CLKPR, 0x03));
    words.push(rjmp(-1));
    assert_eq!(words.len(), 24);
    let [a, b] = lds(19, PCICR);
    let [c, d] = lds(21, EICRA);
    let [e, f] = lds(22, CLKPR);
    words.extend([
        in_(17, 0x3f),
        in_(18, EIMSK),
        a,
        b,
        c,
        d,
        e,
        f,
        sbi(DDRB, 5),
    ]);
    words.extend(sleep_idle());
    let mut chip = powered(&Program::from_words(&words), FAST, MHZ16);
    chip.set_input(0, false, 500);
    chip.set_input(0, true, 700);
    let made = run_to(&mut chip, 900);
    assert_eq!(made, [change(740 + 36, Pin::b(5), Drive::Low)]);
    let r = |k| chip.core().register(k);
    assert_eq!(
        (r(17) & 0x80, r(18), r(19), r(21), r(22)),
        (0, 0, 0, 0, 0),
        "I, EIMSK, PCICR, EICRA, CLKPR"
    );
    assert_eq!(r(20), 0x5a, "the registers are kept");
    assert_eq!(chip.core().clock_division(), 1);
    assert_eq!(chip.core().data(0x54), 0b0011);
}

#[test]
fn a_brown_out_then_a_power_on_reset_in_one_instruction_leaves_porf_alone() {
    // At 128 kHz (a tick is 3.9 µs, so tBOD is one tick), an LDS loop from tick 44, each
    // LDS 4 ticks. VCC through VBOT- at 61 and through VPOT at 62: the BOD acts at 62
    // (BORF), the power-on reset at 63 (PORF, and the other flags cleared), both in the
    // LDS from 60: the pins float at 64. VCC back up (VPOT at 200, VBOT+ at 300): it
    // starts again at 340, a power-up.
    let fuses = Fuses { low: 0xc3, ..FAST };
    let program = program(&[
        &[in_(16, MCUSR), out(DDRD, 16)],
        &lds(17, 0x100),
        &[rjmp(-3)],
    ]);
    let mut chip = powered(&program, fuses, 128e3);
    chip.set_input(BOD_INPUT, false, 61);
    chip.set_input(POR_INPUT, false, 62);
    chip.set_input(POR_INPUT, true, 200);
    chip.set_input(BOD_INPUT, true, 300);
    let pd0 = Pin::d(0);
    assert_eq!(
        run_to(&mut chip, 360),
        [
            change(44, pd0, Drive::Low),
            change(64, pd0, FLOATS),
            change(344, pd0, Drive::Low),
        ]
    );
}

/// 2K cycles of the watchdog's 128 kHz oscillator (16 ms) at 16 MHz, in ticks.
const WDT_2K: Ticks = 512_000;

/// [`counts_its_starts`], with the watchdog turned on in reset mode (an STS of WDE ending
/// at T0 + 30) before it sleeps.
fn counts_its_watchdog_resets() -> Program {
    let [lds_a, lds_b] = lds(16, 0x100);
    let [sts_a, sts_b] = sts(0x100, 16);
    program(&[
        &[lds_a, lds_b, inc(16), sts_a, sts_b, out(DDRB, 16)],
        &[in_(17, MCUSR), out(DDRD, 17)],
        &[sbi(DDRB, 5), sbi(PORTB, 5)],
        &store(0x60, 0x08),
        &sleep_idle(),
    ])
}

#[test]
fn a_watchdog_reset_floats_the_pins_sets_wdrf_and_waits_the_start_up() {
    // The watchdog from T0 + 30 = 70: its time-out at 70 + 16 ms resets the chip there
    // (the pins float); the start-up (40 ticks) counts from the end of the one-cycle pulse,
    // and the program starts again with SRAM kept, PORF and WDRF set. WDRF keeps WDE on:
    // the next reset would come 16 ms after that start (the count from the program's
    // start), just past the run's 32 ms.
    let reset = 70 + WDT_2K;
    let t1 = edge(reset + 2) + FAST_START;
    for speculation in [Speculation::Off, Speculation::default_for(2)] {
        let mut bench = bench(
            &counts_its_watchdog_resets(),
            Config {
                clock: MHZ16,
                fuses: FAST,
                tosc: Config::TOSC,
            },
            SourceValue::dc(5.0),
            None,
            &[],
            Some(speculation),
        );
        bench.sim.transient(&Transient::new(0.0, 32e-3)).unwrap();
        assert!(t1 + WDT_2K > 1_024_000, "the next reset is past the run");
        let a = snapshot(&bench.activity);
        let first = start(FAST_START, 1, 0b0001);
        let mut expected = first.clone();
        expected.extend(floated(reset, &first));
        expected.extend(start(t1, 2, 0b1001));
        assert_eq!(made(&a), in_order(expected), "{speculation:?}");
    }
}

#[test]
fn with_wdton_the_watchdog_resets_from_the_programs_start() {
    // WDTON programmed (hfuse 0xCF): system reset mode from the start, WDE read 1 and
    // locked, without a write.
    let fuses = Fuses { high: 0xcf, ..FAST };
    let mut chip = powered(&counts_its_starts(), fuses, MHZ16);
    let reset = FAST_START + WDT_2K;
    let t1 = edge(reset + 2) + FAST_START;
    assert!(run_to(&mut chip, FAST_START + 100).len() > 1);
    assert_eq!(chip.core().data(0x60), 0x08, "WDE locked to 1");
    assert_eq!(
        chip.next_step(),
        Some(reset),
        "asleep, the reset is its next step"
    );
    let made: Vec<(Ticks, Pin, Drive)> = run_to(&mut chip, t1 + 30)
        .iter()
        .map(|c| (c.ticks, simf_avr::PINOUT[c.pin].1, c.drive))
        .collect();
    let first = start(FAST_START, 1, 0b0001);
    let mut expected = floated(reset, &first);
    expected.extend(start(t1, 2, 0b1001));
    assert_eq!(made, in_order(expected));
}

#[test]
fn a_watchdog_reset_while_the_program_runs_acts_at_the_start_of_the_instruction_it_sees() {
    // As counts_its_watchdog_resets, with an RJMP to itself in place of sleep: one RJMP
    // every 4 ticks from 70, so one starts at the time-out, 70 + 16 ms, and the chip
    // resets there. With a NOP first the RJMPs start at 72 + 4k: the time-out falls
    // inside one, and the chip resets at its end, 72 + 16 ms.
    for (pad, reset) in [(&[][..], 70 + WDT_2K), (&[nop()][..], 72 + WDT_2K)] {
        let [lds_a, lds_b] = lds(16, 0x100);
        let [sts_a, sts_b] = sts(0x100, 16);
        let program = program(&[
            &[lds_a, lds_b, inc(16), sts_a, sts_b, out(DDRB, 16)],
            &[in_(17, MCUSR), out(DDRD, 17)],
            &[sbi(DDRB, 5), sbi(PORTB, 5)],
            &store(0x60, 0x08),
            pad,
            &[rjmp(-1)],
        ]);
        let mut chip = powered(&program, FAST, MHZ16);
        let t1 = edge(reset + 2) + FAST_START;
        let made: Vec<(Ticks, Pin, Drive)> = run_to(&mut chip, t1 + 30)
            .iter()
            .map(|c| (c.ticks, simf_avr::PINOUT[c.pin].1, c.drive))
            .collect();
        let first = start(FAST_START, 1, 0b0001);
        let mut expected = first.clone();
        expected.extend(floated(reset, &first));
        expected.extend(start(t1, 2, 0b1001));
        assert_eq!(made, in_order(expected), "reset at {reset}");
    }
}

#[test]
fn with_wdton_wdie_reads_0_and_the_time_out_resets() {
    // WDTON locks WDIE to 0 (§11.8.2): a store of WDIE leaves WDTCSR reading WDE alone,
    // and with I set, asleep, the next step is the reset at T0 + 16 ms.
    let fuses = Fuses { high: 0xcf, ..FAST };
    let program = program(&[&store(0x60, 0x40), &[sei()], &sleep_idle()]);
    let mut chip = powered(&program, fuses, MHZ16);
    run_to(&mut chip, FAST_START + 100);
    assert_eq!(chip.core().data(0x60), 0x08);
    assert_eq!(chip.next_step(), Some(FAST_START + WDT_2K));
}

/// Sets EEAR to 0x1A5, EECR to EEPM 10 with EERIE, and EEDR to 0x5A, unless MCUSR's
/// EXTRF is set (then it only sleeps).
fn sets_the_eeproms_registers_once() -> Program {
    program(&[
        &[in_(16, MCUSR), sbrc(16, 1), rjmp(8)],
        &put(0x21, 0xa5),
        &put(0x22, 0x01),
        &put(0x1f, 0x28),
        &put(0x20, 0x5a),
        &sleep_idle(),
    ])
}

#[test]
fn a_reset_clears_the_eeproms_registers() {
    // RESET low from 1000 to 2000, no write under way: EEARL, EEARH, EECR (EEPM, EERIE)
    // and EEDR read 0 after it. EEDR's and EERIE's initial values are 0 and EEPM is
    // "reset to 0b00 unless the EEPROM is busy programming" (§8.6.3); EEAR's is
    // undefined (§8.6.1): SimF clears it as the other I/O registers.
    let mut chip = powered(&sets_the_eeproms_registers_once(), FAST, MHZ16);
    run_to(&mut chip, 900);
    let read = |chip: &simf_avr::Atmega328p| [0x41, 0x42, 0x3f, 0x40].map(|a| chip.core().data(a));
    assert_eq!(read(&chip), [0xa5, 0x01, 0x28, 0x5a]);
    chip.set_input(0, false, 1000);
    chip.set_input(0, true, 2000);
    run_to(&mut chip, 3000);
    assert_eq!(chip.core().data(0x54) & 0b10, 0b10, "EXTRF");
    assert_eq!(read(&chip), [0; 4]);
}

/// Writes 0x5A to the EEPROM's byte 0 unless MCUSR's EXTRF is set (then it only
/// sleeps): from T0 = 40 the write starts at 66 and lasts 3.4 ms (108 800 ticks).
fn writes_the_eeprom_once() -> Program {
    program(&[
        &[in_(16, MCUSR), sbrc(16, 1), rjmp(8)],
        &put(0x21, 0),
        &put(0x22, 0),
        &put(0x20, 0x5a),
        &[sbi(0x1f, 2), sbi(0x1f, 1)],
        &sleep_idle(),
    ])
}

#[test]
fn an_eeprom_write_completes_through_an_external_reset() {
    // RESET low from 1000 to 2000 (a reset from 1080): the write goes on; after the
    // restart (2040) EEPE still reads 1 until 66 + 108 800.
    let mut chip = powered(&writes_the_eeprom_once(), FAST, MHZ16);
    chip.set_input(0, false, 1000);
    chip.set_input(0, true, 2000);
    run_to(&mut chip, 3000);
    assert_eq!(chip.core().data(0x54) & 0b10, 0b10, "EXTRF");
    assert_eq!(chip.core().data(0x3f), 0x02, "EEPE, EEPM kept 00");
    assert_eq!(chip.core().eeprom()[0], 0x5a);
    run_to(&mut chip, 66 + 108_800 + 10);
    assert_eq!(chip.core().data(0x3f), 0x00);
}

#[test]
fn a_reset_during_a_write_keeps_eepm() {
    // As writes_the_eeprom_once, in erase only mode (EEPM 01, one more OUT): the write
    // from 70 lasts 1.8 ms (57 600 ticks). RESET low from 1000 to 2000: after the restart
    // EECR reads EEPM 01 and EEPE ("reset to 0b00 unless the EEPROM is busy
    // programming", §8.6.3), and EEPM 01 still once the write has ended.
    let program = program(&[
        &[in_(16, MCUSR), sbrc(16, 1), rjmp(10)],
        &put(0x21, 0),
        &put(0x22, 0),
        &put(0x20, 0x5a),
        &put(0x1f, 0x10),
        &[sbi(0x1f, 2), sbi(0x1f, 1)],
        &sleep_idle(),
    ]);
    let mut chip = powered(&program, FAST, MHZ16);
    chip.set_input(0, false, 1000);
    chip.set_input(0, true, 2000);
    run_to(&mut chip, 3000);
    assert_eq!(chip.core().data(0x54) & 0b10, 0b10, "EXTRF");
    assert_eq!(chip.core().data(0x3f), 0x12, "EEPM 01, EEPE");
    run_to(&mut chip, 70 + 57_600 + 10);
    assert_eq!(chip.core().data(0x3f), 0x10, "EEPM 01");
    assert_eq!(chip.core().eeprom()[0], 0xff, "erased");
}

#[test]
fn a_power_on_reset_during_an_eeprom_write_is_an_error() {
    // VCC below VPOT from tick 1000, while the write runs (answer 5 of the 7g2a plan).
    let mut chip = powered(&writes_the_eeprom_once(), FAST, MHZ16);
    chip.set_input(POR_INPUT, false, 1000);
    let error = chip
        .run(2000)
        .expect_err("a power-on reset during the write");
    let text = error.to_string();
    assert!(
        text.contains("power-on reset") && text.contains("EEPROM") && text.contains("§8.4.2"),
        "{text}"
    );
    // The datasheet is silent on it, and no instruction did it.
    assert!(
        matches!(error, simf_avr::AvrError::Unspecified { .. })
            && !text.contains("does not allow")
            && !text.contains("at the instruction"),
        "{text}"
    );
    // After the write's end, a power-on reset is fine.
    let mut chip = powered(&writes_the_eeprom_once(), FAST, MHZ16);
    chip.set_input(POR_INPUT, false, 66 + 108_800 + 10);
    chip.set_input(POR_INPUT, true, 66 + 108_800 + 1000);
    run_to(&mut chip, 66 + 108_800 + 2000);
    assert_eq!(
        chip.core().eeprom()[0],
        0x5a,
        "the EEPROM keeps its contents"
    );
}

#[test]
fn with_ckdiv8_the_first_read_is_at_the_falling_edge_before_the_start() {
    // lfuse 0x40: an external clock divided by 8 from reset, T0 = 40; the first IN reads
    // PIND as latched at 32. PD2 rises at 36: it reads low, however the runs are cut.
    let fuses = Fuses { low: 0x40, ..FAST };
    let program = program(&[&[in_(17, PIND)], &sleep_idle()]);
    for cuts in [&[100][..], &[40, 100], &[38, 40, 100]] {
        let mut chip = powered(&program, fuses, MHZ16);
        chip.set_input(index(Pin::d(2)), true, 36);
        for &until in cuts {
            run_to(&mut chip, until);
        }
        assert_eq!(chip.core().register(17) & 4, 0, "runs to {cuts:?}");
    }
}
