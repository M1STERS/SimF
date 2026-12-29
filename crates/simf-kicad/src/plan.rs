//! What each symbol of a KiCad schematic becomes in SimF, and what must be asked.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use simf_schematic::{Catalog, Element, PartKind};

use crate::nets::{Design, Nets};
use crate::table;
use crate::value::{self, parameters, supply_volts, value_in};
use crate::{Choice, Choices, Questions, Supply, Unknown, UnknownPin};

/// A part to draw.
#[derive(Debug, Clone)]
pub(crate) struct Planned {
    pub name: String,
    pub kind: PartKind,
    pub value: String,
    pub parameters: Vec<(String, String)>,
    /// KiCad's pin (in [`Nets::pins`]) and SimF's name for it.
    pub pins: Vec<(usize, String)>,
}

/// A voltage source for a supply symbol.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub name: String,
    pub net: usize,
    pub volts: f64,
}

#[derive(Debug, Default)]
pub(crate) struct Plan {
    pub parts: Vec<Planned>,
    pub sources: Vec<Source>,
    /// The net that is SimF's node 0.
    pub ground: Option<usize>,
    pub directives: Vec<String>,
    pub command: String,
    pub notes: Vec<String>,
    pub left_out: Vec<String>,
}

/// A part of the design: a symbol, or the several units of one chip.
struct Whole {
    /// All different: see [`crate::Unknown::references`].
    reference: String,
    /// The units of the chip that are drawn.
    units: HashSet<i64>,
    /// The instances and the symbols in them.
    members: Vec<(usize, usize)>,
    /// Its pins, in [`Nets::pins`].
    pins: Vec<usize>,
}

enum Becomes {
    Nothing,
    LeftOut(String),
    Parts(Vec<Planned>),
    Unknown(String),
}

/// A name that a netlist can hold: letters, digits and `_`. That of a part without a number of
/// its own (`R?1`, `R1#2`) ends with `_`: the drawing gives it a free one.
fn plain(name: &str) -> String {
    if let Some(at) = name.find(['?', '#']) {
        return format!("{}_", plain(&name[..at]));
    }
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if name.is_empty() { "X".into() } else { name }
}

/// The parts, and what must be said of their references.
fn wholes(design: &Design, nets: &Nets) -> (Vec<Whole>, Vec<String>) {
    let mut pins: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (k, pin) in nets.pins.iter().enumerate() {
        pins.entry((pin.instance, pin.symbol)).or_default().push(k);
    }
    let mut found: Vec<Whole> = Vec::new();
    let mut notes = Vec::new();
    // The parts of each reference.
    let mut by_name: HashMap<(String, String), Vec<usize>> = HashMap::new();
    let mut taken: HashSet<String> = HashSet::new();
    // The numbers tried for each reference.
    let mut tried: HashMap<String, usize> = HashMap::new();
    for i in 0..design.instances.len() {
        for (s, symbol) in design.sheet(i).symbols.iter().enumerate() {
            let (reference, unit) = design.reference(i, s);
            let own = pins.remove(&(i, s)).unwrap_or_default();
            // One without a number yet is not the same part as another.
            let unnumbered = reference.ends_with('?');
            let key = (reference.to_string(), symbol.id.clone());
            let same = by_name.entry(key).or_default();
            if !unnumbered && let Some(&k) = same.iter().find(|&&k| !found[k].units.contains(&unit))
            {
                found[k].units.insert(unit);
                found[k].members.push((i, s));
                found[k].pins.extend(own);
                continue;
            }
            same.push(found.len());
            // (Those of supply symbols are nobody's business.)
            let different = if reference.starts_with('#') {
                reference.to_string()
            } else {
                let last = tried.entry(reference.to_string()).or_default();
                loop {
                    *last += 1;
                    let more = match (unnumbered, *last) {
                        (true, n) => format!("{reference}{n}"),
                        (false, 1) => reference.to_string(),
                        (false, n) => format!("{reference}#{n}"),
                    };
                    if !taken.contains(&more) {
                        break more;
                    }
                }
            };
            if !unnumbered && different != reference {
                notes.push(format!(
                    "two parts are called {reference}: one has another name here"
                ));
            }
            taken.insert(different.clone());
            found.push(Whole {
                reference: different,
                units: HashSet::from([unit]),
                members: vec![(i, s)],
                pins: own,
            });
        }
    }
    (found, notes)
}

/// The lines of a SPICE text: without comments, and with the lines that begin with `+` joined to
/// those they continue.
fn spice_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split(';').next().unwrap_or("");
        let line = line.split_once(" $").map_or(line, |(before, _)| before);
        let line = line.trim();
        match (line.strip_prefix('+'), lines.last_mut()) {
            _ if line.is_empty() || line.starts_with('*') => {}
            (Some(more), Some(last)) => {
                last.push(' ');
                last.push_str(more.trim());
            }
            _ => lines.push(line.to_string()),
        }
    }
    lines
}

/// The text of a source that stands in its value, as before KiCad had fields for it:
/// `SINE(0 1 1k)`, `12V`.
fn written_source(shown: &str) -> Option<String> {
    let letters = shown.chars().take_while(char::is_ascii_alphabetic);
    let word = letters.collect::<String>().to_ascii_uppercase();
    if ["SIN", "SINE", "PULSE", "EXP", "PWL", "DC"].contains(&word.as_str())
        && word.len() < shown.len()
    {
        let word = if word == "SINE" { "SIN" } else { &word };
        return Some(format!(
            "{word}{}",
            &shown[shown.find(|c: char| !c.is_ascii_alphabetic())?..]
        ));
    }
    // `AC 230V` is no constant voltage, and does not say its frequency.
    let mut words = shown.split_whitespace();
    if words.any(|w| w.eq_ignore_ascii_case("AC")) {
        return None;
    }
    value_in(shown, value::ANY)
}

/// Whether a line couples inductors: `K1 L1 L2 0.99`.
fn is_coupling(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    let [name, inductors @ .., factor] = &words[..] else {
        return false;
    };
    name.starts_with(['K', 'k'])
        && inductors.len() >= 2
        && inductors.iter().all(|l| l.starts_with(['L', 'l']))
        && factor.parse::<f64>().is_ok()
}

/// The text of a SPICE source from `Sim.Type` and `Sim.Params`.
///
/// Source: KiCad's documentation, "Simulator", the parameters of its V and I sources, which
/// are ngspice's.
fn source(kind: &str, given: &[(String, String)], shown: &str) -> Option<String> {
    let get = |name: &str| {
        given
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| value::value(v, value::ANY).unwrap_or_else(|| v.clone()))
    };
    let or0 = |name: &str| get(name).unwrap_or_else(|| "0".into());
    // Trailing parameters may be missing, but not one before another that is given.
    let list = |names: &[&str]| -> String {
        let last = names.iter().rposition(|n| get(n).is_some());
        names[..last.map_or(0, |k| k + 1)]
            .iter()
            .map(|n| or0(n))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let dc = get("dc").or_else(|| written_source(shown));
    let ac = get("ac").map_or(String::new(), |mag| {
        let phase = get("ph").map_or(String::new(), |p| format!(" {p}"));
        format!(" AC {mag}{phase}")
    });
    Some(match kind.to_ascii_uppercase().as_str() {
        "" | "DC" => match (dc, ac.is_empty()) {
            (Some(dc), true) => dc,
            (None, false) => format!("DC 0{ac}"),
            (Some(dc), false) => format!("DC {dc}{ac}"),
            (None, true) => return None,
        },
        "SIN" => format!(
            "SIN({}){ac}",
            list(&["dc", "ampl", "f", "td", "theta", "phase"])
        ),
        "PULSE" => format!(
            "PULSE({}){ac}",
            list(&["y1", "y2", "td", "tr", "tf", "tw", "per", "np"])
        ),
        "EXP" => format!(
            "EXP({}){ac}",
            list(&["y1", "y2", "td1", "tau1", "td2", "tau2"])
        ),
        "PWL" => {
            let (_, points) = given.iter().find(|(n, _)| n == "pwl")?;
            let points: Vec<String> = points
                .split_whitespace()
                .map(|w| value::value(w, value::ANY).unwrap_or_else(|| w.to_string()))
                .collect();
            format!("PWL({}){ac}", points.join(" "))
        }
        _ => return None,
    })
}

/// What a model file says a name is.
enum Model {
    /// `.model`, with its type in lower case, and the whole line.
    Card(String, String),
    Subcircuit,
}

fn model_in(path: &Path, name: &str) -> Option<Model> {
    if std::fs::metadata(path).ok()?.len() > 20 * 1024 * 1024 {
        return None;
    }
    let text = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&text);
    spice_lines(&text).into_iter().find_map(|line| {
        let mut words = line.split(|c: char| c.is_whitespace() || c == '(');
        let card = words.next()?.to_ascii_lowercase();
        let mut words = words.filter(|w| !w.is_empty());
        if !words.next()?.eq_ignore_ascii_case(name) {
            return None;
        }
        match card.as_str() {
            ".model" => {
                let kind = words.next()?.to_ascii_lowercase();
                Some(Model::Card(kind, line))
            }
            ".subckt" => Some(Model::Subcircuit),
            _ => None,
        }
    })
}

struct Planner<'a> {
    design: &'a Design,
    nets: &'a Nets,
    catalog: &'a Catalog,
    choices: &'a Choices,
    /// How many symbols each net joins.
    symbols: Vec<usize>,
    plan: Plan,
}

/// Plans the whole design, or says what must be answered first.
pub(crate) fn plan(
    design: &Design,
    nets: &Nets,
    catalog: &Catalog,
    choices: &Choices,
) -> (Plan, Questions) {
    let mut planner = Planner {
        design,
        nets,
        catalog,
        choices,
        symbols: nets.symbols(),
        plan: Plan::default(),
    };
    let mut questions = Questions::default();
    let (parts, notes) = wholes(design, nets);
    planner.plan.notes = notes;
    for whole in parts {
        let becomes = match planner.decide(&whole) {
            Becomes::Parts(parts) => match planner.torn(&parts) {
                Some(why) => Becomes::Unknown(why),
                None => Becomes::Parts(parts),
            },
            other => other,
        };
        let (i, s) = whole.members[0];
        let symbol = &design.sheet(i).symbols[s];
        let shown = match symbol.field("Value") {
            "" => symbol.id.clone(),
            v if v.contains("${") => symbol.id.clone(),
            v => v.to_string(),
        };
        match becomes {
            Becomes::Nothing => {}
            Becomes::LeftOut(why) => planner
                .plan
                .left_out
                .push(format!("{} ({shown}): {why}", whole.reference)),
            Becomes::Parts(parts) => planner.plan.parts.extend(parts),
            Becomes::Unknown(hint) => {
                let pins = planner.unknown_pins(&whole);
                let same = questions
                    .unknown
                    .iter_mut()
                    .find(|u| u.symbol == symbol.id && u.value == shown && u.hint == hint);
                match same {
                    Some(u) => {
                        u.references.push(whole.reference.clone());
                        for pin in pins {
                            match u.pins.iter_mut().find(|p| p.number == pin.number) {
                                Some(p) => p.connected |= pin.connected,
                                None => u.pins.push(pin),
                            }
                        }
                    }
                    None => questions.unknown.push(Unknown {
                        references: vec![whole.reference.clone()],
                        symbol: symbol.id.clone(),
                        value: shown,
                        pins,
                        hint,
                    }),
                }
            }
        }
    }
    planner.commands();
    questions.supplies = planner.supplies();
    (planner.plan, questions)
}

impl Planner<'_> {
    /// Whether anything else is on a pin's net.
    fn wired(&self, pin: usize) -> bool {
        let net = self.nets.pins[pin].net;
        self.symbols[net] > 1
    }

    /// Why the pins of `parts` cannot be SimF's: two of KiCad's on different nets are one there.
    fn torn(&self, parts: &[Planned]) -> Option<String> {
        for part in parts {
            let mut seen: HashMap<&str, usize> = HashMap::new();
            for (k, own) in part.pins.iter().filter(|(k, _)| self.wired(*k)) {
                let pin = &self.nets.pins[*k];
                let first = *seen.entry(own).or_insert(*k);
                if self.nets.pins[first].net != pin.net {
                    return Some(format!(
                        "its pins {} and {} are on different nets, and are one pin (`{own}`) in \
                         SimF's part",
                        self.nets.pins[first].number, pin.number
                    ));
                }
            }
        }
        None
    }

    fn unknown_pins(&self, whole: &Whole) -> Vec<UnknownPin> {
        let entry = self.fitting(whole);
        let own = entry
            .as_ref()
            .map_or(Vec::new(), |e| self.own_pins(&e.component));
        let mut pins: Vec<UnknownPin> = Vec::new();
        for &k in &whole.pins {
            let pin = &self.nets.pins[k];
            match pins.iter_mut().find(|p| p.number == pin.number) {
                Some(p) => p.connected |= self.wired(k),
                None => pins.push(UnknownPin {
                    number: pin.number.clone(),
                    name: pin.name.clone(),
                    connected: self.wired(k),
                    known: entry.as_ref().and_then(|e| {
                        let to = table::pin_of(e, &own, (&pin.number, &pin.name))?;
                        Some((e.component.clone(), to))
                    }),
                }),
            }
        }
        pins
    }

    /// SimF's component for a symbol, if it has one of its own.
    fn entry(&self, whole: &Whole) -> Option<table::Entry> {
        let (i, s) = whole.members[0];
        let symbol = &self.design.sheet(i).symbols[s];
        let pins: Vec<table::Pin> = whole
            .pins
            .iter()
            .map(|&k| {
                let p = &self.nets.pins[k];
                (p.number.as_str(), p.name.as_str())
            })
            .collect();
        table::component(&symbol.id, symbol.field("Value"), &pins)
            .filter(|e| self.catalog.component(&e.component).is_ok())
    }

    /// The same, without those whose package is another: not one of its numbers can be trusted.
    fn fitting(&self, whole: &Whole) -> Option<table::Entry> {
        self.entry(whole).filter(|e| {
            let own = self.own_pins(&e.component);
            e.pins != table::Match::Package
                || whole.pins.iter().all(|&k| {
                    let pin = &self.nets.pins[k];
                    table::pin_of(e, &own, (&pin.number, &pin.name)).is_some()
                })
        })
    }

    fn note(&mut self, text: String) {
        self.plan.notes.push(text);
    }

    fn decide(&mut self, whole: &Whole) -> Becomes {
        let (i, s) = whole.members[0];
        let design = self.design;
        let sheet = design.sheet(i);
        let symbol = &sheet.symbols[s];
        let r = whole.reference.as_str();
        if sheet.library.get(&symbol.key).is_some_and(|l| l.power) || r.starts_with('#') {
            return Becomes::Nothing;
        }
        let choice = self.choices.parts.get(r);
        if matches!(choice, Some(Choice::LeaveOut)) {
            return Becomes::LeftOut("you left it out".into());
        }
        if !sheet.library.contains_key(&symbol.key) {
            return Becomes::Unknown(
                "the file does not have its symbol, so its pins are not known".into(),
            );
        }
        if let Some(Choice::Component { name, pins }) = choice {
            return self.chosen(whole, name, pins);
        }
        let (fitted, in_simulation) = design.counts(i);
        if !symbol.fitted || !fitted {
            return Becomes::LeftOut("KiCad says it is not fitted".into());
        }
        if !symbol.in_simulation || !in_simulation || symbol.field("Sim.Enable") == "0" {
            return Becomes::LeftOut("KiCad says it is not in the simulation".into());
        }
        if whole.pins.is_empty() {
            return Becomes::LeftOut("it has no pins".into());
        }
        if let Some(found) = self.simulated(whole) {
            return found;
        }
        if let Some(found) = self.element(whole) {
            return found;
        }
        if let Some(entry) = self.entry(whole) {
            return self.by_table(whole, &entry);
        }
        if table::is_connector(&symbol.id, r) {
            return Becomes::LeftOut("a connector or a mark on the board".into());
        }
        let hint = if symbol.id.contains("Crystal") || symbol.id.contains("Resonator") {
            "SimF's microcontrollers need no crystal: leave it out"
        } else {
            ""
        };
        Becomes::Unknown(hint.into())
    }

    /// SimF's own pins of a component, in its order.
    fn own_pins(&self, component: &str) -> Vec<String> {
        self.catalog
            .component(component)
            .map(|c| c.pins.clone())
            .unwrap_or_default()
    }

    /// The part the user picked for it.
    fn chosen(
        &mut self,
        whole: &Whole,
        name: &str,
        given: &BTreeMap<String, Option<String>>,
    ) -> Becomes {
        let r = &whole.reference;
        if let Err(e) = self.catalog.component(name) {
            return Becomes::Unknown(format!("`{name}` cannot be used: {e}"));
        }
        let own = self.own_pins(name);
        let entry = self.fitting(whole).filter(|e| e.component == name);
        let mut pins = Vec::new();
        let mut open = Vec::new();
        for &k in &whole.pins {
            let pin = &self.nets.pins[k];
            let to = match given.get(&pin.number) {
                Some(None) => continue,
                Some(Some(to)) => own.iter().find(|p| p.eq_ignore_ascii_case(to)).cloned(),
                None => match &entry {
                    Some(e) => table::pin_of(e, &own, (&pin.number, &pin.name)),
                    None => table::by_name(&[], &own, (&pin.number, &pin.name)),
                },
            };
            match to {
                Some(to) => pins.push((k, to)),
                None if self.wired(k) => open.push(format!(
                    "{} (`{}`)",
                    pin.number,
                    if table::nameless(&pin.number, &pin.name) {
                        "no name"
                    } else {
                        &pin.name
                    }
                )),
                None => {}
            }
        }
        open.dedup();
        if !open.is_empty() {
            return Becomes::Unknown(format!(
                "say which pins of `{name}` ({}) are its pins {}",
                own.join(", "),
                open.join(", ")
            ));
        }
        Becomes::Parts(vec![Planned {
            name: plain(r),
            kind: PartKind::Component(name.to_string()),
            value: String::new(),
            parameters: Vec::new(),
            pins,
        }])
    }

    fn by_table(&mut self, whole: &Whole, entry: &table::Entry) -> Becomes {
        let r = whole.reference.clone();
        let own = self.own_pins(&entry.component);
        let mut pins: Vec<(usize, String)> = Vec::new();
        let mut open: Vec<String> = Vec::new();
        for &k in &whole.pins {
            let pin = &self.nets.pins[k];
            let to = table::pin_of(entry, &own, (&pin.number, &pin.name));
            if to.is_none() && entry.pins == table::Match::Package {
                return Becomes::Unknown(format!(
                    "its pin {} (`{}`) is not that of the package SimF's `{}` has",
                    pin.number, pin.name, entry.component
                ));
            }
            match to {
                Some(to) => pins.push((k, to)),
                None if self.wired(k) => open.push(format!("{} (`{}`)", pin.number, pin.name)),
                None => {}
            }
        }
        // A chip's second ground is SimF's `gnd2`.
        for second in ["gnd2", "vcc2"] {
            let first = &second[..3];
            if own.iter().any(|p| p == second)
                && let Some(last) = pins.iter().rposition(|(_, p)| p == first)
                && pins.iter().filter(|(_, p)| p == first).count() > 1
            {
                pins[last].1 = second.into();
            }
        }
        let board = table::is_board(&entry.component);
        if !open.is_empty() {
            open.dedup();
            let open = open.join(", ");
            if !board {
                return Becomes::Unknown(format!(
                    "SimF's `{}` has no pin for its pin {open}: choose it and say what that is, \
                     or leave it unconnected",
                    entry.component
                ));
            }
            self.note(format!(
                "{r}: SimF's `{}` has no pin for its pin {open}, which stays unconnected",
                entry.component
            ));
        }
        if table::is_one_of_several(&entry.component) && !pins.iter().any(|(_, p)| p == "out") {
            return Becomes::Unknown("none of its pins is known to be an output".into());
        }
        let missing: Vec<&str> = own
            .iter()
            .map(String::as_str)
            .filter(|p| matches!(*p, "gnd" | "vcc" | "vdd" | "vss" | "vee" | "vs"))
            .filter(|p| !pins.iter().any(|(_, to)| to == p))
            .collect();
        if !board && !missing.is_empty() {
            self.note(format!(
                "{r}: KiCad's drawing does not have its supply pin `{}`: connect it before Play",
                missing.join("`, `")
            ));
        }
        if let Some(note) = &entry.note {
            self.note(format!("{r}: {note}"));
        }
        let (i, s) = whole.members[0];
        let shown = self.design.sheet(i).symbols[s].field("Value").to_string();
        let mut parameters: Vec<(String, String)> = entry
            .parameters
            .iter()
            .map(|(n, v)| (n.to_string(), v.clone()))
            .collect();
        if entry.component.starts_with("seven_segment") || entry.component == "led_bar_10" {
            let colour = self.colour(whole);
            parameters.push(("color".into(), colour.into()));
        }
        if entry.component == "ldr" && value_in(&shown, value::OHMS).is_some() {
            self.note(format!(
                "{r}: `{shown}` does not say in what light, so it keeps SimF's 14k at 10 lx: give it \
                 your part's `r10`"
            ));
        }
        let ohms = match entry.component.as_str() {
            "potentiometer" => Some("r"),
            "ntc" => Some("r25"),
            _ => None,
        };
        if let Some(name) = ohms {
            match value_in(&shown, value::OHMS) {
                Some(v) => parameters.push((name.into(), v)),
                None => self.note(format!(
                    "{r}: its resistance is not a number (`{shown}`), so it keeps SimF's 10k"
                )),
            }
        }
        let part = |name: String, pins: Vec<(usize, String)>| Planned {
            name,
            kind: PartKind::Component(entry.component.clone()),
            value: String::new(),
            parameters: parameters.clone(),
            pins,
        };
        // Two amplifiers in one package: SimF's part is one of them.
        if table::is_one_of_several(&entry.component) {
            let nets = self.nets;
            let unit = |k: usize| (nets.pins[k].instance, nets.pins[k].symbol);
            let amplifiers: Vec<(usize, usize)> = pins
                .iter()
                .filter(|(_, p)| p == "out")
                .map(|&(k, _)| unit(k))
                .collect();
            let parts = amplifiers
                .iter()
                .zip('A'..='Z')
                .map(|(&own_unit, letter)| {
                    let own = pins.iter().filter(|(k, p)| {
                        unit(*k) == own_unit || matches!(p.as_str(), "vcc" | "vee")
                    });
                    part(format!("{}{letter}", plain(&r)), own.cloned().collect())
                })
                .collect();
            return Becomes::Parts(parts);
        }
        Becomes::Parts(vec![part(plain(&r), pins)])
    }

    /// The colour of a light, from the words of its symbol; red if they do not say, with a note.
    fn colour(&mut self, whole: &Whole) -> &'static str {
        let (i, s) = whole.members[0];
        let sheet = self.design.sheet(i);
        let symbol = &sheet.symbols[s];
        let library = sheet.library.get(&symbol.key);
        let about = format!(
            "{} {} {} {}",
            symbol.id.split_once(':').map_or("", |(_, name)| name),
            symbol.field("Value"),
            symbol.field("Description"),
            library.map_or("", |l| &l.description)
        );
        table::colour(&about).unwrap_or_else(|| {
            let r = &whole.reference;
            self.note(format!("{r}: the file does not say its colour: it is red"));
            "red"
        })
    }

    /// The pins as `Sim.Pins` says they are, if it is of an element with these pins. The inner
    /// `None`: it says something else.
    ///
    /// Source: KiCad's documentation, "Simulator": `1=K 2=A` has the symbol's number, then the
    /// model's pin, by its name or its place in the model's own order.
    fn declared(&self, whole: &Whole, wanted: &[&str]) -> Option<Option<Vec<(usize, String)>>> {
        let field = |name: &str| {
            let of = |&(i, s): &(usize, usize)| self.design.sheet(i).symbols[s].field(name);
            whole.members.iter().map(of).find(|t| !t.is_empty())
        };
        let given = parameters(field("Sim.Pins")?);
        if given.is_empty() {
            return None;
        }
        let mut device = field("Sim.Device").unwrap_or("").to_ascii_uppercase();
        if device == "SPICE" {
            let parameters = parameters(field("Sim.Params").unwrap_or(""));
            let kind = parameters.into_iter().find(|(n, _)| n == "type");
            device = kind.map_or(String::new(), |(_, v)| v.to_ascii_uppercase());
        }
        let family: &[&str] = match wanted[0] {
            "p" => &["R", "C", "L", "V", "I", "B"],
            "a" => &["D"],
            "c" => &["NPN", "PNP", "Q"],
            _ => &["NMOS", "PMOS", "M"],
        };
        // Without a device, it is of the model that was found for it.
        if !device.is_empty() && !family.contains(&device.as_str()) {
            return None;
        }
        // A MOSFET's bulk may be left out.
        let mut order = wanted.to_vec();
        if wanted[0] == "d" {
            order.push("b");
        }
        let mut pins = Vec::new();
        for &k in &whole.pins {
            let number = &self.nets.pins[k].number;
            let to = given.iter().find(|(n, _)| n.eq_ignore_ascii_case(number));
            let Some((_, to)) = to.filter(|(_, to)| to != "~") else {
                continue;
            };
            let to = match to.to_lowercase().as_str() {
                "+" if wanted[0] == "p" => "p".into(),
                "-" if wanted[0] == "p" => "n".into(),
                to => to.to_string(),
            };
            let place = to.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
            let own = match place {
                Some(place) => order.get(place),
                None => order.iter().find(|o| **o == to),
            };
            let Some(own) = own else {
                return Some(None);
            };
            pins.push((k, own.to_string()));
        }
        let all = wanted.iter().all(|w| pins.iter().any(|(_, p)| p == w));
        Some(all.then_some(pins))
    }

    /// The pins of a symbol in the order of an element's: as `Sim.Pins` says, or by their names.
    fn element_pins(
        &self,
        whole: &Whole,
        wanted: &[(&str, &[&str])],
    ) -> Option<Vec<(usize, String)>> {
        let order: Vec<&str> = wanted.iter().map(|(own, _)| *own).collect();
        if let Some(declared) = self.declared(whole, &order) {
            return declared;
        }
        let mut found = Vec::new();
        for &k in &whole.pins {
            let pin = &self.nets.pins[k];
            let name = table::clean(&pin.name);
            let own = wanted
                .iter()
                .find(|(_, names)| names.contains(&name.as_str()))
                .map(|(own, _)| own.to_string());
            match own {
                Some(own) => found.push((k, own)),
                None if self.wired(k) => return None,
                None => {}
            }
        }
        let all = wanted
            .iter()
            .all(|(own, _)| found.iter().any(|(_, p)| p == own));
        all.then_some(found)
    }

    /// Pins 1 and 2 as `p` and `n`.
    fn two_pins(&self, whole: &Whole) -> Option<Vec<(usize, String)>> {
        if let Some(declared) = self.declared(whole, &["p", "n"]) {
            return declared;
        }
        let mut numbers: Vec<&str> = whole
            .pins
            .iter()
            .map(|&k| self.nets.pins[k].number.as_str())
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        let [a, b] = numbers[..] else { return None };
        // `+` and `-` first: a battery's numbers may be the other way round.
        let plus = |n: &str| {
            whole
                .pins
                .iter()
                .any(|&k| self.nets.pins[k].number == n && self.nets.pins[k].name.starts_with('+'))
        };
        let p = if plus(b) { b } else { a };
        Some(
            whole
                .pins
                .iter()
                .map(|&k| {
                    let own = if self.nets.pins[k].number == p {
                        "p"
                    } else {
                        "n"
                    };
                    (k, own.to_string())
                })
                .collect(),
        )
    }

    fn part(whole: &Whole, element: Element, value: String, pins: Vec<(usize, String)>) -> Becomes {
        Becomes::Parts(vec![Planned {
            name: plain(&whole.reference),
            kind: PartKind::Element(element),
            value,
            parameters: Vec::new(),
            pins,
        }])
    }

    /// What `Sim.*` fields say it is.
    fn simulated(&mut self, whole: &Whole) -> Option<Becomes> {
        let (i, s) = whole.members[0];
        let symbol = &self.design.sheet(i).symbols[s];
        let r = &whole.reference;
        let device = symbol.field("Sim.Device").to_ascii_uppercase();
        let given = parameters(symbol.field("Sim.Params"));
        let get = |name: &str| {
            given
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        };
        let shown = symbol.field("Value");
        let shown = if shown.contains("${") { "" } else { shown };
        let library = symbol.field("Sim.Library");
        if !library.is_empty() {
            let name = symbol.field("Sim.Name").to_string();
            let folder = self.design.files[0].0.parent().unwrap_or(Path::new(""));
            let file = crate::nets::beside(folder, library);
            let card = file.as_deref().and_then(|f| model_in(f, &name));
            let Some(card) = card else {
                return Some(Becomes::Unknown(format!(
                    "its model `{name}` was not found in `{library}`"
                )));
            };
            let Model::Card(kind, line) = card else {
                return Some(Becomes::Unknown(format!(
                    "its model `{name}` is a subcircuit: add {library} to SimF first (drop it \
                     on the window, or `simf models add` on the command line), then choose it"
                )));
            };
            let found = self.modelled(whole, &kind, &name)?;
            self.define(line);
            return Some(found);
        }
        match device.as_str() {
            "R" | "C" | "L" => {
                let (element, name, units) = match device.as_str() {
                    "R" => (Element::Resistor, "r", value::OHMS),
                    "C" => (Element::Capacitor, "c", value::FARADS),
                    _ => (Element::Inductor, "l", value::HENRIES),
                };
                let raw = get(name).unwrap_or_else(|| shown.to_string());
                let text = self.passive(r, &raw, units);
                Some(Self::part(whole, element, text, self.two_pins(whole)?))
            }
            "V" | "I" => {
                let element = if device == "V" {
                    Element::VoltageSource
                } else {
                    Element::CurrentSource
                };
                let kind = symbol.field("Sim.Type");
                let text = match source(kind, &given, shown) {
                    Some(text) => text,
                    None if kind.is_empty() || kind.eq_ignore_ascii_case("DC") => {
                        self.note(format!(
                            "{r}: its value is not a number (`{shown}`): give it one before Play"
                        ));
                        "?".into()
                    }
                    None => {
                        let hint = format!("SimF has no source of the type `{kind}`");
                        return Some(Becomes::Unknown(hint));
                    }
                };
                Some(Self::part(whole, element, text, self.two_pins(whole)?))
            }
            // A line of SPICE, as it is.
            "SPICE" => {
                let model = get("model")?;
                let element = match get("type")?.to_ascii_uppercase().as_str() {
                    "R" => Element::Resistor,
                    "C" => Element::Capacitor,
                    "L" => Element::Inductor,
                    "V" => Element::VoltageSource,
                    "I" => Element::CurrentSource,
                    "B" => Element::Behavioral,
                    _ => return None,
                };
                Some(Self::part(whole, element, model, self.two_pins(whole)?))
            }
            "D" | "NPN" | "PNP" | "NMOS" | "PMOS" => {
                if given.is_empty() {
                    return None; // by its symbol
                }
                if symbol.field("Sim.Type").eq_ignore_ascii_case("VDMOS") {
                    return None;
                }
                let name = format!(
                    "{}_model",
                    r.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
                );
                let found = self.modelled(whole, &device.to_lowercase(), &name)?;
                let list: Vec<String> = given
                    .iter()
                    .map(|(n, v)| {
                        let v = value::value(v, value::ANY).unwrap_or_else(|| v.clone());
                        format!("{n}={v}")
                    })
                    .collect();
                self.plan
                    .directives
                    .push(format!(".model {name} {device}({})", list.join(" ")));
                Some(found)
            }
            _ => None,
        }
    }

    /// The value of a resistor, a capacitor or an inductor; what the user wrote if it is no
    /// number, with a note.
    fn passive(&mut self, r: &str, raw: &str, units: &[&str]) -> String {
        if let Some(v) = value_in(raw, units) {
            let farads = units == value::FARADS && !raw.contains(['F', 'f']);
            if farads && v.parse().is_ok_and(|v: f64| v > 0.01) {
                self.note(format!(
                    "{r}: its value `{raw}` is {v} farads here: write `100n` for 100 nF"
                ));
            }
            return v;
        }
        self.note(format!(
            "{r}: its value `{raw}` is not a number: give it one before Play"
        ));
        let words: Vec<&str> = raw.split_whitespace().collect();
        if words.is_empty() {
            "?".into()
        } else {
            words.join(" ")
        }
    }

    /// A diode or a transistor whose model has this type and name.
    fn modelled(&mut self, whole: &Whole, kind: &str, model: &str) -> Option<Becomes> {
        const D: &[(&str, &[&str])] = &[("a", &["a", "+"]), ("k", &["k", "-", "c"])];
        const Q: &[(&str, &[&str])] = &[("c", &["c"]), ("b", &["b"]), ("e", &["e"])];
        const M: &[(&str, &[&str])] = &[("d", &["d"]), ("g", &["g"]), ("s", &["s"])];
        let (element, pins) = match kind {
            "d" => (Element::Diode, self.element_pins(whole, D)?),
            "npn" | "pnp" => (Element::Bjt, self.element_pins(whole, Q)?),
            "nmos" | "pmos" => {
                let mut pins = self.element_pins(whole, M)?;
                // KiCad draws the bulk joined to the source.
                if !pins.iter().any(|(_, p)| p == "b") {
                    let source = pins.iter().find(|(_, p)| p == "s")?.0;
                    pins.push((source, "b".into()));
                }
                (Element::Mosfet, pins)
            }
            _ => return None,
        };
        Some(Self::part(whole, element, model.to_string(), pins))
    }

    /// SimF's own part for a diode or a transistor, by the names of its pins.
    fn semiconductor(
        &self,
        whole: &Whole,
        component: &str,
        parameters: Vec<(String, String)>,
    ) -> Option<Becomes> {
        let wanted: &[(&str, &[&str])] = match self.own_pins(component).first()?.as_str() {
            "a" => &[("a", &["a", "+"]), ("k", &["k", "-", "c"])],
            "c" => &[("c", &["c"]), ("b", &["b"]), ("e", &["e"])],
            _ => &[("d", &["d"]), ("g", &["g"]), ("s", &["s"])],
        };
        Some(Becomes::Parts(vec![Planned {
            name: plain(&whole.reference),
            kind: PartKind::Component(component.into()),
            value: String::new(),
            parameters,
            pins: self.element_pins(whole, wanted)?,
        }]))
    }

    /// An element, by KiCad's symbol or by its reference and value.
    fn element(&mut self, whole: &Whole) -> Option<Becomes> {
        let (i, s) = whole.members[0];
        let symbol = &self.design.sheet(i).symbols[s];
        let r = whole.reference.as_str();
        let (library, name) = symbol.id.split_once(':').unwrap_or(("", &symbol.id));
        let shown = symbol.field("Value");
        let shown = if shown.contains("${") || shown == "~" {
            ""
        } else {
            shown
        };
        let library_s = &self.design.sheet(i).library[&symbol.key].description;
        let about = format!("{name} {shown} {} {library_s}", symbol.field("Description"));
        let upper = about.to_ascii_uppercase();
        let is = |words: &[&str]| words.contains(&name);
        let starts = |words: &[&str]| words.iter().any(|w| name.starts_with(w));

        let passive = if is(&["R", "R_US", "R_Small", "R_Small_US"]) {
            Some((Element::Resistor, value::OHMS))
        } else if is(&["C", "C_Small", "C_US", "CP", "CP_Small"]) || starts(&["C_Polarized"]) {
            Some((Element::Capacitor, value::FARADS))
        } else if is(&[
            "L",
            "L_Small",
            "L_Iron",
            "L_Iron_Small",
            "L_Ferrite",
            "L_Ferrite_Small",
        ]) {
            Some((Element::Inductor, value::HENRIES))
        } else {
            None
        };
        if let Some((element, units)) = passive {
            let pins = self.two_pins(whole)?;
            let text = self.passive(r, shown, units);
            return Some(Self::part(whole, element, text, pins));
        }
        if is(&["Battery", "Battery_Cell"]) {
            let pins = self.two_pins(whole)?;
            let text = match value_in(shown, value::VOLTS) {
                Some(v) => v,
                None => {
                    self.note(format!(
                        "{r}: its voltage is not a number (`{shown}`): give it one before Play"
                    ));
                    "?".into()
                }
            };
            return Some(Self::part(whole, Element::VoltageSource, text, pins));
        }
        if (library == "LED" || starts(&["LED"]))
            && let Some(mut pins) = self.element_pins(whole, &[("a", &["a"]), ("k", &["k"])])
            // A bar of LEDs has an anode for each.
            && pins.iter().filter(|(_, p)| p == "a").count() == 1
        {
            pins.dedup();
            let colour = self.colour(whole);
            return Some(Becomes::Parts(vec![Planned {
                name: plain(r),
                kind: PartKind::Component("led".into()),
                value: String::new(),
                parameters: vec![("color".into(), colour.into())],
                pins,
            }]));
        }
        let named = if shown.is_empty() { name } else { shown };
        if let Some((component, parameters)) = table::semiconductor(named)
            && let Some(found) = self.semiconductor(whole, component, parameters)
        {
            return Some(found);
        }
        if library == "Diode"
            || is(&["D", "D_Small", "DIODE"])
            || starts(&["D_Schottky", "D_Zener"])
        {
            let zener = upper.contains("ZENER");
            let model = if zener {
                let word = value_in(shown, value::VOLTS).filter(|_| shown.contains(['V', 'v']));
                match word {
                    Some(v) if v.parse::<f64>().is_ok_and(|v| (3.3..=24.0).contains(&v)) => {
                        self.note(format!(
                            "{r}: SimF's Zener diode of {v} V and 1 W (1N4728A series) stands in"
                        ));
                        return self.semiconductor(whole, "zener", vec![("voltage".into(), v)]);
                    }
                    Some(v) => {
                        let model = format!("DZ_{}", plain(&v));
                        self.define(format!(".model {model} D(BV={v})"));
                        self.note(format!(
                            "{r}: a Zener diode of {v} V with SPICE's other defaults stands in"
                        ));
                        model
                    }
                    None => {
                        self.note(format!(
                            "{r}: the file does not say the Zener voltage of `{shown}`: give it \
                             a `.model` before Play"
                        ));
                        plain(if shown.is_empty() { "ZENER" } else { shown })
                    }
                }
            } else {
                "D_default".to_string()
            };
            let found = self.modelled(whole, "d", &model)?;
            if !zener {
                self.define(".model D_default D".into());
                self.stand_in(r, shown, "diode");
            }
            return Some(found);
        }
        if library == "Transistor_BJT" || starts(&["Q_NPN", "Q_PNP"]) || is(&["NPN", "PNP"]) {
            // Others have resistors inside, or two transistors.
            let others = ["DARLINGTON", "DIGITAL", "BIAS", "BRT", "RESISTOR", "IGBT"];
            if others.iter().any(|w| upper.contains(w)) {
                return None;
            }
            let bare = shown.trim_start_matches(['Q', 'P', 'N', 'M', 'T']);
            if bare.starts_with("2N2222") || bare.starts_with("2222") {
                return self.semiconductor(whole, "2n2222", Vec::new());
            }
            let kind = match (upper.contains("NPN"), upper.contains("PNP")) {
                (true, false) => "npn",
                (false, true) => "pnp",
                _ => return None,
            };
            let model = format!("{}_default", kind.to_uppercase());
            let found = self.modelled(whole, kind, &model)?;
            self.define(format!(".model {model} {}", kind.to_uppercase()));
            self.stand_in(r, shown, "transistor");
            return Some(found);
        }
        if library == "Transistor_FET" || starts(&["Q_NMOS", "Q_PMOS"]) || is(&["NMOS", "PMOS"]) {
            let n = upper.contains("NMOS") || upper.contains("N-CHANNEL");
            let p = upper.contains("PMOS") || upper.contains("P-CHANNEL");
            // A JFET is no MOSFET: it conducts without a gate voltage.
            if upper.contains("JFET") || !upper.contains("MOS") {
                return None;
            }
            let kind = match (n, p) {
                (true, false) => "nmos",
                (false, true) => "pmos",
                _ => return None,
            };
            let model = plain(if shown.is_empty() { name } else { shown });
            let found = self.modelled(whole, kind, &model)?;
            self.note(format!(
                "{r}: SimF has no model of the MOSFET `{model}`, and SPICE's default one is far \
                 from any real part: give it a `.model` before Play"
            ));
            return Some(found);
        }
        // A maker's own symbol: `R12` with two pins and the value `10k`.
        let letters: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        if let "V" | "I" = letters.as_str() {
            let text = written_source(shown)?;
            let element = if letters == "V" {
                Element::VoltageSource
            } else {
                Element::CurrentSource
            };
            return Some(Self::part(whole, element, text, self.two_pins(whole)?));
        }
        let (element, units) = match letters.as_str() {
            "R" => (Element::Resistor, value::OHMS),
            "C" => (Element::Capacitor, value::FARADS),
            "L" => (Element::Inductor, value::HENRIES),
            _ => return None,
        };
        let pins = self.two_pins(whole)?;
        let text = value_in(shown, units)?;
        Some(Self::part(whole, element, text, pins))
    }

    fn define(&mut self, line: String) {
        if !self.plan.directives.contains(&line) {
            self.plan.directives.push(line);
        }
    }

    fn stand_in(&mut self, r: &str, shown: &str, what: &str) {
        let shown = if shown.is_empty() { "?" } else { shown };
        self.note(format!(
            "{r} ({shown}): SPICE's default {what} stands in; for its own behaviour, give it a \
             `.model`"
        ));
    }

    /// The commands and the models that the drawing has as text.
    fn commands(&mut self) {
        for (_, sheet) in &self.design.files {
            for line in sheet.texts.iter().flat_map(|t| spice_lines(t)) {
                let line = line.as_str();
                let word = line.split_whitespace().next().unwrap_or("");
                match word.to_ascii_lowercase().as_str() {
                    ".tran" | ".ac" | ".dc" | ".op" | ".noise" | ".tf"
                        if self.plan.command.is_empty() =>
                    {
                        self.plan.command = line.to_string();
                    }
                    ".model" | ".param" | ".func" | ".ic" | ".nodeset" | ".options" | ".temp" => {
                        self.define(line.to_string());
                    }
                    _ if is_coupling(line) => self.define(line.to_string()),
                    w if w.len() > 1
                        && w.starts_with('.')
                        && w[1..].chars().all(|c| c.is_ascii_alphabetic()) =>
                    {
                        self.note(format!("the text `{line}` was not taken"));
                    }
                    _ => {}
                }
            }
        }
    }

    /// The ground, and the sources of the other supplies; those not answered yet.
    fn supplies(&mut self) -> Vec<Supply> {
        let mut used: BTreeMap<usize, usize> = BTreeMap::new();
        for (k, _) in self.plan.parts.iter().flat_map(|p| &p.pins) {
            *used.entry(self.nets.pins[*k].net).or_default() += 1;
        }
        let names = |net: usize| self.nets.nets[net].names.iter();
        let grounds: Vec<usize> = used
            .keys()
            .copied()
            .filter(|&n| names(n).any(table::is_ground))
            .collect();
        let exact = |n: usize| names(n).any(|name| matches!(name.text(), "GND" | "0"));
        self.plan.ground = grounds
            .iter()
            .copied()
            .max_by_key(|&n| (exact(n), used[&n], std::cmp::Reverse(n)));
        if self.plan.ground.is_none() && !self.plan.parts.is_empty() {
            self.note("the drawing has no ground: add one before Play".into());
        }
        let mut asked: Vec<Supply> = Vec::new();
        let mut sources = Vec::new();
        let own_name = |net: usize| {
            let mut name = names(net).filter(|n| n.is_supply() || table::is_ground(n));
            name.next().map(|n| n.text().to_string())
        };
        // The supplies without a voltage yet. A source between two of them feeds one once the
        // other has its own.
        let mut dead: Vec<(usize, String)> = used
            .keys()
            .filter(|&&net| Some(net) != self.plan.ground)
            .filter_map(|&net| Some((net, own_name(net)?)))
            .collect();
        while !dead.is_empty() {
            let fed = |(net, _): &(usize, String)| self.fed_by(*net, &dead).is_some();
            let sure = |(net, name): &(usize, String)| {
                grounds.contains(net) || supply_volts(name).is_some()
            };
            let next = dead.iter().position(fed);
            let next = next.or_else(|| dead.iter().position(sure)).unwrap_or(0);
            let net = dead[next].0;
            let fed_by = self.fed_by(net, &dead);
            let (net, name) = dead.remove(next);
            let ground = grounds.contains(&net);
            let proposal = if fed_by.is_some() {
                None
            } else if ground {
                Some(0.0)
            } else {
                supply_volts(&name)
            };
            // (An answer for a sheet's own supply is not for one of that name that is fed.)
            let alike = |&&n: &&usize| names(n).any(|x| x.is_supply() && x.text() == name);
            let fed_apart = fed_by.is_some() && used.keys().filter(alike).count() > 1;
            let answer = self.choices.supplies.get(&name).copied();
            let answer = answer.filter(|_| !fed_apart);
            let settled = answer.or(match (&fed_by, proposal) {
                (Some(_), _) => Some(None),
                (None, Some(v)) if self.choices.accept_supplies => Some(Some(v)),
                _ => None,
            });
            if let Some(Some(volts)) = settled {
                sources.push(Source {
                    name: name.clone(),
                    net,
                    volts,
                });
            }
            // Sheets can have supplies of their own with one name: one answer is for all.
            if let Some(same) = asked.iter_mut().find(|s| s.name == name) {
                same.settled &= settled.is_some();
                same.fed_by = same.fed_by.take().and(fed_by);
                same.proposal = same.proposal.or(proposal);
                continue;
            }
            asked.push(Supply {
                name,
                proposal,
                fed_by,
                settled: settled.is_some(),
            });
        }
        self.plan.sources = sources;
        asked
    }

    /// The part that already gives this net its voltage, if one does: not a source whose other
    /// end is on one of the `dead` supplies.
    fn fed_by(&self, net: usize, dead: &[(usize, String)]) -> Option<String> {
        let of = |k: usize| self.nets.pins[k].net;
        self.plan.parts.iter().find_map(|p| {
            let feeds = p.pins.iter().any(|(k, own)| {
                of(*k) == net
                    && match &p.kind {
                        PartKind::Element(Element::VoltageSource) => {
                            let mut others = p.pins.iter().map(|(k, _)| of(*k));
                            !others.any(|n| n != net && dead.iter().any(|(d, _)| *d == n))
                        }
                        PartKind::Component(c) => table::feeds(c, own),
                        PartKind::Element(_) => false,
                    }
            });
            feeds.then(|| p.name.clone())
        })
    }
}
