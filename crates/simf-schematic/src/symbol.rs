//! Where a part's pins are and how it is drawn: its symbol, and the catalog that finds
//! components and symbols.
//!
//! A built-in element is drawn with its symbol from `library/symbols` (shipped with
//! SimF). A component is drawn with its file's `[symbol]`, or, without one, with a
//! **box symbol** made from its pin list: a two-pin part is a small vertical box with a
//! pin at each end; any other part is a box with its first half of pins down the left
//! side and the rest up the right side, as an IC's pins go round its package.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use simf_components::{
    Align, ComponentDef, ControlArea, Library, Move, Shape, SymbolDef, SymbolPoint, TextPlace,
    WordOf, shipped_symbol,
};

use crate::document::{Element, Part, PartKind, Schematic};
use crate::geometry::{Point, place, place_f};
use crate::label::CAPTION_CHAR_WIDTH;

/// Width of a box symbol with pins on both sides, in grid units.
const BOX_WIDTH: i32 = 6;

/// Length of a two-pin part's symbol, from pin to pin.
const TWO_PIN_LENGTH: i32 = 4;

/// A pin of a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolPin {
    /// Its name.
    pub name: String,
    /// What is written next to it when the symbol shows pin labels.
    pub label: String,
    /// Where it is, in the symbol's grid (origin at the part's position).
    pub at: Point,
    /// Whether it may be left connected to nothing without a warning: an
    /// oscilloscope's channels, of which a circuit uses as many as it needs. Set where
    /// [`Catalog::pins`] places a part's pins.
    pub optional: bool,
}

/// A part's symbol: its pins and its drawing.
#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    /// The pins, in the order its netlist line names their nodes.
    pub pins: Vec<SymbolPin>,
    /// The drawing, in the symbol's grid.
    pub shapes: Vec<Shape>,
    /// Where the part's name goes.
    pub name: Option<TextPlace>,
    /// Where the part's value goes.
    pub value: Option<TextPlace>,
    /// Whether the pins' labels are written inside the body, next to them.
    pub pin_labels: bool,
    /// Two opposite corners of a box around the drawing and the pins, in the symbol's
    /// grid: where a click selects the part.
    pub body: (Point, Point),
    /// Where some live parameters are worked during a run (a board's buttons): none
    /// for a part worked anywhere on it.
    pub controls: Vec<ControlArea>,
    /// What moves with a parameter: a switch's lever.
    pub moves: Vec<Move>,
}

impl Symbol {
    /// The symbol a symbol file or table describes, with its pins in the order of
    /// `order` (the element's or the component's pins). A pin `order` names that the
    /// symbol does not have is an error, and so is a pin of the symbol `order` does not
    /// name.
    pub fn from_def<S: AsRef<str>>(def: &SymbolDef, order: &[S]) -> Result<Symbol, String> {
        if let Some(extra) = def.pins.iter().find(|p| {
            !order
                .iter()
                .any(|name| p.name.eq_ignore_ascii_case(name.as_ref()))
        }) {
            return Err(format!(
                "the symbol's pin `{}` is not a pin of the part",
                extra.name
            ));
        }
        let mut pins = Vec::with_capacity(order.len());
        for name in order {
            let name = name.as_ref();
            let pin = def
                .pins
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("the symbol has no pin `{name}`"))?;
            pins.push(SymbolPin {
                name: name.to_string(),
                label: pin.label.clone(),
                at: Point::new(pin.x, pin.y),
                optional: false,
            });
        }
        Ok(Symbol::new(
            pins,
            def.shapes.clone(),
            def.name,
            def.value,
            def.pin_labels,
        )
        .with_controls(def.controls.clone())
        .with_moves(def.moves.clone()))
    }

    /// The symbol with `controls` as its control areas.
    fn with_controls(mut self, controls: Vec<ControlArea>) -> Symbol {
        self.controls = controls;
        self
    }

    /// The symbol with `moves` as what moves in it, which its body has room for.
    fn with_moves(mut self, moves: Vec<Move>) -> Symbol {
        let mut all = self.shapes.clone();
        for m in &moves {
            all.extend(m.at(0.0));
            all.extend(m.at(1.0));
        }
        self.body = bounding_box(&self.pins, &all);
        self.moves = moves;
        self
    }

    /// The live parameter whose control area holds the sheet point `at` (in grid units)
    /// on `part`, placed as the part is (its position, rotation and mirroring); `None`
    /// off every area, and for a symbol with none.
    pub fn control_at(&self, part: &Part, at: [f32; 2]) -> Option<&str> {
        self.controls.iter().find_map(|c| {
            let a = place_f(c.from, part.at, part.rotation, part.mirror);
            let b = place_f(c.to, part.at, part.rotation, part.mirror);
            let inside = (0..2).all(|k| at[k] >= a[k].min(b[k]) && at[k] <= a[k].max(b[k]));
            inside.then_some(c.parameter.as_str())
        })
    }

    fn new(
        pins: Vec<SymbolPin>,
        shapes: Vec<Shape>,
        name: Option<TextPlace>,
        value: Option<TextPlace>,
        pin_labels: bool,
    ) -> Symbol {
        let body = bounding_box(&pins, &shapes);
        Symbol {
            pins,
            shapes,
            name,
            value,
            pin_labels,
            body,
            controls: Vec::new(),
            moves: Vec::new(),
        }
    }
}

/// The smallest box on grid points around `pins` and `shapes` (a circle or an arc
/// counts as its whole circle; a text as its point).
fn bounding_box(pins: &[SymbolPin], shapes: &[Shape]) -> (Point, Point) {
    let mut low = [f32::INFINITY; 2];
    let mut high = [f32::NEG_INFINITY; 2];
    let mut add = |p: SymbolPoint, r: f32| {
        for k in 0..2 {
            low[k] = low[k].min(p[k] - r);
            high[k] = high[k].max(p[k] + r);
        }
    };
    for pin in pins {
        add([pin.at.x as f32, pin.at.y as f32], 0.0);
    }
    for shape in shapes {
        match shape {
            Shape::Line { points } | Shape::Polygon { points, .. } => {
                for &p in points {
                    add(p, 0.0);
                }
            }
            Shape::Circle { center, radius, .. } | Shape::Arc { center, radius, .. } => {
                add(*center, *radius)
            }
            Shape::Text { at, .. } => add(*at, 0.0),
        }
    }
    if low[0] > high[0] {
        return (Point::new(-1, -1), Point::new(1, 1));
    }
    // Coordinates are within ±1000, so these conversions are exact.
    (
        Point::new(low[0].floor() as i32, low[1].floor() as i32),
        Point::new(high[0].ceil() as i32, high[1].ceil() as i32),
    )
}

fn grid(p: Point) -> SymbolPoint {
    [p.x as f32, p.y as f32]
}

/// How many letters of a caption the body of the [`box_symbol`] of `pins` pins is wide.
fn box_letters(pins: usize) -> usize {
    let body = if pins == 2 { 2 } else { BOX_WIDTH - 2 };
    (body as f32 / CAPTION_CHAR_WIDTH).round() as usize
}

/// The box symbol of a part whose pins are `pins`, in order.
pub fn box_symbol<S: AsRef<str>>(pins: &[S]) -> Symbol {
    let pin = |name: &S, at| SymbolPin {
        name: name.as_ref().to_string(),
        label: name.as_ref().to_string(),
        at,
        optional: false,
    };
    let (placed, (a, b)) = match pins {
        [] => (Vec::new(), (Point::new(-1, -1), Point::new(1, 1))),
        [only] => (
            vec![pin(only, Point::new(0, 0))],
            (Point::new(1, -1), Point::new(BOX_WIDTH - 1, 1)),
        ),
        [first, second] => (
            vec![
                pin(first, Point::new(0, 0)),
                pin(second, Point::new(0, TWO_PIN_LENGTH)),
            ],
            (Point::new(-1, 1), Point::new(1, TWO_PIN_LENGTH - 1)),
        ),
        _ => {
            let left = pins.len().div_ceil(2);
            let rows = left as i32;
            let mut placed = Vec::with_capacity(pins.len());
            for (i, name) in pins.iter().enumerate() {
                let at = if i < left {
                    Point::new(0, i as i32)
                } else {
                    Point::new(BOX_WIDTH, rows - 1 - (i - left) as i32)
                };
                placed.push(pin(name, at));
            }
            (placed, (Point::new(1, -1), Point::new(BOX_WIDTH - 1, rows)))
        }
    };
    let mut shapes = vec![Shape::Line {
        points: vec![
            grid(a),
            [b.x as f32, a.y as f32],
            grid(b),
            [a.x as f32, b.y as f32],
            grid(a),
        ],
    }];
    // A lead from each pin to the side of the box it is on.
    for p in &placed {
        let end = Point::new(p.at.x.clamp(a.x, b.x), p.at.y.clamp(a.y, b.y));
        if end != p.at {
            shapes.push(Shape::Line {
                points: vec![grid(p.at), grid(end)],
            });
        }
    }
    let center = [(a.x + b.x) as f32 / 2.0, (a.y + b.y) as f32 / 2.0];
    let pin_labels = placed.len() > 2;
    // Over and under a body full of pin labels, inside an empty one.
    let (over, under) = if pin_labels {
        (a.y as f32 - 0.7, b.y as f32 + 0.7)
    } else {
        (center[1] - 0.5, center[1] + 0.5)
    };
    let text = |y| TextPlace {
        at: [center[0], y],
        align: Align::Center,
    };
    let (name, value) = (text(over), text(under));
    Symbol::new(placed, shapes, Some(name), Some(value), pin_labels)
}

/// The shipped symbol file (without `.toml`) of `element`; `p_type` picks the PNP or
/// P-channel drawing of a transistor.
pub fn element_symbol_name(element: Element, p_type: bool) -> &'static str {
    match element {
        Element::Resistor => "resistor",
        Element::Capacitor => "capacitor",
        Element::Inductor => "inductor",
        Element::Diode => "diode",
        Element::VoltageSource => "voltage_source",
        Element::CurrentSource => "current_source",
        Element::Behavioral => "behavioral",
        Element::Vcvs => "vcvs",
        Element::Vccs => "vccs",
        Element::Cccs => "cccs",
        Element::Ccvs => "ccvs",
        Element::VoltageSwitch => "voltage_switch",
        Element::CurrentSwitch => "current_switch",
        Element::Bjt if p_type => "pnp",
        Element::Bjt => "npn",
        Element::Mosfet if p_type => "pmos",
        Element::Mosfet => "nmos",
    }
}

/// The type of the model `name` (`npn`, `pmos`...), lowercased, as one of `directives`
/// defines it with `.model <name> <type>(...)`; `None` if none does.
pub fn model_type(directives: &[String], name: &str) -> Option<String> {
    directives.iter().find_map(|line| {
        let line = line.lines().next()?.trim();
        let mut words = line.split(|c: char| c.is_whitespace() || c == '(');
        let first = words.next()?;
        if !first.eq_ignore_ascii_case(".model") {
            return None;
        }
        let mut words = words.filter(|w| !w.is_empty());
        let model = words.next()?;
        let kind = words.next()?;
        model
            .eq_ignore_ascii_case(name)
            .then(|| kind.to_ascii_lowercase())
    })
}

/// Finds the component files parts name, as a netlist in the schematic's folder would
/// (next to it, then the library folders, then the components shipped with SimF), and
/// the symbols they are drawn with; keeps what it read.
#[derive(Debug)]
pub struct Catalog {
    library: Library,
    read: Mutex<HashMap<String, Result<Arc<ComponentDef>, String>>>,
    symbols: Mutex<HashMap<String, Result<Arc<Symbol>, String>>>,
}

impl Catalog {
    /// Looks in `folders`, in order, then among the components shipped with SimF.
    pub fn new(folders: Vec<PathBuf>) -> Self {
        Self {
            library: Library::new(folders),
            read: Mutex::new(HashMap::new()),
            symbols: Mutex::new(HashMap::new()),
        }
    }

    /// The catalog of a schematic in the folder `dir`, with the library folders
    /// `libraries` after it: where a netlist in `dir` finds its components.
    pub fn for_folder(dir: &Path, libraries: &[PathBuf]) -> Self {
        let mut folders = vec![dir.to_path_buf()];
        folders.extend(libraries.iter().cloned());
        Self::new(folders)
    }

    /// The library it looks in.
    pub fn library(&self) -> &Library {
        &self.library
    }

    /// Forgets what it read, so that changed files are read again.
    pub fn refresh(&self) {
        self.read.lock().expect("not poisoned").clear();
        self.symbols.lock().expect("not poisoned").clear();
    }

    /// The component `name`, read and checked; why not, as a message.
    pub fn component(&self, name: &str) -> Result<Arc<ComponentDef>, String> {
        let key = name.to_ascii_lowercase();
        let mut read = self.read.lock().expect("not poisoned");
        read.entry(key)
            .or_insert_with(|| match self.library.load(name) {
                Some(Ok(def)) => Ok(def),
                Some(Err(e)) => Err(e.to_string()),
                None => Err(format!(
                    "no component `{name}`: looked for {}",
                    self.library.places(name)
                )),
            })
            .clone()
    }

    /// The symbol under `key`, made by `make` the first time.
    fn cached(
        &self,
        key: String,
        make: impl FnOnce() -> Result<Symbol, String>,
    ) -> Result<Arc<Symbol>, String> {
        if let Some(found) = self.symbols.lock().expect("not poisoned").get(&key) {
            return found.clone();
        }
        // Made outside the lock: reading a component takes the other one.
        let made = make().map(Arc::new);
        self.symbols
            .lock()
            .expect("not poisoned")
            .entry(key)
            .or_insert(made)
            .clone()
    }

    /// The shipped symbol file `name` (`resistor`, `ground`...), with its pins in the
    /// order of `pins`.
    fn shipped(&self, name: &'static str, pins: &[&str]) -> Result<Arc<Symbol>, String> {
        self.cached(format!("symbol:{name}"), || {
            let file = shipped_symbol(name).ok_or_else(|| format!("no symbol `{name}`"))?;
            let def = SymbolDef::parse(file.text, file.file).map_err(|e| e.to_string())?;
            Symbol::from_def(&def, pins)
        })
    }

    /// The symbol of an element; `p_type` picks a PNP or P-channel transistor's drawing
    /// (the pins are the same).
    pub fn element_symbol(&self, element: Element, p_type: bool) -> Result<Arc<Symbol>, String> {
        self.shipped(element_symbol_name(element, p_type), element.pins())
    }

    /// The ground symbol, whose one pin is at its point.
    pub fn ground(&self) -> Result<Arc<Symbol>, String> {
        self.shipped("ground", &["g"])
    }

    /// The symbol of a part of the kind `kind`: an element's (an NPN or N-channel
    /// drawing for a transistor), a component's `[symbol]`, or its box.
    pub fn symbol(&self, kind: &PartKind) -> Result<Arc<Symbol>, String> {
        match kind {
            PartKind::Element(e) => self.element_symbol(*e, false),
            PartKind::Component(name) => {
                let def = self.component(name)?;
                self.cached(
                    format!("component:{}", name.to_ascii_lowercase()),
                    || match &def.symbol {
                        Some(symbol) => Symbol::from_def(symbol, &def.pins),
                        None => Ok(box_symbol(&def.pins)),
                    },
                )
            }
        }
    }

    /// The symbol `part` is drawn with in `schematic`: [`Catalog::symbol`], except that
    /// a transistor whose model the schematic's directives define as `PNP` or `PMOS` is
    /// drawn as one, and that the texts a component's symbol takes from a text parameter
    /// are the part's own. Its pins are the same either way.
    pub fn drawing(&self, part: &Part, schematic: &Schematic) -> Result<Arc<Symbol>, String> {
        if let PartKind::Element(e @ (Element::Bjt | Element::Mosfet)) = part.kind {
            let p_type = part
                .value
                .split_whitespace()
                .next()
                .and_then(|model| model_type(&schematic.directives, model))
                .is_some_and(|kind| kind == "pnp" || kind == "pmos");
            return self.element_symbol(e, p_type);
        }
        let symbol = self.symbol(&part.kind)?;
        let given = |from: &WordOf| {
            part.parameters
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(&from.parameter))
                .map(|(_, text)| from.of(text).to_string())
        };
        let own = symbol
            .shapes
            .iter()
            .any(|s| matches!(s, Shape::Text { from: Some(from), .. } if given(from).is_some()));
        if !own {
            return Ok(symbol);
        }
        let mut symbol = Symbol::clone(&symbol);
        for shape in &mut symbol.shapes {
            if let Shape::Text {
                text,
                from: Some(from),
                ..
            } = shape
                && let Some(word) = given(from)
            {
                *text = word;
            }
        }
        Ok(Arc::new(symbol))
    }

    /// What is written with the name of `part` on the sheet: an element's value, or a
    /// component's title (its file's name if it has none, or cannot be read). Of a title
    /// longer than its [`box_symbol`] is wide, the first word: it stands under the box
    /// among the wires of the pins, or inside it.
    pub fn caption(&self, part: &Part) -> String {
        match &part.kind {
            PartKind::Element(_) => part.value.clone(),
            PartKind::Component(name) => {
                let def = self.component(name).ok();
                let Some(def) = def.filter(|def| !def.title.is_empty()) else {
                    return name.clone();
                };
                let title = def.title.as_str();
                let long = title.chars().count() > box_letters(def.pins.len());
                let first = title.split_whitespace().next();
                match first.filter(|_| def.symbol.is_none() && long) {
                    Some(word) => word.into(),
                    None => title.into(),
                }
            }
        }
    }

    /// The pins of `part` and where they are on the sheet. An oscilloscope's channels are
    /// [`SymbolPin::optional`].
    pub fn pins(&self, part: &Part) -> Result<Vec<SymbolPin>, String> {
        let symbol = self.symbol(&part.kind)?;
        let channels = match &part.kind {
            PartKind::Component(name) => self
                .component(name)
                .ok()
                .and_then(|def| match def.instrument.as_ref().map(|i| &i.kind) {
                    Some(simf_components::InstrumentKind::Oscilloscope { channels }) => {
                        Some(channels.clone())
                    }
                    _ => None,
                })
                .unwrap_or_default(),
            PartKind::Element(_) => Vec::new(),
        };
        Ok(symbol
            .pins
            .iter()
            .map(|p| SymbolPin {
                at: place(p.at, part.at, part.rotation, part.mirror),
                name: p.name.clone(),
                label: p.label.clone(),
                optional: channels.iter().any(|c| c.eq_ignore_ascii_case(&p.name)),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Element;
    use crate::geometry::Rotation;

    #[test]
    fn boxes_put_pins_round_the_body() {
        let two = box_symbol(&["p", "n"]);
        assert_eq!(two.pins[0].at, Point::new(0, 0));
        assert_eq!(two.pins[1].at, Point::new(0, 4));
        assert!(!two.pin_labels);
        let three = box_symbol(&["c", "b", "e"]);
        let at: Vec<Point> = three.pins.iter().map(|p| p.at).collect();
        assert_eq!(at, [Point::new(0, 0), Point::new(0, 1), Point::new(6, 1)]);
        assert!(three.pin_labels);
        let dip: Vec<String> = (1..=28).map(|i| format!("p{i}")).collect();
        let chip = box_symbol(&dip);
        assert_eq!(chip.pins[0].at, Point::new(0, 0));
        assert_eq!(chip.pins[13].at, Point::new(0, 13));
        // Pin 15 is across from pin 14, pin 28 across from pin 1.
        assert_eq!(chip.pins[14].at, Point::new(6, 13));
        assert_eq!(chip.pins[27].at, Point::new(6, 0));
        let distinct: std::collections::HashSet<Point> = chip.pins.iter().map(|p| p.at).collect();
        assert_eq!(distinct.len(), 28);
        assert_eq!(chip.body, (Point::new(0, -1), Point::new(6, 14)));
    }

    #[test]
    fn a_box_has_its_outline_and_a_lead_to_each_pin() {
        let three = box_symbol(&["c", "b", "e"]);
        // The outline, then one lead per pin, from the pin to the box's side.
        assert_eq!(three.shapes.len(), 4);
        assert_eq!(
            three.shapes[0],
            Shape::Line {
                points: vec![
                    [1.0, -1.0],
                    [5.0, -1.0],
                    [5.0, 2.0],
                    [1.0, 2.0],
                    [1.0, -1.0]
                ]
            }
        );
        assert_eq!(
            three.shapes[3],
            Shape::Line {
                points: vec![[6.0, 1.0], [5.0, 1.0]]
            }
        );
        let one = box_symbol(&["x"]);
        assert_eq!(
            one.shapes[1],
            Shape::Line {
                points: vec![[0.0, 0.0], [1.0, 0.0]]
            }
        );
        assert_eq!(box_symbol::<&str>(&[]).shapes.len(), 1);
    }

    #[test]
    fn pins_follow_the_part() {
        let catalog = Catalog::new(Vec::new());
        let part = Part::new(
            "R1",
            PartKind::Element(Element::Resistor),
            Point::new(10, 5),
        )
        .turned(Rotation::R90, false);
        let pins = catalog.pins(&part).unwrap();
        assert_eq!(pins[0].at, Point::new(10, 5));
        assert_eq!(pins[1].at, Point::new(6, 5));
        let pot = Part::new(
            "X1",
            PartKind::Component("potentiometer".into()),
            Point::new(0, 0),
        );
        let names: Vec<String> = catalog
            .pins(&pot)
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["a", "wiper", "b"]);
        let missing = Part::new(
            "X2",
            PartKind::Component("no_such_part".into()),
            Point::new(0, 0),
        );
        let error = catalog.pins(&missing).unwrap_err();
        assert!(error.contains("no component `no_such_part`"), "{error}");
    }

    #[test]
    fn a_control_area_is_found_where_the_part_puts_it() {
        let def = SymbolDef {
            pins: vec![simf_components::SymbolPinDef {
                name: "a".into(),
                label: "a".into(),
                x: 0,
                y: 0,
            }],
            controls: vec![
                simf_components::ControlArea {
                    parameter: "boot".into(),
                    vertical: None,
                    from: [1.0, 1.0],
                    to: [3.0, 2.0],
                },
                simf_components::ControlArea {
                    parameter: "rst".into(),
                    vertical: None,
                    from: [3.0, 4.0],
                    to: [1.0, 3.0],
                },
            ],
            ..SymbolDef::default()
        };
        let symbol = Symbol::from_def(&def, &["a"]).unwrap();
        let mut part = Part::new("X1", PartKind::Component("x".into()), Point::new(10, 10));
        assert_eq!(symbol.control_at(&part, [12.0, 11.5]), Some("boot"));
        // Corners in either order; edges count.
        assert_eq!(symbol.control_at(&part, [11.0, 14.0]), Some("rst"));
        assert_eq!(symbol.control_at(&part, [12.0, 12.5]), None);
        assert_eq!(symbol.control_at(&part, [9.0, 11.5]), None);
        // Turned a quarter clockwise: right becomes down.
        part = part.turned(Rotation::R90, false);
        assert_eq!(symbol.control_at(&part, [8.5, 12.0]), Some("boot"));
        assert_eq!(symbol.control_at(&part, [12.0, 11.5]), None);
        // Mirrored: left and right swapped.
        let mirrored = Part::new("X2", PartKind::Component("x".into()), Point::new(10, 10))
            .turned(Rotation::R0, true);
        assert_eq!(symbol.control_at(&mirrored, [8.0, 11.5]), Some("boot"));
        // A box symbol has none.
        assert!(box_symbol(&["a", "b", "c"]).controls.is_empty());
    }

    #[test]
    fn model_types_come_from_model_lines() {
        let directives = vec![
            ".param r=1k".to_string(),
            ".MODEL qp PNP(bf=100)".to_string(),
            ".model  QN  npn (bf=200)".to_string(),
            ".model mp pmos\n+ (vto=-1)".to_string(),
            // Other lines are not models, whatever their words.
            ".param qx pnp".to_string(),
        ];
        assert_eq!(model_type(&directives, "qx"), None);
        assert_eq!(model_type(&directives, "QP").as_deref(), Some("pnp"));
        assert_eq!(model_type(&directives, "qn").as_deref(), Some("npn"));
        assert_eq!(model_type(&directives, "mp").as_deref(), Some("pmos"));
        assert_eq!(model_type(&directives, "r").as_deref(), None);
        assert_eq!(model_type(&directives, "other"), None);
        assert_eq!(model_type(&[".model".to_string()], "x"), None);
    }

    #[test]
    fn transistors_are_drawn_by_their_model() {
        let catalog = Catalog::new(Vec::new());
        let mut schematic = Schematic::new();
        schematic.directives.push(".model QP pnp(bf=50)".into());
        schematic.directives.push(".model MP PMOS(vto=-1)".into());
        let q = |value: &str| {
            Part::new("Q1", PartKind::Element(Element::Bjt), Point::new(0, 0)).with_value(value)
        };
        let m = |value: &str| {
            Part::new("M1", PartKind::Element(Element::Mosfet), Point::new(0, 0)).with_value(value)
        };
        let npn = catalog.element_symbol(Element::Bjt, false).unwrap();
        let pnp = catalog.element_symbol(Element::Bjt, true).unwrap();
        assert_ne!(npn.shapes, pnp.shapes);
        assert_eq!(npn.pins, pnp.pins);
        assert_eq!(*catalog.drawing(&q("qp"), &schematic).unwrap(), *pnp);
        assert_eq!(*catalog.drawing(&q("QN area=2"), &schematic).unwrap(), *npn);
        assert_eq!(*catalog.drawing(&q(""), &schematic).unwrap(), *npn);
        let nmos = catalog.element_symbol(Element::Mosfet, false).unwrap();
        let pmos = catalog.element_symbol(Element::Mosfet, true).unwrap();
        assert_ne!(nmos.shapes, pmos.shapes);
        assert_eq!(
            *catalog.drawing(&m("MP l=1u w=10u"), &schematic).unwrap(),
            *pmos
        );
        assert_eq!(*catalog.drawing(&m("MN"), &schematic).unwrap(), *nmos);
        // Only transistors look at models.
        let d =
            Part::new("D1", PartKind::Element(Element::Diode), Point::new(0, 0)).with_value("QP");
        assert_eq!(
            *catalog.drawing(&d, &schematic).unwrap(),
            *catalog.element_symbol(Element::Diode, false).unwrap()
        );
    }

    #[test]
    fn every_element_has_its_symbol() {
        let catalog = Catalog::new(Vec::new());
        for e in Element::ALL {
            for p_type in [false, true] {
                let symbol = catalog.element_symbol(e, p_type).unwrap();
                let names: Vec<&str> = symbol.pins.iter().map(|p| p.name.as_str()).collect();
                assert_eq!(names, e.pins(), "{e:?}");
                let distinct: std::collections::HashSet<Point> =
                    symbol.pins.iter().map(|p| p.at).collect();
                assert_eq!(distinct.len(), names.len(), "{e:?}");
                if names.len() == 2 {
                    // As their boxes had them: files of 8b stay connected.
                    assert_eq!(symbol.pins[0].at, Point::new(0, 0), "{e:?}");
                    assert_eq!(symbol.pins[1].at, Point::new(0, 4), "{e:?}");
                }
                assert!(!symbol.shapes.is_empty());
                assert!(symbol.name.is_some() && symbol.value.is_some(), "{e:?}");
            }
        }
        let ground = catalog.ground().unwrap();
        assert_eq!(ground.pins[0].at, Point::new(0, 0));
    }

    #[test]
    fn the_body_covers_the_drawing() {
        let def = SymbolDef {
            pins: vec![simf_components::SymbolPinDef {
                name: "a".into(),
                label: "a".into(),
                x: 0,
                y: 0,
            }],
            shapes: vec![
                Shape::Circle {
                    center: [2.0, 2.0],
                    radius: 1.5,
                    fill: false,
                },
                Shape::Line {
                    points: vec![[-0.5, 0.0], [0.0, 5.2]],
                },
            ],
            ..SymbolDef::default()
        };
        let symbol = Symbol::from_def(&def, &["a"]).unwrap();
        assert_eq!(symbol.body, (Point::new(-1, 0), Point::new(4, 6)));
        assert!(Symbol::from_def(&def, &["a", "b"]).is_err());
        // A pin of the symbol that the part does not have.
        let none: [&str; 0] = [];
        let error = Symbol::from_def(&def, &none).unwrap_err();
        assert!(
            error.contains("pin `a` is not a pin of the part"),
            "{error}"
        );
    }

    /// Changed on disk, a component's symbol is read again after a refresh, not before.
    #[test]
    fn a_refresh_reads_changed_symbols() {
        let dir = std::env::temp_dir().join(format!("simf-refresh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |x: i32| {
            format!(
                "format = 1\n[component]\nname = \"part\"\npins = [\"a\", \"b\"]\n\
                 [[resistor]]\nname = \"r\"\nbetween = [\"a\", \"b\"]\nvalue = 1\n\
                 [symbol]\npins = [{{ name = \"a\", at = [0, 0] }}, {{ name = \"b\", at = [{x}, 0] }}]\n"
            )
        };
        std::fs::write(dir.join("part.toml"), file(2)).unwrap();
        let catalog = Catalog::new(vec![dir.clone()]);
        let kind = PartKind::Component("part".into());
        assert_eq!(catalog.symbol(&kind).unwrap().pins[1].at, Point::new(2, 0));
        std::fs::write(dir.join("part.toml"), file(6)).unwrap();
        assert_eq!(catalog.symbol(&kind).unwrap().pins[1].at, Point::new(2, 0));
        catalog.refresh();
        assert_eq!(catalog.symbol(&kind).unwrap().pins[1].at, Point::new(6, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
