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

/// The shape of a function generator's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// `offset + amplitude/2 · sin(2πu)` at cycle position `u`.
    Sine,
    /// High from the start of each cycle, low from `duty` on, each edge taking `rise`.
    Square,
    /// Rising from its minimum at the start of each cycle to its maximum at
    /// `symmetry`, then falling.
    Triangle,
}

impl Shape {
    /// The shape's name, in lower case: `sine`, `square` or `triangle`.
    pub fn name(self) -> &'static str {
        match self {
            Shape::Sine => "sine",
            Shape::Square => "square",
            Shape::Triangle => "triangle",
        }
    }
}

/// What a function generator is set to. Every value is kept whatever the shape, as a
/// bench generator keeps its duty cycle while it makes a sine.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSettings {
    /// The waveform.
    pub shape: Shape,
    /// In hertz.
    pub frequency: f64,
    /// Peak to peak, in volts or amperes, as bench generators show it.
    pub amplitude: f64,
    /// The middle of the wave, in volts or amperes.
    pub offset: f64,
    /// Square: the fraction of the period from the start of the rise to the start of
    /// the fall, above 0 and below 1.
    pub duty: f64,
    /// Triangle: the fraction of the period spent rising, from 0 to 1.
    pub symmetry: f64,
    /// Square: the time each edge takes. An edge never takes longer than the high or
    /// the low part of the period: it is cut to the shorter of the two.
    pub rise: f64,
}

/// A sine is held to this many steps a period at least (see [`Waveform::max_step`]):
/// the straight lines between its points then stay within 0.12 % of its amplitude.
pub const SINE_STEPS_PER_PERIOD: f64 = 64.0;

impl FunctionSettings {
    /// Checks every value, returning a message that names the bad one.
    pub fn validate(&self) -> Result<(), String> {
        let f = self.frequency;
        if !(f.is_finite() && f > 0.0) {
            return Err(format!(
                "the generator's frequency must be a positive number, got {f}"
            ));
        }
        if !(self.amplitude.is_finite() && self.amplitude >= 0.0) {
            return Err(format!(
                "the generator's amplitude must be a number not below 0, got {}",
                self.amplitude
            ));
        }
        if !self.offset.is_finite() {
            return Err(format!(
                "the generator's offset must be a finite number, got {}",
                self.offset
            ));
        }
        if !(self.duty > 0.0 && self.duty < 1.0) {
            return Err(format!(
                "the square's duty cycle must be above 0 and below 1, got {}",
                self.duty
            ));
        }
        if !(0.0..=1.0).contains(&self.symmetry) {
            return Err(format!(
                "the triangle's symmetry must be from 0 to 1, got {}",
                self.symmetry
            ));
        }
        if !(self.rise.is_finite() && self.rise >= 0.0) {
            return Err(format!(
                "the square's edge time must be a number not below 0, got {}",
                self.rise
            ));
        }
        Ok(())
    }

    /// The SIN or PULSE these settings stand for, with its cycle starting at `start`.
    fn shaped(&self, start: f64) -> Shaped {
        let period = 1.0 / self.frequency;
        let (low, high) = (
            self.offset - self.amplitude / 2.0,
            self.offset + self.amplitude / 2.0,
        );
        match self.shape {
            Shape::Sine => Shaped::Sine(Sine {
                offset: self.offset,
                amplitude: self.amplitude / 2.0,
                frequency: self.frequency,
                delay: start,
                damping: 0.0,
                phase: 0.0,
                cycles: None,
            }),
            Shape::Square => {
                let high_time = self.duty * period;
                let edge = self.rise.min(high_time).min(period - high_time);
                Shaped::Pulse(Pulse {
                    v1: low,
                    v2: high,
                    delay: start,
                    rise: edge,
                    fall: edge,
                    width: high_time - edge,
                    period,
                    cycles: None,
                })
            }
            Shape::Triangle => Shaped::Pulse(Pulse {
                v1: low,
                v2: high,
                delay: start,
                rise: self.symmetry * period,
                fall: (1.0 - self.symmetry) * period,
                width: 0.0,
                period,
                cycles: None,
            }),
        }
    }
}

impl std::fmt::Display for FunctionSettings {
    /// As a generator's display reads: `square 2 kHz 2 Vpp offset 0 V duty 50 %`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {} {} offset {}",
            self.shape.name(),
            engineering(self.frequency, "Hz"),
            engineering(self.amplitude, "Vpp"),
            engineering(self.offset, "V"),
        )?;
        match self.shape {
            Shape::Sine => Ok(()),
            Shape::Square => write!(f, " duty {} %", percent(self.duty)),
            Shape::Triangle => write!(f, " symmetry {} %", percent(self.symmetry)),
        }
    }
}

/// A fraction as a percentage with up to 4 decimals, trailing zeros dropped.
fn percent(fraction: f64) -> String {
    let text = format!("{:.4}", fraction * 100.0);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A value with an SI prefix and 6 significant digits, `1.23457 kHz` (the rule the
/// `simf` command line prints with).
fn engineering(value: f64, unit: &str) -> String {
    const PREFIXES: [&str; 9] = ["f", "p", "n", "µ", "m", "", "k", "M", "G"];
    if value == 0.0 {
        return format!("0 {unit}");
    }
    if !value.is_finite() {
        return format!("{value} {unit}");
    }
    let mut exponent = ((value.abs().log10() / 3.0).floor() as i32 * 3).clamp(-15, 9);
    loop {
        let scaled = value / 10f64.powi(exponent);
        let integer_digits = (scaled.abs().log10().floor() as i32 + 1).max(1);
        let decimals = (6 - integer_digits).max(0) as usize;
        let text = format!("{scaled:.decimals$}");
        // Rounding can carry into a new group of three (999.9999 -> 1000.00).
        if text
            .trim_start_matches('-')
            .split('.')
            .next()
            .is_some_and(|i| i.len() > 3)
            && exponent < 9
        {
            exponent += 3;
            continue;
        }
        let text = if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.')
        } else {
            &text
        };
        let prefix = PREFIXES[((exponent + 15) / 3) as usize];
        return format!("{text} {prefix}{unit}");
    }
}

/// The SIN or PULSE a stretch of a [`Function`] computes its values with.
#[derive(Debug, Clone, PartialEq)]
enum Shaped {
    Sine(Sine),
    Pulse(Pulse),
}

/// A stretch of a [`Function`]: its settings from `start` on.
#[derive(Debug, Clone, PartialEq)]
struct Stretch {
    /// When the settings took effect: they apply after this time.
    start: f64,
    /// The cycle position reached at `start`, from 0 to 1.
    phase: f64,
    settings: FunctionSettings,
    /// What the settings stand for, with its cycle starting `phase` periods before
    /// `start`, so the cycle goes on from where it was.
    shaped: Shaped,
}

impl Stretch {
    fn new(start: f64, phase: f64, settings: FunctionSettings) -> Self {
        let shaped = settings.shaped(start - phase / settings.frequency);
        Self {
            start,
            phase,
            settings,
            shaped,
        }
    }

    /// The cycle position at `time`, from 0 to 1.
    fn phase_at(&self, time: f64) -> f64 {
        let cycles = self.phase + self.settings.frequency * (time - self.start);
        cycles - cycles.floor()
    }
}

/// A function generator's output: a sine, square or triangle that can be retuned while
/// a transient runs (see [`Function::retune`]), with its phase going on across each
/// change, as a real generator's does.
///
/// A square and a triangle are the PULSE they stand for, and a sine the SIN, so their
/// values are exactly those of SPICE's sources.
#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    /// Never empty: the first starts at t = 0 with phase 0, each later one at a change.
    stretches: Vec<Stretch>,
}

impl Function {
    /// A generator set to `settings` from t = 0, starting its cycle there.
    pub fn new(settings: FunctionSettings) -> Self {
        Self {
            stretches: vec![Stretch::new(0.0, 0.0, settings)],
        }
    }

    /// The settings in force since the last change.
    pub fn settings(&self) -> &FunctionSettings {
        &self.last().settings
    }

    fn last(&self) -> &Stretch {
        self.stretches.last().expect("a function has a stretch")
    }

    /// The stretch whose settings give the value at `time`: each applies after its
    /// start, up to and including the next one's.
    fn at(&self, time: f64) -> &Stretch {
        let i = self.stretches.partition_point(|s| s.start < time);
        &self.stretches[i.saturating_sub(1)]
    }

    /// The cycle position at `time`, from 0 to 1.
    pub fn phase_at(&self, time: f64) -> f64 {
        self.at(time).phase_at(time)
    }

    /// Sets the generator to `settings` after `now` (a transient's time): what is
    /// already simulated does not change, and the cycle goes on from the position it
    /// reached at `now`, so a new frequency or shape keeps the phase, and a new
    /// amplitude or offset jumps just after `now`. A second change at the same time
    /// replaces the first. Returns whether anything changed: settings equal to those
    /// in force change nothing.
    pub fn retune(&mut self, now: f64, settings: &FunctionSettings) -> Result<bool, String> {
        if !now.is_finite() {
            return Err(format!("the run's time must be a finite number, got {now}"));
        }
        let last = self.last();
        if now < last.start {
            return Err(format!(
                "the run's time ({now} s) is before the generator's last change ({} s)",
                last.start
            ));
        }
        settings.validate()?;
        if *settings == last.settings {
            return Ok(false);
        }
        let stretch = if now == last.start {
            let phase = last.phase;
            self.stretches.pop();
            Stretch::new(now, phase, settings.clone())
        } else {
            Stretch::new(now, last.phase_at(now), settings.clone())
        };
        self.stretches.push(stretch);
        Ok(true)
    }

    fn value(&self, time: f64) -> f64 {
        match &self.at(time).shaped {
            Shaped::Sine(s) => s.value(time),
            Shaped::Pulse(p) => p.value(time),
        }
    }

    /// The first corner after `time`: a square's or a triangle's, or a change.
    fn next_breakpoint(&self, time: f64) -> Option<f64> {
        let i = self
            .stretches
            .partition_point(|s| s.start <= time)
            .saturating_sub(1);
        let change = self.stretches.get(i + 1).map(|s| s.start);
        let corner = match &self.stretches[i].shaped {
            Shaped::Sine(_) => None,
            Shaped::Pulse(p) => p.next_breakpoint(time),
        };
        match (corner, change) {
            (Some(c), Some(s)) => Some(c.min(s)),
            (c, s) => c.or(s),
        }
    }

    /// A sine's largest step: a [`SINE_STEPS_PER_PERIOD`]th of the period in force
    /// at the end.
    fn max_step(&self) -> Option<f64> {
        let settings = self.settings();
        (settings.shape == Shape::Sine).then_some(1.0 / settings.frequency / SINE_STEPS_PER_PERIOD)
    }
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
    /// A function generator's output, which can be retuned during a run.
    Function(Function),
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

    /// Sets the source's function generator to `settings` after `now` (see
    /// [`Function::retune`]). Returns whether anything changed. Any other waveform, or
    /// none, is an error.
    pub fn retune(&mut self, now: f64, settings: &FunctionSettings) -> Result<bool, String> {
        match &mut self.waveform {
            Some(Waveform::Function(f)) => f.retune(now, settings),
            _ => Err("it is not a function generator's source".into()),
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
            Waveform::Function(f) => f.value(time),
        }
    }

    /// The largest step a transient may take while this waveform drives a source: a
    /// [`Function`] sine's (see [`SINE_STEPS_PER_PERIOD`]), which has no corners to
    /// stop at. `None` for every other waveform.
    pub fn max_step(&self) -> Option<f64> {
        match self {
            Waveform::Function(f) => f.max_step(),
            _ => None,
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
            Waveform::Function(f) => f.next_breakpoint(time),
        }
    }

    /// Until when, from `time` on, the waveform keeps the value it has at `time`: until its
    /// next corner, infinity if it has none, and `time` itself where it moves or jumps.
    pub fn constant_until(&self, time: f64) -> f64 {
        let piecewise_linear = match self {
            Waveform::Pulse(_) | Waveform::PiecewiseLinear(_) => true,
            Waveform::Sine(_) | Waveform::Exponential(_) => false,
            Waveform::Function(f) => matches!(f.at(time).shaped, Shaped::Pulse(_)),
        };
        if !piecewise_linear {
            return time;
        }
        // Between two corners it is a line: flat if its points are at one level.
        let corner = self.next_breakpoint(time);
        let ahead = corner.map_or(1.0, |corner| corner - time);
        let now = self.value(time);
        if [0.25, 0.75]
            .iter()
            .all(|part| self.value(time + part * ahead) == now)
        {
            corner.unwrap_or(f64::INFINITY)
        } else {
            time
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
            Waveform::Function(f) => f.stretches.iter().try_for_each(|s| s.settings.validate()),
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

    fn settings(shape: Shape) -> FunctionSettings {
        FunctionSettings {
            shape,
            frequency: 1e3,
            amplitude: 2.0,
            offset: 0.5,
            duty: 0.5,
            symmetry: 0.5,
            rise: 10e-9,
        }
    }

    fn function(settings: FunctionSettings) -> Waveform {
        Waveform::Function(Function::new(settings))
    }

    /// 10,000 times over 5.3 periods of 1 kHz, none at t = 0.
    fn grid() -> impl Iterator<Item = f64> {
        (1..=10_000).map(|k| k as f64 * 5.3e-3 / 10_000.0)
    }

    #[test]
    fn a_function_sine_is_the_sin_it_stands_for() {
        let mut s = settings(Shape::Sine);
        for (frequency, amplitude, offset) in [(1e3, 2.0, 0.5), (37.5, 0.3, -2.0), (1e6, 20.0, 0.0)]
        {
            s.frequency = frequency;
            s.amplitude = amplitude;
            s.offset = offset;
            let sin = Waveform::Sine(Sine {
                offset,
                amplitude: amplitude / 2.0,
                frequency,
                delay: 0.0,
                damping: 0.0,
                phase: 0.0,
                cycles: None,
            });
            let ours = function(s.clone());
            for t in std::iter::once(0.0).chain(grid()) {
                assert_eq!(ours.value(t), sin.value(t), "sine at {t}");
            }
            assert_eq!(breakpoints(&ours, 1.0), Vec::<f64>::new());
        }
    }

    #[test]
    fn a_function_square_is_the_pulse_it_stands_for() {
        for (duty, rise) in [(0.5, 10e-9), (0.25, 0.0), (0.9, 20e-6), (0.01, 1e-6)] {
            let mut s = settings(Shape::Square);
            s.duty = duty;
            s.rise = rise;
            let period = 1.0 / s.frequency;
            let pulse = Waveform::Pulse(Pulse {
                v1: -0.5,
                v2: 1.5,
                delay: 0.0,
                rise,
                fall: rise,
                width: duty * period - rise,
                period,
                cycles: None,
            });
            let ours = function(s);
            for t in std::iter::once(0.0).chain(grid()) {
                assert_eq!(
                    ours.value(t),
                    pulse.value(t),
                    "duty {duty} rise {rise} at {t}"
                );
            }
            assert_eq!(breakpoints(&ours, 5.3e-3), breakpoints(&pulse, 5.3e-3));
        }
    }

    #[test]
    fn a_function_triangle_is_the_pulse_it_stands_for() {
        for symmetry in [0.5, 1.0, 0.0, 0.3] {
            let mut s = settings(Shape::Triangle);
            s.symmetry = symmetry;
            let period = 1.0 / s.frequency;
            let pulse = Waveform::Pulse(Pulse {
                v1: -0.5,
                v2: 1.5,
                delay: 0.0,
                rise: symmetry * period,
                fall: (1.0 - symmetry) * period,
                width: 0.0,
                period,
                cycles: None,
            });
            let ours = function(s);
            for t in std::iter::once(0.0).chain(grid()) {
                assert_eq!(ours.value(t), pulse.value(t), "symmetry {symmetry} at {t}");
            }
            assert_eq!(breakpoints(&ours, 5.3e-3), breakpoints(&pulse, 5.3e-3));
        }
    }

    #[test]
    fn a_squares_edges_are_never_longer_than_its_high_or_low_time() {
        // 10 % duty at 1 MHz: 100 ns high, so a 1 µs edge is cut to 100 ns.
        let mut s = settings(Shape::Square);
        s.frequency = 1e6;
        s.duty = 0.1;
        s.rise = 1e-6;
        let w = function(s);
        close(w.value(50e-9), 0.5);
        close(w.value(100e-9), 1.5);
        close(w.value(150e-9), 0.5);
        close(w.value(200e-9), -0.5);
        close(w.value(1.05e-6), 0.5);
    }

    #[test]
    fn a_frequency_change_keeps_the_value_and_the_cycle_goes_on() {
        let s = settings(Shape::Sine);
        let mut f = Function::new(s.clone());
        // At its first peak, a quarter of a 1 ms period.
        let now = 0.25e-3;
        let before = f.value(now);
        close(before, 1.5);
        f.retune(
            now,
            &FunctionSettings {
                frequency: 2e3,
                ..s.clone()
            },
        )
        .unwrap();
        // The point at `now` keeps its value; just after it the wave is still at its
        // peak, and goes on at 2 kHz from a quarter of its cycle.
        assert_eq!(f.value(now), before);
        assert!((f.value(now + 1e-9) - 1.5).abs() < 1e-6);
        close(f.phase_at(now), 0.25);
        close(f.value(now + 0.125e-3), 0.5);
        close(f.value(now + 0.25e-3), -0.5);
        close(f.value(now + 0.5e-3), 1.5);
        // The past is as it was.
        let untouched = Function::new(s);
        for k in 0..=100 {
            let t = now * k as f64 / 100.0;
            assert_eq!(f.value(t), untouched.value(t));
        }
        // A square keeps its place in the cycle too: high a quarter in, so it falls
        // at half its new period's cycle, a quarter of 0.5 ms later.
        let mut sq = settings(Shape::Square);
        sq.rise = 0.0;
        let mut f = Function::new(sq.clone());
        f.retune(
            now,
            &FunctionSettings {
                frequency: 2e3,
                ..sq
            },
        )
        .unwrap();
        close(f.next_breakpoint(now).unwrap(), now + 0.125e-3);
        close(f.value(now + 0.1e-3), 1.5);
        close(f.value(now + 0.2e-3), -0.5);
        // Asked from before it, the change is the next corner when it comes before
        // the old square's fall at 0.5 ms; a corner before a change comes first.
        close(f.next_breakpoint(0.1e-3).unwrap(), now);
        let mut later = Function::new(sq.clone());
        later
            .retune(
                0.75e-3,
                &FunctionSettings {
                    frequency: 2e3,
                    ..sq.clone()
                },
            )
            .unwrap();
        close(later.next_breakpoint(0.1e-3).unwrap(), 0.5e-3);
    }

    #[test]
    fn an_amplitude_change_jumps_just_after_the_runs_time() {
        let s = settings(Shape::Sine);
        let mut f = Function::new(s.clone());
        let now = 0.25e-3;
        f.retune(
            now,
            &FunctionSettings {
                amplitude: 4.0,
                offset: 1.0,
                ..s
            },
        )
        .unwrap();
        close(f.value(now), 1.5);
        assert!((f.value(now + 1e-12) - 3.0).abs() < 1e-6);
        // The change is a corner; asking from it gives the next one (none: a sine).
        assert_eq!(breakpoints(&Waveform::Function(f.clone()), 1.0), vec![now]);
        assert_eq!(f.next_breakpoint(now), None);
    }

    #[test]
    fn changes_at_one_time_replace_each_other_and_cannot_go_back() {
        let s = settings(Shape::Sine);
        let mut f = Function::new(s.clone());
        let now = 0.1e-3;
        assert!(
            f.retune(
                now,
                &FunctionSettings {
                    frequency: 2e3,
                    ..s.clone()
                }
            )
            .unwrap()
        );
        assert!(
            f.retune(
                now,
                &FunctionSettings {
                    frequency: 3e3,
                    ..s.clone()
                }
            )
            .unwrap()
        );
        assert_eq!(f.settings().frequency, 3e3);
        close(f.phase_at(now), 0.1);
        let once = {
            let mut g = Function::new(s.clone());
            g.retune(
                now,
                &FunctionSettings {
                    frequency: 3e3,
                    ..s.clone()
                },
            )
            .unwrap();
            g
        };
        assert_eq!(f, once);
        // The settings it already has change nothing.
        assert!(
            !f.retune(
                0.2e-3,
                &FunctionSettings {
                    frequency: 3e3,
                    ..s.clone()
                }
            )
            .unwrap()
        );
        assert_eq!(f, once);
        let back = f.retune(0.05e-3, &s).unwrap_err();
        assert!(back.contains("before"), "{back}");
        let bad = f
            .retune(
                0.2e-3,
                &FunctionSettings {
                    frequency: 0.0,
                    ..s.clone()
                },
            )
            .unwrap_err();
        assert!(bad.contains("frequency"), "{bad}");
        assert!(f.retune(f64::NAN, &s).unwrap_err().contains("time"));
        assert_eq!(f, once);
    }

    #[test]
    fn only_a_sine_limits_the_step() {
        let s = settings(Shape::Sine);
        assert_eq!(function(s.clone()).max_step(), Some(1e-3 / 64.0));
        assert_eq!(function(settings(Shape::Square)).max_step(), None);
        assert_eq!(function(settings(Shape::Triangle)).max_step(), None);
        assert_eq!(Waveform::Pulse(pulse()).max_step(), None);
        // The limit is the one of the settings in force at the end.
        let mut f = Function::new(s.clone());
        f.retune(
            1e-3,
            &FunctionSettings {
                frequency: 10e3,
                ..s.clone()
            },
        )
        .unwrap();
        assert_eq!(Waveform::Function(f.clone()).max_step(), Some(1e-4 / 64.0));
        f.retune(
            2e-3,
            &FunctionSettings {
                shape: Shape::Square,
                ..s
            },
        )
        .unwrap();
        assert_eq!(Waveform::Function(f).max_step(), None);
    }

    #[test]
    fn function_settings_read_as_a_generators_display() {
        let mut s = settings(Shape::Square);
        s.frequency = 2e3;
        s.offset = 0.0;
        assert_eq!(s.to_string(), "square 2 kHz 2 Vpp offset 0 V duty 50 %");
        s.shape = Shape::Triangle;
        s.symmetry = 1.0;
        s.amplitude = 0.25;
        s.frequency = 1234.5678;
        assert_eq!(
            s.to_string(),
            "triangle 1.23457 kHz 250 mVpp offset 0 V symmetry 100 %"
        );
        s.shape = Shape::Sine;
        s.frequency = 0.001;
        s.offset = -1.5;
        assert_eq!(s.to_string(), "sine 1 mHz 250 mVpp offset -1.5 V");
    }

    #[test]
    fn function_settings_are_checked() {
        let ok = settings(Shape::Square);
        assert!(function(ok.clone()).validate().is_ok());
        for (bad, word) in [
            (
                FunctionSettings {
                    frequency: 0.0,
                    ..ok.clone()
                },
                "frequency",
            ),
            (
                FunctionSettings {
                    frequency: f64::INFINITY,
                    ..ok.clone()
                },
                "frequency",
            ),
            (
                FunctionSettings {
                    amplitude: -1.0,
                    ..ok.clone()
                },
                "amplitude",
            ),
            (
                FunctionSettings {
                    offset: f64::NAN,
                    ..ok.clone()
                },
                "offset",
            ),
            (
                FunctionSettings {
                    duty: 0.0,
                    ..ok.clone()
                },
                "duty",
            ),
            (
                FunctionSettings {
                    duty: 1.0,
                    ..ok.clone()
                },
                "duty",
            ),
            (
                FunctionSettings {
                    symmetry: 1.5,
                    ..ok.clone()
                },
                "symmetry",
            ),
            (
                FunctionSettings {
                    rise: -1e-9,
                    ..ok.clone()
                },
                "edge",
            ),
        ] {
            let message = function(bad).validate().unwrap_err();
            assert!(message.contains(word), "{message} lacks {word}");
        }
    }

    #[test]
    fn a_source_value_retunes_only_a_function() {
        let s = settings(Shape::Sine);
        let mut value = SourceValue::waveform(function(s.clone()));
        assert!(
            value
                .retune(
                    1e-3,
                    &FunctionSettings {
                        frequency: 5e3,
                        ..s.clone()
                    }
                )
                .unwrap()
        );
        let mut pwl = SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
            points: vec![(0.0, 1.0)],
        }));
        assert!(
            pwl.retune(1e-3, &s)
                .unwrap_err()
                .contains("function generator")
        );
        assert!(SourceValue::dc(1.0).retune(1e-3, &s).is_err());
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

    #[test]
    fn a_waveform_is_constant_between_its_corners_or_not() {
        let check = |w: &Waveform, cases: &[(f64, f64)]| {
            for &(time, until) in cases {
                assert_eq!(w.constant_until(time), until, "at {time}: {w:?}");
            }
        };
        // Flat to 1, up to 2, flat to 3, a jump there, then flat for ever.
        let pwl = Waveform::PiecewiseLinear(PiecewiseLinear {
            points: vec![(1.0, 0.0), (2.0, 5.0), (3.0, 5.0), (3.0, 2.0)],
        });
        let forever = f64::INFINITY;
        check(
            &pwl,
            &[
                (0.0, 1.0),
                (1.0, 1.0),
                (1.5, 1.5),
                (2.0, 3.0),
                (4.0, forever),
            ],
        );
        // Without a rise time it still has its old value at the edge, and the new one after.
        let square = Waveform::Pulse(Pulse {
            delay: 1.0,
            rise: 0.0,
            fall: 0.0,
            width: 1.0,
            period: 4.0,
            ..pulse()
        });
        assert_eq!((square.value(1.0), square.value(1.5)), (0.0, 1.0));
        check(&square, &[(0.0, 1.0), (1.0, 1.0), (1.5, 2.0), (3.0, 5.0)]);
        // Never where it only happens to turn.
        let sine = Waveform::Sine(Sine {
            offset: 0.0,
            amplitude: 1.0,
            frequency: 1.0,
            delay: 0.0,
            damping: 0.0,
            phase: 0.0,
            cycles: None,
        });
        check(&sine, &[(0.0, 0.0), (0.25, 0.25)]);
    }
}
