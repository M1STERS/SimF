//! SPICE numbers: `1k`, `4.7u`, `10Meg`, `2.5e-3`, `100nF`, `1mil`...

/// Parses a SPICE number with an optional scale suffix and unit.
///
/// Suffixes are case-insensitive, as in SPICE: `T`=1e12, `G`=1e9, `Meg`=1e6, `k`=1e3,
/// `m`=1e-3 (milli, not mega), `mil`=25.4e-6, `u`/`µ`=1e-6, `n`=1e-9, `p`=1e-12 and
/// `f`=1e-15 (femto, so `1F` is a femtofarad). Letters after the suffix are a unit and
/// are ignored: `10kOhm` is 10 000.
///
/// Returns `None` if `token` does not start with a number or has stray characters.
pub fn parse_value(token: &str) -> Option<f64> {
    let bytes = token.as_bytes();
    let mut end = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end += 1;
    }
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let integer = digits(end);
    end += integer;
    let mut fraction = 0;
    if bytes.get(end) == Some(&b'.') {
        fraction = digits(end + 1);
        end += 1 + fraction;
    }
    if integer + fraction == 0 {
        return None;
    }
    let mantissa_end = end;
    let mut exponent: i32 = 0;
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut k = end + 1;
        if matches!(bytes.get(k), Some(b'+' | b'-')) {
            k += 1;
        }
        let count = digits(k);
        if count > 0 {
            exponent = token[end + 1..k + count].parse().ok()?;
            end = k + count;
        }
    }

    let rest = &token[end..];
    let lower = rest.to_ascii_lowercase();
    // Scale suffixes are powers of ten, except `mil`.
    let (power, factor, suffix_len) = if lower.starts_with("meg") {
        (6, 1.0, 3)
    } else if lower.starts_with("mil") {
        (-6, 25.4, 3)
    } else {
        match lower.chars().next() {
            None => (0, 1.0, 0),
            Some('t') => (12, 1.0, 1),
            Some('g') => (9, 1.0, 1),
            Some('k') => (3, 1.0, 1),
            Some('m') => (-3, 1.0, 1),
            Some('u') => (-6, 1.0, 1),
            Some(c @ ('µ' | 'μ')) => (-6, 1.0, c.len_utf8()),
            Some('n') => (-9, 1.0, 1),
            Some('p') => (-12, 1.0, 1),
            Some('f') => (-15, 1.0, 1),
            Some(_) => (0, 1.0, 0),
        }
    };
    // Whatever follows the suffix is a unit name: letters only.
    if !rest[suffix_len..].chars().all(char::is_alphabetic) {
        return None;
    }
    // Apply the suffix as a decimal exponent, so `10u` is exactly the double nearest to
    // 1e-5 rather than 10 × 1e-6.
    let number: f64 = format!("{}e{}", &token[..mantissa_end], exponent + power)
        .parse()
        .ok()?;
    Some(number * factor)
}

#[cfg(test)]
mod tests {
    use super::parse_value;

    #[test]
    fn suffixes_are_exact_decimal_exponents() {
        assert_eq!(parse_value("10u"), Some(1e-5));
        assert_eq!(parse_value("4.7u"), Some(4.7e-6));
        assert_eq!(parse_value("0.2m"), Some(2e-4));
        assert_eq!(parse_value("1.5e3k"), Some(1.5e6));
        assert_eq!(parse_value("-2.2Meg"), Some(-2.2e6));
    }

    fn close(token: &str, expected: f64) {
        let v = parse_value(token).unwrap_or_else(|| panic!("`{token}` did not parse"));
        assert!(
            (v - expected).abs() <= 1e-15 * expected.abs(),
            "`{token}`: expected {expected}, got {v}"
        );
    }

    #[test]
    fn plain_numbers() {
        close("10", 10.0);
        close("-1.5", -1.5);
        close("+.5", 0.5);
        close("5.", 5.0);
        close("1e3", 1e3);
        close("2.5E-3", 2.5e-3);
    }

    #[test]
    fn scale_suffixes() {
        close("1T", 1e12);
        close("2g", 2e9);
        close("1Meg", 1e6);
        close("1MEG", 1e6);
        close("4.7k", 4.7e3);
        close("1m", 1e-3);
        close("1M", 1e-3); // milli in SPICE, a classic trap
        close("2mil", 50.8e-6);
        close("10u", 10e-6);
        close("10µ", 10e-6);
        close("10μ", 10e-6);
        close("33n", 33e-9);
        close("22p", 22e-12);
        close("1f", 1e-15);
        close("1e3k", 1e6);
    }

    #[test]
    fn units_after_the_suffix_are_ignored() {
        close("10kOhm", 10e3);
        close("100nF", 100e-9);
        close("5V", 5.0);
        close("1F", 1e-15); // femto, not farad
        close("3.3Volts", 3.3);
        close("2Ω", 2.0);
    }

    #[test]
    fn rejects_non_numbers() {
        for token in ["", "k", "abc", "1.2.3", "1k5", "{R}", "-", ".", "1e3.4"] {
            assert_eq!(parse_value(token), None, "`{token}` should not parse");
        }
    }
}
