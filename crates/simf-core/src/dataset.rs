use num_complex::Complex64;

use crate::Event;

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
    /// Noise analysis (`.noise`).
    Noise,
    /// DC small-signal transfer function (`.tf`).
    TransferFunction,
}

impl AnalysisKind {
    /// The plot name LTspice uses for this analysis in `.raw` files.
    pub fn plot_name(self) -> &'static str {
        match self {
            AnalysisKind::OperatingPoint => "Operating Point",
            AnalysisKind::DcSweep => "DC transfer characteristic",
            AnalysisKind::Transient => "Transient Analysis",
            AnalysisKind::Ac => "AC Analysis",
            AnalysisKind::Noise => "Noise Spectral Density",
            AnalysisKind::TransferFunction => "Transfer Function",
        }
    }

    /// Whether its results are one point with no axis: an operating point, or a
    /// transfer function there.
    pub fn is_one_point(self) -> bool {
        matches!(
            self,
            AnalysisKind::OperatingPoint | AnalysisKind::TransferFunction
        )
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
    /// A number without a unit, such as a voltage gain.
    Ratio,
    /// Ohms.
    Resistance,
    /// Siemens.
    Conductance,
    /// The density of a noise voltage, in volts per square root of a hertz.
    VoltageNoise,
    /// The density of a noise current, in amperes per square root of a hertz.
    CurrentNoise,
}

impl SignalKind {
    /// The SI unit symbol.
    pub fn unit(self) -> &'static str {
        match self {
            SignalKind::Time => "s",
            SignalKind::Frequency => "Hz",
            SignalKind::Voltage => "V",
            SignalKind::Current => "A",
            SignalKind::Ratio => "",
            SignalKind::Resistance => "Ω",
            SignalKind::Conductance => "S",
            SignalKind::VoltageNoise => "V/√Hz",
            SignalKind::CurrentNoise => "A/√Hz",
        }
    }
}

/// One named result vector, such as `V(out)` or `I(R1)`.
///
/// The signals of an AC analysis are complex (phasors): `values` holds their real
/// parts and `imaginary` their imaginary parts. Every other analysis gives real
/// signals, with `imaginary` set to `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct Signal {
    /// The name, following LTspice conventions.
    pub name: String,
    /// What the values measure.
    pub kind: SignalKind,
    /// One value per point of the analysis: the real part, for a complex signal.
    pub values: Vec<f64>,
    /// The imaginary parts of a complex signal, one per point.
    pub imaginary: Option<Vec<f64>>,
}

impl Signal {
    /// Creates an empty real signal.
    pub fn new(name: impl Into<String>, kind: SignalKind) -> Self {
        Self {
            name: name.into(),
            kind,
            values: Vec::new(),
            imaginary: None,
        }
    }

    /// Creates an empty complex signal.
    pub fn new_complex(name: impl Into<String>, kind: SignalKind) -> Self {
        Self {
            imaginary: Some(Vec::new()),
            ..Self::new(name, kind)
        }
    }

    /// Whether the signal is complex.
    pub fn is_complex(&self) -> bool {
        self.imaginary.is_some()
    }

    /// The value at `point` as a complex number. A real signal has no imaginary part.
    ///
    /// # Panics
    /// If `point` is not below the number of points.
    pub fn complex(&self, point: usize) -> Complex64 {
        Complex64::new(
            self.values[point],
            self.imaginary
                .as_ref()
                .map_or(0.0, |imaginary| imaginary[point]),
        )
    }

    /// Appends a point to a complex signal.
    ///
    /// # Panics
    /// If the signal is real.
    pub fn push_complex(&mut self, value: Complex64) {
        self.values.push(value.re);
        self.imaginary
            .as_mut()
            .expect("push_complex needs a complex signal")
            .push(value.im);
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
    /// The dependent signals, all with the same length as the axis. In an AC analysis
    /// they are complex; the axis (the frequency) is real.
    pub signals: Vec<Signal>,
    /// The rules that fired during the analysis, in order (see
    /// [`Simulator::events`](crate::Simulator::events)). Empty for a circuit without
    /// rules, and for results read from a file.
    pub events: Vec<Event>,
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
