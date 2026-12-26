//! How a net label is drawn: a lead from its point to a small diamond, one grid step
//! away, and its name past it. Which way it goes is chosen so that it stays clear of
//! what connects at its point, or set with [`Label::facing`](crate::Label::facing).

use std::collections::HashMap;

use crate::document::{ItemId, Label, Part, Schematic, Wire};
use crate::edit::{Area, float, ground_area, part_area, through};
use crate::geometry::{Point, Rotation, place, place_f, strictly_inside};
use crate::symbol::{Catalog, Symbol};
use simf_components::Align;

/// The lead's length, in grid units: from the label's point to the next grid point.
pub const LABEL_LEAD: f32 = 1.0;

/// The diamond's width and height, in grid units.
pub const LABEL_MARK: f32 = 0.7;

/// The room between the diamond and the name, in grid units.
const LABEL_GAP: f32 = 0.2;

/// How wide a label's name is taken to be, in grid units per character, for clicks and
/// boxes: about the width of the drawn text.
pub const LABEL_CHAR_WIDTH: f32 = 0.5;

/// How tall a label's name is taken to be, in grid units.
pub const LABEL_HEIGHT: f32 = 1.0;

/// How far beside a part on its side its name and value start, in grid units.
const CAPTION_GAP: f32 = 0.5;
/// A part's name or value as drawn: a line's height, and a letter's width (an estimate).
const CAPTION_HEIGHT: f32 = 0.96;
pub(crate) const CAPTION_CHAR_WIDTH: f32 = 0.45;

/// How a label's name is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelText {
    /// Level, after the diamond (above or below it when the label goes up or down).
    Level,
    /// Along a label that goes up or down, read from the bottom up: a level name would
    /// run over something beside it.
    Upwards,
}

/// Where a label is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LabelPlace {
    /// The label's point.
    pub at: Point,
    /// Which way it goes from there: right as drawn, turned clockwise.
    pub facing: Rotation,
    /// How its name is written.
    pub text: LabelText,
    /// The name's width as taken for boxes, in grid units.
    width: f32,
}

/// The four ways, the preferred first.
const WAYS: [Rotation; 4] = [Rotation::R0, Rotation::R180, Rotation::R270, Rotation::R90];

/// The unit step a label facing `facing` goes, on the sheet.
fn step(facing: Rotation) -> [f32; 2] {
    match facing {
        Rotation::R0 => [1.0, 0.0],
        Rotation::R90 => [0.0, 1.0],
        Rotation::R180 => [-1.0, 0.0],
        Rotation::R270 => [0.0, -1.0],
    }
}

impl LabelPlace {
    /// Which way it goes, one grid unit long.
    pub fn out(&self) -> [f32; 2] {
        step(self.facing)
    }

    /// The point `along` grid units from the label's point, the way it goes.
    pub fn along(&self, along: f32) -> [f32; 2] {
        let ([x, y], [dx, dy]) = (float(self.at), self.out());
        [x + dx * along, y + dy * along]
    }

    /// The middle of the name's near end, in grid units.
    pub fn text_from(&self) -> [f32; 2] {
        self.along(LABEL_LEAD + LABEL_MARK + LABEL_GAP)
    }

    /// The box of the name.
    fn text_area(&self) -> Area {
        let ([x, y], [dx, dy]) = (self.text_from(), self.out());
        let (long, half) = match self.text {
            LabelText::Level if dy != 0.0 => (LABEL_HEIGHT, self.width / 2.0),
            _ => (self.width, LABEL_HEIGHT / 2.0),
        };
        // Its sides are `half` each way across the way it goes.
        Area::new(
            [x - dy * half, y - dx * half],
            [x + dx * long + dy * half, y + dy * long + dx * half],
        )
    }

    /// The box of the lead and the diamond.
    fn mark_area(&self) -> Area {
        let ([x, y], [dx, dy]) = (self.along(LABEL_LEAD + LABEL_MARK), self.out());
        let half = LABEL_MARK / 2.0;
        let [ax, ay] = float(self.at);
        Area::new(
            [ax - dy * half, ay - dx * half],
            [x + dy * half, y + dx * half],
        )
    }

    /// The box of the whole label, its lowest and highest corners in grid units.
    pub fn area(&self) -> ([f32; 2], [f32; 2]) {
        let all = self.whole();
        (all.low, all.high)
    }

    /// The box of its mark alone, without the name.
    pub fn mark(&self) -> ([f32; 2], [f32; 2]) {
        let mark = self.mark_area();
        (mark.low, mark.high)
    }

    fn whole(&self) -> Area {
        self.mark_area().with(self.text_area())
    }

    pub(crate) fn contains(&self, p: [f32; 2], tolerance: f32) -> bool {
        [self.mark_area(), self.text_area()]
            .iter()
            .any(|a| a.grown(tolerance).contains(p))
    }
}

/// Which of the four [`WAYS`] something leaves a point by.
#[derive(Default, Clone, Copy)]
struct Used([bool; 4]);

impl Used {
    /// Notes what goes from the point towards `d`.
    fn towards(&mut self, d: Point) {
        self.0[0] |= d.x > 0;
        self.0[1] |= d.x < 0;
        self.0[2] |= d.y < 0;
        self.0[3] |= d.y > 0;
    }
}

/// Where a part drawn with `symbol` has its name and value, one over the other, when it is
/// on its side and the symbol has them over or under its drawing: the point of the sheet
/// they start from, at the right of the part and half its height. Its pins, or what was at
/// its sides, are now where they were.
pub fn captions_beside(
    symbol: &Symbol,
    at: Point,
    rotation: Rotation,
    mirror: bool,
) -> Option<[f32; 2]> {
    let (low, high) = symbol.body;
    let mut places = symbol.name.iter().chain(&symbol.value).peekable();
    places.peek()?;
    let out = places.all(|p| p.at[1] < low.y as f32 || p.at[1] > high.y as f32);
    if !out || !matches!(rotation, Rotation::R90 | Rotation::R270) {
        return None;
    }
    let corner = |p: Point| place(p, at, rotation, mirror);
    let (a, b) = (corner(low), corner(high));
    let right = a.x.max(b.x) as f32;
    Some([right + CAPTION_GAP, (a.y + b.y) as f32 / 2.0])
}

/// The boxes the name and the value of `part` take on the sheet, two corners each in grid
/// units, as the window writes them: level, sitting on their points of the symbol by the
/// way it is turned, and one over the other when a turn puts them on one row; of two centred
/// texts the name is the upper one, and those over or under a part go beside it when it is
/// turned on its side ([`captions_beside`]). Their widths are estimates.
pub fn caption_boxes(catalog: &Catalog, part: &Part, symbol: &Symbol) -> Vec<([f32; 2], [f32; 2])> {
    let value = catalog.caption(part);
    let on_sheet = |p| place_f(p, part.at, part.rotation, part.mirror);
    let (origin, right) = (on_sheet([0.0, 0.0]), on_sheet([1.0, 0.0]));
    let along = [right[0] - origin[0], right[1] - origin[1]];
    // Where the text goes from its point: -1 back (left, up), 0 both ways, 1 on.
    let side = |align| {
        let sign = match align {
            Align::Center => return [0.0, 0.0],
            Align::Left => 1.0,
            Align::Right => -1.0,
        };
        along.map(|a| a * sign)
    };
    let mut texts: Vec<([f32; 2], [f32; 2], &str)> = Vec::new();
    for (place, text) in [
        (symbol.name, part.name.as_str()),
        (symbol.value, value.as_str()),
    ] {
        if let Some(place) = place.filter(|_| !text.is_empty()) {
            texts.push((on_sheet(place.at), side(place.align), text));
        }
    }
    let boxed = |([x, y], [dx, dy], text): &([f32; 2], [f32; 2], &str)| {
        let width = CAPTION_CHAR_WIDTH * text.chars().count() as f32;
        let (left, top) = (
            x - width * (1.0 - dx) / 2.0,
            y - CAPTION_HEIGHT * (1.0 - dy) / 2.0,
        );
        ([left, top], [left + width, top + CAPTION_HEIGHT])
    };
    if let Some([x, y]) = captions_beside(symbol, part.at, part.rotation, part.mirror) {
        let first = y - (texts.len() as f32 - 1.0) / 2.0 * CAPTION_HEIGHT;
        for (k, text) in texts.iter_mut().enumerate() {
            text.0 = [x, first + k as f32 * CAPTION_HEIGHT];
            text.1 = [1.0, 0.0];
        }
        return texts.iter().map(boxed).collect();
    }
    let centred = texts.iter().all(|t| t.1 == [0.0, 0.0]);
    if let [name, value] = &mut texts[..]
        && (name.0[1] - value.0[1]).abs() < 0.5
    {
        let x = (name.0[0] + value.0[0]) / 2.0;
        let y = (name.0[1] + value.0[1]) / 2.0;
        let up = (1.0 - name.1[1]) / 2.0 * CAPTION_HEIGHT;
        name.0 = [x, y - up];
        value.0 = [x, y - up + CAPTION_HEIGHT];
        value.1 = name.1;
    } else if let [name, value] = &mut texts[..]
        && centred
        && name.0[1] > value.0[1]
    {
        std::mem::swap(&mut name.0, &mut value.0);
    }
    texts.iter().map(boxed).collect()
}

/// Where each label of `schematic` is drawn. One whose way is not set goes where nothing
/// leaves its point, straight on from the wire or pin that ends there if that is as good
/// as another side, and over as little as can be.
pub fn label_places(schematic: &Schematic, catalog: &Catalog) -> HashMap<ItemId, LabelPlace> {
    let mut places = HashMap::new();
    if schematic.labels.is_empty() {
        return places;
    }
    let mut used: HashMap<Point, Used> = schematic
        .labels
        .iter()
        .map(|l| (l.at, Used::default()))
        .collect();
    let mut bodies: Vec<Area> = Vec::new();
    for part in &schematic.parts {
        let body = part_area(catalog, part);
        bodies.push(body);
        if let Ok(symbol) = catalog.drawing(part, schematic) {
            let captions = caption_boxes(catalog, part, &symbol);
            bodies.extend(captions.into_iter().map(|(a, b)| Area::new(a, b)));
        }
        for pin in catalog.pins(part).unwrap_or_default() {
            let Some(used) = used.get_mut(&pin.at) else {
                continue;
            };
            // A pin on a side of the body has the body on its other side.
            let [x, y] = float(pin.at);
            let inward = |v: f32, low: f32, high: f32| i32::from(v <= low) - i32::from(v >= high);
            used.towards(Point::new(
                inward(x, body.low[0], body.high[0]),
                inward(y, body.low[1], body.high[1]),
            ));
        }
    }
    for g in &schematic.grounds {
        bodies.push(ground_area(catalog, g.at));
        if let Some(used) = used.get_mut(&g.at) {
            used.towards(Point::new(0, 1));
        }
    }
    for (&at, used) in &mut used {
        for w in &schematic.wires {
            if at == w.from || at == w.to || strictly_inside(at, w.from, w.to) {
                used.towards(w.from - at);
                used.towards(w.to - at);
            }
        }
    }
    // What `area` would run over: the wires, the parts with their names and the grounds, and the labels `drawn`
    // but for the one numbered `own`.
    let over = |area: Area, drawn: &[Area], own: usize| {
        let others = drawn.iter().enumerate().filter(|&(k, _)| k != own);
        let boxes = bodies.iter().chain(others.map(|(_, a)| a));
        let crossed = |w: &&Wire| through(area, w.from, w.to);
        4 * boxes.filter(|b| b.meets(area)).count() + schematic.wires.iter().filter(crossed).count()
    };
    // Every way first, the names along the labels: narrow, they fit side by side.
    let mut drawn: Vec<Area> = Vec::new();
    for (own, label) in schematic.labels.iter().enumerate() {
        let taken = used.get_mut(&label.at).expect("noted above");
        let facing = label.facing.unwrap_or_else(|| {
            let cost = |k: usize| {
                let place = LabelPlace::of(label, WAYS[k], LabelText::Upwards);
                let straight_on = taken.0[k ^ 1];
                (taken.0[k], over(place.whole(), &drawn, own), !straight_on)
            };
            WAYS[(0..4).min_by_key(|&k| cost(k)).expect("four ways")]
        });
        let way = WAYS.iter().position(|&w| w == facing).expect("one of four");
        taken.0[way] = true;
        let place = LabelPlace::of(label, facing, LabelText::Upwards);
        drawn.push(place.whole());
        places.insert(label.id, place);
    }
    // Then a name above or below its label lies level where there is room.
    for (own, label) in schematic.labels.iter().enumerate() {
        let place = places.get_mut(&label.id).expect("placed above");
        let level = LabelPlace {
            text: LabelText::Level,
            ..*place
        };
        if place.out()[1] == 0.0 || over(level.text_area(), &drawn, own) == 0 {
            *place = level;
            drawn[own] = level.whole();
        }
    }
    places
}

impl LabelPlace {
    fn of(label: &Label, facing: Rotation, text: LabelText) -> Self {
        Self {
            at: label.at,
            facing,
            text,
            width: LABEL_CHAR_WIDTH * label.name.chars().count() as f32,
        }
    }
}
