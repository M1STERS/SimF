use simf_core::{DcSweep, Transient};

use crate::ast::{
    Analysis, AnalysisCommand, Element, ElementKind, InitialCondition, InitialTarget, ModelDef,
    Netlist, OptionEntry, SourceSpec, SwitchControl, WaveformSpec,
};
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
        initial_conditions: Vec::new(),
        nodesets: Vec::new(),
        models: Vec::new(),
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

/// Splits on whitespace and commas, and makes `(`, `)` and `=` separate tokens. Text in
/// double quotes is one token, without the quotes (such as `mfg="Central Semi"`).
fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in text.chars() {
        if c == '"' {
            // A closing quote ends a token even if it is empty (`mfg=""`).
            if quoted || !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            quoted = !quoted;
        } else if quoted {
            current.push(c);
        } else if c.is_whitespace() || c == ',' {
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
            " (parameter expressions are not supported yet; they arrive with .param in Phase 3c)"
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

/// Reads `key=value` pairs. Keys are lowercased.
fn parameters<'a>(line: &Line, tokens: &'a [String]) -> Result<Vec<(String, &'a str)>, ParseError> {
    let mut out = Vec::new();
    let mut rest = tokens;
    while !rest.is_empty() {
        match rest {
            [key, eq, value, tail @ ..] if eq == "=" => {
                out.push((key.to_ascii_lowercase(), value.as_str()));
                rest = tail;
            }
            [other, ..] => {
                return Err(ParseError::new(
                    line.number,
                    format!("expected `name=value`, found `{other}`"),
                ));
            }
            [] => unreachable!(),
        }
    }
    Ok(out)
}

/// Device parameters that only describe the part (ratings, manufacturer, part number)
/// and do not affect the simulation in LTspice either.
fn is_part_information(key: &str) -> bool {
    matches!(key, "v" | "irms" | "ipk" | "mfg" | "pn" | "type")
}

fn is_zero(value: &str) -> bool {
    parse_value(value) == Some(0.0)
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
        'c' => {
            if t.len() < 4 {
                return Err(ParseError::new(
                    line.number,
                    "too few fields; expected `Cname n+ n- value [ic=v]`",
                ));
            }
            let capacitance = number(line, &t[3], "capacitance")?;
            let mut ic = None;
            for (key, value) in parameters(line, &t[4..])? {
                match key.as_str() {
                    "ic" => ic = Some(number(line, value, "initial voltage")?),
                    "rser" | "lser" | "cpar" if is_zero(value) => {}
                    k if is_part_information(k) => {}
                    _ => {
                        return Err(unsupported(
                            line,
                            &format!("capacitor parameter `{key}` is"),
                        ));
                    }
                }
            }
            ElementKind::Capacitor {
                p: node(1),
                n: node(2),
                capacitance,
                ic,
            }
        }
        'l' => {
            if t.len() < 4 {
                return Err(ParseError::new(
                    line.number,
                    "too few fields; expected `Lname n+ n- value [ic=i] [Rser=r]`",
                ));
            }
            let inductance = number(line, &t[3], "inductance")?;
            let (mut ic, mut rser) = (None, None);
            for (key, value) in parameters(line, &t[4..])? {
                match key.as_str() {
                    "ic" => ic = Some(number(line, value, "initial current")?),
                    "rser" => rser = Some(number(line, value, "series resistance")?),
                    "cpar" if is_zero(value) => {}
                    k if is_part_information(k) => {}
                    _ => {
                        return Err(unsupported(line, &format!("inductor parameter `{key}` is")));
                    }
                }
            }
            ElementKind::Inductor {
                p: node(1),
                n: node(2),
                inductance,
                ic,
                rser,
            }
        }
        'k' => {
            if t.len() < 4 {
                return Err(ParseError::new(
                    line.number,
                    "too few fields; expected `Kname L1 L2 [L3...] coefficient`",
                ));
            }
            let inductors = t[1..t.len() - 1].to_vec();
            if let Some(other) = inductors
                .iter()
                .find(|n| !n.to_ascii_lowercase().starts_with('l'))
            {
                return Err(ParseError::new(
                    line.number,
                    format!("`{other}` is not an inductor name; K couples inductors (L...)"),
                ));
            }
            ElementKind::Coupling {
                inductors,
                k: number(line, &t[t.len() - 1], "coupling coefficient")?,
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
            let value = parse_source_value(line, &t[3..])?;
            if letter == 'v' {
                ElementKind::VoltageSource {
                    p: node(1),
                    n: node(2),
                    value,
                }
            } else {
                ElementKind::CurrentSource {
                    p: node(1),
                    n: node(2),
                    value,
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
        'd' => parse_diode(line)?,
        'q' => parse_bjt(line)?,
        'm' => parse_mosfet(line)?,
        'j' | 'z' => return Err(unsupported(line, "JFETs and MESFETs are")),
        's' | 'w' => parse_switch(line, letter == 'w')?,
        'x' => {
            return Err(unsupported(
                line,
                "subcircuits arrive in Phase 3c; they are",
            ));
        }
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

/// `Dname anode cathode model [area] [off]`, also with `area=value`.
fn parse_diode(line: &Line) -> Result<ElementKind, ParseError> {
    let t = &line.tokens;
    if t.len() < 4 {
        return Err(ParseError::new(
            line.number,
            "too few fields; expected `Dname anode cathode model [area] [off]`",
        ));
    }
    let (mut area, mut off) = (None, false);
    let mut rest = &t[4..];
    while let Some(token) = rest.first() {
        let key = token.to_ascii_lowercase();
        let assigned = rest.get(1).is_some_and(|eq| eq == "=");
        if key == "off" && !assigned {
            off = true;
            rest = &rest[1..];
        } else if key == "area" && assigned {
            let value = rest
                .get(2)
                .ok_or_else(|| ParseError::new(line.number, "`area=` needs a value"))?;
            area = Some(number(line, value, "area")?);
            rest = &rest[3..];
        } else if assigned {
            return Err(unsupported(line, &format!("diode parameter `{key}` is")));
        } else if area.is_none() && parse_value(token).is_some() {
            area = Some(number(line, token, "area")?);
            rest = &rest[1..];
        } else {
            return Err(ParseError::new(
                line.number,
                format!("unexpected `{token}`; expected `Dname anode cathode model [area] [off]`"),
            ));
        }
    }
    Ok(ElementKind::Diode {
        p: t[1].clone(),
        n: t[2].clone(),
        model: t[3].clone(),
        area: area.unwrap_or(1.0),
        off,
    })
}

/// `Sname p n cp cn model [on|off]` or (`current`) `Wname p n Vcontrol model [on|off]`.
fn parse_switch(line: &Line, current: bool) -> Result<ElementKind, ParseError> {
    let t = &line.tokens;
    let (nodes, form) = if current {
        (3, "Wname n+ n- Vcontrol model [on|off]")
    } else {
        (4, "Sname n+ n- nc+ nc- model [on|off]")
    };
    if t.len() < nodes + 2 || t.len() > nodes + 3 {
        return Err(ParseError::new(line.number, format!("expected `{form}`")));
    }
    let on = match t.get(nodes + 2).map(|s| s.to_ascii_lowercase()).as_deref() {
        None | Some("off") => false,
        Some("on") => true,
        Some(other) => {
            return Err(ParseError::new(
                line.number,
                format!("unexpected `{other}`; expected `{form}`"),
            ));
        }
    };
    let control = if current {
        SwitchControl::Current(t[3].clone())
    } else {
        SwitchControl::Voltage {
            p: t[3].clone(),
            n: t[4].clone(),
        }
    };
    Ok(ElementKind::Switch {
        p: t[1].clone(),
        n: t[2].clone(),
        control,
        model: t[nodes + 1].clone(),
        on,
    })
}

/// `Qname c b e [s] model [area] [off]`, also with `area=value`.
fn parse_bjt(line: &Line) -> Result<ElementKind, ParseError> {
    const FORM: &str = "Qname c b e [substrate] model [area] [off]";
    let mut fields = Vec::new();
    let (mut area, mut off) = (None, false);
    let mut rest = &line.tokens[1..];
    while let Some(token) = rest.first() {
        let key = token.to_ascii_lowercase();
        let assigned = rest.get(1).is_some_and(|eq| eq == "=");
        if assigned {
            let value = rest
                .get(2)
                .ok_or_else(|| ParseError::new(line.number, format!("`{key}=` needs a value")))?;
            match key.as_str() {
                "area" => area = Some(number(line, value, "area")?),
                "ic" => {
                    return Err(ParseError::new(
                        line.number,
                        "transistor `ic=` is not supported yet; use `.ic V(node)=...`",
                    ));
                }
                _ => return Err(unsupported(line, &format!("BJT parameter `{key}` is"))),
            }
            rest = &rest[3..];
        } else if key == "off" {
            off = true;
            rest = &rest[1..];
        } else {
            fields.push(token.clone());
            rest = &rest[1..];
        }
    }
    if !(4..=6).contains(&fields.len()) {
        return Err(ParseError::new(line.number, format!("expected `{FORM}`")));
    }
    Ok(ElementKind::Bjt { fields, area, off })
}

/// `Mname d g s b model [L=] [W=] [AD=] [AS=] [PD=] [PS=] [NRD=] [NRS=] [off]`.
fn parse_mosfet(line: &Line) -> Result<ElementKind, ParseError> {
    const FORM: &str = "Mname d g s b model [L=] [W=] [AD=] [AS=] [PD=] [PS=] [NRD=] [NRS=] [off]";
    let t = &line.tokens;
    if t.len() < 6 || t[1..6].iter().any(|f| f == "=") {
        return Err(ParseError::new(line.number, format!("expected `{FORM}`")));
    }
    let mut geometry = Vec::new();
    let mut off = false;
    let mut rest = &t[6..];
    while let Some(token) = rest.first() {
        let key = token.to_ascii_lowercase();
        if rest.get(1).is_some_and(|eq| eq == "=") {
            let value = rest
                .get(2)
                .ok_or_else(|| ParseError::new(line.number, format!("`{key}=` needs a value")))?;
            match key.as_str() {
                "l" | "w" | "ad" | "as" | "pd" | "ps" | "nrd" | "nrs" => {
                    geometry.push((key.clone(), number(line, value, &key)?));
                }
                "ic" => {
                    return Err(ParseError::new(
                        line.number,
                        "transistor `ic=` is not supported yet; use `.ic V(node)=...`",
                    ));
                }
                _ => return Err(unsupported(line, &format!("MOSFET parameter `{key}` is"))),
            }
            rest = &rest[3..];
        } else if key == "off" {
            off = true;
            rest = &rest[1..];
        } else {
            return Err(ParseError::new(
                line.number,
                format!("unexpected `{token}`; expected `{FORM}`"),
            ));
        }
    }
    Ok(ElementKind::Mosfet {
        nodes: [t[1].clone(), t[2].clone(), t[3].clone(), t[4].clone()],
        model: t[5].clone(),
        geometry,
        off,
    })
}

/// `.model name type(param=value ...)`, with or without the parentheses.
fn parse_model(line: &Line) -> Result<ModelDef, ParseError> {
    let t = &line.tokens;
    let (Some(name), Some(kind)) = (t.get(1), t.get(2)) else {
        return Err(ParseError::new(
            line.number,
            "expected `.model name type(parameters)`",
        ));
    };
    let kind = kind.to_ascii_lowercase();
    match kind.as_str() {
        "d" | "sw" | "csw" | "npn" | "pnp" | "nmos" | "pmos" => {}
        _ => return Err(unsupported(line, &format!("`{kind}` models are"))),
    }
    let mut rest = &t[3..];
    if rest.first().is_some_and(|open| open == "(") {
        if rest.last().is_none_or(|close| close != ")") {
            return Err(ParseError::new(
                line.number,
                format!("missing `)` after `.model {name} {kind}(`"),
            ));
        }
        rest = &rest[1..rest.len() - 1];
    }
    Ok(ModelDef {
        line: line.number,
        name: name.clone(),
        kind,
        parameters: parameters(line, rest)?
            .into_iter()
            .map(|(key, value)| (key, value.to_string()))
            .collect(),
    })
}

/// `V(node)=value` (and, if `currents`, `I(Lname)=value`) entries of `.ic` or `.nodeset`.
fn node_values(
    line: &Line,
    command: &str,
    currents: bool,
) -> Result<Vec<InitialCondition>, ParseError> {
    let form = if currents {
        "`V(node)=value` or `I(Lname)=value`"
    } else {
        "`V(node)=value`"
    };
    let mut out = Vec::new();
    let mut rest = &line.tokens[1..];
    while !rest.is_empty() {
        let [kind, open, target, close, eq, value, tail @ ..] = rest else {
            return Err(ParseError::new(
                line.number,
                format!("expected {form} after {command}"),
            ));
        };
        if open != "(" || close != ")" || eq != "=" {
            return Err(ParseError::new(
                line.number,
                format!("expected {form} after {command}"),
            ));
        }
        let target = match kind.to_ascii_lowercase().as_str() {
            "v" => InitialTarget::Voltage(target.clone()),
            "i" if currents => InitialTarget::Current(target.clone()),
            _ => {
                return Err(ParseError::new(
                    line.number,
                    format!("`{command}` sets {form}, not `{kind}(...)`"),
                ));
            }
        };
        out.push(InitialCondition {
            line: line.number,
            target,
            value: number(line, value, "voltage")?,
        });
        rest = tail;
    }
    Ok(out)
}

fn is_behavioral_keyword(token: &str) -> bool {
    ["value", "poly", "table", "laplace", "freq"]
        .iter()
        .any(|k| token.eq_ignore_ascii_case(k))
}

/// Source values: an optional DC value (`value` or `DC value`) and an optional waveform
/// (`PULSE`, `SIN`, `EXP`, `PWL`), with or without parentheses.
fn parse_source_value(line: &Line, tokens: &[String]) -> Result<SourceSpec, ParseError> {
    let mut value = SourceSpec::default();
    let mut rest = tokens;
    while let Some(first) = rest.first() {
        let lower = first.to_ascii_lowercase();
        match lower.as_str() {
            "dc" => {
                let token = rest.get(1).ok_or_else(|| {
                    ParseError::new(line.number, "`DC` must be followed by a value")
                })?;
                value.dc = Some(number(line, token, "DC value")?);
                rest = &rest[2..];
            }
            "pulse" | "sin" | "exp" | "pwl" => {
                if value.waveform.is_some() {
                    return Err(ParseError::new(
                        line.number,
                        "a source can have only one waveform",
                    ));
                }
                let (args, tail) = function_arguments(line, &lower, &rest[1..])?;
                value.waveform = Some(waveform(line, &lower, args)?);
                rest = tail;
            }
            "sffm" | "am" | "wavefile" => {
                return Err(unsupported(line, &format!("`{first}` waveforms are")));
            }
            "ac" => {
                return Err(unsupported(
                    line,
                    "AC source values arrive with AC analysis (Phase 3d); they are",
                ));
            }
            _ if value.dc.is_none() && value.waveform.is_none() && parse_value(first).is_some() => {
                value.dc = Some(number(line, first, "source value")?);
                rest = &rest[1..];
            }
            _ => {
                return Err(unsupported(line, &format!("source parameter `{first}` is")));
            }
        }
    }
    Ok(value)
}

/// The numbers of a waveform function, in `(a b c)` or `a b c` form, and the tokens
/// after it.
fn function_arguments<'a>(
    line: &Line,
    function: &str,
    tokens: &'a [String],
) -> Result<(Vec<f64>, &'a [String]), ParseError> {
    let (inside, tail) = if tokens.first().is_some_and(|t| t == "(") {
        let close = tokens.iter().position(|t| t == ")").ok_or_else(|| {
            ParseError::new(
                line.number,
                format!("missing `)` after {}(", function.to_ascii_uppercase()),
            )
        })?;
        (&tokens[1..close], &tokens[close + 1..])
    } else {
        let end = tokens
            .iter()
            .position(|t| parse_value(t).is_none())
            .unwrap_or(tokens.len());
        (&tokens[..end], &tokens[end..])
    };
    let mut args = Vec::with_capacity(inside.len());
    for token in inside {
        if function == "pwl" {
            if token.starts_with('+') {
                return Err(unsupported(line, "relative PWL times (`+t`) are"));
            }
            if parse_value(token).is_none() {
                return Err(unsupported(line, &format!("PWL option `{token}` is")));
            }
        }
        args.push(number(
            line,
            token,
            &format!("{} parameter", function.to_ascii_uppercase()),
        )?);
    }
    Ok((args, tail))
}

/// Checks how many values a waveform has. Values left out get SPICE3's defaults when
/// the circuit is built (see [`crate::waveform`]).
fn waveform(line: &Line, function: &str, args: Vec<f64>) -> Result<WaveformSpec, ParseError> {
    let count = |range: std::ops::RangeInclusive<usize>, form: &str| {
        if range.contains(&args.len()) {
            Ok(())
        } else {
            Err(ParseError::new(
                line.number,
                format!(
                    "{} needs {} to {} values ({form}), found {}",
                    function.to_ascii_uppercase(),
                    range.start(),
                    range.end(),
                    args.len()
                ),
            ))
        }
    };
    Ok(match function {
        "pulse" => {
            count(2..=8, "V1 V2 [Td Tr Tf Ton Tperiod Ncycles]")?;
            WaveformSpec::Pulse(args)
        }
        "sin" => {
            count(2..=7, "Voffset Vamp [Freq Td Theta Phi Ncycles]")?;
            WaveformSpec::Sine(args)
        }
        "exp" => {
            count(2..=6, "V1 V2 [Td1 Tau1 Td2 Tau2]")?;
            WaveformSpec::Exponential(args)
        }
        _ => {
            if args.is_empty() || args.len() % 2 != 0 {
                return Err(ParseError::new(
                    line.number,
                    format!("PWL needs (time, value) pairs, found {} values", args.len()),
                ));
            }
            WaveformSpec::PiecewiseLinear(args.chunks_exact(2).map(|p| (p[0], p[1])).collect())
        }
    })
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
        ".tran" => {
            let mut times = Vec::new();
            let mut uic = false;
            for token in &t[1..] {
                match token.to_ascii_lowercase().as_str() {
                    "uic" => uic = true,
                    "startup" | "steady" | "nodiscard" | "step" => {
                        return Err(unsupported(line, &format!("`.tran {token}` is")));
                    }
                    _ => times.push(number(line, token, "transient time")?),
                }
            }
            let (tstep, tstop, tstart, tmax) = match times[..] {
                [tstop] => (0.0, tstop, 0.0, None),
                [tstep, tstop] => (tstep, tstop, 0.0, None),
                [tstep, tstop, tstart] => (tstep, tstop, tstart, None),
                [tstep, tstop, tstart, tmax] => {
                    (tstep, tstop, tstart, (tmax > 0.0).then_some(tmax))
                }
                _ => {
                    return Err(ParseError::new(
                        line.number,
                        "expected `.tran [Tstep] Tstop [Tstart [Tmax]] [uic]`",
                    ));
                }
            };
            netlist.analyses.push(Analysis {
                line: line.number,
                command: AnalysisCommand::Tran(Transient {
                    tstart,
                    tmax,
                    uic,
                    ..Transient::new(tstep, tstop)
                }),
            });
        }
        ".ic" => netlist
            .initial_conditions
            .extend(node_values(line, ".ic", true)?),
        ".nodeset" => netlist
            .nodesets
            .extend(node_values(line, ".nodeset", false)?),
        ".model" => netlist.models.push(parse_model(line)?),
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
        ".ac" | ".noise" | ".tf" => {
            return Err(unsupported(
                line,
                &format!("`{command}` arrives with AC analysis (Phase 3d) and is"),
            ));
        }
        ".subckt" | ".ends" | ".param" | ".include" | ".inc" | ".lib" | ".func" | ".global" => {
            return Err(unsupported(
                line,
                &format!("`{command}` arrives in Phase 3c and is"),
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

    fn waveform(netlist: &Netlist, i: usize) -> &WaveformSpec {
        match element(netlist, i) {
            ElementKind::VoltageSource { value, .. } | ElementKind::CurrentSource { value, .. } => {
                value.waveform.as_ref().expect("a waveform")
            }
            other => panic!("not a source: {other:?}"),
        }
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
                value: SourceSpec::dc(10.0)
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
                value: SourceSpec::default()
            }
        );
        assert_eq!(
            element(&n, 1),
            &ElementKind::CurrentSource {
                p: "0".into(),
                n: "a".into(),
                value: SourceSpec::dc(2e-3)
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
    fn reactive_elements() {
        let n = parse(
            "t\nC1 a 0 1u ic=2\nL1 a b 1m Rser=0 ic=5m Ipk=1 mfg=\"Coilcraft\"\nC2 b 0 10n V=50 Rser=0\nK1 L1 L2 l3 0.99\n",
        )
        .unwrap();
        assert_eq!(
            element(&n, 0),
            &ElementKind::Capacitor {
                p: "a".into(),
                n: "0".into(),
                capacitance: 1e-6,
                ic: Some(2.0)
            }
        );
        assert_eq!(
            element(&n, 1),
            &ElementKind::Inductor {
                p: "a".into(),
                n: "b".into(),
                inductance: 1e-3,
                ic: Some(5e-3),
                rser: Some(0.0)
            }
        );
        assert!(matches!(
            element(&n, 2),
            ElementKind::Capacitor { ic: None, .. }
        ));
        assert_eq!(
            element(&n, 3),
            &ElementKind::Coupling {
                inductors: vec!["L1".into(), "L2".into(), "l3".into()],
                k: 0.99
            }
        );
    }

    #[test]
    fn waveforms_keep_the_values_as_written() {
        let n = parse(
            "t
V1 a 0 PULSE(0 1 1m 1u 2u 3m 10m 4)
V2 b 0 PULSE 0 5
V3 c 0 DC 2 PULSE(0 1 1m 0 0 1m)
",
        )
        .unwrap();
        assert_eq!(
            waveform(&n, 0),
            &WaveformSpec::Pulse(vec![0.0, 1.0, 1e-3, 1e-6, 2e-6, 3e-3, 10e-3, 4.0])
        );
        // Missing values are filled in when the circuit is built.
        assert_eq!(waveform(&n, 1), &WaveformSpec::Pulse(vec![0.0, 5.0]));
        let ElementKind::VoltageSource { value, .. } = element(&n, 2) else {
            panic!()
        };
        assert_eq!(value.dc, Some(2.0));
        assert_eq!(
            value.waveform,
            Some(WaveformSpec::Pulse(vec![0.0, 1.0, 1e-3, 0.0, 0.0, 1e-3]))
        );
    }

    #[test]
    fn waveforms_need_the_right_number_of_values() {
        for (source, message) in [
            ("V1 a 0 PULSE(1)", "PULSE needs 2 to 8 values"),
            (
                "V1 a 0 PULSE(1 2 3 4 5 6 7 8 9)",
                "PULSE needs 2 to 8 values",
            ),
            ("V1 a 0 SIN(1)", "SIN needs 2 to 7 values"),
            ("V1 a 0 EXP(1 2 3 4 5 6 7)", "EXP needs 2 to 6 values"),
            ("V1 a 0 PWL(0 1 2)", "PWL needs (time, value) pairs"),
        ] {
            let err = parse(&format!(
                "t
{source}
"
            ))
            .unwrap_err();
            assert!(err.to_string().contains(message), "{source}: {err}");
        }
    }

    #[test]
    fn sin_exp_and_pwl() {
        let n = parse(
            "t
V1 a 0 SIN(1 2 1k)
V2 b 0 SIN(1 2 1k 1m 100 30 2)
I1 0 c EXP(0 1 1m 0.2m 2m 0.5m)
V3 d 0 PWL(0 0 1m 1 2m 1)
",
        )
        .unwrap();
        assert_eq!(waveform(&n, 0), &WaveformSpec::Sine(vec![1.0, 2.0, 1e3]));
        assert_eq!(
            waveform(&n, 1),
            &WaveformSpec::Sine(vec![1.0, 2.0, 1e3, 1e-3, 100.0, 30.0, 2.0])
        );
        assert_eq!(
            waveform(&n, 2),
            &WaveformSpec::Exponential(vec![0.0, 1.0, 1e-3, 0.2e-3, 2e-3, 0.5e-3])
        );
        assert_eq!(
            waveform(&n, 3),
            &WaveformSpec::PiecewiseLinear(vec![(0.0, 0.0), (1e-3, 1.0), (2e-3, 1.0)])
        );
    }

    #[test]
    fn transient_commands() {
        let n = parse("t\n.tran 10m\n.tran 1u 5m\n.tran 0 5m 1m 10u UIC\n.ic V(out)=2 I(L1)=1m\n")
            .unwrap();
        let tran = |i: usize| match &n.analyses[i].command {
            AnalysisCommand::Tran(t) => t.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(tran(0), Transient::new(0.0, 10e-3));
        assert_eq!(tran(1), Transient::new(1e-6, 5e-3));
        let t = tran(2);
        assert_eq!((t.tstart, t.tmax, t.uic), (1e-3, Some(10e-6), true));
        assert_eq!(
            n.initial_conditions,
            vec![
                InitialCondition {
                    line: 5,
                    target: InitialTarget::Voltage("out".into()),
                    value: 2.0
                },
                InitialCondition {
                    line: 5,
                    target: InitialTarget::Current("L1".into()),
                    value: 1e-3
                },
            ]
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
            ("t\nC1 a 0 1u Rser=1\n", 2, "capacitor parameter `rser`"),
            ("t\nL1 a 0 1u Rpar=1k\n", 2, "inductor parameter `rpar`"),
            ("t\nC1 a 0 1u 5\n", 2, "expected `name=value`"),
            ("t\nK1 L1 R2 1\n", 2, "not an inductor name"),
            ("t\nV1 a 0 PULSE(0)\n", 2, "PULSE needs 2 to 8 values"),
            ("t\nV1 a 0 PULSE(0 1 1m 1u\n", 2, "missing `)`"),
            ("t\nV1 a 0 SIN(0)\n", 2, "SIN needs"),
            ("t\nV1 a 0 EXP(0)\n", 2, "EXP needs 2 to 6 values"),
            ("t\nV1 a 0 PWL(0 0 1m)\n", 2, "PWL needs"),
            ("t\nV1 a 0 PWL(0 0 +1m 1)\n", 2, "relative PWL times"),
            ("t\nV1 a 0 PWL file=x.txt\n", 2, "PWL needs"),
            ("t\nV1 a 0 SFFM(0 1 1k 5 10)\n", 2, "`SFFM` waveforms"),
            (
                "t\nV1 a 0 SIN(0 1 1k) PULSE(0 1 0 1n)\n",
                2,
                "only one waveform",
            ),
            ("t\nV1 a 0 AC 1\n", 2, "Phase 3d"),
            ("t\nV1 a 0 1 Rser=1\n", 2, "source parameter `Rser`"),
            (
                "t\nE1 a 0 value={V(b)*2}\n",
                2,
                "`value` controlled sources",
            ),
            ("t\nE1 a 0 b 0\n", 2, "too few fields"),
            ("t\nE1 a 0 b 0 1 2\n", 2, "unexpected `2`"),
            ("t\n.tran 1 2 3 4 5\n", 2, "expected `.tran"),
            ("t\n.tran 1m startup\n", 2, "`.tran startup`"),
            ("t\n.ic V(a)\n", 2, "expected `V(node)=value`"),
            ("t\n.ic Q(a)=1\n", 2, "not `Q(...)`"),
            ("t\n.nodeset I(L1)=1\n", 2, "not `I(...)`"),
            ("t\nD1 a 0\n", 2, "too few fields"),
            ("t\nD1 a 0 dmod 2 3\n", 2, "unexpected `3`"),
            ("t\nD1 a 0 dmod ic=0.7\n", 2, "diode parameter `ic`"),
            ("t\nQ1 c b qmod\n", 2, "expected `Qname"),
            ("t\nQ1 c b e qmod 1 2 3\n", 2, "expected `Qname"),
            ("t\nQ1 c b e qmod m=2\n", 2, "BJT parameter `m`"),
            ("t\nQ1 c b e qmod ic=0.6,5\n", 2, "`.ic V(node)"),
            ("t\nM1 d g s nmod\n", 2, "expected `Mname"),
            ("t\nM1 d g s b nmod M=2\n", 2, "MOSFET parameter `m`"),
            ("t\nM1 d g s b nmod L=1u 7\n", 2, "unexpected `7`"),
            ("t\n.model v vdmos(kp=1)\n", 2, "`vdmos` models"),
            ("t\nS1 a b c smod\n", 2, "expected `Sname"),
            ("t\nW1 a b V1 wmod sideways\n", 2, "unexpected `sideways`"),
            ("t\n.model x ako:y\n", 2, "`ako:y` models"),
            ("t\n.model d1 D(Is=1n\n", 2, "missing `)`"),
            ("t\n.model\n", 2, "expected `.model name type"),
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
    fn bipolar_transistors() {
        let n = parse("t\nQ1 c b e qmod\nQ2 c b e s qmod 2 off\nQ3 c b e qmod area=3\n").unwrap();
        assert_eq!(
            element(&n, 0),
            &ElementKind::Bjt {
                fields: vec!["c".into(), "b".into(), "e".into(), "qmod".into()],
                area: None,
                off: false
            }
        );
        assert!(
            matches!(element(&n, 1), ElementKind::Bjt { fields, off: true, .. } if fields.len() == 6)
        );
        assert!(matches!(element(&n, 2), ElementKind::Bjt { area: Some(a), .. } if *a == 3.0));
    }

    #[test]
    fn mosfets() {
        let n = parse("t\nM1 d g s b nmod L=2u W=20u AD=40p off\nM2 d g s s pmod\n").unwrap();
        assert_eq!(
            element(&n, 0),
            &ElementKind::Mosfet {
                nodes: ["d".into(), "g".into(), "s".into(), "b".into()],
                model: "nmod".into(),
                geometry: vec![
                    ("l".into(), 2e-6),
                    ("w".into(), 20e-6),
                    ("ad".into(), 40e-12)
                ],
                off: true,
            }
        );
        assert!(
            matches!(element(&n, 1), ElementKind::Mosfet { geometry, off: false, .. } if geometry.is_empty())
        );
    }

    #[test]
    fn switches() {
        let n = parse(
            "t\nS1 a b c 0 smod\nS2 a b c d smod ON\nW1 a 0 Vsense wmod off\n\
             .model smod SW(Ron=1 Roff=1Meg Vt=2.5 Vh=0.5)\n.model wmod csw it=1m\n",
        )
        .unwrap();
        assert_eq!(
            element(&n, 0),
            &ElementKind::Switch {
                p: "a".into(),
                n: "b".into(),
                control: SwitchControl::Voltage {
                    p: "c".into(),
                    n: "0".into()
                },
                model: "smod".into(),
                on: false,
            }
        );
        assert!(matches!(
            element(&n, 1),
            ElementKind::Switch { on: true, .. }
        ));
        assert!(matches!(
            element(&n, 2),
            ElementKind::Switch { control: SwitchControl::Current(v), on: false, .. } if v == "Vsense"
        ));
        let kinds: Vec<&str> = n.models.iter().map(|m| m.kind.as_str()).collect();
        assert_eq!(kinds, ["sw", "csw"]);
    }

    #[test]
    fn diodes_models_and_nodesets() {
        let n = parse(
            "t\nD1 a k 1N4148\nD2 a 0 dmod 2.5 off\nD3 b 0 dmod area=3\n\
             .model 1N4148 D(Is=2.52n Rs=.568 N=1.752 Cjo=4p M=.4 tt=20n Iave=200m Vpk=75 mfg=\"On Semi\" type=silicon)\n\
             .model dmod d is=1e-15\n\
             + n=1.2\n\
             .nodeset V(a)=0.7 v(k)=0\n",
        )
        .unwrap();
        assert_eq!(
            element(&n, 0),
            &ElementKind::Diode {
                p: "a".into(),
                n: "k".into(),
                model: "1N4148".into(),
                area: 1.0,
                off: false
            }
        );
        assert!(
            matches!(element(&n, 1), ElementKind::Diode { area, off: true, .. } if *area == 2.5)
        );
        assert!(
            matches!(element(&n, 2), ElementKind::Diode { area, off: false, .. } if *area == 3.0)
        );
        assert_eq!(n.models.len(), 2);
        let model = &n.models[0];
        assert_eq!((model.name.as_str(), model.kind.as_str()), ("1N4148", "d"));
        assert_eq!(model.parameters[0], ("is".to_string(), "2.52n".to_string()));
        assert!(
            model
                .parameters
                .contains(&("mfg".to_string(), "On Semi".to_string()))
        );
        assert_eq!(
            n.models[1].parameters,
            vec![
                ("is".to_string(), "1e-15".to_string()),
                ("n".to_string(), "1.2".to_string())
            ]
        );
        assert_eq!(
            n.nodesets,
            vec![
                InitialCondition {
                    line: 8,
                    target: InitialTarget::Voltage("a".into()),
                    value: 0.7
                },
                InitialCondition {
                    line: 8,
                    target: InitialTarget::Voltage("k".into()),
                    value: 0.0
                }
            ]
        );
    }

    #[test]
    fn crlf_line_endings() {
        let n = parse("title\r\nR1 a 0 1k\r\nV1 a 0 1\r\n.op\r\n").unwrap();
        assert_eq!(n.elements.len(), 2);
    }
}
