//! Time-dependent values of independent sources: PULSE, SIN, EXP and PWL.
//!
//! Every parameter is explicit here. The defaults a netlist may leave out (SPICE3's
//! rules, such as a missing rise time being the `.tran` step) are applied when the
//! netlist is built, so the engine never has to guess.
//!
//! Breakpoints (the corners of a waveform, where its derivative jumps) are produced
//! lazily with [`Waveform::next_breakpoint`], so a fast periodic pulse never builds a
//! huge list.

use std::f64::consts::PI;

use num_complex::Complex64;

/// A trapezoidal pulse train: `PULSE(v1 v2 delay rise fall width period cycles)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Pulse {
    /// Initial value, before `delay` and between pulses.
    pub v1: f64,
    /// Pulsed value.
    pub v2: f64,
    /// Time of the first rising edge.
    pub delay: f64,
    /// Rise time from `v1` to `v2`. Zero is an instantaneous jump.
    pub rise: f64,
    /// Fall time from `v2` back to `v1`. Zero is an instantaneous jump.
    pub fall: f64,
    /// Time spent at `v2`. Infinite: the pulse never falls.
    pub width: f64,
    /// Repetition period. Infinite: a single pulse.
    pub period: f64,
    /// Number of pulses; `None` repeats forever. After the last one the value is `v1`.
    pub cycles: Option<u64>,
}

/// A damped sine: `SIN(offset amplitude freq delay damping phase cycles)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Sine {
    /// DC offset.
    pub offset: f64,
    /// Peak amplitude.
    pub amplitude: f64,
    /// Frequency in hertz.
    pub frequency: f64,
    /// Start of the oscillation. Before it the value is `offset + amplitude·sin(phase)`.
    pub delay: f64,
    /// Exponential damping factor in 1/s.
    pub damping: f64,
    /// Phase in degrees.
    pub phase: f64,
    /// Number of cycles; `None` runs forever. Afterwards the value stays where the last
    /// cycle ended.
    pub cycles: Option<f64>,
}

/// A rise and a decay: `EXP(v1 v2 delay1 tau1 delay2 tau2)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Exponential {
    /// Initial value.
    pub v1: f64,
    /// Value approached from `delay1` on.
    pub v2: f64,
    /// Start of the rise.
    pub delay1: f64,
    /// Rise time constant.
    pub tau1: f64,
    /// Start of the decay back towards `v1`.
    pub delay2: f64,
    /// Decay time constant.
    pub tau2: f64,
}

/// A piecewise-linear waveform through `(time, value)` points.
#[derive(Debug, Clone, PartialEq)]
pub struct PiecewiseLinear {
    /// The points, with non-decreasing times. Before the first point the value is the
    /// first value, after the last point the last value. Two points at the same time
    /// make a jump.
    pub points: Vec<(f64, f64)>,
}

/// The time-dependent part of an independent source.
#[derive(Debug, Clone, PartialEq)]
pub enum Waveform {
    /// `PULSE(...)`
    Pulse(Pulse),
    /// `SIN(...)`
    Sine(Sine),
    /// `EXP(...)`
    Exponential(Exponential),
    /// `PWL(...)`
    PiecewiseLinear(PiecewiseLinear),
}

/// The stimulus of an independent source in an AC analysis: `AC magnitude [phase]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AcStimulus {
    /// Amplitude of the phasor, in volts or amperes.
    pub magnitude: f64,
    /// Phase in degrees.
    pub phase: f64,
}

impl AcStimulus {
    /// The stimulus as a complex number.
    pub fn phasor(&self) -> Complex64 {
        Complex64::from_polar(self.magnitude, self.phase.to_radians())
    }
}

/// What an independent source produces: a DC value, a waveform, an AC stimulus, or
/// any combination.
///
/// DC analyses use the DC value if there is one, and otherwise the waveform at t = 0. A
/// transient analysis, including its initial operating point, always uses the waveform
/// when there is one. An AC analysis finds its operating point as a DC analysis does,
/// and then applies only the AC stimulus: a source without one is zero there.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SourceValue {
    /// The DC value, if given.
    pub dc: Option<f64>,
    /// The waveform, if given.
    pub waveform: Option<Waveform>,
    /// The AC stimulus, if given.
    pub ac: Option<AcStimulus>,
}

impl SourceValue {
    /// A constant value.
    pub fn dc(value: f64) -> Self {
        Self {
            dc: Some(value),
            ..Self::default()
        }
    }

    /// Adds points to the source's PWL waveform while a transient is at `now` (see
    /// [`PiecewiseLinear::append`]). Any other waveform, or none, is an error.
    pub fn append(&mut self, now: f64, points: &[(f64, f64)]) -> Result<(), String> {
        match &mut self.waveform {
            Some(Waveform::PiecewiseLinear(w)) => w.append(now, points),
            _ => Err("it is not a source with a PWL waveform".into()),
        }
    }

    /// A waveform without a separate DC value.
    pub fn waveform(waveform: Waveform) -> Self {
        Self {
            waveform: Some(waveform),
            ..Self::default()
        }
    }

    /// Adds an AC stimulus of `magnitude` (volts or amperes) and `phase` (degrees).
    pub fn with_ac(mut self, magnitude: f64, phase: f64) -> Self {
        self.ac = Some(AcStimulus { magnitude, phase });
        self
    }

    /// The phasor applied in an AC analysis: zero without an AC stimulus.
    pub fn ac_phasor(&self) -> Complex64 {
        self.ac.map_or(Complex64::new(0.0, 0.0), |ac| ac.phasor())
    }

    /// The value used by DC analyses (`.op`, `.dc`).
    pub fn dc_value(&self) -> f64 {
        self.dc
            .or_else(|| self.waveform.as_ref().map(|w| w.value(0.0)))
            .unwrap_or(0.0)
    }

    /// The value at `time` during a transient analysis.
    pub fn transient_value(&self, time: f64) -> f64 {
        match &self.waveform {
            Some(w) => w.value(time),
            None => self.dc.unwrap_or(0.0),
        }
    }

    /// Checks that every number is finite and every duration makes sense.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(dc) = self.dc
            && !dc.is_finite()
        {
            return Err(format!("the DC value must be a finite number, got {dc}"));
        }
        if let Some(ac) = self.ac
            && !(ac.magnitude.is_finite() && ac.phase.is_finite())
        {
            return Err(format!(
                "the AC magnitude and phase must be finite numbers, got {} and {}",
                ac.magnitude, ac.phase
            ));
        }
        match &self.waveform {
            Some(w) => w.validate(),
            None => Ok(()),
        }
    }
}

/// Tolerance used when deciding whether a breakpoint lies strictly after a time, so a
/// corner recomputed with a rounding difference is not returned twice.
fn after(candidate: f64, time: f64) -> bool {
    candidate > time + 1e-15 * time.abs().max(1e-30)
}

impl Waveform {
    /// The value at `time` (seconds). Negative times give the initial value.
    pub fn value(&self, time: f64) -> f64 {
        match self {
            Waveform::Pulse(p) => p.value(time),
            Waveform::Sine(s) => s.value(time),
            Waveform::Exponential(e) => e.value(time),
            Waveform::PiecewiseLinear(w) => w.value(time),
        }
    }

    /// The first corner of the waveform strictly after `time`, if any.
    pub fn next_breakpoint(&self, time: f64) -> Option<f64> {
        match self {
            Waveform::Pulse(p) => p.next_breakpoint(time),
            Waveform::Sine(s) => s.corners().into_iter().find(|&c| after(c, time)),
            Waveform::Exponential(e) => [e.delay1, e.delay2]
                .into_iter()
                .filter(|&c| after(c, time))
                .reduce(f64::min),
            Waveform::PiecewiseLinear(w) => {
                w.points.iter().map(|&(t, _)| t).find(|&t| after(t, time))
            }
        }
    }

    /// Checks the parameters, returning a message that names the bad one.
    pub fn validate(&self) -> Result<(), String> {
        fn finite(what: &str, v: f64) -> Result<(), String> {
            if v.is_finite() {
                Ok(())
            } else {
                Err(format!("{what} must be a finite number, got {v}"))
            }
        }
        fn non_negative(what: &str, v: f64) -> Result<(), String> {
            finite(what, v)?;
            if v < 0.0 {
                return Err(format!("{what} must not be negative, got {v}"));
            }
            Ok(())
        }
        match self {
            Waveform::Pulse(p) => {
                finite("PULSE initial value", p.v1)?;
                finite("PULSE pulsed value", p.v2)?;
                non_negative("PULSE delay", p.delay)?;
                non_negative("PULSE rise time", p.rise)?;
                non_negative("PULSE fall time", p.fall)?;
                if p.width.is_nan() || p.width < 0.0 {
                    return Err(format!("PULSE width must not be negative, got {}", p.width));
                }
                if p.period.is_nan() || p.period <= 0.0 {
                    return Err(format!("PULSE period must be positive, got {}", p.period));
                }
                Ok(())
            }
            Waveform::Sine(s) => {
                finite("SIN offset", s.offset)?;
                finite("SIN amplitude", s.amplitude)?;
                non_negative("SIN frequency", s.frequency)?;
                non_negative("SIN delay", s.delay)?;
                finite("SIN damping", s.damping)?;
                finite("SIN phase", s.phase)?;
                if let Some(n) = s.cycles {
                    non_negative("SIN cycle count", n)?;
                }
                Ok(())
            }
            Waveform::Exponential(e) => {
                finite("EXP initial value", e.v1)?;
                finite("EXP pulsed value", e.v2)?;
                non_negative("EXP rise delay", e.delay1)?;
                non_negative("EXP fall delay", e.delay2)?;
                for (what, tau) in [("EXP rise", e.tau1), ("EXP fall", e.tau2)] {
                    if !(tau.is_finite() && tau > 0.0) {
                        return Err(format!("{what} time constant must be positive, got {tau}"));
                    }
                }
                if e.delay2 < e.delay1 {
                    return Err(format!(
                        "EXP fall delay ({}) is before the rise delay ({})",
                        e.delay2, e.delay1
                    ));
                }
                Ok(())
            }
            Waveform::PiecewiseLinear(w) => {
                if w.points.is_empty() {
                    return Err("PWL needs at least one (time, value) pair".into());
                }
                for &(t, v) in &w.points {
                    non_negative("PWL time", t)?;
                    finite("PWL value", v)?;
                }
                if let Some(pair) = w.points.windows(2).find(|p| p[1].0 < p[0].0) {
                    return Err(format!(
                        "PWL times must not decrease, but {} comes after {}",
                        pair[1].0, pair[0].0
                    ));
                }
                Ok(())
            }
        }
    }
}

impl Pulse {
    /// The cycle that contains `time` and the time within it. `None` once all
    /// requested cycles are over.
    fn locate(&self, time: f64) -> Option<(f64, f64)> {
        let local = time - self.delay;
        if !self.period.is_finite() {
            return Some((0.0, local));
        }
        let cycle = (local / self.period).floor().max(0.0);
        if let Some(n) = self.cycles
            && cycle >= n as f64
        {
            return None;
        }
        Some((cycle, local - cycle * self.period))
    }

    fn value(&self, time: f64) -> f64 {
        if time <= self.delay {
            return self.v1;
        }
        let Some((_, t)) = self.locate(time) else {
            return self.v1;
        };
        if t < self.rise {
            return self.v1 + (self.v2 - self.v1) * t / self.rise;
        }
        let t = t - self.rise;
        if t <= self.width {
            return self.v2;
        }
        let t = t - self.width;
        if t < self.fall {
            return self.v2 + (self.v1 - self.v2) * t / self.fall;
        }
        self.v1
    }

    /// Corner times of cycle `k`, in order. Infinite corners are left out. A cycle
    /// whose rise, width and fall do not fit in the period is cut off where the next
    /// one starts (as in SPICE3), so that end is a corner too.
    fn corners(&self, k: f64) -> impl Iterator<Item = f64> + use<> {
        let (start, end) = if self.period.is_finite() {
            let start = self.delay + k * self.period;
            (start, start + self.period)
        } else {
            (self.delay, f64::INFINITY)
        };
        let top = start + self.rise;
        let fall = top + self.width;
        let cut = if fall + self.fall > end {
            end
        } else {
            f64::INFINITY
        };
        [start, top, fall, fall + self.fall, cut]
            .into_iter()
            .filter(move |&t| t.is_finite() && t <= end)
    }

    fn next_breakpoint(&self, time: f64) -> Option<f64> {
        let last_cycle = self.cycles.map(|n| n.saturating_sub(1) as f64);
        let first = if self.period.is_finite() {
            ((time - self.delay) / self.period).floor().max(0.0)
        } else {
            0.0
        };
        // The answer is in the cycle containing `time` or the next one; look at one more
        // in case rounding put `time` in the previous cycle.
        for k in [first, first + 1.0, first + 2.0] {
            if !self.period.is_finite() && k > 0.0 {
                break;
            }
            if last_cycle.is_some_and(|last| k > last) {
                break;
            }
            if let Some(t) = self.corners(k).find(|&c| after(c, time)) {
                return Some(t);
            }
        }
        None
    }
}

impl Sine {
    fn value(&self, time: f64) -> f64 {
        let phase = self.phase.to_radians();
        if time <= self.delay {
            return self.offset + self.amplitude * phase.sin();
        }
        let mut t = time - self.delay;
        if let Some(n) = self.cycles
            && self.frequency > 0.0
        {
            t = t.min(n / self.frequency);
        }
        self.offset
            + self.amplitude
                * (-t * self.damping).exp()
                * (2.0 * PI * self.frequency * t + phase).sin()
    }

    fn corners(&self) -> Vec<f64> {
        let mut corners = vec![self.delay];
        if let Some(n) = self.cycles
            && self.frequency > 0.0
        {
            corners.push(self.delay + n / self.frequency);
        }
        corners
    }
}

impl Exponential {
    fn value(&self, time: f64) -> f64 {
        let mut v = self.v1;
        if time > self.delay1 {
            v += (self.v2 - self.v1) * (1.0 - (-(time - self.delay1) / self.tau1).exp());
        }
        if time > self.delay2 {
            v += (self.v1 - self.v2) * (1.0 - (-(time - self.delay2) / self.tau2).exp());
        }
        v
    }
}

impl PiecewiseLinear {
    /// Adds `points` after the waveform's last point, while a transient is at `now`:
    /// what is already simulated does not change. The points must be finite, at or
    /// after `now` and after the last point, with times that do not go back; one at
    /// `now` must have the waveform's value there. If the waveform ended before `now`,
    /// its last value is held until `now` (a point is added there), so that it does
    /// not ramp from its end to the first new point through times already simulated.
    pub fn append(&mut self, now: f64, points: &[(f64, f64)]) -> Result<(), String> {
        if let Some(&(t, v)) = points
            .iter()
            .find(|(t, v)| !t.is_finite() || !v.is_finite())
        {
            return Err(format!(
                "the point ({t}, {v}) is not a finite time and value"
            ));
        }
        if let Some(w) = points.windows(2).find(|w| w[1].0 < w[0].0) {
            return Err(format!(
                "the point at {} s is before the one at {} s that it follows",
                w[1].0, w[0].0
            ));
        }
        let Some(&(first_time, _)) = points.first() else {
            return Ok(());
        };
        if first_time < now {
            return Err(format!(
                "the point at {first_time} s is before the run's time ({now} s)"
            ));
        }
        let last = self.points.last().map(|&(t, _)| t);
        if let Some(last) = last
            && first_time < last
        {
            return Err(format!(
                "the point at {first_time} s is before the waveform's last point ({last} s)"
            ));
        }
        // A point at the run's time with another value would be a jump there, in a
        // step already taken.
        let held = self.value(now);
        if let Some(&(_, value)) = points
            .iter()
            .take_while(|&&(t, _)| t == now)
            .find(|&&(_, v)| (v - held).abs() > 1e-12 * (1.0 + held.abs()))
        {
            return Err(format!(
                "a point at the run's time must have the value the waveform has there ({held}), not {value}"
            ));
        }
        if last.is_none_or(|last| last < now) && first_time > now {
            self.points.push((now, held));
        }
        self.points.extend_from_slice(points);
        Ok(())
    }

    fn value(&self, time: f64) -> f64 {
        let points = &self.points;
        let Some(&(first_time, first_value)) = points.first() else {
            return 0.0;
        };
        if time <= first_time {
            return first_value;
        }
        // Index of the first point after `time`.
        let i = points.partition_point(|&(t, _)| t <= time);
        if i >= points.len() {
            return points[points.len() - 1].1;
        }
        let (t0, v0) = points[i - 1];
        let (t1, v1) = points[i];
        v0 + (v1 - v0) * (time - t0) / (t1 - t0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() <= 1e-12 * (1.0 + b.abs()), "{a} != {b}");
    }

    fn pulse() -> Pulse {
        Pulse {
            v1: 0.0,
            v2: 1.0,
            delay: 1e-3,
            rise: 1e-4,
            fall: 2e-4,
            width: 5e-4,
            period: 2e-3,
            cycles: None,
        }
    }

    fn breakpoints(w: &Waveform, until: f64) -> Vec<f64> {
        let mut out = Vec::new();
        let mut t = -1.0;
        while let Some(next) = w.next_breakpoint(t) {
            if next > until {
                break;
            }
            out.push(next);
            t = next;
        }
        out
    }

    #[test]
    fn pulse_values() {
        let w = Waveform::Pulse(pulse());
        close(w.value(0.0), 0.0);
        close(w.value(1e-3), 0.0);
        close(w.value(1.05e-3), 0.5);
        close(w.value(1.1e-3), 1.0);
        close(w.value(1.6e-3), 1.0);
        close(w.value(1.7e-3), 0.5);
        close(w.value(1.9e-3), 0.0);
        // Second cycle.
        close(w.value(3.05e-3), 0.5);
        close(w.value(3.4e-3), 1.0);
    }

    #[test]
    fn pulse_cycles_and_single_pulses() {
        let mut p = pulse();
        p.cycles = Some(2);
        let w = Waveform::Pulse(p.clone());
        close(w.value(3.4e-3), 1.0);
        close(w.value(5.4e-3), 0.0);
        assert_eq!(breakpoints(&w, 1.0).len(), 8);

        // `PULSE(0 1 1m 1u)`: rises and stays up.
        let step = Waveform::Pulse(Pulse {
            fall: 0.0,
            width: f64::INFINITY,
            period: f64::INFINITY,
            cycles: None,
            ..p
        });
        close(step.value(1.0), 1.0);
        assert_eq!(breakpoints(&step, 10.0), vec![1e-3, 1e-3 + 1e-4]);
    }

    #[test]
    fn pulse_breakpoints_hit_every_corner() {
        let w = Waveform::Pulse(pulse());
        let bps = breakpoints(&w, 4e-3);
        let expected = [1e-3, 1.1e-3, 1.6e-3, 1.8e-3, 3e-3, 3.1e-3, 3.6e-3, 3.8e-3];
        assert_eq!(bps.len(), expected.len(), "{bps:?}");
        for (a, b) in bps.iter().zip(expected) {
            close(*a, b);
        }
        // Asking from exactly a corner gives the next one.
        close(w.next_breakpoint(1.1e-3).unwrap(), 1.6e-3);
    }

    #[test]
    fn a_pulse_longer_than_its_period_is_cut_off() {
        // Rise + width + fall = 1.2 ms in a 0.5 ms period: each cycle stops where the
        // next one starts, as in SPICE3.
        let p = Pulse {
            v1: 0.0,
            v2: 1.0,
            delay: 0.0,
            rise: 1e-4,
            fall: 1e-4,
            width: 1e-3,
            period: 5e-4,
            cycles: None,
        };
        assert!(Waveform::Pulse(p.clone()).validate().is_ok());
        let w = Waveform::Pulse(p.clone());
        close(w.value(4e-4), 1.0);
        close(w.value(5.5e-4), 0.5);
        let bps = breakpoints(&w, 1.2e-3);
        let expected = [0.0, 1e-4, 5e-4, 6e-4, 1e-3, 1.1e-3];
        assert_eq!(bps.len(), expected.len(), "{bps:?}");
        for (a, b) in bps.iter().zip(expected) {
            close(*a, b);
        }
        // The last cycle ends with a jump back to v1, which is a corner too.
        let once = Waveform::Pulse(Pulse {
            cycles: Some(1),
            ..p
        });
        close(once.value(6e-4), 0.0);
        assert_eq!(breakpoints(&once, 1.0), vec![0.0, 1e-4, 5e-4]);
    }

    #[test]
    fn zero_rise_time_jumps() {
        let mut p = pulse();
        p.rise = 0.0;
        let w = Waveform::Pulse(p);
        close(w.value(1e-3), 0.0);
        close(w.value(1.000001e-3), 1.0);
    }

    #[test]
    fn sine_with_delay_damping_phase_and_cycles() {
        // SIN(1 2 1k 1m 100 30 2).
        let w = Waveform::Sine(Sine {
            offset: 1.0,
            amplitude: 2.0,
            frequency: 1e3,
            delay: 1e-3,
            damping: 100.0,
            phase: 30.0,
            cycles: Some(2.0),
        });
        close(w.value(0.5e-3), 2.0);
        assert!((w.value(1.250499999999979e-3) - 2.686129654467).abs() < 1e-11);
        assert!((w.value(4.9e-3) - 1.818730753078).abs() < 1e-11);
        assert_eq!(breakpoints(&w, 1.0), vec![1e-3, 3e-3]);
    }

    #[test]
    fn exponential() {
        let w = Waveform::Exponential(Exponential {
            v1: 0.0,
            v2: 1.0,
            delay1: 1e-3,
            tau1: 0.2e-3,
            delay2: 2e-3,
            tau2: 0.5e-3,
        });
        close(w.value(0.5e-3), 0.0);
        assert!((w.value(1.500499999999958e-3) - 9.181199575707e-1).abs() < 1e-12);
        assert!((w.value(3.0005000000001324e-3) - 1.351547290267e-1).abs() < 1e-12);
        assert_eq!(breakpoints(&w, 1.0), vec![1e-3, 2e-3]);
    }

    #[test]
    fn piecewise_linear_holds_its_ends() {
        let w = Waveform::PiecewiseLinear(PiecewiseLinear {
            points: vec![(1e-3, 1.0), (2e-3, 2.0), (3e-3, -1.0), (3e-3, 5.0)],
        });
        close(w.value(0.0), 1.0);
        close(w.value(1.5e-3), 1.5);
        close(w.value(2.5e-3), 0.5);
        close(w.value(3e-3), 5.0);
        close(w.value(9.0), 5.0);
        assert_eq!(breakpoints(&w, 1.0), vec![1e-3, 2e-3, 3e-3]);
    }

    #[test]
    fn source_values_in_dc_and_transient() {
        let w = Waveform::Pulse(Pulse {
            v1: 1.0,
            v2: 5.0,
            ..pulse()
        });
        let only_wave = SourceValue::waveform(w.clone());
        assert_eq!(only_wave.dc_value(), 1.0);
        let both = SourceValue {
            dc: Some(2.0),
            waveform: Some(w),
            ac: None,
        };
        assert_eq!(both.dc_value(), 2.0);
        assert_eq!(both.transient_value(0.0), 1.0);
        assert_eq!(SourceValue::dc(3.0).transient_value(1.0), 3.0);
        // The AC stimulus is separate from both.
        assert_eq!(both.ac_phasor(), Complex64::new(0.0, 0.0));
        let ac = SourceValue::dc(3.0).with_ac(2.0, 90.0);
        assert_eq!(ac.dc_value(), 3.0);
        assert!((ac.ac_phasor() - Complex64::new(0.0, 2.0)).norm() < 1e-15);
        assert_eq!(
            SourceValue::dc(0.0).with_ac(2.0, 0.0).ac_phasor(),
            Complex64::new(2.0, 0.0)
        );
        assert!(
            SourceValue::dc(0.0)
                .with_ac(f64::NAN, 0.0)
                .validate()
                .is_err()
        );
    }

    #[test]
    fn validation_names_the_parameter() {
        let mut p = pulse();
        p.rise = -1.0;
        assert!(
            Waveform::Pulse(p)
                .validate()
                .unwrap_err()
                .contains("rise time")
        );
        let mut p = pulse();
        p.period = 0.0;
        assert!(
            Waveform::Pulse(p)
                .validate()
                .unwrap_err()
                .contains("period")
        );
        let pwl = Waveform::PiecewiseLinear(PiecewiseLinear {
            points: vec![(2.0, 0.0), (1.0, 1.0)],
        });
        assert!(pwl.validate().unwrap_err().contains("must not decrease"));
    }
}
