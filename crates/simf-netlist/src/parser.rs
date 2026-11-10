use simf_core::DcSweep;

use crate::ast::{Analysis, AnalysisCommand, Element, ElementKind, Netlist, OptionEntry};
use crate::value::parse_value;

/// A syntax error, or a feature the parser does not support yet.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {message}")]
pub struct ParseError {
    /// Line number (1-based) where the problem is.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

impl ParseError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

/// One logical line: a physical line plus its `+` continuation lines.
struct Line {
    number: usize,
    tokens: Vec<String>,
}

/// Parses an LTspice-flavored SPICE netlist.
///
/// As in SPICE, the first line is the title and is never parsed as a statement.
/// Lines starting with `*` are comments, `;` starts an inline comment, a line starting
/// with `+` continues the previous one, and parsing stops at `.end`. Everything is
/// case-insensitive.
pub fn parse(source: &str) -> Result<Netlist, ParseError> {
    let mut physical = source.lines().enumerate();
    let title = physical
        .next()
        .map(|(_, line)| line.trim().trim_start_matches('*').trim().to_string())
        .unwrap_or_default();

    let mut lines: Vec<Line> = Vec::new();
    for (index, raw) in physical {
        let number = index + 1;
        let text = raw.split(';').next().unwrap_or_default().trim();
        if text.is_empty() || text.starts_with('*') {
            continue;
        }
        if let Some(continued) = text.strip_prefix('+') {
            let last = lines.last_mut().ok_or_else(|| {
                ParseError::new(number, "continuation line `+` has no line to continue")
            })?;
            last.tokens.extend(tokenize(continued));
        } else {
            lines.push(Line {
                number,
                tokens: tokenize(text),
            });
        }
    }

    let mut netlist = Netlist {
        title,
        elements: Vec::new(),
        analyses: Vec::new(),
        options: Vec::new(),
    };
    for line in lines.iter().filter(|l| !l.tokens.is_empty()) {
        let first = line.tokens[0].to_ascii_lowercase();
        if first == ".end" {
            break;
        }
        if first.starts_with('.') {
            parse_command(&first, line, &mut netlist)?;
        } else {
            netlist.elements.push(parse_element(line)?);
        }
    }
    Ok(netlist)
}

/// Splits on whitespace and commas, and makes `(`, `)` and `=` separate tokens.
fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if c.is_whitespace() || c == ',' {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else if matches!(c, '(' | ')' | '=') {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            tokens.push(c.to_string());
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn number(line: &Line, token: &str, what: &str) -> Result<f64, ParseError> {
    parse_value(token).ok_or_else(|| {
        let hint = if token.starts_with('{') {
            " (parameter expressions are not supported yet; they arrive with .param in Phase 3)"
        } else {
            ""
        };
        ParseError::new(
            line.number,
            format!("expected a number for the {what}, found `{token}`{hint}"),
        )
    })
}

fn unsupported(line: &Line, what: &str) -> ParseError {
    ParseError::new(line.number, format!("{what} not supported yet"))
}

/// Checks the token count of a fixed-format element line.
fn expect_tokens(line: &Line, count: usize, form: &str) -> Result<(), ParseError> {
    match line.tokens.len().cmp(&count) {
        std::cmp::Ordering::Equal => Ok(()),
        std::cmp::Ordering::Less => Err(ParseError::new(
            line.number,
            format!("too few fields; expected `{form}`"),
        )),
        std::cmp::Ordering::Greater => Err(ParseError::new(
            line.number,
            format!(
                "unexpected `{}` after `{form}`",
                line.tokens[count..].join(" ")
            ),
        )),
    }
}

fn parse_element(line: &Line) -> Result<Element, ParseError> {
    let t = &line.tokens;
    let name = t[0].clone();
    let letter = name
        .chars()
        .next()
        .map(|c| c.to_ascii_lowercase())
        .unwrap_or_default();
    let node = |i: usize| t[i].clone();

    let kind = match letter {
        'r' => {
            // `R1 a b 1k` or `R1 a b R=1k`
            let value = match t.get(3..).unwrap_or_default() {
                [v] => v,
                [key, eq, v] if key.eq_ignore_ascii_case("r") && eq == "=" => v,
                [] => {
                    return Err(ParseError::new(
                        line.number,
                        "too few fields; expected `Rname n+ n- value`",
                    ));
                }
                [_, extra @ ..] => {
                    return Err(unsupported(
                        line,
                        &format!("resistor parameters `{}` are", extra.join(" ")),
                    ));
                }
            };
            ElementKind::Resistor {
                p: node(1),
                n: node(2),
                resistance: number(line, value, "resistance")?,
            }
        }
        'v' | 'i' => {
            if t.len() < 3 {
                return Err(ParseError::new(
                    line.number,
                    format!(
                        "too few fields; expected `{}name n+ n- [DC] value`",
                        letter.to_ascii_uppercase()
                    ),
                ));
            }
            let dc = parse_source_value(line, &t[3..])?;
            if letter == 'v' {
                ElementKind::VoltageSource {
                    p: node(1),
                    n: node(2),
                    dc,
                }
            } else {
                ElementKind::CurrentSource {
                    p: node(1),
                    n: node(2),
                    dc,
                }
            }
        }
        'e' | 'g' => {
            let form = format!("{}name n+ n- nc+ nc- value", letter.to_ascii_uppercase());
            if let Some(keyword) = t.get(3).filter(|k| is_behavioral_keyword(k)) {
                return Err(unsupported(
                    line,
                    &format!("`{keyword}` controlled sources are"),
                ));
            }
            expect_tokens(line, 6, &form)?;
            let value = number(line, &t[5], "gain")?;
            if letter == 'e' {
                ElementKind::Vcvs {
                    p: node(1),
                    n: node(2),
                    cp: node(3),
                    cn: node(4),
                    gain: value,
                }
            } else {
                ElementKind::Vccs {
                    p: node(1),
                    n: node(2),
                    cp: node(3),
                    cn: node(4),
                    gm: value,
                }
            }
        }
        'f' | 'h' => {
            let form = format!("{}name n+ n- Vcontrol value", letter.to_ascii_uppercase());
            if let Some(keyword) = t.get(3).filter(|k| is_behavioral_keyword(k)) {
                return Err(unsupported(
                    line,
                    &format!("`{keyword}` controlled sources are"),
                ));
            }
            expect_tokens(line, 5, &form)?;
            let value = number(line, &t[4], "gain")?;
            if letter == 'f' {
                ElementKind::Cccs {
                    p: node(1),
                    n: node(2),
                    control: node(3),
                    gain: value,
                }
            } else {
                ElementKind::Ccvs {
                    p: node(1),
                    n: node(2),
                    control: node(3),
                    transresistance: value,
                }
            }
        }
        'c' | 'l' | 'k' => {
            return Err(unsupported(
                line,
                "capacitors, inductors and coupled inductors arrive with transient analysis (Phase 2); they are",
            ));
        }
        'd' | 'q' | 'm' | 'j' | 'z' => {
            return Err(unsupported(
                line,
                "semiconductor devices arrive in Phase 3; they are",
            ));
        }
        's' | 'w' => return Err(unsupported(line, "switches arrive in Phase 3; they are")),
        'x' => return Err(unsupported(line, "subcircuits arrive in Phase 3; they are")),
        'b' => {
            return Err(unsupported(
                line,
                "behavioral sources arrive in Phase 5; they are",
            ));
        }
        't' | 'o' | 'u' => return Err(unsupported(line, "transmission lines are")),
        'a' => {
            return Err(unsupported(
                line,
                "digital (A) devices arrive in Phase 6; they are",
            ));
        }
        _ => {
            return Err(ParseError::new(
                line.number,
                format!("`{name}` is not a known element type"),
            ));
        }
    };
    Ok(Element {
        line: line.number,
        name,
        kind,
    })
}

fn is_behavioral_keyword(token: &str) -> bool {
    ["value", "poly", "table", "laplace", "freq"]
        .iter()
        .any(|k| token.eq_ignore_ascii_case(k))
}

/// Source values: nothing (0), `value`, or `DC value`.
fn parse_source_value(line: &Line, rest: &[String]) -> Result<f64, ParseError> {
    let rest = match rest.first() {
        Some(first) if first.eq_ignore_ascii_case("dc") => &rest[1..],
        _ => rest,
    };
    let (dc, rest) = match rest.first() {
        Some(token) if parse_value(token).is_some() => {
            (number(line, token, "source value")?, &rest[1..])
        }
        _ => (0.0, rest),
    };
    if let Some(next) = rest.first() {
        let lower = next.to_ascii_lowercase();
        let what = match lower.as_str() {
            "pulse" | "sin" | "exp" | "pwl" | "sffm" => {
                format!("`{next}` waveforms arrive with transient analysis (Phase 2); they are")
            }
            "ac" => "AC source values arrive with AC analysis (Phase 3); they are".to_string(),
            _ => format!("source parameter `{next}` is"),
        };
        return Err(unsupported(line, &what));
    }
    Ok(dc)
}

fn parse_command(command: &str, line: &Line, netlist: &mut Netlist) -> Result<(), ParseError> {
    let t = &line.tokens;
    match command {
        ".op" => {
            if t.len() > 1 {
                return Err(ParseError::new(
                    line.number,
                    format!("unexpected `{}` after .op", t[1..].join(" ")),
                ));
            }
            netlist.analyses.push(Analysis {
                line: line.number,
                command: AnalysisCommand::Op,
            });
        }
        ".dc" => {
            let mut args = &t[1..];
            if args.first().is_some_and(|a| a.eq_ignore_ascii_case("lin")) {
                args = &args[1..];
            }
            match args.len() {
                4 => {}
                8 => return Err(unsupported(line, "nested DC sweeps are")),
                _ => {
                    return Err(ParseError::new(
                        line.number,
                        "expected `.dc SOURCE start stop step`",
                    ));
                }
            }
            if ["oct", "dec"]
                .iter()
                .any(|k| args[0].eq_ignore_ascii_case(k))
            {
                return Err(unsupported(line, "logarithmic DC sweeps are"));
            }
            netlist.analyses.push(Analysis {
                line: line.number,
                command: AnalysisCommand::Dc(DcSweep {
                    source: args[0].clone(),
                    start: number(line, &args[1], "sweep start")?,
                    stop: number(line, &args[2], "sweep stop")?,
                    step: number(line, &args[3], "sweep step")?,
                }),
            });
        }
        ".options" | ".option" | ".opt" | ".opts" => {
            let mut rest = &t[1..];
            while let Some(name) = rest.first() {
                if rest.get(1).is_some_and(|eq| eq == "=") {
                    let value = rest.get(2).ok_or_else(|| {
                        ParseError::new(
                            line.number,
                            format!("option `{name}` has no value after `=`"),
                        )
                    })?;
                    netlist.options.push(OptionEntry {
                        line: line.number,
                        name: name.to_ascii_lowercase(),
                        value: Some(value.clone()),
                    });
                    rest = &rest[3..];
                } else {
                    netlist.options.push(OptionEntry {
                        line: line.number,
                        name: name.to_ascii_lowercase(),
                        value: None,
                    });
                    rest = &rest[1..];
                }
            }
        }
        ".title" => netlist.title = t[1..].join(" "),
        // LTspice writes this into netlists exported from schematics; it has no effect.
        ".backanno" => {}
        ".tran" | ".ic" | ".nodeset" => {
            return Err(unsupported(
                line,
                &format!("`{command}` arrives with transient analysis (Phase 2) and is"),
            ));
        }
        ".ac" | ".noise" | ".tf" => {
            return Err(unsupported(
                line,
                &format!("`{command}` arrives with AC analysis (Phase 3) and is"),
            ));
        }
        ".model" | ".subckt" | ".ends" | ".param" | ".include" | ".inc" | ".lib" | ".func"
        | ".global" => {
            return Err(unsupported(
                line,
                &format!("`{command}` arrives in Phase 3 and is"),
            ));
        }
        ".step" | ".meas" | ".measure" | ".four" | ".temp" | ".save" => {
            return Err(unsupported(line, &format!("`{command}` is")));
        }
        _ => {
            return Err(ParseError::new(
                line.number,
                format!("`{}` is not a known command", t[0]),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(netlist: &Netlist, i: usize) -> &ElementKind {
        &netlist.elements[i].kind
    }

    #[test]
    fn divider_with_comments_and_continuations() {
        let src = "Voltage divider\n\
                   * a comment line\n\
                   V1 in 0 DC 10 ; inline comment\n\
                   R1 in out\n\
                   + 1k\n\
                   r2 OUT 0 R=2k\n\
                   .op\n\
                   .options plotwinsize=0 numdgt=15 noopiter\n\
                   .end\n\
                   R99 this is ignored after .end\n";
        let n = parse(src).unwrap();
        assert_eq!(n.title, "Voltage divider");
        assert_eq!(n.elements.len(), 3);
        assert_eq!(
            element(&n, 0),
            &ElementKind::VoltageSource {
                p: "in".into(),
                n: "0".into(),
                dc: 10.0
            }
        );
        assert_eq!(
            element(&n, 1),
            &ElementKind::Resistor {
                p: "in".into(),
                n: "out".into(),
                resistance: 1e3
            }
        );
        assert_eq!(n.elements[1].line, 4);
        assert_eq!(
            element(&n, 2),
            &ElementKind::Resistor {
                p: "OUT".into(),
                n: "0".into(),
                resistance: 2e3
            }
        );
        assert_eq!(
            n.analyses,
            vec![Analysis {
                line: 7,
                command: AnalysisCommand::Op
            }]
        );
        let names: Vec<_> = n
            .options
            .iter()
            .map(|o| (o.name.as_str(), o.value.as_deref()))
            .collect();
        assert_eq!(
            names,
            vec![
                ("plotwinsize", Some("0")),
                ("numdgt", Some("15")),
                ("noopiter", None)
            ]
        );
    }

    #[test]
    fn first_line_is_always_the_title() {
        let n = parse("R1 a 0 1k\nV1 a 0 1\n.op\n").unwrap();
        assert_eq!(n.title, "R1 a 0 1k");
        assert_eq!(n.elements.len(), 1);
    }

    #[test]
    fn sources_default_to_zero() {
        let n = parse("t\nV1 a 0\nI1 0 a dc 2m\n").unwrap();
        assert_eq!(
            element(&n, 0),
            &ElementKind::VoltageSource {
                p: "a".into(),
                n: "0".into(),
                dc: 0.0
            }
        );
        assert_eq!(
            element(&n, 1),
            &ElementKind::CurrentSource {
                p: "0".into(),
                n: "a".into(),
                dc: 2e-3
            }
        );
    }

    #[test]
    fn controlled_sources() {
        let n = parse("t\nE1 o 0 a b 10\nG1 o 0 a b 1m\nF1 o 0 Vs 2\nH1 o 0 Vs 1k\n").unwrap();
        assert!(matches!(element(&n, 0), ElementKind::Vcvs { gain, .. } if *gain == 10.0));
        assert!(matches!(element(&n, 1), ElementKind::Vccs { gm, .. } if *gm == 1e-3));
        assert!(matches!(element(&n, 2), ElementKind::Cccs { control, .. } if control == "Vs"));
        assert!(
            matches!(element(&n, 3), ElementKind::Ccvs { transresistance, .. } if *transresistance == 1e3)
        );
    }

    #[test]
    fn dc_sweep() {
        let n = parse("t\n.dc V1 0 5 0.5\n.dc lin I1 1m 0 -0.1m\n").unwrap();
        assert_eq!(
            n.analyses[0].command,
            AnalysisCommand::Dc(DcSweep {
                source: "V1".into(),
                start: 0.0,
                stop: 5.0,
                step: 0.5
            })
        );
        assert!(
            matches!(&n.analyses[1].command, AnalysisCommand::Dc(s) if s.source == "I1" && s.step == -1e-4)
        );
    }

    #[test]
    fn errors_point_at_the_line() {
        let cases = [
            ("t\nR1 a 0\n", 2, "too few fields"),
            ("t\nR1 a 0 abc\n", 2, "expected a number"),
            ("t\n\nR1 a 0 {R}\n", 3, "parameter expressions"),
            ("t\nR1 a 0 1k tc1=0.1\n", 2, "resistor parameters"),
            ("t\nC1 a 0 1u\n", 2, "Phase 2"),
            ("t\nV1 a 0 PULSE(0 1 0 1n 1n 1 2)\n", 2, "Phase 2"),
            ("t\nV1 a 0 AC 1\n", 2, "Phase 3"),
            (
                "t\nE1 a 0 value={V(b)*2}\n",
                2,
                "`value` controlled sources",
            ),
            ("t\nE1 a 0 b 0\n", 2, "too few fields"),
            ("t\nE1 a 0 b 0 1 2\n", 2, "unexpected `2`"),
            ("t\n.tran 1m\n", 2, "Phase 2"),
            ("t\n.dc V1 0 5\n", 2, "expected `.dc"),
            ("t\n.frobnicate\n", 2, "not a known command"),
            ("t\n+ 1k\n", 2, "no line to continue"),
            ("t\n%x a b\n", 2, "not a known element"),
        ];
        for (src, line, needle) in cases {
            let err = parse(src).unwrap_err();
            assert_eq!(err.line, line, "{src:?}: {err}");
            assert!(
                err.message.contains(needle),
                "{src:?}: `{err}` should mention `{needle}`"
            );
        }
    }

    #[test]
    fn crlf_line_endings() {
        let n = parse("title\r\nR1 a 0 1k\r\nV1 a 0 1\r\n.op\r\n").unwrap();
        assert_eq!(n.elements.len(), 2);
    }
}
