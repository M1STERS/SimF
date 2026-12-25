//! The analyses of one output against one source: the DC transfer function (`.tf`) and
//! the noise (`.noise`). Both linearize the circuit at its operating point as an AC
//! analysis does (see [`super::ac`]).

use std::f64::consts::TAU;
use std::fmt;

use num_complex::Complex64;

use super::{FrequencySweep, Point, Simulator};
use crate::noise::NoiseSources;
use crate::{AcSolution, AnalysisKind, Dataset, Iteration, Signal, SignalKind, SimError};

/// The output of a [`TransferFunction`] or a [`Noise`] analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// `V(p)` or `V(p,n)`: the voltage of a node, against ground or another node.
    Voltage {
        /// The node.
        p: String,
        /// The node it is measured against; ground if `None`.
        n: Option<String>,
    },
    /// `I(V1)`: the current through a voltage source (or any device with a branch
    /// current, such as an inductor).
    Current(String),
}

impl fmt::Display for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Output::Voltage { p, n: None } => write!(f, "V({p})"),
            Output::Voltage { p, n: Some(n) } => write!(f, "V({p},{n})"),
            Output::Current(device) => write!(f, "I({device})"),
        }
    }
}

impl Output {
    fn quantity(&self) -> SignalKind {
        match self {
            Output::Voltage { .. } => SignalKind::Voltage,
            Output::Current(_) => SignalKind::Current,
        }
    }
}

/// A DC small-signal transfer function (`.tf OUT SRC`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferFunction {
    /// The output.
    pub output: Output,
    /// Name of the independent source that is the input.
    pub source: String,
}

/// A noise analysis (`.noise OUT SRC frequencies`).
#[derive(Debug, Clone, PartialEq)]
pub struct Noise {
    /// The output.
    pub output: Output,
    /// Name of the independent source the noise is referred to, as input noise.
    pub source: String,
    /// The frequencies.
    pub frequencies: FrequencySweep,
}

/// A few entries of a vector of unknowns: rows and their factors.
type Entries = Vec<(usize, f64)>;

/// The kind of the ratio of two quantities.
fn ratio(output: SignalKind, input: SignalKind) -> SignalKind {
    match (output, input) {
        (SignalKind::Voltage, SignalKind::Current) => SignalKind::Resistance,
        (SignalKind::Current, SignalKind::Voltage) => SignalKind::Conductance,
        _ => SignalKind::Ratio,
    }
}

/// The kind of the noise of a quantity.
fn noise_of(quantity: SignalKind) -> SignalKind {
    match quantity {
        SignalKind::Current => SignalKind::CurrentNoise,
        _ => SignalKind::VoltageNoise,
    }
}

fn weighted(entries: &Entries, x: &[f64]) -> f64 {
    entries.iter().map(|&(row, factor)| factor * x[row]).sum()
}

impl Simulator {
    /// The rows of `output` and their factors: the output is their weighted sum.
    fn output_rows(&self, output: &Output) -> Result<Entries, SimError> {
        let node = |name: &String| {
            self.circuit
                .find_node(name)
                .map(|node| node.row())
                .ok_or_else(|| SimError::UnknownNode(name.clone()))
        };
        Ok(match output {
            Output::Voltage { p, n } => {
                let mut rows = Vec::new();
                rows.extend(node(p)?.map(|row| (row, 1.0)));
                if let Some(n) = n {
                    rows.extend(node(n)?.map(|row| (row, -1.0)));
                }
                rows
            }
            Output::Current(device) => {
                if self.circuit.device_index(device).is_none() {
                    return Err(SimError::UnknownDevice(device.clone()));
                }
                let name = format!("I({device})");
                let row = self
                    .unknowns
                    .iter()
                    .position(|u| {
                        u.kind == SignalKind::Current && u.name.eq_ignore_ascii_case(&name)
                    })
                    .ok_or_else(|| SimError::NoBranchCurrent(device.clone()))?;
                vec![(row, 1.0)]
            }
        })
    }

    /// The name of the source `name` as the netlist writes it, what it imposes, and what
    /// one unit of it adds to the equations' right-hand side.
    fn input_source(&mut self, name: &str) -> Result<(String, SignalKind, Entries), SimError> {
        let index = self
            .circuit
            .device_index(name)
            .ok_or_else(|| SimError::UnknownDevice(name.to_string()))?;
        let device = &mut self.circuit.devices_mut()[index];
        let name = device.name().to_string();
        let source = device
            .as_source_mut()
            .ok_or_else(|| SimError::NotASource(name.clone()))?;
        let stimulus = source
            .unit_stimulus()
            .into_iter()
            .filter_map(|(row, value)| Some((row?, value)))
            .collect();
        Ok((name, source.quantity(), stimulus))
    }

    /// Finds the DC transfer function from a source to an output at the operating point
    /// (`.tf`), the resistance the source sees and the resistance at the output. The
    /// results are one point with three signals:
    ///
    /// - `Transfer_function`: the change of the output for a small change of the source,
    ///   divided by it;
    /// - `<source>#Input_impedance`: the resistance of the circuit between the source's
    ///   terminals, infinite if it draws no current from it;
    /// - `output_impedance_at_<output>`: the resistance between the output's nodes with
    ///   the independent sources at zero (voltage sources shorted, current sources
    ///   open); for a current output, the resistance in series with that branch.
    pub fn transfer_function(&mut self, tf: &TransferFunction) -> Result<Dataset, SimError> {
        let result = self.run_transfer_function(tf);
        self.finish(result)
    }

    fn run_transfer_function(&mut self, tf: &TransferFunction) -> Result<Dataset, SimError> {
        let output = self.output_rows(&tf.output)?;
        let (source, quantity, stimulus) = self.input_source(&tf.source)?;
        const ANALYSIS: &str = "operating point of the transfer function";
        self.settled_operating_point(ANALYSIS)?;
        self.factor()?;
        let mut response = |right: &Entries| -> Result<Vec<f64>, SimError> {
            self.system.rhs.fill(0.0);
            for &(row, value) in right {
                self.system.rhs[row] += value;
            }
            let mut x = self.system.rhs.clone();
            self.solve(&mut x).map_err(|e| self.solver_error(e))?;
            if self.badly_scaled {
                self.refine(&mut x);
            }
            Ok(x)
        };

        // The response to one unit of the source. Its own effect gives what it sees: the
        // voltage across a current source of 1 A, or the current a source of 1 V gives.
        let x = response(&stimulus)?;
        let gain = weighted(&output, &x);
        let seen = weighted(&stimulus, &x);
        let input = resistance(quantity, seen);

        // The response to one unit at the output: 1 A into its nodes, or 1 V in series
        // with its branch.
        let own = weighted(&output, &response(&output)?);
        let out_quantity = tf.output.quantity();
        // A voltage output is driven by a current, and a current output by a voltage.
        let output_resistance = match out_quantity {
            SignalKind::Current => resistance(SignalKind::Voltage, own),
            _ => resistance(SignalKind::Current, own),
        };

        let signal = |name: String, kind, value| Signal {
            values: vec![value],
            ..Signal::new(name, kind)
        };
        self.report(1.0);
        Ok(Dataset {
            analysis: AnalysisKind::TransferFunction,
            axis: None,
            signals: vec![
                signal(
                    "Transfer_function".into(),
                    ratio(out_quantity, quantity),
                    gain,
                ),
                signal(
                    format!("{source}#Input_impedance"),
                    SignalKind::Resistance,
                    input,
                ),
                signal(
                    format!("output_impedance_at_{}", tf.output),
                    SignalKind::Resistance,
                    output_resistance,
                ),
            ],
            events: Vec::new(),
        })
    }

    /// Runs a noise analysis (`.noise`): the noise that the devices' resistances and
    /// currents give the output at each frequency.
    ///
    /// Every device reports its sources of noise at the operating point
    /// ([`Device::noise`](crate::Device::noise)); they are independent, so their powers
    /// add up at the output. The results are real [`Signal`]s, the densities in V/√Hz
    /// (or A/√Hz for a current); the axis is the frequency in hertz:
    ///
    /// - `V(onoise)`: the noise at the output, `I(onoise)` for a current output;
    /// - `V(inoise)`: that noise divided by the gain, the noise the source would need to
    ///   give the same output without the devices' (`I(inoise)` for a current source);
    /// - `gain`: the magnitude of the gain from the source to the output;
    /// - `V(R1)`, one for each device with noise (`I(R1)` for a current output): its part
    ///   of the noise at the output.
    ///
    /// [`total_noise`](crate::total_noise) gives the noise in the whole band.
    ///
    /// One solve per frequency gives the gain from every place of the circuit to the
    /// output at once: with `A·x = b`, an output `c·x` is `y·b` with `Aᵀ·y = c`, the
    /// adjoint equations (Rohrer, Nagel, Meyer and Weber, "Computationally efficient
    /// electronic-circuit noise calculations", IEEE JSSC SC-6, 1971).
    pub fn noise(&mut self, noise: &Noise) -> Result<Dataset, SimError> {
        let result = self.run_noise(noise);
        self.finish(result)
    }

    fn run_noise(&mut self, noise: &Noise) -> Result<Dataset, SimError> {
        let frequencies = noise.frequencies.frequencies()?;
        let output = self.output_rows(&noise.output)?;
        let (_, quantity, stimulus) = self.input_source(&noise.source)?;
        const ANALYSIS: &str = "operating point of the noise analysis";
        let op = self.settled_operating_point(ANALYSIS)?;
        let conductances = self.system.values.clone();
        let mut reactive = vec![0.0; conductances.len()];
        let mut unused = vec![Complex64::new(0.0, 0.0); self.system.size];
        self.load_ac(&op, &mut reactive, &mut unused);

        // The devices that have noise, and their sources.
        let ctx = self.ac_context(&op);
        let mut noisy: Vec<(String, NoiseSources)> = Vec::new();
        for device in self.circuit.devices() {
            let mut sources = NoiseSources::default();
            device.noise(&ctx, &mut sources);
            if !sources.is_empty() {
                noisy.push((device.name().to_string(), sources));
            }
        }

        let out_quantity = noise.output.quantity();
        let letter = |quantity| match quantity {
            SignalKind::Current => 'I',
            _ => 'V',
        };
        let out_letter = letter(out_quantity);
        let density = noise_of(out_quantity);
        let mut signals = vec![
            Signal::new(format!("{out_letter}(onoise)"), density),
            Signal::new(format!("{}(inoise)", letter(quantity)), noise_of(quantity)),
            Signal::new("gain", ratio(out_quantity, quantity)),
        ];
        signals.extend(
            noisy
                .iter()
                .map(|(name, _)| Signal::new(format!("{out_letter}({name})"), density)),
        );

        let transposed: Vec<(usize, usize)> = self
            .system
            .pattern
            .iter()
            .map(|&(row, col)| (col, row))
            .collect();
        let mut solver = self.ac_solver(&transposed)?;
        let mut matrix = vec![Complex64::new(0.0, 0.0); conductances.len()];
        let mut y = vec![Complex64::new(0.0, 0.0); self.system.size];
        let count = frequencies.len();
        for (i, &frequency) in frequencies.iter().enumerate() {
            self.check_stop()?;
            let omega = TAU * frequency;
            for ((entry, &g), &c) in matrix.iter_mut().zip(&conductances).zip(&reactive) {
                *entry = Complex64::new(g, omega * c);
            }
            y.fill(Complex64::new(0.0, 0.0));
            for &(row, factor) in &output {
                y[row] += factor;
            }
            self.solve_ac(&mut solver, &matrix, &mut y)?;

            let gain = stimulus
                .iter()
                .map(|&(row, value)| y[row] * value)
                .sum::<Complex64>()
                .norm();
            let adjoint = AcSolution::new(&y);
            let mut total = 0.0;
            for ((_, sources), signal) in noisy.iter().zip(&mut signals[3..]) {
                let power = sources.at_output(adjoint, frequency);
                total += power;
                signal.values.push(power.sqrt());
            }
            let onoise = total.sqrt();
            signals[0].values.push(onoise);
            // Without gain, no noise of the source would give the output's.
            let inoise = if gain > 0.0 {
                onoise / gain
            } else {
                f64::INFINITY
            };
            signals[1].values.push(inoise);
            signals[2].values.push(gain);
            self.report((i + 1) as f64 / count as f64);
        }
        Ok(Dataset {
            analysis: AnalysisKind::Noise,
            axis: Some(Signal {
                values: frequencies,
                ..Signal::new("frequency", SignalKind::Frequency)
            }),
            signals,
            events: Vec::new(),
        })
    }

    /// The operating point with its states settled, and the equations of the circuit
    /// linearized exactly there: Newton's last linearization was around the iterate
    /// before it.
    pub(super) fn settled_operating_point(&mut self, analysis: &str) -> Result<Vec<f64>, SimError> {
        self.require_dc_path()?;
        self.start_analysis()?;
        let mut op = vec![0.0; self.system.size];
        self.solve_dc(&mut op, &Point::DC, analysis)?;
        self.settle(&mut op, &Point::DC, analysis)?;
        self.load(&op, &Point::DC, Iteration::FromSolution);
        Ok(op)
    }
}

/// The resistance that a unit of `drive` finds, whose own effect is `seen`: the voltage
/// across 1 A, or 1 V over the current it gives. A source of voltage drives a current
/// that its branch counts as negative.
fn resistance(drive: SignalKind, seen: f64) -> f64 {
    match drive {
        SignalKind::Current => seen,
        _ if seen == 0.0 => f64::INFINITY,
        _ => -1.0 / seen,
    }
}
