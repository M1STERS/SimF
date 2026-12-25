//! `.step`: running a netlist several times, with a parameter, a source or a model
//! parameter set to a different value in each run.
//!
//! The syntax is LTspice's:
//!
//! ```text
//! .step [lin|dec|oct] param NAME start stop step
//! .step param NAME list value ...
//! ```
//!
//! A source (`.step V1 ...`) or a model parameter (`.step NPN QN(BF) ...`) can take
//! the place of `param NAME`. Up to three `.step` lines nest; the first one changes
//! fastest, as in LTspice.

use rayon::prelude::*;
use simf_core::{DcSweep, Statistics};

use crate::ast::{AnalysisCommand, ElementKind, Netlist};
use crate::build::{Results, Run, RunError, RunSettings, Simulation, run_once};
use crate::elaborate::evaluate;
use crate::parser::{Line, ParseError};
use simf_expr::parse_value;

/// How many `.step` lines can nest.
pub(crate) const MAX_STEPS: usize = 3;

/// What a `.step` line changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepTarget {
    /// A parameter, which replaces any top-level `.param` of the same name:
    /// `.step param R ...`.
    Param(String),
    /// The DC value of an independent source: `.step V1 ...`.
    Source(String),
    /// A parameter of a `.model`: `.step NPN QN(BF) ...`.
    Model {
        /// The model's type, as written (`NPN`).
        kind: String,
        /// The model's name, as written (`QN`).
        model: String,
        /// The parameter, as written (`BF`).
        parameter: String,
    },
}

impl StepTarget {
    /// The name shown with each run: `R`, `V1` or `QN(BF)`.
    pub fn name(&self) -> String {
        match self {
            StepTarget::Param(name) | StepTarget::Source(name) => name.clone(),
            StepTarget::Model {
                model, parameter, ..
            } => format!("{model}({parameter})"),
        }
    }

    /// Whether two targets are the same thing (names ignore case).
    pub(crate) fn same_as(&self, other: &StepTarget) -> bool {
        match (self, other) {
            (StepTarget::Param(a), StepTarget::Param(b))
            | (StepTarget::Source(a), StepTarget::Source(b)) => a.eq_ignore_ascii_case(b),
            (
                StepTarget::Model {
                    model: a,
                    parameter: p,
                    ..
                },
                StepTarget::Model {
                    model: b,
                    parameter: q,
                    ..
                },
            ) => a.eq_ignore_ascii_case(b) && p.eq_ignore_ascii_case(q),
            _ => false,
        }
    }
}

/// One `.step` line.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// The line of the main netlist it is on.
    pub line: usize,
    /// What it changes.
    pub target: StepTarget,
    /// The values it takes, in order.
    pub values: Vec<f64>,
}

const FORM: &str = "expected `.step [lin|dec|oct] param NAME start stop step` or `.step param NAME list value ...`; a source or `TYPE MODEL(PARAMETER)` can take the place of `param NAME`";

#[derive(Clone, Copy)]
enum Scale {
    Lin,
    Dec,
    Oct,
}

/// Reads a `.step` line whose `{expressions}` have been replaced by their values.
pub(crate) fn parse_step(line: &Line) -> Result<Step, ParseError> {
    let malformed = || ParseError::new(line.number, FORM);
    let invalid =
        |reason: String| ParseError::new(line.number, format!("invalid `.step`: {reason}"));
    let t = &line.tokens[1..];
    let lower = |i: usize| t.get(i).map(|s| s.to_ascii_lowercase());

    let (scale, mut i) = match lower(0).as_deref() {
        Some("lin") => (Some(Scale::Lin), 1),
        Some("dec") => (Some(Scale::Dec), 1),
        Some("oct") => (Some(Scale::Oct), 1),
        _ => (None, 0),
    };
    let target = match lower(i).as_deref() {
        None => return Err(malformed()),
        Some("temp") => {
            return Err(ParseError::new(
                line.number,
                "`.step temp` is not supported: SimF does not model temperature yet",
            ));
        }
        Some("param") => {
            let name = t.get(i + 1).ok_or_else(malformed)?;
            i += 2;
            StepTarget::Param(name.clone())
        }
        Some(_) if t.get(i + 2).is_some_and(|s| s == "(") => {
            let (Some(model), Some(parameter), Some(")")) =
                (t.get(i + 1), t.get(i + 3), t.get(i + 4).map(String::as_str))
            else {
                return Err(malformed());
            };
            let target = StepTarget::Model {
                kind: t[i].clone(),
                model: model.clone(),
                parameter: parameter.clone(),
            };
            i += 5;
            target
        }
        Some(_) => {
            i += 1;
            StepTarget::Source(t[i - 1].clone())
        }
    };

    let number = |token: &String| {
        parse_value(token)
            .ok_or_else(|| ParseError::new(line.number, format!("`{token}` is not a number")))
    };
    let rest = &t[i..];
    let values = if rest.first().is_some_and(|s| s.eq_ignore_ascii_case("list")) {
        if scale.is_some() {
            return Err(invalid("a list takes no `lin`, `dec` or `oct`".into()));
        }
        if rest.len() < 2 {
            return Err(malformed());
        }
        rest[1..].iter().map(number).collect::<Result<_, _>>()?
    } else {
        let [start, stop, step] = rest else {
            return Err(malformed());
        };
        let (start, stop, step) = (number(start)?, number(stop)?, number(step)?);
        match scale {
            None | Some(Scale::Lin) => DcSweep {
                source: String::new(),
                start,
                stop,
                step,
            }
            .values()
            .map_err(|e| invalid(sweep_reason(&e.to_string())))?,
            Some(Scale::Dec) => {
                logarithmic("dec", "decade", 10.0, start, stop, step).map_err(invalid)?
            }
            Some(Scale::Oct) => {
                logarithmic("oct", "octave", 2.0, start, stop, step).map_err(invalid)?
            }
        }
    };
    Ok(Step {
        line: line.number,
        target,
        values,
    })
}

/// The reason in an error of [`DcSweep::values`], without its prefix.
fn sweep_reason(message: &str) -> String {
    message
        .split_once(": ")
        .map_or(message, |(_, reason)| reason)
        .to_string()
}

/// `points` values per factor of `base` from `start` towards `stop`, which is included
/// only when it is one of them. Each value is computed from `start` directly, so
/// rounding errors do not accumulate.
fn logarithmic(
    keyword: &str,
    unit: &str,
    base: f64,
    start: f64,
    stop: f64,
    points: f64,
) -> Result<Vec<f64>, String> {
    if !(start > 0.0 && stop > 0.0 && start.is_finite() && stop.is_finite()) {
        return Err(format!(
            "a `{keyword}` step needs positive start and stop values"
        ));
    }
    if !(points >= 1.0 && points.fract() == 0.0 && points <= 1e6) {
        return Err(format!(
            "the points per {unit} must be a whole number of at least 1"
        ));
    }
    // Allow a little rounding slack so that the stop value is included when it is one
    // of the steps.
    const SLACK: f64 = 1e-9;
    let steps = (stop / start).log(base).abs() * points;
    let count = (steps + SLACK).floor() as usize + 1;
    let direction = if stop >= start { 1.0 } else { -1.0 };
    Ok((0..count)
        .map(|k| start * base.powf(direction * k as f64 / points))
        .collect())
}

// ---------------------------------------------------------------------------------
// Running the steps
// ---------------------------------------------------------------------------------

/// Runs `netlist` once per combination of its step values, each run on its own
/// circuit, in parallel. The results are in step order and do not depend on the number
/// of threads: no run shares anything with another.
pub(crate) fn run(netlist: &Netlist, settings: &RunSettings) -> Result<Simulation, RunError> {
    // Said once, rather than by every run.
    if netlist.analyses.is_empty() {
        return Err(RunError::NoAnalysis);
    }
    check_targets(netlist)?;
    let combinations = combinations(&netlist.steps);
    let stopped = || settings.control.as_ref().is_some_and(|c| c.is_stopped());
    let one = |(run, values): (usize, &Vec<f64>)| -> Result<Results, RunError> {
        if stopped() {
            return Err(RunError::Stopped);
        }
        let result = apply(netlist, values, run as u64)
            .and_then(|stepped| run_once(&stepped, settings, false))
            .map_err(|error| match error {
                RunError::Stopped => RunError::Stopped,
                error => RunError::Stepped {
                    step: label(&named(&netlist.steps, values)),
                    error: Box::new(error),
                },
            });
        if let (Ok(_), Some(control)) = (&result, &settings.control) {
            control.run_done();
        }
        result
    };
    let results: Vec<Result<Results, RunError>> = match settings.jobs {
        None => combinations.par_iter().enumerate().map(one).collect(),
        Some(jobs) => rayon::ThreadPoolBuilder::new()
            .num_threads(jobs)
            .build()
            .map_err(|e| RunError::Threads(e.to_string()))?
            .install(|| combinations.par_iter().enumerate().map(one).collect()),
    };

    let mut simulation = Simulation {
        steps: netlist.steps.clone(),
        runs: Vec::with_capacity(results.len()),
        warnings: Vec::new(),
        statistics: Statistics::default(),
    };
    for (values, result) in combinations.iter().zip(results) {
        let (datasets, fourier, warnings, statistics) = result?;
        simulation.runs.push(Run {
            step: named(&netlist.steps, values),
            datasets,
            fourier,
        });
        for warning in warnings {
            if !simulation.warnings.contains(&warning) {
                simulation.warnings.push(warning);
            }
        }
        simulation.statistics += statistics;
    }
    Ok(simulation)
}

/// Every combination of step values, the first step changing fastest.
fn combinations(steps: &[Step]) -> Vec<Vec<f64>> {
    let total: usize = steps.iter().map(|s| s.values.len()).product();
    (0..total)
        .map(|mut index| {
            steps
                .iter()
                .map(|step| {
                    let value = step.values[index % step.values.len()];
                    index /= step.values.len();
                    value
                })
                .collect()
        })
        .collect()
}

fn named(steps: &[Step], values: &[f64]) -> Vec<(String, f64)> {
    steps
        .iter()
        .zip(values)
        .map(|(step, &value)| (step.target.name(), value))
        .collect()
}

/// Step values as `r=1000 vcc=5`. Values from 1e-3 to 1e6 are written in full, others
/// with an exponent; either way, they read back exactly.
pub(crate) fn label(step: &[(String, f64)]) -> String {
    step.iter()
        .map(|(name, value)| {
            let magnitude = value.abs();
            if magnitude == 0.0 || (1e-3..1e6).contains(&magnitude) {
                format!("{name}={value}")
            } else {
                format!("{name}={value:e}")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Checks, before anything runs, that every stepped source and model exists and can be
/// stepped.
fn check_targets(netlist: &Netlist) -> Result<(), RunError> {
    for step in &netlist.steps {
        let invalid = |target: String, reason: String| RunError::InvalidStep {
            line: step.line,
            target,
            reason,
        };
        match &step.target {
            StepTarget::Param(name) => {
                if netlist.source.is_none() {
                    return Err(invalid(
                        format!("param {name}"),
                        "a parameter can only be stepped in a netlist read from text".into(),
                    ));
                }
            }
            StepTarget::Source(name) => {
                let invalid = |reason: String| invalid(name.clone(), reason);
                let Some(element) = netlist
                    .elements
                    .iter()
                    .find(|e| e.name.eq_ignore_ascii_case(name))
                else {
                    return Err(invalid(format!("there is no independent source `{name}`")));
                };
                let (ElementKind::VoltageSource { value, .. }
                | ElementKind::CurrentSource { value, .. }) = &element.kind
                else {
                    return Err(invalid(format!(
                        "`{name}` is not an independent source; to step its value, write it as a parameter (`{{r}}`) and step that (`.step param r ...`)"
                    )));
                };
                if value.waveform.is_some() {
                    return Err(invalid(format!(
                        "`{name}` has a waveform, and `.step` changes only a source's DC value"
                    )));
                }
                let swept = netlist.analyses.iter().any(|a| {
                    matches!(&a.command, AnalysisCommand::Dc(sweep)
                        if sweep.source.eq_ignore_ascii_case(name))
                });
                if swept {
                    return Err(invalid(format!(
                        "`{name}` is swept by `.dc`, so it cannot also be stepped"
                    )));
                }
            }
            StepTarget::Model { kind, model, .. } => {
                let invalid =
                    |reason: String| invalid(format!("{kind} {}", step.target.name()), reason);
                let Some(definition) = netlist
                    .models
                    .iter()
                    .find(|m| m.name.eq_ignore_ascii_case(model))
                else {
                    return Err(invalid(format!("there is no model `{model}`")));
                };
                if !definition.kind.eq_ignore_ascii_case(kind) {
                    return Err(invalid(format!(
                        "`{model}` is a {} model, not {kind}",
                        definition.kind.to_ascii_uppercase()
                    )));
                }
            }
        }
    }
    Ok(())
}

/// The netlist of run `run`: stepped parameters evaluated again, stepped sources and
/// model parameters set. A netlist with random functions is evaluated again even when
/// no parameter is stepped, so that every run draws its own numbers.
fn apply(netlist: &Netlist, values: &[f64], run: u64) -> Result<Netlist, RunError> {
    let parameters: Vec<(String, f64)> = netlist
        .steps
        .iter()
        .zip(values)
        .filter_map(|(step, &value)| match &step.target {
            StepTarget::Param(name) => Some((name.clone(), value)),
            _ => None,
        })
        .collect();
    let mut stepped = match &netlist.source {
        Some(source) if !parameters.is_empty() || netlist.random => {
            evaluate(source, &parameters, run)?
        }
        _ => netlist.clone(),
    };
    for (step, &value) in netlist.steps.iter().zip(values) {
        match &step.target {
            StepTarget::Param(_) => {}
            StepTarget::Source(name) => {
                for element in &mut stepped.elements {
                    if let ElementKind::VoltageSource { value: spec, .. }
                    | ElementKind::CurrentSource { value: spec, .. } = &mut element.kind
                        && element.name.eq_ignore_ascii_case(name)
                    {
                        spec.dc = Some(value);
                    }
                }
            }
            StepTarget::Model {
                model, parameter, ..
            } => {
                let key = parameter.to_ascii_lowercase();
                for definition in &mut stepped.models {
                    if definition.name.eq_ignore_ascii_case(model) {
                        definition.parameters.retain(|(name, _)| *name != key);
                        definition
                            .parameters
                            .push((key.clone(), format!("{value:e}")));
                    }
                }
            }
        }
    }
    stepped.steps.clear();
    Ok(stepped)
}
