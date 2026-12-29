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
    BoolExpr, ComponentDef, Control, DigitalKind, GENERATOR_SHAPES, Generator, Glow, GlowColor,
    Instrument, InstrumentKind, Lamp, LampShows, Light, LightShape, Lights, LogicKeys, LogicTable,
    Meter, MeterMode, Origin, Parameter, ParameterKind, Part, PartKind, PixelPlace, Pixels,
    Polarity, Rule, ScreenPlace, SerialLine, Shaft, Sound, State, Subcircuit, SubcomponentLines,
    Text, TurnedBy, check_generator_value,
};
use crate::symbol::RawSymbol;

/// The version of the format this crate reads.
const FORMAT: i64 = 1;

/// The most inputs a gate or an expression has, as in `simf-digital`.
const MAX_INPUTS: usize = 8;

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
    Full(Box<RawParameterTable>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawParameterTable {
    default: Option<Spanned<Raw>>,
    #[serde(rename = "type")]
    kind: Option<Spanned<String>>,
    unit: Option<String>,
    min: Option<f64>,
    max: Option<f64>,
    choices: Option<Spanned<Vec<String>>>,
    description: Option<String>,
    live: Option<bool>,
    control: Option<Spanned<String>>,
    file: Option<bool>,
    folder: Option<bool>,
}

impl<'de> Deserialize<'de> for RawParameter {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ParameterVisitor;
        impl<'de> Visitor<'de> for ParameterVisitor {
            type Value = RawParameter;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a default value, or a table with `default`, `type`, `unit`, `min`, `max`, `choices`, `description`, `live`, `control`, `file` and `folder`",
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
                    .map(|table| RawParameter::Full(Box::new(table)))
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
    generator: Vec<Spanned<RawGenerator>>,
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
    mcu: Vec<Spanned<RawMcu>>,
    #[serde(default)]
    chip: Vec<Spanned<RawMcu>>,
    #[serde(default)]
    when: Vec<Spanned<RawWhen>>,
    logic: Option<Spanned<RawLogic>>,
    #[serde(default)]
    buf: Vec<Spanned<RawOneInput>>,
    #[serde(default)]
    inv: Vec<Spanned<RawOneInput>>,
    #[serde(default)]
    and: Vec<Spanned<RawGate>>,
    #[serde(default)]
    nand: Vec<Spanned<RawGate>>,
    #[serde(default)]
    or: Vec<Spanned<RawGate>>,
    #[serde(default)]
    nor: Vec<Spanned<RawGate>>,
    #[serde(default)]
    xor: Vec<Spanned<RawGate>>,
    #[serde(default)]
    xnor: Vec<Spanned<RawGate>>,
    #[serde(default)]
    dflop: Vec<Spanned<RawDFlop>>,
    #[serde(default)]
    srflop: Vec<Spanned<RawSrFlop>>,
    #[serde(default)]
    tristate: Vec<Spanned<RawTristate>>,
    #[serde(default)]
    expression: Vec<Spanned<RawExpression>>,
    subcircuit: Option<Spanned<RawSubcircuit>>,
    symbol: Option<Spanned<RawSymbol>>,
    glow: Option<Spanned<RawGlow>>,
    lights: Option<Spanned<RawLights>>,
    shaft: Option<Spanned<RawShaft>>,
    sound: Option<Spanned<RawSound>>,
    screen: Option<Spanned<RawScreen>>,
    pixels: Option<Spanned<RawPixels>>,
    serial: Option<Spanned<RawSerial>>,
    instrument: Option<Spanned<RawInstrument>>,
    #[serde(default)]
    lamp: Vec<Spanned<RawLamp>>,
}

/// The `[subcircuit]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubcircuit {
    file: Spanned<String>,
    name: Spanned<String>,
    pins: Names,
}

/// The `[instrument]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInstrument {
    kind: Spanned<String>,
    mode: Option<Spanned<String>>,
    plus: Option<Spanned<String>>,
    minus: Option<Spanned<String>>,
    sense: Option<Spanned<String>>,
    window: Option<Spanned<String>>,
    channels: Option<Spanned<Vec<Spanned<String>>>>,
    source: Option<Spanned<String>>,
    output: Option<Spanned<String>>,
    display: Spanned<[Spanned<[f64; 2]>; 2]>,
}

/// A `[[lamp]]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLamp {
    name: Spanned<String>,
    at: Spanned<[f64; 2]>,
    #[serde(default)]
    label: String,
    between: Spanned<Vec<String>>,
    above: Spanned<toml::Value>,
    color: Option<Spanned<String>>,
    decode: Option<Spanned<String>>,
}

/// The `[serial]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSerial {
    pin: Spanned<String>,
    r: Spanned<String>,
    v: Option<Spanned<String>>,
    #[serde(default)]
    only_if_free: bool,
    channel: Option<Spanned<String>>,
    baud: Option<Spanned<i64>>,
}

/// The `[glow]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGlow {
    pin: Spanned<String>,
    full: Spanned<String>,
    color: Spanned<RawColor>,
}

/// A light's colour: "#rrggbb", or a table with one for each choice of a parameter.
enum RawColor {
    Fixed(String),
    By(Entries<String>),
}

impl<'de> Deserialize<'de> for RawColor {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ColorVisitor;
        impl<'de> Visitor<'de> for ColorVisitor {
            type Value = RawColor;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a colour \"#rrggbb\", or a table with `by`, a parameter with `choices`, and the colour of each choice",
                )
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<RawColor, E> {
                Ok(RawColor::Fixed(v.to_string()))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<RawColor, A::Error> {
                Entries::deserialize(de::value::MapAccessDeserializer::new(map)).map(RawColor::By)
            }
        }
        d.deserialize_any(ColorVisitor)
    }
}

/// The `[lights]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLights {
    full: Spanned<String>,
    color: Spanned<RawColor>,
    shapes: Vec<Spanned<RawLight>>,
}

/// An entry of `shapes` in the `[lights]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLight {
    name: Spanned<String>,
    diodes: Vec<String>,
    colors: Option<Vec<Spanned<String>>>,
    points: Option<Vec<Spanned<[f64; 2]>>>,
    center: Option<Spanned<[f64; 2]>>,
    radius: Option<f64>,
}

/// The `[screen]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScreen {
    chip: Spanned<String>,
    area: Spanned<Vec<Spanned<[f64; 2]>>>,
    color: Spanned<RawColor>,
}

/// The `[pixels]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPixels {
    chip: Spanned<String>,
    places: Spanned<Vec<Spanned<Vec<f64>>>>,
    size: Option<Spanned<f64>>,
    lights: Option<Spanned<Vec<usize>>>,
    color: Option<Spanned<RawColor>>,
}

/// The `[sound]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSound {
    frequency: Spanned<String>,
    at: Spanned<[f64; 2]>,
    reading: Spanned<[f64; 2]>,
}

/// The `[shaft]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawShaft {
    speed: Option<Spanned<String>>,
    angle: Option<Spanned<String>>,
    #[serde(default = "yes")]
    clockwise: bool,
    center: Spanned<[f64; 2]>,
    polygons: Vec<Spanned<Vec<Spanned<[f64; 2]>>>>,
    reading: Spanned<[f64; 2]>,
}

fn yes() -> bool {
    true
}

/// The `[logic]` table.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLogic {
    supply: Spanned<String>,
    ground: Spanned<String>,
    threshold: Option<Spanned<Raw>>,
    hysteresis: Option<Spanned<Raw>>,
    tpd: Option<Spanned<Raw>>,
    tt: Option<Spanned<Raw>>,
    ten: Option<Spanned<Raw>>,
    tdis: Option<Spanned<Raw>>,
    rout: Option<Spanned<Raw>>,
    rhigh: Option<Spanned<Raw>>,
    rlow: Option<Spanned<Raw>>,
}

impl RawLogic {
    fn keys(&self) -> [(&'static str, &Option<Spanned<Raw>>); 9] {
        [
            ("threshold", &self.threshold),
            ("hysteresis", &self.hysteresis),
            ("tpd", &self.tpd),
            ("tt", &self.tt),
            ("ten", &self.ten),
            ("tdis", &self.tdis),
            ("rout", &self.rout),
            ("rhigh", &self.rhigh),
            ("rlow", &self.rlow),
        ]
    }
}

/// A digital part's table: `name`, the keys of its kind, and the electrical keys that
/// any digital part may give over those of `[logic]`.
macro_rules! digital_table {
    ($(#[$doc:meta])* $raw:ident { $($field:ident: $ty:ty),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $raw {
            name: Spanned<String>,
            $($field: $ty,)*
            threshold: Option<Spanned<Raw>>,
            hysteresis: Option<Spanned<Raw>>,
            tpd: Option<Spanned<Raw>>,
            tt: Option<Spanned<Raw>>,
            rout: Option<Spanned<Raw>>,
            rhigh: Option<Spanned<Raw>>,
            rlow: Option<Spanned<Raw>>,
        }

        impl $raw {
            fn keys(&self) -> [(&'static str, &Option<Spanned<Raw>>); 7] {
                [
                    ("threshold", &self.threshold),
                    ("hysteresis", &self.hysteresis),
                    ("tpd", &self.tpd),
                    ("tt", &self.tt),
                    ("rout", &self.rout),
                    ("rhigh", &self.rhigh),
                    ("rlow", &self.rlow),
                ]
            }
        }
    };
}

digital_table!(
    /// `[[buf]]` and `[[inv]]`.
    RawOneInput {
        input: Spanned<String>,
        output: Spanned<String>,
    }
);

digital_table!(
    /// `[[and]]`, `[[nand]]`, `[[or]]`, `[[nor]]`, `[[xor]]` and `[[xnor]]`.
    RawGate {
        inputs: Names,
        output: Spanned<String>,
    }
);

digital_table!(
    /// `[[dflop]]`.
    RawDFlop {
        d: Spanned<String>,
        clk: Spanned<String>,
        pre: Option<Spanned<String>>,
        clr: Option<Spanned<String>>,
        q: Option<Spanned<String>>,
        qbar: Option<Spanned<String>>,
        start_high: Option<Spanned<Raw>>,
    }
);

digital_table!(
    /// `[[srflop]]`.
    RawSrFlop {
        s: Spanned<String>,
        r: Spanned<String>,
        q: Option<Spanned<String>>,
        qbar: Option<Spanned<String>>,
        start_high: Option<Spanned<Raw>>,
    }
);

digital_table!(
    /// `[[tristate]]`, which alone has enable and disable times.
    RawTristate {
        input: Spanned<String>,
        enable: Spanned<String>,
        output: Spanned<String>,
        ten: Option<Spanned<Raw>>,
        tdis: Option<Spanned<Raw>>,
    }
);

digital_table!(
    /// `[[expression]]`.
    RawExpression {
        inputs: Names,
        output: Spanned<String>,
        formula: Spanned<String>,
    }
);

type Names = Spanned<Vec<Spanned<String>>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHeader {
    name: Spanned<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    category: String,
    prefix: Option<Spanned<String>>,
    pins: Names,
    nodes: Option<Names>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTwoTerminal {
    name: Spanned<String>,
    between: Names,
    value: Spanned<Raw>,
    when: Option<Spanned<Raw>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGenerator {
    name: Spanned<String>,
    between: Names,
    shape: Spanned<String>,
    frequency: Spanned<Raw>,
    amplitude: Spanned<Raw>,
    offset: Option<Spanned<Raw>>,
    duty: Option<Spanned<Raw>>,
    symmetry: Option<Spanned<Raw>>,
    rise: Option<Spanned<Raw>>,
    when: Option<Spanned<Raw>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStorage {
    name: Spanned<String>,
    between: Names,
    value: Spanned<Raw>,
    ic: Option<Spanned<Raw>>,
    when: Option<Spanned<Raw>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSwitch {
    name: Spanned<String>,
    between: Names,
    closed: Spanned<Raw>,
    ron: Option<Spanned<Raw>>,
    roff: Option<Spanned<Raw>>,
    when: Option<Spanned<Raw>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDiode {
    name: Spanned<String>,
    anode: Spanned<String>,
    cathode: Spanned<String>,
    #[serde(default)]
    model: Entries<Raw>,
    when: Option<Spanned<Raw>>,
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
    when: Option<Spanned<Raw>>,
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
    when: Option<Spanned<Raw>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubcomponent {
    name: Spanned<String>,
    component: Spanned<String>,
    connect: Option<Spanned<Entries<String>>>,
    parameters: Option<Spanned<Entries<Raw>>>,
    when: Option<Spanned<Raw>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMcu {
    name: Spanned<String>,
    model: Spanned<String>,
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

pub(crate) struct Reader<'a> {
    pub(crate) text: &'a str,
    pub(crate) file: &'a str,
}

/// What a formula may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    Parameters,
    ParametersAndStates,
    /// Parameters and the voltage of the `[logic]` table's supply, `V(supply, ground)`.
    Supply,
    Circuit,
}

/// A digital part as read: where its table starts, its name, and what it is.
type DigitalPart<'r> = (usize, &'r Spanned<String>, PartKind);

/// A part being read, with its position in the file.
struct Pending {
    start: usize,
    part: Part,
}

impl Reader<'_> {
    pub(crate) fn line(&self, offset: usize) -> usize {
        let end = offset.min(self.text.len());
        self.text.as_bytes()[..end]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1
    }

    pub(crate) fn error(&self, line: usize, message: impl Into<String>) -> ComponentError {
        ComponentError {
            file: self.file.to_string(),
            line,
            message: message.into(),
        }
    }

    pub(crate) fn at<T>(&self, spanned: &Spanned<T>, message: impl Into<String>) -> ComponentError {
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
    pub(crate) fn toml_error(&self, error: &toml::de::Error) -> ComponentError {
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
        self.check_format("a component file")?;
        let raw: RawFile = toml::from_str(self.text).map_err(|e| self.toml_error(&e))?;

        let mut def = self.header(&raw.component)?;
        def.symbol = raw
            .symbol
            .as_ref()
            .map(|symbol| self.symbol(symbol, Some(&def.pins)))
            .transpose()?;
        self.parameters(&raw.parameters, &mut def)?;
        if let Some(symbol) = &raw.symbol {
            self.symbol_controls(symbol, &mut def)?;
        }
        let stick = |p: &&Parameter| p.control == Some(Control::Stick);
        if def.symbol.as_ref().is_none_or(|s| s.controls.is_empty())
            && let Some(p) = def.parameters.iter().find(stick)
        {
            return Err(self.error(
                1,
                format!(
                    "the live parameter `{}` is a stick, which is pushed on a pad: give it one in [symbol]'s `controls`",
                    p.name
                ),
            ));
        }
        def.glow = raw
            .glow
            .as_ref()
            .map(|glow| self.glow(glow, &def))
            .transpose()?;
        def.serial = raw
            .serial
            .as_ref()
            .map(|serial| self.serial(serial, &def))
            .transpose()?;
        def.lamps = self.lamps(&raw.lamp, &def)?;
        self.states(&raw.state, &mut def)?;
        def.logic = raw
            .logic
            .as_ref()
            .map(|logic| self.logic(logic, &def))
            .transpose()?;
        def.parts = self.parts(&raw, &def)?;
        self.check_logic(&def)?;
        def.lights = raw
            .lights
            .as_ref()
            .map(|lights| self.lights(lights, &def))
            .transpose()?;
        def.screen = raw
            .screen
            .as_ref()
            .map(|screen| self.screen(screen, &def))
            .transpose()?;
        def.pixels = raw
            .pixels
            .as_ref()
            .map(|pixels| self.pixels(pixels, &def))
            .transpose()?;
        if let (Some(_), Some(pixels)) = (&raw.screen, &raw.pixels) {
            return Err(self.at(pixels, "a component has a [screen] or [pixels], not both"));
        }
        def.shaft = raw
            .shaft
            .as_ref()
            .map(|shaft| self.shaft(shaft, &def))
            .transpose()?;
        def.sound = raw
            .sound
            .as_ref()
            .map(|sound| self.sound(sound, &def))
            .transpose()?;
        def.rules = self.rules(&raw.when, &def)?;
        self.check_formulas(&def)?;
        self.check_generators(&def)?;
        def.subcircuit = raw
            .subcircuit
            .as_ref()
            .map(|subcircuit| self.subcircuit(subcircuit, &def))
            .transpose()?;
        def.instrument = raw
            .instrument
            .as_ref()
            .map(|instrument| self.instrument(instrument, &def))
            .transpose()?;
        Ok(def)
    }

    /// The `[subcircuit]` table. The component is then that circuit alone: with parts or
    /// memory beside it, their names could clash with those of the vendor's file.
    fn subcircuit(
        &self,
        raw: &Spanned<RawSubcircuit>,
        def: &ComponentDef,
    ) -> Result<Subcircuit, ComponentError> {
        let table = raw.get_ref();
        let own = [
            ("node", def.nodes.first()),
            ("part", def.parts.first().map(|p| &p.name)),
            ("state", def.states.first().map(|s| &s.name)),
        ];
        if let Some((what, name)) = own.iter().find_map(|(w, n)| n.map(|n| (w, n))) {
            return Err(self.at(
                raw,
                format!(
                    "a component with [subcircuit] is the vendor's circuit alone; it cannot have the {what} `{name}` as well"
                ),
            ));
        }
        let file = table.file.get_ref().trim();
        if file.is_empty() {
            return Err(self.at(&table.file, "the `file` of [subcircuit] is empty"));
        }
        let name = table.name.get_ref().trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(self.at(
                &table.name,
                format!(
                    "the `name` of [subcircuit] must be one word, the name after `.subckt`, not `{name}`"
                ),
            ));
        }
        if table.pins.get_ref().is_empty() {
            return Err(self.at(
                &table.pins,
                "the `pins` of [subcircuit] is empty; list the component's pin for each node of the `.subckt` line, in its order",
            ));
        }
        let pins = table
            .pins
            .get_ref()
            .iter()
            .map(|pin| match pin.get_ref().as_str() {
                "0" => Ok("0".to_string()),
                name => def.node(name).map(str::to_string).ok_or_else(|| {
                    self.at(
                        pin,
                        format!(
                            "the `pins` of [subcircuit]: `{name}` is not a pin of the component ({})",
                            def.pins.join(", ")
                        ),
                    )
                }),
            })
            .collect::<Result<_, _>>()?;
        Ok(Subcircuit {
            file: file.to_string(),
            name: name.to_string(),
            pins,
            file_line: self.line(table.file.span().start),
            name_line: self.line(table.name.span().start),
            pins_line: self.line(table.pins.span().start),
        })
    }

    /// Checks that the text is TOML and starts with the format this crate reads. `what`
    /// is the kind of file, as messages name it: "a component file".
    pub(crate) fn check_format(&self, what: &str) -> Result<(), ComponentError> {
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
                    format!("missing key `format`; {what} starts with `format = {FORMAT}`"),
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
        Ok(())
    }

    /// Checks that `name` can name a pin, node, part, parameter or state: letters,
    /// digits and `_`, starting with a letter or `_`.
    pub(crate) fn name(&self, name: &Spanned<String>) -> Result<String, ComponentError> {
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

    /// Checks that `name` can name a component: letters, digits and `_`. It may start
    /// with a digit, as part numbers do (`74hc00`).
    fn component_name(&self, name: &Spanned<String>) -> Result<String, ComponentError> {
        let text = name.get_ref();
        if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            Ok(text.clone())
        } else {
            Err(self.at(
                name,
                format!("`{text}` is not a valid name; use letters, digits and `_`"),
            ))
        }
    }

    /// The `prefix` key, trimmed: empty, or a letter, then letters, digits and `_`, not
    /// ending in a digit (a number follows it in a part's name: `U` + `1`).
    fn prefix(&self, prefix: &Spanned<String>) -> Result<String, ComponentError> {
        let text = prefix.get_ref().trim();
        let mut chars = text.chars();
        let valid = text.is_empty()
            || (chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !text.ends_with(|c: char| c.is_ascii_digit()));
        if valid {
            Ok(text.to_string())
        } else {
            Err(self.at(
                prefix,
                format!(
                    "`{text}` is not a valid prefix; use a letter, then letters, digits and `_`, not ending in a digit"
                ),
            ))
        }
    }

    fn header(&self, raw: &Spanned<RawHeader>) -> Result<ComponentDef, ComponentError> {
        let header = raw.get_ref();
        let name = self.component_name(&header.name)?;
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
            title: header.title.trim().to_string(),
            category: header.category.trim().to_string(),
            prefix: match &header.prefix {
                Some(p) => self.prefix(p)?,
                None => String::new(),
            },
            pins,
            nodes,
            parameters: Vec::new(),
            parts: Vec::new(),
            subcircuit: None,
            states: Vec::new(),
            rules: Vec::new(),
            logic: None,
            symbol: None,
            glow: None,
            serial: None,
            lamps: Vec::new(),
            lights: None,
            shaft: None,
            screen: None,
            pixels: None,
            sound: None,
            instrument: None,
            file: self.file.to_string(),
            origin: Origin::Text,
            name_line: self.line(header.name.span().start),
        })
    }

    /// The value `raw` as text. Booleans are allowed only where `booleans` says so.
    /// A generator's `shape`: a shape's name, or the name of a text parameter that
    /// holds one (checked when the circuit is built).
    fn shape(
        &self,
        def: &ComponentDef,
        raw: &Spanned<String>,
        part: &str,
    ) -> Result<Text, ComponentError> {
        let line = self.line(raw.span().start);
        let key = format!("the `shape` of {part}");
        let text = raw.get_ref().trim().to_string();
        let named = GENERATOR_SHAPES
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&text));
        if named || def.text_parameter(&text).is_some() {
            return Ok(Text { text, line, key });
        }
        let message = match def.parameter(&text) {
            Some(p) => format!(
                "{key} names `{}`, a number parameter; it must be a shape or a text parameter",
                p.name
            ),
            None => format!(
                "{key} must be `sine`, `square` or `triangle`, or the name of a text parameter, not `{text}`"
            ),
        };
        Err(self.error(line, message))
    }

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
                    kind: ParameterKind::Number,
                    default: Some(self.text_at(raw, span, key, false)?),
                    unit: None,
                    min: None,
                    max: None,
                    choices: Vec::new(),
                    description: None,
                    live: false,
                    control: None,
                    file: false,
                    folder: false,
                },
                RawParameter::Full(table) => {
                    let choices = self.choices(&n, name, table)?;
                    let kind = match &table.kind {
                        None => ParameterKind::Number,
                        Some(kind) => match kind.get_ref().as_str() {
                            "number" => ParameterKind::Number,
                            "text" => ParameterKind::Text,
                            other => {
                                return Err(self.at(
                                    kind,
                                    format!(
                                        "the parameter `{n}`: `type` is \"number\" or \"text\", not \"{other}\""
                                    ),
                                ));
                            }
                        },
                    };
                    if kind == ParameterKind::Text
                        && (table.min.is_some() || table.max.is_some() || table.unit.is_some())
                    {
                        return Err(self.at(
                            name,
                            format!(
                                "the text parameter `{n}` cannot have `min`, `max` or `unit`: they are for numbers"
                            ),
                        ));
                    }
                    let live = table.live.unwrap_or(false);
                    if live && kind == ParameterKind::Text {
                        return Err(self.at(
                            name,
                            format!(
                                "the text parameter `{n}` cannot be live: only a number can change during a run"
                            ),
                        ));
                    }
                    let control = self.control(&n, table, live)?;
                    let file = table.file.unwrap_or(false);
                    if file && kind != ParameterKind::Text {
                        return Err(self.at(
                            name,
                            format!(
                                "the parameter `{n}` cannot have `file`: only a text parameter names a file"
                            ),
                        ));
                    }
                    let folder = table.folder.unwrap_or(false);
                    if folder && !file {
                        return Err(self.at(
                            name,
                            format!(
                                "the parameter `{n}` cannot have `folder` without `file`: it says that the file may be a folder"
                            ),
                        ));
                    }
                    if let (Some(min), Some(max)) = (table.min, table.max)
                        && min > max
                    {
                        return Err(self.at(
                            name,
                            format!("the parameter `{n}`: `min` ({min}) is above `max` ({max})"),
                        ));
                    }
                    let default = match &table.default {
                        // An empty text is "none": a model's optional file, for one.
                        Some(default)
                            if kind == ParameterKind::Text
                                && matches!(default.get_ref(), Raw::Text(t) if t.trim().is_empty()) =>
                        {
                            let line = self.line(default.span().start);
                            Some(Text {
                                text: String::new(),
                                line,
                                key,
                            })
                        }
                        Some(default) => Some(self.text(default, key, false)?),
                        None if kind == ParameterKind::Text => None,
                        None => {
                            return Err(self.at(
                                name,
                                format!(
                                    "the parameter `{n}` needs a `default`; only a text parameter may have none"
                                ),
                            ));
                        }
                    };
                    // In the list's spelling.
                    let default = match default {
                        Some(text) if !choices.is_empty() => Some(Text {
                            text: choices
                                .iter()
                                .find(|c| c.eq_ignore_ascii_case(&text.text))
                                .cloned()
                                .ok_or_else(|| {
                                    self.error(
                                        text.line,
                                        format!(
                                            "the default of the parameter `{n}` is one of its choices, {}, not `{}`",
                                            choices.join(", "),
                                            text.text
                                        ),
                                    )
                                })?,
                            ..text
                        }),
                        default => default,
                    };
                    Parameter {
                        default,
                        choices,
                        kind,
                        name: n,
                        unit: table.unit.clone(),
                        min: table.min,
                        max: table.max,
                        description: table.description.clone(),
                        live,
                        control,
                        file,
                        folder,
                    }
                }
            };
            def.parameters.push(parameter);
            // A choice's name in formulas is a name like any other.
            let clash = def.choice_constants().find_map(|(constant, _)| {
                def.parameter(&constant)
                    .map(|_| format!("`{constant}`, the name of a choice in formulas, is also the name of a parameter"))
                    .or_else(|| {
                        let same = |(c, _): &(String, usize)| c.eq_ignore_ascii_case(&constant);
                        (def.choice_constants().filter(same).count() > 1).then(|| {
                            format!("`{constant}` would be the name in formulas of two choices")
                        })
                    })
            });
            if let Some(clash) = clash {
                return Err(self.at(name, clash));
            }
        }
        Ok(())
    }

    /// The names the parameter `n` is chosen from (its `choices`); none if it has no such
    /// key.
    fn choices(
        &self,
        n: &str,
        name: &Spanned<String>,
        table: &RawParameterTable,
    ) -> Result<Vec<String>, ComponentError> {
        let Some(choices) = &table.choices else {
            return Ok(Vec::new());
        };
        let list = choices.get_ref();
        let problem = if table.kind.is_some()
            || table.min.is_some()
            || table.max.is_some()
            || table.unit.is_some()
            || table.live.unwrap_or(false)
        {
            Some("a parameter with `choices` has no `type`, `min`, `max` or `unit`, and cannot be live".to_string())
        } else if list.len() < 2 {
            Some("`choices` lists two names or more".to_string())
        } else {
            list.iter().enumerate().find_map(|(k, choice)| {
                let named = choice.starts_with(|c: char| c.is_ascii_alphabetic())
                    && choice.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !named {
                    Some(format!(
                        "`{choice}` cannot be a choice: a choice is a name of letters, digits and `_`, and starts with a letter"
                    ))
                } else if list[..k].iter().any(|c| c.eq_ignore_ascii_case(choice)) {
                    Some(format!("`choices` has `{choice}` twice"))
                } else {
                    None
                }
            })
        };
        match problem {
            Some(problem) => Err(self.at(name, format!("the parameter `{n}`: {problem}"))),
            None => Ok(list.clone()),
        }
    }

    /// A parameter's `control`: how a live parameter is worked (a knob unless it says
    /// otherwise); `None` for a parameter that is not live, which may not have one.
    fn control(
        &self,
        n: &str,
        table: &RawParameterTable,
        live: bool,
    ) -> Result<Option<Control>, ComponentError> {
        let control = match &table.control {
            None if !live => return Ok(None),
            None => Control::Knob,
            Some(control) if !live => {
                return Err(self.at(
                    control,
                    format!(
                        "the parameter `{n}` has a `control`, but only a live parameter (`live = true`) is worked during a run"
                    ),
                ));
            }
            Some(control) => match control.get_ref().as_str() {
                "knob" => Control::Knob,
                "press" => Control::Press,
                "toggle" => Control::Toggle,
                "stick" => Control::Stick,
                "date" => Control::Date,
                "time" => Control::Time,
                other => {
                    return Err(self.at(
                        control,
                        format!(
                            "the parameter `{n}`: `control` is \"knob\", \"press\", \"toggle\", \"stick\", \"date\" or \"time\", not \"{other}\""
                        ),
                    ));
                }
            },
        };
        let line = match &table.control {
            Some(control) => self.line(control.span().start),
            None => self.line(table.default.as_ref().map_or(0, |d| d.span().start)),
        };
        match control {
            Control::Knob | Control::Stick if table.min.is_none() || table.max.is_none() => {
                let what = match control {
                    Control::Knob => "a knob, which turns",
                    _ => "a stick, which moves",
                };
                Err(self.error(
                    line,
                    format!(
                        "the live parameter `{n}` is {what} between two ends: it needs `min` and `max`"
                    ),
                ))
            }
            Control::Stick if table.min == table.max => Err(self.error(
                line,
                format!("the live parameter `{n}` is a stick: its `min` and `max` cannot be the same"),
            )),
            Control::Press | Control::Toggle
                if table.min.is_some_and(|min| min > 0.0)
                    || table.max.is_some_and(|max| max < 1.0) =>
            {
                Err(self.error(
                    line,
                    format!(
                        "the live parameter `{n}` is a button or a switch, which is 0 or 1: its `min` and `max` must allow both 0 and 1"
                    ),
                ))
            }
            Control::Date | Control::Time if table.min.is_some() || table.max.is_some() => {
                Err(self.error(
                    line,
                    format!(
                        "the live parameter `{n}` is a date or a time, which has its own limits: leave `min` and `max` out"
                    ),
                ))
            }
            _ => Ok(Some(control)),
        }
    }

    /// The `[glow]` table, read once the pins and parameters are.
    fn glow(&self, raw: &Spanned<RawGlow>, def: &ComponentDef) -> Result<Glow, ComponentError> {
        let raw = raw.get_ref();
        let pin = def
            .pins
            .iter()
            .find(|p| p.eq_ignore_ascii_case(raw.pin.get_ref()))
            .ok_or_else(|| {
                self.at(
                    &raw.pin,
                    format!("[glow]: the component has no pin `{}`", raw.pin.get_ref()),
                )
            })?
            .clone();
        let full = self.full("[glow]", &raw.full, def)?;
        let color = self.color("[glow]", &raw.color, def)?;
        Ok(Glow { pin, full, color })
    }

    /// The current at which what the table `table` lights is fully lit: a number
    /// parameter's name, or a value.
    fn full(
        &self,
        table: &str,
        raw: &Spanned<String>,
        def: &ComponentDef,
    ) -> Result<String, ComponentError> {
        let full_text = raw.get_ref().trim();
        Ok(match def.parameter(full_text) {
            Some(p) if p.kind == ParameterKind::Number => {
                let default = p.default.as_ref().map(|d| d.text.as_str()).unwrap_or("");
                match simf_expr::parse_value(default) {
                    Some(value) if value > 0.0 => p.name.clone(),
                    Some(_) => {
                        return Err(self.at(
                            raw,
                            format!(
                                "{table}: `full` must be above 0, and the default of `{}` is {default}",
                                p.name
                            ),
                        ));
                    }
                    None => {
                        return Err(self.at(
                            raw,
                            format!(
                                "{table}: `full` names `{}`, whose default is a formula; it must be a plain value, as a schematic editor reads it without the circuit",
                                p.name
                            ),
                        ));
                    }
                }
            }
            _ => match simf_expr::parse_value(full_text) {
                Some(value) if value > 0.0 => full_text.to_string(),
                Some(value) => {
                    return Err(
                        self.at(raw, format!("{table}: `full` must be above 0, not {value}"))
                    );
                }
                None => {
                    return Err(self.at(
                        raw,
                        format!(
                            "{table}: `full` is the current at which it is fully lit: the name of a number parameter or a value, not `{full_text}`"
                        ),
                    ));
                }
            },
        })
    }

    /// The colour of the light of the table `table`.
    fn color(
        &self,
        table: &str,
        raw: &Spanned<RawColor>,
        def: &ComponentDef,
    ) -> Result<GlowColor, ComponentError> {
        let fail = |message: String| self.at(raw, format!("{table}: {message}"));
        let hex = |text: &str| {
            hex_color(text).ok_or_else(|| {
                fail(format!(
                    "`color` is written \"#rrggbb\" (hexadecimal), not \"{text}\""
                ))
            })
        };
        let entries = match raw.get_ref() {
            RawColor::Fixed(text) => return hex(text).map(GlowColor::Fixed),
            RawColor::By(entries) => &entries.0,
        };
        let by = entries
            .iter()
            .find(|(key, _)| key.get_ref() == "by")
            .map(|(_, value)| value.get_ref())
            .ok_or_else(|| {
                fail(
                    "a table of colours needs `by`, the parameter whose choices they are for"
                        .into(),
                )
            })?;
        let parameter = def
            .parameter(by)
            .filter(|p| !p.choices.is_empty())
            .ok_or_else(|| fail(format!("`{by}` is not a parameter with `choices`")))?;
        if let Some((key, _)) = entries
            .iter()
            .find(|(key, _)| key.get_ref() != "by" && parameter.choice(key.get_ref()).is_none())
        {
            return Err(fail(format!(
                "`{}` is not a choice of `{}`: they are {}",
                key.get_ref(),
                parameter.name,
                parameter.choices.join(", ")
            )));
        }
        let colors = parameter
            .choices
            .iter()
            .map(|choice| {
                entries
                    .iter()
                    .find(|(key, _)| key.get_ref().eq_ignore_ascii_case(choice))
                    .ok_or_else(|| fail(format!("`color` has none for `{choice}`")))
                    .and_then(|(_, value)| hex(value.get_ref()))
            })
            .collect::<Result<_, _>>()?;
        Ok(GlowColor::By {
            parameter: parameter.name.clone(),
            colors,
        })
    }

    /// The `[instrument]` table, read once the pins, parameters, parts and symbol are.
    fn instrument(
        &self,
        raw: &Spanned<RawInstrument>,
        def: &ComponentDef,
    ) -> Result<Instrument, ComponentError> {
        let fail = |spanned_start: usize, message: String| {
            self.error(self.line(spanned_start), format!("[instrument]: {message}"))
        };
        let table = raw.span().start;
        let raw = raw.get_ref();
        if def.symbol.is_none() {
            return Err(fail(
                table,
                "an instrument needs a [symbol] to draw its display on".into(),
            ));
        }
        let pin = |name: &Spanned<String>| -> Result<String, ComponentError> {
            def.pins
                .iter()
                .find(|p| p.eq_ignore_ascii_case(name.get_ref()))
                .cloned()
                .ok_or_else(|| {
                    fail(
                        name.span().start,
                        format!("the component has no pin `{}`", name.get_ref()),
                    )
                })
        };
        let not_a_scope = |reads: &str| -> Result<(), ComponentError> {
            match &raw.channels {
                Some(channels) => Err(fail(
                    channels.span().start,
                    format!("`channels` are an oscilloscope's; {reads}"),
                )),
                None => Ok(()),
            }
        };
        let not_a_generator = |reads: &str| -> Result<(), ComponentError> {
            let keys = [("source", &raw.source), ("output", &raw.output)];
            match keys.iter().find(|(_, v)| v.is_some()) {
                Some((key, Some(value))) => Err(fail(
                    value.span().start,
                    format!("`{key}` is a generator's; {reads}"),
                )),
                _ => Ok(()),
            }
        };
        let kind = match raw.kind.get_ref().as_str() {
            "voltmeter" => {
                not_a_scope("a voltmeter reads between `plus` and `minus`")?;
                not_a_generator("a voltmeter reads between `plus` and `minus`")?;
                if let Some(sense) = &raw.sense {
                    return Err(fail(
                        sense.span().start,
                        "`sense` is an ammeter's; a voltmeter reads between `plus` and `minus`"
                            .into(),
                    ));
                }
                let (Some(plus), Some(minus)) = (&raw.plus, &raw.minus) else {
                    return Err(fail(
                        table,
                        "a voltmeter needs `plus` and `minus`, the pins it reads between".into(),
                    ));
                };
                let (plus, minus_name) = (pin(plus)?, pin(minus)?);
                if plus == minus_name {
                    return Err(fail(
                        minus.span().start,
                        "`plus` and `minus` are the same pin".into(),
                    ));
                }
                InstrumentKind::Voltmeter {
                    plus,
                    minus: minus_name,
                    meter: self.meter(raw, def, table)?,
                }
            }
            "ammeter" => {
                not_a_scope("an ammeter reads its `sense`")?;
                not_a_generator("an ammeter reads its `sense`")?;
                if let Some(extra) = raw.plus.as_ref().or(raw.minus.as_ref()) {
                    return Err(fail(
                        extra.span().start,
                        "`plus` and `minus` are a voltmeter's; an ammeter reads its `sense`".into(),
                    ));
                }
                let Some(sense) = &raw.sense else {
                    return Err(fail(
                        table,
                        "an ammeter needs `sense`, the [[voltage_source]] whose current it reads"
                            .into(),
                    ));
                };
                let wanted = "`sense` must name a [[voltage_source]] of the component, whose current the ammeter reads";
                let part = def
                    .parts
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(sense.get_ref()));
                match part {
                    None => {
                        return Err(fail(
                            sense.span().start,
                            format!("{wanted}; there is no part `{}`", sense.get_ref()),
                        ));
                    }
                    Some(part) if !matches!(part.kind, PartKind::VoltageSource { .. }) => {
                        return Err(fail(
                            sense.span().start,
                            format!("{wanted}; `{}` is {}", part.name, part.kind.description()),
                        ));
                    }
                    Some(part) if part.when.is_some() => {
                        return Err(fail(
                            sense.span().start,
                            format!(
                                "`sense` names `{}`, which has a `when`; the part an ammeter reads must always be built",
                                part.name
                            ),
                        ));
                    }
                    Some(part) => InstrumentKind::Ammeter {
                        sense: part.name.clone(),
                        meter: self.meter(raw, def, table)?,
                    },
                }
            }
            "oscilloscope" => {
                not_a_generator("an oscilloscope shows its `channels`")?;
                let meter_keys = [
                    ("mode", &raw.mode),
                    ("window", &raw.window),
                    ("plus", &raw.plus),
                    ("minus", &raw.minus),
                    ("sense", &raw.sense),
                ];
                if let Some((key, Some(value))) = meter_keys.iter().find(|(_, v)| v.is_some()) {
                    return Err(fail(
                        value.span().start,
                        format!("`{key}` is a meter's; an oscilloscope shows its `channels`"),
                    ));
                }
                let Some(listed) = &raw.channels else {
                    return Err(fail(
                        table,
                        "an oscilloscope needs `channels`, the pins it shows (1 to 4)".into(),
                    ));
                };
                let count = listed.get_ref().len();
                if !(1..=4).contains(&count) {
                    return Err(fail(
                        listed.span().start,
                        format!("an oscilloscope has 1 to 4 `channels`, not {count}"),
                    ));
                }
                let mut channels: Vec<String> = Vec::new();
                for name in listed.get_ref() {
                    let channel = pin(name)?;
                    if channels.contains(&channel) {
                        return Err(fail(
                            name.span().start,
                            format!("`channels` names pin `{channel}` twice"),
                        ));
                    }
                    channels.push(channel);
                }
                InstrumentKind::Oscilloscope { channels }
            }
            "generator" => {
                let drives = "a generator drives its `source`";
                not_a_scope(drives)?;
                let meter_keys = [
                    ("mode", &raw.mode),
                    ("window", &raw.window),
                    ("plus", &raw.plus),
                    ("minus", &raw.minus),
                    ("sense", &raw.sense),
                ];
                if let Some((key, Some(value))) = meter_keys.iter().find(|(_, v)| v.is_some()) {
                    return Err(fail(
                        value.span().start,
                        format!("`{key}` is a meter's; {drives}"),
                    ));
                }
                let Some(source) = &raw.source else {
                    return Err(fail(
                        table,
                        "a generator needs `source`, the [[generator]] its panel drives".into(),
                    ));
                };
                let wanted = "`source` must name a [[generator]] of the component";
                let part = def
                    .parts
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(source.get_ref()));
                let source_name = match part {
                    None => {
                        return Err(fail(
                            source.span().start,
                            format!("{wanted}; there is no part `{}`", source.get_ref()),
                        ));
                    }
                    Some(part) if !matches!(part.kind, PartKind::Generator(_)) => {
                        return Err(fail(
                            source.span().start,
                            format!("{wanted}; `{}` is {}", part.name, part.kind.description()),
                        ));
                    }
                    Some(part) if part.when.is_some() => {
                        return Err(fail(
                            source.span().start,
                            format!(
                                "`source` names `{}`, which has a `when`; the part a generator's panel drives must always be built",
                                part.name
                            ),
                        ));
                    }
                    Some(part) => part.name.clone(),
                };
                let Some(output) = &raw.output else {
                    return Err(fail(
                        table,
                        "a generator needs `output`, the live parameter its OUTPUT key turns on and off"
                            .into(),
                    ));
                };
                let wanted = "`output` must name a live parameter from 0 to 1, which OUTPUT flips";
                let output_name = match def.parameter(output.get_ref()) {
                    Some(p) if p.live && p.min == Some(0.0) && p.max == Some(1.0) => p.name.clone(),
                    found => {
                        let problem = match found {
                            None => format!("there is no parameter `{}`", output.get_ref()),
                            Some(p) if !p.live => format!("`{}` is not live", p.name),
                            Some(p) => format!(
                                "`{}` goes from {} to {}",
                                p.name,
                                p.min.map_or("any value".to_string(), |v| v.to_string()),
                                p.max.map_or("any value".to_string(), |v| v.to_string()),
                            ),
                        };
                        return Err(fail(output.span().start, format!("{wanted}; {problem}")));
                    }
                };
                InstrumentKind::Generator {
                    source: source_name,
                    output: output_name,
                }
            }
            other => {
                return Err(fail(
                    raw.kind.span().start,
                    format!(
                        "`kind` is \"voltmeter\", \"ammeter\", \"oscilloscope\" or \"generator\", not \"{other}\""
                    ),
                ));
            }
        };
        let [first, second] = raw.display.get_ref();
        let (a, b) = (self.point(first)?, self.point(second)?);
        if !(b[0] > a[0] && b[1] > a[1]) {
            return Err(fail(
                raw.display.span().start,
                "`display` is the box [[left, top], [right, bottom]], with right > left and bottom > top".into(),
            ));
        }
        Ok(Instrument {
            kind,
            display: [a, b],
        })
    }

    /// A meter's `mode` and `window`, read once its kind's keys are.
    fn meter(
        &self,
        raw: &RawInstrument,
        def: &ComponentDef,
        table: usize,
    ) -> Result<Meter, ComponentError> {
        let fail = |spanned_start: usize, message: String| {
            self.error(self.line(spanned_start), format!("[instrument]: {message}"))
        };
        let Some(mode) = &raw.mode else {
            return Err(fail(table, "a meter needs `mode`, \"dc\" or \"ac\"".into()));
        };
        let mode = match mode.get_ref().as_str() {
            "dc" => MeterMode::Dc,
            "ac" => MeterMode::Ac,
            other => {
                return Err(fail(
                    mode.span().start,
                    format!("`mode` is \"dc\" or \"ac\", not \"{other}\""),
                ));
            }
        };
        let Some(window) = &raw.window else {
            return Err(fail(
                table,
                "a meter needs `window`, the number parameter that holds the time each reading is taken over".into(),
            ));
        };
        let window_at = window.span().start;
        let raw_window = window;
        let window = match def.parameter(raw_window.get_ref().trim()) {
            Some(p) if p.kind == ParameterKind::Number => {
                let default = p.default.as_ref().map(|d| d.text.as_str()).unwrap_or("");
                match simf_expr::parse_value(default) {
                    Some(value) if value > 0.0 => p.name.clone(),
                    Some(_) => {
                        return Err(fail(
                            window_at,
                            format!(
                                "`window` names `{}`, whose default is {default}; the window must be above 0",
                                p.name
                            ),
                        ));
                    }
                    None => {
                        return Err(fail(
                            window_at,
                            format!(
                                "`window` names `{}`, whose default is a formula; it must be a plain value, as a schematic editor reads it without the circuit",
                                p.name
                            ),
                        ));
                    }
                }
            }
            Some(p) => {
                return Err(fail(
                    window_at,
                    format!(
                        "`window` names `{}`, a text parameter; it must name a number parameter, the time each reading is taken over",
                        p.name
                    ),
                ));
            }
            None => {
                return Err(fail(
                    window_at,
                    format!(
                        "`window` must name a number parameter, the time each reading is taken over; the component has no parameter `{}`",
                        raw_window.get_ref().trim()
                    ),
                ));
            }
        };
        Ok(Meter { mode, window })
    }

    /// The `[lights]` table, read once the parts and the symbol are.
    fn lights(
        &self,
        raw: &Spanned<RawLights>,
        def: &ComponentDef,
    ) -> Result<Lights, ComponentError> {
        if def.symbol.is_none() {
            return Err(self.at(
                raw,
                "[lights] are drawn on the component's [symbol], which it has not",
            ));
        }
        let raw = raw.get_ref();
        let full = self.full("[lights]", &raw.full, def)?;
        let color = self.color("[lights]", &raw.color, def)?;
        let mut shapes: Vec<Light> = Vec::new();
        for item in &raw.shapes {
            let light = item.get_ref();
            let name = self.name(&light.name)?;
            let fail = |message: String| self.at(item, format!("the light `{name}`: {message}"));
            if shapes.iter().any(|l| l.name.eq_ignore_ascii_case(&name)) {
                return Err(self.at(item, format!("the light `{name}` appears twice")));
            }
            if light.diodes.is_empty() {
                return Err(fail("`diodes` names the diodes that light it".into()));
            }
            let diodes = light
                .diodes
                .iter()
                .map(|given| {
                    def.parts
                        .iter()
                        .find(|p| {
                            p.name.eq_ignore_ascii_case(given)
                                && matches!(p.kind, PartKind::Diode { .. })
                        })
                        .map(|p| p.name.clone())
                        .ok_or_else(|| fail(format!("the component has no [[diode]] `{given}`")))
                })
                .collect::<Result<_, _>>()?;
            let colors = light.colors.as_deref().unwrap_or_default();
            if light.colors.is_some() && colors.len() != light.diodes.len() {
                return Err(fail("`colors` has one for each of `diodes`".into()));
            }
            let colors = colors
                .iter()
                .map(|c| {
                    let given = c.get_ref();
                    hex_color(given).ok_or_else(|| {
                        fail(format!(
                            "a colour is written \"#rrggbb\" (hexadecimal), not \"{given}\""
                        ))
                    })
                })
                .collect::<Result<_, _>>()?;
            let shape = match (&light.points, &light.center, light.radius) {
                (Some(points), None, None) => {
                    let points = points
                        .iter()
                        .map(|p| self.point(p))
                        .collect::<Result<Vec<_>, _>>()?;
                    if points.len() < 3 || !crate::symbol::convex(&points) {
                        return Err(fail(
                            "`points` are the corners, in order, of a convex shape of three or more"
                                .into(),
                        ));
                    }
                    LightShape::Polygon(points)
                }
                (None, Some(center), Some(radius)) => {
                    if !(radius > 0.0 && radius <= crate::MAX_SYMBOL_COORDINATE) {
                        return Err(fail(format!("`radius` is above 0, not {radius}")));
                    }
                    LightShape::Circle {
                        center: self.point(center)?,
                        radius: radius as f32,
                    }
                }
                _ => {
                    return Err(fail(
                        "give `points` (its corners), or `center` and `radius`".into(),
                    ));
                }
            };
            shapes.push(Light {
                name,
                diodes,
                colors,
                shape,
            });
        }
        Ok(Lights {
            full,
            color,
            shapes,
        })
    }

    /// The chip that a `[screen]` or a `[pixels]` names.
    fn shown_chip(
        &self,
        table: &str,
        chip: &Spanned<String>,
        def: &ComponentDef,
    ) -> Result<String, ComponentError> {
        let name = chip.get_ref();
        let (first, inside) = match name.split_once(':') {
            Some((first, _)) => (first, true),
            None => (name.as_str(), false),
        };
        // (Whether the subcomponent has the chip is not known before a library finds it.)
        let known = def.parts.iter().any(|p| {
            p.name.eq_ignore_ascii_case(first)
                && match p.kind {
                    PartKind::Chip { .. } => !inside,
                    PartKind::Subcomponent { .. } => inside,
                    _ => false,
                }
        });
        if !known {
            return Err(self.at(
                chip,
                format!("{table}: the component has no [[chip]] `{name}`; one of a subcomponent is `subcomponent:chip`"),
            ));
        }
        Ok(name.clone())
    }

    /// The `[pixels]` table, read once the parts and the symbol are.
    fn pixels(
        &self,
        raw: &Spanned<RawPixels>,
        def: &ComponentDef,
    ) -> Result<Pixels, ComponentError> {
        if def.symbol.is_none() {
            return Err(self.at(
                raw,
                "[pixels] is drawn on the component's [symbol], which it has not",
            ));
        }
        let table = raw.get_ref();
        let chip = self.shown_chip("[pixels]", &table.chip, def)?;
        let places = table.places.get_ref();
        if places.is_empty() || places.len() > crate::MAX_PIXELS {
            let most = crate::MAX_PIXELS;
            return Err(self.at(
                &table.places,
                format!("[pixels]: `places` is the middle of each light, from 1 to {most} of them"),
            ));
        }
        let fits = |size: f64| size > 0.0 && size <= crate::MAX_SYMBOL_COORDINATE;
        if let Some(size) = &table.size
            && !fits(*size.get_ref())
        {
            let given = size.get_ref();
            return Err(self.at(size, format!("[pixels]: `size` is above 0, not {given}")));
        }
        let size = table.size.as_ref().map(|size| *size.get_ref());
        let lights = match &table.lights {
            Some(lights) if lights.get_ref().len() != places.len() => {
                return Err(self.at(
                    lights,
                    format!(
                        "[pixels]: `lights` has {} numbers, and `places` has {} places; each place shows one light",
                        lights.get_ref().len(),
                        places.len()
                    ),
                ));
            }
            lights => lights.as_ref().map(|lights| lights.get_ref().clone()),
        };
        let color = (table.color.as_ref())
            .map(|color| self.color("[pixels]", color, def))
            .transpose()?;
        // A light's place: `[x, y]`, `[x, y, degrees]`, or `[x, y, degrees, width, height]`.
        let place = |raw: &Spanned<Vec<f64>>| {
            let square = size.map(|size| [size; 2]);
            let (at, turn, size) = match raw.get_ref()[..] {
                [x, y] => ([x, y], 0.0, square),
                [x, y, turn] => ([x, y], turn, square),
                [x, y, turn, w, h] if fits(w) && fits(h) => ([x, y], turn, Some([w, h])),
                _ => ([0.0; 2], f64::NAN, square),
            };
            if !(-360.0..=360.0).contains(&turn) {
                return Err(self.at(
                    raw,
                    "[pixels]: a place is [x, y], or [x, y, degrees] for a light that is turned \
                     (from -360 to 360), or [x, y, degrees, width, height]",
                ));
            }
            let size = size.ok_or_else(|| {
                self.at(
                    raw,
                    "[pixels]: this light has no size: give `size`, or the place as [x, y, degrees, width, height]",
                )
            })?;
            Ok(PixelPlace {
                at: self.point(&Spanned::new(raw.span(), at))?,
                turn: turn as f32,
                size: size.map(|s| s as f32),
            })
        };
        Ok(Pixels {
            chip,
            places: places.iter().map(place).collect::<Result<_, _>>()?,
            lights,
            color,
        })
    }

    /// The `[sound]` table, read once the nodes and the symbol are.
    fn sound(&self, raw: &Spanned<RawSound>, def: &ComponentDef) -> Result<Sound, ComponentError> {
        if def.symbol.is_none() {
            return Err(self.at(
                raw,
                "[sound] is drawn on the component's [symbol], which it has not",
            ));
        }
        let table = raw.get_ref();
        Ok(Sound {
            frequency: self.shown_node("[sound]", &table.frequency, def)?,
            at: self.point(&table.at)?,
            reading: self.point(&table.reading)?,
        })
    }

    /// The internal node that a `[shaft]` or a `[sound]` names.
    fn shown_node(
        &self,
        table: &str,
        given: &Spanned<String>,
        def: &ComponentDef,
    ) -> Result<String, ComponentError> {
        let node = def
            .nodes
            .iter()
            .find(|n| n.eq_ignore_ascii_case(given.get_ref()));
        node.cloned().ok_or_else(|| {
            let what = format!(
                "{table}: the component has no internal node `{}` (`nodes`)",
                given.get_ref()
            );
            self.at(given, what)
        })
    }

    /// The `[screen]` table, read once the parts and the symbol are.
    fn screen(
        &self,
        raw: &Spanned<RawScreen>,
        def: &ComponentDef,
    ) -> Result<ScreenPlace, ComponentError> {
        if def.symbol.is_none() {
            return Err(self.at(
                raw,
                "[screen] is drawn on the component's [symbol], which it has not",
            ));
        }
        let table = raw.get_ref();
        let chip = self.shown_chip("[screen]", &table.chip, def)?;
        let corners = table
            .area
            .get_ref()
            .iter()
            .map(|p| self.point(p))
            .collect::<Result<Vec<_>, _>>()?;
        let area = match corners[..] {
            [a, b] if a[0] < b[0] && a[1] < b[1] => [a, b],
            _ => {
                return Err(self.at(
                    &table.area,
                    "[screen]: `area` is the left top and the right bottom corners",
                ));
            }
        };
        Ok(ScreenPlace {
            chip,
            area,
            color: self.color("[screen]", &table.color, def)?,
        })
    }

    /// The `[shaft]` table, read once the nodes and the symbol are.
    fn shaft(&self, raw: &Spanned<RawShaft>, def: &ComponentDef) -> Result<Shaft, ComponentError> {
        if def.symbol.is_none() {
            return Err(self.at(
                raw,
                "[shaft] is drawn on the component's [symbol], which it has not",
            ));
        }
        let table = raw.get_ref();
        let node = |given| self.shown_node("[shaft]", given, def);
        let turned = match (&table.speed, &table.angle) {
            (Some(speed), None) => TurnedBy::Speed(node(speed)?),
            (None, Some(angle)) => TurnedBy::Angle(node(angle)?),
            _ => {
                return Err(self.at(
                    raw,
                    "[shaft]: give `speed`, the node whose voltage is its turns a minute, or `angle`, the one whose voltage is its degrees",
                ));
            }
        };
        let polygons = table
            .polygons
            .iter()
            .map(|polygon| {
                let points = polygon
                    .get_ref()
                    .iter()
                    .map(|p| self.point(p))
                    .collect::<Result<Vec<_>, _>>()?;
                if points.len() < 3 || !crate::symbol::convex(&points) {
                    return Err(self.at(
                        polygon,
                        "[shaft]: each of `polygons` is the corners, in order, of a convex shape of three or more",
                    ));
                }
                Ok(points)
            })
            .collect::<Result<_, _>>()?;
        Ok(Shaft {
            turned,
            clockwise: table.clockwise,
            center: self.point(&table.center)?,
            polygons,
            reading: self.point(&table.reading)?,
        })
    }

    /// The `[[lamp]]` tables, read once the pins and the symbol are.
    fn lamps(
        &self,
        raws: &[Spanned<RawLamp>],
        def: &ComponentDef,
    ) -> Result<Vec<Lamp>, ComponentError> {
        let mut lamps: Vec<Lamp> = Vec::new();
        for item in raws {
            let raw = item.get_ref();
            let name = self.name(&raw.name)?;
            let fail = |message: String| self.at(item, format!("[[lamp]] `{name}`: {message}"));
            if lamps.iter().any(|l| l.name.eq_ignore_ascii_case(&name)) {
                return Err(self.at(item, format!("[[lamp]] `{name}` appears twice")));
            }
            if def.symbol.is_none() {
                return Err(fail(
                    "a lamp is drawn on the component's [symbol], which it has not".into(),
                ));
            }
            let pin = |given: &str| {
                def.pins
                    .iter()
                    .find(|p| p.eq_ignore_ascii_case(given))
                    .cloned()
                    .ok_or_else(|| fail(format!("the component has no pin `{given}`")))
            };
            let [a, b] = raw.between.get_ref().as_slice() else {
                return Err(fail(
                    "`between` names two pins, such as [\"v5\", \"gnd\"]".into(),
                ));
            };
            let between = [pin(a)?, pin(b)?];
            if between[0] == between[1] {
                return Err(fail("`between` names two different pins".into()));
            }
            let above = match raw.above.get_ref() {
                toml::Value::Integer(v) => Some(*v as f64),
                toml::Value::Float(v) => Some(*v),
                toml::Value::String(s) => simf_expr::parse_value(s.trim()),
                _ => None,
            };
            let above = above.filter(|v| v.is_finite()).ok_or_else(|| {
                let written = match raw.above.get_ref() {
                    toml::Value::String(s) => format!("\"{s}\""),
                    other => other.to_string(),
                };
                fail(format!(
                    "`above` is a voltage, such as 4 or \"2.5\", not {written}"
                ))
            })?;
            let shows = match (&raw.color, &raw.decode) {
                (Some(color), None) => {
                    let text = color.get_ref();
                    LampShows::Level(hex_color(text).ok_or_else(|| {
                        fail(format!(
                            "`color` is written \"#rrggbb\" (hexadecimal), not \"{text}\""
                        ))
                    })?)
                }
                (None, Some(decode)) => match decode.get_ref().as_str() {
                    "sk68xx" => LampShows::Sk68xx,
                    other => return Err(fail(format!("`decode` is \"sk68xx\", not \"{other}\""))),
                },
                _ => {
                    return Err(fail(
                        "give `color` (lit in one colour) or `decode` (the colour an LED's data sets)"
                            .into(),
                    ));
                }
            };
            let at = self.point(&raw.at)?;
            lamps.push(Lamp {
                name,
                at,
                label: raw.label.trim().to_string(),
                between,
                above,
                shows,
            });
        }
        Ok(lamps)
    }

    /// The `[serial]` table, read once the pins are.
    fn serial(
        &self,
        raw: &Spanned<RawSerial>,
        def: &ComponentDef,
    ) -> Result<SerialLine, ComponentError> {
        let raw = raw.get_ref();
        let pin = def
            .pins
            .iter()
            .find(|p| p.eq_ignore_ascii_case(raw.pin.get_ref()))
            .ok_or_else(|| {
                self.at(
                    &raw.pin,
                    format!("[serial]: the component has no pin `{}`", raw.pin.get_ref()),
                )
            })?
            .clone();
        let r = raw.r.get_ref().trim();
        if !simf_expr::parse_value(r).is_some_and(|value| value > 0.0) {
            return Err(self.at(
                &raw.r,
                format!("[serial]: `r` is a resistance above 0 such as \"1k\", not \"{r}\""),
            ));
        }
        let v = raw.v.as_ref().map_or("5", |v| v.get_ref().trim());
        if let Some(raw) = &raw.v
            && !simf_expr::parse_value(v).is_some_and(|value| value > 0.0)
        {
            return Err(self.at(
                raw,
                format!("[serial]: `v` is a voltage above 0 such as \"3.3\", not \"{v}\""),
            ));
        }
        let channel = match &raw.channel {
            None => "USART0".to_string(),
            Some(c) if !c.get_ref().trim().is_empty() => c.get_ref().trim().to_string(),
            Some(c) => {
                return Err(self.at(
                    c,
                    "[serial]: `channel` names the chip's serial line, such as \"UART0\"",
                ));
            }
        };
        let baud = match &raw.baud {
            None => 9600,
            Some(b) => u32::try_from(*b.get_ref())
                .ok()
                .filter(|&b| b > 0)
                .ok_or_else(|| {
                    self.at(
                        b,
                        format!(
                            "[serial]: `baud` is a whole number above 0 such as 115200, not {}",
                            b.get_ref()
                        ),
                    )
                })?,
        };
        Ok(SerialLine {
            pin,
            r: r.to_string(),
            v: v.to_string(),
            only_if_free: raw.only_if_free,
            channel,
            baud,
        })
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
            if def.choice_constant(&n).is_some() {
                return Err(self.at(
                    name,
                    format!(
                        "`{n}` is the name of a choice in formulas; a state needs a name of its own"
                    ),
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
                       when: Option<Text>,
                       lines: SubcomponentLines|
         -> Result<(), ComponentError> {
            pending.push(Pending {
                start,
                part: Part {
                    name: self.name(name)?,
                    line: self.line(start),
                    kind,
                    when,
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
        let when = |raw: &Option<Spanned<Raw>>, part: &str| {
            raw.as_ref()
                .map(|r| self.text(r, format!("the `when` of {part}"), true))
                .transpose()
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
                    when(&r.when, &part)?,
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
                    when(&r.when, &part)?,
                    SubcomponentLines::default(),
                )?;
            }
        }
        for item in &raw.generator {
            let r = item.get_ref();
            let part = label("generator", &r.name);
            let kind = PartKind::Generator(Box::new(Generator {
                between: self.between(def, &r.between, &part)?,
                shape: self.shape(def, &r.shape, &part)?,
                frequency: value(&r.frequency, "frequency", &part)?,
                amplitude: value(&r.amplitude, "amplitude", &part)?,
                offset: self.optional(&r.offset, "offset", &part)?,
                duty: self.optional(&r.duty, "duty", &part)?,
                symmetry: self.optional(&r.symmetry, "symmetry", &part)?,
                rise: self.optional(&r.rise, "rise", &part)?,
            }));
            add(
                item.span().start,
                &r.name,
                kind,
                when(&r.when, &part)?,
                SubcomponentLines::default(),
            )?;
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
                when(&r.when, &part)?,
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
                when(&r.when, &part)?,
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
                    when(&r.when, &part)?,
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
                    when(&r.when, &part)?,
                    SubcomponentLines::default(),
                )?;
            }
        }
        for item in &raw.subcomponent {
            let r = item.get_ref();
            let part = label("subcomponent", &r.name);
            let component = self.component_name(&r.component)?;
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
            add(
                item.span().start,
                &r.name,
                kind,
                when(&r.when, &part)?,
                lines,
            )?;
        }
        let mcus = raw.mcu.iter().map(|item| (item, "mcu"));
        for (item, table) in mcus.chain(raw.chip.iter().map(|item| (item, "chip"))) {
            let r = item.get_ref();
            let part = label(table, &r.name);
            let model = self.component_name(&r.model)?;
            let mut connect: Vec<(String, String)> = Vec::new();
            if let Some(raw_connect) = &r.connect {
                let key = format!("the `connect` of {part}");
                for (pin, node) in &raw_connect.get_ref().0 {
                    let pin_name = self.name(pin)?;
                    if connect
                        .iter()
                        .any(|(p, _)| p.eq_ignore_ascii_case(&pin_name))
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
            let mut parameters: Vec<(String, Text)> = Vec::new();
            if let Some(raw_parameters) = &r.parameters {
                for (name, value) in &raw_parameters.get_ref().0 {
                    let n = self.name(name)?;
                    if parameters.iter().any(|(p, _)| p.eq_ignore_ascii_case(&n)) {
                        return Err(
                            self.at(name, format!("{part}: the parameter `{n}` is set twice"))
                        );
                    }
                    let key = format!("the parameter `{n}` of {part}");
                    parameters.push((n, self.text(value, key, false)?));
                }
            }
            let kind = match table {
                "mcu" => PartKind::Mcu {
                    model,
                    connect,
                    parameters,
                },
                _ => PartKind::Chip {
                    model,
                    connect,
                    parameters,
                },
            };
            add(
                item.span().start,
                &r.name,
                kind,
                None,
                SubcomponentLines::default(),
            )?;
        }
        for (start, name, kind) in self.digital_parts(raw, def)? {
            add(start, name, kind, None, SubcomponentLines::default())?;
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

    // -----------------------------------------------------------------------------
    // Digital parts
    // -----------------------------------------------------------------------------

    fn logic(
        &self,
        raw: &Spanned<RawLogic>,
        def: &ComponentDef,
    ) -> Result<LogicTable, ComponentError> {
        let r = raw.get_ref();
        let supply = self.node(def, &r.supply, "the `supply` of [logic]")?;
        let ground = self.node(def, &r.ground, "the `ground` of [logic]")?;
        if supply.eq_ignore_ascii_case(&ground) {
            return Err(self.at(
                &r.ground,
                "the supply and the ground of [logic] are the same node",
            ));
        }
        Ok(LogicTable {
            supply,
            ground,
            keys: self.logic_keys(r.keys(), "[logic]")?,
            line: self.line(raw.span().start),
        })
    }

    /// The electrical keys `raw` of `owner` (`[logic]` or a part).
    fn logic_keys<'r>(
        &self,
        raw: impl IntoIterator<Item = (&'static str, &'r Option<Spanned<Raw>>)>,
        owner: &str,
    ) -> Result<LogicKeys, ComponentError> {
        let mut keys = LogicKeys::default();
        for (key, value) in raw {
            let Some(value) = value else {
                continue;
            };
            let text = self.text(value, format!("the `{key}` of {owner}"), false)?;
            let slot = match key {
                "threshold" => &mut keys.threshold,
                "hysteresis" => &mut keys.hysteresis,
                "tpd" => &mut keys.tpd,
                "tt" => &mut keys.tt,
                "ten" => &mut keys.ten,
                "tdis" => &mut keys.tdis,
                "rout" => &mut keys.rout,
                "rhigh" => &mut keys.rhigh,
                _ => &mut keys.rlow,
            };
            *slot = Some(text);
        }
        Ok(keys)
    }

    /// Digital parts need `[logic]`, and `[logic]` needs digital parts.
    fn check_logic(&self, def: &ComponentDef) -> Result<(), ComponentError> {
        let digital = def
            .parts
            .iter()
            .find(|p| matches!(p.kind, PartKind::Digital { .. }));
        match (&def.logic, digital) {
            (None, Some(part)) => {
                let PartKind::Digital { kind, .. } = &part.kind else {
                    unreachable!("found as a digital part");
                };
                Err(self.error(
                    part.line,
                    format!(
                        "[[{}]] `{}`: digital parts follow a supply; name it and their ground in a [logic] table",
                        kind.table(),
                        part.name
                    ),
                ))
            }
            (Some(logic), None) => Err(self.error(
                logic.line,
                "[logic] is for digital parts, and the component has none",
            )),
            _ => Ok(()),
        }
    }

    /// The digital parts, with where each starts and its name.
    fn digital_parts<'r>(
        &self,
        raw: &'r RawFile,
        def: &ComponentDef,
    ) -> Result<Vec<DigitalPart<'r>>, ComponentError> {
        let label = |kind: &DigitalKind, name: &Spanned<String>| {
            format!("[[{}]] `{}`", kind.table(), name.get_ref())
        };
        let pin = |node: &Spanned<String>, key: &str, part: &str| {
            self.node(def, node, &format!("the `{key}` of {part}"))
        };
        let optional = |node: &Option<Spanned<String>>, key: &str, part: &str| {
            node.as_ref().map(|n| pin(n, key, part)).transpose()
        };
        let list = |names: &Names, part: &str| -> Result<Vec<Option<String>>, ComponentError> {
            names
                .get_ref()
                .iter()
                .map(|n| pin(n, "inputs", part).map(Some))
                .collect()
        };
        let count = |names: &Names, part: &str| -> Result<(), ComponentError> {
            let n = names.get_ref().len();
            if (1..=MAX_INPUTS).contains(&n) {
                Ok(())
            } else {
                Err(self.at(
                    names,
                    format!("{part} needs 1 to {MAX_INPUTS} inputs, got {n}"),
                ))
            }
        };
        let digital = |kind, inputs, q, q_bar, start_high, keys| PartKind::Digital {
            kind,
            inputs,
            q,
            q_bar,
            start_high,
            keys: Box::new(keys),
        };

        let mut parts = Vec::new();
        for (kind, items) in [(DigitalKind::Buf, &raw.buf), (DigitalKind::Inv, &raw.inv)] {
            for item in items {
                let r = item.get_ref();
                let part = label(&kind, &r.name);
                let inputs = vec![Some(pin(&r.input, "input", &part)?)];
                let q = Some(pin(&r.output, "output", &part)?);
                let keys = self.logic_keys(r.keys(), &part)?;
                let kind = digital(kind.clone(), inputs, q, None, None, keys);
                parts.push((item.span().start, &r.name, kind));
            }
        }
        for (kind, items) in [
            (DigitalKind::And, &raw.and),
            (DigitalKind::Nand, &raw.nand),
            (DigitalKind::Or, &raw.or),
            (DigitalKind::Nor, &raw.nor),
            (DigitalKind::Xor, &raw.xor),
            (DigitalKind::Xnor, &raw.xnor),
        ] {
            for item in items {
                let r = item.get_ref();
                let part = label(&kind, &r.name);
                let n = r.inputs.get_ref().len();
                if matches!(kind, DigitalKind::Xor | DigitalKind::Xnor) && n != 2 {
                    let why = if n > 2 {
                        ": with more, simulators differ on what it means (odd parity, or exactly one); write an [[expression]]".to_string()
                    } else {
                        format!(", got {n}")
                    };
                    return Err(self.at(&r.inputs, format!("{part} takes 2 inputs{why}")));
                }
                count(&r.inputs, &part)?;
                let inputs = list(&r.inputs, &part)?;
                let q = Some(pin(&r.output, "output", &part)?);
                let keys = self.logic_keys(r.keys(), &part)?;
                let kind = digital(kind.clone(), inputs, q, None, None, keys);
                parts.push((item.span().start, &r.name, kind));
            }
        }
        let outputs = |start: usize,
                       q: &Option<Spanned<String>>,
                       qbar: &Option<Spanned<String>>,
                       part: &str|
         -> Result<(Option<String>, Option<String>), ComponentError> {
            if q.is_none() && qbar.is_none() {
                return Err(self.error(
                    self.line(start),
                    format!("{part} has no output: give `q`, `qbar` or both"),
                ));
            }
            Ok((optional(q, "q", part)?, optional(qbar, "qbar", part)?))
        };
        let start_high = |raw: &Option<Spanned<Raw>>, part: &str| {
            raw.as_ref()
                .map(|r| self.text(r, format!("the `start_high` of {part}"), true))
                .transpose()
        };
        for item in &raw.dflop {
            let r = item.get_ref();
            let part = label(&DigitalKind::DFlop, &r.name);
            let inputs = vec![
                Some(pin(&r.d, "d", &part)?),
                Some(pin(&r.clk, "clk", &part)?),
                optional(&r.pre, "pre", &part)?,
                optional(&r.clr, "clr", &part)?,
            ];
            let (q, q_bar) = outputs(item.span().start, &r.q, &r.qbar, &part)?;
            let start = start_high(&r.start_high, &part)?;
            let keys = self.logic_keys(r.keys(), &part)?;
            let kind = digital(DigitalKind::DFlop, inputs, q, q_bar, start, keys);
            parts.push((item.span().start, &r.name, kind));
        }
        for item in &raw.srflop {
            let r = item.get_ref();
            let part = label(&DigitalKind::SrFlop, &r.name);
            let inputs = vec![Some(pin(&r.s, "s", &part)?), Some(pin(&r.r, "r", &part)?)];
            let (q, q_bar) = outputs(item.span().start, &r.q, &r.qbar, &part)?;
            let start = start_high(&r.start_high, &part)?;
            let keys = self.logic_keys(r.keys(), &part)?;
            let kind = digital(DigitalKind::SrFlop, inputs, q, q_bar, start, keys);
            parts.push((item.span().start, &r.name, kind));
        }
        for item in &raw.tristate {
            let r = item.get_ref();
            let part = label(&DigitalKind::Tristate, &r.name);
            let inputs = vec![
                Some(pin(&r.input, "input", &part)?),
                Some(pin(&r.enable, "enable", &part)?),
            ];
            let q = Some(pin(&r.output, "output", &part)?);
            let keys = self.logic_keys(
                r.keys()
                    .into_iter()
                    .chain([("ten", &r.ten), ("tdis", &r.tdis)]),
                &part,
            )?;
            let kind = digital(DigitalKind::Tristate, inputs, q, None, None, keys);
            parts.push((item.span().start, &r.name, kind));
        }
        for item in &raw.expression {
            let r = item.get_ref();
            let part = format!("[[expression]] `{}`", r.name.get_ref());
            count(&r.inputs, &part)?;
            let mut names: Vec<String> = Vec::new();
            for input in r.inputs.get_ref() {
                let name = input.get_ref();
                if names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                    return Err(
                        self.at(input, format!("the input `{name}` of {part} appears twice"))
                    );
                }
                names.push(name.clone());
            }
            let inputs = list(&r.inputs, &part)?;
            let formula = logic_formula(r.formula.get_ref(), &names)
                .map_err(|e| self.at(&r.formula, format!("the `formula` of {part}: {e}")))?;
            let q = Some(pin(&r.output, "output", &part)?);
            let keys = self.logic_keys(r.keys(), &part)?;
            let kind = digital(
                DigitalKind::Expression(formula),
                inputs,
                q,
                None,
                None,
                keys,
            );
            parts.push((item.span().start, &r.name, kind));
        }
        Ok(parts)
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
            if parameter.kind == ParameterKind::Number
                && parameter.choices.is_empty()
                && let Some(default) = &parameter.default
            {
                self.formula(def, default, Parameters)?;
            }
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
                // Its `shape` is a text, checked when the part is read.
                PartKind::Generator(_) => texts.extend(
                    part.kind
                        .generator_values()
                        .into_iter()
                        .map(|(_, t)| (t, Parameters)),
                ),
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
                // A value that names a text parameter passes it on; the others are
                // formulas.
                PartKind::Subcomponent { parameters, .. }
                | PartKind::Mcu { parameters, .. }
                | PartKind::Chip { parameters, .. } => {
                    texts.extend(
                        parameters
                            .iter()
                            .map(|(_, t)| t)
                            .filter(|t| def.text_parameter(&t.text).is_none())
                            .map(|t| (t, Parameters)),
                    );
                }
                PartKind::Digital {
                    keys, start_high, ..
                } => {
                    texts.extend(logic_texts(keys));
                    texts.extend(start_high.iter().map(|t| (t, Parameters)));
                }
            }
            texts.extend(part.when.iter().map(|t| (t, Parameters)));
            for (text, reads) in texts {
                self.formula(def, text, reads)?;
            }
        }
        if let Some(logic) = &def.logic {
            for (text, reads) in logic_texts(&logic.keys) {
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

    /// Checks a generator's values that are plain numbers (a formula of parameters is
    /// checked with the instance's values, when the circuit is built).
    fn check_generators(&self, def: &ComponentDef) -> Result<(), ComponentError> {
        for part in &def.parts {
            for (key, text) in part.kind.generator_values() {
                let Ok(expr) = parse(&text.text) else {
                    continue;
                };
                let mut constant = true;
                walk(&expr, &mut |e| {
                    constant &= !matches!(e, Expr::Name(_) | Expr::Call(..));
                });
                if !constant {
                    continue;
                }
                let value = expr.value(&mut |_| 0.0);
                if let Err(rule) = check_generator_value(key, value) {
                    return Err(self.error(text.line, format!("{} {rule}, not {value}", text.key)));
                }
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
        let allowed = match (reads, &def.logic) {
            (Reads::Parameters, _) => "parameters".to_string(),
            (Reads::Supply, Some(logic)) => {
                format!("parameters and `V({}, {})`", logic.supply, logic.ground)
            }
            _ => "parameters and states".to_string(),
        };
        walk(&expr, &mut |e| {
            if problem.is_none() {
                problem = check_use(def, e, reads).map(|p| match p {
                    Problem::Reads(what) => format!("{what}; {} can only use {allowed}", text.key),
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

/// The formulas of digital parts' keys: all are formulas of the supply's voltage (the
/// thresholds, fractions of it; the timing; the output resistances).
fn logic_texts(keys: &LogicKeys) -> impl Iterator<Item = (&Text, Reads)> {
    [
        &keys.threshold,
        &keys.hysteresis,
        &keys.tpd,
        &keys.tt,
        &keys.ten,
        &keys.tdis,
        &keys.rout,
        &keys.rhigh,
        &keys.rlow,
    ]
    .into_iter()
    .flatten()
    .map(|t| (t, Reads::Supply))
}

/// Checks one node of a formula's tree.
fn check_use(def: &ComponentDef, expr: &Expr, reads: Reads) -> Option<Problem> {
    let circuit = reads == Reads::Circuit;
    let no_states = matches!(reads, Reads::Parameters | Reads::Supply);
    match expr {
        Expr::Name(name) => {
            let lower = name.to_ascii_lowercase();
            if def.text_parameter(name).is_some() {
                return Some(Problem::Other(format!(
                    "`{name}` is a text parameter; formulas read numbers"
                )));
            }
            if let Some(parameter) = def.parameter(name) {
                // A live parameter can change during a run, as a state does, so only what
                // may read states may read it.
                return (parameter.live && no_states).then(|| {
                    Problem::Other(format!(
                        "`{name}` is live (it can change during a run), but this is computed once, when the run starts; only what may read states may read it"
                    ))
                });
            }
            if lower == "pi" || lower == "e" || def.choice_constant(name).is_some() {
                return None;
            }
            if def.states.iter().any(|s| s.name.eq_ignore_ascii_case(name)) {
                return no_states.then(|| Problem::Reads(format!("`{name}` is a state variable")));
            }
            if lower == "time" {
                return (!circuit).then(|| Problem::Reads("`time` is the simulation time".into()));
            }
            Some(Problem::Other(if no_states {
                format!("`{name}` is not a parameter of `{}`", def.name)
            } else {
                format!("`{name}` is not a parameter or a state of `{}`", def.name)
            }))
        }
        // The supply's voltage, as `V(supply, ground)`.
        Expr::Voltage(a, Some(b))
            if reads == Reads::Supply
                && def.logic.as_ref().is_some_and(|logic| {
                    a.eq_ignore_ascii_case(&logic.supply) && b.eq_ignore_ascii_case(&logic.ground)
                }) =>
        {
            None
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
                Some(part) if part.when.is_some() => Some(Problem::Other(format!(
                    "`I({device})`: `{}` has a `when`, so it is not always built; nothing may read its current",
                    part.name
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

/// Parses the logic formula `text` of an `[[expression]]` whose inputs are `inputs`:
/// `|` of `&` of `!`, parentheses, input names, 0 and 1.
fn logic_formula(text: &str, inputs: &[String]) -> Result<BoolExpr, String> {
    #[derive(Debug, PartialEq)]
    enum Token {
        Symbol(char),
        Word(String),
    }
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if matches!(c, '&' | '|' | '!' | '(' | ')') {
            tokens.push(Token::Symbol(c));
            chars.next();
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let mut word = String::new();
            while let Some(&c) = chars
                .peek()
                .filter(|c| c.is_ascii_alphanumeric() || **c == '_')
            {
                word.push(c);
                chars.next();
            }
            tokens.push(Token::Word(word));
        } else {
            return Err(format!(
                "`{c}` is not part of a logic formula, which uses `&`, `|`, `!`, parentheses, 0 and 1"
            ));
        }
    }

    struct Parser<'t> {
        tokens: &'t [Token],
        at: usize,
        inputs: &'t [String],
    }
    fn shown(token: &Token) -> String {
        match token {
            Token::Symbol(c) => format!("`{c}`"),
            Token::Word(w) => format!("`{w}`"),
        }
    }
    impl Parser<'_> {
        fn next_is(&mut self, symbol: char) -> bool {
            let found = self.tokens.get(self.at) == Some(&Token::Symbol(symbol));
            if found {
                self.at += 1;
            }
            found
        }
        fn or(&mut self) -> Result<BoolExpr, String> {
            let mut expr = self.and()?;
            while self.next_is('|') {
                expr = BoolExpr::Or(Box::new(expr), Box::new(self.and()?));
            }
            Ok(expr)
        }
        fn and(&mut self) -> Result<BoolExpr, String> {
            let mut expr = self.not()?;
            while self.next_is('&') {
                expr = BoolExpr::And(Box::new(expr), Box::new(self.not()?));
            }
            Ok(expr)
        }
        fn not(&mut self) -> Result<BoolExpr, String> {
            if self.next_is('!') {
                return Ok(BoolExpr::Not(Box::new(self.not()?)));
            }
            let Some(token) = self.tokens.get(self.at) else {
                return Err("expected an input, `!` or `(` at the end".into());
            };
            self.at += 1;
            match token {
                Token::Symbol('(') => {
                    let expr = self.or()?;
                    if self.next_is(')') {
                        return Ok(expr);
                    }
                    Err(match self.tokens.get(self.at) {
                        Some(token) => format!("expected `)`, got {}", shown(token)),
                        None => "expected `)` at the end".into(),
                    })
                }
                Token::Word(w) if w == "0" || w == "1" => Ok(BoolExpr::Constant(w == "1")),
                Token::Word(w) => {
                    match self.inputs.iter().position(|i| i.eq_ignore_ascii_case(w)) {
                        Some(k) => Ok(BoolExpr::Input(k)),
                        None => Err(format!(
                            "`{w}` is not one of its inputs ({})",
                            self.inputs.join(", ")
                        )),
                    }
                }
                Token::Symbol(_) => Err(format!(
                    "expected an input, `!` or `(`, got {}",
                    shown(token)
                )),
            }
        }
    }

    let mut parser = Parser {
        tokens: &tokens,
        at: 0,
        inputs,
    };
    let expr = parser.or()?;
    match tokens.get(parser.at) {
        Some(token) => Err(format!("unexpected {}", shown(token))),
        None => Ok(expr),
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

/// A colour written "#rrggbb" (hexadecimal): red, green, blue; `None` otherwise.
fn hex_color(text: &str) -> Option<[u8; 3]> {
    text.strip_prefix('#')
        .filter(|hex| hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|hex| {
            let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("checked");
            [byte(0), byte(2), byte(4)]
        })
}
