//! Loops that do nothing but wait, gone through at once.
//!
//! A program that polls (an Arduino `loop` with nothing in it, or one that asks whether a byte
//! came) goes round and round, and is each time where it was. If the core comes back to an
//! instruction with every register as it was, and every word of memory it wrote in between
//! has its old value again, and it neither read the cycle counter nor reached for anything
//! outside its memory, then it does the same again, as long as nothing comes from outside:
//! an interrupt, its own timer, or the end of its run. Up to there whole rounds only change
//! the count of its cycles.

use crate::bus::{Bus, Fault, Width};
use crate::cache::DecodeCache;
use crate::cpu::{Cpu, Exit};

/// The most stores of a round.
const STORES: usize = 1 << 12;

/// The bus of a core that may be going round: with what its stores wrote over, and nothing
/// but plain memory. The rest answers [`Fault::Later`], before anything happens.
struct Watched<'a, B> {
    bus: &'a mut B,
    /// The words stored to, with what they were, in the stores' order.
    old: Vec<(u32, u32)>,
}

impl<B: Bus> Watched<'_, B> {
    /// Whether every word stored to is again what it was at the start.
    fn is_as_it_was(&mut self) -> bool {
        // (Sorted by address only: each word's oldest value stays first.)
        self.old.sort_by_key(|o| o.0);
        self.old.dedup_by_key(|o| o.0);
        let bus = &self.bus;
        self.old
            .iter()
            .all(|&(address, old)| bus.quick_load(address, Width::Word) == Some(old))
    }
}

impl<B: Bus> Bus for Watched<'_, B> {
    type Error = B::Error;

    #[inline(always)]
    fn code(&self, address: u32) -> Option<u32> {
        self.bus.code(address)
    }

    #[inline(always)]
    fn code_version(&self) -> Option<u64> {
        self.bus.code_version()
    }

    fn kept_code(&mut self, address: u32) -> Option<u32> {
        self.bus.kept_code(address)
    }

    fn constant(&self, address: u32) -> Option<u32> {
        self.bus.constant(address)
    }

    #[inline(always)]
    fn quick_load(&self, address: u32, width: Width) -> Option<u32> {
        self.bus.quick_load(address, width)
    }

    #[inline(always)]
    fn quick_store(&mut self, address: u32, width: Width, value: u32) -> bool {
        let word = address & !3;
        let Some(old) = self.bus.quick_load(word, Width::Word) else {
            return false;
        };
        if self.old.len() == STORES || !self.bus.quick_store(address, width, value) {
            return false;
        }
        self.old.push((word, old));
        true
    }

    fn load(&mut self, address: u32, width: Width) -> Result<u32, Fault<B::Error>> {
        match self.bus.quick_load(address, width) {
            Some(value) => Ok(value),
            None => Err(Fault::Later),
        }
    }

    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<(), Fault<B::Error>> {
        if self.quick_store(address, width, value) {
            Ok(())
        } else {
            Err(Fault::Later)
        }
    }

    fn hooked(&self, address: u32) -> bool {
        self.bus.hooked(address)
    }
}

/// What [`WaitingLoop::look`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// A loop that only waits, of this many cycles, and the core went through as many whole
    /// rounds of it as fit.
    Round(u64),
    /// The program counter is at an instruction the bus claims ([`Exit::Hook`](crate::Exit)).
    /// If what the chip does there depends on the core's registers and memory only, and
    /// changes only the registers, it may do it and look on.
    Hook,
    /// Nothing, or something other than a loop comes first.
    Nothing,
}

/// The search for a loop that only waits.
#[derive(Debug)]
pub struct WaitingLoop {
    /// The core as it must be again, and the cycle to take a later one at: the core may only
    /// now be on its way into the loop. (Each lasts twice as long as the one before, so that
    /// a round fits at last: Brent's way to find a cycle.)
    first: Option<Box<Cpu>>,
    next: u64,
    lasts: u64,
    old: Vec<(u32, u32)>,
    /// The cycle to give up at.
    last: u64,
}

impl WaitingLoop {
    /// Looks from where `cpu` is, for `most` cycles or less.
    pub fn new(cpu: &Cpu, most: u64) -> Self {
        WaitingLoop {
            first: None,
            next: 0,
            lasts: 500,
            old: Vec::new(),
            last: cpu.cycle().saturating_add(most),
        }
    }

    /// Runs `cpu` on, not to the cycle `until` or past it, looking for the loop. If it finds
    /// it, it goes through as many whole rounds as end by `until` or the next timer.
    ///
    /// Whatever it gives, the core is where [`Cpu::run`] would have had it at its new cycle,
    /// and `run` goes on from there. It does nothing on a bus that keeps no code
    /// ([`Bus::code_version`]).
    pub fn look<B: Bus>(
        &mut self,
        cpu: &mut Cpu,
        bus: &mut B,
        cache: &mut DecodeCache,
        until: u64,
    ) -> Look {
        let mut bus = Watched {
            bus,
            old: std::mem::take(&mut self.old),
        };
        loop {
            match cpu.next_block(&mut bus, cache, until.min(self.last)) {
                Some(None) => {}
                Some(Some(Exit::Hook | Exit::NoCode)) => {
                    self.old = bus.old;
                    return Look::Hook;
                }
                _ => return Look::Nothing,
            }
            let first = match &self.first {
                Some(first) if cpu.cycle() < self.next => first,
                _ => {
                    // (Where a block ends: a loop comes by there again.)
                    bus.old.clear();
                    cpu.count_read = false;
                    self.first = Some(Box::new(cpu.clone()));
                    self.lasts *= 2;
                    self.next = cpu.cycle() + self.lasts;
                    continue;
                }
            };
            if cpu.pc() == first.pc() && !cpu.count_read && cpu.is_as(first) && bus.is_as_it_was() {
                let round = cpu.cycle() - first.cycle();
                let end = until.min(cpu.next_match());
                cpu.pass_rounds(end.saturating_sub(cpu.cycle()) / round, round);
                return Look::Round(round);
            }
        }
    }
}
