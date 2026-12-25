//! Fourier analysis of a transient's results (`.four`).
//!
//! A transient's points are unevenly spaced, and between two of them the results are
//! drawn as straight lines. The Fourier coefficients here are the exact integrals of
//! those lines, so no point is interpolated onto an even grid first.

use std::f64::consts::{PI, TAU};

/// The Fourier components of a signal over a whole number of periods.
#[derive(Debug, Clone, PartialEq)]
pub struct Fourier {
    /// The fundamental frequency, in hertz.
    pub frequency: f64,
    /// The mean value over the periods analyzed.
    pub dc: f64,
    /// The harmonics, from the first (the fundamental) up.
    pub harmonics: Vec<Harmonic>,
    /// How many points of the signal the shortest period of the highest harmonic has, on
    /// average.
    pub points_per_cycle: f64,
}

/// The Fourier components of one signal of an analysis, as a `.four` line asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct FourierTable {
    /// Which of the run's analyses: its index.
    pub analysis: usize,
    /// The signal, as asked for: `V(out)`, or a difference `V(a,b)`.
    pub signal: String,
    /// Its components.
    pub fourier: Fourier,
}

/// One harmonic: `amplitude·sin(2π·n·f·t + phase)`, with the time `t` of the transient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Harmonic {
    /// Its amplitude (the peak, not the rms value).
    pub amplitude: f64,
    /// Its phase in degrees, from −180 to 180, against a sine that starts at t = 0.
    pub phase: f64,
}

impl Fourier {
    /// The components of the signal with `values` at `times` (in rising order) for the
    /// frequency `frequency` and `count` harmonics, over the last `periods` periods
    /// before the last point.
    pub fn new(
        times: &[f64],
        values: &[f64],
        frequency: f64,
        count: usize,
        periods: usize,
    ) -> Result<Self, String> {
        if !(frequency.is_finite() && frequency > 0.0) {
            return Err(format!(
                "the frequency must be positive, got {frequency} Hz"
            ));
        }
        if count == 0 || periods == 0 {
            return Err("it needs at least one harmonic and one period".into());
        }
        let (Some(&first), Some(&end)) = (times.first(), times.last()) else {
            return Err("the transient has no points".into());
        };
        Self::check_span(end - first, frequency, periods)?;
        let span = periods as f64 / frequency;
        let start = (end - span).max(first);
        let (times, values) = window(times, values, start);

        let mean = |integral: f64| integral / span;
        let segments = || {
            times
                .windows(2)
                .zip(values.windows(2))
                .map(|(t, v)| (t[0], t[1], v[0], v[1]))
                .filter(|(t0, t1, _, _)| t1 > t0)
        };
        let dc = mean(
            segments()
                .map(|(t0, t1, v0, v1)| 0.5 * (v0 + v1) * (t1 - t0))
                .sum(),
        );
        let harmonics = (1..=count)
            .map(|n| {
                let omega = TAU * frequency * n as f64;
                // The integrals of v·cos(ω·u) and v·sin(ω·u), with u = t - start.
                let (mut cosine, mut sine) = (0.0, 0.0);
                for (t0, t1, v0, v1) in segments() {
                    // The mean goes out first: it adds nothing over whole periods, but it
                    // can be far larger than the harmonics.
                    let (c, s) = line_integrals(t0 - start, t1 - start, v0 - dc, v1 - dc, omega);
                    cosine += c;
                    sine += s;
                }
                let (a, b) = (2.0 * mean(cosine), 2.0 * mean(sine));
                // a·cos(ω·u) + b·sin(ω·u) = A·sin(ω·u + φ), and u = t - start.
                let turns = (frequency * n as f64 * start).fract();
                let phase = wrap(a.atan2(b) - TAU * turns).to_degrees();
                Harmonic {
                    amplitude: a.hypot(b),
                    phase,
                }
            })
            .collect();
        Ok(Self {
            frequency,
            dc,
            harmonics,
            points_per_cycle: (times.len() - 1) as f64 / (periods * count) as f64,
        })
    }

    /// Checks that a transient that saves `saved` seconds has `periods` periods of
    /// `frequency`. A caller can do it before the transient, which may be long.
    pub fn check_span(saved: f64, frequency: f64, periods: usize) -> Result<(), String> {
        let span = periods as f64 / frequency;
        // The rounding of tstop is not a missing piece of the period.
        if span - saved > 1e-9 * span {
            return Err(format!(
                "{periods} period{} of {frequency} Hz take {span} s, but the transient saves only {saved} s; make it longer",
                if periods == 1 { "" } else { "s" },
            ));
        }
        Ok(())
    }

    /// The total harmonic distortion: the rms value of the harmonics after the first,
    /// over the first's. `None` if the first is zero or the only one.
    pub fn distortion(&self) -> Option<f64> {
        let (first, rest) = self
            .harmonics
            .split_first()
            .filter(|(_, r)| !r.is_empty())?;
        let power: f64 = rest.iter().map(|h| h.amplitude * h.amplitude).sum();
        (first.amplitude > 0.0).then(|| power.sqrt() / first.amplitude)
    }
}

/// An angle within −π to π.
fn wrap(angle: f64) -> f64 {
    let turned = (angle + PI).rem_euclid(TAU) - PI;
    // −180° and 180° are one phase: the positive name.
    if turned <= -PI + 1e-12 {
        turned + TAU
    } else {
        turned
    }
}

/// The points from `start` on, beginning with one interpolated there.
fn window(times: &[f64], values: &[f64], start: f64) -> (Vec<f64>, Vec<f64>) {
    let next = times.partition_point(|&t| t <= start);
    let mut t = vec![start];
    let mut v = vec![match next.checked_sub(1) {
        Some(k) if next < times.len() => {
            let part = (start - times[k]) / (times[next] - times[k]);
            values[k] + part * (values[next] - values[k])
        }
        Some(k) => values[k],
        None => values[0],
    }];
    t.extend_from_slice(&times[next..]);
    v.extend_from_slice(&values[next..]);
    (t, v)
}

/// `(∫ v·cos(ω·t) dt, ∫ v·sin(ω·t) dt)` over the straight line from `(t0, v0)` to
/// `(t1, v1)`.
fn line_integrals(t0: f64, t1: f64, v0: f64, v1: f64, omega: f64) -> (f64, f64) {
    let h = t1 - t0;
    let half = 0.5 * omega * h;
    // About the middle of the segment, with x = ω·(t - middle) and half = ω·h/2:
    // ∫cos(x) dt = h·sin(half)/half, and ∫(t - middle)/h·sin(x) dt =
    // h·(sin(half) - half·cos(half))/(2·half²). Their series are used where the
    // differences would lose digits.
    let (even, odd) = if half.abs() < 1e-2 {
        let q = half * half;
        (
            1.0 - q / 6.0 + q * q / 120.0,
            half * (1.0 / 6.0 - q / 60.0 + q * q / 1680.0),
        )
    } else {
        (
            half.sin() / half,
            (half.sin() - half * half.cos()) / (2.0 * half * half),
        )
    };
    let (sin, cos) = (omega * (t0 + 0.5 * h)).sin_cos();
    let (mid, rise) = (0.5 * (v0 + v1), v1 - v0);
    (
        h * (mid * even * cos - rise * odd * sin),
        h * (mid * even * sin + rise * odd * cos),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64, tolerance: f64) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} instead of {expected}"
        );
    }

    /// A square wave of ±1 with period 1: 4/(π·n) at the odd harmonics, in phase with a
    /// sine; nothing at the even ones. Its lines are the wave itself, so the result is
    /// exact.
    #[test]
    fn a_square_wave_has_its_textbook_series() {
        let t = [0.0, 0.5, 0.5, 1.0, 1.0, 1.5, 1.5, 2.0];
        let v = [1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0];
        for periods in [1, 2] {
            let f = Fourier::new(&t, &v, 1.0, 9, periods).unwrap();
            close(f.dc, 0.0, 1e-15);
            for (k, h) in f.harmonics.iter().enumerate() {
                let n = (k + 1) as f64;
                if k % 2 == 0 {
                    close(h.amplitude, 4.0 / (PI * n), 1e-14);
                    close(h.phase, 0.0, 1e-10);
                } else {
                    close(h.amplitude, 0.0, 1e-14);
                }
            }
            // √(1/9 + 1/25 + 1/49 + 1/81), the odd harmonics up to the ninth.
            let expected = (1.0 / 9.0 + 1.0 / 25.0 + 1.0 / 49.0 + 1.0 / 81.0f64).sqrt();
            close(f.distortion().unwrap(), expected, 1e-13);
        }
    }

    /// A triangle wave of ±1: 8/(π·n)² at the odd harmonics, with alternating signs.
    #[test]
    fn a_triangle_wave_on_uneven_points() {
        let wave = |t: f64| {
            let u = t.fract();
            if u < 0.25 {
                4.0 * u
            } else if u < 0.75 {
                2.0 - 4.0 * u
            } else {
                4.0 * u - 4.0
            }
        };
        // Its corners, and points between them that fall anywhere.
        let mut t: Vec<f64> = (0..=12).map(|k| f64::from(k) * 0.25).collect();
        t.extend((1..40).map(|k| (f64::from(k) * 0.618_033_988_75) % 3.0));
        t.sort_by(f64::total_cmp);
        let v: Vec<f64> = t.iter().map(|&t| 5.0 + wave(t)).collect();
        let f = Fourier::new(&t, &v, 1.0, 7, 2).unwrap();
        close(f.dc, 5.0, 1e-13);
        for (k, h) in f.harmonics.iter().enumerate() {
            let n = (k + 1) as f64;
            if k % 2 == 0 {
                close(h.amplitude, 8.0 / (PI * n).powi(2), 1e-13);
                let expected = if k % 4 == 0 { 0.0 } else { 180.0 };
                close(h.phase, expected, 1e-9);
            } else {
                close(h.amplitude, 0.0, 1e-13);
            }
        }
    }

    /// The phase is that of the transient's own time, wherever the period starts.
    #[test]
    fn the_phase_refers_to_time_zero() {
        let (f, phase) = (50.0, 40f64);
        let end = 0.0533;
        let t: Vec<f64> = (0..=20_000)
            .map(|k| end * f64::from(k) / 20_000.0)
            .collect();
        let v: Vec<f64> = t
            .iter()
            .map(|&t| 3.0 * (TAU * f * t + phase.to_radians()).sin())
            .collect();
        let result = Fourier::new(&t, &v, f, 3, 1).unwrap();
        close(result.harmonics[0].amplitude, 3.0, 1e-5);
        close(result.harmonics[0].phase, phase, 1e-4);
        assert!(result.distortion().unwrap() < 1e-5);
    }

    #[test]
    fn what_cannot_be_analyzed_is_an_error() {
        let (t, v) = ([0.0, 1.0], [0.0, 1.0]);
        for (frequency, count, periods, expected) in [
            (0.0, 9, 1, "must be positive"),
            (f64::NAN, 9, 1, "must be positive"),
            (1.0, 0, 1, "at least one harmonic"),
            (1.0, 9, 0, "at least one harmonic"),
            (
                0.5,
                9,
                1,
                "1 period of 0.5 Hz take 2 s, but the transient saves only 1 s",
            ),
            (1.0, 9, 2, "2 periods of 1 Hz"),
        ] {
            let error = Fourier::new(&t, &v, frequency, count, periods).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        assert!(Fourier::new(&[], &[], 1.0, 9, 1).is_err());
        // A flat signal has no fundamental to compare with.
        let flat = Fourier::new(&t, &[2.0, 2.0], 1.0, 9, 1).unwrap();
        assert_eq!((flat.dc, flat.distortion()), (2.0, None));
        // One harmonic alone has nothing to compare.
        let one = Fourier::new(&[0.0, 0.25, 0.75, 1.0], &[0.0, 1.0, -1.0, 0.0], 1.0, 1, 1).unwrap();
        assert!(one.harmonics[0].amplitude > 0.5);
        assert_eq!(one.distortion(), None);
    }
}
