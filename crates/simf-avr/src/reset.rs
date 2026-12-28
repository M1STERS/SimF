//! The reset logic (DS40002061B §11, Figure 11-1): the sources that hold the chip in
//! reset, each from its input's level in time.
//!
//! - **Power-on** (VCC against VPOT): active from the tick after VCC falls through its
//!   falling level ("without any delay", §11.3).
//! - **Brown-out** (VCC against VBOT, with the BOD on): active once VCC has stayed below
//!   VBOT− for tBOD (§11.5). Turned off asleep by BODS (§10.11.2), it sees nothing until
//!   the CPU clock runs again, where a low that lasts is seen (the 7g2b call C8).
//! - **External** (the RESET pin, unless RSTDISBL is programmed): active once the pin
//!   has stayed low for tRST (§11.4).
//!
//! Each lets go as soon as its input is high again. The chip is held in reset while any
//! is active; the start-up the fuses select counts from when the last lets go.

use crate::port::{Schedule, Ticks};

/// A reset source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    PowerOn,
    BrownOut,
    External,
}

impl Source {
    const ALL: [Source; 3] = [Source::PowerOn, Source::BrownOut, Source::External];

    fn index(self) -> usize {
        match self {
            Source::PowerOn => 0,
            Source::BrownOut => 1,
            Source::External => 2,
        }
    }
}

/// One source: its input's level in time, and how long the input must stay low.
#[derive(Debug, Clone)]
struct Monitor {
    level: Schedule,
    delay: Ticks,
}

impl Monitor {
    /// Whether it holds the chip in reset at `t`.
    fn active(&self, t: Ticks) -> bool {
        if self.level.at(Some(t)) {
            return false;
        }
        self.level.since(t).is_none_or(|a| a + self.delay <= t)
    }

    /// The first tick at or after `from` at which it becomes active. In the window `off`
    /// it is turned off: a low it would have seen there is seen at the window's end, if
    /// it lasts.
    fn activation(&self, from: Ticks, off: Option<(Ticks, Ticks)>) -> Option<Ticks> {
        // The low the input is in at `from` (if it began at a change: low from before
        // every change is active already), then the later ones.
        let mut high = self.level.at(Some(from));
        let mut low_since = if high { None } else { self.level.since(from) };
        let mut changes = self.level.changes_after(from);
        loop {
            // The next change to the other level.
            let next = changes.find(|&(_, level)| level != high);
            if let Some(a) = low_since {
                let at = match off {
                    Some((start, end)) if (start..end).contains(&(a + self.delay)) => end,
                    _ => a + self.delay,
                };
                if at != Ticks::MAX && at >= from && next.is_none_or(|(b, _)| at < b) {
                    return Some(at);
                }
            }
            let (t, level) = next?;
            high = level;
            low_since = (!high).then_some(t);
        }
    }

    /// While it is active at `t`: when it lets go (`None`: not that its input knows).
    fn release(&self, t: Ticks) -> Option<Ticks> {
        self.level.next_change(t)
    }
}

/// The reset sources of a chip.
#[derive(Debug, Clone)]
pub(crate) struct ResetLogic {
    monitors: [Option<Monitor>; 3],
}

impl ResetLogic {
    /// The power-on reset, and the brown-out detector and the RESET pin if the fuses
    /// have them, with their filters in ticks.
    pub(crate) fn new(bod: Option<Ticks>, reset_pin: Option<Ticks>) -> Self {
        let monitor = |delay: Ticks| Monitor {
            level: Schedule::default(),
            delay: delay.max(1),
        };
        Self {
            monitors: [Some(monitor(1)), bod.map(monitor), reset_pin.map(monitor)],
        }
    }

    /// Whether the chip has `source`.
    pub(crate) fn has(&self, source: Source) -> bool {
        self.monitors[source.index()].is_some()
    }

    /// `source`'s input from before the start.
    pub(crate) fn set_initial(&mut self, source: Source, high: bool) {
        if let Some(m) = &mut self.monitors[source.index()] {
            m.level.set_base(high);
        }
    }

    /// `source`'s input from `at` on.
    pub(crate) fn set(&mut self, source: Source, high: bool, at: Ticks) {
        if let Some(m) = &mut self.monitors[source.index()] {
            m.level.set(at, high);
        }
    }

    /// Whether `source` holds the chip in reset at `t`.
    pub(crate) fn is_active(&self, source: Source, t: Ticks) -> bool {
        self.monitors[source.index()]
            .as_ref()
            .is_some_and(|m| m.active(t))
    }

    /// Whether every input stands still: whatever its level, no source becomes active then
    /// (a low from before every change is active already).
    #[inline]
    pub(crate) fn is_still(&self) -> bool {
        self.monitors.iter().flatten().all(|m| m.level.is_empty())
    }

    /// The first source to become active at or after `from`, and when, with the BOD
    /// turned off in the window `bod_off` (asleep, by BODS).
    pub(crate) fn next_activation(
        &self,
        from: Ticks,
        bod_off: Option<(Ticks, Ticks)>,
    ) -> Option<(Ticks, Source)> {
        if self.is_still() {
            return None;
        }
        self.activations(from, Ticks::MAX, bod_off).first().copied()
    }

    /// The sources that become active from `from` to `to` (both included), each with
    /// when, in time order, with the BOD turned off in the window `bod_off`.
    pub(crate) fn activations(
        &self,
        from: Ticks,
        to: Ticks,
        bod_off: Option<(Ticks, Ticks)>,
    ) -> Vec<(Ticks, Source)> {
        if self.is_still() {
            return Vec::new();
        }
        let mut found: Vec<(Ticks, Source)> = Source::ALL
            .iter()
            .filter_map(|&s| {
                let off = bod_off.filter(|_| s == Source::BrownOut);
                let t = self.monitors[s.index()].as_ref()?.activation(from, off)?;
                (t <= to).then_some((t, s))
            })
            .collect();
        found.sort_by_key(|&(t, _)| t);
        found
    }

    /// The first tick at or after `from` at which no source is active (`None`: not that
    /// the inputs know).
    pub(crate) fn release(&self, from: Ticks) -> Option<Ticks> {
        let mut t = from;
        loop {
            let mut next = t;
            for m in self.monitors.iter().flatten() {
                if m.active(t) {
                    next = next.max(m.release(t)?);
                }
            }
            if next == t {
                return Some(t);
            }
            t = next;
        }
    }

    /// Forgets the inputs' changes before `t`, keeping what the filters may still need
    /// for a tick at or after `t`.
    pub(crate) fn forget_before(&mut self, t: Ticks) {
        for m in self.monitors.iter_mut().flatten() {
            if let Some(keep) = t.checked_sub(m.delay + 1) {
                m.level.prune(keep);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(delay: Ticks, base: bool, changes: &[(Ticks, bool)]) -> Monitor {
        let mut level = Schedule::default();
        level.set_base(base);
        for &(t, high) in changes {
            level.set(t, high);
        }
        Monitor { level, delay }
    }

    #[test]
    fn a_low_shorter_than_the_filter_is_no_reset() {
        let m = monitor(
            10,
            true,
            &[(100, false), (105, true), (200, false), (220, true)],
        );
        assert_eq!(m.activation(0, None), Some(210));
        assert!(!m.active(209) && m.active(210) && m.active(219) && !m.active(220));
        assert_eq!(m.release(215), Some(220));
        assert_eq!(m.activation(211, None), None);
        // Low from before the start: active at once, and no activation.
        let m = monitor(10, false, &[(50, true)]);
        assert!(m.active(0));
        assert_eq!(m.activation(0, None), None);
        // A change to the level it has is none.
        let m = monitor(10, true, &[(100, false), (104, false), (130, true)]);
        assert_eq!(m.activation(0, None), Some(110));
    }

    #[test]
    fn an_input_that_stands_still_activates_nothing() {
        // What `ResetLogic::is_still` says: neither high nor low from before every change.
        for base in [false, true] {
            let m = monitor(10, base, &[]);
            for from in [0, 5, 1000] {
                assert_eq!(m.activation(from, None), None);
                assert_eq!(m.activation(from, Some((0, 2000))), None);
            }
        }
    }

    #[test]
    fn turned_off_it_sees_a_low_that_lasts_at_the_end_of_the_window() {
        // Low from 200 to 220 and from 300 on, the filter 10. Off from 205 to 250: the
        // first is missed; off from 205 to 215, it is seen at 215, where it still lasts.
        // Off from 305 until a end not decided: none; decided at 400: there.
        let m = monitor(10, true, &[(200, false), (220, true), (300, false)]);
        assert_eq!(m.activation(0, Some((205, 250))), Some(310));
        assert_eq!(m.activation(0, Some((205, 215))), Some(215));
        assert_eq!(m.activation(250, Some((305, Ticks::MAX))), None);
        assert_eq!(m.activation(250, Some((305, 400))), Some(400));
        // A low seen before the window is seen.
        assert_eq!(m.activation(0, Some((215, 400))), Some(210));
    }

    #[test]
    fn the_last_source_to_let_go_ends_the_reset() {
        let mut r = ResetLogic::new(Some(64), Some(80));
        r.set_initial(Source::PowerOn, false);
        r.set_initial(Source::BrownOut, false);
        r.set_initial(Source::External, true);
        r.set(Source::PowerOn, true, 500);
        r.set(Source::BrownOut, true, 2000);
        assert_eq!(r.release(0), Some(2000));
        // RESET low from 1990 to 2100: active from 2070.
        r.set(Source::External, false, 1990);
        r.set(Source::External, true, 2100);
        assert_eq!(r.release(0), Some(2000));
        assert_eq!(
            r.next_activation(2000, None),
            Some((2070, Source::External))
        );
        assert_eq!(r.release(2070), Some(2100));
    }
}
