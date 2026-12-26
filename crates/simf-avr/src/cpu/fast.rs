//! The fast path: plain instructions run back to back while nothing but the CPU can act.
//!
//! [`Avr::step`] asks everything around the CPU at each instruction: the pins'
//! synchronizers, the peripherals' next events, the interrupts. Between two events the
//! answer is always the same, so [`Avr::run_fast`] asks once, finds the first tick at
//! which any of it may change, and runs instructions up to it. It changes nothing but
//! the time a run takes (`tests/fast.rs` compares the two).
//!
//! It leaves to [`Avr::step`] every instruction that could wake something: stores to the
//! I/O registers (but SREG and SP), SEI, RETI, SLEEP, WDR, SPM, the serial interfaces'
//! registers (reading one has effects) and anything that would be an error.

use std::sync::Arc;

use super::{Core, EIFR, I};
use crate::AvrError;
use crate::decode::{Mode, Op, Ptr};
use crate::model::{List, Model};
use crate::port::Ticks;
use crate::serial::Serial;

/// The longest instruction the fast path runs, in cycles (CALL and RET), but for the
/// cycle a program counter of three bytes adds.
const LONGEST: u64 = 4;

/// What the fast path does with an instruction.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// It touches only the CPU's registers, SRAM and flash.
    Plain,
    /// It reads an I/O register, which may bring a peripheral up to date.
    Reads,
    /// [`Avr::step`] runs it.
    Slow,
}

impl<M: Model> Core<M> {
    /// Runs instructions that start before `until` while nothing but the CPU can act, and
    /// before `horizon`, where something outside the core may. Returns the tick the last
    /// one started at, or `None` if [`Avr::step`] must run the next one.
    ///
    /// For a chip in a circuit ([`Avr::for_chip`]).
    pub(crate) fn run_fast(
        &mut self,
        until: Ticks,
        horizon: Ticks,
    ) -> Result<Option<Ticks>, AvrError> {
        let flash = Arc::clone(&self.flash);
        // (First: a program that only writes its ports pays no more than this.)
        if self.now >= until || self.kind(flash.ops[self.pc as usize]) == Kind::Slow {
            return Ok(None);
        }
        let Some(period) = self.clock.steady_from(self.now) else {
            return Ok(None);
        };
        if !self.is_quiet() {
            return Ok(None);
        }
        let requested = self.requests() != 0;
        if requested && self.flag(I) {
            return Ok(None);
        }
        // An instruction must end before the next event, wherever in it that would act.
        let margin = (LONGEST + Self::LONG) * period;
        let limit = |avr: &Self| {
            let next = avr.next_act().min(horizon);
            until.min(next.saturating_sub(margin))
        };
        let stop = limit(self);
        if self.now >= stop {
            return Ok(None);
        }
        self.clear_level_flags();
        let mut last = None;
        while self.now < stop {
            let op = flash.ops[self.pc as usize];
            let kind = self.kind(op);
            if kind == Kind::Slow {
                break;
            }
            self.current = self.pc;
            self.inhibit = false;
            let cycles = self.execute(op)?;
            last = Some(self.now);
            self.now += cycles * period;
            self.cycle += cycles;
            // (Before any event, bringing the peripheral it read up to date makes nothing
            // happen, and nothing happen sooner.)
            debug_assert!(
                kind == Kind::Plain
                    || self.fault.is_none() && self.changes.is_empty() && limit(self) >= stop
            );
            if requested && self.inhibit {
                // I turned on with a request waiting: one more instruction, then it.
                break;
            }
        }
        if let Some(last) = last {
            self.sampled = self.sampled.max(last);
            if self.serial_reads {
                self.note_serial_read(self.clock.edges_until(self.now));
            }
        }
        Ok(last)
    }

    /// How the fast path runs `op`, with the pointers and SP as they are.
    fn kind(&self, op: Op) -> Kind {
        let sram = |first: u16, last: u16| {
            if M::CHIP.sram_start <= first && first <= last && last <= M::CHIP.ramend {
                Kind::Plain
            } else {
                Kind::Slow
            }
        };
        let moved = |p: Ptr, mode: Mode| {
            let ptr = self.pointer(p);
            let at = match mode {
                Mode::PreDecrement => ptr.wrapping_sub(1),
                _ => ptr,
            };
            sram(at, at)
        };
        let displaced = |p: Ptr, q: u8| {
            let at = self.pointer(p).wrapping_add(u16::from(q));
            sram(at, at)
        };
        let read = |address: u16| {
            if Serial::<M>::owns(address) {
                Kind::Slow
            } else {
                Kind::Reads
            }
        };
        let long = Self::LONG as u16;
        match op {
            Op::In(_, a) | Op::Sbic(a, _) | Op::Sbis(a, _) => match a {
                0x3d..=0x3f => Kind::Plain,
                _ => read(u16::from(a) + 0x20),
            },
            Op::Lds(_, k) if k < M::CHIP.sram_start => read(k),
            Op::Lds(_, k) | Op::Sts(k, _) => sram(k, k),
            Op::Out(0x3d..=0x3f, _) => Kind::Plain,
            Op::Ld(_, p, mode) | Op::St(p, mode, _) => moved(p, mode),
            Op::Ldd(_, p, q) | Op::Std(p, q, _) => displaced(p, q),
            Op::Push(_) => sram(self.sp(), self.sp()),
            Op::Pop(_) => sram(self.sp().wrapping_add(1), self.sp().wrapping_add(1)),
            Op::Call(_) | Op::Rcall(_) | Op::Icall | Op::Eicall => {
                sram(self.sp().wrapping_sub(1 + long), self.sp())
            }
            Op::Ret => sram(self.sp().wrapping_add(1), self.sp().wrapping_add(2 + long)),
            Op::Bset(7)
            | Op::Reti
            | Op::Out(..)
            | Op::Sbi(..)
            | Op::Cbi(..)
            | Op::Spm
            | Op::Wdr
            | Op::Sleep
            | Op::Invalid(_)
            | Op::Undefined(_) => Kind::Slow,
            _ => Kind::Plain,
        }
    }

    /// Whether nothing is under way that acts at each cycle, or at a tick
    /// [`Avr::next_act`] does not know.
    fn is_quiet(&self) -> bool {
        self.sleeping.is_none()
            && self.flags_due.is_empty()
            && self.changes.is_empty()
            && self.canceler.all().iter().all(|c| c.run.is_none())
            && !self.asynch.as2
            && !self.asynch.exclk
            && !self.comparator.holds_changes()
            && !self.timers.all().iter().any(|t| t.clocked_by_pin())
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
        let ports = self.ports.all().iter().map(|p| p.first_unsampled());
        for t in ports.chain([sample, eeprom]).flatten() {
            next = next.min(t);
        }
        if self.serial_inputs_changed() {
            // The interfaces read it at the next step.
            next = next.min(self.now);
        }
        next
    }

    /// "This flag is always cleared when INTn is configured as a level interrupt."
    pub(super) fn clear_level_flags(&mut self) {
        for n in 0..M::CHIP.external.len() {
            if self.sense(n) == 0 {
                self.data[EIFR as usize] &= !(1 << n);
            }
        }
    }
}
