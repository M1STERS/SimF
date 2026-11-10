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

#[cfg(test)]
mod tests {
    use super::engineering;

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
