use simf_core::waveform::SourceValue;
use simf_core::{DcSweep, Transient};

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
    /// `.ic` entries in file order.
    pub initial_conditions: Vec<InitialCondition>,
}

/// One entry of an `.ic` line.
#[derive(Debug, Clone, PartialEq)]
pub struct InitialCondition {
    /// Line where it appears.
    pub line: usize,
    /// What it sets.
    pub target: InitialTarget,
    /// The value in volts or amperes.
    pub value: f64,
}

/// What an `.ic` entry sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitialTarget {
    /// `V(node)`: a node voltage.
    Voltage(String),
    /// `I(Lname)`: an inductor current.
    Current(String),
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
    /// `Cname p n value [ic=v]`
    Capacitor {
        /// First node.
        p: String,
        /// Second node.
        n: String,
        /// Farads.
        capacitance: f64,
        /// Initial voltage (`ic=`), if given.
        ic: Option<f64>,
    },
    /// `Lname p n value [ic=i] [Rser=r]`
    Inductor {
        /// First node.
        p: String,
        /// Second node.
        n: String,
        /// Henries.
        inductance: f64,
        /// Initial current (`ic=`), if given.
        ic: Option<f64>,
        /// Series resistance (`Rser=`), if given.
        rser: Option<f64>,
    },
    /// `Kname L1 L2 [L3...] k`
    Coupling {
        /// The coupled inductors.
        inductors: Vec<String>,
        /// Coupling coefficient.
        k: f64,
    },
    /// `Vname p n [[DC] value] [waveform]`
    VoltageSource {
        /// Positive node.
        p: String,
        /// Negative node.
        n: String,
        /// DC value and/or waveform, in volts.
        value: SourceValue,
    },
    /// `Iname p n [[DC] value] [waveform]`
    CurrentSource {
        /// Node the current leaves.
        p: String,
        /// Node the current enters.
        n: String,
        /// DC value and/or waveform, in amperes.
        value: SourceValue,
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
    /// `.tran [tstep] tstop [tstart [tmax]] [uic]`
    Tran(Transient),
}
