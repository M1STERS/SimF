use simf_core::{AcSweep, DcSweep, Transient};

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
    /// `.nodeset` entries in file order (node voltages only).
    pub nodesets: Vec<InitialCondition>,
    /// `.model` definitions in file order.
    pub models: Vec<ModelDef>,
}

/// A `.model` definition: `.model name type(param=value ...)`.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelDef {
    /// Line where it appears.
    pub line: usize,
    /// The model name, as written.
    pub name: String,
    /// The device type, lowercased, such as `d`.
    pub kind: String,
    /// Parameters as written: lowercased name and value text. Values are read when the
    /// model is used, because some (such as `mfg=`) are not numbers.
    pub parameters: Vec<(String, String)>,
}

/// What controls a switch.
#[derive(Debug, Clone, PartialEq)]
pub enum SwitchControl {
    /// `S`: the voltage from `p` to `n`.
    Voltage {
        /// Positive control node.
        p: String,
        /// Negative control node.
        n: String,
    },
    /// `W`: the current through this voltage source.
    Current(String),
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
    /// `Dname anode cathode model [area] [off]`
    Diode {
        /// Anode.
        p: String,
        /// Cathode.
        n: String,
        /// Name of the `.model`.
        model: String,
        /// Area factor (1 when not given).
        area: f64,
        /// `off`: start the DC solution with the junction at 0 V.
        off: bool,
    },
    /// `Sname p n cp cn model [on|off]` or `Wname p n Vcontrol model [on|off]`
    Switch {
        /// First node.
        p: String,
        /// Second node.
        n: String,
        /// The control voltage or current.
        control: SwitchControl,
        /// Name of the `.model`.
        model: String,
        /// `on`: a DC solution from scratch starts with the switch on.
        on: bool,
    },
    /// `Qname c b e [s] model [area] [off]`, also with `area=value`.
    Bjt {
        /// The fields before the keywords: the nodes, the model name and maybe the
        /// area. Whether a substrate node is given depends on which field names a
        /// model, so it is decided when the circuit is built.
        fields: Vec<String>,
        /// `area=value`, if given.
        area: Option<f64>,
        /// `off`: start the DC solution with both junctions at 0 V.
        off: bool,
    },
    /// `Mname d g s b model [L=] [W=] [AD=] [AS=] [PD=] [PS=] [NRD=] [NRS=] [off]`
    Mosfet {
        /// Drain, gate, source and bulk.
        nodes: [String; 4],
        /// Name of the `.model`.
        model: String,
        /// The geometry parameters given, lowercased: `l`, `w`, `ad`, `as`, `pd`, `ps`,
        /// `nrd`, `nrs`.
        geometry: Vec<(String, f64)>,
        /// `off`: start the DC solution with all voltages at 0.
        off: bool,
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
        value: SourceSpec,
    },
    /// `Iname p n [[DC] value] [waveform]`
    CurrentSource {
        /// Node the current leaves.
        p: String,
        /// Node the current enters.
        n: String,
        /// DC value and/or waveform, in amperes.
        value: SourceSpec,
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
    /// A SPICE2 polynomial source: `Ename p n POLY(n) (c1+,c1-) ... p0 p1 ...` (also
    /// `G`), or `Fname p n POLY(n) V1 ... p0 p1 ...` (also `H`).
    Poly {
        /// Positive output node.
        p: String,
        /// Negative output node.
        n: String,
        /// Whether the polynomial sets the output voltage (`E`, `H`) or current.
        output: PolyOutput,
        /// What the polynomial is a function of.
        controls: PolyControls,
        /// The coefficients, in SPICE2's order.
        coefficients: Vec<f64>,
    },
}

/// What a polynomial source produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolyOutput {
    /// A voltage between its nodes (`E`, `H`).
    Voltage,
    /// A current through it (`G`, `F`).
    Current,
}

/// The variables of a polynomial source.
#[derive(Debug, Clone, PartialEq)]
pub enum PolyControls {
    /// Voltages between pairs of nodes (`E`, `G`).
    Voltages(Vec<(String, String)>),
    /// Currents through voltage sources (`F`, `H`).
    Currents(Vec<String>),
}

impl PolyControls {
    /// How many variables the polynomial has.
    pub fn len(&self) -> usize {
        match self {
            Self::Voltages(pairs) => pairs.len(),
            Self::Currents(sources) => sources.len(),
        }
    }

    /// Whether there are no variables.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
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
    /// `.ac dec|oct|lin N fstart fstop`
    Ac(AcSweep),
}

/// The value of an independent source as written: an optional DC value, an optional
/// waveform and an optional AC stimulus.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SourceSpec {
    /// The DC value (`value` or `DC value`), if given.
    pub dc: Option<f64>,
    /// The waveform, if given.
    pub waveform: Option<WaveformSpec>,
    /// The stimulus of an AC analysis (`AC magnitude [phase]`), if given: the
    /// magnitude, and the phase in degrees.
    pub ac: Option<(f64, f64)>,
}

impl SourceSpec {
    /// A source with only a DC value.
    pub fn dc(value: f64) -> Self {
        Self {
            dc: Some(value),
            ..Self::default()
        }
    }
}

/// A waveform with its values exactly as written. Values left out (or written as 0
/// where SPICE3 treats 0 as "not given") get SPICE3's defaults when the circuit is
/// built, because those defaults depend on the `.tran` line.
#[derive(Debug, Clone, PartialEq)]
pub enum WaveformSpec {
    /// `PULSE(V1 V2 [TD [TR [TF [PW [PER [Ncycles]]]]]])`
    Pulse(Vec<f64>),
    /// `SIN(VO VA [FREQ [TD [THETA [PHASE [Ncycles]]]]])`
    Sine(Vec<f64>),
    /// `EXP(V1 V2 [TD1 [TAU1 [TD2 [TAU2]]]])`
    Exponential(Vec<f64>),
    /// `PWL(t1 v1 t2 v2 ...)`
    PiecewiseLinear(Vec<(f64, f64)>),
}
