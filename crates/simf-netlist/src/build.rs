use simf_core::elements::{
    Capacitor, Cccs, Ccvs, CurrentSource, Inductor, MutualInductance, Resistor, Vccs, Vcvs,
    VoltageSource,
};
use simf_core::{Circuit, Dataset, Device, IntegrationMethod, SimError, SimOptions, Simulator};

use crate::ast::{AnalysisCommand, ElementKind, InitialTarget, Netlist};
use crate::value::parse_value;

/// Every inductor gets this series resistance unless the netlist sets `Rser`
/// or the inductor is coupled by a `K` statement.
pub const DEFAULT_INDUCTOR_RSER: f64 = 1e-3;

/// An element that parsed fine but is invalid, such as a zero-ohm resistor or a
/// duplicate name.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("line {line}: {source}")]
pub struct BuildError {
    /// Line of the offending element.
    pub line: usize,
    /// What is wrong.
    pub source: SimError,
}

/// Why [`simulate`] failed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RunError {
    /// An element could not be built.
    #[error(transparent)]
    Build(#[from] BuildError),
    /// There is nothing to run.
    #[error("the netlist has no analysis command; add `.op`, `.dc` or `.tran`")]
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
    #[error("line {line}: {source}")]
    Analysis {
        /// Line of the analysis command.
        line: usize,
        /// Why it failed.
        source: SimError,
    },
}

/// The results of [`simulate`].
#[derive(Debug, Clone, PartialEq)]
pub struct Simulation {
    /// One dataset per analysis, in file order.
    pub datasets: Vec<Dataset>,
    /// Problems that did not stop the simulation, such as nodes that only capacitors
    /// connect.
    pub warnings: Vec<String>,
}

impl Netlist {
    /// Creates the circuit described by the elements.
    pub fn build(&self) -> Result<Circuit, BuildError> {
        let mut circuit = Circuit::new();
        for element in &self.elements {
            let device = self.build_device(&mut circuit, &element.name, &element.kind);
            device
                .and_then(|d| circuit.add_boxed(d))
                .map_err(|source| BuildError {
                    line: element.line,
                    source,
                })?;
        }
        Ok(circuit)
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
                "method" => {
                    let method = entry.value.as_deref().unwrap_or_default();
                    options.method = match method.to_ascii_lowercase().as_str() {
                        // The "modified trapezoidal" rule is closest to plain trapezoidal.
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

    /// The `K` statement that couples `inductor`, if any.
    fn is_coupled(&self, inductor: &str) -> bool {
        self.elements.iter().any(|e| {
            matches!(&e.kind, ElementKind::Coupling { inductors, .. }
                if inductors.iter().any(|l| l.eq_ignore_ascii_case(inductor)))
        })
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
                let rser = rser.unwrap_or(if self.is_coupled(name) {
                    0.0
                } else {
                    DEFAULT_INDUCTOR_RSER
                });
                let l = Inductor::new(name, node(p), node(n), *inductance)?
                    .with_series_resistance(rser)?;
                Box::new(match self.initial_current_of(name).or(*ic) {
                    Some(i) => l.with_initial_current(i)?,
                    None => l,
                })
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
                value.clone(),
            )?),
            ElementKind::CurrentSource { p, n, value } => Box::new(CurrentSource::with_value(
                name,
                node(p),
                node(n),
                value.clone(),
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
        })
    }

    /// Checks that every `.ic I(...)` names an inductor.
    fn check_initial_currents(&self) -> Result<(), BuildError> {
        for ic in &self.initial_conditions {
            if let InitialTarget::Current(l) = &ic.target
                && self.inductance_of(l).is_none()
            {
                return Err(BuildError {
                    line: ic.line,
                    source: SimError::InvalidParameter {
                        device: l.clone(),
                        reason: "`.ic I(...)` can only set the current of an inductor".into(),
                    },
                });
            }
        }
        Ok(())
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
            };
            result.map_err(|source| RunError::Analysis {
                line: analysis.line,
                source,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(Simulation {
        datasets,
        warnings: simulator.warnings().to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use crate::{RunError, parse, simulate};
    use simf_core::{Dataset, IntegrationMethod};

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
    fn inductors_get_the_default_series_resistance() {
        // 1 V across an inductor without Rser: the default 1 mΩ gives 1000 A.
        let op = run("t\nV1 a 0 1\nL1 a 0 1m\n.op\n").remove(0);
        assert!((op.signal("I(L1)").unwrap().values[0] - 1000.0).abs() < 1e-9);
        // Rser=0 makes it ideal, and an ideal inductor across a source is a loop.
        let err = simulate(&parse("t\nV1 a 0 1\nL1 a 0 1m Rser=0\n.op\n").unwrap()).unwrap_err();
        assert!(matches!(err, RunError::Circuit(_)), "{err}");
        // Coupled inductors have no default resistance either.
        let err = simulate(
            &parse("t\nV1 a 0 1\nL1 a 0 1m\nL2 b 0 1m\nR2 b 0 1k\nK1 L1 L2 0.5\n.op\n").unwrap(),
        )
        .unwrap_err();
        assert!(matches!(err, RunError::Circuit(_)), "{err}");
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
    fn capacitor_only_nodes_produce_a_warning() {
        let sim =
            simulate(&parse("t\nV1 in 0 10\nC1 in mid 1\nC2 mid 0 3\n.op\n").unwrap()).unwrap();
        assert_eq!(sim.warnings.len(), 1);
        assert!((sim.datasets[0].signal("V(mid)").unwrap().values[0] - 2.0).abs() < 1e-12);
    }
}
