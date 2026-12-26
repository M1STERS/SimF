//! Timer/Counter2's asynchronous clocks (DS40002061B §18.9, §9.10): the timer oscillator
//! with its 32.768 kHz crystal, or an external clock on TOSC1 (ASSR's EXCLK).
//!
//! **The crystal** is ideal from power-up (the ruling: SimF has no analog crystal, and
//! the datasheet's "might take as long as one second to stabilize" is not modeled): its
//! rising edge k, k ≥ 1, is at k periods from tick 0, at the first tick at or after it.
//! The period is held as an exact fraction of ticks, so the edges never drift: at
//! 8 MHz, 256 periods of 32.768 kHz are 125 000 ticks exactly.
//!
//! **An external clock** is the rising edges of the level the circuit gives TOSC1 (PB6),
//! each at the tick it crossed the input threshold: the asynchronous timer has no
//! synchronizer on its clock. They are numbered from power-up as they come.

use std::collections::VecDeque;

use crate::port::Ticks;

/// The timer oscillator: a period of `p / q` ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TimerOscillator {
    p: u64,
    q: u64,
}

impl TimerOscillator {
    /// An oscillator of `period` ticks, or `None` if that is not a positive number. A
    /// period within 1e-12 of a fraction with a denominator up to 2^24 is that fraction
    /// (`2·8e6 / 32.768e3` is 15625/32 however the frequencies were rounded).
    #[inline]
    pub(crate) fn new(period: f64) -> Option<Self> {
        if !(period.is_finite() && period > 0.0) {
            return None;
        }
        let (p, q) = fraction(period).unwrap_or_else(|| dyadic(period));
        (p > 0).then_some(Self { p, q })
    }

    /// The tick of rising edge `k` (k ≥ 1): the first tick at or after k periods.
    #[inline]
    pub(crate) fn edge(&self, k: u64) -> Ticks {
        let q = u128::from(self.q);
        ((u128::from(k) * u128::from(self.p)).div_ceil(q)) as Ticks
    }

    /// How many rising edges there are up to tick `t`, `t` included.
    #[inline]
    pub(crate) fn edges_until(&self, t: Ticks) -> u64 {
        (u128::from(t) * u128::from(self.q) / u128::from(self.p)) as u64
    }

    /// Whether a CPU cycle of `cycle` ticks is shorter than a quarter of its period: the
    /// CPU clock is "more than four times the Oscillator frequency" (§18.9).
    #[inline]
    pub(crate) fn allows_cycle(&self, cycle: Ticks) -> bool {
        u128::from(self.p) > 4 * u128::from(cycle) * u128::from(self.q)
    }
}

/// The fraction with the smallest denominator, up to 2^24, within 1e-12 of `x` (a
/// convergent of its continued fraction), if there is one.
fn fraction(x: f64) -> Option<(u64, u64)> {
    let (mut h0, mut h1) = (1.0, x.floor());
    let (mut k0, mut k1) = (0.0, 1.0);
    let mut rest = x - x.floor();
    loop {
        if (x - h1 / k1).abs() <= 1e-12 * x {
            return (h1 < 2f64.powi(63)).then_some((h1 as u64, k1 as u64));
        }
        if rest == 0.0 {
            return None;
        }
        let y = 1.0 / rest;
        let a = y.floor();
        rest = y - a;
        (h0, h1) = (h1, a * h1 + h0);
        (k0, k1) = (k1, a * k1 + k0);
        if k1 > 2f64.powi(24) {
            return None;
        }
    }
}

/// `x` exactly as the binary fraction it is (its mantissa over a power of two), with
/// the denominator kept below 2^62.
fn dyadic(x: f64) -> (u64, u64) {
    let bits = x.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i64;
    let mut mantissa = bits & ((1 << 52) - 1);
    if exponent != 0 {
        mantissa |= 1 << 52;
    }
    // x = mantissa · 2^(exponent − 1075).
    let mut e = exponent.max(1) - 1075;
    if e >= 0 {
        // A period of 2^53 ticks or more: an integer, as long as it fits.
        return (mantissa.checked_shl(e as u32).unwrap_or(u64::MAX), 1);
    }
    while e < -62 {
        mantissa >>= 1;
        e += 1;
    }
    (mantissa, 1 << -e)
}

/// The rising edges of an external clock on TOSC1 that are known, numbered from
/// power-up: edge `first` is the oldest kept.
#[derive(Debug, Clone, Default)]
pub(crate) struct ExternalClock {
    /// How many edges came before the oldest kept.
    forgotten: u64,
    ticks: VecDeque<Ticks>,
    last: Option<Ticks>,
}

impl ExternalClock {
    /// A rising edge at `t`, after every edge it holds.
    #[inline]
    pub(crate) fn push(&mut self, t: Ticks) {
        debug_assert!(self.last.is_none_or(|l| l < t));
        self.ticks.push_back(t);
        self.last = Some(t);
    }

    /// The tick of edge `k`, if it is known (and not forgotten).
    #[inline]
    pub(crate) fn edge(&self, k: u64) -> Option<Ticks> {
        let i = k.checked_sub(self.forgotten + 1)?;
        self.ticks.get(usize::try_from(i).ok()?).copied()
    }

    /// How many rising edges there are up to tick `t`, of those known.
    #[inline]
    pub(crate) fn edges_until(&self, t: Ticks) -> u64 {
        self.forgotten + self.ticks.partition_point(|&e| e <= t) as u64
    }

    /// The tick of the latest edge known, if any.
    #[inline]
    pub(crate) fn last(&self) -> Option<Ticks> {
        self.last
    }

    /// Forgets the edges up to number `k`.
    #[inline]
    pub(crate) fn forget_through(&mut self, k: u64) {
        while self.forgotten < k && self.ticks.pop_front().is_some() {
            self.forgotten += 1;
        }
    }

    /// How many edges it keeps, for the tests.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.ticks.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crystal_of_32768_hz_at_8_mhz_never_drifts() {
        // 2 ticks per period of 8 MHz: 488.28125 ticks per period of 32.768 kHz.
        let x = TimerOscillator::new(2.0 * 8e6 / 32768.0).unwrap();
        // Edge k at ceil(k · 15625 / 32).
        assert_eq!(
            [1, 2, 31, 32, 33].map(|k| x.edge(k)),
            [489, 977, 15137, 15625, 16114]
        );
        assert_eq!(x.edge(256), 125_000);
        // One hour of edges, still exact.
        assert_eq!(x.edge(32768 * 3600), 8_000_000 * 2 * 3600);
        // Counting: edges at or before a tick.
        assert_eq!(
            [0, 488, 489, 976, 977, 125_000].map(|t| x.edges_until(t)),
            [0, 0, 1, 1, 2, 256]
        );
        assert_eq!(x.edges_until(8_000_000 * 2 * 3600), 32768 * 3600);
    }

    #[test]
    fn a_frequency_rounded_by_a_unit_suffix_is_still_exact() {
        // "32.768k" read as 32.768 × 1000 need not be 32768 exactly.
        let tosc = 32.768 * 1e3;
        let x = TimerOscillator::new(2.0 * 8e6 / tosc).unwrap();
        assert_eq!(x.edge(32), 15625);
        assert_eq!(x.edge(256), 125_000);
    }

    #[test]
    fn edges_and_counts_agree() {
        // π·1000 is no small fraction: it is held as the binary fraction it is.
        for period in [
            20.0,
            488.28125,
            976.5625,
            7.5,
            1e6 / 3.0,
            std::f64::consts::PI * 1e3,
        ] {
            let x = TimerOscillator::new(period).unwrap();
            for k in 1..2000 {
                let t = x.edge(k);
                assert_eq!(x.edges_until(t), k, "period {period}, edge {k}");
                assert_eq!(x.edges_until(t - 1), k - 1, "period {period}, edge {k}");
                assert!(t as f64 >= k as f64 * period - 1e-6);
                assert!((t as f64) < k as f64 * period + 1.0);
            }
        }
    }

    #[test]
    fn only_positive_periods_make_an_oscillator() {
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(TimerOscillator::new(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_cpu_clock_must_be_more_than_four_times_faster() {
        // A period of 488.28125 ticks: CPU cycles up to 122 ticks are shorter than a
        // quarter (122.0703125), 123 are not.
        let x = TimerOscillator::new(488.28125).unwrap();
        assert!(x.allows_cycle(2));
        assert!(x.allows_cycle(122));
        assert!(!x.allows_cycle(123));
        // Exactly four times is not more: a period of 20 ticks, a cycle of 5.
        let y = TimerOscillator::new(20.0).unwrap();
        assert!(y.allows_cycle(4));
        assert!(!y.allows_cycle(5));
    }

    #[test]
    fn an_external_clock_numbers_its_edges_from_power_up() {
        let mut c = ExternalClock::default();
        assert_eq!(c.edges_until(1000), 0);
        assert_eq!(c.last(), None);
        for t in [100, 250, 400] {
            c.push(t);
        }
        assert_eq!(
            [1, 2, 3, 4].map(|k| c.edge(k)),
            [Some(100), Some(250), Some(400), None]
        );
        assert_eq!(
            [99, 100, 399, 400, 10_000].map(|t| c.edges_until(t)),
            [0, 1, 2, 3, 3]
        );
        assert_eq!(c.last(), Some(400));
        c.forget_through(2);
        assert_eq!(c.len(), 1);
        assert_eq!(c.edge(2), None);
        assert_eq!(c.edge(3), Some(400));
        assert_eq!(c.edges_until(10_000), 3);
        c.push(600);
        assert_eq!(c.edge(4), Some(600));
        // Forgetting everything keeps the numbering.
        c.forget_through(4);
        assert_eq!(c.len(), 0);
        assert_eq!(c.last(), Some(600));
        assert_eq!(c.edges_until(10_000), 4);
        c.push(700);
        assert_eq!(c.edge(5), Some(700));
    }
}
