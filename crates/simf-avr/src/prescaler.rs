//! The timers' prescalers (DS40002061B §17, Timer/Counter0 and Timer/Counter1; §18.10,
//! Timer/Counter2): a free-running 10-bit counter of the I/O clock whose taps clock a
//! timer at clk_I/O/N.
//!
//! The edges of the I/O clock are numbered from the program's start (its first edge is
//! 0, see [`Clock::edge`](crate::clock::Clock)). The counter counts from there, and from
//! each reset that PSRSYNC or PSRASY writes: tap N fires at the edges `reset + k·N`,
//! k ≥ 1, so the first count comes N cycles after the reset. (The datasheet says only
//! that it comes "1 to N+1" cycles after the timer is started, §17.2; where the counter
//! stands at reset is a ruling.) A division of 1 is the I/O clock itself, which does
//! not go through the counter (Figures 17-2 and 18-12): a reset does not delay it.
//! While TSM holds the reset, the prescaled taps do not fire.

/// A prescaler: where it was last reset, and whether TSM holds it in reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Prescaler {
    reset_at: u64,
    held: bool,
}

impl Prescaler {
    /// A prescaler reset at the program's first edge.
    #[inline]
    pub(crate) fn new() -> Self {
        Self {
            reset_at: 0,
            held: false,
        }
    }

    /// The first edge after edge `after` at which the tap of division `n` fires, or
    /// `None` if it does not (held in reset).
    #[inline]
    pub(crate) fn next_tap(&self, after: u64, n: u64) -> Option<u64> {
        if n == 1 {
            return Some(after + 1);
        }
        if self.held {
            return None;
        }
        let from = after.max(self.reset_at);
        Some(self.reset_at + ((from - self.reset_at) / n + 1) * n)
    }

    /// The prescaler is reset at edge `at`: its taps fire from there.
    #[inline]
    pub(crate) fn reset(&mut self, at: u64) {
        self.reset_at = at;
    }

    /// TSM holds the reset (or lets it go) from edge `at`: when it lets go, the counter
    /// counts from `at`.
    #[inline]
    pub(crate) fn hold(&mut self, held: bool, at: u64) {
        if self.held && !held {
            self.reset_at = at;
        }
        self.held = held;
    }

    /// Its clock (clkIO) stood still for `edges` edges of the CPU clock, which a sleep
    /// mode stops (Table 10-1): its taps come that much later.
    #[inline]
    pub(crate) fn shift(&mut self, edges: u64) {
        self.reset_at += edges;
    }

    /// Whether TSM holds it in reset.
    #[cfg(test)]
    fn is_held(&self) -> bool {
        self.held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_fires_every_n_edges_from_the_last_reset() {
        let mut p = Prescaler::new();
        assert_eq!(
            [0, 7, 8, 9, 63].map(|e| p.next_tap(e, 8)),
            [8, 8, 16, 16, 64].map(Some)
        );
        assert_eq!(p.next_tap(100, 64), Some(128));
        // Reset at edge 13: the taps of 8 are 21, 29 …
        p.reset(13);
        assert_eq!(
            [13, 20, 21].map(|e| p.next_tap(e, 8)),
            [21, 21, 29].map(Some)
        );
        assert_eq!(p.next_tap(13, 1024), Some(1037));
    }

    #[test]
    fn the_undivided_clock_does_not_go_through_the_counter() {
        let mut p = Prescaler::new();
        p.reset(5);
        assert_eq!(p.next_tap(5, 1), Some(6));
        p.hold(true, 6);
        assert_eq!(p.next_tap(6, 1), Some(7));
    }

    #[test]
    fn a_stopped_clock_moves_the_taps_by_the_edges_it_stood_still() {
        // Taps of 8 at 8, 16 …; stopped for 52 edges: 60, 68, 76 …
        let mut p = Prescaler::new();
        p.shift(52);
        assert_eq!(
            [60, 66, 68].map(|e| p.next_tap(e, 8)),
            [68, 68, 76].map(Some)
        );
        assert_eq!(p.next_tap(66, 1), Some(67));
    }

    #[test]
    fn tsm_holds_the_taps_until_it_lets_go() {
        let mut p = Prescaler::new();
        p.hold(true, 10);
        assert!(p.is_held());
        assert_eq!(p.next_tap(10, 8), None);
        // Holding again changes nothing; letting go at 30 counts from 30.
        p.hold(true, 20);
        p.hold(false, 30);
        assert_eq!(p.next_tap(30, 8), Some(38));
        // Letting go when not held does not reset it.
        p.hold(false, 33);
        assert_eq!(p.next_tap(33, 8), Some(38));
    }
}
