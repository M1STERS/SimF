//! A component as read from its file.

use std::path::PathBuf;
use std::sync::Arc;

/// A component, read from its file and checked.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentDef {
    /// The name an `X` line uses, as written.
    pub name: String,
    /// What it is, in a sentence; empty if the file gives none.
    pub description: String,
    /// The pins, in the order an `X` line connects them.
    pub pins: Vec<String>,
    /// The internal nodes.
    pub nodes: Vec<String>,
    /// The parameters, in file order.
    pub parameters: Vec<Parameter>,
    /// The parts, in file order.
    pub parts: Vec<Part>,
    /// The state variables, in file order.
    pub states: Vec<State>,
    /// The rules (`[[when]]`), in file order.
    pub rules: Vec<Rule>,
    /// The file as errors name it: its path, or its name for a component shipped with
    /// SimF.
    pub file: String,
    /// Where the file comes from.
    pub origin: Origin,
    /// The line of the `name` key.
    pub(crate) name_line: usize,
}

impl ComponentDef {
    /// The parameter `name` (in any case), if there is one.
    pub fn parameter(&self, name: &str) -> Option<&Parameter> {
        self.parameters
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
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

/// A parameter of the component.
#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    /// Its name, as written.
    pub name: String,
    /// Its default: a formula of the other parameters.
    pub default: Text,
    /// Its unit, for display (`ohm`, `degC`...).
    pub unit: Option<String>,
    /// The smallest value it may have.
    pub min: Option<f64>,
    /// The largest value it may have.
    pub max: Option<f64>,
    /// What it is.
    pub description: Option<String>,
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

/// A part of the component.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Its name, as written.
    pub name: String,
    /// The line of its `[[kind]]`.
    pub line: usize,
    /// What it is.
    pub kind: PartKind,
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
        /// Values for its parameters, formulas of this component's parameters.
        parameters: Vec<(String, Text)>,
        /// Its definition, once a [`Library`](crate::Library) has found it.
        definition: Option<Arc<ComponentDef>>,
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
            PartKind::Switch { .. } => "a switch",
            PartKind::Diode { .. } => "a diode",
            PartKind::Bjt { .. } => "a bipolar transistor",
            PartKind::Mosfet { .. } => "a MOSFET",
            PartKind::Subcomponent { .. } => "a subcomponent",
        }
    }

    /// Whether the part has a branch current that formulas can read with `I(name)`.
    pub fn has_branch_current(&self) -> bool {
        matches!(
            self,
            PartKind::VoltageSource { .. } | PartKind::Inductor { .. }
        )
    }
}
