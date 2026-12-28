//! The CPU clock: the clock source divided by the system clock prescaler
//! (DS40002061B §9.11, CLKPR §9.12.2).
//!
//! Times are ticks, half periods of the clock source, whose rising edges are the even
//! ticks. Divided by N, a cycle of the CPU clock is 2N ticks: it starts and ends on its
//! rising edges, where instructions start and end, and its falling edge, where the
//! synchronizer latches the pins, is in its middle. The prescaler's counter counts from
//! the start of the program (the end of the start-up after a reset): the edges of the
//! clock divided by N are every 2N ticks from there.
//!
//! When the division changes, the datasheet says the new clock is active between T1 + T2
//! and T1 + 2·T2 after the write, with two edges in between (T1 the old period, T2 the
//! new one), and that the exact moment cannot be predicted. The rule here: one more
//! cycle of the old clock, then a cycle that ends at the first edge of the new divided
//! clock at least T2 later, then T2 from there.
//!
//! In Power-down and Power-save the oscillator stops (Table 10-1): the clock has no edge,
//! rising or falling, from the SLEEP's end until it starts again ([`Clock::restart`]),
//! where the system clock prescaler counts from, as after a reset.

use crate::port::Ticks;

/// A stretch of the clock: rising edges every `period` ticks from `start`, up to the
/// next stretch's start (an edge of both). `first` numbers its first edge: the origin's
/// is 0, the next 1, and so on. A `period` of 0 is a stopped clock: its only edge is its
/// start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stretch {
    start: Ticks,
    period: Ticks,
    first: u64,
}

impl Stretch {
    /// How many whole cycles of it `ticks` ticks are (its `period` not 0). Undivided, as
    /// most chips run, that is a shift and not a division: the clock is asked at every step.
    #[inline(always)]
    fn cycles_in(&self, ticks: Ticks) -> u64 {
        if self.period == 2 {
            ticks >> 1
        } else {
            ticks / self.period
        }
    }
}

/// The CPU clock's edges, in ticks.
#[derive(Debug, Clone)]
pub(crate) struct Clock {
    /// The stretches before the last, oldest first (none in most programs: a copy then
    /// allocates nothing). The first of all also stands for the cycles before it (the
    /// cycle before the program's first is read as one of its period).
    before: Vec<Stretch>,
    /// The last stretch, which goes on for ever.
    last: Stretch,
    /// Where the prescaler's counter counts from.
    origin: Ticks,
}

impl Clock {
    /// The clock divided by `division` from rising edge `origin` on.
    #[inline]
    pub(crate) fn new(origin: Ticks, division: u32) -> Self {
        Self {
            before: Vec::new(),
            last: Stretch {
                start: origin,
                period: 2 * Ticks::from(division),
                first: 0,
            },
            origin,
        }
    }

    /// Stretch `k`, the last one being `before.len()`.
    #[inline]
    fn stretch(&self, k: usize) -> Stretch {
        self.before.get(k).copied().unwrap_or(self.last)
    }

    /// Forgets the stretches after stretch `k`.
    fn truncate_after(&mut self, k: usize) {
        if k < self.before.len() {
            self.last = self.before[k];
            self.before.truncate(k);
        }
    }

    /// A new last stretch.
    fn push(&mut self, s: Stretch) {
        self.before.push(self.last);
        self.last = s;
    }

    /// The index of the stretch that `t` lies in (the first, for a tick before it).
    #[inline]
    fn find(&self, t: Ticks) -> usize {
        if self.last.start <= t {
            return self.before.len();
        }
        self.before
            .partition_point(|s| s.start <= t)
            .saturating_sub(1)
    }

    /// Where stretch `k` ends: the next one's start.
    #[inline]
    fn end_of(&self, k: usize) -> Ticks {
        if k >= self.before.len() {
            Ticks::MAX
        } else {
            self.stretch(k + 1).start
        }
    }

    /// The rising edge `cycles` cycles after the rising edge `from` (`Ticks::MAX` if the
    /// clock is stopped before it).
    #[inline]
    pub(crate) fn after(&self, from: Ticks, cycles: u64) -> Ticks {
        if self.last.start <= from && self.last.period != 0 {
            // In the last stretch, which has no end.
            return from + cycles * self.last.period;
        }
        self.after_from_before(from, cycles)
    }

    /// [`Clock::after`], from a stretch that ends or stands still.
    fn after_from_before(&self, mut from: Ticks, mut cycles: u64) -> Ticks {
        let mut k = self.find(from);
        loop {
            let Stretch { period, .. } = self.stretch(k);
            let end = self.end_of(k);
            if period == 0 {
                // Stopped: its next edge is the restart.
                if cycles == 0 {
                    return from;
                }
                if end == Ticks::MAX {
                    return Ticks::MAX;
                }
                cycles -= 1;
                from = end;
                k += 1;
                continue;
            }
            let left = (end - from) / period;
            if cycles <= left {
                return from + cycles * period;
            }
            cycles -= left;
            from = end;
            k += 1;
        }
    }

    /// Its period, if no edge from the rising edge `t` on is known to break it: not
    /// stopped, no change of division ahead.
    #[inline]
    pub(crate) fn steady_from(&self, t: Ticks) -> Option<Ticks> {
        let last = self.last;
        (last.start <= t && last.period != 0).then_some(last.period)
    }

    /// The clock stops at its rising edge `at` (the SLEEP into Power-down or Power-save
    /// ends there): no edge after it until [`Clock::restart`].
    #[inline]
    pub(crate) fn stop(&mut self, at: Ticks) {
        let k = self.find(at);
        self.truncate_after(k);
        let first = self.edges_until(at);
        self.push(Stretch {
            start: at,
            period: 0,
            first,
        });
    }

    /// The stopped clock starts again at `r`, divided by `division`, its edges every
    /// 2·`division` ticks from `r`, where the system clock prescaler counts from.
    #[inline]
    pub(crate) fn restart(&mut self, r: Ticks, division: u32) {
        let first = self.last.first + 1;
        self.push(Stretch {
            start: r,
            period: 2 * Ticks::from(division),
            first,
        });
        self.origin = r;
    }

    /// The falling edge of the cycle that ends at rising edge `end`, or `None` before
    /// tick 0. A cycle that ends where the clock starts again has none: the last falling
    /// edge before it.
    #[inline]
    pub(crate) fn falling_before(&self, end: Ticks) -> Option<Ticks> {
        let k = self.find(end);
        let s = self.stretch(k);
        let period = if end == s.start && k > 0 {
            self.stretch(k - 1).period
        } else {
            s.period
        };
        if period == 0 {
            return self.falling_until(end.checked_sub(1)?);
        }
        end.checked_sub(period / 2)
    }

    /// The first falling edge at or after `t` (`Ticks::MAX` if the clock is stopped from
    /// before it).
    pub(crate) fn falling_from(&self, t: Ticks) -> Ticks {
        let mut k = self.find(t);
        let mut t = t;
        loop {
            let Stretch { start, period, .. } = self.stretch(k);
            if period == 0 {
                if k == self.before.len() {
                    return Ticks::MAX;
                }
                k += 1;
                t = self.stretch(k).start;
                continue;
            }
            // Falling edges at start + period/2 + m·period (before the first stretch
            // too, where m is negative).
            let base = start + period / 2;
            let first = if t <= base {
                base - (base - t) / period * period
            } else {
                base + (t - base).div_ceil(period) * period
            };
            if first < self.end_of(k) {
                return first;
            }
            k += 1;
            t = self.stretch(k).start;
        }
    }

    /// The last falling edge at or before `t`, or `None` before tick 0.
    pub(crate) fn falling_until(&self, t: Ticks) -> Option<Ticks> {
        let k = self.find(t);
        let stretch = self.stretch(k);
        let Stretch { start, period, .. } = stretch;
        if period == 0 {
            // Stopped: the last is the one before it stopped (none known if its stretch
            // has been forgotten).
            return if k > 0 && t >= start {
                self.falling_until(start.checked_sub(1)?)
            } else {
                None
            };
        }
        let base = start + period / 2;
        if t >= base {
            Some(base + stretch.cycles_in(t - base) * period)
        } else if k > 0 {
            // The last cycle of the stretch before ends at this one's start (a stopped
            // one has no falling edge: the one before it).
            match self.stretch(k - 1).period {
                0 => self.falling_until(start.checked_sub(1)?),
                before => Some(start - before / 2),
            }
        } else {
            base.checked_sub((base - t).div_ceil(period) * period)
        }
    }

    /// The `k`-th rising edge after `t` (`t` itself not counted; `Ticks::MAX` if the
    /// clock is stopped before it).
    pub(crate) fn rising_after(&self, t: Ticks, k: u64) -> Ticks {
        let i = self.find(t);
        let s = self.stretch(i);
        let next = if t < s.start {
            s.start
        } else if let Some(cycles) = (t - s.start).checked_div(s.period) {
            s.start + (cycles + 1) * s.period
        } else {
            // Stopped: its next edge is the restart.
            match self.end_of(i) {
                Ticks::MAX => return Ticks::MAX,
                end => end,
            }
        };
        self.after(next, k - 1)
    }

    /// The first rising edge at or after `t`.
    #[inline]
    pub(crate) fn edge_from(&self, t: Ticks) -> Ticks {
        match t.checked_sub(1) {
            Some(before) => self.rising_after(before, 1),
            None => self.stretch(0).start,
        }
    }

    /// Divides by `division` from the write at rising edge `w`, as the module says.
    pub(crate) fn divide(&mut self, w: Ticks, division: u32) {
        let k = self.find(w);
        self.truncate_after(k);
        let old = self.stretch(k).period;
        let new = 2 * Ticks::from(division);
        let last_old = w + old;
        let earliest = last_old + new;
        let aligned = self.origin + (earliest - self.origin).div_ceil(new) * new;
        let written = self.edges_until(w);
        self.push(Stretch {
            start: last_old,
            period: aligned - last_old,
            first: written + 1,
        });
        self.push(Stretch {
            start: aligned,
            period: new,
            first: written + 2,
        });
    }

    /// Rising edge number `index` (the origin is 0). One of a stretch forgotten is taken as of
    /// the period of the first that is left; if the clock stands still in that, its start.
    #[inline]
    pub(crate) fn edge(&self, index: u64) -> Ticks {
        let s = if self.last.first <= index {
            self.last
        } else {
            let k = self.before.partition_point(|s| s.first <= index);
            self.stretch(k.saturating_sub(1))
        };
        match index.checked_sub(s.first) {
            Some(cycles) => s.start + cycles * s.period,
            None => s.start.saturating_sub((s.first - index) * s.period),
        }
    }

    /// The number of the last rising edge at or before `t`: the edges after the origin up
    /// to `t` (0 before the origin).
    #[inline]
    pub(crate) fn edges_until(&self, t: Ticks) -> u64 {
        let s = self.stretch(self.find(t));
        if t < s.start {
            return 0;
        }
        if s.period == 0 {
            return s.first;
        }
        s.first + s.cycles_in(t - s.start)
    }

    /// Forgets the stretches that end at or before `t`, but the one before the stretch
    /// `t` lies in, and those from the one of edge `oldest` on, if it is still asked for.
    #[inline]
    pub(crate) fn forget_before(&mut self, t: Ticks, oldest: Option<u64>) {
        let mut k = self.find(t);
        if k > 1 {
            if let Some(edge) = oldest {
                k = k.min(self.before.partition_point(|s| s.first <= edge));
            }
            self.before.drain(..k.saturating_sub(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undivided_the_edges_are_the_even_and_odd_ticks() {
        let c = Clock::new(0, 1);
        assert_eq!(c.after(0, 5), 10);
        assert_eq!(c.falling_before(0), None);
        assert_eq!(c.falling_before(6), Some(5));
        assert_eq!((c.falling_from(4), c.falling_from(5)), (5, 5));
        assert_eq!(c.rising_after(5, 3), 10);
        assert_eq!(c.rising_after(6, 1), 8);
    }

    #[test]
    fn a_division_switches_after_one_old_cycle_and_an_aligned_edge() {
        // Written at 16: an old cycle to 18, then to 48 (the first multiple of 16 at
        // least 34), then every 16.
        let mut c = Clock::new(0, 1);
        c.divide(16, 8);
        assert_eq!(c.after(16, 1), 18);
        assert_eq!(c.after(16, 2), 48);
        assert_eq!(c.after(16, 4), 80);
        assert_eq!(c.after(10, 6), 64);
        assert_eq!(c.falling_before(18), Some(17));
        assert_eq!(c.falling_before(48), Some(33));
        assert_eq!(c.falling_before(64), Some(56));
        assert_eq!(c.falling_from(18), 33);
        assert_eq!(c.falling_from(34), 56);
        assert_eq!(c.falling_until(47), Some(33));
        assert_eq!(c.falling_until(56), Some(56));
        assert_eq!(c.falling_until(20), Some(17));
        assert_eq!(Clock::new(0, 1).falling_until(0), None);
        assert_eq!(c.rising_after(33, 3), 80);
        assert_eq!(
            (c.edge_from(47), c.edge_from(48), c.edge_from(49)),
            (48, 48, 64)
        );
        // From a start at 40, divided by 8: edges at 40 + 16k, falling 8 after.
        let c = Clock::new(40, 8);
        assert_eq!(c.falling_before(40), Some(32));
        assert_eq!(c.falling_from(30), 32);
        assert_eq!(c.falling_from(33), 48);
    }

    #[test]
    fn a_clock_is_steady_past_its_last_change() {
        let mut c = Clock::new(0, 1);
        assert_eq!(c.steady_from(0), Some(2));
        c.divide(16, 8);
        assert_eq!((c.steady_from(16), c.steady_from(18)), (None, None));
        assert_eq!(c.steady_from(48), Some(16));
        c.stop(64);
        assert_eq!(c.steady_from(64), None);
        c.restart(100, 1);
        assert_eq!(c.steady_from(100), Some(2));
    }

    #[test]
    fn a_stopped_clock_has_no_edges_until_it_restarts() {
        // Undivided, stopped at 20 (edge 10): no edge, rising or falling, after it.
        let mut c = Clock::new(0, 1);
        c.stop(20);
        assert_eq!(c.edges_until(1000), 10);
        assert_eq!(c.edge_from(21), Ticks::MAX);
        assert_eq!(c.falling_from(20), Ticks::MAX);
        assert_eq!(c.falling_until(1000), Some(19));
        assert_eq!(c.rising_after(19, 1), 20);
        assert_eq!(c.rising_after(20, 1), Ticks::MAX);
        assert_eq!(c.after(18, 1), 20);
        assert_eq!(c.after(18, 2), Ticks::MAX);
        // Restarted at 102, divided by 4 (8 ticks a cycle): edges 102 (11), 110 (12) …,
        // falling 106, 114 …; none between 20 and 102, the last before them still 19.
        c.restart(102, 4);
        assert_eq!([10, 11, 12, 13].map(|k| c.edge(k)), [20, 102, 110, 118]);
        assert_eq!(
            [21, 101, 102, 109, 110].map(|t| c.edges_until(t)),
            [10, 10, 11, 11, 12]
        );
        assert_eq!((c.edge_from(21), c.edge_from(103)), (102, 110));
        assert_eq!((c.falling_from(21), c.falling_from(107)), (106, 114));
        assert_eq!(
            (c.falling_until(105), c.falling_until(106)),
            (Some(19), Some(106))
        );
        assert_eq!(
            (c.falling_before(102), c.falling_before(110)),
            (Some(19), Some(106))
        );
        assert_eq!(
            (c.after(20, 1), c.after(20, 3), c.after(102, 2)),
            (102, 118, 118)
        );
        assert_eq!((c.rising_after(19, 2), c.rising_after(50, 1)), (102, 102));
        // A division from the restart counts from it: written at 118, one more cycle to
        // 126, then the first multiple of 16 from 102 at least 16 later: 150.
        c.divide(118, 8);
        assert_eq!((c.after(118, 1), c.after(118, 2)), (126, 150));
    }

    #[test]
    fn the_edges_are_numbered_from_the_origin_across_a_division() {
        // Edges 0, 2, 4 … 16 are 0–8; then 18 (9), 48 (10), 64 (11), 80 (12).
        let mut c = Clock::new(0, 1);
        c.divide(16, 8);
        assert_eq!(
            [0, 1, 8, 9, 10, 11, 12].map(|k| c.edge(k)),
            [0, 2, 16, 18, 48, 64, 80]
        );
        assert_eq!(
            [0, 1, 2, 17, 18, 19, 47, 48, 63, 64, 80].map(|t| c.edges_until(t)),
            [0, 0, 1, 8, 9, 9, 9, 10, 10, 11, 12]
        );
        // Forgetting the old stretches keeps the numbers.
        c.forget_before(70, Some(3));
        assert_eq!((c.edge(3), c.edge(9), c.edge(12)), (6, 18, 80));
        c.forget_before(70, None);
        assert_eq!((c.edge(12), c.edges_until(81)), (80, 12));
        // Edge 8 was at 16: before the stretch left, of one cycle from 18 to 48.
        assert_eq!(c.edge(8), 0);
        // From a start at 40, divided by 4: edges every 8 ticks.
        let c = Clock::new(40, 4);
        assert_eq!(
            (c.edge(3), c.edges_until(39), c.edges_until(63)),
            (64, 0, 2)
        );
    }
}
