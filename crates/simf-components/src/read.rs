//! Reading one component file: the TOML into raw tables, then the checks that turn
//! them into a [`ComponentDef`].
//!
//! The `toml` crate keeps the keys of a table sorted, not in file order. Where the
//! order matters (parameters, states, the assignments of a rule, parts of different
//! kinds), it is recovered from the keys' positions in the file.

use std::collections::HashSet;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Range;

use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use simf_expr::{Comparison, Expr, is_function, parse};
use toml::Spanned;

use crate::ComponentError;
use crate::def::{
    ComponentDef, Origin, Parameter, Part, PartKind, Polarity, Rule, State, SubcomponentLines, Text,
};

/// The version of the format this crate reads.
const FORMAT: i64 = 1;

/// Names that formulas give a meaning of their own.
const RESERVED: [&str; 3] = ["time", "pi", "e"];

impl ComponentDef {
    /// Reads the component file `text`. `file` names it in errors.
    ///
    /// The components it uses as subcomponents are not looked for: their
    /// [`definition`](PartKind::Subcomponent::definition) stays `None`. A
    /// [`Library`](crate::Library) finds them.
    pub fn parse(text: &str, file: &str) -> Result<ComponentDef, ComponentError> {
        Reader { text, file }.read()
    }
}

/// Whether `text` is meant as a component file: TOML with a `[component]` table. A file
/// that is not valid TOML counts if it mentions one, so that its errors are reported.
pub(crate) fn is_component(text: &str) -> bool {
    match toml::from_str::<toml::Table>(text) {
        Ok(table) => table.contains_key("component"),
        Err(_) => text.contains("[component]"),
    }
}

// ---------------------------------------------------------------------------------
// The raw tables, as serde reads them
// ---------------------------------------------------------------------------------

/// A value as written: a formula in quotes, a number or a boolean.
#[derive(Debug, Clone)]
enum Raw {
    Text(String),
    Integer(i64),
    Float(f64),
    Bool(bool),
}

struct RawVisitor;

impl Visitor<'_> for RawVisitor {
    type Value = Raw;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a number or a formula in quotes")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Raw, E> {
        Ok(Raw::Text(v.to_string()))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Raw, E> {
        Ok(Raw::Integer(v))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Raw, E> {
        Ok(Raw::Float(v as f64))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Raw, E> {
        Ok(Raw::Float(v))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Raw, E> {
        Ok(Raw::Bool(v))
    }
}

impl<'de> Deserialize<'de> for Raw {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(RawVisitor)
    }
}

/// The entries of a table, in file order.
struct Entries<V>(Vec<(Spanned<String>, Spanned<V>)>);

impl<V> Default for Entries<V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Entries<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct EntriesVisitor<V>(PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for EntriesVisitor<V> {
            type Value = Entries<V>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries<V>, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry::<Spanned<String>, Spanned<V>>()? {
                    entries.push(entry);
                }
                entries.sort_by_key(|(key, _)| key.span().start);
                Ok(Entries(entries))
            }
        }
        d.deserialize_map(EntriesVisitor(PhantomData))
    }
}

/// A parameter: its default alone, or a table.
enum RawParameter {
    Short(Raw),
    Full(RawParameterTable),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawParameterTable {
    default: Spanned<Raw>,
    unit: Option<String>,
    min: Option<f64>,
    max: Option<f64>,
    description: Option<String>,
}

impl<'de> Deserialize<'de> for RawParameter {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ParameterVisitor;
        impl<'de> Visitor<'de> for ParameterVisitor {
            type Value = RawParameter;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a default value, or a table with `default`, `unit`, `min`, `max` and `description`",
                )
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<RawParameter, E> {
                RawVisitor.visit_str(v).map(RawParameter::Short)
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<RawParameter, E> {
                RawVisitor.visit_i64(v).map(RawParameter::Short)
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<RawParameter, E> {
                RawVisitor.visit_u64(v).map(RawParameter::Short)
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<RawParameter, E> {
                RawVisitor.visit_f64(v).map(RawParameter::Short)
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<RawParameter, E> {
                RawVisitor.visit_bool(v).map(RawParameter::Short)
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<RawParameter, A::Error> {
                RawParameterTable::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(RawParameter::Full)
            }
        }
        d.deserialize_any(ParameterVisitor)
    }
}

/// The conditions of `while`: a list of comparisons, or one. A single one has no
/// position of its own; the key's is used.
struct Guards(Vec<(Option<Range<usize>>, Raw)>);

impl<'de> Deserialize<'de> for Guards {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct GuardsVisitor;
        impl<'de> Visitor<'de> for GuardsVisitor {
            type Value = Guards;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a comparison in quotes, or a list of them")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Guards, E> {
                Ok(Guards(vec![(None, Raw::Text(v.to_string()))]))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Guards, A::Error> {
                let mut guards = Vec::new();
                while let Some(guard) = seq.next_element::<Spanned<Raw>>()? {
                    let span = guard.span();
                    guards.push((Some(span), guard.into_inner()));
                }
                Ok(Guards(guards))
            }
        }
        d.deserialize_any(GuardsVisitor)
    }
}

/// The first look at a file: is it valid TOML, and which format is it?
#[derive(Deserialize)]
struct FirstLook {
    format: Option<Spanned<toml::Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(rename = "format")]
    _format: de::IgnoredAny,
    component: Spanned<RawHeader>,
    #[serde(default)]
    parameters: Entries<RawParameter>,
    #[serde(default)]
    state: Entries<Raw>,
    #[serde(default)]
    resistor: Vec<Spanned<RawTwoTerminal>>,
    #[serde(default)]
    capacitor: Vec<Spanned<RawStorage>>,
    #[serde(default)]
    inductor: Vec<Spanned<RawStorage>>,
    #[serde(default)]
    voltage_source: Vec<Spanned<RawTwoTerminal>>,
    #[serde(default)]
    current_source: Vec<Spanned<RawTwoTerminal>>,
    #[serde(default)]
    switch: Vec<Spanned<RawSwitch>>,
    #[serde(default)]
    diode: Vec<Spanned<RawDiode>>,
    #[serde(default)]
    npn: Vec<Spanned<RawBjt>>,
    #[serde(default)]
    pnp: Vec<Spanned<RawBjt>>,
    #[serde(default)]
    nmos: Vec<Spanned<RawMosfet>>,
    #[serde(default)]
    pmos: Vec<Spanned<RawMosfet>>,
    #[serde(default)]
    subcomponent: Vec<Spanned<RawSubcomponent>>,
    #[serde(default)]
    when: Vec<Spanned<RawWhen>>,
}

type Names = Spanned<Vec<Spanned<String>>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHeader {
    name: Spanned<String>,
    #[serde(default)]
    description: String,
    pins: Names,
    nodes: Option<Names>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTwoTerminal {
    name: Spanned<String>,
    between: Names,
    value: Spanned<Raw>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStorage {
    name: Spanned<String>,
    between: Names,
    value: Spanned<Raw>,
    ic: Option<Spanned<Raw>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSwitch {
    name: Spanned<String>,
    between: Names,
    closed: Spanned<Raw>,
    ron: Option<Spanned<Raw>>,
    roff: Option<Spanned<Raw>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDiode {
    name: Spanned<String>,
    anode: Spanned<String>,
    cathode: Spanned<String>,
    #[serde(default)]
    model: Entries<Raw>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBjt {
    name: Spanned<String>,
    collector: Spanned<String>,
    base: Spanned<String>,
    emitter: Spanned<String>,
    #[serde(default)]
    model: Entries<Raw>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMosfet {
    name: Spanned<String>,
    drain: Spanned<String>,
    gate: Spanned<String>,
    source: Spanned<String>,
    bulk: Option<Spanned<String>>,
    l: Option<Spanned<Raw>>,
    w: Option<Spanned<Raw>>,
    #[serde(default)]
    model: Entries<Raw>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubcomponent {
    name: Spanned<String>,
    component: Spanned<String>,
    connect: Option<Spanned<Entries<String>>>,
    parameters: Option<Spanned<Entries<Raw>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWhen {
    name: Option<Spanned<String>>,
    #[serde(rename = "if")]
    trigger: Spanned<Raw>,
    #[serde(rename = "while")]
    guards: Option<Spanned<Guards>>,
    set: Spanned<Entries<Raw>>,
}

// ---------------------------------------------------------------------------------
// From raw tables to a checked definition
// ---------------------------------------------------------------------------------

struct Reader<'a> {
    text: &'a str,
    file: &'a str,
}

/// What a formula may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    Parameters,
    ParametersAndStates,
    Circuit,
}

/// A part being read, with its position in the file.
struct Pending {
    start: usize,
    part: Part,
}

impl Reader<'_> {
    fn line(&self, offset: usize) -> usize {
        let end = offset.min(self.text.len());
        self.text.as_bytes()[..end]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1
    }

    fn error(&self, line: usize, message: impl Into<String>) -> ComponentError {
        ComponentError {
            file: self.file.to_string(),
            line,
            message: message.into(),
        }
    }

    fn at<T>(&self, spanned: &Spanned<T>, message: impl Into<String>) -> ComponentError {
        self.error(self.line(spanned.span().start), message)
    }

    /// The line `line` (from 1), without its comment.
    fn line_text(&self, line: usize) -> &str {
        let text = self.text.lines().nth(line.saturating_sub(1)).unwrap_or("");
        text.split('#').next().unwrap_or("").trim()
    }

    /// The header of the table the line `line` is in, such as `[[resistor]]`.
    fn table_of(&self, line: usize) -> Option<&str> {
        (1..=line)
            .rev()
            .map(|l| self.line_text(l))
            .find(|t| t.starts_with('['))
    }

    /// An error of the `toml` crate, said in this format's words: keys, not fields, and
    /// with the table they are in.
    fn toml_error(&self, error: &toml::de::Error) -> ComponentError {
        let offset = error.span().map_or(0, |s| s.start);
        let line = self.line(offset);
        let message = error.message().trim().replace('\n', "; ");
        let on_header = self.line_text(line).starts_with('[');
        let table = self.table_of(line);
        let message = if let Some(rest) = message.strip_prefix("unknown field ") {
            let (key, expected) = rest.split_once(", ").unwrap_or((rest, ""));
            let place = match table {
                Some(table) if !on_header => format!(" in {table}"),
                _ => String::new(),
            };
            match expected {
                "" => format!("unknown key {key}{place}"),
                "there are no fields" => format!("unknown key {key}{place}; it has no keys"),
                _ => format!("unknown key {key}{place}; {expected}"),
            }
        } else if let Some(key) = message.strip_prefix("missing field ") {
            match table {
                Some(table) => format!("missing key {key} in {table}"),
                None => format!("missing key {key}"),
            }
        } else {
            let key = self
                .line_text(line)
                .split_once('=')
                .map(|(key, _)| key.trim())
                .filter(|key| !key.is_empty() && !key.starts_with('['));
            match (table, key) {
                (Some(table), Some(key)) => format!("`{key}` in {table}: {message}"),
                (None, Some(key)) => format!("`{key}`: {message}"),
                (Some(table), None) => format!("in {table}: {message}"),
                (None, None) => message,
            }
        };
        self.error(line, message)
    }

    fn read(&self) -> Result<ComponentDef, ComponentError> {
        let first: FirstLook = toml::from_str(self.text).map_err(|e| {
            let line = self.line(e.span().map_or(0, |s| s.start));
            self.error(
                line,
                format!(
                    "this is not valid TOML: {}",
                    e.message().trim().replace('\n', "; ")
                ),
            )
        })?;
        match &first.format {
            None => {
                return Err(self.error(
                    1,
                    format!(
                        "missing key `format`; a component file starts with `format = {FORMAT}`"
                    ),
                ));
            }
            Some(format) if format.get_ref().as_integer() != Some(FORMAT) => {
                return Err(self.at(
                    format,
                    format!(
                        "`format = {}` is not one this version of SimF reads; it reads `format = {FORMAT}`",
                        format.get_ref()
                    ),
                ));
            }
            Some(_) => {}
        }
        let raw: RawFile = toml::from_str(self.text).map_err(|e| self.toml_error(&e))?;

        let mut def = self.header(&raw.component)?;
        self.parameters(&raw.parameters, &mut def)?;
        self.states(&raw.state, &mut def)?;
        def.parts = self.parts(&raw, &def)?;
        def.rules = self.rules(&raw.when, &def)?;
        self.check_formulas(&def)?;
        Ok(def)
    }

    /// Checks that `name` can name a pin, node, part, parameter or state: letters,
    /// digits and `_`, starting with a letter or `_`.
    fn name(&self, name: &Spanned<String>) -> Result<String, ComponentError> {
        let text = name.get_ref();
        let mut chars = text.chars();
        let valid = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if valid {
            Ok(text.clone())
        } else {
            Err(self.at(
                name,
                format!(
                    "`{text}` is not a valid name; use letters, digits and `_`, starting with a letter"
                ),
            ))
        }
    }

    fn header(&self, raw: &Spanned<RawHeader>) -> Result<ComponentDef, ComponentError> {
        let header = raw.get_ref();
        let name = self.name(&header.name)?;
        if header.pins.get_ref().is_empty() {
            return Err(self.at(&header.pins, "a component needs at least one pin"));
        }
        let mut seen: Vec<String> = Vec::new();
        let mut node_list = |list: &Names, what: &str| -> Result<Vec<String>, ComponentError> {
            let mut names = Vec::new();
            for node in list.get_ref() {
                if node.get_ref() == "0" {
                    return Err(self.at(
                        node,
                        format!("`0` is ground, which every component reaches already; it cannot be {what}"),
                    ));
                }
                let n = self.name(node)?;
                if seen.iter().any(|s| s.eq_ignore_ascii_case(&n)) {
                    let again = names.iter().any(|s: &String| s.eq_ignore_ascii_case(&n));
                    let message = match (again, what) {
                        (true, "a pin") => format!("the pin `{n}` appears twice"),
                        (true, _) => format!("the node `{n}` appears twice"),
                        (false, _) => format!("`{n}` is already a pin"),
                    };
                    return Err(self.at(node, message));
                }
                seen.push(n.clone());
                names.push(n);
            }
            Ok(names)
        };
        let pins = node_list(&header.pins, "a pin")?;
        let nodes = match &header.nodes {
            Some(nodes) => node_list(nodes, "an internal node")?,
            None => Vec::new(),
        };
        Ok(ComponentDef {
            name,
            description: header.description.trim().to_string(),
            pins,
            nodes,
            parameters: Vec::new(),
            parts: Vec::new(),
            states: Vec::new(),
            rules: Vec::new(),
            file: self.file.to_string(),
            origin: Origin::Text,
            name_line: self.line(header.name.span().start),
        })
    }

    /// The value `raw` as text. Booleans are allowed only where `booleans` says so.
    fn text(
        &self,
        raw: &Spanned<Raw>,
        key: String,
        booleans: bool,
    ) -> Result<Text, ComponentError> {
        self.text_at(raw.get_ref(), raw.span(), key, booleans)
    }

    fn text_at(
        &self,
        raw: &Raw,
        span: Range<usize>,
        key: String,
        booleans: bool,
    ) -> Result<Text, ComponentError> {
        let line = self.line(span.start);
        let text = match raw {
            Raw::Text(text) if text.trim().is_empty() => {
                return Err(self.error(line, format!("{key} is empty")));
            }
            Raw::Text(text) => text.trim().to_string(),
            Raw::Integer(v) => v.to_string(),
            Raw::Float(v) if !v.is_finite() => {
                return Err(self.error(line, format!("{key} must be a finite number")));
            }
            // As written, so that `1e-9` stays `1e-9`.
            Raw::Float(_) => self.text.get(span).unwrap_or("").trim().replace('_', ""),
            Raw::Bool(b) if booleans => if *b { "1" } else { "0" }.to_string(),
            Raw::Bool(b) => {
                return Err(self.error(
                    line,
                    format!("{key}: expected a number or a formula in quotes, not `{b}`"),
                ));
            }
        };
        Ok(Text { text, line, key })
    }

    fn parameters(
        &self,
        raw: &Entries<RawParameter>,
        def: &mut ComponentDef,
    ) -> Result<(), ComponentError> {
        for (name, value) in &raw.0 {
            let n = self.reserved(name)?;
            if def.parameter(&n).is_some() {
                return Err(self.at(name, format!("the parameter `{n}` is defined twice")));
            }
            let key = format!("the default of the parameter `{n}`");
            let span = value.span();
            let parameter = match value.get_ref() {
                RawParameter::Short(raw) => Parameter {
                    name: n,
                    default: self.text_at(raw, span, key, false)?,
                    unit: None,
                    min: None,
                    max: None,
                    description: None,
                },
                RawParameter::Full(table) => {
                    if let (Some(min), Some(max)) = (table.min, table.max)
                        && min > max
                    {
                        return Err(self.at(
                            name,
                            format!("the parameter `{n}`: `min` ({min}) is above `max` ({max})"),
                        ));
                    }
                    Parameter {
                        default: self.text(&table.default, key, false)?,
                        name: n,
                        unit: table.unit.clone(),
                        min: table.min,
                        max: table.max,
                        description: table.description.clone(),
                    }
                }
            };
            def.parameters.push(parameter);
        }
        Ok(())
    }

    /// A parameter's or state's name, which must not be one formulas reserve.
    fn reserved(&self, name: &Spanned<String>) -> Result<String, ComponentError> {
        let n = self.name(name)?;
        if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&n)) {
            return Err(self.at(
                name,
                format!("`{n}` is a reserved name: formulas read `time` as the simulation time, and `pi` and `e` as the constants"),
            ));
        }
        Ok(n)
    }

    fn states(&self, raw: &Entries<Raw>, def: &mut ComponentDef) -> Result<(), ComponentError> {
        for (name, value) in &raw.0 {
            let n = self.reserved(name)?;
            if def.parameter(&n).is_some() {
                return Err(self.at(
                    name,
                    format!("`{n}` is already a parameter; a state needs a name of its own"),
                ));
            }
            if def.states.iter().any(|s| s.name.eq_ignore_ascii_case(&n)) {
                return Err(self.at(name, format!("the state `{n}` is defined twice")));
            }
            let key = format!("the initial value of the state `{n}`");
            def.states.push(State {
                initial: self.text(value, key, true)?,
                name: n,
            });
        }
        Ok(())
    }

    /// A node a part connects to: a pin, an internal node or ground.
    fn node(
        &self,
        def: &ComponentDef,
        node: &Spanned<String>,
        key: &str,
    ) -> Result<String, ComponentError> {
        let name = node.get_ref();
        if name == "0" || def.node(name).is_some() {
            return Ok(name.clone());
        }
        Err(self.at(node, format!("{key}: {}", not_a_node(def, name))))
    }

    fn between(
        &self,
        def: &ComponentDef,
        between: &Names,
        part: &str,
    ) -> Result<[String; 2], ComponentError> {
        let nodes = between.get_ref();
        if nodes.len() != 2 {
            return Err(self.at(
                between,
                format!("{part}: `between` needs two nodes, got {}", nodes.len()),
            ));
        }
        let key = format!("the `between` of {part}");
        Ok([
            self.node(def, &nodes[0], &key)?,
            self.node(def, &nodes[1], &key)?,
        ])
    }

    fn model(&self, raw: &Entries<Raw>, part: &str) -> Result<Vec<(String, Text)>, ComponentError> {
        raw.0
            .iter()
            .map(|(key, value)| {
                let k = self.name(key)?.to_ascii_lowercase();
                let text = self.text(value, format!("the `{k}` of the model of {part}"), false)?;
                Ok((k, text))
            })
            .collect()
    }

    fn optional(
        &self,
        raw: &Option<Spanned<Raw>>,
        key: &str,
        part: &str,
    ) -> Result<Option<Text>, ComponentError> {
        raw.as_ref()
            .map(|r| self.text(r, format!("the `{key}` of {part}"), false))
            .transpose()
    }

    fn parts(&self, raw: &RawFile, def: &ComponentDef) -> Result<Vec<Part>, ComponentError> {
        let mut pending: Vec<Pending> = Vec::new();
        let mut add = |start: usize,
                       name: &Spanned<String>,
                       kind: PartKind,
                       lines: SubcomponentLines|
         -> Result<(), ComponentError> {
            pending.push(Pending {
                start,
                part: Part {
                    name: self.name(name)?,
                    line: self.line(start),
                    kind,
                    lines,
                },
            });
            Ok(())
        };
        let label =
            |table: &str, name: &Spanned<String>| format!("[[{table}]] `{}`", name.get_ref());
        let value = |raw: &Spanned<Raw>, key: &str, part: &str| {
            self.text(raw, format!("the `{key}` of {part}"), false)
        };

        for (table, list) in [
            ("resistor", &raw.resistor),
            ("voltage_source", &raw.voltage_source),
            ("current_source", &raw.current_source),
        ] {
            for item in list {
                let r = item.get_ref();
                let part = label(table, &r.name);
                let between = self.between(def, &r.between, &part)?;
                let value = value(&r.value, "value", &part)?;
                let kind = match table {
                    "resistor" => PartKind::Resistor { between, value },
                    "voltage_source" => PartKind::VoltageSource { between, value },
                    _ => PartKind::CurrentSource { between, value },
                };
                add(
                    item.span().start,
                    &r.name,
                    kind,
                    SubcomponentLines::default(),
                )?;
            }
        }
        for (table, list) in [("capacitor", &raw.capacitor), ("inductor", &raw.inductor)] {
            for item in list {
                let r = item.get_ref();
                let part = label(table, &r.name);
                let between = self.between(def, &r.between, &part)?;
                let value = value(&r.value, "value", &part)?;
                let ic = self.optional(&r.ic, "ic", &part)?;
                let kind = if table == "capacitor" {
                    PartKind::Capacitor { between, value, ic }
                } else {
                    PartKind::Inductor { between, value, ic }
                };
                add(
                    item.span().start,
                    &r.name,
                    kind,
                    SubcomponentLines::default(),
                )?;
            }
        }
        for item in &raw.switch {
            let r = item.get_ref();
            let part = label("switch", &r.name);
            let kind = PartKind::Switch {
                between: self.between(def, &r.between, &part)?,
                closed: value(&r.closed, "closed", &part)?,
                ron: self.optional(&r.ron, "ron", &part)?,
                roff: self.optional(&r.roff, "roff", &part)?,
            };
            add(
                item.span().start,
                &r.name,
                kind,
                SubcomponentLines::default(),
            )?;
        }
        for item in &raw.diode {
            let r = item.get_ref();
            let part = label("diode", &r.name);
            let key = format!("the terminals of {part}");
            let kind = PartKind::Diode {
                anode: self.node(def, &r.anode, &key)?,
                cathode: self.node(def, &r.cathode, &key)?,
                model: self.model(&r.model, &part)?,
            };
            add(
                item.span().start,
                &r.name,
                kind,
                SubcomponentLines::default(),
            )?;
        }
        for (table, polarity, list) in [
            ("npn", Polarity::N, &raw.npn),
            ("pnp", Polarity::P, &raw.pnp),
        ] {
            for item in list {
                let r = item.get_ref();
                let part = label(table, &r.name);
                let key = format!("the terminals of {part}");
                let kind = PartKind::Bjt {
                    polarity,
                    collector: self.node(def, &r.collector, &key)?,
                    base: self.node(def, &r.base, &key)?,
                    emitter: self.node(def, &r.emitter, &key)?,
                    model: self.model(&r.model, &part)?,
                };
                add(
                    item.span().start,
                    &r.name,
                    kind,
                    SubcomponentLines::default(),
                )?;
            }
        }
        for (table, polarity, list) in [
            ("nmos", Polarity::N, &raw.nmos),
            ("pmos", Polarity::P, &raw.pmos),
        ] {
            for item in list {
                let r = item.get_ref();
                let part = label(table, &r.name);
                let key = format!("the terminals of {part}");
                let source = self.node(def, &r.source, &key)?;
                let bulk = match &r.bulk {
                    Some(bulk) => self.node(def, bulk, &key)?,
                    None => source.clone(),
                };
                let kind = PartKind::Mosfet {
                    polarity,
                    drain: self.node(def, &r.drain, &key)?,
                    gate: self.node(def, &r.gate, &key)?,
                    source,
                    bulk,
                    l: self.optional(&r.l, "l", &part)?,
                    w: self.optional(&r.w, "w", &part)?,
                    model: self.model(&r.model, &part)?,
                };
                add(
                    item.span().start,
                    &r.name,
                    kind,
                    SubcomponentLines::default(),
                )?;
            }
        }
        for item in &raw.subcomponent {
            let r = item.get_ref();
            let part = label("subcomponent", &r.name);
            let component = self.name(&r.component)?;
            let mut lines = SubcomponentLines {
                component: self.line(r.component.span().start),
                connect: self.line(item.span().start),
                parameters: Vec::new(),
            };
            let mut connect = Vec::new();
            if let Some(raw_connect) = &r.connect {
                lines.connect = self.line(raw_connect.span().start);
                let key = format!("the `connect` of {part}");
                for (pin, node) in &raw_connect.get_ref().0 {
                    let pin_name = self.name(pin)?;
                    if connect
                        .iter()
                        .any(|(p, _): &(String, String)| p.eq_ignore_ascii_case(&pin_name))
                    {
                        return Err(self.at(
                            pin,
                            format!("{key}: the pin `{pin_name}` is connected twice"),
                        ));
                    }
                    let node = Spanned::new(node.span(), node.get_ref().clone());
                    connect.push((pin_name, self.node(def, &node, &key)?));
                }
            }
            let mut parameters = Vec::new();
            if let Some(raw_parameters) = &r.parameters {
                for (name, value) in &raw_parameters.get_ref().0 {
                    let n = self.name(name)?;
                    lines.parameters.push(self.line(name.span().start));
                    let key = format!("the parameter `{n}` of {part}");
                    parameters.push((n, self.text(value, key, false)?));
                }
            }
            let kind = PartKind::Subcomponent {
                component,
                connect,
                parameters,
                definition: None,
            };
            add(item.span().start, &r.name, kind, lines)?;
        }

        pending.sort_by_key(|p| p.start);
        let mut names: HashSet<String> = HashSet::new();
        let mut parts = Vec::with_capacity(pending.len());
        for Pending { part, start } in pending {
            if !names.insert(part.name.to_ascii_lowercase()) {
                // The line of its name: the part's own line is its table's header.
                let name_line = self.name_line_after(start, &part.name);
                return Err(self.error(name_line, format!("two parts are named `{}`", part.name)));
            }
            parts.push(part);
        }
        Ok(parts)
    }

    /// The line, from the one at `start` on, where `name = "<name>"` is written.
    fn name_line_after(&self, start: usize, name: &str) -> usize {
        let first = self.line(start);
        let quoted = format!("\"{name}\"");
        (first..first + 50)
            .find(|&l| {
                let text = self.line_text(l);
                text.starts_with("name") && text.contains(&quoted)
            })
            .unwrap_or(first)
    }

    fn rules(
        &self,
        raw: &[Spanned<RawWhen>],
        def: &ComponentDef,
    ) -> Result<Vec<Rule>, ComponentError> {
        let mut rules: Vec<Rule> = Vec::new();
        for (index, item) in raw.iter().enumerate() {
            let line = self.line(item.span().start);
            let r = item.get_ref();
            let (name, name_line) = match &r.name {
                Some(name) => (self.name(name)?, self.line(name.span().start)),
                None => (format!("when{}", index + 1), line),
            };
            if rules
                .iter()
                .any(|other| other.name.eq_ignore_ascii_case(&name))
            {
                return Err(self.error(name_line, format!("two rules are named `{name}`")));
            }
            let rule = format!("[[when]] `{name}`");
            let trigger = self.text(&r.trigger, format!("the trigger (`if`) of {rule}"), false)?;
            let mut guards = Vec::new();
            if let Some(raw_guards) = &r.guards {
                for (span, guard) in &raw_guards.get_ref().0 {
                    let span = span.clone().unwrap_or_else(|| raw_guards.span());
                    let key = format!("a condition in `while` of {rule}");
                    guards.push(self.text_at(guard, span, key, false)?);
                }
            }
            if r.set.get_ref().0.is_empty() {
                return Err(self.at(
                    &r.set,
                    format!("{rule}: `set` is empty; a rule must set at least one state"),
                ));
            }
            let mut set = Vec::new();
            for (state, value) in &r.set.get_ref().0 {
                let s = state.get_ref();
                let Some(declared) = def.states.iter().find(|d| d.name.eq_ignore_ascii_case(s))
                else {
                    let known = if def.states.is_empty() {
                        "the component has no states; declare them in [state]".to_string()
                    } else {
                        let names: Vec<&str> = def.states.iter().map(|d| d.name.as_str()).collect();
                        format!("the states are {}", names.join(", "))
                    };
                    return Err(self.at(
                        state,
                        format!("the `set` of {rule}: `{s}` is not a state variable; {known}"),
                    ));
                };
                let key = format!("the value of `{s}` in `set` of {rule}");
                set.push((declared.name.clone(), self.text(value, key, true)?));
            }
            rules.push(Rule {
                name,
                line,
                trigger,
                guards,
                set,
            });
        }
        Ok(rules)
    }

    // -----------------------------------------------------------------------------
    // Formulas
    // -----------------------------------------------------------------------------

    fn check_formulas(&self, def: &ComponentDef) -> Result<(), ComponentError> {
        use Reads::*;
        for parameter in &def.parameters {
            self.formula(def, &parameter.default, Parameters)?;
        }
        for state in &def.states {
            self.formula(def, &state.initial, Parameters)?;
        }
        for part in &def.parts {
            let mut texts: Vec<(&Text, Reads)> = Vec::new();
            match &part.kind {
                PartKind::Resistor { value, .. }
                | PartKind::VoltageSource { value, .. }
                | PartKind::CurrentSource { value, .. } => texts.push((value, Circuit)),
                PartKind::Capacitor { value, ic, .. } | PartKind::Inductor { value, ic, .. } => {
                    texts.push((value, Parameters));
                    texts.extend(ic.iter().map(|t| (t, Parameters)));
                }
                PartKind::Switch {
                    closed, ron, roff, ..
                } => {
                    texts.push((closed, ParametersAndStates));
                    texts.extend(ron.iter().chain(roff).map(|t| (t, Parameters)));
                }
                PartKind::Diode { model, .. } | PartKind::Bjt { model, .. } => {
                    texts.extend(model.iter().map(|(_, t)| (t, Parameters)));
                }
                PartKind::Mosfet { l, w, model, .. } => {
                    texts.extend(l.iter().chain(w).map(|t| (t, Parameters)));
                    texts.extend(model.iter().map(|(_, t)| (t, Parameters)));
                }
                PartKind::Subcomponent { parameters, .. } => {
                    texts.extend(parameters.iter().map(|(_, t)| (t, Parameters)));
                }
            }
            for (text, reads) in texts {
                self.formula(def, text, reads)?;
            }
        }
        for rule in &def.rules {
            self.trigger(def, &rule.trigger)?;
            for guard in &rule.guards {
                let expr = self.formula(def, guard, Circuit)?;
                if !matches!(expr, Expr::Compare(..)) {
                    return Err(self.error(
                        guard.line,
                        format!("{} must be a comparison, such as `V(a) > 1`", guard.key),
                    ));
                }
            }
            for (_, value) in &rule.set {
                self.formula(def, value, Circuit)?;
            }
        }
        Ok(())
    }

    fn trigger(&self, def: &ComponentDef, text: &Text) -> Result<(), ComponentError> {
        let expr = self.formula(def, text, Reads::Circuit)?;
        let problem = match &expr {
            Expr::Compare(Comparison::Eq | Comparison::Ne, ..) => {
                "must be `<`, `<=`, `>` or `>=`: an equality is almost never met exactly between two time points"
            }
            Expr::Compare(..) => return Ok(()),
            Expr::Logic(..) => "must be one comparison; put the other conditions in `while`",
            _ => "must be a comparison, such as `V(a) > 1`",
        };
        Err(self.error(text.line, format!("{} {problem}", text.key)))
    }

    /// Parses the formula `text` and checks every name it reads.
    fn formula(
        &self,
        def: &ComponentDef,
        text: &Text,
        reads: Reads,
    ) -> Result<Expr, ComponentError> {
        let fail = |message: String| self.error(text.line, message);
        let expr = parse(&text.text).map_err(|e| fail(format!("{}: {e}", text.key)))?;
        let mut problem = None;
        walk(&expr, &mut |e| {
            if problem.is_none() {
                problem = check_use(def, e, reads).map(|p| match p {
                    Problem::Reads(what) => format!(
                        "{what}; {} can only use {}",
                        text.key,
                        if reads == Reads::Parameters {
                            "parameters"
                        } else {
                            "parameters and states"
                        }
                    ),
                    Problem::Other(message) => format!("{}: {message}", text.key),
                });
            }
        });
        match problem {
            Some(message) => Err(fail(message)),
            None => Ok(expr),
        }
    }
}

/// Why a name in a formula cannot be used there.
enum Problem {
    /// It reads something its key may not read; says what.
    Reads(String),
    Other(String),
}

/// Checks one node of a formula's tree.
fn check_use(def: &ComponentDef, expr: &Expr, reads: Reads) -> Option<Problem> {
    let circuit = reads == Reads::Circuit;
    match expr {
        Expr::Name(name) => {
            let lower = name.to_ascii_lowercase();
            if def.parameter(name).is_some() || lower == "pi" || lower == "e" {
                return None;
            }
            if def.states.iter().any(|s| s.name.eq_ignore_ascii_case(name)) {
                return (reads == Reads::Parameters)
                    .then(|| Problem::Reads(format!("`{name}` is a state variable")));
            }
            if lower == "time" {
                return (!circuit).then(|| Problem::Reads("`time` is the simulation time".into()));
            }
            Some(Problem::Other(if reads == Reads::Parameters {
                format!("`{name}` is not a parameter of `{}`", def.name)
            } else {
                format!("`{name}` is not a parameter or a state of `{}`", def.name)
            }))
        }
        Expr::Voltage(a, b) => {
            if !circuit {
                let written = match b {
                    Some(b) => format!("V({a}, {b})"),
                    None => format!("V({a})"),
                };
                return Some(Problem::Reads(format!(
                    "`{written}` is a voltage of the circuit"
                )));
            }
            [Some(a), b.as_ref()]
                .into_iter()
                .flatten()
                .find(|n| *n != "0" && def.node(n).is_none())
                .map(|n| Problem::Other(not_a_node(def, n)))
        }
        Expr::Current(device) => {
            if !circuit {
                return Some(Problem::Reads(format!(
                    "`I({device})` is a current of the circuit"
                )));
            }
            match def
                .parts
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(device))
            {
                None => Some(Problem::Other(format!(
                    "`I({device})`: there is no part `{device}`"
                ))),
                Some(part) if !part.kind.has_branch_current() => Some(Problem::Other(format!(
                    "`I({device})`: `{}` is {}, which has no branch current; only voltage sources and inductors do",
                    part.name,
                    part.kind.description()
                ))),
                Some(_) => None,
            }
        }
        Expr::Call(name, _) if !is_function(name) => {
            Some(Problem::Other(format!("`{name}` is not a known function")))
        }
        _ => None,
    }
}

/// Calls `f` on every node of `expr`, parents first.
fn walk(expr: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(expr);
    match expr {
        Expr::Neg(x) | Expr::Not(x) => walk(x, f),
        Expr::Binary(_, a, b) | Expr::Compare(_, a, b) | Expr::Logic(_, a, b) => {
            walk(a, f);
            walk(b, f);
        }
        Expr::Conditional(c, a, b) => {
            walk(c, f);
            walk(a, f);
            walk(b, f);
        }
        Expr::Call(_, arguments) | Expr::Builtin(_, arguments) => {
            for argument in arguments {
                walk(argument, f);
            }
        }
        Expr::Number(_) | Expr::Name(_) | Expr::Voltage(..) | Expr::Current(_) | Expr::Input(_) => {
        }
    }
}

/// Why `name` is not a node of `def`.
fn not_a_node(def: &ComponentDef, name: &str) -> String {
    let pins = def.pins.join(", ");
    if def.nodes.is_empty() {
        format!(
            "`{name}` is not a pin ({pins}) or `0`; list internal nodes in `nodes` of [component]"
        )
    } else {
        format!(
            "`{name}` is not a pin ({pins}), an internal node ({}) or `0`",
            def.nodes.join(", ")
        )
    }
}
