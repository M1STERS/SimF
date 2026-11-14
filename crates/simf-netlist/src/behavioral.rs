//! Behavioral source lines: `B` with `V=` or `I=`, and `E`/`G` with `VALUE=` or
//! `TABLE`.
//!
//! These lines are read during elaboration, not with the other elements, because their
//! formulas must stay formulas: the `{...}` of other lines are replaced by numbers
//! before those lines are parsed.

use simf_expr::{Draws, Names, formula, parse_value};

use crate::ast::{ElementKind, PolyOutput};
use crate::elaborate::split_assignments;
use crate::parser::tokenize;

/// Whether the line with these tokens is a behavioral source.
pub(crate) fn is_behavioral(tokens: &[String]) -> bool {
    let Some(first) = tokens.first().and_then(|t| t.chars().next()) else {
        return false;
    };
    match first.to_ascii_lowercase() {
        'b' => true,
        'e' | 'g' => tokens.get(3).is_some_and(|keyword| {
            ["value", "table", "laplace", "freq"]
                .iter()
                .any(|k| keyword.eq_ignore_ascii_case(k))
        }),
        _ => false,
    }
}

/// Parses a behavioral source line into its name and element. Its formula is folded
/// with the parameters of `names`; random functions draw from `draws`.
pub(crate) fn parse(
    text: &str,
    names: &dyn Names,
    draws: &Draws,
) -> Result<(String, ElementKind), String> {
    let letter = text
        .trim_start()
        .chars()
        .next()
        .map(|c| c.to_ascii_lowercase());
    if letter == Some('b') {
        source(text, names, draws)
    } else {
        controlled(text, names, draws)
    }
}

/// `Bname n+ n- V=formula` or `Bname n+ n- I=formula`.
fn source(text: &str, names: &dyn Names, draws: &Draws) -> Result<(String, ElementKind), String> {
    const FORM: &str =
        "expected `V=` or `I=` and a formula: `Bname n+ n- V=formula` or `Bname n+ n- I=formula`";
    let (head, assignments) = split_assignments(text)?;
    let (name, p, n) = head_fields(head, "Bname n+ n- V=formula")?;
    let kind_of = |key: &str| {
        if key.eq_ignore_ascii_case("v") {
            Some(PolyOutput::Voltage)
        } else if key.eq_ignore_ascii_case("i") {
            Some(PolyOutput::Current)
        } else {
            None
        }
    };
    let mut found = None;
    for (key, value) in &assignments {
        match (kind_of(key), &found) {
            (Some(_), Some(_)) => {
                return Err("a behavioral source has one formula, `V=` or `I=`".into());
            }
            (Some(kind), None) => found = Some((kind, value)),
            (None, _) => {}
        }
    }
    let Some((output, expression)) = found else {
        return Err(FORM.into());
    };
    if let Some((key, _)) = assignments.iter().find(|(key, _)| kind_of(key).is_none()) {
        return Err(format!(
            "`{key}` is not supported on behavioral sources yet"
        ));
    }
    let formula =
        formula(expression, names, draws, &[]).map_err(|e| format!("`{expression}`: {e}"))?;
    Ok((
        name,
        ElementKind::Behavioral {
            p,
            n,
            output,
            formula,
        },
    ))
}

/// `Ename n+ n- VALUE={formula}` or `Ename n+ n- TABLE {formula} = (x1,y1) (x2,y2) ...`,
/// and the same with `G`.
fn controlled(
    text: &str,
    names: &dyn Names,
    draws: &Draws,
) -> Result<(String, ElementKind), String> {
    let tokens = tokenize(text);
    let letter = text.trim_start().chars().next().unwrap_or('E');
    let output = if letter.eq_ignore_ascii_case(&'e') {
        PolyOutput::Voltage
    } else {
        PolyOutput::Current
    };
    let keyword = tokens.get(3).map(|k| k.to_ascii_lowercase());
    if let Some(other @ ("laplace" | "freq")) = keyword.as_deref() {
        return Err(format!(
            "`{}` controlled sources are not supported yet",
            other.to_ascii_uppercase()
        ));
    }
    let (name, p, n, expression) = if keyword.as_deref() == Some("value") {
        let (head, assignments) = split_assignments(text)?;
        let form = format!(
            "{}name n+ n- VALUE={{formula}}",
            letter.to_ascii_uppercase()
        );
        let (name, p, n) = head_fields(head, &form)?;
        let [(key, value)] = assignments.as_slice() else {
            return Err(format!("expected `{form}`"));
        };
        if !key.eq_ignore_ascii_case("value") {
            return Err(format!("expected `{form}`"));
        }
        (name, p, n, value.clone())
    } else {
        table(text, &tokens, letter, names, draws)?
    };
    let formula =
        formula(&expression, names, draws, &[]).map_err(|e| format!("`{expression}`: {e}"))?;
    Ok((
        name,
        ElementKind::Behavioral {
            p,
            n,
            output,
            formula,
        },
    ))
}

/// The fields of a `TABLE` line, with the formula written as a call of `table`.
fn table(
    text: &str,
    tokens: &[String],
    letter: char,
    names: &dyn Names,
    draws: &Draws,
) -> Result<(String, String, String, String), String> {
    let form = format!(
        "expected `{}name n+ n- TABLE {{expression}} = (x1,y1) (x2,y2) ...`",
        letter.to_ascii_uppercase()
    );
    let [name, p, n, ..] = tokens else {
        return Err(form);
    };
    // The text after the name, the two nodes and the keyword: `{expression} = points`.
    let mut rest = text.trim_start();
    for _ in 0..3 {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        rest = rest[end..].trim_start();
    }
    let keyword = "table".len();
    if !rest
        .get(..keyword)
        .is_some_and(|k| k.eq_ignore_ascii_case("table"))
    {
        return Err(form);
    }
    let rest = rest[keyword..].trim_start();
    let Some(inner) = rest.strip_prefix('{') else {
        return Err(form);
    };
    let mut depth = 1usize;
    let mut end = None;
    for (i, c) in inner.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(end) = end else {
        return Err(form);
    };
    let expression = &inner[..end];
    let Some(points) = inner[end + 1..].trim_start().strip_prefix('=') else {
        return Err(form);
    };
    let mut values = Vec::new();
    for token in points.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',')) {
        if token.is_empty() {
            continue;
        }
        let value = match parse_value(token) {
            Some(v) => v,
            None => simf_expr::evaluate(token, names, draws)
                .map_err(|e| format!("`TABLE` point `{token}`: {e}"))?,
        };
        values.push(value);
    }
    if values.is_empty() || values.len() % 2 != 0 {
        return Err(format!(
            "`TABLE` needs pairs of points (x1,y1) (x2,y2) ..., got {} numbers",
            values.len()
        ));
    }
    let points: Vec<String> = values.iter().map(|v| format!("{v:e}")).collect();
    Ok((
        name.clone(),
        p.clone(),
        n.clone(),
        format!("table({expression}, {})", points.join(", ")),
    ))
}

/// The name and the two nodes of `head`.
fn head_fields(head: &str, form: &str) -> Result<(String, String, String), String> {
    match tokenize(head).as_slice() {
        [name, p, n] => Ok((name.clone(), p.clone(), n.clone())),
        _ => Err(format!("expected `{form}`")),
    }
}
