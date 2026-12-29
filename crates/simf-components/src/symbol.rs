//! A part's drawing on a schematic: the `[symbol]` table of a component file, or a
//! symbol file of its own (`library/symbols/`, the built-in elements').
//!
//! Coordinates are in grid units, x to the right and y down, from the part's position.
//! Pins are on grid points (whole numbers); the drawing may use fractions. Arcs' angles
//! are in degrees, counter-clockwise as seen on the sheet, from the right.
//!
//! ```toml
//! [symbol]
//! pins = [{ name = "a", at = [0, 0] }, { name = "k", at = [0, 4] }]
//! lines = [[[0, 0], [0, 1.5]], [[0, 2.5], [0, 4]]]
//! polygons = [{ points = [[-0.6, 1.5], [0.6, 1.5], [0, 2.5]], fill = true }]
//! name = { at = [1.2, 1.5] }
//! value = { at = [1.2, 2.5] }
//! ```
//!
//! SimF's simulation ignores symbols: they only say how the schematic editor draws a
//! part and where its pins are.

use std::ops::Range;

use serde::Deserialize;
use serde::de;
use toml::Spanned;

use crate::ComponentError;
use crate::read::Reader;

/// The largest coordinate a symbol may use, in grid units, either way.
pub const MAX_SYMBOL_COORDINATE: f64 = 1000.0;

/// The most lights a symbol may show (`[pixels]`), and a chain of them may have.
pub const MAX_PIXELS: usize = 256;

/// The height of a text whose `size` is not given, in grid units.
const DEFAULT_TEXT_SIZE: f32 = 0.8;

/// How a text sits on its point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    /// The text starts at the point.
    #[default]
    Left,
    /// The text is centered on the point.
    Center,
    /// The text ends at the point.
    Right,
}

/// A point of a drawing, in grid units: x, y.
pub type SymbolPoint = [f32; 2];

/// A pin of a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolPinDef {
    /// The pin's name, as the component (or the element) names it.
    pub name: String,
    /// What is written next to it when the symbol shows pin labels: `label`, or the name.
    pub label: String,
    /// Where it is: x, in grid units.
    pub x: i32,
    /// Where it is: y, in grid units.
    pub y: i32,
}

/// Where a part's name or value is written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextPlace {
    /// The point.
    pub at: SymbolPoint,
    /// How the text sits on it.
    pub align: Align,
}

/// One piece of a drawing.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// Straight segments through its points.
    Line {
        /// At least two points.
        points: Vec<SymbolPoint>,
    },
    /// A closed outline through its points.
    Polygon {
        /// At least three points.
        points: Vec<SymbolPoint>,
        /// Whether it is filled.
        fill: bool,
    },
    /// A circle.
    Circle {
        /// Its center.
        center: SymbolPoint,
        /// Its radius, above 0.
        radius: f32,
        /// Whether it is filled.
        fill: bool,
    },
    /// An arc of a circle, from the angle `from` counter-clockwise to `to`.
    Arc {
        /// The circle's center.
        center: SymbolPoint,
        /// Its radius, above 0.
        radius: f32,
        /// Where it starts, in degrees counter-clockwise from the right.
        from: f32,
        /// Where it ends.
        to: f32,
    },
    /// A text, which stays upright however the part is turned.
    Text {
        /// Its point.
        at: SymbolPoint,
        /// What it says.
        text: String,
        /// Its height, in grid units.
        size: f32,
        /// How it sits on its point.
        align: Align,
        /// The text parameter it is a word of (`from` and `word`), for a component whose
        /// parts may each say something else: a keypad's key. `text` is then the word of
        /// the parameter's default.
        from: Option<WordOf>,
    },
}

/// One word of a component's text parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordOf {
    /// The parameter, as declared.
    pub parameter: String,
    /// Which word, from 1.
    pub word: usize,
}

impl WordOf {
    /// The word in `text`, the parameter's; empty if `text` has not so many.
    pub fn of<'a>(&self, text: &'a str) -> &'a str {
        text.split_whitespace().nth(self.word - 1).unwrap_or("")
    }
}

/// A symbol: its pins, its drawing, and where the part's name and value go.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SymbolDef {
    /// The pins, in the order the file lists them.
    pub pins: Vec<SymbolPinDef>,
    /// The drawing, in the order it is drawn: lines, polygons, circles, arcs, texts.
    pub shapes: Vec<Shape>,
    /// Where the part's name goes, if the symbol says.
    pub name: Option<TextPlace>,
    /// Where the part's value goes, if the symbol says.
    pub value: Option<TextPlace>,
    /// Whether each pin's label is written inside the body, next to the pin.
    pub pin_labels: bool,
    /// Where on the drawing each of some live parameters is worked during a run
    /// (`controls`, a component's only): a board's buttons. A part whose symbol has
    /// none is worked anywhere on it.
    pub controls: Vec<ControlArea>,
    /// What moves with a parameter (`moves`, a component's only): a switch's lever.
    pub moves: Vec<Move>,
}

/// Shapes of a symbol that move with a parameter that goes from 0 to 1 (an entry of `moves`).
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    /// The parameter, in the component's spelling.
    pub parameter: String,
    /// The parameter's default, for a part that does not give it.
    pub rest: f32,
    /// The shapes, where they are at 0.
    pub shapes: Vec<Shape>,
    /// How they move.
    pub motion: Motion,
}

/// How a [`Move`]'s shapes go from where they are at 0 to where they are at 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Motion {
    /// Straight, this far.
    By(SymbolPoint),
    /// Around a point, counter-clockwise as seen on the sheet.
    Turn {
        /// The point.
        around: SymbolPoint,
        /// How far.
        degrees: f32,
    },
}

impl Move {
    /// The shapes where they are at `part` of the way, 0 to 1.
    pub fn at(&self, part: f32) -> Vec<Shape> {
        let to = |[x, y]: SymbolPoint| match self.motion {
            Motion::By([dx, dy]) => [x + part * dx, y + part * dy],
            Motion::Turn { around, degrees } => {
                let (sin, cos) = (part * degrees).to_radians().sin_cos();
                let (dx, dy) = (x - around[0], y - around[1]);
                [
                    around[0] + dx * cos + dy * sin,
                    around[1] + dy * cos - dx * sin,
                ]
            }
        };
        let mut shapes = self.shapes.clone();
        for shape in &mut shapes {
            match shape {
                Shape::Line { points } | Shape::Polygon { points, .. } => {
                    points.iter_mut().for_each(|p| *p = to(*p));
                }
                Shape::Circle { center, .. } | Shape::Arc { center, .. } => *center = to(*center),
                Shape::Text { at, .. } => *at = to(*at),
            }
        }
        shapes
    }
}

/// A live parameter's area on a symbol (an entry of `controls`): a rectangle by two
/// opposite corners, worked as the parameter's `control` says.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlArea {
    /// The live parameter, in the component's spelling. On a stick's pad, the one that goes from
    /// left to right.
    pub parameter: String,
    /// On a stick's pad, the live parameter that goes from the bottom to the top.
    pub vertical: Option<String>,
    /// One corner.
    pub from: SymbolPoint,
    /// The opposite corner.
    pub to: SymbolPoint,
}

impl ControlArea {
    /// The parameters that are worked on it.
    pub fn parameters(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.parameter).chain(&self.vertical)
    }
}

impl SymbolDef {
    /// Reads a symbol file of its own (`format = 1` and a `[symbol]` table), such as an
    /// element's in `library/symbols`. `file` names it in errors. Its pins are checked
    /// among themselves; whether they are the element's is the caller's to check.
    pub fn parse(text: &str, file: &str) -> Result<SymbolDef, ComponentError> {
        let reader = Reader { text, file };
        reader.check_format("a symbol file")?;
        let raw: RawSymbolFile = toml::from_str(text).map_err(|e| reader.toml_error(&e))?;
        reader.symbol(&raw.symbol, None)
    }
}

// ---------------------------------------------------------------------------------
// The raw tables
// ---------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSymbolFile {
    #[serde(rename = "format")]
    _format: de::IgnoredAny,
    symbol: Spanned<RawSymbol>,
}

type RawPoint = Spanned<[f64; 2]>;

/// The `[symbol]` table, as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawSymbol {
    pins: Option<Spanned<Vec<Spanned<RawSymbolPin>>>>,
    #[serde(default)]
    lines: Vec<Spanned<Vec<RawPoint>>>,
    #[serde(default)]
    polygons: Vec<Spanned<RawPolygon>>,
    #[serde(default)]
    circles: Vec<Spanned<RawCircle>>,
    #[serde(default)]
    arcs: Vec<Spanned<RawArc>>,
    #[serde(default)]
    texts: Vec<Spanned<RawText>>,
    name: Option<Spanned<RawPlace>>,
    value: Option<Spanned<RawPlace>>,
    #[serde(default)]
    pin_labels: bool,
    #[serde(default)]
    controls: Vec<Spanned<RawControl>>,
    #[serde(default)]
    moves: Vec<Spanned<RawMove>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMove {
    parameter: Spanned<String>,
    #[serde(default)]
    lines: Vec<Spanned<Vec<RawPoint>>>,
    #[serde(default)]
    polygons: Vec<Spanned<RawPolygon>>,
    #[serde(default)]
    circles: Vec<Spanned<RawCircle>>,
    by: Option<RawPoint>,
    turn: Option<f64>,
    around: Option<RawPoint>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawControl {
    parameter: Spanned<String>,
    vertical: Option<Spanned<String>>,
    from: RawPoint,
    to: RawPoint,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSymbolPin {
    name: Spanned<String>,
    at: RawPoint,
    label: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolygon {
    points: Vec<RawPoint>,
    #[serde(default)]
    fill: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCircle {
    center: RawPoint,
    radius: f64,
    #[serde(default)]
    fill: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawArc {
    center: RawPoint,
    radius: f64,
    from: f64,
    to: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawText {
    at: RawPoint,
    text: Option<String>,
    from: Option<String>,
    word: Option<usize>,
    size: Option<f64>,
    align: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlace {
    at: RawPoint,
    align: Option<String>,
}

// ---------------------------------------------------------------------------------
// The checks
// ---------------------------------------------------------------------------------

impl Reader<'_> {
    fn error_in(&self, span: &Range<usize>, message: impl Into<String>) -> ComponentError {
        self.error(self.line(span.start), message)
    }

    /// The number `v` at `span`, checked to be finite and within the symbol's range.
    fn coordinate(&self, v: f64, span: &Range<usize>) -> Result<f32, ComponentError> {
        if v.is_finite() && v.abs() <= MAX_SYMBOL_COORDINATE {
            Ok(v as f32)
        } else {
            Err(self.error_in(
                span,
                format!(
                    "{v} is out of range: a symbol's coordinates are within ±{MAX_SYMBOL_COORDINATE} grid units"
                ),
            ))
        }
    }

    pub(crate) fn point(&self, p: &RawPoint) -> Result<SymbolPoint, ComponentError> {
        let [x, y] = *p.get_ref();
        Ok([
            self.coordinate(x, &p.span())?,
            self.coordinate(y, &p.span())?,
        ])
    }

    fn align(
        &self,
        align: Option<&str>,
        default: Align,
        span: &Range<usize>,
    ) -> Result<Align, ComponentError> {
        match align {
            None => Ok(default),
            Some("left") => Ok(Align::Left),
            Some("center") => Ok(Align::Center),
            Some("right") => Ok(Align::Right),
            Some(other) => Err(self.error_in(
                span,
                format!("`align` is \"left\", \"center\" or \"right\", not \"{other}\""),
            )),
        }
    }

    /// A length above 0 (a radius, a text's size).
    fn length(&self, v: f64, what: &str, span: &Range<usize>) -> Result<f32, ComponentError> {
        if v > 0.0 {
            self.coordinate(v, span)
        } else {
            Err(self.error_in(span, format!("{what} must be above 0, not {v}")))
        }
    }

    fn place(&self, raw: &Spanned<RawPlace>) -> Result<TextPlace, ComponentError> {
        let place = raw.get_ref();
        Ok(TextPlace {
            at: self.point(&place.at)?,
            align: self.align(place.align.as_deref(), Align::Left, &raw.span())?,
        })
    }

    /// Lines, polygons and circles, in that order.
    fn outlines(
        &self,
        lines: &[Spanned<Vec<RawPoint>>],
        polygons: &[Spanned<RawPolygon>],
        circles: &[Spanned<RawCircle>],
    ) -> Result<Vec<Shape>, ComponentError> {
        let mut shapes = Vec::new();
        for line in lines {
            if line.get_ref().len() < 2 {
                return Err(self.at(line, "a line needs at least 2 points"));
            }
            let points = line
                .get_ref()
                .iter()
                .map(|p| self.point(p))
                .collect::<Result<_, _>>()?;
            shapes.push(Shape::Line { points });
        }
        for polygon in polygons {
            let raw = polygon.get_ref();
            if raw.points.len() < 3 {
                return Err(self.at(polygon, "a polygon needs at least 3 points"));
            }
            let points: Vec<SymbolPoint> = raw
                .points
                .iter()
                .map(|p| self.point(p))
                .collect::<Result<_, _>>()?;
            if raw.fill && !convex(&points) {
                return Err(self.at(
                    polygon,
                    "a filled polygon must be convex: split it into convex ones",
                ));
            }
            shapes.push(Shape::Polygon {
                points,
                fill: raw.fill,
            });
        }
        for circle in circles {
            let raw = circle.get_ref();
            shapes.push(Shape::Circle {
                center: self.point(&raw.center)?,
                radius: self.length(raw.radius, "a circle's `radius`", &circle.span())?,
                fill: raw.fill,
            });
        }
        Ok(shapes)
    }

    /// Checks an entry of `moves`; its parameter is checked once they are read.
    fn moving(&self, raw: &Spanned<RawMove>) -> Result<Move, ComponentError> {
        let table = raw.get_ref();
        let shapes = self.outlines(&table.lines, &table.polygons, &table.circles)?;
        if shapes.is_empty() {
            return Err(self.at(raw, "what moves needs `lines`, `polygons` or `circles`"));
        }
        let motion = match (&table.by, table.turn, &table.around) {
            (Some(by), None, None) => Motion::By(self.point(by)?),
            (None, Some(turn), Some(around)) if turn.is_finite() && turn.abs() <= 360.0 => {
                Motion::Turn {
                    around: self.point(around)?,
                    degrees: turn as f32,
                }
            }
            _ => {
                return Err(self.at(
                    raw,
                    "what moves has `by` (how far, [x, y]), or `turn` (degrees, within ±360) and `around` (a point)",
                ));
            }
        };
        Ok(Move {
            parameter: self.name(&table.parameter)?,
            rest: 0.0,
            shapes,
            motion,
        })
    }

    /// Checks the `[symbol]` table `raw`. With `pins` (a component's), every pin must
    /// have exactly one place and no other pin may be named.
    pub(crate) fn symbol(
        &self,
        raw: &Spanned<RawSymbol>,
        pins: Option<&[String]>,
    ) -> Result<SymbolDef, ComponentError> {
        let table = raw.get_ref();
        let mut symbol = SymbolDef {
            pin_labels: table.pin_labels,
            ..SymbolDef::default()
        };

        let empty = Vec::new();
        let (raw_pins, pins_span) = match &table.pins {
            Some(list) => (list.get_ref(), list.span()),
            None => (&empty, raw.span()),
        };
        for raw_pin in raw_pins {
            let pin = raw_pin.get_ref();
            let name = self.name(&pin.name)?;
            if let Some(pins) = pins
                && !pins.iter().any(|p| p.eq_ignore_ascii_case(&name))
            {
                return Err(self.at(raw_pin, format!("`{name}` is not a pin of the component")));
            }
            if symbol
                .pins
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&name))
            {
                return Err(self.at(
                    raw_pin,
                    format!("the pin `{name}` appears twice in [symbol]"),
                ));
            }
            let [x, y] = *pin.at.get_ref();
            let at = self.point(&pin.at)?;
            if x.fract() != 0.0 || y.fract() != 0.0 {
                return Err(self.at(
                    raw_pin,
                    "a pin is on a grid point: `at` must be whole numbers",
                ));
            }
            let (x, y) = (at[0] as i32, at[1] as i32);
            if let Some(other) = symbol.pins.iter().find(|p| (p.x, p.y) == (x, y)) {
                return Err(self.at(
                    raw_pin,
                    format!(
                        "the pins `{}` and `{name}` are at the same point [{x}, {y}]",
                        other.name
                    ),
                ));
            }
            // A component's pin keeps the component's spelling.
            let name = pins
                .and_then(|pins| pins.iter().find(|p| p.eq_ignore_ascii_case(&name)))
                .cloned()
                .unwrap_or(name);
            let label = match &pin.label {
                Some(label) if !label.trim().is_empty() => label.trim().to_string(),
                _ => name.clone(),
            };
            symbol.pins.push(SymbolPinDef { name, label, x, y });
        }
        if let Some(pins) = pins
            && let Some(missing) = pins
                .iter()
                .find(|p| !symbol.pins.iter().any(|s| s.name == **p))
        {
            return Err(self.error_in(
                &pins_span,
                format!("the pin `{missing}` has no place in [symbol]"),
            ));
        }

        symbol.shapes = self.outlines(&table.lines, &table.polygons, &table.circles)?;
        for arc in &table.arcs {
            let raw = arc.get_ref();
            let angle = |v: f64| {
                if v.is_finite() && v.abs() <= 720.0 {
                    Ok(v as f32)
                } else {
                    Err(self.at(
                        arc,
                        format!("an arc's angles are within ±720 degrees, not {v}"),
                    ))
                }
            };
            symbol.shapes.push(Shape::Arc {
                center: self.point(&raw.center)?,
                radius: self.length(raw.radius, "an arc's `radius`", &arc.span())?,
                from: angle(raw.from)?,
                to: angle(raw.to)?,
            });
        }
        for text in &table.texts {
            let raw = text.get_ref();
            let (says, from) = match (&raw.text, &raw.from, raw.word) {
                (Some(says), None, None) if says.trim().is_empty() => {
                    return Err(self.at(text, "a text's `text` is empty"));
                }
                (Some(says), None, None) => (says.clone(), None),
                (None, Some(_), Some(0)) => {
                    return Err(self.at(text, "a text's `word` counts from 1"));
                }
                // The word itself, once the parameters are read.
                (None, Some(parameter), Some(word)) => {
                    let parameter = parameter.clone();
                    (String::new(), Some(WordOf { parameter, word }))
                }
                _ => {
                    return Err(self.at(
                        text,
                        "a text has `text`, or both `from` (a text parameter) and `word` (which of its words, from 1)",
                    ));
                }
            };
            if from.is_some() && pins.is_none() {
                return Err(self.at(
                    text,
                    "only a component's text has `from`: an element has no text parameters",
                ));
            }
            let size = match raw.size {
                Some(size) => self.length(size, "a text's `size`", &text.span())?,
                None => DEFAULT_TEXT_SIZE,
            };
            symbol.shapes.push(Shape::Text {
                at: self.point(&raw.at)?,
                text: says,
                from,
                size,
                align: self.align(raw.align.as_deref(), Align::Center, &text.span())?,
            });
        }
        symbol.name = table.name.as_ref().map(|p| self.place(p)).transpose()?;
        symbol.value = table.value.as_ref().map(|p| self.place(p)).transpose()?;
        for control in &table.controls {
            if pins.is_none() {
                return Err(self.at(
                    control,
                    "only a component's symbol has control areas (`controls`): an element has no live parameters",
                ));
            }
            let raw = control.get_ref();
            let parameter = self.name(&raw.parameter)?;
            let vertical = raw.vertical.as_ref().map(|v| self.name(v)).transpose()?;
            let mut named: Vec<&String> = symbol
                .controls
                .iter()
                .flat_map(|c: &ControlArea| c.parameters())
                .collect();
            for parameter in [Some(&parameter), vertical.as_ref()].into_iter().flatten() {
                if named.iter().any(|n| n.eq_ignore_ascii_case(parameter)) {
                    return Err(self.at(
                        control,
                        format!("the parameter `{parameter}` has two areas in [symbol]"),
                    ));
                }
                named.push(parameter);
            }
            let (from, to) = (self.point(&raw.from)?, self.point(&raw.to)?);
            if from[0] == to[0] || from[1] == to[1] {
                return Err(self.at(
                    control,
                    "a control's area needs a width and a height: its corners `from` and `to` differ in x and in y",
                ));
            }
            symbol.controls.push(ControlArea {
                parameter,
                vertical,
                from,
                to,
            });
        }
        for moving in &table.moves {
            if pins.is_none() {
                return Err(self.at(
                    moving,
                    "only a component's symbol has `moves`: an element has no parameters of its own",
                ));
            }
            symbol.moves.push(self.moving(moving)?);
        }
        Ok(symbol)
    }

    /// Checks the control areas of a component's `[symbol]` (`raw`, read into `def`)
    /// against its parameters, which must be read first: each names a live parameter,
    /// and takes its spelling.
    pub(crate) fn symbol_controls(
        &self,
        raw: &Spanned<RawSymbol>,
        def: &mut crate::ComponentDef,
    ) -> Result<(), ComponentError> {
        let Some(symbol) = def.symbol.as_mut() else {
            return Ok(());
        };
        let texts = symbol.shapes.iter_mut().filter_map(|s| match s {
            Shape::Text { text, from, .. } => Some((text, from)),
            _ => None,
        });
        for (written, (text, from)) in raw.get_ref().texts.iter().zip(texts) {
            let Some(from) = from else { continue };
            let parameter = def.parameters.iter().find(|p| {
                p.kind == crate::ParameterKind::Text && p.name.eq_ignore_ascii_case(&from.parameter)
            });
            let Some((parameter, default)) = parameter.and_then(|p| Some((p, p.default.as_ref()?)))
            else {
                return Err(self.at(
                    written,
                    format!(
                        "`{}` is not a text parameter with a default, which a text's `from` names",
                        from.parameter
                    ),
                ));
            };
            from.parameter = parameter.name.clone();
            *text = from.of(&default.text).to_string();
        }
        for (written, moving) in raw.get_ref().moves.iter().zip(&mut symbol.moves) {
            let named = |p: &&crate::Parameter| p.name.eq_ignore_ascii_case(&moving.parameter);
            let parameter = def.parameters.iter().find(named);
            let Some(parameter) = parameter.filter(|p| p.min == Some(0.0) && p.max == Some(1.0))
            else {
                return Err(self.at(
                    written,
                    format!(
                        "`{}` moves nothing: it must be a parameter with `min = 0` and `max = 1`",
                        moving.parameter
                    ),
                ));
            };
            moving.parameter = parameter.name.clone();
            let rest = parameter.default.as_ref().and_then(|d| d.text.parse().ok());
            moving.rest = rest.unwrap_or(0.0);
        }
        for (control, area) in raw.get_ref().controls.iter().zip(&mut symbol.controls) {
            let pad = area.vertical.is_some();
            for name in std::iter::once(&mut area.parameter).chain(&mut area.vertical) {
                let Some(parameter) = def
                    .parameters
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(name))
                else {
                    return Err(self.at(
                        control,
                        format!("`{name}` is not a parameter of the component"),
                    ));
                };
                if !parameter.live {
                    return Err(self.at(
                        control,
                        format!(
                            "the parameter `{name}` is not live: only a live parameter (`live = true`) is worked during a run"
                        ),
                    ));
                }
                if pad != (parameter.control == Some(crate::Control::Stick)) {
                    return Err(self.at(
                        control,
                        format!(
                            "`{name}`: a stick's pad has two parameters with `control = \"stick\"`, `parameter` from left to right and `vertical` from the bottom to the top; any other area has one, of another kind"
                        ),
                    ));
                }
                *name = parameter.name.clone();
            }
        }
        // A part with areas is worked only on them: each live parameter needs one.
        if let Some(first) = raw.get_ref().controls.first() {
            let missing = def.parameters.iter().find(|p| {
                p.live
                    && !symbol
                        .controls
                        .iter()
                        .flat_map(ControlArea::parameters)
                        .any(|n| n.eq_ignore_ascii_case(&p.name))
            });
            if let Some(p) = missing {
                return Err(self.at(
                    first,
                    format!(
                        "the live parameter `{}` has no area in [symbol]'s `controls`: give \
                         each live parameter an area, or none",
                        p.name
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// Whether the polygon through `points` (closed) is convex: it turns the same way at
/// every corner and goes round once. Points on a straight line count as either.
pub(crate) fn convex(points: &[SymbolPoint]) -> bool {
    let n = points.len();
    let edge = |k: usize| {
        let (a, b) = (points[k % n], points[(k + 1) % n]);
        (b[0] - a[0], b[1] - a[1])
    };
    let (mut left, mut right, mut turned) = (false, false, 0.0f64);
    for k in 0..n {
        let (e, f) = (edge(k), edge(k + 1));
        let cross = f64::from(e.0) * f64::from(f.1) - f64::from(e.1) * f64::from(f.0);
        let dot = f64::from(e.0) * f64::from(f.0) + f64::from(e.1) * f64::from(f.1);
        left |= cross > 0.0;
        right |= cross < 0.0;
        turned += cross.atan2(dot);
    }
    // A star turns one way at every corner too, but goes round more than once.
    !(left && right) && turned.abs() < 2.5 * std::f64::consts::PI
}

#[cfg(test)]
mod tests {
    use super::convex;

    #[test]
    fn convex_polygons() {
        assert!(convex(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]));
        assert!(convex(&[[0.0, 0.0], [0.0, 1.0], [1.0, 0.0]]));
        assert!(convex(&[
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 2.0],
            [1.0, 2.0],
            [0.0, 2.0]
        ]));
        // An L, and a pentagram.
        assert!(!convex(&[
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 1.0],
            [1.0, 1.0],
            [1.0, 2.0],
            [0.0, 2.0]
        ]));
        let star: Vec<[f32; 2]> = (0..5)
            .map(|k| {
                let a = (k as f32 * 144.0).to_radians();
                [a.cos(), a.sin()]
            })
            .collect();
        assert!(!convex(&star));
    }
}
