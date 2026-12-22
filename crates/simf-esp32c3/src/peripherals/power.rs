//! EN and VDD as the chip reads them (10d plan, Q5): EN's level (CHIP_EN, read with the
//! ESP32-C3 datasheet v2.5's VIH_nRST 0.75·VDD and VIL_nRST 0.25·VDD) and VDD's against
//! 2.7 V, the brown-out detector's default threshold (TRM v1.4 §9.3.4.3, the only level
//! the documents give), each over time.
//!
//! The chip is held in reset while either is low; EN low for tRST resets it (the
//! datasheet gives tRST only as a minimum, 50 µs: the shortest low every chip resets on,
//! as the ATmega328P's tRST is taken); VDD below 2.7 V resets it only as BROWN_OUT says.
//!
//! With the detector on (BROWN_OUT_ENA), VDD falling below 2.7 V, or already below it
//! when the detector is turned on or restarts at a reset, sets the brown-out interrupt's
//! raw bit ([`Power::detect`]). An assumption: the TRM does not say what sets it.

use std::collections::VecDeque;

use simf_mcu::Ticks;

/// tRST, 50 µs, in ticks of 480 MHz.
pub(crate) const T_RST: Ticks = 24_000;

/// A level over time: `base` until the first change, then each change from its tick on,
/// in time order, none to the level before it.
#[derive(Debug, Clone)]
struct Line {
    base: bool,
    changes: VecDeque<(Ticks, bool)>,
}

impl Line {
    /// High from before the start: a chip given nothing is powered and enabled.
    fn high() -> Line {
        Line {
            base: true,
            changes: VecDeque::new(),
        }
    }

    fn set_base(&mut self, high: bool) {
        self.base = high;
        self.normalize();
    }

    /// From `at` on, `high`; a change already at `at` is replaced.
    fn set(&mut self, at: Ticks, high: bool) {
        let k = self.changes.partition_point(|&(t, _)| t < at);
        if self.changes.get(k).is_some_and(|&(t, _)| t == at) {
            self.changes[k].1 = high;
        } else {
            self.changes.insert(k, (at, high));
        }
        self.normalize();
    }

    fn normalize(&mut self) {
        let mut level = self.base;
        self.changes.retain(|&(_, l)| {
            let keep = l != level;
            level = l;
            keep
        });
    }

    /// The number of changes at or before `t`.
    fn index(&self, t: Ticks) -> usize {
        self.changes.partition_point(|&(at, _)| at <= t)
    }

    fn at(&self, t: Ticks) -> bool {
        match self.index(t) {
            0 => self.base,
            k => self.changes[k - 1].1,
        }
    }

    /// The first change after `t`.
    fn next_change(&self, t: Ticks) -> Option<Ticks> {
        self.changes.get(self.index(t)).map(|&(at, _)| at)
    }

    /// The first tick at or after `from` at which it has been low for `hold` ticks
    /// (a low from before every change counts from tick 0).
    fn low_for(&self, from: Ticks, hold: Ticks) -> Option<Ticks> {
        let k = self.index(from);
        // The run `from` is in, then the later ones: (start, level, end).
        let mut start = if k == 0 { 0 } else { self.changes[k - 1].0 };
        let mut level = self.at(from);
        let mut next = k;
        loop {
            let end = self.changes.get(next).map_or(Ticks::MAX, |&(t, _)| t);
            if !level {
                let at = start.saturating_add(hold).max(from);
                if at < end {
                    return Some(at);
                }
            }
            if end == Ticks::MAX {
                return None;
            }
            start = end;
            level = self.changes[next].1;
            next += 1;
        }
    }

    /// The first tick at or after `from` at which it is low.
    fn low_from(&self, from: Ticks) -> Option<Ticks> {
        self.low_for(from, 0)
    }

    /// Forgets the changes before the last one at or before `cut`, which still tells
    /// where the run at `cut` started: what is asked from `cut` on is answered as
    /// before, what is asked from before it is not.
    fn prune(&mut self, cut: Ticks) {
        while self.changes.len() >= 2 && self.changes[1].0 <= cut {
            self.base = self.changes.pop_front().expect("two or more").1;
        }
    }
}

/// EN and VDD's level.
#[derive(Debug, Clone)]
pub(crate) struct Power {
    en: Line,
    vdd: Line,
    /// Whether the detector, while it is on, has seen VDD below 2.7 V by `cursor`.
    seen_low: bool,
    cursor: Ticks,
}

impl Default for Power {
    fn default() -> Power {
        Power {
            en: Line::high(),
            vdd: Line::high(),
            seen_low: false,
            cursor: 0,
        }
    }
}

impl Power {
    fn line(&mut self, vdd: bool) -> &mut Line {
        if vdd { &mut self.vdd } else { &mut self.en }
    }

    /// EN's level (`vdd` false) or VDD's against 2.7 V (`vdd` true) from before the start.
    pub(crate) fn set_initial(&mut self, vdd: bool, high: bool) {
        self.line(vdd).set_base(high);
    }

    /// EN's level or VDD's from `at` on.
    pub(crate) fn set(&mut self, vdd: bool, high: bool, at: Ticks) {
        self.line(vdd).set(at, high);
    }

    /// Whether VDD is below 2.7 V at `t`: BROWN_OUT_DET.
    pub(crate) fn vdd_low(&self, t: Ticks) -> bool {
        !self.vdd.at(t)
    }

    /// Whether EN and VDD are both up at `t`.
    pub(crate) fn up(&self, t: Ticks) -> bool {
        self.en.at(t) && self.vdd.at(t)
    }

    /// The first tick at or after `from` at which both are up; `None` if not before every
    /// change given.
    pub(crate) fn release(&self, from: Ticks) -> Option<Ticks> {
        let mut t = from;
        loop {
            if self.up(t) {
                return Some(t);
            }
            t = match (self.en.next_change(t), self.vdd.next_change(t)) {
                (Some(a), Some(b)) => a.min(b),
                (a, b) => a.or(b)?,
            };
        }
    }

    /// The first tick at or after `from` at which EN has been low for tRST.
    pub(crate) fn en_reset(&self, from: Ticks) -> Option<Ticks> {
        self.en.low_for(from, T_RST)
    }

    /// The first tick at or after `from` at which VDD is below 2.7 V.
    pub(crate) fn vdd_drop(&self, from: Ticks) -> Option<Ticks> {
        self.vdd.low_from(from)
    }

    /// When the detector, on, next sees VDD cross 2.7 V.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        if self.vdd_low(self.cursor) != self.seen_low {
            return Some(self.cursor);
        }
        self.vdd.next_change(self.cursor)
    }

    /// The detector, on, looks at VDD at `at`: whether it falls below 2.7 V there.
    pub(crate) fn detect(&mut self, at: Ticks) -> bool {
        let low = self.vdd_low(at);
        let was = std::mem::replace(&mut self.seen_low, low);
        self.settle(at);
        low && !was
    }

    /// The detector is off, or restarts, at `now`: turned on, it sees a VDD that is
    /// already low as a fall.
    pub(crate) fn detector_off(&mut self, now: Ticks) {
        self.seen_low = false;
        self.settle(now);
    }

    /// The events up to `now` have been run.
    pub(crate) fn settle(&mut self, now: Ticks) {
        self.cursor = self.cursor.max(now);
    }

    /// Forgets what nothing reads from `cut` on.
    pub(crate) fn prune(&mut self, cut: Ticks) {
        self.en.prune(cut);
        self.vdd.prune(cut);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(base: bool, changes: &[(Ticks, bool)]) -> Line {
        let mut l = Line::high();
        l.set_base(base);
        for &(t, h) in changes {
            l.set(t, h);
        }
        l
    }

    #[test]
    fn a_low_counts_from_its_start_and_must_last() {
        let l = line(
            true,
            &[(100, false), (105, true), (200, false), (220, true)],
        );
        assert_eq!(l.low_for(0, 10), Some(210));
        assert_eq!(l.low_for(211, 10), Some(211), "low for 11 ticks there");
        assert_eq!(l.low_for(220, 10), None);
        assert_eq!(l.low_for(205, 10), Some(210));
        assert_eq!(l.low_from(0), Some(100));
        assert_eq!(l.low_from(102), Some(102));
        assert_eq!(l.low_from(105), Some(200));
        // Low from before every change: from tick 0.
        let l = line(false, &[(50, true)]);
        assert_eq!(l.low_for(0, 10), Some(10));
        assert_eq!(l.low_for(0, 60), None);
        // Pruned, the run at the cut still starts where it did.
        let mut l = line(true, &[(100, false), (130, true), (200, false)]);
        l.prune(250);
        assert_eq!(l.low_for(250, 60), Some(260));
        assert_eq!(l.low_for(250, 10), Some(250));
    }

    #[test]
    fn the_release_waits_for_both() {
        let mut p = Power::default();
        p.set_initial(false, false);
        p.set_initial(true, false);
        p.set(false, true, 1000);
        p.set(true, true, 3000);
        assert_eq!(p.release(0), Some(3000));
        p.set(false, false, 2000);
        assert_eq!(p.release(0), None);
        p.set(false, true, 4000);
        assert_eq!(p.release(0), Some(4000));
        assert_eq!(p.release(5000), Some(5000));
    }
}
