//! KiCad's schematics, read for SimF.
//!
//! [`KicadSchematic::read`] reads a `.kicad_sch` file with the sheets inside it.
//! [`KicadSchematic::import`] makes a SimF schematic of it: SimF's own parts in KiCad's places,
//! with KiCad's wires. What it cannot know, it asks ([`Questions`]): a part SimF does not have,
//! the voltage of a supply. Nothing is left out without a word, and a drawing whose nets differ
//! from the file's is refused. [`read_nets`] gives the nets alone.
//!
//! Files of KiCad 8 and later are read. Pins come from the symbols kept inside the file, so
//! KiCad and its libraries are not needed.

mod draw;
mod nets;
mod plan;
mod sexpr;
mod sheet;
mod table;
mod value;

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use simf_schematic::{Catalog, Schematic};

/// Why a KiCad schematic cannot be read or imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KicadError {
    /// The sheet's file name; empty if it is not about one file.
    pub file: String,
    /// The line in it, from 1; 0 if it is about no line.
    pub line: usize,
    pub message: String,
}

impl KicadError {
    pub(crate) fn at(line: usize, message: impl Into<String>) -> Self {
        Self {
            file: String::new(),
            line,
            message: message.into(),
        }
    }

    pub(crate) fn in_file(mut self, file: impl Into<String>) -> Self {
        if self.file.is_empty() {
            self.file = file.into();
        }
        self
    }
}

impl fmt::Display for KicadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.file.as_str(), self.line) {
            ("", 0) => write!(f, "{}", self.message),
            ("", line) => write!(f, "line {line}: {}", self.message),
            (file, 0) => write!(f, "{file}: {}", self.message),
            (file, line) => write!(f, "{file}, line {line}: {}", self.message),
        }
    }
}

impl std::error::Error for KicadError {}

/// A net of a KiCad schematic.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KicadNet {
    /// Its best name: a supply's, a global label's or a local label's. Empty if it has none.
    pub name: String,
    /// The reference and the pin number of each pin on it, in order.
    pub pins: Vec<(String, String)>,
}

/// The nets of a KiCad schematic, in order. Power symbols are not in them.
pub fn read_nets(path: impl AsRef<Path>) -> Result<Vec<KicadNet>, KicadError> {
    let design = nets::Design::read(path.as_ref())?;
    let found = design.nets();
    let mut nets: Vec<KicadNet> = found
        .nets
        .iter()
        .map(|n| KicadNet {
            name: n.names.first().map_or("", |n| n.text()).to_string(),
            pins: Vec::new(),
        })
        .collect();
    for pin in &found.pins {
        let (reference, _) = design.reference(pin.instance, pin.symbol);
        if !reference.starts_with('#') {
            nets[pin.net]
                .pins
                .push((reference.to_string(), pin.number.clone()));
        }
    }
    nets.retain(|n| !n.pins.is_empty());
    for net in &mut nets {
        net.pins.sort();
        net.pins.dedup();
    }
    nets.sort();
    Ok(nets)
}

/// What becomes of a part SimF does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    LeaveOut,
    /// A component of SimF's.
    Component {
        name: String,
        /// The component's pin for a number of KiCad's; `None` for one that stays unconnected.
        /// The others are matched by name.
        pins: BTreeMap<String, Option<String>>,
    },
}

/// The answers to the [`Questions`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choices {
    /// By reference: `U3`.
    pub parts: BTreeMap<String, Choice>,
    /// By name: `+5V`. `None` if something else in the circuit gives the voltage.
    pub supplies: BTreeMap<String, Option<f64>>,
    /// Take the voltage in a supply's name without asking.
    pub accept_supplies: bool,
}

/// A pin of an [`Unknown`] part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownPin {
    pub number: String,
    pub name: String,
    /// Whether anything else is on its net, for any of the parts.
    pub connected: bool,
    /// The component SimF would take for the part, and that component's pin.
    pub known: Option<(String, String)>,
}

/// The pin of `component` (whose pins are `own`) that is taken for `pin` when no choice says
/// another: the one SimF knows it is, or the one of its name.
pub fn same_pin(component: &str, own: &[String], pin: &UnknownPin) -> Option<String> {
    match &pin.known {
        Some((of, known)) if of == component => Some(known.clone()),
        _ => table::by_name(&[], own, (&pin.number, &pin.name)),
    }
}

/// Parts of one kind that SimF has no counterpart for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unknown {
    /// Parts without a number yet are `R?1`, `R?2`; the second part of a repeated reference is
    /// `R1#2`.
    pub references: Vec<String>,
    /// KiCad's library and name.
    pub symbol: String,
    pub value: String,
    pub pins: Vec<UnknownPin>,
    /// What to do about it; may be empty.
    pub hint: String,
}

/// A supply that KiCad shows as a symbol, without saying where it comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct Supply {
    pub name: String,
    /// The voltage in its name, or 0 for a second ground.
    pub proposal: Option<f64>,
    /// The part that gives it already: no source is added.
    pub fed_by: Option<String>,
    /// Whether the [`Choices`] have the answer.
    pub settled: bool,
}

/// What must be answered before an import.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Questions {
    pub unknown: Vec<Unknown>,
    /// Every supply, settled or not.
    pub supplies: Vec<Supply>,
}

impl Questions {
    /// Whether nothing is left to answer.
    pub fn settled(&self) -> bool {
        self.unknown.is_empty() && self.supplies.iter().all(|s| s.settled)
    }
}

/// A finished import.
#[derive(Debug, Clone)]
pub struct Import {
    pub schematic: Schematic,
    /// What the user must know: the parts that only stand in, the values to give.
    pub notes: Vec<String>,
    /// The parts left out, and why.
    pub left_out: Vec<String>,
    /// The supplies that got a voltage source, and its voltage.
    pub sources: Vec<(String, f64)>,
}

/// Why there is no import.
#[derive(Debug, Clone, PartialEq)]
pub enum ImportError {
    /// These must be answered first.
    Questions(Questions),
    Refused(KicadError),
}

/// A KiCad schematic, read.
#[derive(Debug)]
pub struct KicadSchematic {
    design: nets::Design,
    nets: nets::Nets,
}

impl KicadSchematic {
    /// Reads a `.kicad_sch` file and the sheets inside it.
    pub fn read(path: impl AsRef<Path>) -> Result<Self, KicadError> {
        let design = nets::Design::read(path.as_ref())?;
        let nets = design.nets();
        Ok(Self { design, nets })
    }

    /// What must be answered, with the answers given so far.
    pub fn questions(&self, catalog: &Catalog, choices: &Choices) -> Questions {
        plan::plan(&self.design, &self.nets, catalog, choices).1
    }

    /// The SimF schematic of it, with the parts `catalog` has.
    pub fn import(&self, catalog: &Catalog, choices: &Choices) -> Result<Import, ImportError> {
        let (plan, questions) = plan::plan(&self.design, &self.nets, catalog, choices);
        if !questions.settled() {
            return Err(ImportError::Questions(questions));
        }
        let schematic = draw::Artist::new(&self.design, &self.nets, catalog, &plan)
            .draw()
            .map_err(ImportError::Refused)?;
        Ok(Import {
            schematic,
            notes: plan.notes,
            left_out: plan.left_out,
            sources: plan
                .sources
                .into_iter()
                .map(|s| (s.name, s.volts))
                .collect(),
        })
    }
}
