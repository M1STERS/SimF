use std::fmt;
use std::path::{Path, PathBuf};

use simf_core::{AcScale, AcSweep, DcSweep, FrequencySweep, Noise, TransferFunction, Transient};

use crate::ast::{
    Analysis, AnalysisCommand, Element, ElementKind, InitialCondition, InitialTarget, ModelDef,
    Netlist, OptionEntry, PolyControls, PolyOutput, SourceSpec, SwitchControl, WaveformSpec,
};
use simf_expr::parse_value;

use crate::outputs;
use crate::uart::Uart;

/// A syntax error, or a feature the parser does not support yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// Line number (1-based) where the problem is, in `file`. 0 when the problem is not
    /// in a line (the netlist could not be read).
    pub line: usize,
    /// The included file the line is in; `None` for the netlist itself.
    pub file: Option<String>,
    /// What is wrong.
    pub message: String,
}

impl ParseError {
    pub(crate) fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            file: None,
            message: message.into(),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(file), line) => write!(f, "{file} line {line}: {}", self.message),
            (None, 0) => f.write_str(&self.message),
            (None, line) => write!(f, "line {line}: {}", self.message),
        }
    }
}

impl std::error::Error for ParseError {}

/// One logical line (a physical line plus its `+` continuation lines), with every
/// `{expression}` already replaced by its value.
pub(crate) struct Line {
    pub(crate) number: usize,
    pub(crate) tokens: Vec<String>,
}

/// Parses an LTspice-flavored SPICE netlist.
///
/// As in SPICE, the first line is the title and is never parsed as a statement.
/// Lines starting with `*` are comments, `;` starts an inline comment, a line starting
/// with `+` continues the previous one, and parsing stops at `.end`. Everything is
/// case-insensitive.
///
/// `.param` values and `{expressions}` are evaluated, and `.subckt` instances are
/// expanded into their elements (named `X1:R1`, with internal nodes `X1:node`). Files
/// named by `.include` or `.lib` are read relative to the current directory; use
/// [`parse_file`] to read them relative to the netlist instead.
pub fn parse(source: &str) -> Result<Netlist, ParseError> {
    parse_with(source, Path::new("."), &ParseOptions::default())
}

/// Parses the netlist `source` as if it were a file in the folder `dir`: included
/// files, components and firmware are looked up there, as [`parse_file_with`] looks them
/// up next to the file, then as `options` say. This is how a program that writes the
/// netlist itself (the GUI, from a schematic) reads it without saving it first.
pub fn parse_with(source: &str, dir: &Path, options: &ParseOptions) -> Result<Netlist, ParseError> {
    crate::elaborate::elaborate(source, dir, options)
}

/// How a netlist file is read: what is not part of it.
#[derive(Debug, Clone, Default)]
pub struct ParseOptions {
    /// Folders to look in for the files the netlist includes that are not next to the
    /// file that names them, in order (as [`parse_file_with_libraries`] takes them).
    pub libraries: Vec<PathBuf>,
    /// How a microcontroller's firmware is compiled from source code: where arduino-cli
    /// is, and SimF's cache folder (see [`simf_mcu::arduino`]).
    pub firmware: simf_mcu::arduino::Settings,
    /// How an ESP32-C3's firmware given as a Cargo project is built: where cargo is
    /// (see [`simf_mcu::cargo`]).
    pub cargo: simf_mcu::cargo::Settings,
    /// Component parameters to make live for the run, as `instance.parameter` (such as
    /// `x1.position`): each must be marked `live = true` in its component file, and
    /// becomes a state that [`LiveParameter::set`](crate::LiveParameter::set) changes
    /// while a transient runs in pieces. Without them, nothing changes during a run.
    pub live: Vec<String>,
    /// Pins of subcircuit and component instances whose currents are wanted, as
    /// `instance.pin` (such as `x1.a`). Each gets an ammeter, a 0 V source named
    /// `X1:a` in series with the pin, so the results have its current `I(X1:a)`,
    /// flowing into the pin. The circuit then has one more node and one more current
    /// per pin, which may change results in their last digits.
    pub pin_currents: Vec<String>,
}

/// Reads and parses the netlist file `path` as `options` say. A microcontroller's
/// firmware given as source code is compiled now, once for every run of a `.step`.
pub fn parse_file_with(
    path: impl AsRef<Path>,
    options: &ParseOptions,
) -> Result<Netlist, ParseError> {
    let (source, dir) = read_netlist(path.as_ref())?;
    parse_with(&source, &dir, options)
}

/// Reads and parses the netlist file `path`. Files it names with `.include` or `.lib`
/// are looked up in its folder.
pub fn parse_file(path: impl AsRef<Path>) -> Result<Netlist, ParseError> {
    parse_file_with_libraries(path, &[])
}

/// Like [`parse_file`], and included files that are not in the folder of the file that
/// names them are looked up in the `libraries` folders, in order. This is how netlists
/// find models the user has downloaded: SimF does not ship third-party models.
pub fn parse_file_with_libraries(
    path: impl AsRef<Path>,
    libraries: &[PathBuf],
) -> Result<Netlist, ParseError> {
    parse_file_with(
        path,
        &ParseOptions {
            libraries: libraries.to_vec(),
            ..ParseOptions::default()
        },
    )
}

/// The files the netlist `path` includes, directly or through other included files, in
/// the order they are read. They are looked up as [`parse_file_with_libraries`] does.
pub fn included_files(
    path: impl AsRef<Path>,
    libraries: &[PathBuf],
) -> Result<Vec<PathBuf>, ParseError> {
    let (source, dir) = read_netlist(path.as_ref())?;
    crate::elaborate::included_files(&source, &dir, libraries)
}

/// The text of the netlist `path` and the folder it is in.
fn read_netlist(path: &Path) -> Result<(String, PathBuf), ParseError> {
    let bytes = std::fs::read(path).map_err(|e| ParseError {
        line: 0,
        file: None,
        message: format!("cannot read {}: {e}", path.display()),
    })?;
    let source = crate::elaborate::decode(&bytes);
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    Ok((source, dir))
}

/// Splits on whitespace and commas, and makes `(`, `)` and `=` separate tokens. Text in
/// double quotes is one token, without the quotes (such as `mfg="Central Semi"`), as
/// written; in `uart()`'s text (right after `uart(`) a backslash keeps the next
/// character, a quote too, for its escapes. An `{expression}` is one token, with its
/// braces.
pub(crate) fn tokenize(text: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escapes = false;
    let mut escaped = false;
    let mut braces = 0usize;
    for c in text.chars() {
        if escaped {
            current.push(c);
            escaped = false;
        } else if quoted && escapes && c == '\\' {
            current.push(c);
            escaped = true;
        } else if braces > 0 {
            current.push(c);
            match c {
                '{' => braces += 1,
                '}' => braces -= 1,
                _ => {}
            }
            if braces == 0 {
                tokens.push(std::mem::take(&mut current));
            }
        } else if c == '{' && !quoted {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            current.push(c);
            braces = 1;
        } else if c == '"' {
            // A closing quote ends a token even if it is empty (`mfg=""`).
            if quoted || !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            quoted = !quoted;
            escapes = quoted
                && matches!(tokens.as_slice(), [.., name, open]
                    if name.eq_ignore_ascii_case("uart") && open == "(");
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
        ParseError::new(
            line.number,
            format!("expected a number for the {what}, found `{token}`"),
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

pub(crate) fn parse_element(line: &Line) -> Result<Element, ParseError> {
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
            // `R1 a b 1k`, `R1 a b R=1k`, or PSpice's `R1 a b model 1k`
            let mut model = None;
            let value = match t.get(3..).unwrap_or_default() {
                [v] => v,
                [key, eq, v] if key.eq_ignore_ascii_case("r") && eq == "=" => v,
                [name, v] if parse_value(name).is_none() && parse_value(v).is_some() => {
                    model = Some(name.clone());
                    v
                }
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
                model,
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
        'e' | 'g' | 'f' | 'h' if t.get(3).is_some_and(|k| k.eq_ignore_ascii_case("poly")) => {
            parse_poly(line, letter)?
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
            // Instances are expanded before lines get here.
            return Err(ParseError::new(
                line.number,
                "a subcircuit instance cannot be parsed as a single element",
            ));
        }
        'b' => {
            return Err(unsupported(
                line,
                "behavioral sources arrive in Phase 5; they are",
            ));
        }
        't' | 'o' | 'u' => return Err(unsupported(line, "transmission lines are")),
        'a' => crate::digital::parse(line)?,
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

/// The SPICE2 polynomial sources: `Ename p n POLY(n) (c1+,c1-) ... p0 p1 ...` (also
/// `G`) and `Fname p n POLY(n) V1 ... p0 p1 ...` (also `H`).
fn parse_poly(line: &Line, letter: char) -> Result<ElementKind, ParseError> {
    let t = &line.tokens;
    let upper = letter.to_ascii_uppercase();
    let voltage_controlled = matches!(letter, 'e' | 'g');
    let form = if voltage_controlled {
        format!("{upper}name n+ n- POLY(n) (c1+,c1-) ... p0 p1 ...")
    } else {
        format!("{upper}name n+ n- POLY(n) Vcontrol1 ... p0 p1 ...")
    };
    let malformed = || ParseError::new(line.number, format!("expected `{form}`"));
    let dimension = match t.get(4..7) {
        Some([open, count, close]) if open == "(" && close == ")" => count
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=20).contains(n))
            .ok_or_else(|| {
                ParseError::new(
                    line.number,
                    format!("POLY needs a dimension from 1 to 20, found `{count}`"),
                )
            })?,
        _ => return Err(malformed()),
    };
    // Parentheses around the controlling node pairs are optional.
    let rest: Vec<&String> = t[7..].iter().filter(|x| *x != "(" && *x != ")").collect();
    let names = if voltage_controlled {
        2 * dimension
    } else {
        dimension
    };
    if rest.len() <= names {
        return Err(malformed());
    }
    let controls = if voltage_controlled {
        PolyControls::Voltages(
            rest[..names]
                .chunks(2)
                .map(|pair| (pair[0].clone(), pair[1].clone()))
                .collect(),
        )
    } else {
        PolyControls::Currents(rest[..names].iter().map(|s| (*s).clone()).collect())
    };
    let coefficients = rest[names..]
        .iter()
        .map(|c| number(line, c, "polynomial coefficient"))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ElementKind::Poly {
        p: t[1].clone(),
        n: t[2].clone(),
        output: if matches!(letter, 'e' | 'h') {
            PolyOutput::Voltage
        } else {
            PolyOutput::Current
        },
        controls,
        coefficients,
    })
}

/// `.model name type(param=value ...)`, with or without the parentheses.
pub(crate) fn parse_model(line: &Line) -> Result<ModelDef, ParseError> {
    let t = &line.tokens;
    let (Some(name), Some(kind)) = (t.get(1), t.get(2)) else {
        return Err(ParseError::new(
            line.number,
            "expected `.model name type(parameters)`",
        ));
    };
    let kind = kind.to_ascii_lowercase();
    match kind.as_str() {
        "d" | "sw" | "csw" | "vswitch" | "iswitch" | "res" | "npn" | "pnp" | "nmos" | "pmos" => {}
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
    ["value", "table", "laplace", "freq"]
        .iter()
        .any(|k| token.eq_ignore_ascii_case(k))
}

/// Source values: an optional DC value (`value` or `DC value`), an optional waveform
/// (`PULSE`, `SIN`, `EXP`, `PWL`, with or without parentheses) and an optional AC
/// stimulus (`AC [magnitude [phase]]`), in any order.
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
            "uart" => {
                // A SimF extension: text typed as a serial line, as a PWL.
                if value.waveform.is_some() {
                    return Err(ParseError::new(
                        line.number,
                        "a source can have only one waveform",
                    ));
                }
                let (uart, tail) =
                    Uart::parse(&rest[1..]).map_err(|m| ParseError::new(line.number, m))?;
                value.waveform = Some(WaveformSpec::PiecewiseLinear(uart.points()));
                value.uart = Some(uart);
                rest = tail;
            }
            "sffm" | "am" | "wavefile" => {
                return Err(unsupported(line, &format!("`{first}` waveforms are")));
            }
            "ac" => {
                if value.ac.is_some() {
                    return Err(ParseError::new(
                        line.number,
                        "a source can have only one AC value",
                    ));
                }
                // As in SPICE3, the magnitude is 1 and the phase 0 when left out.
                let mut stimulus = [1.0, 0.0];
                let mut given = 0;
                while given < stimulus.len()
                    && let Some(number) = rest.get(1 + given).and_then(|t| parse_value(t))
                {
                    stimulus[given] = number;
                    given += 1;
                }
                value.ac = Some((stimulus[0], stimulus[1]));
                rest = &rest[1 + given..];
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
            if args.is_empty() || !args.len().is_multiple_of(2) {
                return Err(ParseError::new(
                    line.number,
                    format!("PWL needs (time, value) pairs, found {} values", args.len()),
                ));
            }
            WaveformSpec::PiecewiseLinear(
                args.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[t, v]| (t, v))
                    .collect(),
            )
        }
    })
}

/// The frequencies of an `.ac` or `.noise` line: `dec|oct|lin N fstart fstop` or
/// `list f1 f2 ...`. `form` says what the whole line looks like.
fn frequencies(
    line: &Line,
    command: &str,
    tokens: &[String],
    form: &str,
) -> Result<FrequencySweep, ParseError> {
    let malformed = || ParseError::new(line.number, form);
    let scale = match tokens.first().map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("dec") => AcScale::Decade,
        Some("oct") => AcScale::Octave,
        Some("lin") => AcScale::Linear,
        Some("list") if tokens.len() > 1 => {
            return Ok(FrequencySweep::List(
                tokens[1..]
                    .iter()
                    .map(|f| number(line, f, "frequency"))
                    .collect::<Result<_, _>>()?,
            ));
        }
        Some("list") | None => return Err(malformed()),
        Some(other) => {
            return Err(ParseError::new(
                line.number,
                format!("{form}; `{other}` is not `dec`, `oct`, `lin` or `list`"),
            ));
        }
    };
    let [points, start, stop] = &tokens[1..] else {
        return Err(malformed());
    };
    let count = number(line, points, "number of points")?;
    if !(count >= 1.0 && count.fract() == 0.0 && count <= f64::from(u32::MAX)) {
        return Err(ParseError::new(
            line.number,
            format!(
                "the number of points of `{command}` must be a whole number of at least 1, found `{points}`"
            ),
        ));
    }
    Ok(FrequencySweep::Spaced(AcSweep {
        scale,
        points: count as usize,
        start: number(line, start, "start frequency")?,
        stop: number(line, stop, "stop frequency")?,
    }))
}

pub(crate) fn parse_command(
    command: &str,
    line: &Line,
    netlist: &mut Netlist,
) -> Result<(), ParseError> {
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
        ".ac" => {
            let form = "expected `.ac dec|oct|lin N fstart fstop` or `.ac list f1 f2 ...`";
            netlist.analyses.push(Analysis {
                line: line.number,
                command: AnalysisCommand::Ac(frequencies(line, command, &t[1..], form)?),
            });
        }
        ".noise" => {
            let form = "expected `.noise V(node) SOURCE dec|oct|lin N fstart fstop` or `.noise V(node) SOURCE list f1 f2 ...`; the output can also be `V(node,node)` or `I(source)`";
            let Some((output, [source, sweep @ ..])) = outputs::output(&t[1..]) else {
                return Err(ParseError::new(line.number, form));
            };
            netlist.analyses.push(Analysis {
                line: line.number,
                command: AnalysisCommand::Noise(Noise {
                    output,
                    source: source.clone(),
                    frequencies: frequencies(line, command, sweep, form)?,
                }),
            });
        }
        ".tf" => {
            let Some((output, [source])) = outputs::output(&t[1..]) else {
                return Err(ParseError::new(
                    line.number,
                    "expected `.tf V(node) SOURCE`; the output can also be `V(node,node)` or `I(source)`",
                ));
            };
            netlist.analyses.push(Analysis {
                line: line.number,
                command: AnalysisCommand::Tf(TransferFunction {
                    output,
                    source: source.clone(),
                }),
            });
        }
        ".save" => netlist.saves.extend(outputs::save(line)?),
        ".four" => netlist.fourier.push(outputs::four(line)?),
        ".global" => {
            return Err(unsupported(line, &format!("`{command}` is")));
        }
        ".step" | ".meas" | ".measure" | ".temp" => {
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
    use simf_core::Output;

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
    fn ac_values_and_sweeps() {
        let netlist = parse(
            "t
V1 a 0 AC 1
V2 b 0 5 AC 2 45
V3 c 0 AC
I1 0 d AC 1m 90 DC 2m
V4 e 0 SIN(0 1 1k) AC 0.5
V5 f 0 DC 3 AC 1 PULSE(0 1 0 1n 1n 1u 2u)
V6 g 0 3
.ac dec 10 1 1Meg
.ac OCT 3 100 1.6k
.ac lin 101 1k 2k
.ac LIST 1k 10 2Meg
",
        )
        .unwrap();
        let ac = |i: usize| match element(&netlist, i) {
            ElementKind::VoltageSource { value, .. } | ElementKind::CurrentSource { value, .. } => {
                (value.dc, value.ac, value.waveform.is_some())
            }
            other => panic!("not a source: {other:?}"),
        };
        assert_eq!(ac(0), (None, Some((1.0, 0.0)), false));
        assert_eq!(ac(1), (Some(5.0), Some((2.0, 45.0)), false));
        // A bare `AC` is a magnitude of 1.
        assert_eq!(ac(2), (None, Some((1.0, 0.0)), false));
        assert_eq!(ac(3), (Some(2e-3), Some((1e-3, 90.0)), false));
        assert_eq!(ac(4), (None, Some((0.5, 0.0)), true));
        assert_eq!(ac(5), (Some(3.0), Some((1.0, 0.0)), true));
        assert_eq!(ac(6), (Some(3.0), None, false));

        let sweeps: Vec<_> = netlist
            .analyses
            .iter()
            .map(|a| match &a.command {
                AnalysisCommand::Ac(sweep) => (a.line, sweep.clone()),
                other => panic!("not an AC analysis: {other:?}"),
            })
            .collect();
        let sweep = |scale, points, start, stop| {
            FrequencySweep::Spaced(AcSweep {
                scale,
                points,
                start,
                stop,
            })
        };
        assert_eq!(
            sweeps,
            vec![
                (9, sweep(AcScale::Decade, 10, 1.0, 1e6)),
                (10, sweep(AcScale::Octave, 3, 100.0, 1.6e3)),
                (11, sweep(AcScale::Linear, 101, 1e3, 2e3)),
                (12, FrequencySweep::List(vec![1e3, 10.0, 2e6])),
            ]
        );
    }

    #[test]
    fn noise_and_transfer_function_lines() {
        let netlist = parse(
            "t
.noise V(out) V1 dec 10 1 100k
.NOISE v(a,b) I1 list 50 1k
.noise I(Vs) V1 lin 3 1 5
.tf V(out) V1
.tf v(a,b) I1
.tf I(Vs) V1
",
        )
        .unwrap();
        let voltage = |p: &str, n: Option<&str>| Output::Voltage {
            p: p.into(),
            n: n.map(String::from),
        };
        let current = || Output::Current("Vs".into());
        let noise = |output, source: &str, frequencies| {
            AnalysisCommand::Noise(Noise {
                output,
                source: source.into(),
                frequencies,
            })
        };
        let spaced = |scale, points, start, stop| {
            FrequencySweep::Spaced(AcSweep {
                scale,
                points,
                start,
                stop,
            })
        };
        let tf = |output, source: &str| {
            AnalysisCommand::Tf(TransferFunction {
                output,
                source: source.into(),
            })
        };
        let commands: Vec<_> = netlist.analyses.into_iter().map(|a| a.command).collect();
        assert_eq!(
            commands,
            [
                noise(
                    voltage("out", None),
                    "V1",
                    spaced(AcScale::Decade, 10, 1.0, 1e5)
                ),
                noise(
                    voltage("a", Some("b")),
                    "I1",
                    FrequencySweep::List(vec![50.0, 1e3])
                ),
                noise(current(), "V1", spaced(AcScale::Linear, 3, 1.0, 5.0)),
                tf(voltage("out", None), "V1"),
                tf(voltage("a", Some("b")), "I1"),
                tf(current(), "V1"),
            ]
        );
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
                resistance: 1e3,
                model: None
            }
        );
        assert_eq!(n.elements[1].line, 4);
        assert_eq!(
            element(&n, 2),
            &ElementKind::Resistor {
                p: "OUT".into(),
                n: "0".into(),
                resistance: 2e3,
                model: None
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
    fn polynomial_sources() {
        let n = parse(
            "t
E1 o 0 POLY(2) (a,0) (b,c) 0 .5 .5
G1 o 0 poly(1) a 0 1 2 3
F1 o 0 POLY(2) V1 V2 0 1Meg -1Meg
H1 o 0 POLY ( 1 ) V1 1k
",
        )
        .unwrap();
        assert_eq!(
            element(&n, 0),
            &ElementKind::Poly {
                p: "o".into(),
                n: "0".into(),
                output: PolyOutput::Voltage,
                controls: PolyControls::Voltages(vec![
                    ("a".into(), "0".into()),
                    ("b".into(), "c".into())
                ]),
                coefficients: vec![0.0, 0.5, 0.5],
            }
        );
        // The parentheses around the node pairs are optional.
        assert!(matches!(
            element(&n, 1),
            ElementKind::Poly { output: PolyOutput::Current, controls: PolyControls::Voltages(v), coefficients, .. }
                if v == &[("a".to_string(), "0".to_string())] && coefficients == &[1.0, 2.0, 3.0]
        ));
        assert!(matches!(
            element(&n, 2),
            ElementKind::Poly { output: PolyOutput::Current, controls: PolyControls::Currents(c), coefficients, .. }
                if c == &["V1", "V2"] && coefficients == &[0.0, 1e6, -1e6]
        ));
        assert!(matches!(
            element(&n, 3),
            ElementKind::Poly { output: PolyOutput::Voltage, controls: PolyControls::Currents(c), coefficients, .. }
                if c == &["V1"] && coefficients == &[1e3]
        ));

        for (source, needle) in [
            (
                "E1 o 0 POLY(0) (a,0) 1",
                "POLY needs a dimension from 1 to 20, found `0`",
            ),
            ("E1 o 0 POLY(two) (a,0) 1", "POLY needs a dimension"),
            (
                "E1 o 0 POLY 2 (a,0) (b,0) 1",
                "expected `Ename n+ n- POLY(n)",
            ),
            (
                "E1 o 0 POLY(2) (a,0) (b,0)",
                "expected `Ename n+ n- POLY(n)",
            ),
            (
                "F1 o 0 POLY(2) V1 1",
                "expected `Fname n+ n- POLY(n) Vcontrol1",
            ),
            (
                "G1 o 0 POLY(1) (a,0) 1 x",
                "expected a number for the polynomial coefficient",
            ),
        ] {
            let err = parse(&format!("t\n{source}\n")).unwrap_err();
            assert!(err.to_string().contains(needle), "{source}: {err}");
        }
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

    /// The points of a source's PWL.
    fn points(netlist: &Netlist, i: usize) -> &[(f64, f64)] {
        match waveform(netlist, i) {
            WaveformSpec::PiecewiseLinear(points) => points,
            other => panic!("not a PWL: {other:?}"),
        }
    }

    /// The PWL `points`' value at `t`.
    fn level_at(points: &[(f64, f64)], t: f64) -> f64 {
        let k = points.partition_point(|&(at, _)| at <= t);
        if k == 0 {
            return points[0].1;
        }
        if k == points.len() {
            return points[k - 1].1;
        }
        let ((t0, v0), (t1, v1)) = (points[k - 1], points[k]);
        v0 + (v1 - v0) * (t - t0) / (t1 - t0)
    }

    #[test]
    fn a_uart_waveform_is_a_pwl_of_its_frames() {
        // 'A' = 0x41 at 1 MBd (a bit of 1 µs), 8N1 from t = 0, edges 10 ns, idle at 5 V:
        // start (low), LSB first 1 0 0 0 0 0 1 0, stop (high). Each change begins at a
        // bit's start and takes 10 ns.
        let n = parse("t\nV1 rx 0 uart(\"A\" baud=1Meg)\n").unwrap();
        let got = points(&n, 0);
        let expected = [
            (0.0, 5.0),
            (10e-9, 0.0),
            (1e-6, 0.0),
            (1e-6 + 10e-9, 5.0),
            (2e-6, 5.0),
            (2e-6 + 10e-9, 0.0),
            (7e-6, 0.0),
            (7e-6 + 10e-9, 5.0),
            (8e-6, 5.0),
            (8e-6 + 10e-9, 0.0),
            (9e-6, 0.0),
            (9e-6 + 10e-9, 5.0),
        ];
        assert_eq!(got.len(), expected.len(), "{got:?}");
        for (&(t, v), (te, ve)) in got.iter().zip(expected) {
            assert!((t - te).abs() < 1e-15 && v == ve, "{got:?}");
        }
    }

    #[test]
    fn a_uart_waveform_takes_every_option() {
        // 0x55 and '\n' (0x0A) as 7 data bits, even parity, two stop bits, at 9600 Bd,
        // from 1 ms, half a millisecond between frames, between 0.1 V and 3.3 V.
        let n = parse(
            "t\nV1 rx 0 uart(\"\\x55\\n\" baud=9600 v=3.3 low=0.1 bits=7 parity=even stop=2 \
             delay=1m gap=0.5m tr=1u)\n",
        )
        .unwrap();
        let p = points(&n, 0);
        let bit = 1.0 / 9600.0;
        let frame = |data: u8| {
            let mut levels = vec![false];
            levels.extend((0..7).map(|k| data >> k & 1 != 0));
            levels.push(data.count_ones() % 2 == 1);
            levels.extend([true, true]);
            levels
        };
        let mut start = 1e-3;
        assert_eq!(level_at(p, start / 2.0), 3.3, "idle before the delay");
        for data in [0x55u8, 0x0a] {
            for (k, high) in frame(data).into_iter().enumerate() {
                let t = start + (k as f64 + 0.5) * bit;
                let want = if high { 3.3 } else { 0.1 };
                assert_eq!(level_at(p, t), want, "{data:#04x} bit {k}");
            }
            start += 11.0 * bit + 0.5e-3;
        }
        assert_eq!(level_at(p, start + 1.0), 3.3, "idle after");
    }

    #[test]
    fn a_uart_text_takes_escapes() {
        // a, tab, b, backslash, c, quote, d, 0x41: eight frames, each starting with a
        // falling edge at 1 kBd, one after the other.
        let n = parse("t\nV1 rx 0 uart(\"a\\tb\\\\c\\\"d\\x41\" baud=1k)\n").unwrap();
        let p = points(&n, 0);
        let bytes = [b'a', b'\t', b'b', b'\\', b'c', b'"', b'd', 0x41];
        for (f, &byte) in bytes.iter().enumerate() {
            let start = f as f64 * 10e-3;
            assert_eq!(level_at(p, start + 0.5e-3), 0.0, "start bit of frame {f}");
            for k in 0..8 {
                let t = start + (1.5 + k as f64) * 1e-3;
                let want = if byte >> k & 1 != 0 { 5.0 } else { 0.0 };
                assert_eq!(level_at(p, t), want, "frame {f} bit {k}");
            }
        }
    }

    #[test]
    fn only_uarts_text_takes_escapes_other_quoted_text_is_as_written() {
        // A Windows folder ending in a backslash stays one token, the quote closing it.
        assert_eq!(
            tokenize(r#".include "C:\models\" x"#),
            [".include", r"C:\models\", "x"]
        );
        assert_eq!(
            tokenize(r#"X1 a b c firmware="sketches\blink\" clock=16Meg"#),
            [
                "X1",
                "a",
                "b",
                "c",
                "firmware",
                "=",
                r"sketches\blink\",
                "clock",
                "=",
                "16Meg"
            ]
        );
        // uart()'s text keeps its escapes (the backslash stays for its own reading).
        assert_eq!(
            tokenize(r#"V1 rx 0 uart("say \"hi\"" baud=1k)"#),
            [
                "V1",
                "rx",
                "0",
                "uart",
                "(",
                r#"say \"hi\""#,
                "baud",
                "=",
                "1k",
                ")"
            ]
        );
    }

    #[test]
    fn a_wrong_uart_waveform_is_an_error_naming_the_cause() {
        for (source, message) in [
            ("uart(\"A\")", "baud"),
            ("uart(\"A\" baud=0)", "baud"),
            ("uart(\"A\" baud=9600 bits=10)", "bits"),
            ("uart(\"\\x80\" baud=9600 bits=7)", "does not fit"),
            ("uart(\"A\" baud=9600 parity=mark)", "parity"),
            ("uart(\"A\" baud=9600 stop=3)", "stop"),
            ("uart(\"A\" baud=9600 speed=1)", "speed"),
            ("uart(\"A\" baud=1Meg tr=1u)", "tr"),
            ("uart(\"A\" baud=9600 delay=-1)", "delay"),
            ("uart(\"\\q\" baud=9600)", "\\q"),
            ("uart(\"A\" baud=9600", "missing `)`"),
            ("uart baud=9600", "uart(\"text\""),
        ] {
            let err = parse(&format!("t\nV1 rx 0 {source}\n")).unwrap_err();
            assert!(err.to_string().contains(message), "{source}: {err}");
        }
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
            ("t\n\nR1 a 0 {R}\n", 3, "the parameter `R` is not defined"),
            ("t\nX1 a 0 amp\n", 2, "there is no `.subckt amp`"),
            (
                "t\n.func f(x, x) {2*x}\n",
                2,
                "the argument `x` appears twice",
            ),
            ("t\n.global vdd\n", 2, "`.global` is not supported yet"),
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
            ("t\nV1 a 0 AC 1 AC 2\n", 2, "only one AC value"),
            (
                "t\n.ac 10 1 1k\n",
                2,
                "`10` is not `dec`, `oct`, `lin` or `list`",
            ),
            ("t\n.ac\n", 2, "expected `.ac dec|oct|lin N fstart fstop`"),
            (
                "t\n.ac dec 10 1\n",
                2,
                "expected `.ac dec|oct|lin N fstart fstop`",
            ),
            (
                "t\n.ac dec 10 1 1k 5\n",
                2,
                "expected `.ac dec|oct|lin N fstart fstop`",
            ),
            (
                "t\n.ac dec 2.5 1 1k\n",
                2,
                "whole number of at least 1, found `2.5`",
            ),
            (
                "t\n.ac lin 0 1 1k\n",
                2,
                "whole number of at least 1, found `0`",
            ),
            ("t\n.ac dec ten 1 1k\n", 2, "number of points"),
            ("t\n.ac dec 10 1 fast\n", 2, "stop frequency"),
            ("t\n.ac list\n", 2, "or `.ac list f1 f2 ...`"),
            ("t\n.ac list 1 fast\n", 2, "a number for the frequency"),
            ("t\n.noise\n", 2, "expected `.noise V(node) SOURCE"),
            ("t\n.noise V(out) V1\n", 2, "expected `.noise V(node)"),
            (
                "t\n.noise V(out) V1 log 10 1 1k\n",
                2,
                "`log` is not `dec`, `oct`, `lin` or `list`",
            ),
            (
                "t\n.noise V(out) V1 dec 0 1 1k\n",
                2,
                "points of `.noise` must be",
            ),
            ("t\n.noise P(out) V1 dec 1 1 1k\n", 2, "expected `.noise"),
            ("t\n.tf V(out)\n", 2, "expected `.tf V(node) SOURCE`"),
            ("t\n.tf V(a,b,c) V1\n", 2, "expected `.tf V(node) SOURCE`"),
            ("t\n.tf V(out) V1 V2\n", 2, "expected `.tf V(node) SOURCE`"),
            ("t\nV1 a 0 1 Rser=1\n", 2, "source parameter `Rser`"),
            ("t\nE1 a 0 value={V(b)*nope}\n", 2, "`nope` is not defined"),
            (
                "t\nE1 a 0 table=(0,0) (1,1)\n",
                2,
                "TABLE {expression} = (x1,y1)",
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
