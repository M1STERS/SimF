use simf_core::elements::{Cccs, Ccvs, CurrentSource, Resistor, Vccs, Vcvs, VoltageSource};
use simf_core::{Circuit, Dataset, Device, SimError, SimOptions, Simulator};

use crate::ast::{AnalysisCommand, ElementKind, Netlist};
use crate::value::parse_value;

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
    #[error("the netlist has no analysis command; add `.op` or `.dc`")]
    NoAnalysis,
    /// A numeric `.options` value could not be read.
    #[error("line {line}: option `{name}` needs a positive number")]
    InvalidOption {
        /// Line of the option.
        line: usize,
        /// Option name.
        name: String,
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

impl Netlist {
    /// Creates the circuit described by the elements.
    pub fn build(&self) -> Result<Circuit, BuildError> {
        let mut circuit = Circuit::new();
        for element in &self.elements {
            let device = build_device(&mut circuit, &element.name, &element.kind);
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
            let value = || {
                entry
                    .value
                    .as_deref()
                    .and_then(parse_value)
                    .filter(|v| *v > 0.0)
                    .ok_or_else(|| RunError::InvalidOption {
                        line: entry.line,
                        name: entry.name.clone(),
                    })
            };
            match entry.name.as_str() {
                "reltol" => options.reltol = value()?,
                "abstol" => options.abstol = value()?,
                "vntol" => options.vntol = value()?,
                "gmin" => options.gmin = value()?,
                "itl1" => options.dc_max_iterations = value()?.round() as usize,
                _ => {}
            }
        }
        Ok(options)
    }
}

fn build_device(
    circuit: &mut Circuit,
    name: &str,
    kind: &ElementKind,
) -> Result<Box<dyn Device>, SimError> {
    let mut node = |n: &str| circuit.node(n);
    Ok(match kind {
        ElementKind::Resistor { p, n, resistance } => {
            Box::new(Resistor::new(name, node(p), node(n), *resistance)?)
        }
        ElementKind::VoltageSource { p, n, dc } => {
            Box::new(VoltageSource::new(name, node(p), node(n), *dc)?)
        }
        ElementKind::CurrentSource { p, n, dc } => {
            Box::new(CurrentSource::new(name, node(p), node(n), *dc)?)
        }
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

/// Builds the circuit and runs every analysis in file order.
pub fn simulate(netlist: &Netlist) -> Result<Vec<Dataset>, RunError> {
    let circuit = netlist.build()?;
    if netlist.analyses.is_empty() {
        return Err(RunError::NoAnalysis);
    }
    let options = netlist.sim_options()?;
    let mut simulator = Simulator::with_options(circuit, options).map_err(RunError::Circuit)?;
    netlist
        .analyses
        .iter()
        .map(|analysis| {
            let result = match &analysis.command {
                AnalysisCommand::Op => simulator.op(),
                AnalysisCommand::Dc(sweep) => simulator.dc_sweep(sweep),
            };
            result.map_err(|source| RunError::Analysis {
                line: analysis.line,
                source,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{RunError, parse, simulate};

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
        let netlist =
            parse("t\nV1 a 0 1\nR1 a 0 1k\n.options reltol=1e-6 numdgt=15\n.op\n").unwrap();
        assert_eq!(netlist.sim_options().unwrap().reltol, 1e-6);
        let bad = parse("t\n.options gmin=-1\n").unwrap();
        assert!(matches!(
            bad.sim_options(),
            Err(RunError::InvalidOption { line: 2, .. })
        ));
    }

    #[test]
    fn runs_every_analysis_in_order() {
        let netlist =
            parse("t\nV1 in 0 10\nR1 in out 1k\nR2 out 0 3k\n.dc V1 0 4 1\n.op\n").unwrap();
        let results = simulate(&netlist).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].len(), 5);
        assert_eq!(results[0].signal("V(out)").unwrap().values[4], 3.0);
        assert_eq!(results[1].signal("V(out)").unwrap().values, vec![7.5]);
    }
}
