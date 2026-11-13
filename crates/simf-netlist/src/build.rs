use simf_core::elements::{
    Capacitor, Cccs, Ccvs, CurrentSource, Inductor, MutualInductance, PolyInputs, PolySource,
    Resistor, Vccs, Vcvs, VoltageSource,
};

use simf_core::{Circuit, Dataset, Device, IntegrationMethod, SimError, SimOptions, Simulator};
use simf_devices::{Bjt, Diode, MosGeometry, Mosfet, Switch, SwitchKind};

use crate::ast::{
    AnalysisCommand, ElementKind, InitialTarget, Netlist, PolyControls, PolyOutput, SwitchControl,
};
use crate::models::Models;
use crate::value::parse_value;
use crate::waveform::WaveformDefaults;

/// An element that parsed fine but is invalid, such as a zero-ohm resistor or a
/// duplicate name.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("line {line}: {error}")]
pub struct BuildError {
    /// Line of the offending element.
    pub line: usize,
    /// What is wrong.
    pub error: SimError,
}

/// Why [`simulate`] failed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RunError {
    /// An element could not be built.
    #[error(transparent)]
    Build(#[from] BuildError),
    /// There is nothing to run.
    #[error("the netlist has no analysis command; add `.op`, `.dc`, `.tran` or `.ac`")]
    NoAnalysis,
    /// An `.options` value could not be read.
    #[error("line {line}: option `{name}` needs {expected}")]
    InvalidOption {
        /// Line of the option.
        line: usize,
        /// Option name.
        name: String,
        /// What the option accepts.
        expected: String,
    },
    /// The circuit as a whole is invalid (floating nodes, source loops...).
    #[error("{0}")]
    Circuit(SimError),
    /// An analysis failed.
    #[error("line {line}: {error}")]
    Analysis {
        /// Line of the analysis command.
        line: usize,
        /// Why it failed.
        error: SimError,
    },
}

/// The results of [`simulate`].
#[derive(Debug, Clone, PartialEq)]
pub struct Simulation {
    /// One dataset per analysis, in file order.
    pub datasets: Vec<Dataset>,
    /// Things that did not stop the simulation but were probably not meant, such as an
    /// `ic=` that does not apply because `.tran` has no `uic`.
    pub warnings: Vec<String>,
}

impl Netlist {
    /// Creates the circuit described by the elements.
    pub fn build(&self) -> Result<Circuit, BuildError> {
        let defaults = self.waveform_defaults();
        let models = Models::read(&self.models)?;
        let mut circuit = Circuit::new();
        for element in &self.elements {
            let device = self.build_device(
                &mut circuit,
                &element.name,
                &element.kind,
                defaults,
                &models,
            );
            device
                .and_then(|d| circuit.add_boxed(d))
                .map_err(|error| BuildError {
                    line: element.line,
                    error,
                })?;
        }
        Ok(circuit)
    }

    /// The times SPICE3's waveform defaults come from: those of the first `.tran`.
    pub fn waveform_defaults(&self) -> WaveformDefaults {
        self.analyses
            .iter()
            .find_map(|a| match &a.command {
                AnalysisCommand::Tran(spec) => Some(WaveformDefaults::from_transient(spec)),
                _ => None,
            })
            .unwrap_or(WaveformDefaults::NO_TRANSIENT)
    }

    /// Numerical options set with `.options`. Options that only affect LTspice's output
    /// (such as `plotwinsize` or `numdgt`) are ignored.
    pub fn sim_options(&self) -> Result<SimOptions, RunError> {
        let mut options = SimOptions::default();
        for entry in &self.options {
            let invalid = |expected: &str| RunError::InvalidOption {
                line: entry.line,
                name: entry.name.clone(),
                expected: expected.into(),
            };
            let value = || {
                entry
                    .value
                    .as_deref()
                    .and_then(parse_value)
                    .filter(|v| *v > 0.0)
                    .ok_or_else(|| invalid("a positive number"))
            };
            match entry.name.as_str() {
                "reltol" => options.reltol = value()?,
                "abstol" => options.abstol = value()?,
                "vntol" => options.vntol = value()?,
                "gmin" => options.gmin = value()?,
                "trtol" => options.trtol = value()?,
                "chgtol" => options.chgtol = value()?,
                "itl1" => options.dc_max_iterations = value()?.round() as usize,
                "itl4" => options.tran_max_iterations = value()?.round() as usize,
                "rshunt" => options.rshunt = Some(value()?),
                "method" => {
                    let method = entry.value.as_deref().unwrap_or_default();
                    options.method = match method.to_ascii_lowercase().as_str() {
                        // LTspice's own "modified trapezoidal" is accepted so shared
                        // netlists run; it uses the trapezoidal rule, with a warning.
                        "trap" | "trapezoidal" | "modtrap" => IntegrationMethod::Trapezoidal,
                        "gear" => IntegrationMethod::Gear2,
                        "euler" | "be" => IntegrationMethod::BackwardEuler,
                        _ => return Err(invalid("one of trap, modtrap, gear or euler")),
                    };
                }
                _ => {}
            }
        }
        Ok(options)
    }

    /// The inductance of the inductor named `name`, if there is one.
    fn inductance_of(&self, name: &str) -> Option<f64> {
        self.elements.iter().find_map(|e| match &e.kind {
            ElementKind::Inductor { inductance, .. } if e.name.eq_ignore_ascii_case(name) => {
                Some(*inductance)
            }
            _ => None,
        })
    }

    /// The initial current `.ic I(name)=...` gives an inductor, if any (the last one
    /// wins).
    fn initial_current_of(&self, name: &str) -> Option<f64> {
        self.initial_conditions
            .iter()
            .rev()
            .find_map(|ic| match &ic.target {
                InitialTarget::Current(l) if l.eq_ignore_ascii_case(name) => Some(ic.value),
                _ => None,
            })
    }

    fn build_device(
        &self,
        circuit: &mut Circuit,
        name: &str,
        kind: &ElementKind,
        defaults: WaveformDefaults,
        models: &Models,
    ) -> Result<Box<dyn Device>, SimError> {
        let mut node = |n: &str| circuit.node(n);
        Ok(match kind {
            ElementKind::Resistor { p, n, resistance } => {
                Box::new(Resistor::new(name, node(p), node(n), *resistance)?)
            }
            ElementKind::Capacitor {
                p,
                n,
                capacitance,
                ic,
            } => {
                let c = Capacitor::new(name, node(p), node(n), *capacitance)?;
                Box::new(match ic {
                    Some(v) => c.with_initial_voltage(*v)?,
                    None => c,
                })
            }
            ElementKind::Inductor {
                p,
                n,
                inductance,
                ic,
                rser,
            } => {
                // Inductors are ideal unless the netlist gives a series resistance.
                let l = Inductor::new(name, node(p), node(n), *inductance)?
                    .with_series_resistance(rser.unwrap_or(0.0))?;
                Box::new(match self.initial_current_of(name).or(*ic) {
                    Some(i) => l.with_initial_current(i)?,
                    None => l,
                })
            }
            ElementKind::Diode {
                p,
                n,
                model,
                area,
                off,
            } => {
                let parameters = models.diode(name, model)?;
                let diode = Diode::new(name, node(p), node(n), parameters, *area)?;
                Box::new(if *off { diode.off() } else { diode })
            }
            ElementKind::Bjt { fields, area, off } => {
                let (nodes, model, extra) = split_bjt_fields(name, fields, models)?;
                let area = match (extra, area) {
                    (None, None) => 1.0,
                    (None, Some(area)) => *area,
                    (Some(text), None) => {
                        parse_value(text).ok_or_else(|| SimError::InvalidParameter {
                            device: name.to_string(),
                            reason: format!(
                                "expected an area factor after the model, found `{text}`"
                            ),
                        })?
                    }
                    (Some(_), Some(_)) => {
                        return Err(SimError::InvalidParameter {
                            device: name.to_string(),
                            reason: "the area is given twice".into(),
                        });
                    }
                };
                let terminals = (node(&nodes[0]), node(&nodes[1]), node(&nodes[2]));
                let substrate = nodes.get(3).map(|s| node(s));
                let bjt = Bjt::new(name, terminals, substrate, models.bjt(name, model)?, area)?;
                Box::new(if *off { bjt.off() } else { bjt })
            }
            ElementKind::Mosfet {
                nodes,
                model,
                geometry,
                off,
            } => {
                let mut g = MosGeometry::default();
                for (key, value) in geometry {
                    let field = match key.as_str() {
                        "l" => &mut g.l,
                        "w" => &mut g.w,
                        "ad" => &mut g.ad,
                        "as" => &mut g.r#as,
                        "pd" => &mut g.pd,
                        "ps" => &mut g.ps,
                        "nrd" => &mut g.nrd,
                        "nrs" => &mut g.nrs,
                        other => {
                            return Err(SimError::InvalidParameter {
                                device: name.to_string(),
                                reason: format!("`{other}` is not a MOSFET instance parameter"),
                            });
                        }
                    };
                    *field = *value;
                }
                let terminals = (
                    node(&nodes[0]),
                    node(&nodes[1]),
                    node(&nodes[2]),
                    node(&nodes[3]),
                );
                let mosfet = Mosfet::new(name, terminals, models.mosfet(name, model)?, &g)?;
                Box::new(if *off { mosfet.off() } else { mosfet })
            }
            ElementKind::Switch {
                p,
                n,
                control,
                model,
                on,
            } => {
                let switch = match control {
                    SwitchControl::Voltage { p: cp, n: cn } => Switch::voltage_controlled(
                        name,
                        (node(p), node(n)),
                        (node(cp), node(cn)),
                        models.switch(name, model, SwitchKind::Voltage)?,
                    )?,
                    SwitchControl::Current(source) => Switch::current_controlled(
                        name,
                        (node(p), node(n)),
                        source,
                        models.switch(name, model, SwitchKind::Current)?,
                    )?,
                };
                Box::new(if *on { switch.initially_on() } else { switch })
            }
            ElementKind::Coupling { inductors, k } => {
                let resolved = inductors
                    .iter()
                    .map(|l| {
                        self.inductance_of(l)
                            .map(|value| (l.clone(), value))
                            .ok_or_else(|| SimError::InvalidParameter {
                                device: name.to_string(),
                                reason: format!("`{l}` is not an inductor in this netlist"),
                            })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Box::new(MutualInductance::new(name, resolved, *k)?)
            }
            ElementKind::VoltageSource { p, n, value } => Box::new(VoltageSource::with_value(
                name,
                node(p),
                node(n),
                value.resolve(defaults),
            )?),
            ElementKind::CurrentSource { p, n, value } => Box::new(CurrentSource::with_value(
                name,
                node(p),
                node(n),
                value.resolve(defaults),
            )?),
            ElementKind::Vcvs { p, n, cp, cn, gain } => Box::new(Vcvs::new(
                name,
                (node(p), node(n)),
                (node(cp), node(cn)),
                *gain,
            )?),
            ElementKind::Vccs { p, n, cp, cn, gm } => Box::new(Vccs::new(
                name,
                (node(p), node(n)),
                (node(cp), node(cn)),
                *gm,
            )?),
            ElementKind::Cccs {
                p,
                n,
                control,
                gain,
            } => Box::new(Cccs::new(name, (node(p), node(n)), control, *gain)?),
            ElementKind::Ccvs {
                p,
                n,
                control,
                transresistance,
            } => Box::new(Ccvs::new(
                name,
                (node(p), node(n)),
                control,
                *transresistance,
            )?),
            ElementKind::Poly {
                p,
                n,
                output,
                controls,
                coefficients,
            } => {
                let inputs = match controls {
                    PolyControls::Voltages(pairs) => PolyInputs::Voltages(
                        pairs.iter().map(|(cp, cn)| (node(cp), node(cn))).collect(),
                    ),
                    PolyControls::Currents(sources) => PolyInputs::Currents(sources.clone()),
                };
                let output = match output {
                    PolyOutput::Voltage => simf_core::elements::PolyOutput::Voltage,
                    PolyOutput::Current => simf_core::elements::PolyOutput::Current,
                };
                // As in SPICE2, a single coefficient of a one-dimensional polynomial is
                // the linear term, so `POLY(1)` can write a plain gain.
                let linear;
                let coefficients = match (controls.len(), &coefficients[..]) {
                    (1, [gain]) => {
                        linear = [0.0, *gain];
                        &linear[..]
                    }
                    _ => &coefficients[..],
                };
                Box::new(PolySource::new(
                    name,
                    (node(p), node(n)),
                    output,
                    inputs,
                    coefficients,
                )?)
            }
        })
    }

    /// Things in the netlist that are valid but probably not what was meant.
    fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        // As in SPICE3, device initial conditions only apply with `uic`.
        let tran_without_uic = self
            .analyses
            .iter()
            .any(|a| matches!(&a.command, AnalysisCommand::Tran(spec) if !spec.uic));
        if tran_without_uic {
            for element in &self.elements {
                let what = match &element.kind {
                    ElementKind::Capacitor { ic: Some(_), .. } => "ic=",
                    ElementKind::Inductor { ic, .. }
                        if ic.is_some() || self.initial_current_of(&element.name).is_some() =>
                    {
                        if ic.is_some() { "ic=" } else { "`.ic I(...)`" }
                    }
                    _ => continue,
                };
                warnings.push(format!(
                    "`{}`: {what} only applies to a `.tran` with `uic`, so it is ignored and the transient starts from the operating point; use `.ic V(node)=...` or add `uic`",
                    element.name
                ));
            }
        }
        // An AC analysis applies only the sources' AC values.
        let has_stimulus = self.elements.iter().any(|element| {
            matches!(
                &element.kind,
                ElementKind::VoltageSource { value, .. } | ElementKind::CurrentSource { value, .. }
                    if value.ac.is_some()
            )
        });
        if !has_stimulus {
            for analysis in &self.analyses {
                if matches!(analysis.command, AnalysisCommand::Ac(_)) {
                    warnings.push(format!(
                        "line {}: no source has an `AC` value, so every result of `.ac` is zero; add one to the input source, such as `V1 in 0 AC 1`",
                        analysis.line
                    ));
                }
            }
        }
        for entry in &self.options {
            if entry.name == "method"
                && entry
                    .value
                    .as_deref()
                    .is_some_and(|m| m.eq_ignore_ascii_case("modtrap"))
            {
                warnings.push(format!(
                    "line {}: `method=modtrap` is LTspice's own integration method; SimF uses the trapezoidal rule",
                    entry.line
                ));
            }
        }
        warnings
    }

    /// Checks that every `.ic I(...)` names an inductor.
    fn check_initial_currents(&self) -> Result<(), BuildError> {
        for ic in &self.initial_conditions {
            if let InitialTarget::Current(l) = &ic.target
                && self.inductance_of(l).is_none()
            {
                return Err(BuildError {
                    line: ic.line,
                    error: SimError::InvalidParameter {
                        device: l.clone(),
                        reason: "`.ic I(...)` can only set the current of an inductor".into(),
                    },
                });
            }
        }
        Ok(())
    }
}

/// Splits the fields of `Qname c b e [s] model [area]` into the nodes, the model name
/// and the area text. As in SPICE3, the fourth field is the model if a BJT `.model` has
/// that name, and the substrate node otherwise.
fn split_bjt_fields<'a>(
    name: &str,
    fields: &'a [String],
    models: &Models,
) -> Result<(&'a [String], &'a str, Option<&'a str>), SimError> {
    let substrate = match fields.get(4) {
        _ if models.is_bjt(&fields[3]) => false,
        Some(fifth) => models.is_bjt(fifth) || parse_value(fifth).is_none(),
        None => false,
    };
    let nodes = if substrate { 4 } else { 3 };
    let model = &fields[nodes];
    match &fields[nodes + 1..] {
        [] => Ok((&fields[..nodes], model, None)),
        [area] => Ok((&fields[..nodes], model, Some(area))),
        [_, extra, ..] => Err(SimError::InvalidParameter {
            device: name.to_string(),
            reason: format!(
                "unexpected `{extra}`; expected `Qname c b e [substrate] model [area] [off]`"
            ),
        }),
    }
}

/// Builds the circuit and runs every analysis in file order.
pub fn simulate(netlist: &Netlist) -> Result<Simulation, RunError> {
    let circuit = netlist.build()?;
    netlist.check_initial_currents()?;
    if netlist.analyses.is_empty() {
        return Err(RunError::NoAnalysis);
    }
    let options = netlist.sim_options()?;
    let mut simulator = Simulator::with_options(circuit, options).map_err(RunError::Circuit)?;
    let nodesets: Vec<(String, f64)> = netlist
        .nodesets
        .iter()
        .filter_map(|n| match &n.target {
            InitialTarget::Voltage(node) => Some((node.clone(), n.value)),
            InitialTarget::Current(_) => None,
        })
        .collect();
    simulator.set_nodesets(&nodesets).map_err(|error| {
        let line = match &error {
            SimError::UnknownNode(node) => netlist.nodesets.iter().find(
                |n| matches!(&n.target, InitialTarget::Voltage(v) if v.eq_ignore_ascii_case(node)),
            ),
            _ => netlist.nodesets.first(),
        }
        .map_or(0, |n| n.line);
        RunError::Build(BuildError { line, error })
    })?;
    let initial_voltages: Vec<(String, f64)> = netlist
        .initial_conditions
        .iter()
        .filter_map(|ic| match &ic.target {
            InitialTarget::Voltage(node) => Some((node.clone(), ic.value)),
            InitialTarget::Current(_) => None,
        })
        .collect();
    let datasets = netlist
        .analyses
        .iter()
        .map(|analysis| {
            let result = match &analysis.command {
                AnalysisCommand::Op => simulator.op(),
                AnalysisCommand::Dc(sweep) => simulator.dc_sweep(sweep),
                AnalysisCommand::Tran(spec) => {
                    let mut spec = spec.clone();
                    spec.initial_voltages
                        .extend(initial_voltages.iter().cloned());
                    simulator.transient(&spec)
                }
                AnalysisCommand::Ac(sweep) => simulator.ac(sweep),
            };
            result.map_err(|error| RunError::Analysis {
                line: analysis.line,
                error,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Simulation {
        datasets,
        warnings: netlist.warnings(),
    })
}

#[cfg(test)]
mod tests {
    use crate::{RunError, parse, simulate};
    use simf_core::{Dataset, IntegrationMethod, SimError};

    fn run(source: &str) -> Vec<Dataset> {
        simulate(&parse(source).unwrap()).unwrap().datasets
    }

    #[test]
    fn element_errors_carry_the_line() {
        let netlist = parse("t\nV1 a 0 1\nR1 a 0 1k\nr1 a 0 2k\n.op\n").unwrap();
        let err = simulate(&netlist).unwrap_err();
        assert_eq!(
            err.to_string(),
            "line 4: device name `r1` is used more than once"
        );
    }

    #[test]
    fn zero_ohm_resistor() {
        let netlist = parse("t\nV1 a 0 1\nR1 a 0 0\n.op\n").unwrap();
        let err = simulate(&netlist).unwrap_err();
        assert!(
            matches!(err, RunError::Build(ref e) if e.line == 3),
            "{err}"
        );
    }

    #[test]
    fn missing_analysis() {
        let netlist = parse("t\nV1 a 0 1\nR1 a 0 1k\n").unwrap();
        assert_eq!(simulate(&netlist).unwrap_err(), RunError::NoAnalysis);
    }

    #[test]
    fn ac_analysis_of_a_netlist() {
        // An RC low-pass with its corner at 1 kHz, inside a subcircuit with parameters;
        // the sweep is an expression too.
        let source = "t
.param fc=1k
.subckt lowpass in out params: r=1k
R1 in out {r}
C1 out 0 {1/(2*pi*r*fc)}
.ends
V1 in 0 2 AC 1
X1 in out lowpass
.ac dec 1 {fc/10} {fc*10}
";
        let simulation = simulate(&parse(source).unwrap()).unwrap();
        assert!(simulation.warnings.is_empty(), "{:?}", simulation.warnings);
        let ds = &simulation.datasets[0];
        assert_eq!(ds.analysis, simf_core::AnalysisKind::Ac);
        let frequency = &ds.axis.as_ref().unwrap().values;
        assert_eq!(frequency.len(), 3);
        assert!((frequency[1] - 1e3).abs() < 1e-9, "{frequency:?}");
        // At the corner: 1/√2 at -45 degrees, whatever the DC value of the source.
        let out = ds.signal("V(out)").unwrap().complex(1);
        assert!((out.norm() - 0.5f64.sqrt()).abs() < 1e-12, "{out}");
        assert!((out.arg().to_degrees() + 45.0).abs() < 1e-9, "{out}");
        let current = ds.signal("I(X1:C1)").unwrap().complex(1);
        assert!(
            (current.norm() - 0.5f64.sqrt() / 1e3).abs() < 1e-15,
            "{current}"
        );

        // AC and other analyses in one netlist.
        let both = simulate(&parse(&format!("{source}.op\n")).unwrap()).unwrap();
        assert_eq!(both.datasets.len(), 2);
        assert_eq!(both.datasets[1].signal("V(out)").unwrap().values, vec![2.0]);
    }

    #[test]
    fn ac_without_a_stimulus_is_a_warning() {
        let simulation =
            simulate(&parse("t\nV1 in 0 1\nR1 in out 1k\nC1 out 0 1u\n.ac dec 1 1 10\n").unwrap())
                .unwrap();
        assert_eq!(simulation.warnings.len(), 1, "{:?}", simulation.warnings);
        assert!(
            simulation.warnings[0].starts_with("line 5: no source has an `AC` value"),
            "{:?}",
            simulation.warnings
        );
        let out = simulation.datasets[0].signal("V(out)").unwrap();
        assert!(out.values.iter().all(|&v| v == 0.0), "{out:?}");
    }

    #[test]
    fn ac_errors_carry_the_line() {
        for (source, expected) in [
            (
                "t\nV1 a 0 AC 1\nR1 a 0 1k\n.ac dec 10 0 1k\n",
                "line 4: invalid sweep: the start frequency must be positive, got 0 Hz",
            ),
            (
                "t\nV1 a 0 AC 1\nR1 a 0 1k\n.ac lin 5 1k 10\n",
                "line 4: invalid sweep: the stop frequency (10 Hz) is below the start frequency (1000 Hz)",
            ),
        ] {
            let err = simulate(&parse(source).unwrap()).unwrap_err();
            assert_eq!(err.to_string(), expected);
        }
        // A node only capacitors connect has no operating point to linearize around.
        let err =
            simulate(&parse("t\nV1 a 0 AC 1\nC1 a b 1u\nC2 b 0 1u\n.ac dec 1 1 10\n").unwrap())
                .unwrap_err();
        assert!(err.to_string().starts_with("line 5:"), "{err}");
        assert!(err.to_string().contains("`b`"), "{err}");
    }

    #[test]
    fn analysis_errors_carry_the_line() {
        let netlist = parse("t\nV1 a 0 1\nR1 a 0 1k\n.dc V2 0 1 1\n").unwrap();
        let err = simulate(&netlist).unwrap_err();
        assert_eq!(
            err.to_string(),
            "line 4: no device named `V2` in the circuit"
        );
    }

    #[test]
    fn floating_nodes() {
        let netlist = parse("t\nV1 a 0 1\nR1 a 0 1k\nR2 b c 1k\n.op\n").unwrap();
        let err = simulate(&netlist).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("nodes have no DC path to ground: b, c"),
            "{err}"
        );
    }

    #[test]
    fn options_are_applied() {
        let netlist = parse(
            "t\nV1 a 0 1\nR1 a 0 1k\n.options reltol=1e-6 numdgt=15 method=gear trtol=1\n.op\n",
        )
        .unwrap();
        let options = netlist.sim_options().unwrap();
        assert_eq!(options.reltol, 1e-6);
        assert_eq!(options.method, IntegrationMethod::Gear2);
        assert_eq!(options.trtol, 1.0);
        let bad = parse("t\n.options gmin=-1\n").unwrap();
        assert!(matches!(
            bad.sim_options(),
            Err(RunError::InvalidOption { line: 2, .. })
        ));
        let bad = parse("t\n.options method=magic\n").unwrap();
        assert!(
            bad.sim_options()
                .unwrap_err()
                .to_string()
                .contains("trap, modtrap, gear or euler")
        );
    }

    #[test]
    fn runs_every_analysis_in_order() {
        let results = run("t\nV1 in 0 10\nR1 in out 1k\nR2 out 0 3k\n.dc V1 0 4 1\n.op\n");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].len(), 5);
        assert_eq!(results[0].signal("V(out)").unwrap().values[4], 3.0);
        assert_eq!(results[1].signal("V(out)").unwrap().values, vec![7.5]);
    }

    #[test]
    fn inductors_are_ideal_unless_rser_is_given() {
        // An ideal inductor is a short at DC, so one across a source is a voltage loop.
        let err = simulate(&parse("t\nV1 a 0 1\nL1 a 0 1m\n.op\n").unwrap()).unwrap_err();
        assert!(
            matches!(err, RunError::Circuit(SimError::VoltageLoop { .. })),
            "{err}"
        );
        // With a series resistance it is a resistor at DC: 1 V across 1 mΩ is 1000 A.
        let op = run("t\nV1 a 0 1\nL1 a 0 1m Rser=1m\n.op\n").remove(0);
        assert!((op.signal("I(L1)").unwrap().values[0] - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn coupling_must_name_inductors() {
        let err =
            simulate(&parse("t\nV1 a 0 1\nL1 a 0 1m\nK1 L1 L7 0.5\n.op\n").unwrap()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "line 4: invalid value for `K1`: `L7` is not an inductor in this netlist"
        );
        let err =
            simulate(&parse("t\nV1 a 0 1\nR1 a 0 1\n.ic I(R1)=1\n.op\n").unwrap()).unwrap_err();
        assert!(err.to_string().starts_with("line 4:"), "{err}");
    }

    #[test]
    fn transient_with_initial_conditions() {
        let results =
            run("t\nV1 in 0 5\nR1 in out 1k\nC1 out 0 1u\n.ic V(out)=2\n.tran 0 5m 0 10u\n.op\n");
        let tran = &results[0];
        assert_eq!(tran.signal("V(out)").unwrap().values[0], 2.0);
        let last = *tran.signal("V(out)").unwrap().values.last().unwrap();
        assert!((last - (5.0 - 3.0 * (-5.0f64).exp())).abs() < 1e-3);
        // `.ic` only affects the transient.
        assert!((results[1].signal("V(out)").unwrap().values[0] - 5.0).abs() < 1e-9);
    }

    #[test]
    fn capacitor_only_nodes_need_uic_or_rshunt() {
        let caps = "t\nV1 in 0 10\nC1 in mid 1\nC2 mid 0 3\n";
        let err = simulate(&parse(&format!("{caps}.op\n")).unwrap()).unwrap_err();
        assert!(
            matches!(&err, RunError::Analysis { line: 5, error: SimError::NoDcPath { nodes } }
                if nodes == &["mid"]),
            "{err}"
        );
        // A transient with uic needs no DC solution.
        let tran = run(&format!("{caps}.tran 0 1m 0 10u uic\n")).remove(0);
        let mid = &tran.signal("V(mid)").unwrap().values;
        assert!((mid.last().unwrap() - 2.5).abs() < 1e-9, "{mid:?}");
        // rshunt ties every node to ground.
        let op = run(&format!("{caps}.options rshunt=1g\n.op\n")).remove(0);
        assert_eq!(op.signal("V(mid)").unwrap().values, vec![0.0]);
        let err =
            simulate(&parse(&format!("{caps}.options rshunt=0\n.op\n")).unwrap()).unwrap_err();
        assert!(matches!(err, RunError::InvalidOption { .. }), "{err}");
    }

    #[test]
    fn initial_conditions_without_uic_produce_warnings() {
        let circuit = "t\nV1 in 0 5\nR1 in a 1k\nC1 a 0 1u ic=2\nL1 a b 1m ic=1m\nR2 b 0 1\nL2 a c 1m\nR3 c 0 1\n.ic I(L2)=1m\n";
        let sim = simulate(&parse(&format!("{circuit}.tran 0 1m\n")).unwrap()).unwrap();
        assert_eq!(sim.warnings.len(), 3, "{:?}", sim.warnings);
        assert!(sim.warnings[0].starts_with("`C1`: ic= only applies"));
        assert!(sim.warnings[1].starts_with("`L1`: ic= only applies"));
        assert!(sim.warnings[2].starts_with("`L2`: `.ic I(...)` only applies"));
        // With uic they apply, and there is nothing to warn about.
        let sim = simulate(&parse(&format!("{circuit}.tran 0 1m uic\n")).unwrap()).unwrap();
        assert!(sim.warnings.is_empty(), "{:?}", sim.warnings);
    }

    #[test]
    fn waveform_defaults_come_from_the_tran_line() {
        // PULSE(0 1): SPICE3 rises over tstep (10 µs) and stays up for tstop.
        let tran = run("t\nV1 a 0 PULSE(0 1)\nR1 a 0 1\n.tran 10u 1m\n").remove(0);
        let time = &tran.axis.as_ref().unwrap().values;
        let v = &tran.signal("V(a)").unwrap().values;
        let corner = time
            .iter()
            .position(|&t| t == 10e-6)
            .expect("a step ends on TR");
        assert_eq!(v[corner], 1.0);
        assert!(v[..corner].iter().all(|&x| x < 1.0));
        assert_eq!(*v.last().unwrap(), 1.0);
        // Values that are still invalid point at the source's line.
        let err = simulate(&parse("t\nV1 a 0 PULSE(0 1 -1m)\nR1 a 0 1\n.tran 1m\n").unwrap())
            .unwrap_err();
        assert!(
            err.to_string().starts_with("line 2:") && err.to_string().contains("delay"),
            "{err}"
        );
    }

    #[test]
    fn diodes_use_their_model() {
        // 5 V through 1 kΩ into a diode: about 4.3 mA, with V(a) at the diode drop.
        let op = run(
            "t\nV1 in 0 5\nR1 in a 1k\nD1 a 0 dmod\n.model dmod D(Is=2.52n N=1.752 Rs=0.568 mfg=\"On Semi\")\n.op\n",
        )
        .remove(0);
        let (va, i) = (
            op.signal("V(a)").unwrap().values[0],
            op.signal("I(D1)").unwrap().values[0],
        );
        assert!(va > 0.5 && va < 0.8, "{va}");
        assert!((i - (5.0 - va) / 1e3).abs() < 1e-6 * i, "{i}");
        // Without a `.model`, `D` has SPICE3's defaults; area and `off` are accepted.
        let op = run("t\nV1 a 0 0.6\nD1 a 0 D 2 off\n.op\n").remove(0);
        // Area 2 doubles IS; gmin (1e-12 S) is across the junction.
        let expected = 2.0 * 1e-14 * ((0.6 / simf_devices::constants::THERMAL_VOLTAGE).exp() - 1.0)
            + 1e-12 * 0.6;
        let i = op.signal("I(D1)").unwrap().values[0];
        assert!((i - expected).abs() < 1e-9 * expected, "{i} vs {expected}");
    }

    #[test]
    fn bjts_find_their_model_and_substrate() {
        let src = |q: &str| {
            format!(
                "t\nVCC cc 0 5\nVB in 0 1\nRB in b 10k\nRC cc c 1k\nVS s 0 0\n{q}\n\
                 .model qn NPN(Is=1e-15 Bf=100 Vceo=40 Icrating=200m mfg=x)\n.op\n"
            )
        };
        let ic = |q: &str| {
            let ds = run(&src(q)).remove(0);
            ds.signal("Ic(Q1)").unwrap().values[0]
        };
        let base = ic("Q1 c b 0 qn");
        assert!(base > 1e-4 && base < 1e-2, "{base}");
        // A substrate node: same result (no CJS), and Is is reported.
        let ds = run(&src("Q1 c b 0 s qn")).remove(0);
        assert!((ds.signal("Ic(Q1)").unwrap().values[0] - base).abs() < 1e-9 * base);
        assert_eq!(ds.signal("Is(Q1)").unwrap().values[0], 0.0);
        // Area 2 doubles IS: Vt·ln(2) = 18 mV less base-emitter voltage, so about 6 %
        // more base current through the 0.3 V across RB.
        let doubled = ic("Q1 c b 0 qn 2");
        assert!(
            doubled > 1.04 * base && doubled < 1.08 * base,
            "{doubled} {base}"
        );
        assert_eq!(ic("Q1 c b 0 qn area=2"), doubled);
        let error = |q: &str| simulate(&parse(&src(q)).unwrap()).unwrap_err().to_string();
        assert!(error("Q1 c b 0 nomodel").contains("no NPN or PNP `.model nomodel`"));
        assert!(error("Q1 c b 0 nomodel 2").contains("no NPN or PNP `.model nomodel`"));
        assert!(error("Q1 c b 0 qn 2 3").contains("unexpected `3`"));
        assert!(error("Q1 c b 0 qn 2 area=2").contains("area is given twice"));
        let err = simulate(&parse("t\nQ1 c b 0 qn\n.model qn NPN(Rco=10)\n.op\n").unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("line 3:") && err.contains("`rco` is not a SPICE3"),
            "{err}"
        );
    }

    #[test]
    fn switches_use_their_model() {
        // 2.5 V is inside the band: `on` decides. W1 sees -1 mA through V3 (on above -2 mA).
        let ds = run(
            "t\nV1 c 0 2.5\nV2 in 0 1\nR1 in a 990\nS1 a 0 c 0 smod\nR2 in b 990\n\
             S2 b 0 c 0 smod on\nV3 d 0 1\nR3 d 0 1k\nR4 in e 990\nW1 e 0 V3 wmod\n\
             .model smod SW(Ron=10 Roff=1Meg Vt=2.5 Vh=0.5)\n.model wmod CSW(Ron=10 It=-2m)\n.op\n",
        )
        .remove(0);
        let v = |n: &str| ds.signal(n).unwrap().values[0];
        assert!((v("V(a)") - 1e6 / (1e6 + 990.0)).abs() < 1e-9);
        assert!((v("V(b)") - 0.01).abs() < 1e-9);
        assert!((v("V(e)") - 0.01).abs() < 1e-9);
        assert!((v("I(S2)") - 1e-3).abs() < 1e-12);
        // ROFF defaults to 1/gmin.
        let ds = run("t\nV1 c 0 0\nV2 in 0 1\nR1 in a 1\nS1 a 0 c 0 smod\n.model smod SW\n.op\n")
            .remove(0);
        assert!((ds.signal("I(S1)").unwrap().values[0] - 1e-12).abs() < 1e-20);
    }

    #[test]
    fn switch_model_errors() {
        let error = |src: &str| simulate(&parse(src).unwrap()).unwrap_err().to_string();
        let err = error("t\nV1 c 0 1\nS1 c 0 c 0 smod\n.model smod SW(Vh=-1)\n.op\n");
        assert!(
            err.starts_with("line 4:") && err.contains("smooth transition"),
            "{err}"
        );
        let err = error("t\nV1 c 0 1\nS1 c 0 c 0 smod\n.model smod SW(Lser=1n)\n.op\n");
        assert!(err.contains("`lser` is not a SPICE3"), "{err}");
        let err = error("t\nV1 c 0 1\nS1 c 0 c 0 wmod\n.model wmod CSW\n.op\n");
        assert!(
            err.contains("is a CSW model, but S1 needs a SW model"),
            "{err}"
        );
        let err = error("t\nV1 c 0 1\nW1 c 0 Vnone wmod\n.model wmod CSW\n.op\n");
        assert!(err.contains("Vnone"), "{err}");
    }

    #[test]
    fn diode_model_errors_point_at_the_model() {
        let error = |src: &str| simulate(&parse(src).unwrap()).unwrap_err().to_string();
        let err = error("t\nV1 a 0 1\nD1 a 0 dmod\n.model dmod D(Is=1n Ikf=1)\n.op\n");
        assert!(
            err.starts_with("line 4:") && err.contains("`ikf` is not a SPICE3 diode parameter"),
            "{err}"
        );
        let err = error("t\nV1 a 0 1\nD1 a 0 dmod\n.model dmod D(Is=-1n)\n.op\n");
        assert!(
            err.starts_with("line 4:") && err.contains("IS must be positive"),
            "{err}"
        );
        let err = error("t\nV1 a 0 1\nD1 a 0 dmod\n.model dmod D(Is=big)\n.op\n");
        assert!(err.contains("`is` needs a number"), "{err}");
        let err = error("t\nV1 a 0 1\nD1 a 0 nomodel\n.op\n");
        assert!(
            err.starts_with("line 3:") && err.contains("no D `.model nomodel`"),
            "{err}"
        );
        let err = error("t\nV1 a 0 1\nD1 a 0 smod\n.model smod sw\n.op\n");
        assert!(
            err.starts_with("line 3:")
                && err.contains("`.model smod` is a SW model, but D1 needs a D model"),
            "{err}"
        );
        let err = error("t\nV1 a 0 1\nD1 a 0 dmod\n.model dmod D\n.model DMOD D\n.op\n");
        assert!(
            err.starts_with("line 5:") && err.contains("more than once"),
            "{err}"
        );
    }

    #[test]
    fn nodesets_are_applied_and_checked() {
        let src = "t\nV1 in 0 5\nR1 in a 1k\nD1 a 0 D\n.nodeset V(a)=0.65\n.op\n";
        let op = run(src).remove(0);
        let without = run("t\nV1 in 0 5\nR1 in a 1k\nD1 a 0 D\n.op\n").remove(0);
        let (a, b) = (
            op.signal("V(a)").unwrap().values[0],
            without.signal("V(a)").unwrap().values[0],
        );
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
        let err =
            simulate(&parse("t\nV1 a 0 1\nR1 a 0 1\n.nodeset V(b)=1\n.op\n").unwrap()).unwrap_err();
        assert_eq!(err.to_string(), "line 4: no node named `b` in the circuit");
    }

    #[test]
    fn modtrap_runs_the_trapezoidal_rule_with_a_warning() {
        let netlist = parse("t\nV1 a 0 1\nR1 a 0 1\n.options method=modtrap\n.op\n").unwrap();
        assert_eq!(
            netlist.sim_options().unwrap().method,
            IntegrationMethod::Trapezoidal
        );
        let sim = simulate(&netlist).unwrap();
        assert_eq!(sim.warnings.len(), 1);
        assert!(sim.warnings[0].contains("modtrap"), "{:?}", sim.warnings);
    }

    #[test]
    fn polynomial_sources_are_built() {
        let op = run("t
V1 a 0 3
V2 b 0 5
R1 a 0 3k
R2 b 0 1k
* The midpoint of two voltages, as op-amp macromodels compute it.
E1 mid 0 POLY(2) (a,0) (b,0) 0 .5 .5
* A single coefficient of a one-dimensional polynomial is the gain.
E2 twice 0 POLY(1) (a,0) 2
G1 0 prod POLY(2) (a,0) (b,0) 0 0 0 0 1m
F1 0 sum POLY(2) V1 V2 0 1k 1k
H1 square 0 POLY(1) V2 0 0 1Meg
R3 mid 0 1k
R4 twice 0 1k
R5 prod 0 1k
R6 sum 0 1
R7 square 0 1k
.op
")
        .remove(0);
        let value = |name: &str| op.signal(name).unwrap().values[0];
        let close = |name: &str, expected: f64| {
            let actual = value(name);
            assert!(
                (actual - expected).abs() < 1e-9,
                "{name} = {actual}, expected {expected}"
            );
        };
        close("V(mid)", 4.0);
        close("V(twice)", 6.0);
        close("V(prod)", 15.0);
        // 1000 · (I(V1) + I(V2)) = 1000 · (-1 mA - 5 mA) into 1 Ω
        close("V(sum)", -6.0);
        close("V(square)", 25.0);
        close("I(G1)", 15e-3);

        let err = simulate(&parse("t\nV1 a 0 1\nF1 a 0 POLY(1) R9 1\n.op\n").unwrap()).unwrap_err();
        assert!(
            err.to_string().contains("`R9` is not a voltage source"),
            "{err}"
        );
    }
}
