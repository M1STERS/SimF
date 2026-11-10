/// The kind of analysis that produced a [`Dataset`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalysisKind {
    /// DC operating point (`.op`).
    OperatingPoint,
    /// DC sweep of a source (`.dc`).
    DcSweep,
    /// Time-domain analysis (`.tran`).
    Transient,
    /// Small-signal frequency analysis (`.ac`).
    Ac,
}

impl AnalysisKind {
    /// The plot name LTspice uses for this analysis in `.raw` files.
    pub fn plot_name(self) -> &'static str {
        match self {
            AnalysisKind::OperatingPoint => "Operating Point",
            AnalysisKind::DcSweep => "DC transfer characteristic",
            AnalysisKind::Transient => "Transient Analysis",
            AnalysisKind::Ac => "AC Analysis",
        }
    }
}

/// What a signal measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalKind {
    /// Seconds (transient axis).
    Time,
    /// Hertz (AC axis).
    Frequency,
    /// Volts.
    Voltage,
    /// Amperes.
    Current,
}

impl SignalKind {
    /// The SI unit symbol.
    pub fn unit(self) -> &'static str {
        match self {
            SignalKind::Time => "s",
            SignalKind::Frequency => "Hz",
            SignalKind::Voltage => "V",
            SignalKind::Current => "A",
        }
    }
}

/// One named result vector, such as `V(out)` or `I(R1)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Signal {
    /// The name, following LTspice conventions.
    pub name: String,
    /// What the values measure.
    pub kind: SignalKind,
    /// One value per point of the analysis.
    pub values: Vec<f64>,
}

impl Signal {
    /// Creates an empty signal.
    pub fn new(name: impl Into<String>, kind: SignalKind) -> Self {
        Self {
            name: name.into(),
            kind,
            values: Vec::new(),
        }
    }
}

/// The results of one analysis.
#[derive(Debug, Clone, PartialEq)]
pub struct Dataset {
    /// Which analysis produced the data.
    pub analysis: AnalysisKind,
    /// The independent variable (time, frequency or swept source), if any. An operating
    /// point has none.
    pub axis: Option<Signal>,
    /// The dependent signals, all with the same length as the axis.
    pub signals: Vec<Signal>,
}

impl Dataset {
    /// Number of points.
    pub fn len(&self) -> usize {
        self.axis
            .as_ref()
            .or(self.signals.first())
            .map_or(0, |s| s.values.len())
    }

    /// Whether the dataset has no points.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Finds a signal (or the axis) by name, ignoring case.
    pub fn signal(&self, name: &str) -> Option<&Signal> {
        self.axis
            .iter()
            .chain(&self.signals)
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }
}
