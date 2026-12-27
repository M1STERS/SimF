//! One sheet of a KiCad schematic: what its file says, in KiCad's own terms.
//!
//! Source: KiCad, "Schematic File Format" and "S-Expression Format"
//! (dev-docs.kicad.org/en/file-formats), for files of KiCad 8 to 10.

use std::collections::HashMap;

use crate::KicadError;
use crate::sexpr::{Node, parse};

/// KiCad's unit of a schematic: 0.1 µm. A SimF grid step is 1.27 mm of it.
pub(crate) const GRID: i64 = 12_700;

/// The oldest file version read: KiCad 8's.
const OLDEST: i64 = 20_231_120;

/// A place on a sheet, in KiCad's units, y downward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct At {
    pub x: i64,
    pub y: i64,
}

/// A pin of a symbol in the file's library.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LibPin {
    /// 0 for a pin of every unit.
    pub unit: i64,
    /// 0 for a pin of every body style.
    pub style: i64,
    pub name: String,
    pub number: String,
    /// In the symbol, y **upward**, as KiCad's libraries have it.
    pub at: At,
    pub hidden: bool,
    pub power_in: bool,
}

/// A symbol of the file's library.
#[derive(Debug, Clone, Default)]
pub(crate) struct LibSymbol {
    /// Whether it names a net: `power:GND`.
    pub power: bool,
    /// Whether the net it names is only its sheet's.
    pub local_power: bool,
    /// What it is, in the words of its library.
    pub description: String,
    pub pins: Vec<LibPin>,
}

/// A symbol placed on the sheet.
#[derive(Debug, Clone)]
pub(crate) struct Symbol {
    /// Its library and name: `Device:R`.
    pub id: String,
    /// Its key in [`Sheet::library`].
    pub key: String,
    pub at: At,
    /// 0, 90, 180 or 270, counter-clockwise as seen.
    pub angle: i64,
    pub mirror_x: bool,
    pub mirror_y: bool,
    pub unit: i64,
    pub style: i64,
    pub fields: Vec<(String, String)>,
    pub in_simulation: bool,
    pub fitted: bool,
    /// Its reference and unit in each place its sheet is used, by the sheet's path.
    pub instances: Vec<(String, String, i64)>,
}

impl Symbol {
    /// The text of a field, in any case; empty if it has none.
    pub fn field(&self, name: &str) -> &str {
        self.fields
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map_or("", |(_, v)| v)
    }

    /// Where a point of its library symbol is on the sheet.
    pub fn place(&self, p: At) -> At {
        // The library's y goes up.
        let (x, y) = (p.x, -p.y);
        let (x, y) = match self.angle {
            90 => (y, -x),
            180 => (-x, -y),
            270 => (-y, x),
            _ => (x, y),
        };
        At {
            x: self.at.x + if self.mirror_y { -x } else { x },
            y: self.at.y + if self.mirror_x { -y } else { y },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LabelKind {
    Local,
    Global,
    Hierarchical,
}

#[derive(Debug, Clone)]
pub(crate) struct Label {
    pub line: usize,
    pub kind: LabelKind,
    pub name: String,
    pub at: At,
}

/// A sheet inside this one.
#[derive(Debug, Clone)]
pub(crate) struct SubSheet {
    pub line: usize,
    pub uuid: String,
    pub name: String,
    pub file: String,
    /// Its pins: the hierarchical labels inside, and where they are on this sheet.
    pub pins: Vec<(String, At)>,
    /// Both hold for everything inside it too.
    pub in_simulation: bool,
    pub fitted: bool,
}

/// A sheet's file.
#[derive(Debug, Clone, Default)]
pub(crate) struct Sheet {
    pub uuid: String,
    pub library: HashMap<String, LibSymbol>,
    pub symbols: Vec<Symbol>,
    pub wires: Vec<(At, At)>,
    pub buses: Vec<(At, At)>,
    pub junctions: Vec<At>,
    pub labels: Vec<Label>,
    pub sheets: Vec<SubSheet>,
    pub texts: Vec<String>,
}

fn number(node: &Node, k: usize) -> Result<f64, KicadError> {
    let word = node.word(k).unwrap_or("");
    match word.parse::<f64>() {
        // A sheet is at most some metres wide.
        Ok(v) if v.abs() < 1e5 => Ok(v),
        _ => Err(KicadError::at(
            node.line,
            format!("`{}`: `{word}` is not a number it can have", node.name()),
        )),
    }
}

fn at(node: &Node) -> Result<At, KicadError> {
    Ok(At {
        x: (number(node, 1)? * 1e4).round() as i64,
        y: (number(node, 2)? * 1e4).round() as i64,
    })
}

fn need<'a>(node: &'a Node, name: &str) -> Result<&'a Node, KicadError> {
    node.get(name).ok_or_else(|| {
        KicadError::at(
            node.line,
            format!(
                "this `{}` has no `{name}`: the file is damaged",
                node.name()
            ),
        )
    })
}

fn whole(node: &Node, name: &str, default: i64) -> i64 {
    node.value(name)
        .and_then(|w| w.parse().ok())
        .unwrap_or(default)
}

fn ends(node: &Node) -> Result<Vec<At>, KicadError> {
    need(node, "pts")?.all("xy").map(at).collect()
}

impl Sheet {
    pub fn read(text: &str) -> Result<Sheet, KicadError> {
        let root = parse(text)?;
        if root.name() != "kicad_sch" {
            return Err(KicadError::at(root.line, "this is not a KiCad schematic"));
        }
        let version = whole(&root, "version", 0);
        if version < OLDEST {
            return Err(KicadError::at(
                root.line,
                "it was written by a KiCad older than 8: open it in a current KiCad and save it",
            ));
        }
        let mut sheet = Sheet {
            uuid: root.value("uuid").unwrap_or("").to_string(),
            ..Sheet::default()
        };
        for node in root.items() {
            match node.name() {
                "lib_symbols" => {
                    for symbol in node.all("symbol") {
                        let name = symbol.word(1).unwrap_or("").to_string();
                        sheet.library.insert(name, library_symbol(symbol)?);
                    }
                }
                "symbol" => sheet.symbols.push(placed(node)?),
                "wire" | "bus" => {
                    let points = ends(node)?;
                    let into = if node.name() == "wire" {
                        &mut sheet.wires
                    } else {
                        &mut sheet.buses
                    };
                    into.extend(points.windows(2).map(|p| (p[0], p[1])));
                }
                "junction" => sheet.junctions.push(at(need(node, "at")?)?),
                "label" | "global_label" | "hierarchical_label" => sheet.labels.push(Label {
                    line: node.line,
                    kind: match node.name() {
                        "label" => LabelKind::Local,
                        "global_label" => LabelKind::Global,
                        _ => LabelKind::Hierarchical,
                    },
                    name: node.word(1).unwrap_or("").to_string(),
                    at: at(need(node, "at")?)?,
                }),
                "text" | "text_box" if !node.flag("exclude_from_sim") => {
                    sheet.texts.push(node.word(1).unwrap_or("").to_string());
                }
                "sheet" => {
                    let property = |name: &str| {
                        node.all("property")
                            .find(|p| p.word(1) == Some(name))
                            .and_then(|p| p.word(2))
                            .unwrap_or("")
                            .to_string()
                    };
                    let mut pins = Vec::new();
                    for pin in node.all("pin") {
                        pins.push((pin.word(1).unwrap_or("").to_string(), at(need(pin, "at")?)?));
                    }
                    sheet.sheets.push(SubSheet {
                        line: node.line,
                        uuid: node.value("uuid").unwrap_or("").to_string(),
                        name: property("Sheetname"),
                        file: property("Sheetfile"),
                        pins,
                        in_simulation: !node.flag("exclude_from_sim"),
                        fitted: !node.flag("dnp"),
                    });
                }
                _ => {}
            }
        }
        Ok(sheet)
    }
}

/// The unit and the body style in the name of a part of a library symbol: `R_1_1`.
fn unit_and_style(name: &str) -> (i64, i64) {
    let mut words = name.rsplit('_');
    let style = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    let unit = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    (unit, style)
}

fn library_symbol(node: &Node) -> Result<LibSymbol, KicadError> {
    let power = node.get("power");
    let mut symbol = LibSymbol {
        power: power.is_some(),
        local_power: power.is_some_and(|p| p.word(1) == Some("local")),
        description: node
            .all("property")
            .find(|p| matches!(p.word(1), Some("Description" | "ki_description")))
            .and_then(|p| p.word(2))
            .unwrap_or("")
            .to_string(),
        pins: Vec::new(),
    };
    for part in std::iter::once(node).chain(node.all("symbol")) {
        let (unit, style) = if std::ptr::eq(part, node) {
            (0, 0)
        } else {
            unit_and_style(part.word(1).unwrap_or(""))
        };
        for pin in part.all("pin") {
            symbol.pins.push(LibPin {
                unit,
                style,
                name: pin.value("name").unwrap_or("").to_string(),
                number: pin.value("number").unwrap_or("").to_string(),
                at: at(need(pin, "at")?)?,
                hidden: pin.flag("hide"),
                power_in: pin.word(1) == Some("power_in"),
            });
        }
    }
    Ok(symbol)
}

fn placed(node: &Node) -> Result<Symbol, KicadError> {
    let place = need(node, "at")?;
    let id = node.value("lib_id").unwrap_or("").to_string();
    let angle = place.word(3).map_or(Ok(0.0), |_| number(place, 3))?;
    let mirror = node.value("mirror").unwrap_or("");
    let mut instances = Vec::new();
    for project in node.get("instances").iter().flat_map(|i| i.all("project")) {
        for path in project.all("path") {
            instances.push((
                path.word(1).unwrap_or("").to_string(),
                path.value("reference").unwrap_or("").to_string(),
                whole(path, "unit", 1),
            ));
        }
    }
    Ok(Symbol {
        key: node.value("lib_name").unwrap_or(&id).to_string(),
        id,
        at: at(place)?,
        angle: (angle.round() as i64).rem_euclid(360),
        mirror_x: mirror.contains('x'),
        mirror_y: mirror.contains('y'),
        unit: whole(node, "unit", 1),
        style: whole(node, "body_style", whole(node, "convert", 1)),
        fields: node
            .all("property")
            .map(|p| {
                let word = |k| p.word(k).unwrap_or("").to_string();
                // (A private one has the word `private` first.)
                if p.word(1) == Some("private") {
                    (word(2), word(3))
                } else {
                    (word(1), word(2))
                }
            })
            .collect(),
        in_simulation: !node.flag("exclude_from_sim"),
        fitted: !node.flag("dnp"),
        instances,
    })
}
