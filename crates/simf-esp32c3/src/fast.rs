//! The fast path: plain instructions run back to back, without the work [`Esp32c3::step`]
//! does around each, while nothing but the CPU can act.
//!
//! It starts only when no interrupt is deliverable, the performance counter counts
//! cycles or nothing and the chip runs its program awake; it starts no instruction from
//! the first instant something else may happen on: a peripheral's event, EN's or VDD's reset, the ADC's
//! sample, the end asked for. Inside it nothing outside the core and memory can change,
//! but by the program's own accesses to a peripheral: the first one ends it, with the
//! same work as after a step, except those that only read the time (SYSTIMER's
//! registers read, its counts latched), which programs that wait do over and over.
//! CSRs, returns from traps, WFI, `fence.i` and the ROM's functions are left to `step`.
//!
//! It must give exactly what `step` gives: `tests/fast.rs` compares the two.

use std::cell::RefCell;

use simf_mcu::Ticks;
use simf_riscv::{DecodeCache, Plain};

use crate::chip::Esp32c3;
use crate::error::Esp32c3Error;

thread_local! {
    /// One for all of a thread's chips and their copies: what it holds is checked
    /// against the memory at each use, so sharing it shows nowhere.
    static DECODED: RefCell<DecodeCache> = RefCell::new(DecodeCache::default());
}

impl Esp32c3 {
    /// Turns the fast path on (as at the start) or off. The results are the same: for
    /// tests, and to look for a fault in it.
    pub fn set_fast(&mut self, on: bool) {
        self.fast = on;
    }

    /// How many instructions ran in the fast path.
    pub fn fast_instructions(&self) -> u64 {
        self.fast_instructions
    }

    /// Up to where nothing but the CPU can act, given that nothing is due now.
    fn alone_until(&self, until: Ticks) -> Ticks {
        let power = self.soc.peripherals.power();
        [
            self.soc.peripherals.next_event(),
            self.sample_due(),
            // VDD's fall resets the chip or, with no brown-out reset enabled, is told of.
            power.en_reset(self.checked),
            power.vdd_drop(self.checked),
        ]
        .into_iter()
        .flatten()
        .fold(until, Ticks::min)
    }

    /// Runs plain instructions that start before `until` and before anything else can
    /// act: whether it ran any.
    pub(crate) fn run_fast(&mut self, until: Ticks) -> Result<bool, Esp32c3Error> {
        let p = &self.soc.peripherals;
        if !self.running()
            || p.reset.is_some()
            || p.pins_dirty
            || p.asleep()
            || p.interrupting()
            || self.soc.csrs.needs_each_step()
            || !self.hart.runs_plain()
        {
            return Ok(false);
        }
        let end = self.alone_until(until);
        DECODED.with_borrow_mut(|cache| self.run_alone(end, cache))
    }

    fn run_alone(&mut self, end: Ticks, cache: &mut DecodeCache) -> Result<bool, Esp32c3Error> {
        let cycle = self.cycle;
        let mut now = self.now;
        // When the last instruction started.
        let mut last = None;
        let mut result = Ok(());
        let mut count = 0;
        self.soc.touched = false;
        // (What falls inside the last instruction acts at its end, as after a step.)
        while now < end {
            self.soc.pc = self.hart.pc();
            self.soc.now = now;
            let cycles = match self.hart.run_plain(&mut self.soc, cache) {
                Plain::Ran { cycles } => cycles,
                Plain::Other => break,
                Plain::Stopped(e) => {
                    last = Some(now);
                    result = Err(*e);
                    break;
                }
            };
            last = Some(now);
            now += cycle * Ticks::from(cycles);
            count += 1;
            if self.soc.touched {
                break;
            }
        }
        let Some(last) = last else {
            return Ok(false);
        };
        self.soc.csrs.count_cycles((now - self.now) / cycle);
        self.now = now;
        self.fast_instructions += count;
        self.checked = last + 1;
        result?;
        self.instruction_ended();
        Ok(true)
    }
}
