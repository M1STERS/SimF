//! A function generator's front panel, without egui: the values it sets, the digit its
//! knob turns, its keypad's entries, and the picture of one period.
//!
//! Each value is a whole number of its resolution (1 µHz, 1 mV, 0.1 %), so a knob
//! turned through any number of detents lands exactly where a bench generator's would,
//! and the text written to the part's parameter is the exact decimal.

use simf_core::waveform::{Function, FunctionSettings, Shape, Waveform};

/// A value the panel sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// In hertz.
    Frequency,
    /// Peak to peak, in volts.
    Amplitude,
    /// In volts.
    Offset,
    /// A square's time high, in % of the period.
    Duty,
    /// A triangle's time rising, in % of the period.
    Symmetry,
}

/// A unit a value is shown and typed in: the value in the field's base unit is the
/// number shown times `10^exponent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unit {
    /// As a key and the display write it: `kHz`.
    pub name: &'static str,
    /// The power of ten it stands for.
    pub exponent: i32,
}

const fn unit(name: &'static str, exponent: i32) -> Unit {
    Unit { name, exponent }
}

const FREQUENCY_UNITS: [Unit; 4] = [
    unit("MHz", 6),
    unit("kHz", 3),
    unit("Hz", 0),
    unit("mHz", -3),
];
const AMPLITUDE_UNITS: [Unit; 2] = [unit("Vpp", 0), unit("mVpp", -3)];
const OFFSET_UNITS: [Unit; 2] = [unit("V", 0), unit("mV", -3)];
const PERCENT_UNITS: [Unit; 1] = [unit("%", 0)];

impl Field {
    /// Its name on the display and on its soft key.
    pub fn label(self) -> &'static str {
        match self {
            Field::Frequency => "Freq",
            Field::Amplitude => "Ampl",
            Field::Offset => "Offset",
            Field::Duty => "Duty",
            Field::Symmetry => "Symm",
        }
    }

    /// The generator part's parameter that holds it.
    pub fn parameter(self) -> &'static str {
        match self {
            Field::Frequency => "frequency",
            Field::Amplitude => "amplitude",
            Field::Offset => "offset",
            Field::Duty => "duty",
            Field::Symmetry => "symmetry",
        }
    }

    /// Its units, largest first: the unit keys the keypad shows for it.
    pub fn units(self) -> &'static [Unit] {
        match self {
            Field::Frequency => &FREQUENCY_UNITS,
            Field::Amplitude => &AMPLITUDE_UNITS,
            Field::Offset => &OFFSET_UNITS,
            Field::Duty | Field::Symmetry => &PERCENT_UNITS,
        }
    }

    /// The power of ten of its smallest step (its resolution).
    pub fn resolution(self) -> i32 {
        match self {
            Field::Frequency => -6,
            Field::Amplitude | Field::Offset => -3,
            Field::Duty | Field::Symmetry => -1,
        }
    }

    /// The power of ten of its largest digit.
    pub fn top(self) -> i32 {
        match self {
            Field::Frequency => 7,
            Field::Amplitude | Field::Offset | Field::Duty => 1,
            Field::Symmetry => 2,
        }
    }

    /// Its smallest and largest value, in its resolution: those of the shipped signal
    /// generator's parameters.
    fn limits(self) -> (i64, i64) {
        match self {
            // 1 mHz to 10 MHz, in µHz.
            Field::Frequency => (1_000, 10_000_000_000_000),
            // 0 to 20 Vpp, in mV.
            Field::Amplitude => (0, 20_000),
            // −10 to 10 V, in mV.
            Field::Offset => (-10_000, 10_000),
            // 1 to 99 %, in 0.1 %.
            Field::Duty => (10, 990),
            // 0 to 100 %, in 0.1 %.
            Field::Symmetry => (0, 1_000),
        }
    }

    /// The digit the knob first turns for `value`: its leading one.
    pub fn first_digit(self, value: Value) -> i32 {
        value
            .leading()
            .unwrap_or(0)
            .clamp(self.resolution(), self.top())
    }

    /// The digit to the left of `digit` (◀), at most the field's largest.
    pub fn left(self, digit: i32) -> i32 {
        (digit + 1).min(self.top())
    }

    /// The digit to the right of `digit` (▶), at least the field's resolution.
    pub fn right(self, digit: i32) -> i32 {
        (digit - 1).max(self.resolution())
    }
}

/// `10^n` for `n` from 0 to 18.
fn pow10(n: i32) -> i64 {
    10i64.pow(n as u32)
}

/// A value of a field: a whole number of its resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Value {
    /// What it is.
    pub field: Field,
    /// How many of the field's resolution it is.
    pub count: i64,
}

/// A value as the display shows it: the number, its unit, and which character is the
/// digit the knob turns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The number, its decimals in groups of three: `1.000 000`.
    pub text: String,
    /// Its unit: `kHz`.
    pub unit: &'static str,
    /// The index, in characters, of the knob's digit in `text`.
    pub lit: Option<usize>,
}

impl Value {
    /// `value` (in the field's base unit) rounded to the field's resolution and kept
    /// within its limits; when it was not within them, the note the display shows for
    /// a moment, as a real generator's does (`max 10 MHz`).
    pub fn new(field: Field, value: f64) -> (Self, Option<String>) {
        let scaled = value * 10f64.powi(-field.resolution());
        let count = if scaled.is_nan() {
            0
        } else {
            // Out of i64's range saturates, then the limits hold it.
            scaled.round() as i64
        };
        Self { field, count }.limited()
    }

    /// Kept within the field's limits, with the note when it was not.
    fn limited(self) -> (Self, Option<String>) {
        let (min, max) = self.field.limits();
        let at = |count| Self {
            field: self.field,
            count,
        };
        if self.count > max {
            (at(max), Some(format!("max {}", at(max).plain())))
        } else if self.count < min {
            (at(min), Some(format!("min {}", at(min).plain())))
        } else {
            (self, None)
        }
    }

    /// The value in the field's base unit (hertz, volts, %).
    pub fn get(self) -> f64 {
        self.count as f64 / pow10(-self.field.resolution()) as f64
    }

    /// The value changed by `detents` steps of `digit` (a power of ten), kept within
    /// the limits, with the note when a limit stopped it.
    pub fn step(self, digit: i32, detents: i64) -> (Self, Option<String>) {
        let by = pow10((digit - self.field.resolution()).max(0)).saturating_mul(detents);
        Self {
            field: self.field,
            count: self.count.saturating_add(by),
        }
        .limited()
    }

    /// The exact decimal, as a parameter's text: `2500`, `0.001`, `-1.5`.
    pub fn parameter_text(self) -> String {
        let scale = pow10(-self.field.resolution());
        let (whole, fraction) = (self.count.abs() / scale, self.count.abs() % scale);
        let sign = if self.count < 0 { "-" } else { "" };
        if fraction == 0 {
            return format!("{sign}{whole}");
        }
        let width = (-self.field.resolution()) as usize;
        let digits = format!("{fraction:0width$}");
        format!("{sign}{whole}.{}", digits.trim_end_matches('0'))
    }

    /// The power of ten of its leading digit; `None` for 0.
    fn leading(self) -> Option<i32> {
        let n = self.count.unsigned_abs();
        (n > 0).then(|| self.field.resolution() + n.ilog10() as i32)
    }

    /// The unit to show it in when its largest digit to show is `10^largest`: the
    /// largest unit not above that, or the smallest.
    fn unit_for(self, largest: i32) -> Unit {
        let units = self.field.units();
        units
            .iter()
            .copied()
            .find(|u| u.exponent <= largest)
            .unwrap_or(units[units.len() - 1])
    }

    /// As the display shows it with the knob on `digit` (a power of ten): in the unit
    /// the larger of the value and that digit calls for, with at least 3 decimals (or
    /// as many as the resolution has), and enough to show the digit and the value's
    /// last digit that is not 0. A digit above the value's leading one shows as 0.
    pub fn show(self, digit: i32) -> Shown {
        let resolution = self.field.resolution();
        let leading = self.leading();
        let largest = leading.map_or(digit, |l| l.max(digit));
        let unit = self.unit_for(largest);
        let u = unit.exponent;
        let most = (u - resolution).max(0);
        let last = if self.count == 0 {
            u
        } else {
            resolution + self.count.unsigned_abs().trailing_zeros_decimal()
        };
        let decimals = 3.min(most).max(u - digit).max(u - last).clamp(0, most);
        let lowest = u - decimals;
        let highest = largest.max(u);
        let magnitude = self.count.unsigned_abs();
        let mut text = String::new();
        if self.count < 0 {
            text.push('-');
        }
        let mut lit = None;
        for e in (lowest..=highest).rev() {
            if e == digit {
                lit = Some(text.chars().count());
            }
            let d = magnitude / pow10(e - resolution) as u64 % 10;
            text.push(char::from(b'0' + d as u8));
            let k = u - e;
            if e == u && e > lowest {
                text.push('.');
            } else if k > 0 && k % 3 == 0 && e > lowest {
                text.push(' ');
            }
        }
        Shown {
            text,
            unit: unit.name,
            lit,
        }
    }

    /// The value in the unit its size calls for, without trailing zeros: `10 MHz`.
    pub fn plain(self) -> String {
        let unit = match self.leading() {
            Some(l) => self.unit_for(l),
            None => self
                .field
                .units()
                .iter()
                .copied()
                .find(|u| u.exponent == 0)
                .unwrap_or(self.field.units()[0]),
        };
        let shown = self.show(unit.exponent.max(self.field.resolution()));
        let mut text = shown.text.replace(' ', "");
        if text.contains('.') {
            text = text.trim_end_matches('0').trim_end_matches('.').to_string();
        }
        format!("{text} {}", unit.name)
    }
}

/// The number of trailing zeros of a number in base 10 (0 for 0).
trait TrailingZerosDecimal {
    fn trailing_zeros_decimal(self) -> i32;
}

impl TrailingZerosDecimal for u64 {
    fn trailing_zeros_decimal(mut self) -> i32 {
        let mut zeros = 0;
        while self != 0 && self.is_multiple_of(10) {
            self /= 10;
            zeros += 1;
        }
        zeros
    }
}

impl Field {
    /// Every value, in the order of the soft keys (and of [`Settings`]).
    pub const ALL: [Field; 5] = [
        Field::Frequency,
        Field::Amplitude,
        Field::Offset,
        Field::Duty,
        Field::Symmetry,
    ];

    fn index(self) -> usize {
        self as usize
    }

    /// Whether `shape` has it: the duty cycle is a square's, the symmetry a triangle's.
    pub fn fits(self, shape: Shape) -> bool {
        match self {
            Field::Duty => shape == Shape::Square,
            Field::Symmetry => shape == Shape::Triangle,
            _ => true,
        }
    }
}

/// The values the soft keys under the display choose with `shape`: the fourth follows
/// the shape (Duty for a square, Symm for a triangle, blank for a sine).
pub fn soft_keys(shape: Shape) -> [Option<Field>; 4] {
    let fourth = match shape {
        Shape::Sine => None,
        Shape::Square => Some(Field::Duty),
        Shape::Triangle => Some(Field::Symmetry),
    };
    [
        Some(Field::Frequency),
        Some(Field::Amplitude),
        Some(Field::Offset),
        fourth,
    ]
}

/// What a generator is set to, as its panel sets it: duty and symmetry in %, each
/// value a whole number of its resolution.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// The waveform.
    pub shape: Shape,
    values: [Value; 5],
    /// A square's edge time, in seconds (set in the property pane, not on the panel).
    pub rise: f64,
}

impl Settings {
    /// From `values` in the order of [`Field::ALL`] (hertz, volts peak to peak, volts,
    /// %, %), each rounded to its resolution and held to its limits.
    pub fn new(shape: Shape, values: [f64; 5], rise: f64) -> Self {
        let values = std::array::from_fn(|i| Value::new(Field::ALL[i], values[i]).0);
        Self {
            shape,
            values,
            rise,
        }
    }

    /// The value of `field`.
    pub fn get(&self, field: Field) -> Value {
        self.values[field.index()]
    }

    /// Sets the value of its field to `value`.
    pub fn set(&mut self, value: Value) {
        self.values[value.field.index()] = value;
    }

    /// What the engine makes of them: duty and symmetry as fractions of the period.
    pub fn function(&self) -> FunctionSettings {
        let at = |field| self.get(field).get();
        FunctionSettings {
            shape: self.shape,
            frequency: at(Field::Frequency),
            amplitude: at(Field::Amplitude),
            offset: at(Field::Offset),
            duty: at(Field::Duty) / 100.0,
            symmetry: at(Field::Symmetry) / 100.0,
            rise: self.rise,
        }
    }
}

/// A sine holds a run to this many steps at most before Run for… says it will be long.
pub const LONG_RUN_STEPS: f64 = 2e6;

/// What Run for… says before a run of `seconds` when the generators' fastest sine is of
/// `sine` hertz: whether the steps it takes (64 a period) are over [`LONG_RUN_STEPS`].
pub fn long_run_note(sine: Option<f64>, seconds: f64) -> Option<String> {
    let f = sine?;
    let steps = f * simf_core::waveform::SINE_STEPS_PER_PERIOD * seconds;
    if steps.is_nan() || steps <= LONG_RUN_STEPS {
        return None;
    }
    let count = if steps >= 1e9 {
        format!("{:.0} billion", steps / 1e9)
    } else {
        format!("{:.0} million", steps / 1e6)
    };
    Some(format!(
        "The signal generator's {} sine takes {} steps a period: about {count} steps for \
         this time, which may take a long while",
        Value::new(Field::Frequency, f).0.plain(),
        simf_core::waveform::SINE_STEPS_PER_PERIOD
    ))
}

/// A number being typed on the keypad, before a unit key or Enter ends it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    text: String,
}

/// The most characters an entry holds.
const ENTRY_LENGTH: usize = 14;

impl Entry {
    /// As typed: `-2.5`.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether nothing is typed.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Adds a digit, or a decimal point (only one), or with `-` changes the sign.
    /// Anything else, or a full entry, is ignored.
    pub fn press(&mut self, key: char) {
        match key {
            '-' => {
                if self.text.starts_with('-') {
                    self.text.remove(0);
                } else {
                    self.text.insert(0, '-');
                }
            }
            '.' if self.text.contains('.') => {}
            '0'..='9' | '.' if self.text.len() < ENTRY_LENGTH => self.text.push(key),
            _ => {}
        }
    }

    /// Takes back the last character (⌫).
    pub fn back(&mut self) {
        self.text.pop();
    }

    /// The value typed, in `unit` (a unit key), or in the field's base unit (Enter),
    /// rounded to the resolution and kept within the limits, with the note when it was
    /// not. `None` when no number is typed.
    pub fn finish(&self, field: Field, unit: Option<Unit>) -> Option<(Value, Option<String>)> {
        let number: f64 = self.text.parse().ok()?;
        let exponent = unit.map_or(0, |u| u.exponent);
        Some(Value::new(field, number * 10f64.powi(exponent)))
    }
}

/// The points of one period of the wave `settings` make, as the simulation makes it,
/// for the display's picture: `(u, y)` with `u` the cycle position from 0 to 1 and `y`
/// from −1 (the bottom) to 1 (the top), whatever the amplitude and offset. Each corner
/// is drawn with the values just before it, at it and just after it, so a jump is a
/// straight line up or down; the last point is the period's end, not the next period's
/// start.
pub fn one_period(settings: &FunctionSettings) -> Vec<[f64; 2]> {
    const SAMPLES: usize = 128;
    let unit = FunctionSettings {
        amplitude: 2.0,
        offset: 0.0,
        ..settings.clone()
    };
    let period = 1.0 / unit.frequency;
    let wave = Waveform::Function(Function::new(unit));
    // Just before or after a time (−1 or 1) or at it (0): a nudge far below a sample's
    // spacing and far above rounding.
    let near = |t: f64, side: i8| wave.value(t + f64::from(side) * period * 1e-9);
    // (time, side), in drawing order.
    let mut times: Vec<(f64, i8)> = (0..SAMPLES)
        .map(|k| (period * k as f64 / SAMPLES as f64, 0))
        .collect();
    times.push((period, -1));
    let mut t = 0.0;
    while let Some(corner) = wave.next_breakpoint(t).filter(|&c| c < period) {
        times.extend([(corner, -1), (corner, 0), (corner, 1)]);
        t = corner;
    }
    times.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    times.dedup();
    let mut points: Vec<[f64; 2]> = times
        .into_iter()
        .map(|(t, side)| [t / period, near(t, side)])
        .collect();
    points.dedup();
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hz(v: f64) -> Value {
        Value::new(Field::Frequency, v).0
    }

    #[test]
    fn the_knob_carries_into_the_next_digit_and_keeps_its_place() {
        let (v, note) = hz(999.0).step(0, 1);
        assert_eq!(note, None);
        assert_eq!(v.get(), 1000.0);
        assert_eq!(v.parameter_text(), "1000");
        let shown = v.show(0);
        assert_eq!((shown.text.as_str(), shown.unit), ("1.000", "kHz"));
        assert_eq!(shown.lit, Some(4), "the Hz digit, now the third decimal");
        // Back down: the unit changes back.
        let (v, _) = v.step(0, -1);
        assert_eq!(
            v.show(0),
            Shown {
                text: "999.000".into(),
                unit: "Hz",
                lit: Some(2)
            }
        );
        // Many detents at once, on the tens.
        let (v, _) = hz(1995.0).step(1, 3);
        assert_eq!(v.get(), 2025.0);
    }

    #[test]
    fn the_knob_stops_at_the_limits_and_says_so() {
        let (v, note) = hz(9.5e6).step(6, 1);
        assert_eq!((v.get(), note.as_deref()), (10e6, Some("max 10 MHz")));
        let (v, note) = hz(1e-3).step(-3, -1);
        assert_eq!((v.get(), note.as_deref()), (1e-3, Some("min 1 mHz")));
        let amplitude = Value::new(Field::Amplitude, 0.5).0;
        let (v, note) = amplitude.step(0, -1);
        assert_eq!((v.get(), note.as_deref()), (0.0, Some("min 0 Vpp")));
        let offset = Value::new(Field::Offset, -9.5).0;
        let (v, note) = offset.step(0, -1);
        assert_eq!((v.get(), note.as_deref()), (-10.0, Some("min -10 V")));
        let duty = Value::new(Field::Duty, 99.0).0;
        assert_eq!(duty.step(0, 1).1.as_deref(), Some("max 99 %"));
        let symmetry = Value::new(Field::Symmetry, 99.5).0;
        assert_eq!(symmetry.step(0, 1).1.as_deref(), Some("max 100 %"));
        assert_eq!(
            symmetry.step(-1, 5),
            (Value::new(Field::Symmetry, 100.0).0, None)
        );
    }

    #[test]
    fn the_digit_moves_between_the_resolution_and_the_largest_digit() {
        let f = Field::Frequency;
        assert_eq!(f.left(6), 7);
        assert_eq!(f.left(7), 7);
        assert_eq!(f.right(-5), -6);
        assert_eq!(f.right(-6), -6);
        assert_eq!(Field::Duty.right(-1), -1);
        assert_eq!(Field::Symmetry.left(2), 2);
        assert_eq!(f.first_digit(hz(1000.0)), 3);
        assert_eq!(f.first_digit(hz(2.5e-3)), -3);
        assert_eq!(
            Field::Amplitude.first_digit(Value::new(Field::Amplitude, 0.0).0),
            0
        );
        assert_eq!(
            Field::Offset.first_digit(Value::new(Field::Offset, -0.25).0),
            -1
        );
    }

    #[test]
    fn the_display_shows_the_value_in_its_unit_with_the_knobs_digit() {
        let show = |field, v, digit| {
            let s = Value::new(field, v).0.show(digit);
            (s.text, s.unit, s.lit)
        };
        assert_eq!(
            show(Field::Frequency, 1e3, -3),
            ("1.000 000".into(), "kHz", Some(8))
        );
        assert_eq!(
            show(Field::Frequency, 1e3, -6),
            ("1.000 000 000".into(), "kHz", Some(12))
        );
        assert_eq!(
            show(Field::Frequency, 1234.5678, 2),
            ("1.234 567 8".into(), "kHz", Some(2))
        );
        // A digit above the value's leading one: shown as 0, in the unit it calls for.
        assert_eq!(
            show(Field::Frequency, 5.0, 3),
            ("0.005".into(), "kHz", Some(0))
        );
        assert_eq!(
            show(Field::Frequency, 5.0, 1),
            ("05.000".into(), "Hz", Some(0))
        );
        assert_eq!(
            show(Field::Frequency, 2e-3, -3),
            ("2.000".into(), "mHz", Some(0))
        );
        assert_eq!(
            show(Field::Frequency, 10e6, 7),
            ("10.000".into(), "MHz", Some(0))
        );
        assert_eq!(
            show(Field::Amplitude, 2.0, 0),
            ("2.000".into(), "Vpp", Some(0))
        );
        assert_eq!(
            show(Field::Amplitude, 0.25, -3),
            ("250".into(), "mVpp", Some(2))
        );
        assert_eq!(
            show(Field::Amplitude, 0.0, 0),
            ("0.000".into(), "Vpp", Some(0))
        );
        assert_eq!(
            show(Field::Offset, -1.5, -3),
            ("-1.500".into(), "V", Some(5))
        );
        assert_eq!(show(Field::Duty, 50.0, 0), ("50.0".into(), "%", Some(1)));
        assert_eq!(
            show(Field::Symmetry, 100.0, 2),
            ("100.0".into(), "%", Some(0))
        );
    }

    #[test]
    fn a_value_is_written_to_its_parameter_exactly() {
        assert_eq!(hz(1e-3).parameter_text(), "0.001");
        assert_eq!(hz(2.5e3).parameter_text(), "2500");
        assert_eq!(hz(1.23456789).parameter_text(), "1.234568");
        assert_eq!(Value::new(Field::Offset, -1.5).0.parameter_text(), "-1.5");
        assert_eq!(Value::new(Field::Offset, -0.25).0.parameter_text(), "-0.25");
        assert_eq!(Value::new(Field::Amplitude, 20.0).0.parameter_text(), "20");
        assert_eq!(Value::new(Field::Duty, 12.5).0.parameter_text(), "12.5");
        // Read back, each is the value.
        for v in [1e-3, 2.5e3, 1.234568, 9_999_999.999_999] {
            assert_eq!(hz(v).parameter_text().parse::<f64>().unwrap(), hz(v).get());
        }
    }

    #[test]
    fn the_keypad_ends_an_entry_with_a_unit_or_enter() {
        let typed = |keys: &str| {
            let mut e = Entry::default();
            for k in keys.chars() {
                e.press(k);
            }
            e
        };
        let khz = FREQUENCY_UNITS[1];
        assert_eq!(khz.name, "kHz");
        let (v, note) = typed("2.5").finish(Field::Frequency, Some(khz)).unwrap();
        assert_eq!((v.get(), note), (2500.0, None));
        assert_eq!(
            typed("1").finish(Field::Frequency, None).unwrap().0.get(),
            1.0
        );
        assert_eq!(
            typed(".5")
                .finish(Field::Frequency, Some(khz))
                .unwrap()
                .0
                .get(),
            500.0
        );
        let mv = AMPLITUDE_UNITS[1];
        assert_eq!(
            typed("25")
                .finish(Field::Amplitude, Some(mv))
                .unwrap()
                .0
                .get(),
            0.025
        );
        // The sign, before or after the digits; a second point is ignored.
        let e = typed("1.5-");
        assert_eq!(e.text(), "-1.5");
        assert_eq!(e.finish(Field::Offset, None).unwrap().0.get(), -1.5);
        assert_eq!(typed("1..5").text(), "1.5");
        assert_eq!(typed("1.5--").text(), "1.5");
        // Out of range: the limit, and the note.
        let mhz = FREQUENCY_UNITS[0];
        let (v, note) = typed("20").finish(Field::Frequency, Some(mhz)).unwrap();
        assert_eq!((v.get(), note.as_deref()), (10e6, Some("max 10 MHz")));
        let (v, note) = typed("5").finish(Field::Amplitude, Some(mv)).unwrap();
        assert_eq!((v.get(), note), (0.005, None));
        assert_eq!(
            typed("-3")
                .finish(Field::Amplitude, None)
                .unwrap()
                .1
                .as_deref(),
            Some("min 0 Vpp")
        );
        // Nothing typed, or no number yet.
        assert_eq!(typed("").finish(Field::Frequency, None), None);
        assert_eq!(typed("-").finish(Field::Frequency, None), None);
        assert_eq!(typed(".").finish(Field::Frequency, None), None);
        // ⌫ and a full entry.
        let mut e = typed("123");
        e.back();
        assert_eq!(e.text(), "12");
        let long = typed("123456789012345678");
        assert_eq!(long.text().len(), ENTRY_LENGTH);
        assert!(Entry::default().is_empty());
    }

    #[test]
    fn the_fourth_soft_key_follows_the_shape() {
        let keys = |shape| soft_keys(shape).map(|k| k.map(Field::label));
        assert_eq!(
            keys(Shape::Square),
            [Some("Freq"), Some("Ampl"), Some("Offset"), Some("Duty")]
        );
        assert_eq!(keys(Shape::Triangle)[3], Some("Symm"));
        assert_eq!(keys(Shape::Sine)[3], None);
        assert!(Field::Duty.fits(Shape::Square));
        assert!(!Field::Duty.fits(Shape::Triangle));
        assert!(!Field::Symmetry.fits(Shape::Sine));
        assert!(Field::Offset.fits(Shape::Sine));
    }

    #[test]
    fn the_settings_give_the_engine_fractions_of_the_period() {
        let mut s = Settings::new(Shape::Square, [2e3, 2.0, 1.0, 25.0, 100.0], 5e-9);
        assert_eq!(s.get(Field::Frequency).get(), 2e3);
        assert_eq!(
            s.function(),
            FunctionSettings {
                shape: Shape::Square,
                frequency: 2e3,
                amplitude: 2.0,
                offset: 1.0,
                duty: 0.25,
                symmetry: 1.0,
                rise: 5e-9,
            }
        );
        s.set(Value::new(Field::Offset, -0.5).0);
        assert_eq!(s.function().offset, -0.5);
        assert_eq!(s.get(Field::Offset).field, Field::Offset);
        // Each value is held to its limits when read.
        let held = Settings::new(Shape::Sine, [20e6, 30.0, 0.0, 0.0, 50.0], 0.0);
        assert_eq!(held.function().frequency, 10e6);
        assert_eq!(held.function().amplitude, 20.0);
        assert_eq!(held.function().duty, 0.01);
    }

    #[test]
    fn run_for_warns_of_a_sine_that_needs_millions_of_steps() {
        assert_eq!(long_run_note(None, 1.0), None);
        // 1 kHz for 1 s: 64 000 steps.
        assert_eq!(long_run_note(Some(1e3), 1.0), None);
        // 31.25 kHz for 1 s is 2 000 000: not over; a step more is.
        assert_eq!(long_run_note(Some(31.25e3), 1.0), None);
        assert!(long_run_note(Some(31.25e3), 1.0 + 1e-6).is_some());
        assert_eq!(
            long_run_note(Some(1e6), 1.0).as_deref(),
            Some(
                "The signal generator's 1 MHz sine takes 64 steps a period: about 64 \
                 million steps for this time, which may take a long while"
            )
        );
        assert!(
            long_run_note(Some(10e6), 100.0)
                .unwrap()
                .contains("about 64 billion steps")
        );
    }

    #[test]
    fn one_period_is_the_simulated_wave_with_its_corners() {
        let settings = |shape| FunctionSettings {
            shape,
            frequency: 1e3,
            amplitude: 4.0,
            offset: 1.0,
            duty: 0.25,
            symmetry: 1.0,
            rise: 10e-9,
        };
        let at = |points: &[[f64; 2]], u: f64| {
            points
                .iter()
                .min_by(|a, b| (a[0] - u).abs().total_cmp(&(b[0] - u).abs()))
                .unwrap()[1]
        };
        let square = one_period(&settings(Shape::Square));
        assert!(square.iter().all(|p| (0.0..=1.0).contains(&p[0])));
        assert!(square.iter().all(|p| (-1.0..=1.0).contains(&p[1])));
        assert_eq!(square[0], [0.0, -1.0]);
        assert_eq!(at(&square, 0.1), 1.0);
        assert_eq!(at(&square, 0.5), -1.0);
        assert!(square.contains(&[0.25, 1.0]), "the fall's start is a point");
        let ramp = one_period(&settings(Shape::Triangle));
        assert!(ramp.windows(2).all(|w| w[1][1] >= w[0][1]), "a rising ramp");
        assert_eq!(ramp[ramp.len() - 1][0], 1.0);
        assert!(
            (ramp[ramp.len() - 1][1] - 1.0).abs() < 1e-6,
            "its top at the end"
        );
        // A square with no edge time: its jumps are drawn straight up and down.
        let sharp = one_period(&FunctionSettings {
            rise: 0.0,
            ..settings(Shape::Square)
        });
        let fall = sharp.iter().position(|p| p[0] == 0.25).unwrap();
        assert_eq!(&sharp[fall..fall + 2], &[[0.25, 1.0], [0.25, -1.0]]);
        assert_eq!(sharp[sharp.len() - 1], [1.0, -1.0]);
        assert!((at(&ramp, 0.5)).abs() < 1e-12);
        let sine = one_period(&settings(Shape::Sine));
        assert!((at(&sine, 0.25) - 1.0).abs() < 1e-12);
        assert_eq!(sine.len(), 129);
        assert_eq!(sine[128][0], 1.0);
    }
}
