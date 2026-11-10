use simf_core::DcSweep;

/// A parsed netlist, before it becomes a [`simf_core::Circuit`].
#[derive(Debug, Clone, PartialEq)]
pub struct Netlist {
    /// The title line (the first line of the file, as in SPICE).
    pub title: String,
    /// Circuit elements in file order.
    pub elements: Vec<Element>,
    /// Analysis commands in file order.
    pub analyses: Vec<Analysis>,
    /// `.options` entries: name (lowercase) and optional value.
    pub options: Vec<OptionEntry>,
}

/// One `.options` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct OptionEntry {
    /// Line where it appears.
    pub line: usize,
    /// Option name, lowercased.
    pub name: String,
    /// The value after `=`, if any.
    pub value: Option<String>,
}

/// A circuit element and the line it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Line number (1-based) of the element in the source.
    pub line: usize,
    /// Instance name, such as `R1`.
    pub name: String,
    /// What the element is and its parameters.
    pub kind: ElementKind,
}

/// The supported elements and their parameters. Node names are kept as written.
#[derive(Debug, Clone, PartialEq)]
pub enum ElementKind {
    /// `Rname p n value`
    Resistor {
        /// First node.
        p: String,
        /// Second node.
        n: String,
        /// Ohms.
        resistance: f64,
    },
    /// `Vname p n [DC] value`
    VoltageSource {
        /// Positive node.
        p: String,
        /// Negative node.
        n: String,
        /// Volts.
        dc: f64,
    },
    /// `Iname p n [DC] value`
    CurrentSource {
        /// Node the current leaves.
        p: String,
        /// Node the current enters.
        n: String,
        /// Amperes.
        dc: f64,
    },
    /// `Ename p n cp cn gain`
    Vcvs {
        /// Positive output node.
        p: String,
        /// Negative output node.
        n: String,
        /// Positive control node.
        cp: String,
        /// Negative control node.
        cn: String,
        /// Voltage gain.
        gain: f64,
    },
    /// `Gname p n cp cn gm`
    Vccs {
        /// Node the output current leaves.
        p: String,
        /// Node the output current enters.
        n: String,
        /// Positive control node.
        cp: String,
        /// Negative control node.
        cn: String,
        /// Transconductance in siemens.
        gm: f64,
    },
    /// `Fname p n Vcontrol gain`
    Cccs {
        /// Node the output current leaves.
        p: String,
        /// Node the output current enters.
        n: String,
        /// Voltage source whose current controls the output.
        control: String,
        /// Current gain.
        gain: f64,
    },
    /// `Hname p n Vcontrol r`
    Ccvs {
        /// Positive output node.
        p: String,
        /// Negative output node.
        n: String,
        /// Voltage source whose current controls the output.
        control: String,
        /// Transresistance in ohms.
        transresistance: f64,
    },
}

/// An analysis command and the line it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// Line number (1-based).
    pub line: usize,
    /// The analysis to run.
    pub command: AnalysisCommand,
}

/// The supported analysis commands.
#[derive(Debug, Clone, PartialEq)]
pub enum AnalysisCommand {
    /// `.op`
    Op,
    /// `.dc SRC start stop step`
    Dc(DcSweep),
}
