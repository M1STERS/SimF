//! How bright a glowing part is: the average of the current that lights it over the
//! last [`WINDOW`] of simulated time, as a fraction of the current at which it is fully
//! lit.
//!
//! Averaging over simulated time, not over each frame of the window, keeps a PWM-driven
//! LED steady however slowly the run goes: a frame of a run at 0.3× real time covers
//! about 5 ms, less than a few periods of Arduino's 490 Hz PWM.

use std::collections::VecDeque;

/// The stretch of simulated time a glow averages over, in seconds.
pub const WINDOW: f64 = 20e-3;

/// The current through a glowing part over the last [`WINDOW`], kept as it comes.
#[derive(Debug, Clone, Default)]
pub struct Glow {
    /// Points (time, current) from the last one before the window to the newest.
    points: VecDeque<(f64, f64)>,
}

impl Glow {
    /// No points yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the point (`t`, `current`); `t` is after the points before it (one at the
    /// same time replaces the last).
    pub fn push(&mut self, t: f64, current: f64) {
        match self.points.back_mut() {
            Some(last) if t <= last.0 => *last = (last.0, current),
            _ => self.points.push_back((t, current)),
        }
        // Keep one point at or before the window's start, to interpolate there.
        let start = t - WINDOW;
        while self.points.len() > 2 && self.points[1].0 <= start {
            self.points.pop_front();
        }
    }

    /// The average current over the last [`WINDOW`] (or over all the points, while the
    /// run is shorter); the newest value with a single point, `None` without one.
    pub fn average(&self) -> Option<f64> {
        let (&(end, last), first) = (self.points.back()?, self.points.front()?);
        let start = (end - WINDOW).max(first.0);
        if end <= start {
            return Some(last);
        }
        let mut area = 0.0;
        let mut points = self.points.iter().copied();
        let mut previous = points.next()?;
        for (t, i) in points {
            let (t0, i0) = previous;
            previous = (t, i);
            if t <= start {
                continue;
            }
            // The part of the segment inside the window, its start interpolated.
            let (a, ia) = if t0 < start {
                (start, i0 + (i - i0) * (start - t0) / (t - t0))
            } else {
                (t0, i0)
            };
            area += 0.5 * (ia + i) * (t - a);
        }
        Some(area / (end - start))
    }

    /// The brightness from 0 (dark) to 1 (fully lit at `full` amperes or more): the
    /// average current over `full`, linear. A current out of the pin, or none, is dark.
    pub fn brightness(&self, full: f64) -> f64 {
        match self.average() {
            Some(average) if full > 0.0 && average > 0.0 => (average / full).min(1.0),
            _ => 0.0,
        }
    }

    /// Forgets every point (a new run).
    pub fn clear(&mut self) {
        self.points.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_wave_averages_to_its_duty() {
        let mut glow = Glow::new();
        // 10 mA for 0.5 ms, 0 for 0.5 ms, edges of 1 µs, over 40 ms.
        let mut t = 0.0;
        for _ in 0..40 {
            for (dt, i) in [
                (1e-6, 10e-3),
                (0.499e-3, 10e-3),
                (1e-6, 0.0),
                (0.499e-3, 0.0),
            ] {
                t += dt;
                glow.push(t, i);
            }
        }
        let average = glow.average().unwrap();
        assert!((average - 5e-3).abs() < 1e-6, "{average}");
        assert!((glow.brightness(20e-3) - 0.25).abs() < 1e-3);
        assert_eq!(glow.brightness(1e-3), 1.0);
    }

    #[test]
    fn only_the_last_window_counts() {
        let mut glow = Glow::new();
        glow.push(0.0, 1.0);
        glow.push(0.1, 1.0);
        // A step to 0 at 0.1 s; 15 ms later the window holds 5 ms of 1 and 15 of 0,
        // with the ramp between 0.1 and 0.1 + 1 µs.
        glow.push(0.1 + 1e-6, 0.0);
        glow.push(0.115, 0.0);
        let average = glow.average().unwrap();
        assert!(
            (average - (5e-3 + 0.5e-6) / 20e-3).abs() < 1e-9,
            "{average}"
        );
        // Older points are dropped, but one before the window stays.
        assert!(glow.points.len() <= 4);
        assert!(glow.points[0].0 <= 0.115 - WINDOW);
    }

    #[test]
    fn a_short_run_averages_what_it_has() {
        let mut glow = Glow::new();
        assert_eq!(glow.average(), None);
        assert_eq!(glow.brightness(1.0), 0.0);
        glow.push(0.0, 2.0);
        assert_eq!(glow.average(), Some(2.0));
        glow.push(1e-3, 4.0);
        assert!((glow.average().unwrap() - 3.0).abs() < 1e-12);
        // The same time again replaces the value.
        glow.push(1e-3, 6.0);
        assert!((glow.average().unwrap() - 4.0).abs() < 1e-12);
        glow.clear();
        assert_eq!(glow.average(), None);
    }

    #[test]
    fn a_reverse_current_is_dark() {
        let mut glow = Glow::new();
        glow.push(0.0, -1e-3);
        glow.push(1e-3, -1e-3);
        assert_eq!(glow.brightness(20e-3), 0.0);
        assert_eq!(glow.brightness(0.0), 0.0);
    }

    #[test]
    fn pushing_in_pieces_equals_pushing_at_once() {
        // Irregular points, pushed one by one: the average is the brute-force one over
        // the last window.
        let points: Vec<(f64, f64)> = (0..3000)
            .map(|k| {
                let t = k as f64 * 1e-5 + (k as f64 * 0.37).sin().abs() * 4e-6;
                (t, (k as f64 * 0.01).sin())
            })
            .collect();
        let mut glow = Glow::new();
        for &(t, i) in &points {
            glow.push(t, i);
        }
        let end = points.last().unwrap().0;
        let start = end - WINDOW;
        // Brute force: a fine sum of the linear interpolation.
        let value = |x: f64| {
            let k = points
                .partition_point(|p| p.0 <= x)
                .clamp(1, points.len() - 1);
            let ((t0, i0), (t1, i1)) = (points[k - 1], points[k]);
            i0 + (i1 - i0) * (x - t0) / (t1 - t0)
        };
        let n = 200_000;
        let brute: f64 = (0..n)
            .map(|j| value(start + (j as f64 + 0.5) * WINDOW / n as f64))
            .sum::<f64>()
            / n as f64;
        let average = glow.average().unwrap();
        assert!((average - brute).abs() < 1e-6, "{average} vs {brute}");
    }
}
