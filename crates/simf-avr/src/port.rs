//! The I/O ports (DS40002061B §14, the ATmega328P's B, C and D): direction, output or pull-up, and the
//! input synchronizer.
//!
//! Each pin's level is what drives it from outside: on its own, what it drives when it
//! is an output; joined to a circuit, its node's level, whatever drives it (Figure
//! 14-2 reads the pin, not PORTx). The program reads it through a synchronizer: an
//! instruction starting at a rising edge of the clock reads the levels as they were at
//! the falling edge before it (an external change is seen ½ to 1½ cycles later, and a
//! written output one cycle later, as the datasheet's Figure 14-4 shows).
//!
//! What drives the pins from outside is a list of changes per pin, each from its time
//! on, which may lie ahead of the processor: each read takes the levels in effect at its
//! time. A port's direction and output change at the end of the instruction that writes
//! them; a read just before that end sees them as they were.

use std::collections::VecDeque;
use std::fmt;

use crate::clock::Clock;

pub use simf_mcu::Drive;

/// A time: half periods of the clock source. Without a prescaler a CPU cycle is 2
/// ticks; on its own, from reset, cycle k spans ticks 2k to 2k + 2 and its falling edge
/// is at 2k + 1.
pub type Ticks = simf_mcu::Ticks;

/// An I/O port: the ATmega328P has B, C and D (PC0–PC6), the ATmega2560 all of them
/// (PG0–PG5), eight pins each but where noted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[allow(missing_docs)] // The letters say it.
pub enum PortId {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    J,
    K,
    L,
}

/// A pin of a port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pin {
    /// Its port.
    pub port: PortId,
    /// Its bit, 0–7.
    pub bit: u8,
}

impl Pin {
    /// Pin `bit` of `port`.
    pub const fn new(port: PortId, bit: u8) -> Self {
        Self { port, bit }
    }

    /// PBn.
    pub const fn b(bit: u8) -> Self {
        Self::new(PortId::B, bit)
    }

    /// PCn.
    pub const fn c(bit: u8) -> Self {
        Self::new(PortId::C, bit)
    }

    /// PDn.
    pub const fn d(bit: u8) -> Self {
        Self::new(PortId::D, bit)
    }
}

impl fmt::Display for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "P{:?}{}", self.port, self.bit)
    }
}

/// A pin's drive changing, at the end of the instruction that changed it (or at a
/// reset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinChange {
    /// When.
    pub ticks: Ticks,
    /// Which pin.
    pub pin: Pin,
    /// What it drives from then on.
    pub drive: Drive,
}

/// What a peripheral's override signals do to a pin (DS40002061B §14.3.1, Tables 14-4
/// to 14-11): each `Some` replaces what the port registers would give, each `None`
/// leaves it to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Override {
    /// The direction (DDOE/DDOV): an output if true, instead of DDxn.
    pub(crate) direction: Option<bool>,
    /// The output level (PVOE/PVOV), instead of PORTxn (or a timer's compare output).
    pub(crate) level: Option<bool>,
    /// The pull-up of an input (PUOE/PUOV). Left to the port, an input's pull-up is
    /// PORTxn·!PUD, whatever DDxn says when the direction is overridden.
    pub(crate) pull_up: Option<bool>,
}

/// A level in time: `base` until the first change of `changes`, each (tick, level) from
/// its tick on, in time order.
#[derive(Debug, Clone, Default)]
pub(crate) struct Schedule {
    base: bool,
    changes: VecDeque<(Ticks, bool)>,
}

impl Schedule {
    /// The level at `t`, or before any change if `t` is `None` (before reset).
    #[inline]
    pub(crate) fn at(&self, t: Option<Ticks>) -> bool {
        let Some(t) = t else {
            return self.base;
        };
        let k = self.changes.partition_point(|&(at, _)| at <= t);
        if k == 0 {
            self.base
        } else {
            self.changes[k - 1].1
        }
    }

    /// When the level at `t` began: the tick of the last change at or before `t`, or
    /// `None` if it has held from before every change.
    pub(crate) fn since(&self, t: Ticks) -> Option<Ticks> {
        let k = self.changes.partition_point(|&(at, _)| at <= t);
        let level = self.at(Some(t));
        // A change to the level it already had is no change: back to the first of the
        // changes to this level since another.
        let mut j = k;
        while j > 0 && self.changes[j - 1].1 == level {
            j -= 1;
        }
        if j == k || (j == 0 && self.base == level) {
            None
        } else {
            Some(self.changes[j].0)
        }
    }

    /// The first tick after `t` at which the level is not what it is at `t`.
    #[inline]
    pub(crate) fn next_change(&self, t: Ticks) -> Option<Ticks> {
        let level = self.at(Some(t));
        let k = self.changes.partition_point(|&(at, _)| at <= t);
        self.changes
            .iter()
            .skip(k)
            .find(|&&(_, l)| l != level)
            .map(|&(at, _)| at)
    }

    /// The ticks after `t` at which the level changes, in order.
    #[inline]
    pub(crate) fn changes_after(&self, t: Ticks) -> impl Iterator<Item = (Ticks, bool)> + '_ {
        let k = self.changes.partition_point(|&(at, _)| at <= t);
        self.changes.iter().skip(k).copied()
    }

    /// Its changes at or after `from`, in order.
    #[inline]
    pub(crate) fn changes_from(&self, from: Ticks) -> impl Iterator<Item = (Ticks, bool)> + '_ {
        let k = self.changes.partition_point(|&(at, _)| at < from);
        self.changes.iter().skip(k).copied()
    }

    /// The tick of its first change at or after `from`.
    #[inline]
    pub(crate) fn first_from(&self, from: Ticks) -> Option<Ticks> {
        let k = self.changes.partition_point(|&(at, _)| at < from);
        self.changes.get(k).map(|&(at, _)| at)
    }

    /// From `at` on, the level is `high` (until a later change); a change already at that
    /// tick is replaced.
    #[inline]
    pub(crate) fn set(&mut self, at: Ticks, high: bool) {
        let k = self.changes.partition_point(|&(t, _)| t < at);
        if self.changes.get(k).is_some_and(|&(t, _)| t == at) {
            self.changes[k].1 = high;
        } else {
            self.changes.insert(k, (at, high));
        }
    }

    /// The level from before every change.
    #[inline]
    pub(crate) fn set_base(&mut self, high: bool) {
        self.base = high;
    }

    /// Folds the changes at or before `t` into `base`: nothing reads the level before
    /// `t` any more.
    #[inline]
    pub(crate) fn prune(&mut self, t: Ticks) {
        while let Some(&(at, level)) = self.changes.front() {
            if at > t {
                break;
            }
            self.base = level;
            self.changes.pop_front();
        }
    }

    /// Keeps only the last of its changes in (`after`, `to`]: nothing reads the level
    /// between them any more, only from the last on, and a search for the next change
    /// from `after` on finds that one.
    #[inline]
    pub(crate) fn squash(&mut self, after: Ticks, to: Ticks) {
        let first = self.changes.partition_point(|&(at, _)| at <= after);
        let end = self.changes.partition_point(|&(at, _)| at <= to);
        if end > first + 1 {
            self.changes.drain(first..end - 1);
        }
    }

    /// How many changes it holds.
    #[cfg(test)]
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.changes.len()
    }

    /// Whether it holds no change.
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

/// A port's registers and what drives its pins from outside.
#[derive(Debug, Clone)]
pub(crate) struct Port {
    pub(crate) ddr: u8,
    pub(crate) port: u8,
    /// The pins a timer's compare output drives instead of PORTx (§15.6: the direction
    /// is still DDRx's), and the levels it drives.
    overridden: u8,
    compare: u8,
    /// The serial interfaces' overrides of each pin (USART0, SPI, TWI): they win over a
    /// compare output (Table 14-5's PB3: MOSI before OC2A).
    serial: [Override; 8],
    /// The pins with a serial override, for a quick look.
    serial_pins: u8,
    /// On its own (not joined): each pin's direction and output level in time, from the
    /// ends of the instructions that wrote them and the timers' changes.
    directions: [Schedule; 8],
    outputs: [Schedule; 8],
    /// Whether the instruction executing has written DDR or PORT.
    written: bool,
    /// The pins that are I/O pins: PC7 does not exist, and an oscillator or the RESET
    /// pin may take others. Their bits read 0 and ignore writes.
    pub(crate) mask: u8,
    /// Joined to a circuit: every pin reads its node, outputs too.
    joined: bool,
    external: [Schedule; 8],
    /// The ticks at which a pin's level may change that the interrupt logic has not
    /// sampled yet (outside changes and the ends of writes), in time order.
    unsampled: VecDeque<Ticks>,
    /// Each pin's latest change of what drives it or of its direction or output, for
    /// a quick look whether there is anything to sample.
    last_change: [Option<Ticks>; 8],
    /// The pins a peripheral has taken from the port now (Timer2's oscillator: PB6 and
    /// PB7, Table 14-4), and when each was taken or given back: taken, a pin's bits of
    /// DDRx, PORTx and PINx read 0 and ignore writes.
    taken: u8,
    taken_at: [Schedule; 8],
    /// Whether a pin has been taken since the reset: until then nothing is looked up.
    ever_taken: bool,
    /// The pins whose digital input DIDR0 or DIDR1 disables now (§24.9.5, §23.3.3), and
    /// when each was disabled or enabled: disabled, a pin reads 0 to the synchronizer
    /// (PINx, the interrupts, the peripherals that read it), whatever drives it.
    disabled: u8,
    disabled_at: [Schedule; 8],
    /// Whether a pin's input has been disabled since the reset.
    ever_disabled: bool,
}

impl Port {
    pub(crate) fn new(mask: u8, joined: bool) -> Self {
        Self {
            ddr: 0,
            port: 0,
            overridden: 0,
            compare: 0,
            serial: [Override::default(); 8],
            serial_pins: 0,
            directions: Default::default(),
            outputs: Default::default(),
            written: false,
            mask,
            joined,
            external: Default::default(),
            unsampled: VecDeque::new(),
            last_change: [None; 8],
            taken: 0,
            taken_at: Default::default(),
            ever_taken: false,
            disabled: 0,
            disabled_at: Default::default(),
            ever_disabled: false,
        }
    }

    /// The pins whose digital input is disabled now, for the tests.
    #[cfg(test)]
    #[inline]
    pub(crate) fn disabled(&self) -> u8 {
        self.disabled
    }

    /// From `at` on, the digital inputs of the pins `bits` are disabled, and the others'
    /// enabled: a pin that read 1 reads 0 from the first sample at or after `at` (and
    /// back), a change like any other.
    #[inline]
    pub(crate) fn set_disabled(&mut self, bits: u8, at: Ticks) {
        let changed = (self.disabled ^ bits) & self.mask;
        if changed == 0 {
            return;
        }
        self.ever_disabled = true;
        self.disabled = bits & self.mask;
        for bit in (0..8).filter(|b| changed & 1 << b != 0) {
            self.disabled_at[bit as usize].set(at, bits & 1 << bit != 0);
            self.note_change(bit, at);
        }
        self.may_change_at(at);
    }

    /// The pins whose input is disabled at tick `t` (`None`: before reset).
    #[inline(never)]
    fn disabled_at(&self, t: Option<Ticks>) -> u8 {
        if !self.ever_disabled {
            return 0;
        }
        (0..8).fold(0, |m, bit| m | u8::from(self.disabled_at[bit].at(t)) << bit)
    }

    /// The pins that read their level at tick `t`: the port's, neither taken by a
    /// peripheral nor with their input disabled.
    fn readable_at(&self, t: Option<Ticks>) -> u8 {
        let readable = self.mask & !self.taken_at(t);
        // (The check here, the rest out of line: the common case stays small.)
        if self.ever_disabled {
            readable & !self.disabled_at(t)
        } else {
            readable
        }
    }

    /// The pins that are the port's now: those writes reach.
    #[inline]
    pub(crate) fn pins(&self) -> u8 {
        self.mask & !self.taken
    }

    /// From `at` on, a peripheral takes the pins `bits` from the port: their DDRx and
    /// PORTx bits are cleared (they float, without pull-ups) and they read 0, from the
    /// first sample after `at`. A pin that read 1 then reads 0: a change like any other.
    #[inline]
    pub(crate) fn take(&mut self, bits: u8, at: Ticks) {
        self.ever_taken = true;
        self.taken |= bits;
        self.ddr &= !bits;
        self.port &= !bits;
        self.hand_over(bits, true, at);
    }

    /// From `at` on, the peripheral gives the pins `bits` back: inputs without pull-ups,
    /// as the take left their registers.
    #[inline]
    pub(crate) fn give(&mut self, bits: u8, at: Ticks) {
        self.taken &= !bits;
        self.hand_over(bits, false, at);
    }

    fn hand_over(&mut self, bits: u8, taken: bool, at: Ticks) {
        for bit in (0..8).filter(|b| bits & 1 << b != 0) {
            self.taken_at[bit as usize].set(at, taken);
            self.record_bit(bit, at);
            self.note_change(bit, at);
        }
        self.may_change_at(at);
    }

    /// The pins taken at tick `t` (`None`: before reset).
    fn taken_at(&self, t: Option<Ticks>) -> u8 {
        if !self.ever_taken {
            return 0;
        }
        (0..8).fold(0, |m, bit| m | u8::from(self.taken_at[bit].at(t)) << bit)
    }

    /// Notes that a pin's level may change at `t`.
    fn may_change_at(&mut self, t: Ticks) {
        let k = self.unsampled.partition_point(|&at| at <= t);
        self.unsampled.insert(k, t);
    }

    /// The next falling edge of `clock`, up to `until`, at which a pin's level may have
    /// changed since the last call, with the levels the latch takes there: a change at
    /// tick `t` is latched at the first falling edge at or after it.
    pub(crate) fn next_latched(&mut self, until: Ticks, clock: &Clock) -> Option<(Ticks, u8)> {
        let edge = clock.falling_from(*self.unsampled.front()?);
        if edge > until {
            return None;
        }
        while self
            .unsampled
            .front()
            .is_some_and(|&t| clock.falling_from(t) == edge)
        {
            self.unsampled.pop_front();
        }
        Some((edge, self.levels(Some(edge))))
    }

    /// The levels at `t`, the first tick not sampled yet, where they are taken with no
    /// clock (asleep: the interrupt logic's asynchronous detection).
    #[inline]
    pub(crate) fn take_at(&mut self, t: Ticks) -> u8 {
        while self.unsampled.front().is_some_and(|&at| at <= t) {
            self.unsampled.pop_front();
        }
        self.levels(Some(t))
    }

    /// The first tick at which a pin's level may change that is not sampled yet.
    #[inline]
    pub(crate) fn first_unsampled(&self) -> Option<Ticks> {
        self.unsampled.front().copied()
    }

    /// Before an instruction writes DDR or PORT.
    #[inline]
    pub(crate) fn before_write(&mut self) {
        self.written = true;
    }

    /// At the end of an instruction that wrote DDR or PORT, at `end`.
    #[inline]
    pub(crate) fn commit(&mut self, end: Ticks) {
        if self.written {
            self.written = false;
            self.record(end);
        }
    }

    /// Whether pin `bit` is an output: a peripheral's direction, or DDRx's.
    fn is_output(&self, bit: u8) -> bool {
        let m = 1 << bit;
        if self.serial_pins & m != 0
            && let Some(output) = self.serial[bit as usize].direction
        {
            return output;
        }
        self.ddr & m != 0
    }

    /// The pins that are outputs.
    fn outputs_now(&self) -> u8 {
        if self.serial_pins == 0 {
            return self.ddr;
        }
        (0..8).fold(0, |m, bit| m | u8::from(self.is_output(bit)) << bit)
    }

    /// The level pin `bit` drives as an output: a serial interface's, its compare
    /// output's, or PORTx's.
    fn output_level(&self, bit: u8) -> bool {
        let m = 1 << bit;
        if self.serial_pins & m != 0
            && let Some(high) = self.serial[bit as usize].level
        {
            return high;
        }
        if self.overridden & m != 0 {
            self.compare & m != 0
        } else {
            self.port & m != 0
        }
    }

    /// On its own, the pins' directions and output levels from `at` on (a change only
    /// where they differ).
    fn record(&mut self, at: Ticks) {
        for bit in 0..8u8 {
            self.record_bit(bit, at);
        }
    }

    /// On its own, pin `bit`'s direction and output level from `at` on. One pin at a
    /// time: a timer's change may be recorded after another timer's later change of
    /// another pin, which it must not date earlier.
    fn record_bit(&mut self, bit: u8, at: Ticks) {
        if self.joined || self.mask & 1 << bit == 0 {
            return;
        }
        let k = bit as usize;
        let direction = self.is_output(bit);
        let output = self.output_level(bit);
        let mut changed = false;
        for (schedule, level) in [
            (&mut self.directions[k], direction),
            (&mut self.outputs[k], output),
        ] {
            if schedule.at(Some(at)) != level {
                schedule.set(at, level);
                changed = true;
            }
        }
        if changed {
            self.may_change_at(at);
            self.note_change(bit, at);
        }
    }

    /// Pin `bit` may change at `at`.
    fn note_change(&mut self, bit: u8, at: Ticks) {
        let last = &mut self.last_change[bit as usize];
        *last = Some(last.map_or(at, |t| t.max(at)));
    }

    /// Whether pin `bit` may change at or after `from`: if not, there is nothing to
    /// sample from there.
    #[inline]
    pub(crate) fn changed_since(&self, bit: u8, from: Ticks) -> bool {
        self.last_change[bit as usize].is_some_and(|t| t >= from)
    }

    /// Whether a timer's compare output drives one of its pins that is an output.
    #[inline]
    pub(crate) fn compare_drives_an_output(&self) -> bool {
        self.overridden != 0 && self.overridden & self.outputs_now() != 0
    }

    /// From `at` on, a serial interface overrides pin `bit` as `o` says (all `None`:
    /// gives it back to the port).
    #[inline]
    pub(crate) fn set_serial(&mut self, bit: u8, o: Override, at: Ticks) {
        let m = 1 << bit;
        self.serial[bit as usize] = o;
        if o == Override::default() {
            self.serial_pins &= !m;
        } else {
            self.serial_pins |= m;
        }
        self.record_bit(bit, at);
    }

    /// From `at` on, a timer's compare output drives pin `bit` at `level` instead of
    /// PORTx, or gives it back (`None`).
    #[inline]
    pub(crate) fn set_override(&mut self, bit: u8, level: Option<bool>, at: Ticks) {
        let m = 1 << bit;
        match level {
            Some(high) => {
                self.overridden |= m;
                self.compare = self.compare & !m | u8::from(high) << bit;
            }
            None => self.overridden &= !m,
        }
        self.record_bit(bit, at);
    }

    /// At a reset at `at`: DDR, PORT and the compare outputs cleared from then on; what
    /// drives the pins from outside stays.
    pub(crate) fn reset(&mut self, at: Ticks) {
        self.ddr = 0;
        self.port = 0;
        self.overridden = 0;
        self.compare = 0;
        self.serial = [Override::default(); 8];
        self.serial_pins = 0;
        self.written = false;
        // A peripheral's pins come back with the reset that stops it, and DIDR0/DIDR1
        // are cleared.
        let taken = self.taken;
        if taken != 0 {
            self.give(taken, at);
        }
        self.set_disabled(0, at);
        self.record(at);
    }

    /// As the program starts at `t0`, whose synchronizer latched the pins last at
    /// `latch` (the falling edge before it): forgets what came before, and returns the
    /// levels there.
    #[inline]
    pub(crate) fn start(&mut self, latch: Ticks) -> u8 {
        self.forget_while_held(latch);
        self.levels(Some(latch))
    }

    /// Held in reset, nothing latches the pins: forgets their changes at or before `t`,
    /// but the levels they leave.
    #[inline]
    pub(crate) fn forget_while_held(&mut self, t: Ticks) {
        while self.unsampled.front().is_some_and(|&at| at <= t) {
            self.unsampled.pop_front();
        }
        self.forget_until(t);
    }

    /// The levels of the pins at tick `t` (`None`: before reset).
    fn levels(&self, t: Option<Ticks>) -> u8 {
        let mut external = 0;
        for (bit, schedule) in self.external.iter().enumerate() {
            external |= u8::from(schedule.at(t)) << bit;
        }
        let pins = self.readable_at(t);
        if self.joined {
            return external & pins;
        }
        let mut levels = 0;
        for bit in 0..8 {
            let output = self.directions[bit].at(t);
            let high = if output {
                self.outputs[bit].at(t)
            } else {
                external & 1 << bit != 0
            };
            levels |= u8::from(high) << bit;
        }
        levels & pins
    }

    /// The register PINx as an instruction starting at `now` reads it: the levels at the
    /// falling edge before it.
    #[inline]
    pub(crate) fn read_pins(&mut self, now: Ticks, clock: &Clock) -> u8 {
        let t = clock.falling_before(now);
        let value = self.levels(t);
        if let Some(t) = t {
            self.forget_until(t);
        }
        value
    }

    /// Folds the outside changes at or before `t` into the levels they leave: nothing
    /// reads or latches the pins before `t` any more.
    pub(crate) fn forget_until(&mut self, t: Ticks) {
        for schedule in self
            .external
            .iter_mut()
            .chain(&mut self.directions)
            .chain(&mut self.outputs)
        {
            schedule.prune(t);
        }
        if self.ever_taken {
            for schedule in &mut self.taken_at {
                schedule.prune(t);
            }
        }
        if self.ever_disabled {
            for schedule in &mut self.disabled_at {
                schedule.prune(t);
            }
        }
    }

    /// With no clock edge in (`after`, `to`] (the oscillator stopped, asleep), keeps only
    /// the last change there of each pin: the synchronizers latch them all at the first
    /// falling edge after `to`, which reads the level they leave, and the interrupt logic
    /// has taken them at their own ticks already.
    pub(crate) fn squash(&mut self, after: Ticks, to: Ticks) {
        for schedule in self
            .external
            .iter_mut()
            .chain(&mut self.directions)
            .chain(&mut self.outputs)
        {
            schedule.squash(after, to);
        }
        if self.ever_taken {
            for schedule in &mut self.taken_at {
                schedule.squash(after, to);
            }
        }
        if self.ever_disabled {
            for schedule in &mut self.disabled_at {
                schedule.squash(after, to);
            }
        }
    }

    /// Pin `bit`'s level at tick `t`: what [`Port::levels`] gives for it.
    #[inline]
    pub(crate) fn level(&self, bit: u8, t: Ticks) -> bool {
        let k = bit as usize;
        let at = Some(t);
        if self.readable_at(at) & 1 << bit == 0 {
            false
        } else if self.joined || !self.directions[k].at(at) {
            self.external[k].at(at)
        } else {
            self.outputs[k].at(at)
        }
    }

    /// The first tick at or after `from` at which pin `bit`'s level may change: a change
    /// of what drives it from outside or, on its own, of its direction or output.
    pub(crate) fn next_change_from(&self, bit: u8, from: Ticks) -> Option<Ticks> {
        let k = bit as usize;
        let external = self.external[k].first_from(from);
        let disabling = self
            .ever_disabled
            .then(|| self.disabled_at[k].first_from(from))
            .flatten();
        let own = if self.joined {
            [None, None]
        } else {
            [
                self.directions[k].first_from(from),
                self.outputs[k].first_from(from),
            ]
        };
        [external, disabling].into_iter().chain(own).flatten().min()
    }

    /// The level that drives pin `bit` from outside at `t`, whether the port has the pin
    /// or not.
    #[inline]
    pub(crate) fn outside_level(&self, bit: u8, t: Ticks) -> bool {
        self.external[bit as usize].at(Some(t))
    }

    /// What drives pin `bit` from outside, its changes from `from` to `to`, whether the
    /// port has the pin or not (a peripheral that took it reads it so).
    #[inline]
    pub(crate) fn outside_changes(&self, bit: u8, from: Ticks, to: Ticks) -> Vec<(Ticks, bool)> {
        self.external[bit as usize]
            .changes_from(from)
            .take_while(|&(at, _)| at <= to)
            .collect()
    }

    /// The levels of the pins at `now`, without forgetting anything.
    #[inline]
    pub(crate) fn peek_pins(&self, now: Ticks) -> u8 {
        self.levels(Some(now))
    }

    /// The drive of pin `bit` with the pull-ups disabled or not.
    pub(crate) fn drive(&self, bit: u8, pull_ups_disabled: bool) -> Drive {
        let m = 1 << bit;
        if self.is_output(bit) {
            if self.output_level(bit) {
                Drive::High
            } else {
                Drive::Low
            }
        } else {
            let forced = (self.serial_pins & m != 0)
                .then(|| self.serial[bit as usize].pull_up)
                .flatten();
            Drive::Input {
                pull_up: forced.unwrap_or(self.port & m != 0 && !pull_ups_disabled),
            }
        }
    }

    /// How many outside changes the port still holds, for the tests.
    #[cfg(test)]
    #[inline]
    pub(crate) fn held_changes(&self) -> usize {
        self.external.iter().map(Schedule::len).sum()
    }

    /// From `at` on, pin `bit` is driven `high` (or low) from outside.
    #[inline]
    pub(crate) fn set_external(&mut self, bit: u8, high: bool, at: Ticks) {
        self.external[bit as usize].set(at, high);
        self.may_change_at(at);
        self.note_change(bit, at);
    }

    /// Pin `bit` was driven `high` (or low) from outside from before the start: no
    /// change, nothing to latch.
    #[inline]
    pub(crate) fn set_base(&mut self, bit: u8, high: bool) {
        self.external[bit as usize].set_base(high);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_squash_keeps_the_last_change_in_its_span_and_all_outside_it() {
        // Changes at 5, 10, 20, 30, 40 (high, low, high, low, high); squashed over
        // (5, 30]: 10 and 20 go, so the next change after 5 is 30, and the level from 30
        // on is unchanged. An empty span, or one with a single change, changes nothing.
        let mut s = Schedule::default();
        for (k, at) in [5, 10, 20, 30, 40].into_iter().enumerate() {
            s.set(at, k % 2 == 0);
        }
        s.squash(5, 30);
        assert_eq!(
            s.changes_after(0).collect::<Vec<_>>(),
            [(5, true), (30, false), (40, true)]
        );
        assert_eq!(s.first_from(6), Some(30));
        assert!(!s.at(Some(35)) && s.at(Some(40)));
        s.squash(30, 39);
        s.squash(5, 30);
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn an_override_recorded_late_dates_only_its_own_pin() {
        // PB1 and PB3 outputs, low. A timer's PB3 change at tick 40 is recorded first,
        // then another timer's PB1 change at tick 20 (the core brings timers up to date
        // one at a time): PB3 is still low at 30.
        let mut p = Port::new(0xff, false);
        p.ddr = 0b1010;
        p.record(0);
        p.set_override(3, Some(true), 40);
        p.set_override(1, Some(true), 20);
        assert!(!p.level(3, 30));
        assert!(p.level(3, 40));
        assert!(p.level(1, 20));
        assert!(!p.level(1, 19));
    }

    #[test]
    fn a_disabled_input_reads_0_from_its_disabling_on_and_that_is_a_change() {
        // Joined, PC3 driven high from before the start. Its digital input is disabled at
        // tick 10 and enabled again at 20: it reads 0 in between, and both are changes
        // the latch samples (DIDR gates the input before the synchronizer).
        let mut p = Port::new(0x7f, true);
        p.set_base(3, true);
        p.set_disabled(0x08, 10);
        p.set_disabled(0x00, 20);
        assert!(p.level(3, 9));
        assert!(!p.level(3, 10));
        assert!(!p.level(3, 19));
        assert!(p.level(3, 20));
        assert_eq!(p.peek_pins(15), 0);
        assert_eq!(p.next_change_from(3, 5), Some(10));
        assert_eq!(p.next_change_from(3, 11), Some(20));
        assert!(p.changed_since(3, 20));
        let clock = Clock::new(0, 1);
        assert_eq!(p.next_latched(100, &clock), Some((11, 0x00)));
        assert_eq!(p.next_latched(100, &clock), Some((21, 0x08)));
        assert_eq!(p.next_latched(100, &clock), None);
    }

    #[test]
    fn a_disabled_output_reads_0_and_still_drives() {
        // On its own, PB1 an output high: disabled, it reads 0 but still drives high.
        let mut p = Port::new(0xff, false);
        p.ddr = 0x02;
        p.port = 0x02;
        p.record(0);
        p.set_disabled(0x02, 4);
        assert!(p.level(1, 3));
        assert!(!p.level(1, 4));
        assert_eq!(p.drive(1, false), Drive::High);
        // A reset enables it again.
        p.reset(8);
        assert_eq!(p.disabled(), 0);
        assert!(!p.level(1, 8));
        p.set_external(1, true, 9);
        assert!(p.level(1, 9));
    }

    const RELEASED: Override = Override {
        direction: None,
        level: None,
        pull_up: None,
    };

    #[test]
    fn a_direction_override_makes_an_input_pin_drive_its_level() {
        // PD1 an input (DDRD1 = 0), as TXD is when TXEN0 takes it: output, high.
        let mut p = Port::new(0xff, false);
        p.record(0);
        let txd = Override {
            direction: Some(true),
            level: Some(true),
            pull_up: Some(false),
        };
        p.set_serial(1, txd, 10);
        assert_eq!(p.drive(1, false), Drive::High);
        assert!(p.level(1, 10));
        assert!(!p.level(1, 9));
        // Given back: an input again, without a pull-up (PORTD1 = 0).
        p.set_serial(1, RELEASED, 30);
        assert_eq!(p.drive(1, false), Drive::Input { pull_up: false });
        assert!(!p.level(1, 30));
        assert!(p.level(1, 29));
    }

    #[test]
    fn a_pin_forced_to_input_keeps_the_pull_up_portx_gives_whatever_ddrx_says() {
        // PC4 an output high (DDRC4 = PORTC4 = 1) until a peripheral makes it an input
        // (TWI's SDA released, Table 14-7: PUOV = PORTC4·!PUD).
        let mut p = Port::new(0x7f, false);
        p.ddr = 0x10;
        p.port = 0x10;
        p.record(0);
        let released = Override {
            direction: Some(false),
            ..RELEASED
        };
        p.set_serial(4, released, 4);
        assert_eq!(p.drive(4, false), Drive::Input { pull_up: true });
        assert_eq!(p.drive(4, true), Drive::Input { pull_up: false });
        // On its own, an undriven input reads 0.
        assert!(!p.level(4, 4));
        // Driving low: an output 0, whatever PORTC4 says.
        let low = Override {
            direction: Some(true),
            level: Some(false),
            pull_up: None,
        };
        p.set_serial(4, low, 8);
        assert_eq!(p.drive(4, false), Drive::Low);
        // A pull-up override wins over PORTx.
        let no_pull_up = Override {
            direction: Some(false),
            pull_up: Some(false),
            ..RELEASED
        };
        p.set_serial(4, no_pull_up, 12);
        assert_eq!(p.drive(4, false), Drive::Input { pull_up: false });
    }

    #[test]
    fn a_peripherals_level_wins_over_a_timers_compare_output() {
        // PB3 is OC2A and MOSI: the SPI master's level is driven, not the timer's
        // (Table 14-5: PVOV = SPE·MSTR·SPI_MASTER_OUT + !(SPE·MSTR)·OC2A).
        let mut p = Port::new(0xff, false);
        p.ddr = 0x08;
        p.record(0);
        p.set_override(3, Some(false), 0);
        let mosi = Override {
            level: Some(true),
            ..RELEASED
        };
        p.set_serial(3, mosi, 6);
        assert_eq!(p.drive(3, false), Drive::High);
        assert!(p.level(3, 6));
        // The direction stays DDRB3's: an input drives nothing.
        p.ddr = 0;
        assert_eq!(p.drive(3, false), Drive::Input { pull_up: false });
        p.ddr = 0x08;
        p.set_serial(3, RELEASED, 20);
        assert_eq!(p.drive(3, false), Drive::Low);
        assert!(!p.level(3, 20));
    }

    #[test]
    fn a_compare_output_on_a_pin_a_peripheral_makes_an_output_is_seen() {
        let mut p = Port::new(0xff, false);
        p.set_override(3, Some(true), 0);
        assert!(!p.compare_drives_an_output());
        let output = Override {
            direction: Some(true),
            ..RELEASED
        };
        p.set_serial(3, output, 0);
        assert!(p.compare_drives_an_output());
        assert_eq!(p.drive(3, false), Drive::High);
    }

    #[test]
    fn a_reset_gives_the_peripherals_pins_back() {
        let mut p = Port::new(0xff, false);
        p.record(0);
        let txd = Override {
            direction: Some(true),
            level: Some(true),
            pull_up: None,
        };
        p.set_serial(1, txd, 2);
        p.reset(10);
        assert_eq!(p.drive(1, false), Drive::Input { pull_up: false });
        assert!(!p.level(1, 10));
    }
}
