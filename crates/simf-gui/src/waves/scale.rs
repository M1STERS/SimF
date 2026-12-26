//! Axes: where values go on the screen (linear or logarithmic), where ticks go, how
//! numbers are written, and how AC phasors become dB and degrees.

/// The SI prefixes used for numbers, by power of ten.
const PREFIXES: [(i32, &str); 9] = [
    (-15, "f"),
    (-12, "p"),
    (-9, "n"),
    (-6, "µ"),
    (-3, "m"),
    (0, ""),
    (3, "k"),
    (6, "M"),
    (9, "G"),
];

fn prefix(exponent: i32) -> &'static str {
    PREFIXES
        .iter()
        .find(|(e, _)| *e == exponent)
        .map_or("", |(_, p)| p)
}

/// The power of ten (a multiple of 3, from −15 to 9) whose prefix suits `value`.
fn group(value: f64) -> i32 {
    if value == 0.0 || !value.is_finite() {
        return 0;
    }
    ((value.abs().log10() / 3.0).floor() as i32 * 3).clamp(-15, 9)
}

/// A value with an SI prefix and 6 significant digits, `3.33333 mA`, the rule the
/// `simf` command line prints with (there `u` stands for µ).
pub fn engineering(value: f64, unit: &str) -> String {
    if value == 0.0 {
        return format!("0 {unit}").trim_end().to_string();
    }
    if !value.is_finite() {
        return format!("{value} {unit}").trim_end().to_string();
    }
    let mut exponent = group(value);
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
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text
        };
        return format!("{text} {}{unit}", prefix(exponent))
            .trim_end()
            .to_string();
    }
}

/// The tick step for `span` with about `count` ticks: 1, 2 or 5 times a power of ten, the one nearest to `span / count`.
pub fn nice_step(span: f64, count: usize) -> f64 {
    let raw = span.abs() / count.max(1) as f64;
    if raw == 0.0 || !raw.is_finite() {
        return 1.0;
    }
    let power = 10f64.powf(raw.log10().floor());
    let mantissa = raw / power;
    let nice = if mantissa < 1.5 {
        1.0
    } else if mantissa < 3.5 {
        2.0
    } else if mantissa < 7.5 {
        5.0
    } else {
        10.0
    };
    nice * power
}

/// The ticks of a linear axis from `lo` to `hi`: whole multiples of a 1-2-5 step, about
/// `count` of them, and the step.
pub fn linear_ticks(lo: f64, hi: f64, count: usize) -> (Vec<f64>, f64) {
    let (lo, hi) = (lo.min(hi), lo.max(hi));
    let step = nice_step(hi - lo, count);
    let first = (lo / step - 1e-9).ceil() as i64;
    let last = (hi / step + 1e-9).floor() as i64;
    let ticks = (first..=last.min(first + 1000))
        .map(|k| {
            let v = k as f64 * step;
            // −0 and the dust of k·step near zero write as 0.
            if v.abs() < step * 1e-9 { 0.0 } else { v }
        })
        .collect();
    (ticks, step)
}

/// How a right axis (linear) lies on the grid lines of the left one (linear too): both then
/// share the lines, each with its own round values at them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shared {
    /// The left axis's step between its lines.
    step: f64,
    /// The right axis's.
    own: f64,
    /// The right axis's value at the left one's 0, in its own steps.
    offset: f64,
}

impl Shared {
    /// The most room taken for the values, as so many times what they need.
    const MOST: f64 = 2.0;

    /// The one that holds the values from `lo` to `hi` best on the lines of `left`, `step`
    /// apart. None when they would be squashed: the lines are too few, or in the wrong
    /// places.
    pub fn new(lo: f64, hi: f64, left: &Scale, step: f64) -> Option<Self> {
        // The left axis in steps: where it starts, and how many it shows.
        let start = left.lo / step;
        let steps = (left.hi - left.lo) / step;
        let raw = (hi - lo) / steps;
        if !(raw > 0.0 && raw.is_finite() && start.is_finite()) {
            return None;
        }
        let power = 10f64.powf(raw.log10().floor());
        // The first round step with which the values fit.
        let rounds = [
            1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 15.0, 20.0,
        ];
        rounds.into_iter().find_map(|m| {
            let own = m * power;
            // Its ends lie `start` steps from a round value; whole steps move them. The
            // room left is the same above and below, as nearly as they allow.
            let highest = (lo / own - start + 1e-9).floor();
            let lowest = (hi / own - start - steps - 1e-9).ceil();
            let offset = ((highest + lowest) / 2.0).round();
            let shared = Self { step, own, offset };
            (lowest <= highest && shared.holds(lo, hi, left)).then_some(shared)
        })
    }

    /// This one while the values from `lo` to `hi` still lie well on the lines of `left`,
    /// `step` apart, so that a steady trace stays where it is as the other axis moves;
    /// else the best one.
    pub fn kept_or_new(
        old: Option<Self>,
        lo: f64,
        hi: f64,
        left: &Scale,
        step: f64,
    ) -> Option<Self> {
        old.filter(|s| step >= s.step * (1.0 - 1e-9) && s.holds(lo, hi, left))
            .or_else(|| Self::new(lo, hi, left, step))
    }

    /// The right axis's ends beside `left`.
    pub fn ends(&self, left: &Scale) -> (f64, f64) {
        let at = |v: f64| self.own * (v / self.step + self.offset);
        (at(left.lo), at(left.hi))
    }

    /// Whether the values from `lo` to `hi` are shown beside `left`, and not squashed.
    fn holds(&self, lo: f64, hi: f64, left: &Scale) -> bool {
        let (from, to) = self.ends(left);
        let slack = 1e-9 * (hi - lo);
        from <= lo + slack && to >= hi - slack && to - from <= Self::MOST * (hi - lo) + slack
    }
}

/// A tick of a logarithmic axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogTick {
    /// Where.
    pub value: f64,
    /// A power of ten (labelled); otherwise 2…9 times one (a line only).
    pub major: bool,
}

/// The ticks of a logarithmic axis from `lo` to `hi` (both above 0): the powers of ten,
/// and 2…9 times them while the axis spans at most 6 decades. Empty when the axis
/// holds fewer than two powers of ten: label it as a linear axis then.
pub fn log_ticks(lo: f64, hi: f64) -> Vec<LogTick> {
    let (lo, hi) = (lo.min(hi), lo.max(hi));
    if !(lo > 0.0 && hi.is_finite()) {
        return Vec::new();
    }
    let first = (lo.log10() - 1e-9).ceil() as i32;
    let last = (hi.log10() + 1e-9).floor() as i32;
    if last - first < 1 {
        return Vec::new();
    }
    let minors = last - first <= 6;
    let mut ticks = Vec::new();
    for e in (first - 1)..=last.min(first + 300) {
        let power = 10f64.powi(e);
        if e >= first {
            ticks.push(LogTick {
                value: power,
                major: true,
            });
        }
        if minors {
            for m in 2..=9 {
                let v = m as f64 * power;
                if v >= lo && v <= hi {
                    ticks.push(LogTick {
                        value: v,
                        major: false,
                    });
                }
            }
        }
    }
    ticks.sort_by(|a, b| a.value.total_cmp(&b.value));
    ticks
}

/// The label of a linear tick at `value`, `step` apart from the next, on an axis whose
/// largest value in size is `largest`: one prefix for the whole axis, and as many
/// decimals as the step needs (`1.5 ms`, `200 mV`).
pub fn tick_label(value: f64, step: f64, largest: f64, unit: &str) -> String {
    let exponent = group(largest);
    let scale = 10f64.powi(exponent);
    let scaled_step = step / scale;
    let scaled = value / scale;
    let decimals = if scaled_step > 0.0 && scaled_step.is_finite() {
        let least = (-scaled_step.log10() - 1e-9).ceil().max(0.0) as usize;
        // More when the step or the value is not whole at those (2.5, 15.75); one more
        // when it never is.
        let whole = |v: f64, d: usize| {
            let v = v * 10f64.powi(d as i32);
            (v - v.round()).abs() < 1e-6 * (scaled_step * 10f64.powi(d as i32)).max(1.0)
        };
        (least..least + 3)
            .find(|&d| whole(scaled_step, d) && whole(scaled, d))
            .unwrap_or(least + 1)
    } else {
        0
    };
    let text = format!("{scaled:.decimals$}");
    // No "-0.0".
    let text = if text
        .trim_start_matches('-')
        .chars()
        .all(|c| c == '0' || c == '.')
    {
        text.trim_start_matches('-').to_string()
    } else {
        text
    };
    if unit == "°" {
        return format!("{text}°");
    }
    format!("{text} {}{unit}", prefix(exponent))
        .trim_end()
        .to_string()
}

/// The magnitude of a phasor in dB (20·log10|z|): −∞ for 0.
pub fn decibels(re: f64, im: f64) -> f64 {
    20.0 * re.hypot(im).log10()
}

/// The phase of a phasor in degrees, in (−180°, 180°].
pub fn degrees(re: f64, im: f64) -> f64 {
    let d = im.atan2(re).to_degrees();
    if d <= -180.0 { d + 360.0 } else { d }
}

/// An axis: the values shown from one end to the other, on a linear or logarithmic
/// scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    /// The value at the start (left or bottom).
    pub lo: f64,
    /// The value at the end (right or top).
    pub hi: f64,
    /// Logarithmic: equal ratios take equal room. Needs `lo > 0`.
    pub log: bool,
}

impl Scale {
    /// A linear axis.
    pub fn linear(lo: f64, hi: f64) -> Self {
        Self { lo, hi, log: false }
    }

    fn forward(&self, v: f64) -> f64 {
        if self.log { v.log10() } else { v }
    }

    fn back(&self, u: f64) -> f64 {
        if self.log { 10f64.powf(u) } else { u }
    }

    /// Where `v` lies, as a fraction from `lo` (0) to `hi` (1).
    pub fn fraction(&self, v: f64) -> f64 {
        let (a, b) = (self.forward(self.lo), self.forward(self.hi));
        (self.forward(v) - a) / (b - a)
    }

    /// The value at a fraction from `lo` (0) to `hi` (1).
    pub fn value(&self, fraction: f64) -> f64 {
        let (a, b) = (self.forward(self.lo), self.forward(self.hi));
        self.back(a + fraction * (b - a))
    }

    /// Zooms in by `factor` (above 1: closer) keeping the value at `fraction` in place.
    pub fn zoom(&mut self, fraction: f64, factor: f64) {
        let (a, b) = (self.forward(self.lo), self.forward(self.hi));
        let pivot = a + fraction * (b - a);
        let (na, nb) = (pivot + (a - pivot) / factor, pivot + (b - pivot) / factor);
        // Not so far that the two ends become one number.
        if (nb - na).abs() > 1e-12 * na.abs().max(nb.abs()).max(1e-300) {
            self.lo = self.back(na);
            self.hi = self.back(nb);
        }
    }

    /// Moves the view by `fraction` of its width (positive: towards larger values).
    pub fn pan(&mut self, fraction: f64) {
        let (a, b) = (self.forward(self.lo), self.forward(self.hi));
        let d = fraction * (b - a);
        self.lo = self.back(a + d);
        self.hi = self.back(b + d);
    }

    /// Whether this axis can show the values from `lo` to `hi`: a logarithmic one only
    /// values above 0.
    pub fn can_be_log(lo: f64, hi: f64) -> bool {
        lo > 0.0 && hi > 0.0 && lo.is_finite() && hi.is_finite()
    }
}

/// Values that differ by less than this part of the largest in view are drawn as a flat
/// line: rounding would otherwise fill the plot with a shape that means nothing.
const FLAT: f64 = 1e-7;
/// The same, of the largest value outside the view too. Smaller, as a signal can be small
/// for real after it was large: a sleeping chip's current.
const FLAT_OF_ALL: f64 = 1e-9;

/// The range to show for values from `lo` to `hi`: a margin of 5 % on each side, and a
/// flat line (see `FLAT`) given a height (±1 around 0, ±5 % of its size otherwise). On a
/// logarithmic axis the margin is a ratio.
///
/// `size`, for signals, is their largest value outside the range too: a square wave's low
/// part is flat although its rounding, some femtovolts, is all there is in view. `None`,
/// for the x axis: only equal ends are flat (10 µs of a run, 20 s after its start, are
/// not).
pub fn padded(lo: f64, hi: f64, log: bool, size: Option<f64>) -> (f64, f64) {
    if !(lo.is_finite() && hi.is_finite()) {
        return (0.0, 1.0);
    }
    if log && lo > 0.0 {
        let (a, b) = (lo.log10(), hi.log10());
        let m = ((b - a) * 0.05).max(0.05);
        return (10f64.powf(a - m), 10f64.powf(b + m));
    }
    let here = lo.abs().max(hi.abs());
    let all = size.unwrap_or(0.0).max(here);
    let flat = match size {
        Some(_) => (FLAT * here).max(FLAT_OF_ALL * all),
        None => f64::EPSILON * here,
    };
    if hi - lo <= flat {
        let half = if all == 0.0 { 1.0 } else { all * 0.05 };
        return (lo - half, hi + half);
    }
    let m = (hi - lo) * 0.05;
    (lo - m, hi + m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engineering_follows_the_command_lines_rule() {
        // The cases of simf-cli's own test, with µ for u.
        assert_eq!(engineering(0.0, "V"), "0 V");
        assert_eq!(engineering(10.0, "V"), "10 V");
        assert_eq!(engineering(20.0 / 3.0, "V"), "6.66667 V");
        assert_eq!(engineering(-10.0 / 3e3, "A"), "-3.33333 mA");
        assert_eq!(engineering(4.7e-6, "A"), "4.7 µA");
        assert_eq!(engineering(1.5e6, "V"), "1.5 MV");
        assert_eq!(engineering(0.9999999, "V"), "1 V");
        assert_eq!(engineering(999.9999, "V"), "1 kV");
        assert_eq!(engineering(1e-20, "A"), "0.00001 fA");
        assert_eq!(engineering(f64::NAN, "V"), "NaN V");
    }

    #[test]
    fn a_second_axis_has_round_values_on_the_lines_of_the_first() {
        let (mut shared, mut all) = (0, 0);
        for (left_lo, left_hi) in [(-60.0, 3.0), (-0.25, 1.05), (0.0, 5.0), (1.0, 2.0)] {
            let left = Scale::linear(left_lo, left_hi);
            for count in [2, 4, 6, 12] {
                let step = nice_step(left.hi - left.lo, count);
                for (lo, hi) in [(-94.5, 4.5), (-1.1e-3, 1.1e-3), (4.9, 5.1), (-3.0, 700.0)] {
                    all += 1;
                    let Some(s) = Shared::new(lo, hi, &left, step) else {
                        continue;
                    };
                    shared += 1;
                    let (a, b) = s.ends(&left);
                    assert!(a <= lo + 1e-9 * (hi - lo), "{a} {lo}");
                    assert!(b >= hi - 1e-9 * (hi - lo), "{b} {hi}");
                    assert!(b - a <= 2.001 * (hi - lo), "{a} {b}");
                    // On every line of the left axis: a whole number of steps of two digits.
                    let own = Scale::linear(a, b);
                    let pitch = (b - a) * step / (left.hi - left.lo);
                    let two = pitch / 10f64.powf(pitch.log10().floor() - 1.0);
                    assert!((two - two.round()).abs() < 1e-6, "{pitch}");
                    for tick in linear_ticks(left.lo, left.hi, count).0 {
                        let v = own.value(left.fraction(tick)) / pitch;
                        assert!((v - v.round()).abs() < 1e-6, "{v}");
                    }
                }
            }
        }
        // With more than a few lines there is nearly always a place.
        assert!(4 * shared >= 3 * all, "{shared} of {all}");
        // Nothing to share with.
        assert_eq!(Shared::new(0.0, 1.0, &Scale::linear(2.0, 2.0), 1.0), None);
    }

    /// The left axis grows from 1 to 2 with its lines 0.5 apart; what the right one holds
    /// does not change.
    #[test]
    fn a_steady_second_axis_moves_only_when_it_must() {
        let places = |keep: bool| {
            let mut last: Option<(Shared, f64)> = None;
            let mut jumps = 0;
            for k in 0..=100 {
                let left = Scale::linear(-0.05, 1.0 + f64::from(k) / 100.0);
                let old = last.filter(|_| keep).map(|l| l.0);
                let s = Shared::kept_or_new(old, -0.25, 5.25, &left, 0.5).unwrap();
                let (a, b) = s.ends(&left);
                assert!(a <= -0.25 + 1e-6 && b >= 5.25 - 1e-6);
                let place = Scale::linear(a, b).fraction(5.0);
                jumps += usize::from(last.is_some_and(|l| (l.1 - place).abs() > 0.03));
                last = Some((s, place));
            }
            jumps
        };
        let (kept, anew) = (places(true), places(false));
        assert!(kept < anew && kept <= 1, "{kept} {anew}");
    }

    #[test]
    fn a_label_has_the_decimals_its_value_needs() {
        assert_eq!(tick_label(2.5, 2.5, 10.0, "V"), "2.5 V");
        assert_eq!(tick_label(25e-3, 25e-3, 0.1, "A"), "25 mA");
        assert_eq!(tick_label(0.5, 1.0, 5.0, "V"), "0.5 V");
        assert_eq!(tick_label(1.0 / 3.0, 1.0, 5.0, "V"), "0.3 V");
    }

    #[test]
    fn steps_are_one_two_or_five() {
        assert_eq!(nice_step(10.0, 10), 1.0);
        assert_eq!(nice_step(10.0, 4), 2.0);
        assert_eq!(nice_step(12.0, 3), 5.0);
        assert_eq!(nice_step(3e-3, 8), 5e-4);
        assert_eq!(nice_step(1.1, 10), 0.1);
        assert_eq!(nice_step(80.0, 10), 10.0);
        assert_eq!(nice_step(0.0, 10), 1.0);
        let (ticks, step) = linear_ticks(-0.25, 1.05, 6);
        assert_eq!(step, 0.2);
        assert_eq!(ticks, [-0.2, 0.0, 0.2, 0.4, 0.6000000000000001, 0.8, 1.0]);
        let (ticks, _) = linear_ticks(0.0, 5e-3, 5);
        assert_eq!(ticks.len(), 6);
        assert_eq!(ticks[0], 0.0);
    }

    #[test]
    fn tick_labels_share_a_prefix() {
        assert_eq!(tick_label(1.5e-3, 5e-4, 5e-3, "s"), "1.5 ms");
        // Without a unit: no space left over.
        assert_eq!(tick_label(5.0, 1.0, 10.0, ""), "5");
        assert_eq!(engineering(5.0, ""), "5");
        assert_eq!(engineering(0.0, ""), "0");
        assert_eq!(tick_label(2e-3, 5e-4, 5e-3, "s"), "2.0 ms");
        assert_eq!(tick_label(0.2, 0.2, 1.05, "V"), "0.2 V");
        assert_eq!(tick_label(-1e-18, 0.2, 1.05, "V"), "0.0 V");
        assert_eq!(tick_label(200e-3, 100e-3, 0.5, "V"), "200 mV");
        assert_eq!(tick_label(4e4, 2e4, 1e5, "Hz"), "40 kHz");
        assert_eq!(tick_label(-45.0, 15.0, 1.0, "°"), "-45°");
    }

    #[test]
    fn decades_and_their_multiples() {
        let ticks = log_ticks(1.0, 1000.0);
        let majors: Vec<f64> = ticks.iter().filter(|t| t.major).map(|t| t.value).collect();
        assert_eq!(majors, [1.0, 10.0, 100.0, 1000.0]);
        assert_eq!(ticks.len(), 4 + 3 * 8);
        assert!(ticks.windows(2).all(|w| w[0].value < w[1].value));
        // 30 Hz to 400 Hz: one power of ten only → labelled as a linear axis.
        assert!(log_ticks(30.0, 400.0).is_empty());
        // Many decades: powers of ten only.
        assert!(log_ticks(1e-3, 1e9).iter().all(|t| t.major));
        assert!(log_ticks(-1.0, 10.0).is_empty());
    }

    #[test]
    fn decibels_and_degrees_by_hand() {
        assert_eq!(decibels(1.0, 0.0), 0.0);
        assert!((decibels(0.0, 0.1) + 20.0).abs() < 1e-12);
        assert!((decibels(1.0, 1.0) - 3.010299956639812).abs() < 1e-12);
        assert_eq!(decibels(0.0, 0.0), f64::NEG_INFINITY);
        assert_eq!(degrees(1.0, 0.0), 0.0);
        assert_eq!(degrees(0.0, 1.0), 90.0);
        assert_eq!(degrees(0.0, -1.0), -90.0);
        assert_eq!(degrees(-1.0, 0.0), 180.0);
        // −180° is written 180°.
        assert_eq!(degrees(-1.0, -0.0), 180.0);
        assert!((degrees(-1.0, -1e-9) - (-180.0 + 1e-9f64.to_degrees())).abs() < 1e-9);
    }

    #[test]
    fn scales_map_zoom_and_pan() {
        let mut s = Scale::linear(0.0, 10.0);
        assert_eq!(s.fraction(2.5), 0.25);
        assert_eq!(s.value(0.5), 5.0);
        s.zoom(0.25, 2.0);
        assert_eq!((s.lo, s.hi), (1.25, 6.25));
        s.pan(0.2);
        assert_eq!((s.lo, s.hi), (2.25, 7.25));

        let mut l = Scale {
            lo: 10.0,
            hi: 1e5,
            log: true,
        };
        assert!((l.fraction(1000.0) - 0.5).abs() < 1e-12);
        assert!((l.value(0.25) - 100.0).abs() < 1e-9);
        l.zoom(0.5, 2.0);
        assert!((l.lo - 100.0).abs() < 1e-9 && (l.hi - 1e4).abs() < 1e-7);
        assert!(Scale::can_be_log(1.0, 2.0));
        assert!(!Scale::can_be_log(0.0, 2.0));
    }

    #[test]
    fn rounding_is_drawn_flat_and_small_ripple_is_not() {
        // 0.02 nV on 4.66 V: what a run leaves at rest.
        let (lo, hi) = padded(4.66385491937, 4.66385491939, false, Some(0.0));
        assert!(lo < 4.44 && hi > 4.89, "{lo} {hi}");
        // 1 µV of ripple on 5 V fills the plot, and 0.4 µA of a sleeping chip after 1 A.
        let (lo, hi) = padded(5.0, 5.000001, false, Some(0.0));
        assert!(lo > 4.999999 && hi < 5.000002, "{lo} {hi}");
        let (lo, hi) = padded(0.5e-6, 0.9e-6, false, Some(1.0));
        assert!(lo > 0.4e-6 && hi < 1e-6, "{lo} {hi}");
        // Around 0 any change shows, unless the signal is larger elsewhere.
        let (lo, hi) = padded(-7e-15, 7e-15, false, Some(0.0));
        assert!(hi - lo < 2e-14, "{lo} {hi}");
        let (lo, hi) = padded(-7e-15, 7e-15, false, Some(4.66));
        assert!(lo < -0.2 && hi > 0.2, "{lo} {hi}");
        // An x axis: 10 µs, 20 s after the start.
        let (lo, hi) = padded(20.0, 20.00001, false, None);
        assert!(lo > 19.9999 && hi < 20.0001, "{lo} {hi}");
    }

    #[test]
    fn padding_gives_flat_lines_a_height() {
        assert_eq!(padded(0.0, 10.0, false, Some(0.0)), (-0.5, 10.5));
        assert_eq!(padded(0.0, 0.0, false, Some(0.0)), (-1.0, 1.0));
        assert_eq!(padded(5.0, 5.0, false, Some(0.0)), (4.75, 5.25));
        let (a, b) = padded(1.0, 100.0, true, Some(0.0));
        assert!((a - 10f64.powf(-0.1)).abs() < 1e-12 && (b - 10f64.powf(2.1)).abs() < 1e-9);
        assert_eq!(padded(f64::NEG_INFINITY, 3.0, false, Some(0.0)), (0.0, 1.0));
    }
}
