//! A component as read from its file.

use std::path::PathBuf;
use std::sync::Arc;

use crate::symbol::{SymbolDef, SymbolPoint};

/// A component, read from its file and checked.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentDef {
    /// The name an `X` line uses, as written.
    pub name: String,
    /// What it is, in a sentence; empty if the file gives none.
    pub description: String,
    /// A short name for parts lists ("Push button"); empty if the file gives none, when a
    /// list shows `name`.
    pub title: String,
    /// The group a parts list puts it in ("Lights and switches"); empty if the file gives
    /// none. The simulation ignores it.
    pub category: String,
    /// The letters a new part's name starts with (`LED` gives `LED1`); empty if the file
    /// gives none, when it is `X`. The simulation ignores it.
    pub prefix: String,
    /// The pins, in the order an `X` line connects them.
    pub pins: Vec<String>,
    /// The internal nodes.
    pub nodes: Vec<String>,
    /// The parameters, in file order.
    pub parameters: Vec<Parameter>,
    /// The parts, in file order.
    pub parts: Vec<Part>,
    /// The vendor's subcircuit it is (`[subcircuit]`), in place of parts of its own;
    /// `None` for a component made of parts.
    pub subcircuit: Option<Subcircuit>,
    /// The state variables, in file order.
    pub states: Vec<State>,
    /// The rules (`[[when]]`), in file order.
    pub rules: Vec<Rule>,
    /// The `[logic]` table, which the digital parts follow; `None` without digital
    /// parts.
    pub logic: Option<LogicTable>,
    /// How a schematic draws it (`[symbol]`); `None` without one, when a schematic draws
    /// a box with its pins. The simulation ignores it.
    pub symbol: Option<SymbolDef>,
    /// How it lights up (`[glow]`); `None` for a component that does not.
    pub glow: Option<Glow>,
    /// Its USB-serial line (`[serial]`); `None` for a component without one.
    pub serial: Option<SerialLine>,
    /// Its lamps (`[[lamp]]`), in file order, for a schematic editor: lights on its
    /// symbol. The simulation ignores them.
    pub lamps: Vec<Lamp>,
    /// Its lit shapes (`[lights]`), for a schematic editor: a display's segments. The
    /// simulation ignores them.
    pub lights: Option<Lights>,
    /// The turning part of its symbol (`[shaft]`), for a schematic editor: a motor's
    /// shaft. The simulation ignores it.
    pub shaft: Option<Shaft>,
    /// Where the screen of one of its chips is on its symbol (`[screen]`), for a schematic
    /// editor. The simulation ignores it.
    pub screen: Option<ScreenPlace>,
    /// Where its symbol shows the lights of a chip.
    pub pixels: Option<Pixels>,
    /// Where its symbol shows that it sounds (`[sound]`), for a schematic editor. The
    /// simulation ignores it.
    pub sound: Option<Sound>,
    /// What it measures (`[instrument]`); `None` for a component that is not an
    /// instrument.
    pub instrument: Option<Instrument>,
    /// The file as errors name it: its path, or its name for a component shipped with
    /// SimF.
    pub file: String,
    /// Where the file comes from.
    pub origin: Origin,
    /// The line of the `name` key.
    pub(crate) name_line: usize,
}

impl ComponentDef {
    /// The microcontrollers it holds, itself and in its subcomponents, in file order:
    /// each one's path inside it (`chip`, `mcu:chip`, as a run's events name it after
    /// the instance's name) and its model. A subcomponent holds none until a
    /// [`Library`](crate::Library) has found it.
    pub fn mcus(&self) -> Vec<(String, &str)> {
        self.parts
            .iter()
            .flat_map(|p| match &p.kind {
                PartKind::Mcu { model, .. } => vec![(p.name.clone(), model.as_str())],
                PartKind::Subcomponent {
                    definition: Some(inner),
                    ..
                } => inner
                    .mcus()
                    .into_iter()
                    .map(|(path, model)| (format!("{}:{path}", p.name), model))
                    .collect(),
                _ => Vec::new(),
            })
            .collect()
    }

    /// The pins of its microcontrollers on its pin or node `node` (in any case),
    /// directly or through subcomponents' pins. A chip that does not name in `connect` a
    /// pin of `node`'s own name is given as having it there, whether its model has such
    /// a pin or not (the models are not known here).
    pub fn mcu_pins(&self, node: &str) -> Vec<McuPin> {
        let on = |connect: &[(String, String)]| -> Vec<String> {
            connect
                .iter()
                .filter(|(_, n)| n.eq_ignore_ascii_case(node))
                .map(|(pin, _)| pin.clone())
                .collect()
        };
        let mut found = Vec::new();
        for part in &self.parts {
            match &part.kind {
                PartKind::Mcu { model, connect, .. } => {
                    let mut pins = on(connect);
                    if !connect.iter().any(|(p, _)| p.eq_ignore_ascii_case(node)) {
                        pins.push(node.to_ascii_lowercase());
                    }
                    found.extend(pins.into_iter().map(|pin| McuPin {
                        path: part.name.clone(),
                        model: model.clone(),
                        pin,
                    }));
                }
                PartKind::Subcomponent {
                    connect,
                    definition: Some(inner),
                    ..
                } => {
                    for pin in on(connect) {
                        found.extend(inner.mcu_pins(&pin).into_iter().map(|p| McuPin {
                            path: format!("{}:{}", part.name, p.path),
                            ..p
                        }));
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// The parameter `name` (in any case), if there is one.
    pub fn parameter(&self, name: &str) -> Option<&Parameter> {
        self.parameters
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// The names that formulas may use for the choices of its parameters, `color_green`
    /// for the choice `green` of `color`, each with its place in the list.
    pub fn choice_constants(&self) -> impl Iterator<Item = (String, usize)> + '_ {
        self.parameters.iter().flat_map(|p| {
            p.choices
                .iter()
                .enumerate()
                .map(|(k, choice)| (format!("{}_{choice}", p.name), k))
        })
    }

    /// The place in its list of the choice that a formula names `name` (in any case):
    /// one of [`choice_constants`](Self::choice_constants).
    pub fn choice_constant(&self, name: &str) -> Option<usize> {
        self.choice_constants()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, k)| k)
    }

    /// The text parameter that `value`, a value of a part's `parameters`, passes on: the
    /// one it names, if it is the name of a text parameter. Any other value is a
    /// formula.
    pub fn text_parameter(&self, value: &str) -> Option<&Parameter> {
        self.parameter(value.trim())
            .filter(|p| p.kind == ParameterKind::Text)
    }

    /// The pin or internal node `name` (in any case), as declared.
    pub fn node(&self, name: &str) -> Option<&str> {
        self.pins
            .iter()
            .chain(&self.nodes)
            .find(|n| n.eq_ignore_ascii_case(name))
            .map(String::as_str)
    }
}

/// A subcircuit of a component vendor's model file (the `[subcircuit]` table). SimF ships no
/// vendor's file: the user downloads it, and it is read when a circuit uses the component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subcircuit {
    /// The model file, such as `UA741.301`.
    pub file: String,
    /// The name after `.subckt` in it.
    pub name: String,
    /// The component's pin (as declared, or `0`) for each node of the `.subckt` line, in
    /// that line's order. A pin of the component may be in none.
    pub pins: Vec<String>,
    /// The line of its `file` key.
    pub file_line: usize,
    /// The line of its `name` key.
    pub name_line: usize,
    /// The line of its `pins` key.
    pub pins_line: usize,
}

/// Where a component file comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A file in a folder.
    File(PathBuf),
    /// The library shipped with SimF.
    Shipped,
    /// Text given directly, not a file ([`ComponentDef::parse`]).
    Text,
}

/// A value or a formula as written, with where it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    /// The formula, or a number as written (`true` and `false` become 1 and 0).
    pub text: String,
    /// The line it is on.
    pub line: usize,
    /// What it is, for messages, such as ``the `value` of [[resistor]] `r1` ``.
    pub key: String,
}

/// What a parameter holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterKind {
    /// A number: its default and the values it is given are formulas.
    Number,
    /// A text, such as the name of a file: its default and the values it is given are
    /// taken as written. Formulas cannot read it; a part passes it on by naming it.
    Text,
}

/// A parameter of the component.
#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    /// Its name, as written.
    pub name: String,
    /// A number or a text.
    pub kind: ParameterKind,
    /// Its default: for a number, a formula of the other parameters; for a text, the
    /// text. Only a text parameter may have none: every instance must then give it.
    pub default: Option<Text>,
    /// Its unit, for display (`ohm`, `degC`...).
    pub unit: Option<String>,
    /// The smallest value it may have.
    pub min: Option<f64>,
    /// The largest value it may have.
    pub max: Option<f64>,
    /// The names it is chosen from (`choices`); empty for any other parameter. Its value
    /// is then the place of the chosen name in the list, from 0.
    pub choices: Vec<String>,
    /// What it is.
    pub description: Option<String>,
    /// Whether it may change during a run (`live = true`), when the program running the
    /// circuit makes it live: a potentiometer's position, a button being pressed. Only
    /// formulas that may read states read it; for one run it is then a state.
    pub live: bool,
    /// How a program running the circuit lets it be worked (`control`): `Some` for a
    /// live parameter (a knob unless the file says otherwise), `None` otherwise.
    pub control: Option<Control>,
    /// Whether the text is the path of a file (`file = true`), which a schematic
    /// editor lets one pick and open: a microcontroller's firmware.
    pub file: bool,
    /// Whether that path may be a folder's too (`folder = true`): a sketch's, a Cargo
    /// project's.
    pub folder: bool,
}

impl Parameter {
    /// The place in [`choices`](Self::choices) of `name` (in any case).
    pub fn choice(&self, name: &str) -> Option<usize> {
        self.choices
            .iter()
            .position(|c| c.eq_ignore_ascii_case(name.trim()))
    }
}

/// How a live parameter is worked while the circuit runs (its `control` key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Turned anywhere between its `min` and `max`: a potentiometer's position.
    Knob,
    /// 1 while held, 0 otherwise: a push button.
    Press,
    /// Flipped between 0 and 1 by each click: a toggle switch.
    Toggle,
    /// One of the two ways a stick is pushed, from its `min` to its `max`; let go, it springs back
    /// to their middle: a joystick.
    Stick,
    /// Typed: a day of the years 2000 to 2099, as the number YYYYMMDD.
    Date,
    /// Typed: a time of the day, as the number HHMMSS.
    Time,
}

/// The days of a month of the years 2000 to 2099; 0 if there is no such month.
fn days(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    }
}

impl Control {
    /// What a [`Date`](Self::Date) or a [`Time`](Self::Time) must be, when `value` is not one.
    pub fn problem(self, value: f64) -> Option<&'static str> {
        let whole = (value.fract() == 0.0 && (0.0..=1e8).contains(&value)).then_some(value as u32);
        let [high, middle, low] = whole.map_or([99; 3], |v| [v / 10_000, v / 100 % 100, v % 100]);
        match self {
            Self::Date
                if !(2000..=2099).contains(&high) || !(1..=days(high, middle)).contains(&low) =>
            {
                Some("a day from 20000101 to 20991231 (YYYYMMDD)")
            }
            Self::Time if high > 23 || middle > 59 || low > 59 => {
                Some("a time from 0 to 235959 (HHMMSS)")
            }
            _ => None,
        }
    }

    /// A date or a time as people write it: `2026-12-28`, `18:30:00`. `None` for the others.
    pub fn text(self, value: f64) -> Option<String> {
        let v = value as u32;
        let (high, middle, low) = (v / 10_000, v / 100 % 100, v % 100);
        match self {
            Self::Date => Some(format!("{high:04}-{middle:02}-{low:02}")),
            Self::Time => Some(format!("{high:02}:{middle:02}:{low:02}")),
            _ => None,
        }
    }

    /// The date or the time `value` with one of its numbers, `place` (0: the year or the hour,
    /// 1, 2), one more or, if not `up`, one less. It goes round (after 59 seconds come 0) and
    /// leaves the others alone, but for a day that the month does not have: that is its last.
    pub fn step(self, value: f64, place: usize, up: bool) -> f64 {
        let v = value as u32;
        let mut n = [v / 10_000, v / 100 % 100, v % 100];
        let (first, count) = match (self, place) {
            (Self::Date, 0) => (2000, 100),
            (Self::Date, 1) => (1, 12),
            (Self::Date, 2) => (1, days(n[0], n[1])),
            (Self::Time, 0) => (0, 24),
            (Self::Time, 1 | 2) => (0, 60),
            _ => return value,
        };
        // (An impossible number, from outside, starts from the first.)
        let at = n[place].saturating_sub(first);
        let by = if up { 1 } else { count.max(1) - 1 };
        n[place] = first + (at + by) % count.max(1);
        if self == Self::Date {
            n[2] = n[2].min(days(n[0], n[1]));
        }
        f64::from(n[0] * 10_000 + n[1] * 100 + n[2])
    }

    /// The value of a date or a time that was typed: as [`text`](Self::text) writes it, with
    /// other marks between its numbers or with none, and a time without its seconds.
    pub fn read(self, text: &str) -> Option<f64> {
        let mut parts = text.trim().split(|c: char| !c.is_ascii_digit());
        let mut next = || {
            parts
                .next()
                .map(|p| p.parse::<u32>().ok().filter(|_| p.len() <= 8))
        };
        let numbers = [next(), next(), next(), next()];
        let v = match (self, numbers) {
            (Self::Date | Self::Time, [Some(Some(a)), Some(Some(b)), Some(Some(c)), None])
                if a <= 9999 && b <= 99 && c <= 99 =>
            {
                a * 10_000 + b * 100 + c
            }
            (Self::Time, [Some(Some(a)), Some(Some(b)), None, None]) if a <= 99 && b <= 99 => {
                a * 10_000 + b * 100
            }
            (Self::Time, [Some(Some(v)), None, None, None]) if text.trim().len() == 4 => v * 100,
            (Self::Time, [Some(Some(v)), None, None, None]) if text.trim().len() == 6 => v,
            (Self::Date, [Some(Some(v)), None, None, None]) => v,
            _ => return None,
        };
        let v = f64::from(v);
        self.problem(v).is_none().then_some(v)
    }
}

/// A lamp of a component (a `[[lamp]]` table), for a schematic editor: a small round
/// light on its symbol, lit by the voltage between two of its pins. The simulation
/// ignores it.
#[derive(Debug, Clone, PartialEq)]
pub struct Lamp {
    /// Its name, as written.
    pub name: String,
    /// Its centre, in the symbol's grid.
    pub at: crate::SymbolPoint,
    /// What is written beside it (`PWR`); may be empty.
    pub label: String,
    /// The two pins whose voltage (the first's less the second's) it reads, in the
    /// component's spelling.
    pub between: [String; 2],
    /// The voltage above which the pins' voltage is high, in volts.
    pub above: f64,
    /// What it shows.
    pub shows: LampShows,
}

/// What a lamp shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LampShows {
    /// Lit in this colour (red, green, blue) while the voltage is high: a power LED.
    Level([u8; 3]),
    /// The colour an SK68XX addressable LED's data on the pins sets (`decode =
    /// "sk68xx"`): the first 24 bits after a reset, green, red, blue, most significant
    /// bit first, shown at the next reset.
    Sk68xx,
}

/// How a component lights up (its `[glow]` table), for a schematic editor: by the
/// current into one of its pins, an LED's. The simulation ignores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glow {
    /// The pin whose current (into the component) lights it, as declared.
    pub pin: String,
    /// The current at which it is fully lit: the name of a number parameter whose
    /// default is a plain value (an instance may give another), or a value such as
    /// `20m`.
    pub full: String,
    /// The colour of its light.
    pub color: GlowColor,
}

/// The colour of a light: red, green and blue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlowColor {
    /// Always the same.
    Fixed([u8; 3]),
    /// By a parameter chosen from a list.
    By {
        /// The parameter, as declared.
        parameter: String,
        /// The colour of each of its choices, in their order.
        colors: Vec<[u8; 3]>,
    },
}

/// The shapes of a component's symbol that light up (its `[lights]` table), for a
/// schematic editor: a display's segments, each lit by the current of its own diode. The
/// simulation ignores them.
#[derive(Debug, Clone, PartialEq)]
pub struct Lights {
    /// The average current at which one is fully lit, as [`Glow::full`].
    pub full: String,
    /// The colour of their light.
    pub color: GlowColor,
    /// The shapes, in file order.
    pub shapes: Vec<Light>,
}

/// One lit shape.
#[derive(Debug, Clone, PartialEq)]
pub struct Light {
    /// Its name, as written.
    pub name: String,
    /// The `[[diode]]`s whose currents, added, light it, in the component's spelling:
    /// those of them that the instance has (a diode may have a `when`).
    pub diodes: Vec<String>,
    /// The colour of each of `diodes`, when they have their own: its light is then their mix.
    /// Empty: that of the table.
    pub colors: Vec<[u8; 3]>,
    /// Where it is on the symbol.
    pub shape: LightShape,
}

/// The shape of a [`Light`], in the symbol's grid.
#[derive(Debug, Clone, PartialEq)]
pub enum LightShape {
    /// A convex polygon, by its corners.
    Polygon(Vec<crate::SymbolPoint>),
    /// A disc.
    Circle {
        /// Its centre.
        center: crate::SymbolPoint,
        /// Its radius.
        radius: f32,
    },
}

/// The part of a component's symbol that turns (its `[shaft]` table), for a schematic
/// editor: a motor's shaft, a servo's arm. The simulation ignores it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shaft {
    /// What turns it.
    pub turned: TurnedBy,
    /// Whether it turns clockwise, as seen on the symbol, when what turns it is positive.
    pub clockwise: bool,
    /// The point it turns about.
    pub center: SymbolPoint,
    /// What is drawn of it, filled: convex polygons, as they are at the angle 0.
    pub polygons: Vec<Vec<SymbolPoint>>,
    /// Where its speed or its angle is written, from there to the right.
    pub reading: SymbolPoint,
}

/// Where a component's symbol shows that it sounds, and at which frequency (its `[sound]` table),
/// for a schematic editor. The simulation ignores it, and nothing is heard.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    /// The internal node whose voltage to ground is the frequency, 1 V for each hertz; 0 V while
    /// it is silent.
    pub frequency: String,
    /// Where its waves are drawn from, to the right.
    pub at: SymbolPoint,
    /// Where the frequency is written, from there to the right.
    pub reading: SymbolPoint,
}

/// Where a component's symbol shows what one of its chips displays (its `[screen]` table),
/// for a schematic editor. The simulation ignores it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenPlace {
    /// The chip, as the run names it after the component's own name: `lcd`, or
    /// `display:lcd` in a subcomponent.
    pub chip: String,
    /// The left top and the right bottom corners of its characters.
    pub area: [SymbolPoint; 2],
    /// The dots' colour.
    pub color: GlowColor,
}

/// Where a component's symbol shows the lights of one of its chips (its `[pixels]` table),
/// for a schematic editor. The simulation ignores it.
#[derive(Debug, Clone, PartialEq)]
pub struct Pixels {
    /// The chip, named as in [`ScreenPlace::chip`].
    pub chip: String,
    /// Each light, in the order of the data, or in that of `lights`.
    pub places: Vec<PixelPlace>,
    /// Which of the chip's lights, from 0, each place shows: a digit's point may have none, and
    /// a colon two. `None`: each its own.
    pub lights: Option<Vec<usize>>,
    /// The colour of lights that have only one; `None` for those that have any.
    pub color: Option<GlowColor>,
}

impl Pixels {
    /// Each place with the light it shows, of `shown`.
    pub fn lit<'a, T: Copy>(
        &'a self,
        shown: &'a [T],
    ) -> impl Iterator<Item = (&'a PixelPlace, T)> + 'a {
        let light = move |k| self.lights.as_ref().map_or(k, |lights| lights[k]);
        let places = self.places.iter().enumerate();
        places.filter_map(move |(k, place)| Some((place, *shown.get(light(k))?)))
    }
}

/// Where a light of [`Pixels`] is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PixelPlace {
    /// Its middle.
    pub at: SymbolPoint,
    /// How far it is turned, in degrees counter-clockwise.
    pub turn: f32,
    /// How wide and how high it is, in grid units, before it is turned.
    pub size: [f32; 2],
}

impl PixelPlace {
    /// Its corners, with `edge` of its shorter side taken from each side of it.
    pub fn corners(&self, edge: f32) -> [SymbolPoint; 4] {
        let inset = edge * self.size[0].min(self.size[1]);
        let [w, h] = self.size.map(|s| s / 2.0 - inset);
        let (sin, cos) = self.turn.to_radians().sin_cos();
        [[-w, -h], [w, -h], [w, h], [-w, h]].map(|[x, y]| {
            [
                self.at[0] + x * cos + y * sin,
                self.at[1] - x * sin + y * cos,
            ]
        })
    }
}

/// What turns a [`Shaft`]: the voltage of an internal node of the component to ground.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnedBy {
    /// Its speed in turns a minute, 1 V each; the node, as declared.
    Speed(String),
    /// Its angle in degrees, 1 V each; the node, as declared.
    Angle(String),
}

/// A measuring instrument (its `[instrument]` table), for a schematic editor: what the
/// part reads and where its display is on its symbol. The simulation ignores it; the
/// parts of the file make the circuit the instrument puts in (nothing, a resistor, a
/// 0 V source).
#[derive(Debug, Clone, PartialEq)]
pub struct Instrument {
    /// What it reads.
    pub kind: InstrumentKind,
    /// The display's box on the symbol, `[[left, top], [right, bottom]]`, in grid units:
    /// a meter's reading, an oscilloscope's small screen.
    pub display: [SymbolPoint; 2],
}

impl Instrument {
    /// How a meter reads, `None` for an oscilloscope or a generator.
    pub fn meter(&self) -> Option<&Meter> {
        match &self.kind {
            InstrumentKind::Voltmeter { meter, .. } | InstrumentKind::Ammeter { meter, .. } => {
                Some(meter)
            }
            InstrumentKind::Oscilloscope { .. } | InstrumentKind::Generator { .. } => None,
        }
    }
}

/// What an instrument reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstrumentKind {
    /// The voltage between two pins, `V(plus) - V(minus)`; pins as declared.
    Voltmeter {
        /// The pin read as positive.
        plus: String,
        /// The pin read against.
        minus: String,
        /// How it reads.
        meter: Meter,
    },
    /// The current through a `[[voltage_source]]` of the component, by its name: the
    /// current in at its first node and out at its second.
    Ammeter {
        /// The part whose current it reads.
        sense: String,
        /// How it reads.
        meter: Meter,
    },
    /// The voltages of its channel pins against ground, each shown on a screen.
    Oscilloscope {
        /// The channel pins, as declared, in the order given (shown as A, B, …).
        channels: Vec<String>,
    },
    /// A function generator's front panel, which sets a `[[generator]]` of the
    /// component (its parameters, or the generator itself while the circuit runs) and
    /// turns its output on and off.
    Generator {
        /// The `[[generator]]` the panel drives, by its name as declared.
        source: String,
        /// The live parameter from 0 to 1 that the OUTPUT key flips, as declared.
        output: String,
    },
}

/// How a meter reads: what it shows, over how long.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meter {
    /// Whether it shows the mean (`dc`) or the RMS of the part that varies (`ac`).
    pub mode: MeterMode,
    /// The number parameter that holds the time each reading is taken over.
    pub window: String,
}

/// How a meter shows what it reads over its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeterMode {
    /// The mean.
    Dc,
    /// The RMS of what is left once the mean is taken away.
    Ac,
}

/// A component's serial line (its `[serial]` table), for a schematic editor's Serial
/// monitor: in a live run the monitor types into `pin` through `r`, as a board's USB
/// chip does, or as a USB-serial adapter clipped onto a bare chip's receive pin does.
/// The simulation ignores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialLine {
    /// The pin the line drives (the chip's receive pin, through `r`), as declared.
    pub pin: String,
    /// The resistance between the line and the pin, a plain value such as `1k`.
    pub r: String,
    /// The line's high level in volts, a plain value (`v`): `5` by default, `3.3` for an
    /// ESP32-C3.
    pub v: String,
    /// Whether the line is there only while nothing else is wired to `pin` (a bare
    /// chip's adapter), rather than always (a board's USB chip, soldered to its pin).
    pub only_if_free: bool,
    /// The chip's serial line it types into, as the chip's events name it (`channel`):
    /// `USART0` by default (the ATmega328P's), `UART0` for an ESP32-C3.
    pub channel: String,
    /// The baud it types at until it is set (`baud`): 9600 by default (Arduino's
    /// `Serial.begin(9600)`), 115200 for an ESP32-C3 (its ROM's and esp-println's).
    pub baud: u32,
}
/// A state variable: a number that only rules change.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// Its name, as written.
    pub name: String,
    /// Its value when an analysis starts: a formula of the parameters.
    pub initial: Text,
}

/// A rule (`[[when]]`): when `trigger` becomes true while every guard holds, it sets
/// states.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// Its name: `name`, or `when1`, `when2`... after its place in the file.
    pub name: String,
    /// The line of its `[[when]]`.
    pub line: usize,
    /// The trigger (`if`): a comparison `<`, `<=`, `>` or `>=`.
    pub trigger: Text,
    /// The comparisons that must hold for it to fire (`while`).
    pub guards: Vec<Text>,
    /// The states it sets and their new values, in the order they are written.
    pub set: Vec<(String, Text)>,
}

/// The `[logic]` table: the supply that a component's digital parts follow, as the
/// parts of a CMOS IC do, and the defaults of their electrical keys.
///
/// A digital part's levels are its ground and its supply: an output switches between
/// those pins through `rlow` and `rhigh`. Its thresholds are fractions of the supply's
/// voltage; they, its delays and its output resistances are formulas of it, `V(supply,
/// ground)`, sampled at every solution (a change of an output takes the timing in effect
/// when it starts).
#[derive(Debug, Clone, PartialEq)]
pub struct LogicTable {
    /// The supply pin or node.
    pub supply: String,
    /// The ground pin or node, which levels and thresholds are relative to.
    pub ground: String,
    /// The defaults of the digital parts' keys.
    pub keys: LogicKeys,
    /// The line of `[logic]`.
    pub line: usize,
}

/// The electrical keys of digital parts: in `[logic]` for all of them, or on a part
/// for that part alone. A key that neither gives takes its default.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogicKeys {
    /// Where an input switches, as a fraction of the supply (0.5). Like the timing, it
    /// may be a formula of the supply's voltage.
    pub threshold: Option<Text>,
    /// The width of a Schmitt-trigger input's hysteresis, as a fraction of the supply: it
    /// reads high from `threshold + hysteresis/2` up and low from `threshold -
    /// hysteresis/2` down (0).
    pub hysteresis: Option<Text>,
    /// The propagation delay: from the input crossing its threshold to the output crossing
    /// the middle of its swing, as datasheets give it (0).
    pub tpd: Option<Text>,
    /// The transition time: how long the output takes from 10 % to 90 % of its swing, as
    /// datasheets give it (0).
    pub tt: Option<Text>,
    /// A tri-state output's enable time, as datasheets give it (tPZH, tPZL): from the
    /// enable crossing its threshold to the output, turned on, crossing the middle of its
    /// swing (`tpd`).
    pub ten: Option<Text>,
    /// A tri-state output's disable time, as datasheets give it (tPHZ, tPLZ): from the
    /// enable crossing its threshold to the output letting go (`ten`).
    pub tdis: Option<Text>,
    /// The output resistance, high or low (1 Ω, as an `A` device's).
    pub rout: Option<Text>,
    /// The output resistance when high (`rout`).
    pub rhigh: Option<Text>,
    /// The output resistance when low (`rout`).
    pub rlow: Option<Text>,
}

/// What a digital part does.
#[derive(Debug, Clone, PartialEq)]
pub enum DigitalKind {
    /// `[[buf]]`: its input.
    Buf,
    /// `[[inv]]`: the complement of its input.
    Inv,
    /// `[[and]]`.
    And,
    /// `[[nand]]`.
    Nand,
    /// `[[or]]`.
    Or,
    /// `[[nor]]`.
    Nor,
    /// `[[xor]]`, of two inputs.
    Xor,
    /// `[[xnor]]`, of two inputs.
    Xnor,
    /// `[[dflop]]`: a D flip-flop, with active-high PRE and CLR.
    DFlop,
    /// `[[srflop]]`: a set-reset flip-flop; R wins.
    SrFlop,
    /// `[[tristate]]`: its input while its enable is high, floating while it is low.
    Tristate,
    /// `[[expression]]`: a logic formula of its inputs.
    Expression(BoolExpr),
}

impl DigitalKind {
    /// The kind's table name, such as `nand`.
    pub fn table(&self) -> &'static str {
        match self {
            DigitalKind::Buf => "buf",
            DigitalKind::Inv => "inv",
            DigitalKind::And => "and",
            DigitalKind::Nand => "nand",
            DigitalKind::Or => "or",
            DigitalKind::Nor => "nor",
            DigitalKind::Xor => "xor",
            DigitalKind::Xnor => "xnor",
            DigitalKind::DFlop => "dflop",
            DigitalKind::SrFlop => "srflop",
            DigitalKind::Tristate => "tristate",
            DigitalKind::Expression(_) => "expression",
        }
    }
}

/// A logic formula of a part's inputs, as `[[expression]]` gives it: `&`, `|`, `!`,
/// parentheses, 0 and 1.
#[derive(Debug, Clone, PartialEq)]
pub enum BoolExpr {
    /// Input `k` of the part.
    Input(usize),
    /// 0 or 1.
    Constant(bool),
    /// `!a`.
    Not(Box<BoolExpr>),
    /// `a & b`.
    And(Box<BoolExpr>, Box<BoolExpr>),
    /// `a | b`.
    Or(Box<BoolExpr>, Box<BoolExpr>),
}

impl BoolExpr {
    /// Its value in row `row` of the truth table, where input `k` is bit `k`.
    pub fn value(&self, row: usize) -> bool {
        match self {
            BoolExpr::Input(k) => row >> k & 1 == 1,
            BoolExpr::Constant(b) => *b,
            BoolExpr::Not(a) => !a.value(row),
            BoolExpr::And(a, b) => a.value(row) && b.value(row),
            BoolExpr::Or(a, b) => a.value(row) || b.value(row),
        }
    }
}

/// A pin of a microcontroller of a component (see [`ComponentDef::mcu_pins`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McuPin {
    /// The microcontroller's path inside the component (`mcu:chip`).
    pub path: String,
    /// Its model.
    pub model: String,
    /// The model's pin.
    pub pin: String,
}

/// A part of the component.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Its name, as written.
    pub name: String,
    /// The line of its `[[kind]]`.
    pub line: usize,
    /// What it is.
    pub kind: PartKind,
    /// Its `when`: a formula of the parameters; where it is 0 the part is not built at
    /// all. `None` means always. Analog parts and subcomponents may have one.
    pub when: Option<Text>,
    /// Lines of a subcomponent's keys, for the checks made once its definition is found.
    pub(crate) lines: SubcomponentLines,
}

/// The lines of a subcomponent's keys.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct SubcomponentLines {
    pub(crate) component: usize,
    pub(crate) connect: usize,
    /// One per entry of `parameters`.
    pub(crate) parameters: Vec<usize>,
}

/// A `[[generator]]`: a function generator's output, the voltage of the first node over
/// the second: a sine, a square or a triangle, which a program running the circuit may
/// retune while it runs. Its values are formulas of the parameters (not live ones: the
/// program retunes the generator itself).
#[derive(Debug, Clone, PartialEq)]
pub struct Generator {
    /// The output and the common node.
    pub between: [String; 2],
    /// `sine`, `square` or `triangle` (in any case), or the name of a text
    /// parameter that holds one.
    pub shape: Text,
    /// In hertz.
    pub frequency: Text,
    /// Peak to peak, in volts.
    pub amplitude: Text,
    /// The middle of the wave, in volts; 0 if not given.
    pub offset: Option<Text>,
    /// Square: the fraction of the period it is high; 0.5 if not given.
    pub duty: Option<Text>,
    /// Triangle: the fraction of the period it rises; 0.5 if not given.
    pub symmetry: Option<Text>,
    /// Square: the time of each edge, in seconds; 0 if not given.
    pub rise: Option<Text>,
}

/// The polarity of a transistor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Polarity {
    /// `npn` or `nmos`.
    N,
    /// `pnp` or `pmos`.
    P,
}

/// The kinds of parts and what each is given.
#[derive(Debug, Clone, PartialEq)]
pub enum PartKind {
    /// `[[resistor]]`: `value` in ohms, a formula that may read the circuit.
    Resistor {
        /// Its two nodes.
        between: [String; 2],
        /// The resistance.
        value: Text,
    },
    /// `[[capacitor]]`: `value` in farads, of the parameters.
    Capacitor {
        /// Its two nodes.
        between: [String; 2],
        /// The capacitance.
        value: Text,
        /// The initial voltage, with `.tran ... uic`.
        ic: Option<Text>,
    },
    /// `[[inductor]]`: `value` in henries, of the parameters.
    Inductor {
        /// Its two nodes.
        between: [String; 2],
        /// The inductance.
        value: Text,
        /// The initial current, with `.tran ... uic`.
        ic: Option<Text>,
    },
    /// `[[voltage_source]]`: the voltage of the first node over the second.
    VoltageSource {
        /// The positive and the negative node.
        between: [String; 2],
        /// The voltage, a formula that may read the circuit.
        value: Text,
    },
    /// `[[current_source]]`: a current that flows through it from the first node to the
    /// second, as in SPICE.
    CurrentSource {
        /// The node the current leaves the circuit at, and the one it returns at.
        between: [String; 2],
        /// The current, a formula that may read the circuit.
        value: Text,
    },
    /// `[[generator]]`: a function generator's output (see [`Generator`]).
    Generator(Box<Generator>),
    /// `[[switch]]`: `ron` while `closed` is true (above 0.5), `roff` otherwise.
    Switch {
        /// Its two nodes.
        between: [String; 2],
        /// When it is closed: a formula of parameters and states, so it changes only at
        /// events.
        closed: Text,
        /// The resistance when closed (1 Ω if not given).
        ron: Option<Text>,
        /// The resistance when open (1 TΩ if not given).
        roff: Option<Text>,
    },
    /// `[[diode]]`.
    Diode {
        /// The anode.
        anode: String,
        /// The cathode.
        cathode: String,
        /// The model parameters (those of a `.model ... D`), lowercased, in file order.
        model: Vec<(String, Text)>,
    },
    /// `[[npn]]` or `[[pnp]]`.
    Bjt {
        /// NPN or PNP.
        polarity: Polarity,
        /// The collector.
        collector: String,
        /// The base.
        base: String,
        /// The emitter.
        emitter: String,
        /// The model parameters (those of a `.model ... NPN`), lowercased.
        model: Vec<(String, Text)>,
    },
    /// `[[nmos]]` or `[[pmos]]`, a level-1 MOSFET.
    Mosfet {
        /// N or P channel.
        polarity: Polarity,
        /// The drain.
        drain: String,
        /// The gate.
        gate: String,
        /// The source.
        source: String,
        /// The bulk; the source if not given.
        bulk: String,
        /// The channel length.
        l: Option<Text>,
        /// The channel width.
        w: Option<Text>,
        /// The model parameters (those of a `.model ... NMOS`), lowercased.
        model: Vec<(String, Text)>,
    },
    /// `[[subcomponent]]`: another component.
    Subcomponent {
        /// The component's name.
        component: String,
        /// Each of its pins and the node of this component it connects to.
        connect: Vec<(String, String)>,
        /// Values for its parameters: formulas of this component's parameters, or, for
        /// a text parameter, the name of one of this component's text parameters
        /// ([`ComponentDef::text_parameter`]).
        parameters: Vec<(String, Text)>,
        /// Its definition, once a [`Library`](crate::Library) has found it.
        definition: Option<Arc<ComponentDef>>,
    },
    /// `[[mcu]]`: a microcontroller, which runs its program in the circuit. Its model,
    /// pins and parameters are checked when an instance is built, where the model is
    /// known.
    Mcu {
        /// The model, such as `atmega328p`.
        model: String,
        /// The model's pins that `connect` names, each with the node of this component it
        /// connects to. A pin it does not name connects to the pin or internal node of
        /// the same name.
        connect: Vec<(String, String)>,
        /// Values for the model's parameters, as for a subcomponent's: formulas, or the
        /// name of a text parameter of this component, whose text they pass on.
        parameters: Vec<(String, Text)>,
    },
    /// `[[chip]]`: a chip with logic of its own (the crate `simf-parts`), whose model, pins
    /// and parameters are checked when an instance is built, as an [`Mcu`](Self::Mcu)'s.
    Chip {
        /// The model, such as `hd44780`.
        model: String,
        /// The model's pins that `connect` names, each with its node of this component; the
        /// others connect to the pin or node of their name.
        connect: Vec<(String, String)>,
        /// Values for the model's parameters: formulas.
        parameters: Vec<(String, Text)>,
    },
    /// A digital part (`[[nand]]`, `[[dflop]]`...), which follows the supply of
    /// [`ComponentDef::logic`].
    Digital {
        /// What it does.
        kind: DigitalKind,
        /// The node of each input, in the order of its kind: a gate's or an expression's
        /// inputs; D, CLK, PRE and CLR of a D flip-flop (PRE and CLR may be unused,
        /// `None`); S and R of an SR flip-flop; the input and the enable of a tri-state
        /// buffer.
        inputs: Vec<Option<String>>,
        /// The node of the output (Q of a flip-flop), if it is used.
        q: Option<String>,
        /// The node of a flip-flop's complementary output, if it is used.
        q_bar: Option<String>,
        /// Whether a flip-flop starts with Q high: a formula of the parameters.
        start_high: Option<Text>,
        /// Its own electrical keys, over those of `[logic]`.
        keys: Box<LogicKeys>,
    },
}

impl PartKind {
    /// What the part is, with an article: "a resistor", "an inductor"...
    pub fn description(&self) -> &'static str {
        match self {
            PartKind::Resistor { .. } => "a resistor",
            PartKind::Capacitor { .. } => "a capacitor",
            PartKind::Inductor { .. } => "an inductor",
            PartKind::VoltageSource { .. } => "a voltage source",
            PartKind::CurrentSource { .. } => "a current source",
            PartKind::Generator(_) => "a function generator",
            PartKind::Switch { .. } => "a switch",
            PartKind::Diode { .. } => "a diode",
            PartKind::Bjt { .. } => "a bipolar transistor",
            PartKind::Mosfet { .. } => "a MOSFET",
            PartKind::Subcomponent { .. } => "a subcomponent",
            PartKind::Mcu { .. } => "a microcontroller",
            PartKind::Chip { .. } => "a chip",
            PartKind::Digital { kind, .. } => match kind {
                DigitalKind::Buf => "a buffer",
                DigitalKind::Inv => "an inverter",
                DigitalKind::And => "an AND gate",
                DigitalKind::Nand => "a NAND gate",
                DigitalKind::Or => "an OR gate",
                DigitalKind::Nor => "a NOR gate",
                DigitalKind::Xor => "an XOR gate",
                DigitalKind::Xnor => "an XNOR gate",
                DigitalKind::DFlop => "a D flip-flop",
                DigitalKind::SrFlop => "an SR flip-flop",
                DigitalKind::Tristate => "a tri-state buffer",
                DigitalKind::Expression(_) => "a logic expression",
            },
        }
    }

    /// Whether the part has a branch current that formulas can read with `I(name)`.
    pub fn has_branch_current(&self) -> bool {
        matches!(
            self,
            PartKind::VoltageSource { .. } | PartKind::Generator(_) | PartKind::Inductor { .. }
        )
    }
}

impl PartKind {
    /// A `[[generator]]`'s number keys that are given, each with its formula, by the
    /// names [`check_generator_value`] takes; none for any other part.
    pub fn generator_values(&self) -> Vec<(&'static str, &Text)> {
        let PartKind::Generator(g) = self else {
            return Vec::new();
        };
        let Generator {
            frequency,
            amplitude,
            offset,
            duty,
            symmetry,
            rise,
            ..
        } = g.as_ref();
        [
            ("frequency", Some(frequency)),
            ("amplitude", Some(amplitude)),
            ("offset", offset.as_ref()),
            ("duty", duty.as_ref()),
            ("symmetry", symmetry.as_ref()),
            ("rise", rise.as_ref()),
        ]
        .into_iter()
        .filter_map(|(key, text)| text.map(|t| (key, t)))
        .collect()
    }
}

/// The shapes a `[[generator]]` makes, as its `shape` names them.
pub const GENERATOR_SHAPES: [&str; 3] = ["sine", "square", "triangle"];

/// Checks the value of a `[[generator]]`'s number key (`frequency`, `amplitude`,
/// `offset`, `duty`, `symmetry` or `rise`): `Err` says what it must be, such as
/// "must be above 0 (hertz)". Any other key is not checked.
pub fn check_generator_value(key: &str, value: f64) -> Result<(), String> {
    let (ok, rule) = match key {
        "frequency" => (value > 0.0, "must be above 0 (hertz)"),
        "amplitude" => (value >= 0.0, "must not be below 0 (volts peak to peak)"),
        "offset" => (true, "must be a number (volts)"),
        "duty" => (
            value > 0.0 && value < 1.0,
            "must be above 0 and below 1 (a fraction of the period)",
        ),
        "symmetry" => (
            (0.0..=1.0).contains(&value),
            "must be from 0 to 1 (a fraction of the period)",
        ),
        "rise" => (value >= 0.0, "must not be below 0 (seconds)"),
        _ => return Ok(()),
    };
    if ok && value.is_finite() {
        Ok(())
    } else {
        Err(rule.to_string())
    }
}
