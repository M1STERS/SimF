//! The fast path: instructions run on without a return to the chip, the plain ones back to
//! back while nothing but the CPU can act.
//!
//! [`Core::step`] asks everything around the CPU at each instruction: the pins'
//! synchronizers, the peripherals' next events, the interrupts. Between two events the
//! answer is always the same, so [`Core::run_fast`] asks once, finds the first tick at
//! which any of it may change, and runs instructions up to it. The instruction an event
//! falls in, and one that writes a peripheral, it runs as a step does. It changes nothing
//! but the time a run takes (`tests/fast.rs` compares the two).
//!
//! It leaves to [`Core::step`] the interrupts, the waking, the ADC's and the comparator's
//! events and the watchdog's. A change of what a pin drives ends the run, as it ends a
//! chip's at a step: the circuit has to hear of it.

use std::sync::Arc;

use super::{Core, EIFR, I, Place, ports_in};
use crate::AvrError;
use crate::decode::{Mode, Op, Ptr};
use crate::model::Model;
use crate::port::Ticks;
use crate::serial::Serial;

/// The longest instruction the fast path runs, in cycles (CALL and RET), but for the
/// cycle a program counter of three bytes adds.
const LONGEST: u64 = 4;

/// An instruction with what the fast path asks of it each time, found once.
#[derive(Debug, Clone, Copy)]
pub(super) struct Decoded {
    pub(super) op: Op,
    kind: Kind,
    /// The cycles it takes at most.
    most: u8,
    /// Its length ([`Op::words`]).
    words: u8,
    /// Whether it may be a part of a wait ([`Core::wait_in_loop`]): it writes nothing but
    /// registers and SREG's flags, and reads only them and what stands still.
    idle: bool,
    /// Whether it jumps back over a few instructions that may only wait
    /// ([`Core::mark_waits`]).
    waits: bool,
}

/// What the fast path does with an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// It touches only the CPU's registers, SRAM and flash.
    Plain,
    /// It reads an I/O register, which may bring a peripheral up to date.
    Reads,
    /// It writes a port's register.
    WritesPort,
    /// [`Core::step`] runs it.
    Slow,
    /// It depends on where a pointer or SP is ([`Core::kind_by_pointer`]).
    ByPointer,
}

/// What [`Core::run_fast`] did.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ran {
    /// The tick the last instruction it ran started at, if it ran one.
    pub(crate) last: Option<Ticks>,
    /// Whether [`Core::step`] must go on from here.
    pub(crate) step: bool,
}

impl<M: Model> Core<M> {
    /// Runs the instructions that start before `until`, up to one that changes a pin, wakes
    /// a sleep or ends at `horizon` or later, where something outside the core may act; or to
    /// where only [`Core::step`] can go on. Each does what a step would do.
    ///
    /// For a chip in a circuit ([`Core::for_chip`]).
    pub(crate) fn run_fast(&mut self, until: Ticks, horizon: Ticks) -> Result<Ran, AvrError> {
        let mut last = None;
        loop {
            if self.now >= until || self.now >= horizon || self.sample_blocked() {
                return Ok(Ran { last, step: false });
            }
            // As a step begins.
            self.sample_pins();
            if self.now >= self.timers_due {
                self.catch_up_timers(self.now);
            }
            if self.now >= self.serial_due {
                self.catch_up_serial(self.now, 0);
            }
            let requested = self.requests() != 0;
            if requested && self.flag(I)
                || self.now >= self.comparator_due.min(self.analog_due)
                || self.now >= self.watchdog_due
                || !self.changes.is_empty()
                || self.fault.is_some()
            {
                return Ok(Ran { last, step: true });
            }
            if let Some(start) = self.run_plain(until, horizon, requested).map_err(|e| *e)? {
                last = Some(start);
                if !self.changes.is_empty() {
                    return Ok(Ran { last, step: false });
                }
                // (A step in the midst of events: the next one is most often due.)
                if self.now >= until || self.now >= self.serial_due.min(self.timers_due) {
                    continue;
                }
                if requested && self.flag(I) {
                    return Ok(Ran { last, step: true });
                }
                // The next one starts as a step does, too: from here on, the pins are read.
                self.sample_pins();
            }
            // The instruction where something acts, or that makes something act.
            let start = self.now;
            let ran = self.run_instruction(self.flash.code[self.pc as usize].op);
            last = Some(start);
            // (What a peripheral found on the way comes first, as in a step.)
            if let Some(e) = self.fault.take() {
                return Err(e);
            }
            ran?;
            if !self.changes.is_empty() || self.sleeping.is_some() {
                return Ok(Ran { last, step: false });
            }
        }
    }

    /// Runs instructions back to back while nothing but the CPU can act: those that start
    /// before `until`, and end before the next event and `horizon`. Returns the tick the
    /// last one started at, if one ran. `requested`: an interrupt is, with I clear.
    fn run_plain(
        &mut self,
        until: Ticks,
        horizon: Ticks,
        requested: bool,
    ) -> Result<Option<Ticks>, Box<AvrError>> {
        if self.kind(self.flash.code[self.pc as usize]) == Kind::Slow {
            return Ok(None);
        }
        let Some(period) = self.clock.steady_from(self.now) else {
            return Ok(None);
        };
        if !self.is_quiet() {
            return Ok(None);
        }
        let flash = Arc::clone(&self.flash);
        // An instruction must end before the next event, wherever in it that would act.
        let next = self.next_act().min(horizon);
        // Up to here the longest one does.
        let margin = (LONGEST + Self::LONG) * period;
        let stop = until.min(next.saturating_sub(margin));
        let mut last = None;
        let before = self.cycle;
        loop {
            let decoded = flash.code[self.pc as usize];
            if self.now >= stop
                && (self.now >= until || self.now + u64::from(decoded.most) * period >= next)
            {
                break;
            }
            let kind = self.kind(decoded);
            if kind == Kind::Slow {
                break;
            }
            self.current = self.pc;
            self.inhibit = false;
            let cycles = self.execute(decoded.op, u32::from(decoded.words))?;
            debug_assert!(cycles <= u64::from(decoded.most), "{:?}", decoded.op);
            last = Some(self.now);
            self.now += cycles * period;
            self.cycle += cycles;
            if kind == Kind::WritesPort {
                let told = self.settle_ports();
                if told || !self.changes.is_empty() || !self.setup.joined {
                    break;
                }
            }
            // (Before any event, bringing the peripheral it read up to date makes nothing
            // happen, and nothing happen sooner.)
            debug_assert!(
                kind == Kind::Plain
                    || self.fault.is_none()
                        && self.changes.is_empty()
                        && self.next_act().min(horizon) >= next
            );
            if decoded.waits && self.pc <= self.current && self.now < stop {
                last = Some(self.wait_in_loop(period, stop, last)?);
            }
            if requested && self.inhibit {
                // I turned on with a request waiting: one more instruction, then it.
                break;
            }
        }
        if let Some(last) = last {
            self.fast_cycles += self.cycle - before;
            self.sampled = self.sampled.max(last);
            if self.serial_reads {
                self.note_serial_read(self.clock.edges_until(self.now));
            }
        }
        Ok(last)
    }

    /// Just after a jump back that may end a loop that only waits: runs the loop once more,
    /// and if every instruction of that pass was idle ([`Decoded`]) and it left every
    /// register and SREG as they were, the passes after it do the same, as long as what it
    /// reads stands still, which is until the next event. All those that end before `stop`
    /// pass at once. Returns the tick the last instruction it ran started at (`last` if it
    /// ran none).
    ///
    /// (Most of what a program does on a slow bus is this: it reads TWCR, or a byte its
    /// interrupt changes, until it says that the bus is done.)
    fn wait_in_loop(
        &mut self,
        period: Ticks,
        stop: Ticks,
        last: Option<Ticks>,
    ) -> Result<Ticks, Box<AvrError>> {
        let (top, end) = (self.pc, self.current);
        let (start, cycle) = (self.now, self.cycle);
        let mut last = last.unwrap_or(start);
        let registers =
            |avr: &Self| -> ([u8; 32], u8) { (std::array::from_fn(|r| avr.data[r]), avr.sreg()) };
        let before = registers(self);
        loop {
            let decoded = self.flash.code[self.pc as usize];
            // (Up to `stop`, any instruction ends before the next event.)
            if self.now >= stop || !decoded.idle || !(top..=end).contains(&self.pc) {
                return Ok(last);
            }
            self.current = self.pc;
            let cycles = self.execute(decoded.op, u32::from(decoded.words))?;
            last = self.now;
            self.now += cycles * period;
            self.cycle += cycles;
            if self.pc == top && self.current == end {
                break;
            }
        }
        if self.now < stop && registers(self) == before {
            let pass = self.now - start;
            // (One tick short of `stop`: at least one more instruction runs, the last.)
            let passes = (stop - 1 - self.now) / pass;
            self.now += passes * pass;
            self.cycle += passes * (self.cycle - cycle);
        }
        Ok(last)
    }

    /// Marks each jump back over a few instructions with an idle read among them, or onto
    /// itself: the loops worth a look whether they only wait. (The others count, or work.)
    pub(super) fn mark_waits(code: &mut [Decoded]) {
        /// The longest such loop, in words: the Wire library's wait for a STOP has 19, one
        /// that reads its time-out too.
        const LONGEST_LOOP: usize = 24;
        for end in 0..code.len() {
            let back = match code[end].op {
                Op::Rjmp(k) => i32::from(k),
                Op::Brbs(_, k) | Op::Brbc(_, k) => i32::from(k),
                _ => continue,
            };
            // The jump counts from the word after it.
            let Ok(length) = usize::try_from(-(back + 1)) else {
                continue;
            };
            if length > LONGEST_LOOP || length > end {
                continue;
            }
            let reads = |d: &Decoded| {
                d.idle && matches!(d.op, Op::Lds(..) | Op::In(..) | Op::Sbic(..) | Op::Sbis(..))
            };
            code[end].waits = length == 0 || code[end - length..end].iter().any(reads);
        }
    }

    /// Whether `op` may be a part of a wait ([`Decoded`]).
    fn is_idle(op: Op) -> bool {
        match op {
            Op::Lds(_, address) => Self::stands_still(address),
            Op::In(_, a) | Op::Sbic(a, _) | Op::Sbis(a, _) => {
                Self::stands_still(u16::from(a) + 0x20)
            }
            Op::Rjmp(_) | Op::Brbs(..) | Op::Brbc(..) => true,
            _ => op.only_registers(),
        }
    }

    /// Whether data address `address` reads the same until the CPU writes it or an event
    /// comes that [`Core::next_act`] knows, and a read of it changes nothing that a second
    /// one would change again: SRAM, the serial interfaces' control and status registers and
    /// the core's own bytes. (Not a timer's: it counts.)
    fn stands_still(address: u16) -> bool {
        if address >= M::CHIP.sram_start {
            return address <= M::CHIP.ramend;
        }
        match Self::register_at(address).place {
            Place::Data => true,
            Place::Serial => Serial::<M>::only_reads(address),
            _ => false,
        }
    }

    /// `op` with what the fast path asks of it.
    pub(super) fn decoded(op: Op) -> Decoded {
        let long = Self::LONG as u8;
        let kind = match op {
            Op::In(_, a) | Op::Sbic(a, _) | Op::Sbis(a, _) => match a {
                0x3d..=0x3f => Kind::Plain,
                _ => Self::kind_of_read(u16::from(a) + 0x20),
            },
            Op::Lds(_, k) => Self::kind_of_read(k),
            Op::Sts(k, _) => Self::kind_of_write(k),
            Op::Out(0x3d..=0x3f, _) => Kind::Plain,
            Op::Out(a, _) | Op::Sbi(a, _) | Op::Cbi(a, _) => {
                Self::kind_of_write(u16::from(a) + 0x20)
            }
            Op::Ld(..)
            | Op::St(..)
            | Op::Ldd(..)
            | Op::Std(..)
            | Op::Push(_)
            | Op::Pop(_)
            | Op::Call(_)
            | Op::Rcall(_)
            | Op::Icall
            | Op::Eicall
            | Op::Ret
            | Op::Reti => Kind::ByPointer,
            Op::Spm | Op::Wdr | Op::Sleep | Op::Invalid(_) | Op::Undefined(_) => Kind::Slow,
            _ => Kind::Plain,
        };
        let most = match op {
            Op::Call(_) | Op::Eicall | Op::Ret | Op::Reti => 4 + long,
            Op::Rcall(_) | Op::Icall => 3 + long,
            // (A skip over two words.)
            Op::Cpse(..) | Op::Sbrc(..) | Op::Sbrs(..) | Op::Sbic(..) | Op::Sbis(..) => 3,
            Op::Lpm(..) | Op::Elpm(..) | Op::Jmp(_) => 3,
            Op::Brbs(..) | Op::Brbc(..) | Op::Rjmp(_) | Op::Ijmp | Op::Eijmp => 2,
            Op::Adiw(..) | Op::Sbiw(..) => 2,
            Op::Mul(..) | Op::Muls(..) | Op::Mulsu(..) => 2,
            Op::Fmul(..) | Op::Fmuls(..) | Op::Fmulsu(..) => 2,
            Op::Ld(..) | Op::Ldd(..) | Op::Lds(..) | Op::Pop(_) => 2,
            Op::St(..) | Op::Std(..) | Op::Sts(..) | Op::Push(_) => 2,
            Op::Sbi(..) | Op::Cbi(..) => 2,
            _ => 1,
        };
        Decoded {
            op,
            kind,
            most,
            words: op.words() as u8,
            idle: Self::is_idle(op),
            waits: false,
        }
    }

    /// How the fast path reads data address `address`.
    fn kind_of_read(address: u16) -> Kind {
        if (M::CHIP.sram_start..=M::CHIP.ramend).contains(&address) {
            Kind::Plain
        } else if address > M::CHIP.ramend
            || Serial::<M>::owns(address) && !Serial::<M>::only_reads(address)
        {
            Kind::Slow
        } else {
            Kind::Reads
        }
    }

    /// How the fast path writes data address `address`.
    fn kind_of_write(address: u16) -> Kind {
        if (M::CHIP.sram_start..=M::CHIP.ramend).contains(&address) {
            Kind::Plain
        } else if M::CHIP.port_register(address).is_some() {
            Kind::WritesPort
        } else {
            Kind::Slow
        }
    }

    /// How the fast path runs an instruction, with the pointers and SP as they are.
    #[inline(always)]
    fn kind(&self, decoded: Decoded) -> Kind {
        match decoded.kind {
            Kind::ByPointer => self.kind_by_pointer(decoded.op),
            kind => kind,
        }
    }

    /// [`Core::kind`] of an instruction that uses a pointer or the stack.
    #[inline]
    fn kind_by_pointer(&self, op: Op) -> Kind {
        let stack = |first: u16, last: u16| {
            if M::CHIP.sram_start <= first && first <= last && last <= M::CHIP.ramend {
                Kind::Plain
            } else {
                Kind::Slow
            }
        };
        let moved = |p: Ptr, mode: Mode| {
            let ptr = self.pointer(p);
            match mode {
                Mode::PreDecrement => ptr.wrapping_sub(1),
                _ => ptr,
            }
        };
        let displaced = |p: Ptr, q: u8| self.pointer(p).wrapping_add(u16::from(q));
        let long = Self::LONG as u16;
        let sp = self.sp();
        match op {
            Op::Ld(_, p, mode) => Self::kind_of_read(moved(p, mode)),
            Op::Ldd(_, p, q) => Self::kind_of_read(displaced(p, q)),
            Op::St(p, mode, _) => Self::kind_of_write(moved(p, mode)),
            Op::Std(p, q, _) => Self::kind_of_write(displaced(p, q)),
            Op::Push(_) => stack(sp, sp),
            Op::Pop(_) => stack(sp.wrapping_add(1), sp.wrapping_add(1)),
            Op::Call(_) | Op::Rcall(_) | Op::Icall | Op::Eicall => {
                stack(sp.wrapping_sub(1 + long), sp)
            }
            Op::Ret | Op::Reti => stack(sp.wrapping_add(1), sp.wrapping_add(2 + long)),
            _ => Kind::Slow,
        }
    }

    /// Whether nothing is under way that acts at each cycle, or at a tick
    /// [`Core::next_act`] does not know.
    fn is_quiet(&self) -> bool {
        self.changes.is_empty()
            && !self.asynch.as2
            && !self.asynch.exclk
            && (self.calm || self.is_calm())
    }

    /// The first tick at which something besides the CPU may act: a peripheral's event, a
    /// sample to be given, or a change of a pin not read yet, which the timers' own
    /// synchronizers read at the same edges as the ports' (`Ticks::MAX` if none is known).
    fn next_act(&self) -> Ticks {
        let mut next = self
            .timers_due
            .min(self.serial_due)
            .min(self.comparator_due)
            .min(self.analog_due)
            .min(self.watchdog_due);
        let sample = self.sample_needed();
        let eeprom = self.eeprom.next_request(self.now);
        let ports = ports_in::<M>(self.stirred).map(|k| self.ports[k].first_unsampled());
        for t in ports.chain([sample, eeprom]).flatten() {
            next = next.min(t);
        }
        if let Some(at) = self.serial_inputs_change() {
            // The interfaces read it at the first step from there on.
            next = next.min(at.max(self.now));
        }
        next
    }

    /// "This flag is always cleared when INTn is configured as a level interrupt."
    pub(super) fn clear_level_flags(&mut self) {
        if self.data[EIFR as usize] == 0 {
            return;
        }
        for n in 0..M::CHIP.external.len() {
            if self.sense(n) == 0 {
                self.data[EIFR as usize] &= !(1 << n);
            }
        }
    }
}
