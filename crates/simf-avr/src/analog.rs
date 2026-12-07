//! The ADC (DS40002061B §24), brought up to date lazily as the timers and the serial
//! interfaces are: it counts the CPU clock's edges.
//!
//! Its prescaler counts from the edge where ADEN was set (§24.4: "continuously reset
//! when ADEN is low"), and from an auto trigger's edge (Fig 24-3); its clock rises every
//! `d` edges from there. The timing is Table 24-1's and Figures 24-4 to 24-7's (the 7g1
//! answers):
//!
//! - A conversion started by ADSC (or by entering Idle sleep) starts at the first rising
//!   edge of the ADC clock strictly after the write's end, S (ruling C4). MUX and REFS
//!   are read at S. The sample is taken at S + 1.5 ADC clocks (a first conversion, the
//!   first after ADEN was set: S + 13.5), and the result is written, ADIF set and ADSC
//!   cleared at S + 13 (first: S + 25).
//! - Free running (ADATE, ADTS = 000): the next conversion starts at the edge where one
//!   ends, with the same timing.
//! - Auto triggered: a rising edge of the selected flag at edge T restarts the prescaler;
//!   MUX and REFS are read at T (C5); the sample at T + 2, the result at T + 13.5 (a first
//!   conversion: T + 14 and T + 25.5, C11). A trigger while a conversion runs (up to its
//!   end edge) is ignored; ADATE gates the start, not the edge detector (C3); switching
//!   ADTS from a clear source to a set one is an edge, to free running is none (§24.9.4).
//!
//! The result is ideal: V·1024/VREF rounded to the nearest code, as the ideal
//! transitions at k + 0.5 LSB give (§24.6.3), 1023 from 1022.5 LSB up, 0 below 0.5 LSB
//! (C7).
//! The voltages are given by the core (a stimulus on its own, the circuit in one) at
//! the sample's tick.

use std::collections::VecDeque;

use crate::clock::Clock;
use crate::port::{Schedule, Ticks};

/// The ADC's registers' data addresses.
pub(crate) const ADCL: u16 = 0x78;
pub(crate) const ADCH: u16 = 0x79;
pub(crate) const ADCSRA: u16 = 0x7a;
pub(crate) const ADCSRB: u16 = 0x7b;
pub(crate) const ADMUX: u16 = 0x7c;

/// The ADC's interrupt vector: Table 12-6's ADC at word 0x002A (the core numbers vector k
/// at word 2k).
pub(crate) const ADC_VECTOR: usize = 0x2a / 2;

const ADEN: u8 = 0x80;
const ADSC: u8 = 0x40;
const ADATE: u8 = 0x20;
const ADIF: u8 = 0x10;
const ADIE: u8 = 0x08;
/// ADCSRA's bits kept as written: ADEN, ADATE, ADIE and ADPS2:0 (ADSC and ADIF are the
/// conversions').
const ADCSRA_KEPT: u8 = ADEN | ADATE | ADIE | 0x07;
/// ADMUX's R/W bits (bit 4 is reserved) and ADCSRB's (ACME, ADTS2:0).
const ADMUX_BITS: u8 = 0xef;
const ADCSRB_BITS: u8 = 0x47;
const ADLAR: u8 = 0x20;

/// SimF's simulation temperature, °C: SPICE's 27 °C, which SimF does not let a netlist
/// change (`simf_devices::constants::TEMPERATURE`).
pub(crate) const TEMPERATURE: f64 = 27.0;

/// Table 24-2: the temperature sensor's typical output (°C, volts).
const SENSOR: [(f64, f64); 3] = [(-45.0, 0.242), (25.0, 0.314), (85.0, 0.380)];

/// The internal bandgap reference, typical (Table 29-11, Table 29-15's VINT): 1.1 V.
pub(crate) const BANDGAP: f64 = 1.1;

/// The voltages the ADC reads, in the order the core gives them: ADC0 to ADC5 (PC0 to
/// PC5), AREF, AVCC.
pub(crate) type Volts = [f64; 8];
const AREF: usize = 6;
const AVCC: usize = 7;

/// The temperature sensor's voltage at `celsius`: Table 24-2 between its points, the
/// nearest point's outside them.
pub(crate) fn sensor(celsius: f64) -> f64 {
    let [(t0, v0), (t1, v1), (t2, v2)] = SENSOR;
    if celsius <= t0 {
        v0
    } else if celsius <= t1 {
        v0 + (v1 - v0) * (celsius - t0) / (t1 - t0)
    } else if celsius <= t2 {
        v1 + (v2 - v1) * (celsius - t1) / (t2 - t1)
    } else {
        v2
    }
}

/// What starts a conversion automatically (ADTS2:0, Table 24-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    FreeRunning,
    Comparator,
    Int0,
    Timer0CompareA,
    Timer0Overflow,
    Timer1CompareB,
    Timer1Overflow,
    Timer1Capture,
}

impl Source {
    fn of(adcsrb: u8) -> Self {
        match adcsrb & 0x07 {
            0 => Source::FreeRunning,
            1 => Source::Comparator,
            2 => Source::Int0,
            3 => Source::Timer0CompareA,
            4 => Source::Timer0Overflow,
            5 => Source::Timer1CompareB,
            6 => Source::Timer1Overflow,
            _ => Source::Timer1Capture,
        }
    }

    /// The timer whose flag it is, with the flag's bit in TIFRn.
    pub(crate) fn timer_flag(self) -> Option<(usize, u8)> {
        match self {
            Source::Timer0CompareA => Some((0, 0x02)),
            Source::Timer0Overflow => Some((0, 0x01)),
            Source::Timer1CompareB => Some((1, 0x04)),
            Source::Timer1Overflow => Some((1, 0x01)),
            Source::Timer1Capture => Some((1, 0x20)),
            _ => None,
        }
    }
}

/// A conversion under way.
#[derive(Debug, Clone, Copy)]
struct Conversion {
    /// The edges of its sample and of its end.
    hold: u64,
    end: u64,
    /// MUX3:0 and REFS1:0 as read at its start.
    channel: u8,
    refs: u8,
    /// The voltages at its sample, with the tick they were taken at.
    sample: Option<(Ticks, Volts)>,
}

/// What bringing the ADC up to date did that the core must act on.
#[derive(Debug, Default)]
pub(crate) struct AdcReport {
    /// It stopped at a sample whose voltages it does not have (joined to a circuit: the
    /// scheduler gives them).
    pub(crate) blocked: bool,
    /// The conversions it started, each (edge, division), for the clock warning.
    pub(crate) started: Vec<(u64, u64)>,
    /// A conversion of a channel the DIP package does not have: the error's words.
    pub(crate) forbidden: Option<String>,
    /// A register read or written while PRR stops it.
    pub(crate) frozen: Option<&'static str>,
}

/// The ADC: see the module documentation.
#[derive(Debug, Clone)]
pub(crate) struct Adc {
    admux: u8,
    /// ADCSRA's kept bits ([`ADCSRA_KEPT`]), and ADIF.
    adcsra: u8,
    adif: bool,
    adcsrb: u8,
    /// The edge its prescaler counts from.
    origin: u64,
    /// Whether the next conversion is a first (extended) one.
    first: bool,
    /// A conversion asked for (ADSC, Idle sleep) at this edge, starting at the next ADC
    /// clock edge after it.
    pending: Option<u64>,
    conversion: Option<Conversion>,
    /// The 10-bit result, and whether reading ADCL has locked it until ADCH is read.
    result: u16,
    locked: bool,
    /// The rising edges of the selected trigger source's flag not handled yet, in order.
    triggers: VecDeque<u64>,
    /// Where it has been brought up to.
    base: u64,
    /// PRR's PRADC: stopped since this edge.
    frozen: Option<u64>,
}

impl Default for Adc {
    fn default() -> Self {
        Self {
            admux: 0,
            adcsra: 0,
            adif: false,
            adcsrb: 0,
            origin: 0,
            first: true,
            pending: None,
            conversion: None,
            result: 0,
            locked: false,
            triggers: VecDeque::new(),
            base: 0,
            frozen: None,
        }
    }
}

/// Whether the register at data address `address` is the ADC's.
pub(crate) fn owns(address: u16) -> bool {
    (ADCL..=ADMUX).contains(&address)
}

/// The register's name.
pub(crate) fn name(address: u16) -> &'static str {
    match address {
        ADCL => "ADCL",
        ADCH => "ADCH",
        ADCSRA => "ADCSRA",
        ADCSRB => "ADCSRB",
        _ => "ADMUX",
    }
}

/// The division of ADPS2:0 (Table 24-5: 000 divides by 2 too).
fn division(adcsra: u8) -> u64 {
    1 << (adcsra & 0x07).max(1)
}

/// What a store to ADMUX may not do: a reserved reference (REFS 10) or channel (MUX
/// 1001 to 1101).
fn check_admux(admux: u8) -> Result<(), String> {
    if admux & 0xc0 == 0x80 {
        return Err("the reserved REFS1:0 value 10 in ADMUX (Table 24-3)".to_string());
    }
    let mux = admux & 0x0f;
    if (0b1001..=0b1101).contains(&mux) {
        return Err(format!(
            "the reserved MUX3:0 value {mux:04b} in ADMUX (Table 24-4)"
        ));
    }
    Ok(())
}

/// The words of the error for a channel the DIP package does not have, if `channel` is
/// one (ADC6, ADC7): `what` is what reads it.
pub(crate) fn missing_channel(channel: u8, what: &str) -> Option<String> {
    matches!(channel, 6 | 7).then(|| {
        format!(
            "{what} ADC{channel}, an input the 28-pin DIP package SimF models does not \
             have (only the TQFP and VQFN packages do, §1)"
        )
    })
}

/// The result of converting `volts` on `channel` against `refs`: V·1024/VREF rounded to
/// the nearest code, 1023 from 1022.5 LSB up, 0 below 0.5 LSB.
fn code(volts: &Volts, channel: u8, refs: u8) -> u16 {
    let v = match channel {
        0..=5 => volts[channel as usize],
        0b1000 => sensor(TEMPERATURE),
        0b1110 => BANDGAP,
        _ => 0.0,
    };
    let vref = match refs {
        0 => volts[AREF],
        1 => volts[AVCC],
        _ => BANDGAP,
    };
    if v >= vref {
        1023
    } else if v <= 0.0 {
        0
    } else {
        // The nearest code: the ideal transitions lie at k + 0.5 LSB (§24.6.3).
        ((v * 1024.0 / vref + 0.5).floor() as u16).min(1023)
    }
}

impl Adc {
    fn enabled(&self) -> bool {
        self.adcsra & ADEN != 0
    }

    fn auto(&self) -> bool {
        self.adcsra & ADATE != 0
    }

    /// The selected trigger source.
    pub(crate) fn source(&self) -> Source {
        Source::of(self.adcsrb)
    }

    /// ADCSRB's ACME, for the comparator.
    pub(crate) fn acme(&self) -> bool {
        self.adcsrb & 0x40 != 0
    }

    /// ADMUX's MUX2:0, for the comparator.
    pub(crate) fn mux(&self) -> u8 {
        self.admux & 0x07
    }

    /// Whether ADEN is set, for the comparator.
    pub(crate) fn is_enabled(&self) -> bool {
        self.enabled()
    }

    /// The source whose flag's rising edges it takes now, if any: auto triggering, other
    /// than free running.
    pub(crate) fn listens_to(&self) -> Option<Source> {
        let source = self.source();
        (self.enabled() && self.auto() && source != Source::FreeRunning && self.frozen.is_none())
            .then_some(source)
    }

    fn busy(&self) -> bool {
        self.conversion.is_some() || self.pending.is_some()
    }

    /// Whether a conversion is under way (or about to start) and PRR does not stop it.
    pub(crate) fn converting(&self) -> bool {
        self.busy() && self.frozen.is_none()
    }

    /// The first rising edge of its clock strictly after edge `after`.
    fn next_clock(&self, after: u64) -> u64 {
        let d = division(self.adcsra);
        self.origin + ((after.saturating_sub(self.origin)) / d + 1) * d
    }

    /// The edge of its next event, if one is coming: a conversion's start, sample or
    /// end, or a trigger.
    pub(crate) fn next_event(&self) -> Option<u64> {
        if self.frozen.is_some() {
            return None;
        }
        let pending = self.pending.map(|w| self.next_clock(w));
        let conversion = self
            .conversion
            .map(|c| if c.sample.is_none() { c.hold } else { c.end });
        [pending, conversion, self.triggers.front().copied()]
            .into_iter()
            .flatten()
            .min()
    }

    /// The edge of the sample it needs and does not have, if any (while stopped, none
    /// that the stop will move).
    pub(crate) fn hold_needed(&self) -> Option<u64> {
        self.conversion
            .filter(|c| c.sample.is_none() && self.frozen.is_none_or(|since| c.hold <= since))
            .map(|c| c.hold)
    }

    /// The voltages of the sample under way, taken at `tick` (the tick of its edge now).
    pub(crate) fn give_sample(&mut self, tick: Ticks, volts: Volts) {
        if let Some(c) = &mut self.conversion {
            c.sample = Some((tick, volts));
        }
    }

    /// The sample given to the conversion under way: its edge and the tick it was
    /// taken at.
    pub(crate) fn given(&self) -> Option<(u64, Ticks)> {
        self.conversion
            .and_then(|c| c.sample.map(|(t, _)| (c.hold, t)))
    }

    /// Forgets the sample given to the conversion under way.
    pub(crate) fn forget_sample(&mut self) {
        if let Some(c) = &mut self.conversion {
            c.sample = None;
        }
    }

    /// Starts a conversion at edge `start`: a trigger's (`auto`) or at an ADC clock edge.
    fn start(&mut self, start: u64, auto: bool, out: &mut AdcReport) {
        let d = division(self.adcsra);
        let (hold, end) = match (self.first, auto) {
            (false, false) => (start + 3 * d / 2, start + 13 * d),
            (true, false) => (start + 27 * d / 2, start + 25 * d),
            (false, true) => (start + 2 * d, start + 27 * d / 2),
            (true, true) => (start + 14 * d, start + 51 * d / 2),
        };
        let channel = self.admux & 0x0f;
        if let Some(words) = missing_channel(channel, "the ADC converts") {
            out.forbidden.get_or_insert(words);
        }
        self.conversion = Some(Conversion {
            hold,
            end,
            channel,
            refs: self.admux >> 6,
            sample: None,
        });
        out.started.push((start, d));
    }

    /// Brings it up to edge `edge`, taking each sample from `sample` (the voltages at a
    /// sample's edge, or `None` when it does not have them: it stops there).
    pub(crate) fn catch_up(
        &mut self,
        edge: u64,
        sample: &mut dyn FnMut(u64) -> Option<(Ticks, Volts)>,
        out: &mut AdcReport,
    ) {
        if self.frozen.is_some() {
            self.base = self.base.max(edge);
            return;
        }
        while let Some(at) = self.next_event().filter(|&e| e <= edge) {
            if self.triggers.front() == Some(&at) {
                self.triggers.pop_front();
                // Ignored while a conversion runs, up to its end edge.
                if self.enabled() && self.auto() && !self.busy() {
                    self.origin = at;
                    self.start(at, true, out);
                }
                continue;
            }
            if let Some(w) = self.pending
                && self.next_clock(w) == at
            {
                self.pending = None;
                self.start(at, false, out);
                continue;
            }
            let Some(c) = &mut self.conversion else {
                break;
            };
            if c.sample.is_none() {
                match sample(c.hold) {
                    Some(given) => c.sample = Some(given),
                    None => {
                        out.blocked = true;
                        self.base = self.base.max(at.saturating_sub(1));
                        return;
                    }
                }
                continue;
            }
            // The end: the result (unless ADCL's read locked the data registers), ADIF.
            let c = self.conversion.take().unwrap();
            let (_, volts) = c.sample.unwrap();
            if !self.locked {
                self.result = code(&volts, c.channel, c.refs);
            }
            self.adif = true;
            self.first = false;
            if self.auto() && self.source() == Source::FreeRunning {
                self.start(at, false, out);
            }
        }
        self.base = self.base.max(edge);
    }

    /// A rising edge of `source`'s flag at edge `at`: a trigger if it is the source it
    /// listens to.
    pub(crate) fn raise(&mut self, source: Source, at: u64) {
        if self.listens_to() == Some(source) {
            let k = self.triggers.partition_point(|&e| e <= at);
            self.triggers.insert(k, at);
        }
    }

    /// A store to its register `address` ending at edge `edge` (it has been brought up
    /// to `edge`): `level` says whether a source's flag is set now.
    pub(crate) fn write(
        &mut self,
        address: u16,
        value: u8,
        mask: u8,
        edge: u64,
        level: &dyn Fn(Source) -> bool,
        out: &mut AdcReport,
    ) -> Result<(), String> {
        if self.frozen.is_some() {
            out.frozen = Some(name(address));
            return Ok(());
        }
        match address {
            ADMUX => {
                let admux = (self.admux & !mask | value & mask) & ADMUX_BITS;
                check_admux(admux)?;
                self.admux = admux;
            }
            ADCSRA => {
                let was_enabled = self.enabled();
                let written = value & mask;
                if written & ADIF != 0 {
                    self.adif = false;
                }
                self.adcsra = (self.adcsra & !mask | value & mask) & ADCSRA_KEPT;
                if self.enabled() && !was_enabled {
                    self.origin = edge;
                    self.first = true;
                } else if !self.enabled() && was_enabled {
                    // Off: the conversion under way is dropped (ruling 6).
                    self.conversion = None;
                    self.pending = None;
                    self.triggers.clear();
                }
                if written & ADSC != 0 && self.enabled() && !self.busy() {
                    self.pending = Some(edge);
                }
            }
            ADCSRB => {
                let before = self.signal(level);
                self.adcsrb = (self.adcsrb & !mask | value & mask) & ADCSRB_BITS;
                let source = self.source();
                self.triggers.clear();
                // From a clear source to a set one is an edge; to free running none.
                if source != Source::FreeRunning
                    && !before
                    && level(source)
                    && self.enabled()
                    && self.auto()
                    && !self.busy()
                {
                    self.origin = edge;
                    self.start(edge, true, out);
                }
            }
            _ => {} // ADCL, ADCH: read-only.
        }
        Ok(())
    }

    /// The trigger signal now: the selected source's flag (ADIF in free running).
    fn signal(&self, level: &dyn Fn(Source) -> bool) -> bool {
        match self.source() {
            Source::FreeRunning => self.adif,
            source => level(source),
        }
    }

    /// Its register `address` as an instruction reads it (it has been brought up to
    /// the read's edge): reading ADCL locks the data registers, reading ADCH unlocks
    /// them.
    pub(crate) fn read(&mut self, address: u16, out: &mut AdcReport) -> u8 {
        if self.frozen.is_some() {
            out.frozen = Some(name(address));
            return 0;
        }
        let value = self.peek(address);
        match address {
            ADCL => self.locked = true,
            ADCH => self.locked = false,
            _ => {}
        }
        value
    }

    /// Its register `address` now, without side effects.
    pub(crate) fn peek(&self, address: u16) -> u8 {
        if self.frozen.is_some() {
            return 0;
        }
        let shown = if self.admux & ADLAR != 0 {
            self.result << 6
        } else {
            self.result
        };
        match address {
            ADCL => shown as u8,
            ADCH => (shown >> 8) as u8,
            ADCSRA => {
                self.adcsra | if self.busy() { ADSC } else { 0 } | if self.adif { ADIF } else { 0 }
            }
            ADCSRB => self.adcsrb,
            _ => self.admux,
        }
    }

    /// Whether it requests its interrupt: ADIF and ADIE.
    pub(crate) fn requests(&self) -> bool {
        self.adif && self.adcsra & ADIE != 0
    }

    /// Its interrupt is entered: ADIF is cleared.
    pub(crate) fn enter(&mut self) {
        self.adif = false;
    }

    /// The chip enters Idle sleep at edge `edge`: a conversion starts as if ADSC were
    /// written there, if ADEN is set, auto triggering off and none runs (§24.6).
    pub(crate) fn sleep(&mut self, edge: u64) {
        if self.enabled() && !self.auto() && !self.busy() && self.frozen.is_none() {
            self.pending = Some(edge);
        }
    }

    /// PRR's PRADC at edge `edge` (it has been brought up to `edge`): stopped, or let go
    /// with every time it keeps moved by how long it was stopped. Returns whether it was
    /// stopped while enabled (the datasheet says to disable it first).
    pub(crate) fn set_power(&mut self, stopped: bool, edge: u64) -> bool {
        match (self.frozen, stopped) {
            (None, true) => {
                self.frozen = Some(edge);
                self.triggers.clear();
                self.enabled()
            }
            (Some(since), false) => {
                self.frozen = None;
                let shift = edge - since;
                self.origin += shift;
                if let Some(w) = &mut self.pending {
                    *w += shift;
                }
                if let Some(c) = &mut self.conversion {
                    // A sample taken before the stop stays where it was.
                    if c.hold > since {
                        c.hold += shift;
                    }
                    c.end += shift;
                }
                self.base = edge;
                false
            }
            _ => false,
        }
    }
}

// --- The analog comparator (§23) ---

/// ACSR's data address, and the comparator's interrupt vector: Table 12-6's
/// ANALOG_COMP at word 0x002E.
pub(crate) const ACSR: u16 = 0x50;
pub(crate) const COMPARATOR_VECTOR: usize = 0x2e / 2;

const ACD: u8 = 0x80;
const ACBG: u8 = 0x40;
const ACO: u8 = 0x20;
const ACI: u8 = 0x10;
const ACIE: u8 = 0x08;
const ACIC: u8 = 0x04;
/// ACSR's bits kept as written: all but ACO and ACI.
const ACSR_KEPT: u8 = 0xcf;

/// The comparisons a circuit gives it: positive input 0 (AIN0) or 1 (the bandgap)
/// against negative input 0 (AIN1) or 1 to 6 (ADC0 to ADC5), comparison `7·p + m`.
pub(crate) const COMPARISONS: usize = 14;

/// The comparator (§23): it reads one of [`COMPARISONS`] comparisons, as ACBG, ACME,
/// ADEN, PRADC and MUX2:0 select it (Table 23-1), and outputs 0 while ACD is set. Its
/// output goes through a synchronizer: latched at the falling edge of the CPU clock at
/// or after a change, seen in ACO and by the edge detector that sets ACI from the
/// second rising edge after the latch (1.5 to 2.5 cycles: §23.3.2's "1 - 2 clock
/// cycles", the ruling C1). With ACIC, Timer1's capture front end reads the output
/// instead of ICP1 (its own synchronizer and noise canceler, the 7e2 ruling).
#[derive(Debug, Clone)]
pub(crate) struct Comparator {
    acsr: u8,
    aci: bool,
    /// What each comparison reads, from outside.
    inputs: [Schedule; COMPARISONS],
    /// The comparison read from each tick on (None: ACD, output 0), in order, and the
    /// one read before the first.
    selection: VecDeque<(Ticks, Option<usize>)>,
    selected: Option<usize>,
    /// ACIC in time, and whether it has ever been set since the reset.
    acic: Schedule,
    ever_acic: bool,
    /// The synchronizer's output as seen, and the last latch handled.
    synced: bool,
    seen: Ticks,
    /// Whether it may hold changes to forget.
    held: bool,
    /// A sleep mode stops its clock (the 7g2b call C6): its synchronizer latches nothing.
    frozen: bool,
    /// Where it was let go: its first latch from there reads the output whatever came
    /// before (a change made while it stood still is seen then, once).
    resume: Option<Ticks>,
}

impl Default for Comparator {
    fn default() -> Self {
        Self {
            acsr: 0,
            aci: false,
            inputs: Default::default(),
            selection: VecDeque::new(),
            selected: Some(0),
            acic: Schedule::default(),
            ever_acic: false,
            synced: false,
            seen: 0,
            held: false,
            frozen: false,
            resume: None,
        }
    }
}

/// What a store to ACSR did that the core must act on.
#[derive(Debug, Default)]
pub(crate) struct AcsrWrite {
    /// What it changed that the datasheet advises against: the end of a sentence
    /// "wrote ACSR ...".
    pub(crate) warning: Option<&'static str>,
}

impl Comparator {
    /// From `at` on, comparison `k` reads `high`.
    pub(crate) fn set_input(&mut self, k: usize, high: bool, at: Ticks) {
        self.inputs[k].set(at, high);
        self.held = true;
    }

    /// Comparison `k` read `high` from before the start: no change.
    pub(crate) fn set_initial(&mut self, k: usize, high: bool) {
        self.inputs[k].set_base(high);
        if self.selected == Some(k) && self.selection.is_empty() {
            self.synced = high;
        }
    }

    /// A reset at `at`: ACSR to 0 (AIN0 against AIN1, enabled), ACIC off; the inputs
    /// stay, and the synchronizer goes on.
    pub(crate) fn reset(&mut self, at: Ticks) {
        self.acsr = 0;
        self.aci = false;
        self.select(Some(0), at);
        if self.acic.at(Some(at)) {
            self.acic.set(at, false);
        }
    }

    /// A sleep mode stops its clock (brought up to date first): from here on its
    /// synchronizer latches nothing.
    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }

    /// Let go at rising edge `r` of the CPU clock: what the output did while it stood
    /// still is not latched, but its first latch from `r` on reads the output, and a
    /// level that differs from the one seen before is seen there as a change.
    pub(crate) fn thaw(&mut self, r: Ticks, clock: &Clock) {
        if !std::mem::take(&mut self.frozen) {
            return;
        }
        if let Some(last) = r.checked_sub(1).and_then(|t| clock.falling_until(t)) {
            self.seen = self.seen.max(last);
        }
        self.resume = Some(r);
        self.held = true;
    }

    /// The comparison read at `t`.
    fn selected_at(&self, t: Ticks) -> Option<usize> {
        let k = self.selection.partition_point(|&(at, _)| at <= t);
        if k == 0 {
            self.selected
        } else {
            self.selection[k - 1].1
        }
    }

    /// From `at` on, it reads comparison `k` (None: off).
    fn select(&mut self, k: Option<usize>, at: Ticks) {
        if self.selected_at(at) != k {
            let i = self.selection.partition_point(|&(t, _)| t < at);
            self.selection.truncate(i);
            self.selection.push_back((at, k));
            self.held = true;
        }
    }

    /// Its output at `t`, before the synchronizer.
    pub(crate) fn output(&self, t: Ticks) -> bool {
        self.selected_at(t)
            .is_some_and(|k| self.inputs[k].at(Some(t)))
    }

    /// A tick at or after `from` where its output may change, if any is known.
    pub(crate) fn next_output_change(&self, from: Ticks) -> Option<Ticks> {
        let input = self
            .selected_at(from)
            .and_then(|k| self.inputs[k].first_from(from));
        let selection = self
            .selection
            .iter()
            .find(|&&(t, _)| t >= from)
            .map(|&(t, _)| t);
        let resume = self.resume.filter(|&r| r >= from);
        [input, selection, resume].into_iter().flatten().min()
    }

    /// The next change the synchronizer sees: its latch, the tick it is seen at, and
    /// the level. None while it is stopped.
    fn next_seen(&self, clock: &Clock) -> Option<(Ticks, Ticks, bool)> {
        if self.frozen {
            return None;
        }
        let mut from = self.seen + 1;
        loop {
            let t = self.next_output_change(from)?;
            let latch = clock.falling_from(t);
            let level = self.output(latch);
            if level != self.synced {
                return Some((latch, clock.rising_after(latch, 2), level));
            }
            from = latch + 1;
        }
    }

    /// The tick at which the synchronizer next shows a change, if one is known.
    pub(crate) fn next_event(&self, clock: &Clock) -> Option<Ticks> {
        self.next_seen(clock).map(|(_, seen, _)| seen)
    }

    /// Brings the synchronizer up to tick `t`: each change seen by then sets ACO and,
    /// if ACIS selects its edge, ACI. Returns the ticks at which ACI rose.
    pub(crate) fn catch_up(&mut self, t: Ticks, clock: &Clock) -> Vec<Ticks> {
        let mut risen = Vec::new();
        while let Some((latch, seen, level)) = self.next_seen(clock).filter(|&(_, s, _)| s <= t) {
            self.synced = level;
            self.seen = latch;
            let fires = match self.acsr & 0x03 {
                0b10 => !level,
                0b11 => level,
                _ => true,
            };
            if fires && !self.aci {
                risen.push(seen);
            }
            self.aci |= fires;
        }
        // Every latch whose change would be seen by `t` has been handled: the last of
        // them is handled too, changed or not, so what was read before it can be
        // forgotten. (Not for an unbounded `t`, which no latch reaches.)
        if let Some(mut latch) = clock.falling_until(t).filter(|_| t < Ticks::MAX / 2) {
            while clock.rising_after(latch, 2) > t {
                match latch.checked_sub(1).and_then(|l| clock.falling_until(l)) {
                    Some(l) => latch = l,
                    None => return risen,
                }
            }
            self.seen = self.seen.max(latch);
        }
        risen
    }

    /// With no clock edge in (`after`, `to`] (the oscillator stopped, asleep), keeps only
    /// the last change there of each input: the synchronizer latches them all at the
    /// first falling edge after `to`, which reads the level they leave.
    pub(crate) fn squash(&mut self, after: Ticks, to: Ticks) {
        for input in &mut self.inputs {
            input.squash(after, to);
        }
    }

    /// How many changes of its inputs it still holds, for the tests.
    #[cfg(test)]
    pub(crate) fn held_inputs(&self) -> usize {
        self.inputs.iter().map(Schedule::len).sum()
    }

    /// Whether it holds changes of its inputs, its selection or ACIC.
    pub(crate) fn holds_changes(&self) -> bool {
        self.held
    }

    /// Forgets what it read before tick `t`: nothing reads its inputs there any more.
    pub(crate) fn forget_until(&mut self, t: Ticks) {
        let t = t.min(self.seen);
        for input in &mut self.inputs {
            input.prune(t);
        }
        while let Some(&(at, k)) = self.selection.front() {
            if at > t {
                break;
            }
            self.selected = k;
            self.selection.pop_front();
        }
        self.acic.prune(t);
        if self.resume.is_some_and(|r| r <= t) {
            self.resume = None;
        }
        self.held = self.inputs.iter().any(|s| !s.is_empty())
            || !self.selection.is_empty()
            || !self.acic.is_empty()
            || self.resume.is_some();
    }

    /// Whether ACIC routes it to Timer1's capture at `t`, and whether it ever has.
    pub(crate) fn captures_at(&self, t: Ticks) -> bool {
        self.ever_acic && self.acic.at(Some(t))
    }

    pub(crate) fn ever_captures(&self) -> bool {
        self.ever_acic
    }

    /// The first change of ACIC at or after `from`.
    pub(crate) fn acic_change_from(&self, from: Ticks) -> Option<Ticks> {
        self.acic.first_from(from)
    }

    /// The comparison it reads, as the registers say: off with ACD; the bandgap or
    /// AIN0; ADC`mux` (`acme`: ACME set, the ADC off and not stopped) or AIN1.
    pub(crate) fn chosen(&self, acme: Option<u8>) -> Option<usize> {
        if self.acsr & ACD != 0 {
            return None;
        }
        let plus = usize::from(self.acsr & ACBG != 0);
        let minus = acme.map_or(0, |m| 1 + usize::from(m));
        Some(7 * plus + minus.min(6))
    }

    /// From `at` on, it reads what the registers say (`acme` as [`Comparator::chosen`]).
    pub(crate) fn reselect(&mut self, acme: Option<u8>, at: Ticks) {
        let k = self.chosen(acme);
        self.select(k, at);
    }

    /// A store to ACSR ending at tick `at` (brought up to `at`).
    pub(crate) fn write(&mut self, value: u8, mask: u8, at: Ticks) -> Result<AcsrWrite, String> {
        let new = (self.acsr & !mask | value & mask) & ACSR_KEPT;
        if new & 0x03 == 0b01 {
            return Err("the reserved ACIS1:0 value 01 in ACSR (Table 23-2)".to_string());
        }
        let mut out = AcsrWrite::default();
        let changed = self.acsr ^ new;
        if self.acsr & ACIE != 0 {
            if changed & ACD != 0 {
                out.warning = Some(
                    "changing ACD while ACIE was set: the datasheet says to clear ACIE first, \
                     \"Otherwise an interrupt can occur when the bit is changed\" (§23.3.2); \
                     SimF sets ACI if the output's change is an edge ACIS selects",
                );
            } else if changed & 0x03 != 0 {
                out.warning = Some(
                    "changing ACIS1:0 while ACIE was set: the datasheet says to clear ACIE \
                     first, \"Otherwise an interrupt can occur when the bits are changed\" \
                     (§23.3.2); SimF gives no interrupt for the change itself",
                );
            }
        }
        if value & mask & ACI != 0 {
            self.aci = false;
        }
        if changed & ACIC != 0 {
            self.ever_acic = true;
            self.held = true;
            self.acic.set(at, new & ACIC != 0);
        }
        self.acsr = new;
        Ok(out)
    }

    /// ACSR as an instruction reads it (brought up to the read).
    pub(crate) fn read(&self) -> u8 {
        self.acsr | if self.synced { ACO } else { 0 } | if self.aci { ACI } else { 0 }
    }

    /// ACI now.
    pub(crate) fn flag(&self) -> bool {
        self.aci
    }

    /// Whether ACIE is set: its interrupt may be requested.
    pub(crate) fn enabled(&self) -> bool {
        self.acsr & ACIE != 0
    }

    /// Whether it requests its interrupt: ACI and ACIE.
    pub(crate) fn requests(&self) -> bool {
        self.aci && self.enabled()
    }

    /// Its interrupt is entered: ACI is cleared.
    pub(crate) fn enter(&mut self) {
        self.aci = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_temperature_sensor_follows_table_24_2() {
        assert_eq!(sensor(-60.0), 0.242);
        assert_eq!(sensor(-45.0), 0.242);
        assert!((sensor(-10.0) - 0.278).abs() < 1e-12);
        assert_eq!(sensor(25.0), 0.314);
        assert!((sensor(27.0) - 0.3162).abs() < 1e-12);
        assert_eq!(sensor(85.0), 0.380);
        assert_eq!(sensor(100.0), 0.380);
    }
}
