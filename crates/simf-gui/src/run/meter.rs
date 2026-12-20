//! What a meter reads: the mean and the RMS of a signal over a stretch of simulated
//! time, from its points joined by straight lines.
//!
//! The signal between two points is taken as the straight line between them, as the
//! viewer draws it, and both numbers are exact for that line: the mean by trapezoids,
//! and the RMS by the integral of the square of each straight piece. The RMS is that of
//! the part that varies (the mean taken away first, so a large offset loses no digits),
//! as a handheld meter's AC range reads.
//!
//! A live run gives its points as they come: a [`Window`] keeps those of the last
//! stretch. A finished run has them all: [`over`] reads them where it is asked. Both
//! read every point of the run, never the viewer's thinned copy, which keeps only each
//! column's extremes and would make a mean wrong.

use std::collections::VecDeque;

/// What a meter read over a stretch of time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// The mean.
    pub mean: f64,
    /// The RMS of the signal minus its mean (0 for a steady signal).
    pub rms: f64,
    /// Where the stretch starts, in seconds.
    pub from: f64,
    /// Where it ends.
    pub to: f64,
}

/// The points of a signal over the last `span` of simulated time, kept as they come.
#[derive(Debug, Clone)]
pub struct Window {
    span: f64,
    /// Points (time, value) from the last one at or before the window's start to the
    /// newest.
    points: VecDeque<(f64, f64)>,
}

impl Window {
    /// No points yet; it will read over the last `span` seconds.
    pub fn new(span: f64) -> Self {
        Self {
            span,
            points: VecDeque::new(),
        }
    }

    /// The stretch it reads over, in seconds.
    pub fn span(&self) -> f64 {
        self.span
    }

    /// Adds the point (`t`, `value`); `t` is after the points before it (one at the
    /// same time, or earlier, replaces the last point's value).
    pub fn push(&mut self, t: f64, value: f64) {
        match self.points.back_mut() {
            Some(last) if t <= last.0 => last.1 = value,
            _ => self.points.push_back((t, value)),
        }
        // Keep one point at or before the window's start, to interpolate there.
        let start = t - self.span;
        while self.points.len() > 2 && self.points[1].0 <= start {
            self.points.pop_front();
        }
    }

    /// The reading over the last `span` (over all the points, while there is less);
    /// the newest value with a single point, `None` without one.
    pub fn reading(&self) -> Option<Reading> {
        let (&(end, _), &(first, _)) = (self.points.back()?, self.points.front()?);
        read(
            self.points.iter().copied(),
            (end - self.span).max(first),
            end,
        )
    }

    /// Forgets every point (a new run).
    pub fn clear(&mut self) {
        self.points.clear();
    }

    /// The points kept, oldest first.
    #[cfg(test)]
    pub(crate) fn kept(&self) -> &VecDeque<(f64, f64)> {
        &self.points
    }
}

/// The reading over the `window` seconds that end at `end`, from a signal's points
/// (`times` increasing, as a run's are; two points at the same time are a vertical
/// edge). A window that would start before the first point starts there; an `end`
/// past the last point is the last point. `None` without points, or for an `end`
/// before the first.
pub fn over(times: &[f64], values: &[f64], end: f64, window: f64) -> Option<Reading> {
    let n = times.len().min(values.len());
    let (times, values) = (&times[..n], &values[..n]);
    let (&first, &last) = (times.first()?, times.last()?);
    if end < first || end.is_nan() {
        return None;
    }
    let end = end.min(last);
    let start = (end - window).max(first);
    // The points that matter: the last at or before `start` to the first after `end`.
    let from = times.partition_point(|&t| t <= start).saturating_sub(1);
    let to = (times.partition_point(|&t| t <= end) + 1).min(n);
    read(
        times[from..to]
            .iter()
            .copied()
            .zip(values[from..to].iter().copied()),
        start,
        end,
    )
}

/// The reading of the straight lines between `points` (in time order) from `start` to
/// `end`; at the instant `end` when the two are equal. `None` when no point is at or
/// before `end`.
fn read<I>(points: I, start: f64, end: f64) -> Option<Reading>
where
    I: Iterator<Item = (f64, f64)> + Clone,
{
    if end <= start {
        return at(points, end).map(|value| Reading {
            mean: value,
            rms: 0.0,
            from: end,
            to: end,
        });
    }
    let length = end - start;
    // Measured from the first value in the window, so that a steady signal reads
    // exactly itself and an RMS of exactly 0: the pieces' lengths need not add up to
    // `length` in the last bit.
    let reference = pieces(points.clone(), start, end)
        .next()
        .map_or(0.0, |((_, xa), _)| xa);
    let mean = reference
        + pieces(points.clone(), start, end)
            .map(|((a, xa), (b, xb))| 0.5 * ((xa - reference) + (xb - reference)) * (b - a))
            .sum::<f64>()
            / length;
    // The integral of the square of a straight piece from ya to yb over `h` is
    // h (ya² + ya·yb + yb²) / 3, exactly.
    let square = pieces(points, start, end)
        .map(|((a, xa), (b, xb))| {
            let (ya, yb) = (xa - mean, xb - mean);
            (b - a) * (ya * ya + ya * yb + yb * yb) / 3.0
        })
        .sum::<f64>()
        / length;
    Some(Reading {
        mean,
        rms: square.max(0.0).sqrt(),
        from: start,
        to: end,
    })
}

/// The straight pieces between consecutive points, each cut to [`start`, `end`], with
/// its ends' values interpolated; pieces of no length are left out.
fn pieces<I>(points: I, start: f64, end: f64) -> impl Iterator<Item = ((f64, f64), (f64, f64))>
where
    I: Iterator<Item = (f64, f64)>,
{
    let mut previous: Option<(f64, f64)> = None;
    points.filter_map(move |(t1, x1)| {
        let (t0, x0) = previous.replace((t1, x1))?;
        let (a, b) = (t0.max(start), t1.min(end));
        if b <= a {
            return None;
        }
        let value = |t: f64| x0 + (x1 - x0) * (t - t0) / (t1 - t0);
        Some(((a, value(a)), (b, value(b))))
    })
}

/// The value of the straight lines between `points` at `t`: the last point's at or
/// before `t`, interpolated towards the next.
fn at<I>(points: I, t: f64) -> Option<f64>
where
    I: Iterator<Item = (f64, f64)>,
{
    let mut before: Option<(f64, f64)> = None;
    for (t1, x1) in points {
        if t1 <= t {
            before = Some((t1, x1));
            continue;
        }
        return before.map(|(t0, x0)| x0 + (x1 - x0) * (t - t0) / (t1 - t0));
    }
    before.map(|(_, x)| x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Times 0..=n·step and the signal `f` at them.
    fn sampled(n: usize, step: f64, f: impl Fn(f64) -> f64) -> (Vec<f64>, Vec<f64>) {
        let times: Vec<f64> = (0..=n).map(|k| k as f64 * step).collect();
        let values = times.iter().map(|&t| f(t)).collect();
        (times, values)
    }

    #[test]
    fn a_constant_reads_itself_and_no_rms() {
        let (times, values) = sampled(100, 1e-3, |_| 2.5);
        let reading = over(&times, &values, 0.1, 0.05).unwrap();
        assert_eq!(reading.mean, 2.5);
        assert_eq!(reading.rms, 0.0);
        assert_eq!((reading.from, reading.to), (0.05, 0.1));
    }

    #[test]
    fn a_constant_on_irregular_steps_reads_exactly_itself_and_no_rms() {
        // Steps whose sum over the window is not the window's length to the last bit.
        let times: Vec<f64> = (0..500)
            .map(|k| k as f64 * 1.37e-3 + (k as f64 * 0.71).sin().abs() * 3.1e-4)
            .collect();
        let values = vec![2.5; times.len()];
        let reading = over(&times, &values, 0.6131, 0.1).unwrap();
        assert_eq!(reading.mean, 2.5);
        assert_eq!(reading.rms, 0.0);
        let mut window = Window::new(0.0731);
        for &t in &times {
            window.push(t, -0.3);
        }
        let reading = window.reading().unwrap();
        assert_eq!((reading.mean, reading.rms), (-0.3, 0.0));
    }

    #[test]
    fn a_triangle_wave_s_rms_is_its_amplitude_over_root_3() {
        // A triangle between −1 and 1 on a 2 V offset: straight lines, so its points
        // are exact, and the reading is to the last digits.
        let period = 20e-3;
        let mut times = Vec::new();
        let mut values = Vec::new();
        for k in 0..=20 {
            times.push(k as f64 * period / 4.0);
            values.push(2.0 + [0.0, 1.0, 0.0, -1.0][k % 4]);
        }
        let reading = over(&times, &values, 0.1, 0.1).unwrap();
        assert!((reading.mean - 2.0).abs() < 1e-12, "{}", reading.mean);
        assert!(
            (reading.rms - 1.0 / 3f64.sqrt()).abs() < 1e-12,
            "{}",
            reading.rms
        );
    }

    #[test]
    fn a_sine_over_whole_periods_reads_its_amplitude_over_root_2() {
        // 1 V amplitude at 50 Hz on a 2 V offset, 2000 points a period: the straight
        // lines between points are within (π/2000)²/6 of the sine's RMS.
        let f = |t: f64| 2.0 + (2.0 * std::f64::consts::PI * 50.0 * t).sin();
        let (times, values) = sampled(20_000, 1e-5, f);
        let reading = over(&times, &values, 0.2, 0.1).unwrap();
        assert!((reading.mean - 2.0).abs() < 1e-9, "{}", reading.mean);
        let rms = std::f64::consts::FRAC_1_SQRT_2;
        assert!((reading.rms - rms).abs() < 1e-6, "{}", reading.rms);
    }

    #[test]
    fn a_square_wave_at_a_quarter_duty() {
        // 0 to 5 V, high a quarter of each 1 ms period, with vertical edges (two
        // points at the same time): mean 1.25 V, AC RMS 5·√(0.25·0.75).
        let mut times = Vec::new();
        let mut values = Vec::new();
        for k in 0..10 {
            let t = k as f64 * 1e-3;
            for (dt, v) in [(0.0, 5.0), (0.25e-3, 5.0), (0.25e-3, 0.0), (1e-3, 0.0)] {
                times.push(t + dt);
                values.push(v);
            }
        }
        let reading = over(&times, &values, 10e-3, 10e-3).unwrap();
        assert!((reading.mean - 1.25).abs() < 1e-12, "{}", reading.mean);
        let rms = 5.0 * (0.25f64 * 0.75).sqrt();
        assert!((reading.rms - rms).abs() < 1e-12, "{}", reading.rms);
    }

    #[test]
    fn the_window_s_ends_are_interpolated() {
        // A ramp x = t from 0 to 1 s, points every 0.1 s: over 0.25 s ending at
        // 0.73 s, the mean is the middle, 0.605, and the RMS that of a ramp of 0.25,
        // 0.25/√12.
        let (times, values) = sampled(10, 0.1, |t| t);
        let reading = over(&times, &values, 0.73, 0.25).unwrap();
        assert!((reading.mean - 0.605).abs() < 1e-12, "{}", reading.mean);
        assert!(
            (reading.rms - 0.25 / 12f64.sqrt()).abs() < 1e-12,
            "{}",
            reading.rms
        );
        assert!((reading.from - 0.48).abs() < 1e-15);
        assert_eq!(reading.to, 0.73);
    }

    #[test]
    fn a_run_shorter_than_the_window_is_read_whole() {
        let (times, values) = sampled(10, 1e-3, |t| t * 1e3);
        let reading = over(&times, &values, 10e-3, 100e-3).unwrap();
        assert_eq!((reading.from, reading.to), (0.0, 10e-3));
        assert!((reading.mean - 5.0).abs() < 1e-12);
        // An end past the last point is the last point; one before the first is none.
        assert_eq!(over(&times, &values, 1.0, 100e-3), Some(reading));
        assert_eq!(over(&times, &values, -1e-3, 100e-3), None);
        assert_eq!(over(&[], &[], 0.0, 1.0), None);
    }

    #[test]
    fn a_single_point_or_a_window_of_no_length_reads_the_value_there() {
        let single = over(&[0.0], &[3.0], 0.0, 0.1).unwrap();
        assert_eq!(
            single,
            Reading {
                mean: 3.0,
                rms: 0.0,
                from: 0.0,
                to: 0.0
            }
        );
        // At the first point, with points after it.
        let (times, values) = sampled(10, 1.0, |t| 2.0 * t + 1.0);
        let reading = over(&times, &values, 0.0, 0.5).unwrap();
        assert_eq!((reading.mean, reading.rms), (1.0, 0.0));
        let mut window = Window::new(0.1);
        assert_eq!(window.reading(), None);
        window.push(1.0, 4.0);
        assert_eq!(window.reading().map(|r| r.mean), Some(4.0));
    }

    #[test]
    fn a_window_reads_as_over_does_on_the_same_points() {
        // Irregular points pushed one by one: the window's reading equals that of the
        // whole run's points over the same stretch, and old points are dropped.
        let points: Vec<(f64, f64)> = (0..3000)
            .map(|k| {
                let t = k as f64 * 1e-4 + (k as f64 * 0.37).sin().abs() * 4e-5;
                (t, (k as f64 * 0.01).sin() + 0.5)
            })
            .collect();
        let mut window = Window::new(0.1);
        for &(t, x) in &points {
            window.push(t, x);
        }
        let (times, values): (Vec<f64>, Vec<f64>) = points.iter().copied().unzip();
        let end = *times.last().unwrap();
        let batch = over(&times, &values, end, 0.1).unwrap();
        let live = window.reading().unwrap();
        assert_eq!(live.from, batch.from);
        assert_eq!(live.to, batch.to);
        assert!((live.mean - batch.mean).abs() < 1e-14);
        assert!((live.rms - batch.rms).abs() < 1e-14);
        assert!(window.kept().len() < 1100, "{}", window.kept().len());
        assert!(window.kept()[0].0 <= end - 0.1);
    }

    #[test]
    fn a_window_takes_a_point_at_the_same_time_as_a_new_value() {
        let mut window = Window::new(1.0);
        window.push(0.0, 2.0);
        window.push(1e-3, 4.0);
        window.push(1e-3, 6.0);
        let reading = window.reading().unwrap();
        assert!((reading.mean - 4.0).abs() < 1e-12);
        window.clear();
        assert_eq!(window.reading(), None);
        assert_eq!(window.span(), 1.0);
    }
}
