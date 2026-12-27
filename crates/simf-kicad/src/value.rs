//! Values as people write them in KiCad, and the `Sim.Params` field.

/// What may stand after a number, or in place of its point, and what SPICE writes for it.
const PREFIXES: [(&str, &str); 14] = [
    ("Meg", "Meg"),
    ("meg", "Meg"),
    ("MEG", "Meg"),
    ("f", "f"),
    ("p", "p"),
    ("n", "n"),
    ("u", "u"),
    ("\u{b5}", "u"),  // the micro sign
    ("\u{3bc}", "u"), // the Greek letter
    ("m", "m"),
    ("k", "k"),
    ("K", "k"),
    ("M", "Meg"),
    ("G", "G"),
];

/// A value for SimF: `4k7` is `4.7k`, `1M` is `1Meg` (in KiCad `M` is mega, as people write
/// it; in SPICE it would be milli), `100nF50V` is `100n`. `None` if `text` is anything else than
/// one number with its unit, and perhaps a rating in volts: `5-20pF`, `1/4W`.
///
/// `units` is what may follow: the letters of the unit, in lower case (`f` for farads, `r` and
/// `ohm` for ohms).
pub(crate) fn value(text: &str, units: &[&str]) -> Option<String> {
    let text = text.trim();
    // `1,000`: a thousand, or one with three decimals?
    if let Some((whole, after)) = text.split_once(',')
        && whole.trim_start_matches('0').len() == whole.len()
        && after.chars().take_while(char::is_ascii_digit).count() == 3
    {
        return None;
    }
    // `4,7k`: a comma between digits is a decimal one.
    let text = text.replace(',', ".");
    let (sign, rest) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.strip_prefix('+').unwrap_or(&text)),
    };
    let digits = |s: &str| s.chars().take_while(char::is_ascii_digit).count();
    let whole = digits(rest);
    let (mut number, mut rest) = (rest[..whole].to_string(), &rest[whole..]);
    if let Some(after) = rest.strip_prefix('.') {
        let n = digits(after);
        if whole + n == 0 {
            return None;
        }
        number = format!("{}.{}", if whole == 0 { "0" } else { &number }, &after[..n]);
        rest = &after[n..];
    } else if whole > 0
        && let Some(after) = rest.strip_prefix(['e', 'E'])
        && let unsigned = after.trim_start_matches(['+', '-'])
        && digits(unsigned) > 0
        && after.len() - unsigned.len() <= 1
    {
        let n = after.len() - unsigned.len() + digits(unsigned);
        number = format!("{number}e{}", &after[..n]);
        rest = &after[n..];
    }
    let rest = rest.trim_start();
    let is_unit = |s: &str| {
        let word: String = s
            .chars()
            .take_while(|c| c.is_alphabetic())
            .collect::<String>()
            .to_lowercase();
        let after = s.trim_start_matches(char::is_alphabetic).trim();
        if word.is_empty() {
            return after.is_empty();
        }
        // `50V` of `100nF50V`.
        let rating = after.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
        let rated = rating.len() < after.len() && matches!(rating, "V" | "v");
        units.contains(&word.as_str()) && (after.is_empty() || rated)
    };
    // The unit alone, or in place of the point: `100R`, `4R7`.
    let split = |rest: &str| -> Option<(String, bool)> {
        let n = digits(rest);
        (n > 0 && !number.contains(['.', 'e']))
            .then(|| (rest[..n].to_string(), is_unit(&rest[n..])))
    };
    // `1UF`, `100NF`: of a capacitor or an inductor it can be nothing else.
    let capitals: &[(&str, &str)] = match units {
        FARADS | HENRIES => &[("U", "u"), ("N", "n"), ("P", "p")],
        _ => &[],
    };
    let mut found = None;
    for (written, suffix) in [("R", ""), ("r", ""), ("V", ""), ("F", ""), ("H", "")]
        .into_iter()
        // (`10MF` may be meant as micro; nobody has a megafarad.)
        .chain(
            PREFIXES
                .into_iter()
                .filter(|(p, _)| units != FARADS || *p != "M"),
        )
        .chain(capitals.iter().copied())
        // The number alone comes last: `4R7` is not 4 ohms.
        .chain([("", "")])
    {
        let Some(after) = rest.strip_prefix(written) else {
            continue;
        };
        if written.is_empty() {
            if !number.is_empty() && is_unit(after) {
                found = Some((number.clone(), suffix));
                break;
            }
            continue;
        }
        if let Some((decimals, true)) = split(after) {
            // `R47` is 0.47, but `F1` and `m5` are names.
            if number.is_empty() && !matches!(written, "R" | "r") {
                continue;
            }
            let units = if number.is_empty() { "0" } else { &number };
            found = Some((format!("{units}.{decimals}"), suffix));
            break;
        }
        if !number.is_empty() && !suffix.is_empty() && is_unit(after) {
            found = Some((number.clone(), suffix));
            break;
        }
    }
    let (number, suffix) = found?;
    Some(format!("{sign}{number}{suffix}"))
}

/// The one value in `text`: `10k 1%`, `100nF/50V`, `0402 10k`. `None` if it could be several
/// (`10k/22k`) or is a sum (`2 x 100n`).
pub(crate) fn value_in(text: &str, units: &[&str]) -> Option<String> {
    if let Some(v) = value(text, units) {
        return Some(v);
    }
    // A comma between two digits is a decimal one.
    let characters: Vec<char> = text.chars().collect();
    let digit = |k: Option<usize>| {
        k.and_then(|k| characters.get(k))
            .is_some_and(char::is_ascii_digit)
    };
    let spaced: String = characters
        .iter()
        .enumerate()
        .map(|(k, &c)| match c {
            '/' | '_' | ';' | '(' | ')' | '\u{b1}' => ' ',
            ',' if !(digit(k.checked_sub(1)) && digit(Some(k + 1))) => ' ',
            c => c,
        })
        .collect();
    let words: Vec<&str> = spaced.split_whitespace().collect();
    // `2 x 100n`, `2x 100n`, `100n x2`
    let times = |w: &&str| {
        let sign = ['x', 'X', '*', '\u{d7}'];
        let count = w
            .strip_prefix(sign)
            .or_else(|| w.strip_suffix(sign))
            .unwrap_or("-");
        count.chars().all(|c| c.is_ascii_digit())
    };
    if words.iter().any(times) {
        return None;
    }
    // With a unit, a prefix or an `R` it is surely a value; `0402` may be a size.
    let (mut sure, mut bare): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let mut k = 0;
    while k < words.len() {
        // `100 nF`
        let joined = words
            .get(k + 1)
            .filter(|next| next.chars().all(char::is_alphabetic))
            .and_then(|next| value(&format!("{}{next}", words[k]), units));
        let (found, into) = match joined {
            Some(v) => {
                k += 1;
                (Some(v), &mut sure)
            }
            None if words[k].contains(char::is_alphabetic) => (value(words[k], units), &mut sure),
            None => (value(words[k], units), &mut bare),
        };
        if let Some(v) = found
            && !into.contains(&v)
        {
            into.push(v);
        }
        k += 1;
    }
    let found = if sure.is_empty() { bare } else { sure };
    <[String; 1]>::try_from(found).ok().map(|[v]| v)
}

pub(crate) const OHMS: &[&str] = &["r", "ohm", "ohms", "\u{3c9}", "\u{2126}"];
pub(crate) const FARADS: &[&str] = &["f"];
pub(crate) const HENRIES: &[&str] = &["h"];
pub(crate) const VOLTS: &[&str] = &["v"];
/// Any unit: of a source's parameter.
pub(crate) const ANY: &[&str] = &["v", "a", "s", "hz", "f", "h", "ohm", "\u{3c9}", "\u{2126}"];

/// The number of a supply's name: `+3V3` is 3.3, `-12V` is -12, `+5VA` is 5.
pub(crate) fn supply_volts(name: &str) -> Option<f64> {
    let (sign, rest) = match name.chars().next()? {
        '+' => (1.0, &name[1..]),
        '-' => (-1.0, &name[1..]),
        _ => (1.0, name),
    };
    let upper = rest.to_ascii_uppercase();
    let upper = upper.strip_prefix('P').unwrap_or(&upper); // `P3V3`
    let (whole, after) = upper.split_once('V')?;
    let whole: f64 = (!whole.is_empty()).then(|| whole.parse().ok())??;
    let decimals: String = after.chars().take_while(char::is_ascii_digit).collect();
    let volts = if decimals.is_empty() {
        whole
    } else {
        format!("{whole}.{decimals}").parse().ok()?
    };
    (volts.is_finite() && volts.abs() < 1e6).then_some(sign * volts)
}

/// The `name=value` pairs of a `Sim.Params` field. A value with spaces is in quotes.
pub(crate) fn parameters(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = text.trim_start();
    while let Some((name, after)) = rest.split_once('=') {
        let name = name.split_whitespace().last().unwrap_or("").to_lowercase();
        let after = after.trim_start();
        let (value, next) = match after.chars().next() {
            Some(q @ ('"' | '\'')) => after[1..].split_once(q).unwrap_or((&after[1..], "")),
            _ => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        found.push((name, value.to_string()));
        rest = next.trim_start();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_as_people_write_them() {
        for (text, units, want) in [
            ("4k7", OHMS, "4.7k"),
            ("10K", OHMS, "10k"),
            ("1M", OHMS, "1Meg"),
            ("2M2", OHMS, "2.2Meg"),
            ("100R", OHMS, "100"),
            ("4R7", OHMS, "4.7"),
            ("R47", OHMS, "0.47"),
            ("47", OHMS, "47"),
            ("4.7 k\u{3a9}", OHMS, "4.7k"),
            ("4,7k", OHMS, "4.7k"),
            ("5m", OHMS, "5m"),
            ("100nF", FARADS, "100n"),
            ("100n", FARADS, "100n"),
            ("4n7", FARADS, "4.7n"),
            ("10\u{b5}F", FARADS, "10u"),
            ("1F", FARADS, "1"),
            ("100nF50V", FARADS, "100n"),
            ("4F7", FARADS, "4.7"),
            ("1UF", FARADS, "1u"),
            ("100NH", HENRIES, "100n"),
            (".1uF", FARADS, "0.1u"),
            ("1e-6", FARADS, "1e-6"),
            ("10uH", HENRIES, "10u"),
            ("12V", VOLTS, "12"),
            ("-0.5", VOLTS, "-0.5"),
            ("5V1", VOLTS, "5.1"),
            ("10G", ANY, "10G"),
            ("100M", ANY, "100Meg"),
        ] {
            assert_eq!(value(text, units).as_deref(), Some(want), "{text}");
        }
        for text in [
            "",
            "~",
            "DNP",
            "F1",
            "m5",
            ".",
            "10x",
            "1N4148",
            "${SIM.PARAMS}",
            "k",
            "1/4W",
            "5%",
            "10k 1%",
            "1,000",
        ] {
            assert_eq!(value(text, OHMS), None, "{text}");
        }
        for (text, units, want) in [
            ("10k 1%", OHMS, "10k"),
            ("10k,1%", OHMS, "10k"),
            ("100nF/50V", FARADS, "100n"),
            ("100 nF 50V", FARADS, "100n"),
            ("R_4k7_0402", OHMS, "4.7k"),
            ("1/4W 10k", OHMS, "10k"),
            ("5% 4k7", OHMS, "4.7k"),
            ("0402 10k", OHMS, "10k"),
            ("0603 100n", FARADS, "100n"),
            ("100 1%", OHMS, "100"),
            ("18650 3.7V", VOLTS, "3.7"),
            ("BZX79 5V1 500mW", VOLTS, "5.1"),
        ] {
            assert_eq!(value_in(text, units).as_deref(), Some(want), "{text}");
        }
        for (text, units) in [
            ("5-20pF", FARADS),
            ("2 x 100n", FARADS),
            ("2x100n", FARADS),
            ("2x 100n", FARADS),
            ("100nF (x2)", FARADS),
            ("2x 10k", OHMS),
            ("10MF", FARADS),
            ("10k/22k", OHMS),
            ("0402 100", OHMS),
            ("1N4733A", VOLTS),
            ("1N4733", VOLTS),
        ] {
            assert_eq!(value_in(text, units), None, "{text}");
        }
    }

    #[test]
    fn a_supply_s_name_gives_its_voltage() {
        for (name, volts) in [
            ("+5V", 5.0),
            ("+3V3", 3.3),
            ("+3.3V", 3.3),
            ("-12V", -12.0),
            ("+1V35", 1.35),
            ("+5VA", 5.0),
            ("P3V3", 3.3),
            ("5V", 5.0),
        ] {
            assert_eq!(supply_volts(name), Some(volts), "{name}");
        }
        for name in ["VCC", "VDD", "V", "+BATT", "", "+", "\u{e9}V"] {
            assert_eq!(supply_volts(name), None, "{name}");
        }
    }

    #[test]
    fn parameters_are_split_with_their_quotes() {
        assert_eq!(
            parameters("dc=0 ampl=1 pwl=\"0 0 1m 5\" r='a > 1'"),
            [
                ("dc", "0"),
                ("ampl", "1"),
                ("pwl", "0 0 1m 5"),
                ("r", "a > 1")
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        assert!(parameters("nothing").is_empty());
    }
}
