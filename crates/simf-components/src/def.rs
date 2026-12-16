//! A component as read from its file.

use std::path::PathBuf;
use std::sync::Arc;

use crate::symbol::SymbolDef;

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
    /// The colour of its light, red, green and blue.
    pub color: [u8; 3],
}

/// A board's USB-serial line (its `[serial]` table), for a schematic editor's
/// terminal: in a live run the terminal types into `pin` through `r`, as the board's
/// USB chip does. The simulation ignores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialLine {
    /// The pin the line drives (the chip's receive pin, through `r`), as declared.
    pub pin: String,
    /// The resistance between the line and the pin, a plain value such as `1k`.
    pub r: String,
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
            PartKind::Switch { .. } => "a switch",
            PartKind::Diode { .. } => "a diode",
            PartKind::Bjt { .. } => "a bipolar transistor",
            PartKind::Mosfet { .. } => "a MOSFET",
            PartKind::Subcomponent { .. } => "a subcomponent",
            PartKind::Mcu { .. } => "a microcontroller",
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
            PartKind::VoltageSource { .. } | PartKind::Inductor { .. }
        )
    }
}
