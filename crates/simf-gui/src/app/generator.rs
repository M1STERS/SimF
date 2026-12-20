//! Signal generators on the sheet: what each is set to, as its part's parameters say
//! (or, during Play, as its panel has set it since), and what its panel's keys do.
//!
//! A generator is a component whose `[instrument]` is a generator: its `source` is a
//! `[[generator]]` part and its `output` the live parameter OUTPUT flips. Everything that
//! changes the circuit is a parameter of the part, so the netlist, the CLI and the file
//! agree; what is not saved (the value the knob sets, its lit digit, an unfinished
//! entry) is its [`GeneratorUi`].
//!
//! - **No run going on:** a key that changes a value edits the part. Changes of the
//!   same value one after the other are one undo step
//!   ([`Document::change_merging`](simf_schematic::Document::change_merging)).
//! - **During Play** the schematic is locked, but the generator works: each change is
//!   sent to the run ([`LiveJob::retune`](crate::run::LiveJob::retune)), OUTPUT works
//!   the live parameter, and when the run ends the values it was left at are written to
//!   the part as one undo step.

use std::collections::BTreeMap;

use simf_components::{ComponentDef, InstrumentKind, SymbolPoint};
use simf_core::waveform::{FunctionSettings, Shape};
use simf_schematic::{Catalog, ItemId, Part, PartKind};

use super::SimfApp;
use super::live_mode::{LiveRun, value_of};
use crate::run::generator::{Entry, Field, Settings, Unit, Value};

/// A generator's `[instrument]`: the names it declares, and where its display is on its
/// symbol.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct GeneratorDef {
    /// The `[[generator]]` part the panel drives (`out`).
    pub(super) source: String,
    /// The live parameter OUTPUT flips (`output`).
    pub(super) output: String,
    pub(super) display: [SymbolPoint; 2],
}

/// The generator's instrument, if `part` is a signal generator, and its component.
pub(super) fn generator_of(
    part: &Part,
    catalog: &Catalog,
) -> Option<(GeneratorDef, std::sync::Arc<ComponentDef>)> {
    let PartKind::Component(name) = &part.kind else {
        return None;
    };
    let component = catalog.component(name).ok()?;
    let instrument = component.instrument.clone()?;
    match instrument.kind {
        InstrumentKind::Generator { source, output } => Some((
            GeneratorDef {
                source,
                output,
                display: instrument.display,
            },
            component,
        )),
        _ => None,
    }
}

/// The parameter of each value.
const SHAPE: &str = "shape";
const RISE: &str = "rise";

/// The shape named `text` (in any case).
fn shape_named(text: &str) -> Option<Shape> {
    [Shape::Sine, Shape::Square, Shape::Triangle]
        .into_iter()
        .find(|s| s.name().eq_ignore_ascii_case(text.trim()))
}

/// What generator `part` (of `component`) is set to, its OUTPUT, and what of its
/// parameters could not be read (each then has its default, as the panel shows it).
pub(super) fn settings_of(
    part: &Part,
    component: &ComponentDef,
    output: &str,
) -> (Settings, bool, Vec<String>) {
    let read = read_part(part, component, output);
    let settings = Settings::new(read.shape, read.values, read.rise);
    (settings, read.on, read.problems)
}

/// A generator part's values as its parameters write them, not rounded to the panel's
/// digits.
struct PartValues {
    shape: Shape,
    /// Frequency, amplitude, offset, duty and symmetry, in [`Field::ALL`]'s order.
    values: [f64; 5],
    rise: f64,
    on: bool,
    problems: Vec<String>,
}

impl PartValues {
    /// What the run makes of them: duty and symmetry as fractions.
    fn function(&self) -> FunctionSettings {
        FunctionSettings {
            shape: self.shape,
            frequency: self.values[0],
            amplitude: self.values[1],
            offset: self.values[2],
            duty: self.values[3] / 100.0,
            symmetry: self.values[4] / 100.0,
            rise: self.rise,
        }
    }
}

fn read_part(part: &Part, component: &ComponentDef, output: &str) -> PartValues {
    let mut problems = Vec::new();
    let default = |name: &str| {
        component
            .parameter(name)
            .and_then(|p| p.default.as_ref())
            .map(|d| d.text.clone())
    };
    let written = |name: &str| {
        part.parameters
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    let mut number = |name: &str, fallback: f64| {
        let own = written(name);
        let value = value_of(&part.parameters, name, default(name).as_deref());
        if let Some(text) = own.filter(|t| simf_netlist::parse_value(t).is_none()) {
            problems.push(format!(
                "{name} is `{text}`, not a value: the panel shows its default"
            ));
        }
        value.unwrap_or(fallback)
    };
    let values = [
        number(Field::Frequency.parameter(), 1e3),
        number(Field::Amplitude.parameter(), 1.0),
        number(Field::Offset.parameter(), 0.0),
        number(Field::Duty.parameter(), 50.0),
        number(Field::Symmetry.parameter(), 50.0),
    ];
    let rise = number(RISE, 0.0);
    let on = number(output, 1.0) != 0.0;
    let shape = match written(SHAPE).or_else(|| default(SHAPE)) {
        None => Shape::Sine,
        Some(text) => shape_named(&text).unwrap_or_else(|| {
            problems.push(format!(
                "shape is `{text}`, not sine, square or triangle: the panel shows a sine"
            ));
            Shape::Sine
        }),
    };
    PartValues {
        shape,
        values,
        rise,
        on,
        problems,
    }
}

/// `function` with the one value `parameter` (`frequency`, `shape` …) as `settings`
/// has it: the others stay as the run has them, not rounded to the panel's digits.
fn with_changed(
    function: &FunctionSettings,
    settings: &Settings,
    parameter: &str,
) -> FunctionSettings {
    let new = settings.function();
    let mut f = function.clone();
    match Field::ALL
        .iter()
        .find(|field| field.parameter() == parameter)
    {
        Some(Field::Frequency) => f.frequency = new.frequency,
        Some(Field::Amplitude) => f.amplitude = new.amplitude,
        Some(Field::Offset) => f.offset = new.offset,
        Some(Field::Duty) => f.duty = new.duty,
        Some(Field::Symmetry) => f.symmetry = new.symmetry,
        None if parameter == SHAPE => f.shape = new.shape,
        None => {}
    }
    f
}

/// The parameters `settings` and `on` write, by name: every value the panel sets.
fn parameter_texts(settings: &Settings, output: &str, on: bool) -> Vec<(String, String)> {
    let mut texts: Vec<(String, String)> = Field::ALL
        .iter()
        .map(|&f| (f.parameter().to_string(), settings.get(f).parameter_text()))
        .collect();
    texts.push((SHAPE.into(), settings.shape.name().into()));
    texts.push((output.to_string(), if on { "1" } else { "0" }.into()));
    texts
}

/// Sets `part`'s parameters `texts` (each replacing the one of its name in any case).
fn write(part: &mut Part, texts: &[(String, String)]) {
    for (name, text) in texts {
        part.parameters.retain(|k, _| !k.eq_ignore_ascii_case(name));
        part.parameters.insert(name.clone(), text.clone());
    }
}

/// What a key of a generator's panel (or the computer's keyboard on it) does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GeneratorKey {
    /// A waveform key.
    Shape(Shape),
    /// A soft key: the value the knob and keypad set.
    Field(Field),
    /// The knob turned by this many detents (negative: down).
    Turn(i64),
    /// ◀: the next digit up.
    Left,
    /// ▶: the next digit down.
    Right,
    /// A digit, `.`, or `-` (±) on the keypad.
    Press(char),
    /// ⌫.
    Back,
    /// A unit key: ends the entry in that unit.
    Unit(Unit),
    /// Enter: ends the entry in the value's base unit.
    Enter,
    /// Esc: drops the entry.
    Escape,
    /// OUTPUT.
    Output,
}

/// A note the display shows for a moment (`max 10 MHz`).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Note {
    pub(super) text: String,
    /// The window's time it was first drawn at.
    pub(super) shown: Option<f64>,
}

/// A generator's panel state that is not saved.
#[derive(Debug, Default)]
pub(super) struct GeneratorUi {
    /// The value the knob and keypad set (Freq until a soft key is pressed).
    field: Option<Field>,
    /// The lit digit of each value, once moved or turned.
    digits: BTreeMap<usize, i32>,
    /// What is being typed.
    pub(super) entry: Entry,
    pub(super) note: Option<Note>,
    /// Whether its panel has the computer's keys (it was clicked last).
    pub(super) keyboard: bool,
    /// Whether its panel was drawn since the keys were last read: a panel not drawn
    /// loses them.
    pub(super) drawn: bool,
    /// Whether its panel is in a window of its own.
    pub(super) popped: bool,
}

impl GeneratorUi {
    /// The value the knob and keypad set with `shape` (Freq when the one chosen is not
    /// the shape's).
    pub(super) fn field(&self, shape: Shape) -> Field {
        self.field
            .filter(|f| f.fits(shape))
            .unwrap_or(Field::Frequency)
    }

    /// The lit digit of `value`: where it was left, else its leading digit.
    pub(super) fn digit(&self, value: Value) -> i32 {
        let field = value.field;
        self.digits
            .get(&(field as usize))
            .copied()
            .unwrap_or_else(|| field.first_digit(value))
    }

    fn set_digit(&mut self, field: Field, digit: i32) {
        self.digits.insert(field as usize, digit);
    }
}

/// A generator during a live run: what its panel has set, and what the part said when
/// the run started.
#[derive(Debug)]
pub(super) struct LiveGenerator {
    pub(super) part: ItemId,
    /// The part's name, as the window shows it (`Gen1`).
    name: String,
    /// The run's name of its source (`XGen1:out`: the part's netlist name).
    source: String,
    /// Its OUTPUT control's request (`XGen1.output`).
    output: String,
    pub(super) settings: Settings,
    start: Settings,
    started_on: bool,
    /// What the run's source is set to now: the part's own values, not rounded to the
    /// panel's digits, with each value the panel changed.
    function: FunctionSettings,
    /// Whether a value of the part is a formula (or cannot be read): the panel does not
    /// know what the run made of it, so it changes no value during the run.
    formula: bool,
}

/// The generators of the schematic a live run runs.
pub(super) fn live_generators(
    schematic: &simf_schematic::Schematic,
    catalog: &Catalog,
) -> Vec<LiveGenerator> {
    schematic
        .parts
        .iter()
        .filter_map(|part| {
            let (def, component) = generator_of(part, catalog)?;
            let read = read_part(part, &component, &def.output);
            let settings = Settings::new(read.shape, read.values, read.rise);
            Some(LiveGenerator {
                part: part.id,
                name: part.name.clone(),
                source: format!("{}:{}", part.netlist_name(), def.source),
                output: format!("{}.{}", part.netlist_name(), def.output),
                start: settings.clone(),
                settings,
                started_on: read.on,
                function: read.function(),
                formula: !read.problems.is_empty(),
            })
        })
        .collect()
}

impl LiveRun {
    /// Whether generator `g`'s OUTPUT is on now.
    fn output_on(&self, g: &LiveGenerator) -> Option<bool> {
        self.controls
            .iter()
            .find(|(r, _)| r.eq_ignore_ascii_case(&g.output))
            .map(|(_, c)| c.value != 0.0)
    }
}

/// What a generator's face and panel show: its settings and OUTPUT, and what of its
/// parameters could not be read.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratorView {
    pub settings: Settings,
    pub on: bool,
    pub problems: Vec<String>,
}

impl SimfApp {
    /// Whether the schematic has a signal generator: its panel is in the Instruments
    /// tab.
    pub(super) fn has_generator(&self) -> bool {
        self.document
            .schematic()
            .parts
            .iter()
            .any(|p| generator_of(p, &self.catalog).is_some())
    }

    /// Whether part `id` is a signal generator.
    pub(super) fn is_generator(&self, id: ItemId) -> bool {
        self.document
            .schematic()
            .part(id)
            .and_then(|p| generator_of(p, &self.catalog))
            .is_some()
    }

    /// What generator `id` is set to now: during a live run, as its panel has set it.
    pub(super) fn generator_view_of(&self, id: ItemId) -> Option<GeneratorView> {
        let part = self.document.schematic().part(id)?;
        let (def, component) = generator_of(part, &self.catalog)?;
        let (settings, on, problems) = settings_of(part, &component, &def.output);
        if let Some(live) = &self.live
            && let Some(g) = live.generators.iter().find(|g| g.part == id)
        {
            return Some(GeneratorView {
                settings: g.settings.clone(),
                on: live.output_on(g).unwrap_or(on),
                problems,
            });
        }
        Some(GeneratorView {
            settings,
            on,
            problems,
        })
    }

    /// The value generator `id`'s knob and keypad set, its lit digit, and what is being
    /// typed.
    pub(super) fn generator_cursor_of(&self, id: ItemId) -> Option<(Field, i32, String)> {
        let view = self.generator_view_of(id)?;
        let ui = self.generators.get(&id);
        let field = ui.map_or(Field::Frequency, |u| u.field(view.settings.shape));
        let value = view.settings.get(field);
        let digit = ui.map_or_else(|| field.first_digit(value), |u| u.digit(value));
        let entry = ui.map(|u| u.entry.text().to_string()).unwrap_or_default();
        Some((field, digit, entry))
    }

    /// The note generator `id`'s display shows now, if one (`max 10 MHz`).
    pub(super) fn generator_note_of(&self, id: ItemId) -> Option<&str> {
        self.generators
            .get(&id)?
            .note
            .as_ref()
            .map(|n| n.text.as_str())
    }

    /// Works generator `id`'s panel as `key` does: edits the part, or during a live run
    /// sets the run's generator.
    pub(super) fn press_generator_key(&mut self, id: ItemId, key: GeneratorKey) {
        let Some(view) = self.generator_view_of(id) else {
            return;
        };
        let mut settings = view.settings.clone();
        let mut on = view.on;
        let ui = self.generators.entry(id).or_default();
        let field = ui.field(settings.shape);
        let value = settings.get(field);
        // Which value changed: its parameter, for the undo step.
        let mut changed: Option<&'static str> = None;
        let mut note = None;
        match key {
            GeneratorKey::Shape(shape) => {
                ui.entry = Entry::default();
                if shape != settings.shape {
                    settings.shape = shape;
                    changed = Some(SHAPE);
                }
            }
            GeneratorKey::Field(f) => {
                if f.fits(settings.shape) {
                    ui.entry = Entry::default();
                    ui.field = Some(f);
                }
            }
            GeneratorKey::Turn(detents) => {
                ui.entry = Entry::default();
                let (new, said) = value.step(ui.digit(value), detents);
                note = said;
                if new != value {
                    settings.set(new);
                    changed = Some(field.parameter());
                }
            }
            GeneratorKey::Left => {
                let digit = field.left(ui.digit(value));
                ui.set_digit(field, digit);
            }
            GeneratorKey::Right => {
                let digit = field.right(ui.digit(value));
                ui.set_digit(field, digit);
            }
            GeneratorKey::Press(c) => ui.entry.press(c),
            GeneratorKey::Back => ui.entry.back(),
            GeneratorKey::Escape => ui.entry = Entry::default(),
            GeneratorKey::Unit(_) | GeneratorKey::Enter => {
                let unit = match key {
                    GeneratorKey::Unit(u) => Some(u),
                    _ => None,
                };
                if let Some((new, said)) = ui.entry.finish(field, unit) {
                    ui.entry = Entry::default();
                    note = said;
                    if new != value {
                        settings.set(new);
                        changed = Some(field.parameter());
                    }
                }
            }
            GeneratorKey::Output => {
                on = !on;
                changed = Some("output");
            }
        }
        if let Some(text) = note {
            ui.note = Some(Note { text, shown: None });
        }
        let Some(parameter) = changed else {
            return;
        };
        if let Some(live) = &mut self.live
            && let Some(k) = live.generators.iter().position(|g| g.part == id)
        {
            let g = &mut live.generators[k];
            if key == GeneratorKey::Output {
                let request = g.output.clone();
                if let Some(index) = live
                    .controls
                    .iter()
                    .position(|(r, _)| r.eq_ignore_ascii_case(&request))
                {
                    self.set_control(index, if on { 1.0 } else { 0.0 });
                }
                return;
            }
            if g.formula {
                let text = "A value is a formula: during the run the panel turns only OUTPUT";
                if let Some(ui) = self.generators.get_mut(&id) {
                    ui.note = Some(Note {
                        text: text.into(),
                        shown: None,
                    });
                }
                return;
            }
            g.settings = settings.clone();
            g.function = with_changed(&g.function, &settings, parameter);
            if let Err(e) = live.job.retune(&g.source, &g.function) {
                self.status = Some(e);
            }
            return;
        }
        if self.live.is_some() || self.running.is_some() {
            // The schematic is locked while it runs.
            return;
        }
        let Some(part) = self.document.schematic().part(id) else {
            return;
        };
        let Some((def, _)) = generator_of(part, &self.catalog) else {
            return;
        };
        let parameter = if parameter == "output" {
            def.output.as_str()
        } else {
            parameter
        };
        let text = parameter_texts(&settings, &def.output, on)
            .into_iter()
            .find(|(name, _)| name == parameter)
            .expect("each value has its text");
        let label = format!("{}: {parameter}", part.name);
        let merge = format!("generator {id:?} {parameter}");
        self.document.change_merging(label, &merge, |s| {
            if let Some(p) = s.part_mut(id) {
                write(p, &[text]);
            }
        });
    }

    /// The id of the signal generator named `name`.
    fn generator_named(&self, name: &str) -> Result<ItemId, String> {
        self.document
            .schematic()
            .part_named(name)
            .filter(|p| generator_of(p, &self.catalog).is_some())
            .map(|p| p.id)
            .ok_or_else(|| format!("no signal generator `{name}`"))
    }

    /// What the signal generator named `name` is set to now, as its face and panel show
    /// it: during a live run, as its panel has set it.
    pub fn generator_view(&self, name: &str) -> Option<GeneratorView> {
        self.generator_view_of(self.generator_named(name).ok()?)
    }

    /// The value the knob and keypad of the generator named `name` set, its lit digit
    /// (a power of ten), and what is being typed.
    pub fn generator_cursor(&self, name: &str) -> Option<(Field, i32, String)> {
        self.generator_cursor_of(self.generator_named(name).ok()?)
    }

    /// The note the display of the generator named `name` shows now (`max 10 MHz`).
    pub fn generator_note(&self, name: &str) -> Option<&str> {
        self.generator_note_of(self.generator_named(name).ok()?)
    }

    /// Presses a key of the generator named `name`'s panel, as a click on it does (for
    /// scripts and tests).
    pub fn press_generator(&mut self, name: &str, key: GeneratorKey) -> Result<(), String> {
        let id = self.generator_named(name)?;
        self.press_generator_key(id, key);
        Ok(())
    }

    /// Writes the values `live`'s generators were left at to their parts, as one undo
    /// step: what a bench generator shows when the run stops is what it is set to.
    /// Whether it wrote any.
    pub(super) fn keep_generator_values(&mut self, live: &LiveRun) -> bool {
        let mut writes: Vec<(ItemId, Vec<(String, String)>)> = Vec::new();
        let mut names = Vec::new();
        for g in &live.generators {
            let on = live.output_on(g).unwrap_or(g.started_on);
            if g.settings == g.start && on == g.started_on {
                continue;
            }
            let Some(part) = self.document.schematic().part(g.part) else {
                continue;
            };
            let Some((def, _)) = generator_of(part, &self.catalog) else {
                continue;
            };
            // Only what the run changed: a value written as a formula stays one.
            let before = parameter_texts(&g.start, &def.output, g.started_on);
            let texts: Vec<(String, String)> = parameter_texts(&g.settings, &def.output, on)
                .into_iter()
                .zip(before)
                .filter(|(now, then)| now != then)
                .map(|(now, _)| now)
                .collect();
            names.push(g.name.clone());
            writes.push((g.part, texts));
        }
        if writes.is_empty() {
            return false;
        }
        let label = match names.as_slice() {
            [one] => format!("Signal generator {one}: values from the run"),
            _ => "Signal generators: values from the run".into(),
        };
        self.document.change(label, |s| {
            for (id, texts) in &writes {
                if let Some(p) = s.part_mut(*id) {
                    write(p, texts);
                }
            }
        })
    }

    /// The fastest sine the schematic's generators make, in hertz, if they make one:
    /// what Run for… warns of.
    pub(super) fn fastest_sine(&self) -> Option<f64> {
        self.document
            .schematic()
            .parts
            .iter()
            .filter_map(|part| {
                let (def, component) = generator_of(part, &self.catalog)?;
                let (settings, _, _) = settings_of(part, &component, &def.output);
                let f = settings.function();
                (f.shape == Shape::Sine).then_some(f.frequency)
            })
            .reduce(f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_are_read_in_any_case() {
        assert_eq!(shape_named("Square"), Some(Shape::Square));
        assert_eq!(shape_named(" triangle "), Some(Shape::Triangle));
        assert_eq!(shape_named("saw"), None);
    }

    #[test]
    fn a_parameter_is_replaced_whatever_its_case() {
        let mut part = Part::new(
            "X1",
            PartKind::Component("signal_generator".into()),
            simf_schematic::Point::new(0, 0),
        );
        part.parameters.insert("Frequency".into(), "1k".into());
        write(&mut part, &[("frequency".into(), "2000".into())]);
        assert_eq!(part.parameters.len(), 1);
        assert_eq!(part.parameters["frequency"], "2000");
    }
}
