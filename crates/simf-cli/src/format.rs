//! Human-friendly number formatting.

/// Formats a value with an SI prefix and 6 significant digits: `3.33333 mA`.
pub fn engineering(value: f64, unit: &str) -> String {
    if value == 0.0 {
        return format!("0 {unit}");
    }
    if !value.is_finite() {
        return format!("{value} {unit}");
    }
    const PREFIXES: [(i32, &str); 9] = [
        (-15, "f"),
        (-12, "p"),
        (-9, "n"),
        (-6, "u"),
        (-3, "m"),
        (0, ""),
        (3, "k"),
        (6, "M"),
        (9, "G"),
    ];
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
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text
        };
        let prefix = PREFIXES
            .iter()
            .find(|(e, _)| *e == exponent)
            .map_or("", |(_, p)| p);
        return format!("{text} {prefix}{unit}");
    }
}

/// Formats a number without a unit, such as a gain, with 6 significant digits:
/// `0.666667`, `-200000`, `1.5e-9`.
pub fn plain(value: f64) -> String {
    if value == 0.0 || !value.is_finite() {
        return format!("{value}");
    }
    // As it is after rounding to 6 digits: 0.9999999 is 1.
    let scientific = format!("{value:.5e}");
    let (digits, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trimmed = |text: &str| {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text.to_string()
        }
    };
    if (-4..6).contains(&exponent) {
        trimmed(&format!("{value:.*}", (5 - exponent) as usize))
    } else {
        format!("{}e{exponent}", trimmed(digits))
    }
}

#[cfg(test)]
mod tests {
    use super::{engineering, plain};

    #[test]
    fn plain_numbers() {
        for (value, expected) in [
            (0.0, "0"),
            (2.0 / 3.0, "0.666667"),
            (-200_000.0, "-200000"),
            (999_999.7, "1e6"),
            (0.999_999_9, "1"),
            (1.5e-9, "1.5e-9"),
            (1.234_567_8, "1.23457"),
            (1e-4, "0.0001"),
            (f64::INFINITY, "inf"),
        ] {
            assert_eq!(plain(value), expected);
        }
    }

    #[test]
    fn prefixes_and_rounding() {
        assert_eq!(engineering(0.0, "V"), "0 V");
        assert_eq!(engineering(10.0, "V"), "10 V");
        assert_eq!(engineering(20.0 / 3.0, "V"), "6.66667 V");
        assert_eq!(engineering(-10.0 / 3e3, "A"), "-3.33333 mA");
        assert_eq!(engineering(4.7e-6, "A"), "4.7 uA");
        assert_eq!(engineering(1.5e6, "V"), "1.5 MV");
        assert_eq!(engineering(0.9999999, "V"), "1 V");
        assert_eq!(engineering(999.9999, "V"), "1 kV");
        assert_eq!(engineering(1e-20, "A"), "0.00001 fA");
        assert_eq!(engineering(f64::NAN, "V"), "NaN V");
    }
}
