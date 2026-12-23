//! The ATmega328P as a microcontroller in a circuit: its core behind
//! [`simf_mcu::Mcu`], its pins in DIP-28 order, its supplies, the reset logic and the
//! start-up the fuses select.

use std::sync::Arc;

use simf_core::NodeId;
use simf_mcu::{Change, Delay, Domain, Drive, Input, Mcu, Probe, Ticks, Wiring};

use crate::analog;
use crate::cpu::{CoreSetup, PORF, WDRF};
use crate::fuses::{ClockSource, Config, ConfigError, Setup};
use crate::reset::{ResetLogic, Source};
use crate::tosc::TimerOscillator;
use crate::{Avr, AvrError, Pin, PinChange, Program, Step, electrical};

/// The chip's I/O pins in the order of the 28-pin PDIP (DS40002061B Figure 1-1, p.12),
/// each with its DIP pin number: pin `k` of the [`Mcu`] and input `k` are the `k`-th.
/// The supply pins are [`SUPPLY_PINS`].
pub const PINOUT: [(u8, Pin); 23] = [
    (1, Pin::c(6)),
    (2, Pin::d(0)),
    (3, Pin::d(1)),
    (4, Pin::d(2)),
    (5, Pin::d(3)),
    (6, Pin::d(4)),
    (9, Pin::b(6)),
    (10, Pin::b(7)),
    (11, Pin::d(5)),
    (12, Pin::d(6)),
    (13, Pin::d(7)),
    (14, Pin::b(0)),
    (15, Pin::b(1)),
    (16, Pin::b(2)),
    (17, Pin::b(3)),
    (18, Pin::b(4)),
    (19, Pin::b(5)),
    (23, Pin::c(0)),
    (24, Pin::c(1)),
    (25, Pin::c(2)),
    (26, Pin::c(3)),
    (27, Pin::c(4)),
    (28, Pin::c(5)),
];

/// The supply pins of the 28-pin PDIP, by DIP number.
pub const SUPPLY_PINS: [(u8, &str); 5] = [
    (7, "VCC"),
    (8, "GND"),
    (20, "AVCC"),
    (21, "AREF"),
    (22, "GND"),
];

/// The input of the power-on reset: VCC against VPOT, after the 23 pins.
pub const POR_INPUT: usize = 23;
/// The input of the brown-out detector: VCC against VBOT (not wired with the BOD off).
pub const BOD_INPUT: usize = 24;
/// The first of the analog comparator's 14 comparisons: input `COMPARE_INPUT + k` is
/// comparison `k` of [`Avr::set_compare`](crate::Avr::set_compare), the positive input
/// `k / 7` (AIN0, the bandgap) against the negative input `k % 7` (AIN1, ADC0 to ADC5).
pub const COMPARE_INPUT: usize = 25;
/// How many inputs the chip reads.
pub const INPUTS: usize = 39;

/// The nodes the ADC samples, in [`Wiring::analog`]'s order: ADC0 to ADC5 (PC0 to
/// PC5: PINOUT's 17 to 22), then AREF and AVCC.
const ADC_PINS: std::ops::Range<usize> = 17..23;
/// AIN0 (PD6) and AIN1 (PD7) in [`PINOUT`].
const AIN0: usize = 9;
const AIN1: usize = 10;

/// The index of `pin` in [`PINOUT`], if it is one of the chip's.
pub fn pin_index(pin: Pin) -> Option<usize> {
    PINOUT.iter().position(|&(_, p)| p == pin)
}

/// Where an ATmega328P's supplies and pins are in a circuit.
#[derive(Debug, Clone, Copy)]
pub struct Nodes {
    /// VCC (DIP 7).
    pub vcc: NodeId,
    /// AVCC (DIP 20), which supplies PC3:0.
    pub avcc: NodeId,
    /// AREF (DIP 21): the ADC's external reference, only read (the 7g1 answer).
    pub aref: NodeId,
    /// GND (DIP 8 and 22).
    pub ground: NodeId,
    /// Each pin of [`PINOUT`], in its order.
    pub pins: [NodeId; 23],
}

/// What holds the chip, or that it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// A reset source is active.
    Held,
    /// Every source has let go; the program starts at `start`.
    Counting { start: Ticks },
    /// The program runs.
    Running,
}

/// What the reset logic does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Activate(Ticks, Source),
    Release(Ticks),
    Start(Ticks),
}

impl Event {
    fn at(self) -> Ticks {
        match self {
            Event::Activate(t, _) | Event::Release(t) | Event::Start(t) => t,
        }
    }
}

/// The ticks of `seconds` at `tick`: the first at or after it (a time within rounding of
/// a tick is that tick).
fn ticks_of(seconds: f64, tick: f64) -> Ticks {
    let x = seconds / tick;
    let nearest = x.round();
    if (x - nearest).abs() <= 1e-9 * x.max(1.0) {
        nearest as Ticks
    } else {
        x.ceil() as Ticks
    }
}

/// An ATmega328P: its program, clock and fuses, as a [`Mcu`] for
/// [`McuSystem`](simf_mcu::McuSystem).
///
/// It powers up held in reset. Its time is in ticks, half periods of the clock source;
/// its pins are [`PINOUT`]'s and its inputs those pins, then [`POR_INPUT`] and
/// [`BOD_INPUT`]. When the last reset source lets go, it waits the start-up its fuses
/// select, then runs its program. A reset tri-states its pins at once (the RESET pin
/// keeps its pull-up); a reset that falls inside an instruction acts at its end.
#[derive(Debug, Clone)]
pub struct Atmega328p {
    core: Avr,
    setup: Setup,
    tick: f64,
    reset: ResetLogic,
    phase: Phase,
    /// Held in reset: the tick it has run to.
    now: Ticks,
    /// Where the reset sources' activations are not handled yet: running, the tick after
    /// the last instruction's start (one may act at the end of an instruction it fell
    /// in).
    checked: Ticks,
    /// The time-out in ticks, and the clock cycles after it.
    time_out: Ticks,
    start_cycles: Ticks,
    /// Whether it runs plain instructions back to back ([`Atmega328p::set_fast`]), and
    /// the CPU cycles it ran so.
    fast: bool,
    fast_cycles: u64,
}

impl Atmega328p {
    /// The chip running `program`, as it powers up.
    pub fn new(program: &Program, config: Config) -> Result<Self, ConfigError> {
        let setup = config.fuses.decode()?;
        let hz = config.clock;
        if !(hz.is_finite() && hz > 0.0) {
            return Err(ConfigError::Frequency(hz));
        }
        if let Some(nominal) = setup.source.nominal()
            && (hz - nominal).abs() > 1e-9 * nominal
        {
            return Err(ConfigError::Clock {
                source: setup.source,
                nominal,
                given: hz,
            });
        }
        let tosc = config.tosc;
        if !(tosc.is_finite() && tosc > 0.0) {
            return Err(ConfigError::TimerCrystal(tosc));
        }
        let tick = 0.5 / hz;
        // The timer oscillator shares its pins with the clock's crystal: it runs only
        // when the calibrated RC oscillator is the clock (§9.10).
        let timer_oscillator = (setup.source == ClockSource::InternalRc)
            .then(|| TimerOscillator::new(2.0 * hz / tosc))
            .flatten();
        let masks = [
            !setup.source.pins(),
            if setup.reset_pin { 0x3f } else { 0x7f },
            0xff,
        ];
        let core_setup = CoreSetup {
            joined: true,
            masks,
            reset_vector: setup.reset_vector,
            ckdiv8: setup.ckdiv8,
            timer_oscillator,
            wdton: setup.wdton,
            source: setup.source,
            wake_cycles: setup.start_up.from_power_down,
            bod: setup.bod.is_some(),
        };
        let mut core = Avr::for_chip(program, core_setup);
        core.reset_flags(PORF, 0);
        core.set_clock_hz(hz);
        let reset = ResetLogic::new(
            setup.bod.map(|_| ticks_of(electrical::T_BOD, tick)),
            setup.reset_pin.then(|| ticks_of(electrical::T_RST, tick)),
        );
        Ok(Self {
            core,
            setup,
            tick,
            reset,
            phase: Phase::Held,
            now: 0,
            checked: 0,
            time_out: ticks_of(setup.start_up.time_out, tick),
            start_cycles: Ticks::from(setup.start_up.clock_cycles),
            fast: true,
            fast_cycles: 0,
        })
    }

    /// Whether it runs plain instructions back to back while nothing but the CPU can act
    /// (as it does unless told not to). It changes only the time a run takes: off, a run
    /// can be compared with one that has it on.
    pub fn set_fast(&mut self, on: bool) {
        self.fast = on;
    }

    /// The CPU cycles run back to back ([`Atmega328p::set_fast`]) since it was made: next
    /// to [`Avr::cycle`], how much of a program goes the fast way.
    pub fn fast_cycles(&self) -> u64 {
        self.fast_cycles
    }

    /// Its core: registers, memories, ports.
    pub fn core(&self) -> &Avr {
        &self.core
    }

    /// Loads the EEPROM's contents, as a programmer would before the chip runs
    /// ([`Avr::load_eeprom`]).
    ///
    /// # Panics
    ///
    /// If `bytes` is not [`crate::EEPROM_BYTES`] long.
    pub fn load_eeprom(&mut self, bytes: &[u8]) {
        self.core.load_eeprom(bytes);
    }

    /// What its fuses select.
    pub fn setup(&self) -> &Setup {
        &self.setup
    }

    /// Whether a reset holds it, or its start-up has not ended.
    pub fn is_in_reset(&self) -> bool {
        self.phase != Phase::Running
    }

    /// The tick its program starts at when the last reset source lets go at `release`:
    /// the time-out, from a rising edge of the clock source (the even ticks), then the
    /// start-up's clock cycles.
    fn start_after(&self, release: Ticks) -> Ticks {
        ((release + self.time_out + 1) & !1) + 2 * self.start_cycles
    }

    /// Its wiring in a circuit, as `name`, at `nodes`: VCC's pins, AVCC's (PC3:0) and,
    /// unless RSTDISBL is programmed, the RESET pin's, each a domain with its electrical
    /// values; the inputs its pins, the power-on reset and the BOD (when on) on VCC.
    /// The pins an oscillator takes read nothing.
    pub fn wiring(&self, name: &str, nodes: &Nodes) -> Wiring {
        let io = Arc::new(electrical::io_pins);
        let mut domains = vec![
            Domain {
                device: format!("{name} VCC pins"),
                supply: nodes.vcc,
                electrical: io.clone(),
                range: None,
            },
            Domain {
                device: format!("{name} AVCC pins"),
                supply: nodes.avcc,
                electrical: io,
                range: None,
            },
        ];
        if self.setup.reset_pin {
            domains.push(Domain {
                device: format!("{name} RESET pin"),
                supply: nodes.vcc,
                electrical: Arc::new(electrical::reset_pin),
                range: None,
            });
        }
        let taken = self.setup.source.pins();
        let pins = PINOUT
            .iter()
            .zip(nodes.pins)
            .map(|(&(_, pin), node)| {
                let domain = match pin {
                    Pin {
                        port: crate::PortId::C,
                        bit: 0..=3,
                    } => 1,
                    Pin {
                        port: crate::PortId::C,
                        bit: 6,
                    } if self.setup.reset_pin => 2,
                    _ => 0,
                };
                (node, domain)
            })
            .collect();
        let mut inputs: Vec<Option<Input>> = PINOUT
            .iter()
            .enumerate()
            .map(|(k, &(_, pin))| {
                let free = pin.port != crate::PortId::B || taken & 1 << pin.bit == 0;
                free.then_some(Input::Pin(k))
            })
            .collect();
        let (rising, falling) = electrical::POR;
        inputs.push(Some(Input::Level {
            node: nodes.vcc,
            rising,
            falling,
        }));
        inputs.push(self.setup.bod.map(|(rising, falling)| Input::Level {
            node: nodes.vcc,
            rising,
            falling,
        }));
        // The comparator's comparisons, each with its propagation delay on VCC.
        let delay = Delay {
            domain: 0,
            points: electrical::COMPARATOR_DELAY,
        };
        for k in 0..14 {
            let plus = if k / 7 == 0 {
                Probe::Node(nodes.pins[AIN0])
            } else {
                Probe::Volts(analog::BANDGAP)
            };
            let minus = match k % 7 {
                0 => nodes.pins[AIN1],
                m => nodes.pins[ADC_PINS.start + m - 1],
            };
            inputs.push(Some(Input::Compare {
                plus,
                minus: Probe::Node(minus),
                delay: Some(delay),
            }));
        }
        let mut analog: Vec<NodeId> = ADC_PINS.map(|k| nodes.pins[k]).collect();
        analog.extend([nodes.aref, nodes.avcc]);
        Wiring {
            name: name.to_string(),
            ground: nodes.ground,
            domains,
            pins,
            inputs,
            analog,
        }
    }

    /// What input `input` is: a pin of the core, a reset source, or nothing.
    fn input(&self, input: usize) -> Option<Result<Pin, Source>> {
        match input {
            POR_INPUT => Some(Err(Source::PowerOn)),
            BOD_INPUT => self
                .reset
                .has(Source::BrownOut)
                .then_some(Err(Source::BrownOut)),
            k => {
                let pin = PINOUT.get(k)?.1;
                if pin == Pin::c(6) && self.setup.reset_pin {
                    Some(Err(Source::External))
                } else {
                    Some(Ok(pin))
                }
            }
        }
    }

    /// The reset logic's next event from `now`, in the phase it is in.
    fn next_event(&self) -> Option<Event> {
        let activation = self
            .reset
            .next_activation(self.checked, self.core.bod_off())
            .map(|(t, s)| Event::Activate(t, s));
        let other = match self.phase {
            Phase::Held => self.reset.release(self.now).map(Event::Release),
            Phase::Counting { start } => Some(Event::Start(start)),
            Phase::Running => None,
        };
        // A source that becomes active as the program would start holds it.
        match (activation, other) {
            (Some(a), Some(o)) => Some(if a.at() <= o.at() { a } else { o }),
            (a, o) => a.or(o),
        }
    }

    /// `source` becomes active at `at`: MCUSR's flags (§11.9.1). A power-on reset sets
    /// PORF and clears the others; another sets its own, unless the power-on reset is
    /// active then.
    fn flag(&mut self, source: Source, at: Ticks) {
        const BORF: u8 = 1 << 2;
        const EXTRF: u8 = 1 << 1;
        const OTHERS: u8 = 0b1110;
        match source {
            Source::PowerOn => self.core.reset_flags(PORF, OTHERS),
            _ if self.reset.is_active(Source::PowerOn, at) => {}
            Source::BrownOut => self.core.reset_flags(BORF, 0),
            Source::External => self.core.reset_flags(EXTRF, 0),
        }
    }

    /// The sources that become active from `checked` to `to`, a reset at `at`: a
    /// power-on reset among them clears the memories (`core_reset` resets the core
    /// anyway, as when it runs), then each sets its flag. Returns whether there were any,
    /// or the error of a power-on reset during an EEPROM write.
    fn activate(&mut self, to: Ticks, at: Ticks, core_reset: bool) -> Result<bool, AvrError> {
        let found = self
            .reset
            .activations(self.checked, to, self.core.bod_off());
        if found.is_empty() {
            return Ok(false);
        }
        let power_on = found.iter().any(|&(_, s)| s == Source::PowerOn);
        if power_on || core_reset {
            self.core.internal_reset(at, power_on);
            if let Some(e) = self.core.take_fault() {
                return Err(e);
            }
        }
        for (t, source) in found {
            self.flag(source, t);
        }
        self.checked = to + 1;
        self.phase = Phase::Held;
        self.now = at;
        Ok(true)
    }

    /// The watchdog's time-out resets the chip at `at`, the end of the instruction it
    /// fell in (§11.6): the core reset (not a power-on reset), WDRF set (unless the
    /// power-on reset is active), then a pulse of one clock cycle, from whose end the
    /// start-up counts as from a reset source letting go (Figure 11-6).
    fn watchdog_reset(&mut self, at: Ticks) {
        self.core.internal_reset(at, false);
        if !self.reset.is_active(Source::PowerOn, at) {
            self.core.reset_flags(WDRF, 0);
        }
        self.phase = Phase::Counting {
            start: self.start_after(at + 2),
        };
        self.now = at;
    }

    /// Handles the reset logic's events before `until`, while held in reset; returns
    /// whether the program started.
    fn run_reset(&mut self, until: Ticks) -> Result<bool, AvrError> {
        while let Some(event) = self.next_event() {
            if event.at() >= until {
                break;
            }
            self.now = event.at();
            match event {
                Event::Activate(at, _) => {
                    self.activate(at, at, false)?;
                }
                Event::Release(at) => {
                    self.phase = Phase::Counting {
                        start: self.start_after(at),
                    };
                }
                Event::Start(t0) => {
                    self.core.start(t0);
                    self.phase = Phase::Running;
                    self.checked = t0;
                    return Ok(true);
                }
            }
        }
        self.now = until.max(self.now);
        // The program's first instruction reads the pins at the falling edge before it,
        // a cycle of the clock as divided at reset before its start (which is at or
        // after now): keep what may change from there.
        let division = if self.setup.ckdiv8 { 8 } else { 1 };
        self.core
            .forget_inputs_before(self.now.saturating_sub(division));
        self.reset.forget_before(self.now);
        Ok(false)
    }
}

impl Mcu for Atmega328p {
    type Error = AvrError;

    fn tick(&self) -> f64 {
        self.tick
    }

    fn cycle(&self) -> Ticks {
        // Undivided: the shortest period a prescaler allows.
        2
    }

    fn pins(&self) -> usize {
        PINOUT.len()
    }

    fn inputs(&self) -> usize {
        INPUTS
    }

    fn now(&self) -> Ticks {
        match self.phase {
            Phase::Running => self.core.ticks(),
            _ => self.now,
        }
    }

    fn earliest_input(&self) -> Ticks {
        match self.phase {
            Phase::Running => self.core.sampled(),
            _ => self.now,
        }
    }

    fn next_step(&self) -> Option<Ticks> {
        match self.phase {
            Phase::Running if self.core.is_sleeping() => {
                let reset = self
                    .reset
                    .next_activation(self.checked, self.core.bod_off())
                    .map(|(t, _)| t);
                match (self.core.next_while_asleep(), reset) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                }
            }
            Phase::Running => Some(self.core.ticks()),
            _ => {
                // (An error on the way is the run's to report.)
                let mut copy = self.clone();
                matches!(copy.run_reset(Ticks::MAX), Ok(true)).then(|| copy.core.ticks())
            }
        }
    }

    fn run(&mut self, until: Ticks) -> Result<(), AvrError> {
        if self.phase == Phase::Running {
            self.reset.forget_before(self.checked);
        }
        loop {
            if self.phase != Phase::Running {
                if !self.run_reset(until)? {
                    return Ok(());
                }
                continue;
            }
            // A reset due by now: one that came during the last instruction acts at its
            // end.
            let now = self.core.ticks();
            if self.activate(now, now, true)? {
                if self.core.has_changes() {
                    return Ok(());
                }
                continue;
            }
            // The ADC's sample whose voltages it has not been given: it waits for the
            // scheduler to give them.
            if self.core.sample_blocked() {
                return Ok(());
            }
            if self.core.is_sleeping() {
                let reset = self
                    .reset
                    .next_activation(self.checked, self.core.bod_off())
                    .map(|(t, _)| t);
                let limit = reset.map_or(until, |r| r.min(until));
                let woke = self.core.wait(limit);
                self.checked = self.core.ticks();
                // An error found as time passed (TOSC1's edges too fast, a reserved
                // setting latched): the run stops with it.
                if let Some(e) = self.core.take_fault() {
                    return Err(e);
                }
                if self.core.take_watchdog_reset().is_some() {
                    // The watchdog's time-out, where the wait stopped.
                    self.watchdog_reset(self.core.ticks());
                    if self.core.has_changes() {
                        return Ok(());
                    }
                    continue;
                }
                if self.core.sample_blocked() {
                    return Ok(());
                }
                if self.core.has_changes() {
                    // A timer changed a pin as it slept.
                    return Ok(());
                }
                if !woke {
                    if limit < until {
                        // The reset's moment.
                        continue;
                    }
                    return Ok(());
                }
                // Woken where the CPU clock runs again: a reset due there acts first (the
                // BOD turned off by BODS is on again there, C8).
                let now = self.core.ticks();
                if self.activate(now, now, true)? {
                    if self.core.has_changes() {
                        return Ok(());
                    }
                    continue;
                }
            } else if now >= until {
                return Ok(());
            }
            if self.fast {
                let reset = self
                    .reset
                    .next_activation(self.checked, self.core.bod_off())
                    .map_or(Ticks::MAX, |(t, _)| t);
                let before = self.core.cycle();
                let last = self.core.run_fast(until, reset)?;
                if let Some(last) = last {
                    // As after a step: no reset is due by now.
                    self.fast_cycles += self.core.cycle() - before;
                    self.checked = last + 1;
                    if self.core.has_changes() {
                        return Ok(());
                    }
                    continue;
                }
            }
            let start = self.core.ticks();
            if self.core.step()? == Step::Reset {
                // The watchdog's time-out, seen as this step began: the core did nothing.
                self.core.take_watchdog_reset();
                self.watchdog_reset(start);
                if self.core.has_changes() {
                    return Ok(());
                }
                continue;
            }
            self.checked = start + 1;
            let end = self.core.ticks();
            self.activate(end, end, true)?;
            if self.core.has_changes() {
                return Ok(());
            }
        }
    }

    fn set_initial_input(&mut self, input: usize, high: bool) {
        if (COMPARE_INPUT..INPUTS).contains(&input) {
            self.core.set_initial_compare(input - COMPARE_INPUT, high);
            return;
        }
        match self.input(input) {
            Some(Ok(pin)) => self.core.set_initial_input(pin, high),
            Some(Err(source)) => self.reset.set_initial(source, high),
            None => {}
        }
    }

    fn set_input(&mut self, input: usize, high: bool, at: Ticks) {
        if (COMPARE_INPUT..INPUTS).contains(&input) {
            self.core.set_compare(input - COMPARE_INPUT, high, at);
            return;
        }
        match self.input(input) {
            Some(Ok(pin)) => self.core.set_input(pin, high, at),
            Some(Err(source)) => self.reset.set(source, high, at),
            None => {}
        }
    }

    fn take_changes(&mut self, out: &mut Vec<Change>) {
        let mut changes: Vec<Change> = self
            .core
            .take_changes()
            .into_iter()
            .filter_map(|c: PinChange| {
                Some(Change {
                    ticks: c.ticks,
                    pin: pin_index(c.pin)?,
                    drive: c.drive,
                })
            })
            .collect();
        changes.sort_by_key(|c| (c.ticks, c.pin));
        out.append(&mut changes);
    }

    fn take_warnings(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.extend(
            self.core
                .take_warnings()
                .into_iter()
                .map(|w| (w.ticks(), format!("the program {w}"))),
        );
    }

    fn take_events(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.append(&mut self.core.take_events());
    }

    fn sample_needed(&self) -> Option<Ticks> {
        match self.phase {
            Phase::Running => self.core.sample_needed(),
            _ => None,
        }
    }

    fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        self.core.set_sample(at, volts);
    }

    fn drive(&self, pin: usize) -> Drive {
        let p = PINOUT[pin].1;
        if p == Pin::c(6) && self.setup.reset_pin {
            Drive::Input { pull_up: true }
        } else {
            self.core.drive(p)
        }
    }
}
