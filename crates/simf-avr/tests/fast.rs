//! The chip's fast path: plain instructions run back to back while nothing but the CPU
//! can act. It must change nothing but the time a run takes, so each test here runs the
//! same program twice, with it and without it, and compares the two chips as they go:
//! registers, memory, I/O registers, clock, pins, warnings, serial events and errors.

mod common;

use common::circuit::*;
use common::*;
use simf_avr::model::Model;
use simf_avr::{
    Atmega328p, Atmega2560, AvrChip, Config, FLASH_BYTES_2560, Fuses, POR_INPUT, Pin, PortId,
    Program,
};
use simf_mcu::{Change, Mcu, Ticks};

/// A small generator of repeatable random numbers (xorshift64*).
///
/// `mega`: the programs it makes are an ATmega2560's: past its first 64 K words, with its
/// vectors, and off its extended I/O registers (0x100 to 0x1ff), which are SRAM on an
/// ATmega328P.
struct Rng {
    state: u64,
    mega: bool,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1,
            mega: false,
        }
    }

    /// The word address where a program's `main` starts.
    fn base(&self) -> u32 {
        if self.mega { 0x1_0100 } else { 0x40 }
    }

    /// Below `n`.
    fn below(&mut self, n: u64) -> u64 {
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        (self.state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) % n
    }

    fn byte(&mut self) -> u8 {
        self.below(256) as u8
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u64) as usize]
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

/// What a chip showed the scheduler, and the error that stopped it.
#[derive(Debug, Default, PartialEq)]
struct Shown {
    changes: Vec<Change>,
    warnings: Vec<(Ticks, String)>,
    events: Vec<(Ticks, String)>,
    error: Option<String>,
}

/// Runs `chip` to `until` as a scheduler does: taking its changes at each stop, giving
/// the ADC's samples `volts`.
fn advance<M: Model>(chip: &mut AvrChip<M>, until: Ticks, volts: f64) -> Shown {
    advance_wired(chip, until, volts, &mut Wires::default())
}

/// The lines a chip reads back what it drives on: each with a pull-up, and with something
/// outside that may hold it low.
#[derive(Clone, Default)]
struct Wires {
    /// Each one's input, and whether the chip and the outside pull it low.
    lines: Vec<(usize, bool, bool)>,
}

/// [`advance`], with those lines: each follows the chip two ticks later, or at the first
/// tick the chip still takes.
fn advance_wired<M: Model>(
    chip: &mut AvrChip<M>,
    until: Ticks,
    volts: f64,
    wires: &mut Wires,
) -> Shown {
    let mut shown = Shown::default();
    loop {
        let result = chip.run(until);
        let known = shown.changes.len();
        chip.take_changes(&mut shown.changes);
        for change in &shown.changes[known..] {
            let mut lines = wires.lines.iter_mut();
            if let Some((input, own, outside)) = lines.find(|(k, _, _)| *k == change.pin) {
                *own = change.drive == simf_mcu::Drive::Low;
                let at = (change.ticks + 2).max(chip.earliest_input());
                chip.set_input(*input, !*own && !*outside, at);
            }
        }
        chip.take_warnings(&mut shown.warnings);
        chip.take_events(&mut shown.events);
        if let Err(e) = result {
            shown.error = Some(e.to_string());
            return shown;
        }
        if chip.now() >= until {
            return shown;
        }
        if let Some(at) = chip.sample_needed()
            && at <= chip.now()
        {
            // AVCC and AREF after the inputs.
            let inputs = if is_mega(chip) { 16 } else { 6 };
            let mut v = vec![volts; inputs + 2];
            v[inputs..].fill(5.0);
            chip.set_sample(at, &v);
        }
    }
}

/// Whether it is an ATmega2560, by its pins.
fn is_mega<M: Model>(chip: &AvrChip<M>) -> bool {
    chip.inputs() > INPUTS
}

/// The two chips are in the same state (`all`: SRAM too).
fn same<M: Model>(fast: &AvrChip<M>, slow: &AvrChip<M>, all: bool, what: &str) {
    let (f, s) = (fast.core(), slow.core());
    let clock = |c: &AvrChip<M>| {
        let core = c.core();
        (c.now(), core.cycle(), core.pc(), core.is_sleeping())
    };
    assert_eq!(clock(fast), clock(slow), "{what}: ticks, cycle, PC, asleep");
    assert_eq!(
        fast.earliest_input(),
        slow.earliest_input(),
        "{what}: the first input it takes"
    );
    assert_eq!(fast.next_step(), slow.next_step(), "{what}: the next step");
    let end = match (all, is_mega(fast)) {
        (true, true) => 0x2200,
        (true, false) => 0x900,
        (false, _) => 0x100,
    };
    for a in 0..end {
        assert_eq!(f.data(a), s.data(a), "{what}: data address {a:#05x}");
    }
}

/// `program` on a chip whose pins read high where a sketch's circuit pulls them up.
fn chip(program: &Program, fuses: Fuses) -> Atmega328p {
    let mut chip = powered(program, fuses, MHZ16);
    for pin in [Pin::c(4), Pin::c(5), Pin::d(0), Pin::d(2)] {
        chip.set_initial_input(index(pin), true);
    }
    chip
}

/// The chip's inputs, the comparison of AIN0 with AIN1 among them.
const INPUTS: usize = 39;
const COMPARE: usize = 25;

/// How a pair of chips is driven.
struct Drive<'a> {
    /// Where it ends.
    until: Ticks,
    /// The longest slice.
    slice: Ticks,
    /// The inputs changed at random, one about every so many slices.
    inputs: &'a [usize],
    every: u64,
}

/// Runs `chip` with and without the fast path in the same random slices, with the same
/// random inputs, comparing them after each; returns the fast one.
fn compare<M: Model>(chip: &AvrChip<M>, seed: u64, drive: &Drive<'_>, what: &str) -> AvrChip<M> {
    compare_wired(chip, seed, drive, &[], what)
}

/// [`compare`], with the inputs `wired` reading back what the chip drives there.
fn compare_wired<M: Model>(
    chip: &AvrChip<M>,
    seed: u64,
    drive: &Drive<'_>,
    wired: &[usize],
    what: &str,
) -> AvrChip<M> {
    let mut fast = chip.clone();
    let mut slow = chip.clone();
    let mut fast_wires = Wires {
        lines: wired.iter().map(|&k| (k, false, false)).collect(),
    };
    let mut slow_wires = fast_wires.clone();
    slow.set_fast(false);
    let mut rng = Rng::new(seed);
    let mut levels = vec![true; chip.inputs()];
    let mut slices = 0;
    while fast.now() < drive.until {
        let until = fast.now() + 1 + rng.below(drive.slice);
        let volts = 5.0 * rng.below(1000) as f64 / 1000.0;
        if !drive.inputs.is_empty() && rng.one_in(drive.every) {
            let input = rng.pick(drive.inputs);
            // From the first tick it still takes one to some way ahead.
            let first = fast.earliest_input();
            let at = first + rng.below(until + 40 - first.min(until));
            levels[input] = !levels[input];
            for (chip, wires) in [(&mut fast, &mut fast_wires), (&mut slow, &mut slow_wires)] {
                let mut level = levels[input];
                if let Some((_, own, outside)) =
                    wires.lines.iter_mut().find(|(k, _, _)| *k == input)
                {
                    *outside = !level;
                    level &= !*own;
                }
                chip.set_input(input, level, at);
            }
        }
        let f = advance_wired(&mut fast, until, volts, &mut fast_wires);
        let s = advance_wired(&mut slow, until, volts, &mut slow_wires);
        let place = format!("{what}, seed {seed}, slice {slices} to tick {until}");
        assert_eq!(f, s, "{place}");
        if f.error.is_some() {
            break;
        }
        slices += 1;
        same(&fast, &slow, slices % 16 == 0, &place);
    }
    same(&fast, &slow, true, what);
    assert_eq!(slow.fast_cycles(), 0);
    fast
}

fn sketch(path: &str) -> Program {
    let path = format!("{}/../../tests/sketches/{path}", env!("CARGO_MANIFEST_DIR"));
    Program::from_hex(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

const SKETCHES: [&str; 8] = [
    "analog/analog.hex",
    "blink/blink.hex",
    "button/button.hex",
    "echo/echo.hex",
    "fade/fade.hex",
    "sleep/sleep.hex",
    "twi/master.hex",
    "twi/slave.hex",
];

/// 1 ms in ticks at 16 MHz.
const MS: Ticks = 32_000;

#[test]
fn every_sketch_runs_the_same() {
    for (k, path) in SKETCHES.into_iter().enumerate() {
        let chip = chip(&sketch(path), FAST);
        compare(
            &chip,
            k as u64 + 1,
            &Drive {
                until: 200 * MS,
                slice: 5000,
                inputs: &[],
                every: 1,
            },
            path,
        );
    }
}

/// The I/O registers the random programs read and write.
const REGISTERS: [u16; 58] = [
    0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x2b, // the ports
    0x35, 0x36, 0x37, 0x3b, 0x3c, 0x3d, // TIFRn, PCIFR, EIFR, EIMSK
    0x3e, 0x3f, 0x40, 0x41, 0x42, // GPIOR0, EECR, EEDR, EEARL, EEARH
    0x43, 0x44, 0x45, 0x46, 0x47, 0x48, // GTCCR, Timer0
    0x4c, 0x4d, 0x4e, 0x50, // SPI, ACSR
    0x54, 0x5f, 0x64, // MCUSR, SREG, PRR
    0x68, 0x69, 0x6b, 0x6c, 0x6d, 0x6e, 0x6f, 0x70, // interrupt masks
    0x78, 0x79, 0x7a, 0x7b, 0x7c, // the ADC
    0x80, 0x81, 0x84, 0x85, 0x86, 0x88, 0x89, // Timer1
    0xb0, 0xb1, 0xb2, 0xb3, // Timer2
    0xc1, // UCSR0B
];

/// One random instruction (or a few that belong together) that leaves the program
/// running: forward skips and branches only, calls to the routine at `routine`.
fn random_instruction(rng: &mut Rng, words: &mut Vec<u16>, routine: u32) {
    let (d, r) = (rng.below(26) as u8, rng.below(32) as u8);
    let high = 16 + rng.below(10) as u8;
    let k = rng.byte();
    let sram = if rng.mega { 0x200 } else { 0x100 };
    let bit = rng.below(8) as u8;
    let low_io = rng.pick(&[3u8, 5, 6, 9, 0x0b, 0x15, 0x16, 0x17, 0x1b, 0x1c, 0x1e, 0x1f]);
    match rng.below(44) {
        0 => words.push(add(d, r)),
        1 => words.push(adc(d, r)),
        2 => words.push(sub(d, r)),
        3 => words.push(sbc(d, r)),
        4 => words.push(and(d, r)),
        5 => words.push(eor(d, r)),
        6 => words.push(cp(d, r)),
        7 => words.push(cpc(d, r)),
        8 => words.push(mul(d, r)),
        9 => words.push(subi(high, k)),
        10 | 11 => words.push(ldi(high, k)),
        12 => words.push(cpi(high, k)),
        13 => words.push(adiw(24, k & 63)),
        14 => words.push(com(d)),
        15 => words.push(ror(d)),
        16 => words.push(dec(d)),
        17 => words.push(bst(d, bit)),
        18 => words.push(bld(d, bit)),
        // A skip over an instruction of one word or of two.
        19 => words.push(cpse(d, r)),
        20 => words.push(sbrc(r, bit)),
        21 => words.push(sbrs(r, bit)),
        22 => words.extend([brbs(bit & 7, 2), nop(), inc(d)]),
        23 => words.extend([brbc(bit & 7, 1), inc(d)]),
        24 => words.extend([push(r), pop(d)]),
        25 => words.extend(call(routine)),
        26 => words.extend([ldi(30, k), ldi(31, k & 0x3f), lpm_z(d, true)]),
        27 => words.extend(lds(d, sram + 8 * u16::from(k))),
        28 => words.extend(sts(sram + 8 * u16::from(k), r)),
        29 => words.push(ld(d, P::X, rng_mode(k))),
        30 => words.push(st(P::X, rng_mode(k), r)),
        31 => words.push(ldd(d, P::Y, k & 63)),
        32 => words.push(std(P::Y, k & 63, r)),
        // X or Y somewhere else, the I/O registers' space and SRAM's end among it.
        33 => {
            let (low, page) = (k, rng.pick(&[0u8, if rng.mega { 3 } else { 1 }, 2, 5, 7]));
            let low = if page == 0 { 0x20 + (low & 0x1f) } else { low };
            let at = rng.pick(&[26, 28]);
            // (A pointer to the ports only: a store elsewhere could stop the program.)
            let low = if page == 0 { 0x23 + low % 9 } else { low };
            words.extend([ldi(at, low), ldi(at + 1, page)]);
        }
        34 => words.push(sbic(low_io, bit)),
        35 => words.push(sbis(low_io, bit)),
        36 => words.push(rng.pick(&[sbi(low_io, bit), cbi(low_io, bit)])),
        37 | 38 => words.extend(lds(d, rng.pick(&REGISTERS))),
        39 => words.extend(sts(rng.pick(&REGISTERS), r)),
        40 => words.push(rng.pick(&[sei(), sei(), cli()])),
        41 => words.push(in_(d, rng.pick(&[0x3f, 0x3d, 0x3e, 0x15, 0x26]))),
        // SREG written, as the end of every critical section of the Arduino library.
        42 => words.extend([ldi(high, k | 0x80), out(0x3f, high)]),
        _ => words.push(nop()),
    }
}

fn rng_mode(k: u8) -> M {
    match k % 3 {
        0 => M::Plain,
        1 => M::Inc,
        _ => M::Dec,
    }
}

/// A random program: the timers' interrupts on, a loop of random instructions, handlers
/// that count.
fn random_program(rng: &mut Rng) -> Program {
    random_program_with(rng, &[], &[])
}

/// [`random_program`] that starts with `first` and does `each` in every round.
fn random_program_with(rng: &mut Rng, first: &[u16], each: &[u16]) -> Program {
    let mut main = first.to_vec();
    // Timer0 as millis(), Timer1 and Timer2 quick, at random prescalers.
    for (address, value) in [
        (0x6e, rng.byte() & 7),
        (0x6f, rng.byte() & 0x27),
        (0x70, rng.byte() & 7),
        (0x47, rng.byte()),
        (0x88, 40 + rng.byte() / 2),
        (0xb3, rng.byte()),
        (0x44, rng.pick(&[0x03, 0x00, 0xa3, 0x42])),
        (0x45, rng.pick(&[1, 2, 3, 4])),
        (0x81, rng.pick(&[0x09, 0x0a, 0x0b, 0x01, 0xc2])),
        (0xb0, rng.pick(&[0x03, 0x00, 0x42])),
        (0xb1, rng.pick(&[1, 2, 3, 4])),
        (0x24, rng.byte()),
        (0x2a, rng.byte() & 0xfa),
    ] {
        main.extend(store(address, value));
    }
    main.extend([ldi(26, 0), ldi(27, 2), ldi(28, 0), ldi(29, 3)]);
    main.push(if rng.one_in(6) { cli() } else { sei() });
    // The routine the calls reach, jumped over.
    main.extend([rjmp(3), inc(20), push(20), pop(21)]);
    main.push(ret());
    let base = rng.base();
    let routine = base + main.len() as u32 - 4;
    // (`rjmp 3` lands on RET: one more word over it.)
    let at = main.len() - 5;
    main[at] = rjmp(4);
    let top = main.len();
    // The stack back near SRAM's end, the pointers in its middle.
    main.extend([ldi(18, 0xf0), ldi(19, 8), out(0x3d, 18), out(0x3e, 19)]);
    main.extend([ldi(27, 2), ldi(29, 3)]);
    for _ in 0..rng.below(120) + 10 {
        random_instruction(rng, &mut main, routine);
    }
    // (After a last skip.)
    main.extend([nop(), nop()]);
    main.extend(each);
    // Two NOPs for a last skip to land on.
    main.extend([nop(), nop()]);
    main.extend(jmp(base + top as u32));
    // The timers' vectors have two words each: they jump to a handler after `main`.
    let handler = base + main.len() as u32;
    main.extend([
        push(16),
        in_(16, 0x3f),
        push(16),
        lds(16, 0x7f0)[0],
        0x7f0,
        inc(16),
        sts(0x7f0, 16)[0],
        0x7f0,
        pop(16),
        out(0x3f, 16),
        pop(16),
        reti(),
    ]);
    let jump = jmp(handler);
    if rng.mega {
        // Reset jumps to `main`; the 56 interrupts of Table 14-1, to the handler.
        let mut words = vec![nop(); FLASH_BYTES_2560 / 2];
        words[..2].copy_from_slice(&jmp(base));
        for vector in 1..57 {
            words[2 * vector..][..2].copy_from_slice(&jump);
        }
        words[base as usize..][..main.len()].copy_from_slice(&main);
        return Program::from_words_in(&words, FLASH_BYTES_2560);
    }
    let handlers: Vec<(usize, &[u16])> = (1..26).map(|v| (v, &jump[..])).collect();
    layout(&main, &handlers)
}

#[test]
fn random_programs_run_the_same() {
    let mut cycles = 0;
    let mut fast = 0;
    for seed in 1..=300 {
        let program = random_program(&mut Rng::new(seed));
        let ran = compare(
            &chip(&program, FAST),
            seed,
            &Drive {
                until: 60_000,
                slice: if seed % 3 == 0 { 20 } else { 2000 },
                inputs: &[],
                every: 1,
            },
            "random program",
        );
        cycles += ran.core().cycle();
        fast += ran.fast_cycles();
    }
    // (Else they compare nothing.)
    assert!(cycles > 300 * 15_000, "only {cycles} cycles ran");
    assert!(fast * 4 > cycles, "{fast} of {cycles} cycles were fast");
}

#[test]
fn random_programs_run_the_same_on_a_mega() {
    let (mut cycles, mut fast) = (0, 0);
    for seed in 1..=300 {
        let mut rng = Rng::new(seed);
        rng.mega = true;
        let program = random_program(&mut rng);
        let config = Config {
            fuses: Fuses {
                // An external clock with the shortest start-up (CKSEL = 0000, SUT = 00).
                low: 0xc0,
                ..Fuses::MEGA
            },
            ..Config::mega()
        };
        let mut chip = Atmega2560::new(&program, config).unwrap();
        // VCC up, RESET high and the pins pulled up.
        for input in 0..chip.inputs() {
            chip.set_initial_input(input, true);
        }
        let drive = Drive {
            until: 60_000,
            slice: if seed % 3 == 0 { 20 } else { 2000 },
            inputs: &[],
            every: 1,
        };
        let ran = compare(&chip, seed, &drive, "random program on a Mega");
        cycles += ran.core().cycle();
        fast += ran.fast_cycles();
    }
    // (Else they compare nothing.)
    assert!(cycles > 300 * 15_000, "only {cycles} cycles ran");
    assert!(fast * 4 > cycles, "{fast} of {cycles} cycles were fast");
}

#[test]
fn divided_clocks_and_timer2_on_its_own_clock_run_the_same() {
    const CLKPR: u16 = 0x61;
    const ASSR: u16 = 0xb6;
    let divide = |by: u8| [store(CLKPR, 0x80), store(CLKPR, by)].concat();
    let mut fast = 0;
    for seed in 1..=120 {
        let mut rng = Rng::new(1000 + seed);
        // CKDIV8 programmed; the clock changed in each round; Timer2 on TOSC1's crystal
        // or clock.
        let fuses = Fuses {
            low: if seed % 3 == 0 { 0x40 } else { 0xC0 },
            ..FAST
        };
        let first = store(ASSR, rng.pick(&[0, 0x20, 0x20, 0x60]));
        let each = if seed % 2 == 0 {
            [divide(rng.pick(&[0, 1, 2])), divide(rng.pick(&[1, 3]))].concat()
        } else {
            Vec::new()
        };
        let program = random_program_with(&mut rng, &first, &each);
        let ran = compare(
            &chip(&program, fuses),
            seed,
            &Drive {
                until: 300_000,
                slice: if seed % 5 == 0 { 100 } else { 9000 },
                inputs: &[index(Pin::b(6))],
                every: 2,
            },
            "clocks",
        );
        fast += ran.fast_cycles();
    }
    assert!(fast > 120 * 5000, "{fast} fast cycles");
}

#[test]
fn programs_that_sleep_with_work_under_way_run_the_same() {
    // Each round starts a conversion and sleeps, in any of the modes: a pin's change, a timer or
    // the end of the conversion wakes it, with captures and the comparator's changes on their way.
    let inputs = [index(Pin::b(0)), index(Pin::d(2)), COMPARE];
    let (mut whole, mut deep) = (0, 0);
    for seed in 1..=200 {
        let mut rng = Rng::new(5000 + seed);
        // PCICR and PCMSK0 to 2; ACSR with its interrupt, ADMUX.
        let first = [
            store(0x68, 7),
            store(0x6b, 1),
            store(0x6d, 4),
            store(0x50, rng.pick(&[0x08, 0x0c, 0x80])),
            store(0x7c, 0x40),
        ]
        .concat();
        // SE with idle, noise reduction, power-down, power-save or standby (SM2:0).
        let mode = rng.pick(&[0, 1, 2, 2, 3, 6]);
        let each = [
            store(0x7a, 0xc0 | rng.pick(&[0x08, 0]) | rng.below(8) as u8).to_vec(),
            put(0x33, mode << 1 | 1).to_vec(),
            vec![nop(); rng.below(30) as usize],
            vec![sei(), sleep()],
        ]
        .concat();
        let program = random_program_with(&mut rng, &first, &each);
        let drive = Drive {
            until: 200_000,
            slice: if seed % 3 == 0 { 100 } else { 4000 },
            inputs: &inputs,
            every: 1 + seed % 3,
        };
        let ran = compare(&chip(&program, FAST), seed, &drive, "sleeper");
        whole += u32::from(ran.now() >= 200_000);
        deep += u32::from(mode >= 2 && ran.core().cycle() < 50_000);
    }
    // (Else they compare nothing.)
    assert!(
        whole > 150 && deep > 50,
        "{whole} ran to their end, {deep} slept"
    );
}

/// Where a [`busy_program`] notes that a USART's receive interrupt has run, and the two-wire
/// interface's: not 0 from then on.
const SERVED: [u16; 2] = [0x7f2, 0x7f3];

/// Counts the interrupts of [`SERVED`] that ran on `chip`.
fn served<M: Model>(chip: &AvrChip<M>, all: &mut [u32; 2]) {
    for (count, address) in all.iter_mut().zip(SERVED) {
        *count += u32::from(chip.core().data(address) != 0);
    }
}

/// A program that keeps every peripheral at work: the two-wire interface as a master and a
/// slave, the USARTs, SPI, the PWM of the timers, the ADC and the ports, in a random order
/// of random settings, with loops that wait for them and interrupts that serve them.
fn busy_program(rng: &mut Rng) -> Program {
    /// Counts the timers' interrupts: every wait below ends when it comes round.
    const COUNT: u16 = 0x7f0;
    let mega = rng.mega;
    // Each USART's first register, and its three vectors'.
    let usarts: &[(u16, usize)] = if mega {
        &[(0xc0, 25), (0xc8, 36), (0xd0, 51), (0x130, 54)]
    } else {
        &[(0xc0, 18)]
    };
    let (spi, twi) = if mega { (24, 39) } else { (17, 24) };
    let mut main = Vec::new();
    main.extend([ldi(18, 0xf0), ldi(19, 8), out(0x3d, 18), out(0x3e, 19)]);
    // The pins of the serial interfaces and of the PWM, outputs in part.
    for (address, value) in [
        (0x24, rng.byte() & 0x2f),
        (0x2a, rng.byte() & 0x6a),
        (0x25, rng.byte()),
        (0x2b, rng.byte()),
        (0x6e, 1),
        (0x44, rng.pick(&[0xa3, 0x83, 0x03])),
        (0x45, rng.pick(&[1, 2])),
        (0x80, rng.pick(&[0xa1, 0x81, 0x00])),
        (0x81, rng.pick(&[1, 2, 9, 0x41])),
        (0xb0, rng.pick(&[0xa1, 0xa3, 0x00])),
        (0xb1, rng.pick(&[1, 2, 4])),
        (0x69, rng.byte()), // EICRA
        (0x3d, rng.pick(&[0, 1, 2, 3])),
        (0x68, rng.pick(&[0, 1, 2, 4, 7])),
        (0x6b, rng.byte()),
        (0x6c, rng.byte()),
        (0x6d, rng.byte()),
        (0xb8, rng.pick(&[0, 2, 12, 40])), // TWBR
        (0xba, rng.byte()),                // TWAR
        (0xbc, rng.pick(&[0x04, 0x05, 0x45, 0x00])),
    ] {
        main.extend(store(address, value));
    }
    if mega {
        for (address, value) in [
            (0x90, 0xa9),                    // TCCR3A
            (0x91, 1),                       // TCCR3B
            (0xa1, rng.pick(&[1, 1, 2, 7])), // TCCR4B: 7 counts T4
            (0x101, rng.byte()),             // DDRH
            (0x30, rng.byte() & 24),         // DDRE
        ] {
            main.extend(store(address, value));
        }
    }
    for &(base, _) in usarts {
        main.extend(store(base + 4, rng.pick(&[0, 1, 8, 60]))); // UBRRnL
        main.extend(store(base, rng.pick(&[0, 2]))); // U2Xn
        main.extend(store(base + 1, rng.pick(&[0x18, 0x98, 0x08, 0xd8, 0x00])));
    }
    main.push(sei());
    let base = rng.base();
    let top = main.len();
    for _ in 0..rng.below(24) + 8 {
        let (usart, _) = rng.pick(usarts);
        let k = rng.byte();
        match rng.below(22) {
            // The two-wire interface: a start, a byte, a stop, an address to answer to.
            0 | 1 => main.extend(store(0xbc, rng.pick(&[0xa4, 0xa5, 0xe5, 0x84]))),
            2 | 3 => {
                main.extend(store(0xbb, k));
                main.extend(store(0xbc, rng.pick(&[0x84, 0x85, 0xc5, 0xc4])));
            }
            4 => main.extend(store(0xbc, rng.pick(&[0x94, 0x94, 0xd5, 0x45, 0x00]))),
            // A wait for it as `while (!(TWCR & _BV(TWINT)))`, with a time-out: a loop that
            // changes nothing.
            5..=7 => {
                main.extend(lds(24, 0xbc));
                main.extend([sbrc(24, 7), rjmp(4)]);
                main.extend(lds(24, COUNT));
                main.extend([cpi(24, k), brne(-8)]);
            }
            // As the Wire library's: until an interrupt has changed a byte. Or until
            // Timer2 has counted, which no event tells.
            8 | 9 => {
                let address = rng.pick(&[COUNT, 0xb2]);
                main.extend(lds(25, address));
                main.extend(lds(24, address));
                main.extend([cp(24, 25), breq(-4)]);
            }
            // A loop as short, but that counts: no two rounds of it are the same.
            10 => {
                main.push(ldi(26, k | 1));
                main.extend(lds(24, 0xbc));
                main.extend([dec(26), brne(-4)]);
            }
            11 | 12 => main.extend(store(usart + 6, k)),
            13 => main.extend(lds(d(rng), usart + 6)),
            14 => {
                // Until its buffer has room.
                main.extend(lds(24, usart));
                main.extend([sbrc(24, 5), rjmp(4)]);
                main.extend(lds(23, COUNT));
                main.extend([cpi(23, k), brne(-8)]);
                main.extend(store(usart + 6, k));
            }
            15 => main.extend(store(usart + 1, rng.pick(&[0x18, 0x98, 0x58, 0x10]))),
            // SPI: a master, a slave, off; a byte; its flag, read as an I/O register.
            16 => main.extend(store(0x4c, rng.pick(&[0x50, 0xd1, 0x40, 0x5c, 0xc0, 0]))),
            17 => {
                main.extend(store(0x4e, k));
                main.extend([in_(24, 0x2d), sbrs(24, 7), dec(20)]);
                main.push(in_(d(rng), 0x2e));
            }
            // The timers' compare registers, and the ports beside their pins.
            18 => main.extend(store(rng.pick(&[0x47, 0x48, 0x88, 0x8a, 0xb3, 0xb4]), k)),
            19 => {
                main.extend([ldi(27, 0), ldi(26, rng.pick(&[0x25, 0x28, 0x2b, 0x24]))]);
                main.extend([ldi(22, k), st(P::X, M::Plain, 22)]);
                main.push(rng.pick(&[sbi(5, k & 7), cbi(5, k & 7), sbi(3, k & 7)]));
                main.push(in_(d(rng), rng.pick(&[3, 6, 9])));
            }
            // The ADC, waited for.
            20 => {
                main.extend(store(0x7c, 0x40));
                main.extend(store(0x7a, rng.pick(&[0xc4, 0xcc, 0xc3, 0xe4])));
                main.extend(lds(24, 0x7a));
                main.extend([sbrs(24, 6), rjmp(4)]);
                main.extend(lds(23, COUNT));
                main.extend([cpi(23, k), brne(-8)]);
            }
            // What the interrupts listen to, the inputs turned off, the power.
            _ => {
                let (address, value) = rng.pick(&[
                    (0x69, k),
                    (0x3d, k & 3),
                    (0x7e, k & 0x3f),
                    (0x7e, 0),
                    (0x64, rng_power(k)),
                    (0x64, 0),
                    (0x3b, 7),
                ]);
                main.extend(store(address, value));
            }
        }
        for _ in 0..rng.below(4) {
            main.push(rng.pick(&[inc(20), add(21, 20), nop(), eor(20, 21)]));
        }
    }
    main.extend(jmp(base + top as u32));
    // The handlers: each saves SREG and r16.
    let mut handler = |body: &[u16]| {
        let at = base + main.len() as u32;
        main.extend([push(16), in_(16, 0x3f), push(16)]);
        main.extend(body);
        main.extend([pop(16), out(0x3f, 16), pop(16), reti()]);
        jmp(at)
    };
    let count = [lds(16, COUNT), [inc(16), nop()], sts(COUNT, 16)].concat();
    let counts = handler(&count);
    let mut vectors = vec![(0, jmp(base))];
    let all = if mega { 57 } else { 26 };
    vectors.extend((1..all).map(|vector| (vector, counts)));
    // The two-wire interface's: its state kept, a byte given, on.
    let answer = [ldi(16, rng.pick(&[0x85, 0xc5, 0x84]))];
    let serve = [&lds(16, 0xb9)[..], &sts(0xbb, 16), &answer, &sts(0xbc, 16)].concat();
    let serve = [&serve[..], &sts(SERVED[1], 16)].concat();
    vectors.push((twi, handler(&serve)));
    vectors.push((spi, handler(&[in_(16, 0x2e), inc(14)])));
    for &(first, vector) in usarts {
        let receive = [lds(16, first + 6), sts(0x7f1, 16)].concat();
        let receive = [&receive[..], &[ldi(16, 1)], &sts(SERVED[0], 16)].concat();
        vectors.push((vector, handler(&receive)));
    }
    let mut words = vec![nop(); base as usize + main.len()];
    for (vector, jump) in vectors {
        words[2 * vector..][..2].copy_from_slice(&jump);
    }
    words[base as usize..].copy_from_slice(&main);
    let flash = if mega { FLASH_BYTES_2560 } else { 0x8000 };
    Program::from_words_in(&words, flash)
}

/// A register no part of [`busy_program`] needs.
fn d(rng: &mut Rng) -> u8 {
    2 + rng.below(10) as u8
}

/// A value for PRR that stops one or two units.
fn rng_power(k: u8) -> u8 {
    [0x80, 0x04, 0x02, 0x20, 0x84, 0x01][k as usize % 6]
}

#[test]
fn every_peripheral_at_work_runs_the_same() {
    let (mut whole, mut cycles, mut fast, mut ran) = (0, 0, 0, [0; 2]);
    for seed in 1..=160 {
        let program = busy_program(&mut Rng::new(seed));
        let inputs = [
            Pin::b(0),
            Pin::b(2),
            Pin::b(4),
            Pin::c(4),
            Pin::c(5),
            Pin::d(0),
            Pin::d(2),
            Pin::d(3),
        ]
        .map(index);
        let mut count = |chip: &Atmega328p| {
            whole += u32::from(chip.now() >= 120_000);
            cycles += chip.core().cycle();
            fast += chip.fast_cycles();
            served(chip, &mut ran);
        };
        let drive = Drive {
            until: 120_000,
            slice: rng_slice(seed),
            inputs: if seed % 4 == 0 { &[] } else { &inputs },
            every: 1 + seed % 5,
        };
        let wired = [Pin::c(4), Pin::c(5)].map(index);
        let chip = chip(&program, FAST);
        count(&compare_wired(&chip, seed, &drive, &wired, "busy program"));
    }
    // (Else they compare nothing.)
    assert!(whole > 120, "only {whole} programs ran to their end");
    assert!(fast * 2 > cycles, "{fast} of {cycles} cycles were fast");
    assert!(
        ran[0] > 20 && ran[1] > 20,
        "{ran:?} programs had serial interrupts"
    );
}

/// Short slices for some programs, long ones for others.
fn rng_slice(seed: u64) -> Ticks {
    [30, 400, 2000][seed as usize % 3]
}

#[test]
fn every_peripheral_at_work_runs_the_same_on_a_mega() {
    let config = Config {
        fuses: Fuses {
            // An external clock with the shortest start-up (CKSEL = 0000, SUT = 00).
            low: 0xc0,
            ..Fuses::MEGA
        },
        ..Config::mega()
    };
    let (mut whole, mut cycles, mut fast, mut served_by) = (0, 0, 0, [0; 2]);
    for seed in 1..=120 {
        let mut rng = Rng::new(seed);
        rng.mega = true;
        let program = busy_program(&mut rng);
        let mut chip = Atmega2560::new(&program, config).unwrap();
        for input in 0..chip.inputs() {
            chip.set_initial_input(input, true);
        }
        let at = |port, bit| chip.package().index(Pin::new(port, bit)).unwrap();
        // SDA and SCL; RXD0 to RXD3; T4; SS, SCK and MISO; two external interrupts.
        let inputs = [
            at(PortId::D, 1),
            at(PortId::D, 0),
            at(PortId::E, 0),
            at(PortId::D, 2),
            at(PortId::H, 0),
            at(PortId::J, 0),
            at(PortId::H, 7),
            at(PortId::B, 0),
            at(PortId::B, 1),
            at(PortId::B, 3),
            at(PortId::E, 4),
        ];
        let drive = Drive {
            until: 120_000,
            slice: rng_slice(seed),
            inputs: if seed % 4 == 0 { &[] } else { &inputs },
            every: 1 + seed % 5,
        };
        let ran = compare_wired(&chip, seed, &drive, &inputs[..2], "busy program on a Mega");
        whole += u32::from(ran.now() >= 120_000);
        cycles += ran.core().cycle();
        fast += ran.fast_cycles();
        served(&ran, &mut served_by);
    }
    assert!(whole > 90, "only {whole} programs ran to their end");
    assert!(fast * 2 > cycles, "{fast} of {cycles} cycles were fast");
    assert!(
        served_by[0] > 20 && served_by[1] > 20,
        "{served_by:?} programs had serial interrupts"
    );
}

/// A program that has everything listen to the pins: INT0 on each change, INT1 on its low
/// level, pin changes, Timer0 and Timer1 counting T0 and ICP1's captures, USART0
/// receiving; its loop computes and reads PIND.
fn listening(rng: &mut Rng) -> Program {
    let mut main = Vec::new();
    for (address, value) in [
        (0x69, rng.pick(&[0x01, 0x02, 0x03, 0x05, 0x00])), // EICRA
        (0x3d, rng.byte() & 3),                            // EIMSK
        (0x68, rng.byte() & 7),                            // PCICR
        (0x6b, 0x01),                                      // PCMSK0: PB0
        (0x6d, 0x35),                                      // PCMSK2
        (0x45, rng.pick(&[1, 3, 6, 7])),                   // TCCR0B: T0 counts
        (0x81, rng.pick(&[0x41, 0xc1, 0x82, 0x01, 0x07])), // TCCR1B: captures, T1
        (0x6f, rng.byte() & 0x21),
        (0x6e, rng.byte() & 1),
        (0xc4, 0),
        (0xc1, rng.pick(&[0x98, 0x18, 0x00])), // UCSR0B
        (0x50, rng.pick(&[0x00, 0x04, 0x08, 0x0c, 0x80])), // ACSR
    ] {
        main.extend(store(address, value));
    }
    main.push(sei());
    let top = main.len();
    for _ in 0..rng.below(40) + 4 {
        main.push(rng.pick(&[
            nop(),
            inc(20),
            add(21, 20),
            in_(22, PIND),
            in_(23, 0x15),
            in_(23, 0x26),
            mul(20, 21),
            sbic(PINB, 0),
            sbis(PIND, 2),
            in_(24, EIFR),
        ]));
        if rng.one_in(8) {
            // (Not after a skip, which would leave the POP alone.)
            main.extend([nop(), push(20), pop(20)]);
        }
        if rng.one_in(12) {
            // INT0 and INT1 turned to a level or an edge, their flags read at once.
            main.extend(store(0x69, rng.pick(&[0, 1, 4, 5])));
            main.push(in_(24, EIFR));
        }
        if rng.one_in(12) {
            main.extend(lds(24, rng.pick(&[0xc0, 0xc6, 0x86, 0x7a])));
        }
    }
    main.extend([nop(), nop()]);
    main.extend(jmp(0x40 + top as u32));
    let handler = 0x40 + main.len() as u32;
    // Reading UDR0 clears RXC0, else its interrupt never ends.
    let [a, b] = lds(25, 0xc6);
    main.extend([in_(17, 0x3f), a, b, inc(15), out(0x3f, 17), reti()]);
    let jump = jmp(handler);
    let handlers: Vec<(usize, &[u16])> = (1..26).map(|v| (v, &jump[..])).collect();
    layout(&main, &handlers)
}

#[test]
fn inputs_at_random_ticks_give_the_same_run() {
    // The pins, and the comparator's comparison of AIN0 with AIN1.
    let mut inputs = [
        Pin::b(0),
        Pin::d(0),
        Pin::d(2),
        Pin::d(3),
        Pin::d(4),
        Pin::d(5),
    ]
    .map(index)
    .to_vec();
    inputs.push(COMPARE);
    let mut whole = 0;
    for seed in 1..=100 {
        let program = listening(&mut Rng::new(seed));
        let ran = compare(
            &chip(&program, FAST),
            seed,
            &Drive {
                until: 60_000,
                slice: if seed % 2 == 0 { 60 } else { 600 },
                inputs: &inputs,
                every: 2,
            },
            "listening program",
        );
        whole += u32::from(ran.now() >= 60_000);
    }
    assert!(whole > 95, "only {whole} programs ran to their end");
    // And a sketch's pins, its serial line among them.
    for (k, path) in ["echo/echo.hex", "button/button.hex", "sleep/sleep.hex"]
        .into_iter()
        .enumerate()
    {
        compare(
            &chip(&sketch(path), FAST),
            k as u64 + 50,
            &Drive {
                until: 60 * MS,
                slice: 3000,
                inputs: &[Pin::d(0), Pin::d(2), Pin::d(3)].map(index),
                every: 3,
            },
            path,
        );
    }
}

#[test]
fn an_edge_known_ahead_on_the_two_wire_pins_stops_the_fast_path_only_there() {
    // A slave whose bus moves every 2000 cycles, each edge known 1900 to 2100 cycles before
    // it comes: both chips are the same after each stretch, and the instructions far from an
    // edge run fast.
    let chip = chip(&sketch("twi/slave.hex"), FAST);
    let (mut fast, mut slow) = (chip.clone(), chip);
    slow.set_fast(false);
    let start = 20 * MS;
    let lines = [Pin::c(4), Pin::c(5)].map(index);
    let mut levels = [true; 2];
    let mut rng = Rng::new(7);
    let mut from = 0;
    for k in 0..2000 {
        let edge = start + k * 4000;
        let line = rng.below(2) as usize;
        levels[line] = !levels[line];
        // (One tick in the cycle or the other.)
        let at = edge + rng.below(400);
        for chip in [&mut fast, &mut slow] {
            chip.set_input(lines[line], levels[line], at);
        }
        let until = edge + 200;
        let place = format!("edge {k} at tick {at}");
        assert_eq!(
            advance(&mut fast, until, 2.5),
            advance(&mut slow, until, 2.5),
            "{place}"
        );
        same(&fast, &slow, k % 16 == 0, &place);
        if k == 0 {
            from = fast.fast_cycles();
        }
    }
    let (ran, all) = (fast.fast_cycles() - from, 1999 * 2000);
    assert!(ran * 10 > all * 9, "{ran} of {all} cycles were fast");
}

#[test]
fn the_last_clock_edge_of_a_byte_interrupts_an_spi_slave_the_same() {
    // A slave (SPE and SPIE) in a loop that never touches the I/O: only its interrupt, at the
    // eighth rising edge of SCK, shows when it read its pins. Seven pulses are known ahead; the
    // eighth edge then comes at the first tick the chip still takes, or some way ahead.
    let mut main = Vec::new();
    main.extend(put(0x2c, 0xc0)); // SPCR
    main.extend([sei(), inc(20), add(21, 20), rjmp(-3)]);
    let handler = [in_(24, 0x2e), inc(25), mov(26, 21), reti()]; // SPDR
    let [a, b] = jmp(0x40 + main.len() as u32);
    main.extend(handler);
    let program = layout(&main, &[(17, &[a, b])]);
    let mut fast = chip(&program, FAST);
    let mut slow = fast.clone();
    slow.set_fast(false);
    let (sck, mosi) = (index(Pin::b(5)), index(Pin::b(3)));
    let mut rng = Rng::new(3);
    advance(&mut fast, 2000, 1.0);
    advance(&mut slow, 2000, 1.0);
    for byte in 1..=200_u8 {
        let mut at = fast.now() + 100;
        let mut set = |input: usize, high: bool, at: Ticks| {
            fast.set_input(input, high, at);
            slow.set_input(input, high, at);
        };
        for bit in (0..8).rev() {
            at += 40 + rng.below(3000);
            set(mosi, byte >> bit & 1 != 0, at);
            at += 40 + rng.below(3000);
            if bit > 0 {
                set(sck, true, at);
                at += 40 + rng.below(3000);
                set(sck, false, at);
            }
        }
        let place = format!("byte {byte}");
        assert_eq!(advance(&mut fast, at, 1.0), advance(&mut slow, at, 1.0));
        same(&fast, &slow, true, &place);
        assert_eq!(fast.core().register(25), byte - 1, "{place}: too soon");
        let first = fast.earliest_input();
        let eighth = first + rng.pick(&[0, 1, 500, 5000]);
        for chip in [&mut fast, &mut slow] {
            chip.set_input(sck, true, eighth);
            chip.set_input(sck, false, eighth + 6000);
        }
        for until in [eighth + 200, eighth + 7000] {
            assert_eq!(
                advance(&mut fast, until, 1.0),
                advance(&mut slow, until, 1.0)
            );
            same(&fast, &slow, true, &place);
        }
        let received = [fast.core().register(25), fast.core().register(24)];
        assert_eq!(received, [byte; 2], "{place}");
    }
    let (ran, all) = (fast.fast_cycles(), fast.now() / 2);
    assert!(ran * 10 > all * 8, "{ran} of {all} cycles were fast");
}

#[test]
fn the_end_of_an_eeprom_write_interrupts_the_same() {
    // EE_READY enabled, a byte written (3.4 ms), then a loop that never touches the I/O.
    let mut main = Vec::new();
    main.extend(put(0x20, 0x42)); // EEDR
    main.extend([ldi(17, 0x0c), ldi(18, 0x0a)]);
    main.extend([out(0x1f, 17), out(0x1f, 18)]); // EEMPE and EERIE, then EEPE
    main.push(sei());
    main.extend([inc(20), add(21, 20), rjmp(-3)]);
    // The handler turns EERIE off.
    let handler = [inc(25), ldi(17, 0), out(0x1f, 17), reti()];
    let [a, b] = jmp(0x40 + main.len() as u32);
    main.extend(handler);
    let program = layout(&main, &[(22, &[a, b])]);
    for seed in 1..=4 {
        let ran = compare(
            &chip(&program, FAST),
            seed,
            &Drive {
                until: 200_000,
                slice: 10_000,
                inputs: &[],
                every: 1,
            },
            "EEPROM",
        );
        assert_eq!(ran.core().register(25), 1);
        assert_eq!(ran.core().eeprom()[0], 0x42);
    }
}

#[test]
fn a_snapshot_taken_anywhere_goes_on_the_same() {
    for seed in 1..=40 {
        let mut rng = Rng::new(seed);
        let program = random_program(&mut rng);
        let start = chip(&program, FAST);
        let mut run = start.clone();
        let mut reference = start.clone();
        reference.set_fast(false);
        if advance(&mut reference, 40_000, 1.0).error.is_some() {
            continue;
        }
        for _ in 0..20 {
            // A copy goes ahead, is dropped, and the original goes on.
            let ahead = run.now() + 1 + rng.below(4000);
            let mut copy = run.clone();
            advance(&mut copy, ahead, 1.0);
            let to = (run.now() + 1 + rng.below(3000)).min(40_000);
            advance(&mut run, to, 1.0);
        }
        advance(&mut run, 40_000, 1.0);
        same(&run, &reference, true, &format!("snapshots, seed {seed}"));
    }
}

#[test]
fn a_sleeping_or_reset_chip_runs_the_same() {
    // The watchdog's reset, the supply going and the RESET pin, while it computes; and
    // sleeping between Timer0's interrupts.
    let mut busy = Vec::new();
    busy.extend(store(0x60, 0x18));
    busy.extend(store(0x60, 0x08)); // 16 ms
    busy.extend([inc(20), add(21, 20), brbc(3, -3), inc(22), rjmp(-5)]);
    let busy = layout(&busy, &[]);
    let mut idle = Vec::new();
    idle.extend(store(0x6e, 1));
    idle.extend(store(0x45, 2));
    idle.push(sei());
    idle.extend(put(SMCR, 1));
    idle.extend([inc(20), add(21, 20), sleep(), rjmp(-4)]);
    let idle = layout(&idle, &[(16, &[inc(25), reti()])]);
    for (program, seed) in [(&busy, 1), (&busy, 2), (&idle, 3), (&idle, 4)] {
        let mut start = chip(program, FAST);
        // A reset by the pin (it must last 80 ticks), then the supply.
        let pin = index(Pin::c(6));
        start.set_input(pin, false, 90_001);
        start.set_input(pin, true, 90_400);
        start.set_input(POR_INPUT, false, 150_003);
        start.set_input(POR_INPUT, true, 151_000);
        let ran = compare(
            &start,
            seed,
            &Drive {
                until: 1_500_000,
                slice: 3000,
                inputs: &[],
                every: 1,
            },
            "resets",
        );
        assert!(ran.fast_cycles() > 0);
    }
}

#[test]
fn a_blink_sketch_is_mostly_fast() {
    let mut chip = chip(&sketch("blink/blink.hex"), FAST);
    run_to(&mut chip, 100 * MS);
    let (fast, all) = (chip.fast_cycles(), chip.core().cycle());
    assert!(
        fast as f64 > 0.95 * all as f64,
        "{fast} of {all} cycles were fast"
    );
}
