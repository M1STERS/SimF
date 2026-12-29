//! `.simf` files: a schematic as TOML, `format = 1`.
//!
//! Reading refuses unknown keys and names the line of each mistake. Writing puts keys
//! and items in a fixed order, so a file SimF wrote reads and writes back to the same
//! bytes.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::path::Path;

use serde::Deserialize;
use toml::Spanned;

use crate::document::{Element, Part, PartKind, ProbeKind, Schematic};
use crate::geometry::{MAX_COORDINATE, Point, Rotation};
use crate::text::TextSize;

/// The version of the format this crate reads and writes.
pub const FORMAT: i64 = 1;

/// The extension of schematic files.
pub const EXTENSION: &str = "simf";

/// A schematic file that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileError {
    /// The line of the mistake (1-based); 0 when it is not in a line (the file cannot
    /// be read at all).
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "line {}: {}", self.line, self.message)
        } else {
            f.write_str(&self.message)
        }
    }
}

impl std::error::Error for FileError {}

/// A parameter's value as written: text or a number.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawValue {
    Text(String),
    Integer(i64),
    Float(f64),
}

impl RawValue {
    fn into_text(self) -> String {
        match self {
            RawValue::Text(t) => t,
            RawValue::Integer(i) => i.to_string(),
            RawValue::Float(f) => f.to_string(),
        }
    }
}

/// Only the format, whatever else the file has.
#[derive(Debug, Deserialize)]
struct FirstLook {
    format: Option<Spanned<toml::Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[allow(dead_code)]
    format: toml::Value,
    title: Option<String>,
    simulation: Option<RawSimulation>,
    #[serde(default)]
    part: Vec<Spanned<RawPart>>,
    #[serde(default)]
    wire: Vec<Spanned<RawWire>>,
    #[serde(default)]
    junction: Vec<Spanned<RawAt>>,
    #[serde(default)]
    label: Vec<Spanned<RawLabel>>,
    #[serde(default)]
    ground: Vec<Spanned<RawAt>>,
    #[serde(default)]
    probe: Vec<Spanned<RawProbe>>,
    #[serde(default)]
    text: Vec<Spanned<RawText>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSimulation {
    #[serde(default)]
    command: String,
    #[serde(default)]
    directives: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPart {
    name: String,
    element: Option<Spanned<String>>,
    component: Option<String>,
    at: [i32; 2],
    rotation: Option<Spanned<i64>>,
    #[serde(default)]
    mirror: bool,
    value: Option<Spanned<String>>,
    parameters: Option<Spanned<BTreeMap<String, RawValue>>>,
    #[serde(default)]
    settings: BTreeMap<String, RawValue>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWire {
    from: [i32; 2],
    to: [i32; 2],
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAt {
    at: [i32; 2],
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProbe {
    at: Option<[i32; 2]>,
    rotation: Option<Spanned<i64>>,
    part: Option<String>,
    pin: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLabel {
    name: String,
    at: [i32; 2],
    rotation: Option<Spanned<i64>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawText {
    at: [i32; 2],
    text: String,
    size: Option<Spanned<String>>,
}

/// The point `[x, y]` of the item that starts at byte `start` of `text`, within
/// [`MAX_COORDINATE`].
fn point(text: &str, start: usize, [x, y]: [i32; 2]) -> Result<Point, FileError> {
    if x.abs() > MAX_COORDINATE || y.abs() > MAX_COORDINATE {
        return Err(FileError {
            line: line_of(text, start),
            message: format!("[{x}, {y}] is too far out: coordinates are within ±{MAX_COORDINATE}"),
        });
    }
    Ok(Point::new(x, y))
}

/// The line (1-based) of the byte `offset` of `text`.
fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

impl Schematic {
    /// Reads a schematic from the text of a `.simf` file. Items get new ids, in file
    /// order.
    pub fn parse(text: &str) -> Result<Schematic, FileError> {
        let error = |span: Option<Range<usize>>, message: String| FileError {
            line: span.map_or(1, |s| line_of(text, s.start)),
            message,
        };
        // The format first, so that a newer file is refused for what it is rather than
        // for keys this version does not know.
        let first: FirstLook =
            toml::from_str(text).map_err(|e| error(e.span(), e.message().to_string()))?;
        match first.format {
            None => {
                return Err(error(
                    None,
                    "this is not a SimF schematic: it has no `format = 1`".into(),
                ));
            }
            Some(format) if *format.get_ref() == toml::Value::Integer(FORMAT) => {}
            Some(format) => {
                return Err(error(
                    Some(format.span()),
                    format!(
                        "`format = {}`: this version of SimF reads schematics of format {FORMAT}",
                        format.get_ref()
                    ),
                ));
            }
        }
        let raw: RawFile =
            toml::from_str(text).map_err(|e| error(e.span(), e.message().to_string()))?;

        let mut schematic = Schematic::new();
        schematic.title = raw.title.unwrap_or_default();
        if let Some(simulation) = raw.simulation {
            schematic.command = simulation.command;
            schematic.directives = simulation.directives;
        }
        for spanned in raw.part {
            let span = spanned.span();
            let raw = spanned.into_inner();
            let kind = match (raw.element, raw.component) {
                (Some(element), None) => {
                    let letter = element.get_ref();
                    match Element::from_letter(letter) {
                        Some(e) => PartKind::Element(e),
                        None => {
                            return Err(error(
                                Some(element.span()),
                                format!(
                                    "part `{}`: `element = \"{letter}\"` is not one of {}",
                                    raw.name,
                                    letters()
                                ),
                            ));
                        }
                    }
                }
                (None, Some(component)) => PartKind::Component(component),
                (Some(_), Some(_)) => {
                    return Err(error(
                        Some(span),
                        format!(
                            "part `{}` has both `element` and `component`: it is one or the other",
                            raw.name
                        ),
                    ));
                }
                (None, None) => {
                    return Err(error(
                        Some(span),
                        format!(
                            "part `{}` needs `element` (a SPICE element) or `component` (a component file)",
                            raw.name
                        ),
                    ));
                }
            };
            let rotation = match raw.rotation {
                None => Rotation::R0,
                Some(r) => Rotation::from_degrees(*r.get_ref()).ok_or_else(|| {
                    error(
                        Some(r.span()),
                        format!(
                            "part `{}`: `rotation = {}` must be 0, 90, 180 or 270",
                            raw.name,
                            r.get_ref()
                        ),
                    )
                })?,
            };
            let mut part = Part::new(
                raw.name.clone(),
                kind.clone(),
                point(text, span.start, raw.at)?,
            )
            .turned(rotation, raw.mirror);
            part.settings = raw
                .settings
                .into_iter()
                .map(|(k, v)| (k, v.into_text()))
                .collect();
            match (&kind, raw.value, raw.parameters) {
                (PartKind::Component(_), Some(value), _) => {
                    return Err(error(
                        Some(value.span()),
                        format!(
                            "part `{}` is a component: it takes `parameters`, not `value`",
                            raw.name
                        ),
                    ));
                }
                (PartKind::Element(_), _, Some(parameters)) => {
                    return Err(error(
                        Some(parameters.span()),
                        format!(
                            "part `{}` is an element: it takes `value`, not `parameters`",
                            raw.name
                        ),
                    ));
                }
                (PartKind::Element(_), value, None) => {
                    part.value = value.map(Spanned::into_inner).unwrap_or_default();
                }
                (PartKind::Component(_), None, parameters) => {
                    if let Some(parameters) = parameters {
                        part.parameters = parameters
                            .into_inner()
                            .into_iter()
                            .map(|(k, v)| (k, v.into_text()))
                            .collect();
                    }
                }
            }
            schematic.add_part(part);
        }
        for w in raw.wire {
            let start = w.span().start;
            let w = w.into_inner();
            schematic.add_wire(point(text, start, w.from)?, point(text, start, w.to)?);
        }
        for j in raw.junction {
            let start = j.span().start;
            schematic.add_junction(point(text, start, j.into_inner().at)?);
        }
        for l in raw.label {
            let start = l.span().start;
            let l = l.into_inner();
            let facing = match l.rotation {
                None => None,
                Some(r) => Some(Rotation::from_degrees(*r.get_ref()).ok_or_else(|| {
                    error(
                        Some(r.span()),
                        format!(
                            "label `{}`: `rotation = {}` must be 0, 90, 180 or 270",
                            l.name,
                            r.get_ref()
                        ),
                    )
                })?),
            };
            schematic.add_label_facing(l.name, point(text, start, l.at)?, facing);
        }
        for g in raw.ground {
            let start = g.span().start;
            schematic.add_ground(point(text, start, g.into_inner().at)?);
        }
        for spanned in raw.probe {
            let span = spanned.span();
            let start = span.start;
            let p = spanned.into_inner();
            match (p.at, p.part, p.pin) {
                (Some(at), None, None) => {
                    let rotation = match p.rotation {
                        None => Rotation::R0,
                        Some(r) => Rotation::from_degrees(*r.get_ref()).ok_or_else(|| {
                            error(
                                Some(r.span()),
                                format!(
                                    "a probe's `rotation = {}` must be 0, 90, 180 or 270",
                                    r.get_ref()
                                ),
                            )
                        })?,
                    };
                    schematic.add_voltage_probe(point(text, start, at)?, rotation);
                }
                (None, Some(part), Some(pin)) => {
                    if let Some(r) = p.rotation {
                        return Err(error(
                            Some(r.span()),
                            format!(
                                "the probe on `{part}` turns with its part: it takes no `rotation`"
                            ),
                        ));
                    }
                    let Some(id) = schematic.part_named(&part).map(|q| q.id) else {
                        return Err(error(
                            Some(span),
                            format!("a probe is on part `{part}`, which the file does not have"),
                        ));
                    };
                    schematic.add_current_probe(id, pin);
                }
                (Some(_), _, _) => {
                    return Err(error(
                        Some(span),
                        "a probe has `at` (a voltage probe) or `part` and `pin` (a current probe), not both".into(),
                    ));
                }
                (None, None, None) => {
                    return Err(error(
                        Some(span),
                        "a probe needs `at` (a voltage probe) or `part` and `pin` (a current probe)".into(),
                    ));
                }
                (None, _, _) => {
                    return Err(error(
                        Some(span),
                        "a current probe needs both `part` and `pin`".into(),
                    ));
                }
            }
        }
        for spanned in raw.text {
            let span = spanned.span();
            let t = spanned.into_inner();
            if t.text.trim().is_empty() {
                return Err(error(Some(span), "a text has no words".into()));
            }
            let size = match t.size {
                None => TextSize::default(),
                Some(size) => TextSize::from_word(size.get_ref()).ok_or_else(|| {
                    error(
                        Some(size.span()),
                        format!(
                            "`size = \"{}\"` of a text must be normal, heading or title",
                            size.get_ref()
                        ),
                    )
                })?,
            };
            schematic.add_text(t.text, point(text, span.start, t.at)?, size);
        }
        Ok(schematic)
    }

    /// Reads the schematic file `path`.
    pub fn load(path: impl AsRef<Path>) -> Result<Schematic, FileError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| FileError {
            line: 0,
            message: format!("cannot read {}: {e}", path.display()),
        })?;
        Schematic::parse(&text)
    }

    /// The schematic as the text of a `.simf` file.
    pub fn to_file_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("format = {FORMAT}\n"));
        if !self.title.is_empty() {
            out.push_str(&format!("title = {}\n", quoted(&self.title)));
        }
        if !self.command.is_empty() || !self.directives.is_empty() {
            out.push_str("\n[simulation]\n");
            if !self.command.is_empty() {
                out.push_str(&format!("command = {}\n", quoted(&self.command)));
            }
            if !self.directives.is_empty() {
                out.push_str("directives = [\n");
                for d in &self.directives {
                    out.push_str(&format!("    {},\n", quoted(d)));
                }
                out.push_str("]\n");
            }
        }
        for part in &self.parts {
            out.push_str("\n[[part]]\n");
            out.push_str(&format!("name = {}\n", quoted(&part.name)));
            match &part.kind {
                PartKind::Element(e) => {
                    out.push_str(&format!("element = \"{}\"\n", e.letter()));
                }
                PartKind::Component(c) => {
                    out.push_str(&format!("component = {}\n", quoted(c)));
                }
            }
            out.push_str(&format!("at = {}\n", array(part.at)));
            if part.rotation != Rotation::R0 {
                out.push_str(&format!("rotation = {}\n", part.rotation.degrees()));
            }
            if part.mirror {
                out.push_str("mirror = true\n");
            }
            if let PartKind::Element(_) = part.kind {
                out.push_str(&format!("value = {}\n", quoted(&part.value)));
            } else if !part.parameters.is_empty() {
                let entries: Vec<String> = part
                    .parameters
                    .iter()
                    .map(|(k, v)| format!("{} = {}", key(k), quoted(v)))
                    .collect();
                out.push_str(&format!("parameters = {{ {} }}\n", entries.join(", ")));
            }
            if !part.settings.is_empty() {
                let entries: Vec<String> = part
                    .settings
                    .iter()
                    .map(|(k, v)| format!("{} = {}", key(k), quoted(v)))
                    .collect();
                out.push_str(&format!("settings = {{ {} }}\n", entries.join(", ")));
            }
        }
        for w in &self.wires {
            out.push_str(&format!(
                "\n[[wire]]\nfrom = {}\nto = {}\n",
                array(w.from),
                array(w.to)
            ));
        }
        for j in &self.junctions {
            out.push_str(&format!("\n[[junction]]\nat = {}\n", array(j.at)));
        }
        for l in &self.labels {
            out.push_str(&format!(
                "\n[[label]]\nname = {}\nat = {}\n",
                quoted(&l.name),
                array(l.at)
            ));
            if let Some(facing) = l.facing {
                out.push_str(&format!("rotation = {}\n", facing.degrees()));
            }
        }
        for g in &self.grounds {
            out.push_str(&format!("\n[[ground]]\nat = {}\n", array(g.at)));
        }
        for probe in &self.probes {
            match &probe.kind {
                ProbeKind::Voltage { at, rotation } => {
                    out.push_str(&format!("\n[[probe]]\nat = {}\n", array(*at)));
                    if *rotation != Rotation::R0 {
                        out.push_str(&format!("rotation = {}\n", rotation.degrees()));
                    }
                }
                ProbeKind::Current { part, pin } => {
                    // A probe whose part is gone is not written (a schematic keeps none).
                    if let Some(part) = self.part(*part) {
                        out.push_str(&format!(
                            "\n[[probe]]\npart = {}\npin = {}\n",
                            quoted(&part.name),
                            quoted(pin)
                        ));
                    }
                }
            }
        }
        for t in &self.texts {
            out.push_str(&format!(
                "\n[[text]]\nat = {}\ntext = {}\n",
                array(t.at),
                quoted(&t.text)
            ));
            if t.size != TextSize::default() {
                out.push_str(&format!("size = \"{}\"\n", t.size.word()));
            }
        }
        out
    }

    /// Writes the schematic to the file `path`.
    pub fn save(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        std::fs::write(path, self.to_file_text())
    }
}

/// The element letters, for messages: "R, C, L, ...".
fn letters() -> String {
    Element::ALL
        .iter()
        .map(|e| e.letter().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `text` as a TOML string.
fn quoted(text: &str) -> String {
    toml::Value::String(text.to_string()).to_string()
}

/// `name` as a TOML key: bare when it can be.
fn key(name: &str) -> String {
    let bare = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare { name.to_string() } else { quoted(name) }
}

fn array(p: Point) -> String {
    format!("[{}, {}]", p.x, p.y)
}
