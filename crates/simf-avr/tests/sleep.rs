//! Sleeping with time passing (DS40002061B §10): Idle until an interrupt, the wake-up
//! (four cycles, then four to enter the interrupt, §10.1), and what the scheduler is
//! told while it sleeps.

mod common;

use common::circuit::*;
use common::*;
use simf_avr::{AvrError, BOD_INPUT, Config, Pin, Program};
use simf_core::Transient;
use simf_core::waveform::SourceValue;
use simf_mcu::{Drive, Mcu, Speculation, Ticks};

/// From T0 = 40: JMP to main (to 46); main enables the interrupt `enable` (three
/// stores), sets SE and sleeps; the handler at `vector` toggles PB5 and returns.
fn sleeper(enable: &[[u16; 3]], vector: usize) -> Program {
    let mut main = vec![sbi(DDRB, 5)];
    for words in enable {
        main.extend(words);
    }
    main.extend(put(SMCR, 1));
    main.extend([sei(), sleep(), rjmp(-2)]);
    layout(&main, &[(vector, &[sbi(PINB, 5), reti()])])
}

/// INT0 on falling edges.
fn int0() -> Program {
    sleeper(&[store(EICRA, 0b10), put_3(EIMSK, 1)], 1)
}

/// `ldi r16, value`, `out address, r16`, and a NOP: three words, three cycles.
fn put_3(address: u8, value: u8) -> [u16; 3] {
    let [a, b] = put(address, value);
    [a, b, nop()]
}

/// Main from tick 46: SBI DDRB (to 50), two stores (to 62), LDI and OUT SMCR (to 66),
/// SEI (68), SLEEP (70): asleep from 70.
const ASLEEP: u64 = 70;

#[test]
fn time_passes_asleep_until_int0_wakes_it() {
    let mut chip = powered(&int0(), FAST, MHZ16);
    let pb5 = Pin::b(5);
    assert_eq!(run_to(&mut chip, 100), [change(50, pb5, Drive::Low)]);
    // Asleep, with nothing to wake it: time passes, and it has read up to there.
    assert_eq!(chip.now(), 100);
    assert_eq!(chip.next_step(), None);
    assert_eq!(chip.earliest_input(), 100);
    assert!(run_to(&mut chip, 5000).is_empty());
    assert_eq!(chip.now(), 5000);
    // PD2 falls at tick 6000: latched at 6001, INTF0 at 6006, where it wakes; four
    // cycles to wake and four to enter (6022), then SBI PINB ends at 6026.
    let pd2 = index(Pin::d(2));
    chip.set_input(pd2, true, 5500);
    chip.set_input(pd2, false, 6000);
    assert_eq!(chip.next_step(), Some(6006));
    assert!(run_to(&mut chip, 6006).is_empty());
    assert_eq!(chip.now(), 6006);
    assert_eq!(run_to(&mut chip, 7000), [change(6026, pb5, Drive::High)]);
    // Back asleep after RETI and the RJMP to SLEEP.
    assert_eq!(chip.next_step(), None);
    assert!(chip.core().is_sleeping());
}

#[test]
fn a_pin_change_wakes_it() {
    // PCINT0 (PB0): vector 3.
    let program = sleeper(&[store(PCICR, 1), store(PCMSK0, 1)], 3);
    let mut chip = powered(&program, FAST, MHZ16);
    let pb0 = index(Pin::b(0));
    chip.set_input(pb0, true, 1001);
    // Latched at 1001, PCIF0 at 1006; PB5 toggles at 1026.
    assert_eq!(
        chip.next_step(),
        Some(FAST_START),
        "in reset until it starts"
    );
    run_to(&mut chip, ASLEEP + 2);
    assert_eq!(chip.next_step(), Some(1006));
    assert_eq!(
        run_to(&mut chip, 2000),
        [change(1026, Pin::b(5), Drive::High)]
    );
}

#[test]
fn a_reset_while_it_sleeps_acts_at_its_moment() {
    // RESET low from tick 1000: PB5 floats at 1080, exactly, while it sleeps.
    let mut chip = powered(&int0(), FAST, MHZ16);
    chip.set_input(0, false, 1000);
    run_to(&mut chip, 200);
    assert_eq!(chip.next_step(), Some(1080));
    assert_eq!(
        run_to(&mut chip, 2000),
        [change(1080, Pin::b(5), FLOATS)][..]
    );
    assert_eq!(chip.next_step(), None, "held in reset");
}

#[test]
fn in_the_chip_power_down_wakes_after_the_crystals_start_up() {
    // A crystal with no time-out (lfuse 0xDF: CKSEL 1111, SUT 01): 16K CK from reset and
    // from Power-down (Table 9-4). Main sets PB5 an output (its change 10 ticks after the
    // start), the watchdog's interrupt (16 ms from the store's end, 6 ticks later), SMCR,
    // SEI, SLEEP; the handler toggles PB5 (an SBI ending 20 ticks after the wake's edge).
    // Idle: the time-out's edge; Power-down: 16K CK (32768 ticks) later.
    let fuses = simf_avr::Fuses {
        low: 0xdf,
        high: 0xdf,
        extended: 0xfd,
    };
    for (smcr, after) in [(0b001, 512026), (0b101, 512026 + 32768)] {
        let main = [
            &[sbi(DDRB, 5)][..],
            &store(0x60, 0x40),
            &put(SMCR, smcr),
            &[sei(), sleep(), rjmp(-2)],
        ]
        .concat();
        let program = layout(&main, &[(6, &[sbi(PINB, 5), reti()])]);
        let mut chip = powered(&program, fuses, MHZ16);
        assert_eq!(chip.setup().start_up.from_power_down, 16384);
        let changes = run_to(&mut chip, 2_000_000);
        let low = changes[0].ticks;
        assert_eq!(
            changes[..2],
            [
                change(low, Pin::b(5), Drive::Low),
                change(low + after, Pin::b(5), Drive::High)
            ],
            "SMCR {smcr:03b}"
        );
    }
}

/// PB5 an output, the watchdog's interrupt, Power-down, MCUCR's BODS and BODSE, then
/// `bods` (BODS: the sequence's second store), SEI, SLEEP; the handler toggles PB5.
fn bods_sleeper(bods: u8) -> Program {
    bods_sleeper_in(0b101, bods)
}

/// As [`bods_sleeper`], with SMCR `smcr`.
fn bods_sleeper_in(smcr: u8, bods: u8) -> Program {
    let main = [
        &[sbi(DDRB, 5)][..],
        &store(0x60, 0x40),
        &put(SMCR, smcr),
        &put(MCUCR, 0x60),
        &put(MCUCR, bods),
        &[sei(), sleep(), rjmp(-2)],
    ]
    .concat();
    layout(&main, &[(6, &[sbi(PINB, 5), reti()])])
}

#[test]
fn in_the_chip_the_bod_turned_off_misses_a_brown_out_until_the_wake() {
    // FAST: the external clock (6 CK from Power-down) and the BOD on. PB5 goes low at
    // `low`; the time-out comes at low + 512006, the handler's SBI ends 20 ticks after the
    // CPU clock runs again. With BODS that is 60 µs (1920 ticks) after the time-out, the
    // BOD off until then (C8); without, 6 CK (12 ticks).
    let floats = Drive::Input { pull_up: false };
    let run = |bods: u8, fuses, below: &[(Ticks, bool)]| {
        let mut chip = powered(&bods_sleeper(bods), fuses, MHZ16);
        for &(t, high) in below {
            chip.set_input(BOD_INPUT, high, t);
        }
        run_to(&mut chip, 1_000_000)
    };
    let woken = |changes: &[simf_mcu::Change], after: Ticks| {
        let low = changes[0].ticks;
        assert_eq!(
            changes[..2],
            [
                change(low, Pin::b(5), Drive::Low),
                change(low + after, Pin::b(5), Drive::High)
            ]
        );
    };
    // VCC below VBOT for 10 µs, from tick 100 000, as the chip sleeps: the BOD is off and
    // misses it.
    let dip = [(100_000, false), (100_320, true)];
    woken(&run(0x40, FAST, &dip), 512006 + 1920 + 20);
    // Without BODS it resets the chip after tBOD (2 µs, 64 ticks): PB5 floats.
    let changes = run(0, FAST, &dip);
    assert_eq!(
        changes[1],
        change(100_064, Pin::b(5), floats),
        "{changes:?}"
    );
    // Below VBOT from 100 000 on: the BOD, on again as the CPU clock runs, resets the
    // chip there, before the handler.
    let changes = run(0x40, FAST, &dip[..1]);
    let low = changes[0].ticks;
    assert_eq!(
        changes[1],
        change(low + 512006 + 1920, Pin::b(5), floats),
        "{changes:?}"
    );
    // With the BOD fuse off there is no BOD to turn off: the wake-up takes 6 CK.
    woken(&run(0x40, FAST_NO_BOD, &[]), 512006 + 12 + 20);
    // In Idle and ADC Noise Reduction BODS does not turn the BOD off (Table 10-1): the
    // dip resets the chip.
    for smcr in [0b001, 0b011] {
        let mut chip = powered(&bods_sleeper_in(smcr, 0x40), FAST, MHZ16);
        for &(t, high) in &dip {
            chip.set_input(BOD_INPUT, high, t);
        }
        let changes = run_to(&mut chip, 200_000);
        assert_eq!(
            changes[1],
            change(100_064, Pin::b(5), floats),
            "SMCR {smcr:03b}: {changes:?}"
        );
    }
}

#[test]
fn a_reset_ends_the_sleep_whose_bods_turned_the_bod_off() {
    // Asleep with the BOD off (BODS), RESET low from 100 000 to 100 100: the chip resets
    // at 100 080 (tRST), PB5 floats, and the start-up counts from 100 100; PB5 is an
    // output again 10 ticks after the start, at 100 150. The BOD is on from the reset
    // (C8): VCC below VBOT from 100 100 to 100 420 resets the chip at 100 164 (tBOD),
    // and it starts again 40 ticks after VCC is back: PB5 low at 100 470.
    let floats = Drive::Input { pull_up: false };
    let mut chip = powered(&bods_sleeper(0x40), FAST, MHZ16);
    chip.set_input(0, false, 100_000);
    chip.set_input(0, true, 100_100);
    chip.set_input(BOD_INPUT, false, 100_100);
    chip.set_input(BOD_INPUT, true, 100_420);
    let changes = run_to(&mut chip, 200_000);
    assert_eq!(
        changes[1..],
        [
            change(100_080, Pin::b(5), floats),
            change(100_150, Pin::b(5), Drive::Low),
            change(100_164, Pin::b(5), floats),
            change(100_470, Pin::b(5), Drive::Low),
        ],
        "{changes:?}"
    );
}

/// The INT0 sleeper in a circuit: PD2 falls at 1 ms through 10 kΩ and 1 nF.
fn asleep_in_a_circuit(speculation: Speculation) -> (simf_mcu::Activity, usize) {
    let button = Load::Source {
        value: pwl(&[(0.0, 5.0), (1e-3, 5.0), (1.000001e-3, 0.0)]),
        ohms: 10e3,
        farads: 1e-9,
    };
    let mut bench = bench(
        &int0(),
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        None,
        &[(Pin::d(2), button), (Pin::b(5), Load::Resistor(1e3))],
        Some(speculation),
    );
    let tran = bench.sim.transient(&Transient::new(0.0, 2e-3)).unwrap();
    (snapshot(&bench.activity), times(&tran).len())
}

#[test]
fn without_speculation_it_takes_few_steps_while_asleep() {
    // Asleep from 70 ticks to the fall, then after the handler: the solver is not
    // stepped at its clock in between, as `next_step` gives no wake.
    let (off, points) = asleep_in_a_circuit(Speculation::Off);
    let (ahead, _) = asleep_in_a_circuit(Speculation::default_for(2));
    assert_eq!(off.changes, ahead.changes);
    assert_eq!(off.inputs, ahead.inputs);
    assert_eq!(changes_of(&off, Pin::b(5)).len(), 2, "{off:?}");
    assert!(points < 400, "{points} points");
}

#[test]
fn moving_the_interrupt_vectors_is_not_modeled() {
    // MCUCR's IVCE (then IVSEL) would move the vectors to the boot section.
    let program = program(&[&put(MCUCR, 1), &sleep_idle()]);
    let mut chip = powered(&program, FAST, MHZ16);
    let e = chip.run(1000).unwrap_err();
    assert!(matches!(e, AvrError::NotModeled { .. }), "{e}");
    assert!(e.to_string().contains("IVSEL"), "{e}");
}

#[test]
fn a_wake_at_the_limit_waits_for_the_next_run() {
    // Divided by 8 (CLKPS written at tick 62: cycles end at 64, 88, then every 16), INT0
    // on a low level. PD2 falls at 1000, latched at the falling edge 1008: the request
    // wakes it at the rising edge 1016. Run to 1016, it is still asleep there; the
    // interrupt starts on the next run (eight cycles of 16 ticks), and SBI PINB ends at
    // 1176.
    let mut main = vec![sbi(DDRB, 5)];
    main.extend(store(CLKPR, 0x80));
    main.extend(store(CLKPR, 0x03));
    main.extend(put_3(EIMSK, 1));
    main.extend(put(SMCR, 1));
    main.extend([sei(), sleep(), rjmp(-2)]);
    let program = layout(&main, &[(1, &[sbi(PINB, 5), reti()])]);
    let mut chip = powered(&program, FAST, MHZ16);
    let pd2 = index(Pin::d(2));
    chip.set_initial_input(pd2, true);
    chip.set_input(pd2, false, 1000);
    run_to(&mut chip, 900);
    assert_eq!(chip.next_step(), Some(1016));
    assert!(run_to(&mut chip, 1016).is_empty());
    assert_eq!(chip.now(), 1016);
    assert!(chip.core().is_sleeping());
    assert_eq!(
        run_to(&mut chip, 1200),
        [change(1176, Pin::b(5), Drive::High)]
    );
}
