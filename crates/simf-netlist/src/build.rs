use simf_core::elements::{
    Behavioral, Capacitor, Cccs, Ccvs, CurrentSource, Inductor, MutualInductance, PolyInputs,
    PolySource, Quantity, Resistor, StateSwitch, Vccs, Vcvs, VoltageSource,
};

use std::sync::Arc;

use simf_core::{
    Circuit, Condition, Dataset, Device, Formula, FourierTable, IntegrationMethod, Rule,
    RunControl, SimError, SimOptions, Simulator, SolverKind, Statistics, Transient,
};
use simf_devices::{Bjt, Diode, MosGeometry, Mosfet, SmoothSwitch, Switch, SwitchKind};

use crate::ast::{
    AnalysisCommand, ElementKind, InitialTarget, Netlist, PolyControls, PolyOutput, RuleDef,
    SwitchControl,
};
use crate::models::Models;
use crate::step::Step;
use crate::waveform::WaveformDefaults;
use simf_expr::{Input, Tape, parse_value};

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
    #[error(
        "the netlist has no analysis command; add `.op`, `.dc`, `.tran`, `.ac`, `.noise` or `.tf`"
    )]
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
    /// A `.save` or `.four` line asks for something the netlist cannot give.
    #[error("line {line}: {reason}")]
    InvalidCommand {
        /// Its line.
        line: usize,
        /// Why it cannot.
        reason: String,
    },
    /// A `.step` line names something it cannot step.
    #[error("line {line}: `.step {target}`: {reason}")]
    InvalidStep {
        /// Line of the `.step`.
        line: usize,
        /// What it steps, as written.
        target: String,
        /// Why it cannot.
        reason: String,
    },
    /// One run of a `.step` failed. With several failing runs, this is the first one in
    /// step order, whichever thread finished first.
    #[error("step {step}: {error}")]
    Stepped {
        /// The step values of the run, such as `r=1000 vcc=5`.
        step: String,
        /// Why it failed.
        error: Box<RunError>,
    },
    /// Evaluating the netlist again with a stepped parameter's value failed, as when
    /// an expression divides by it and it is zero.
    #[error(transparent)]
    Parse(#[from] crate::ParseError),
    /// The threads that run the steps of a `.step` could not be started.
    #[error("cannot start the threads that run the steps: {0}")]
    Threads(String),
    /// The run was stopped through its [`RunSettings::control`].
    #[error("the run was stopped")]
    Stopped,
}

/// The results of [`simulate`].
#[derive(Debug, Clone, PartialEq)]
pub struct Simulation {
    /// The netlist's `.step` lines; none without `.step`.
    pub steps: Vec<Step>,
    /// One run per combination of step values, in order: the first `.step` line
    /// changes fastest. A netlist without `.step` has one run.
    pub runs: Vec<Run>,
    /// Things that did not stop the simulation but were probably not meant, such as an
    /// `ic=` that does not apply because `.tran` has no `uic`. Each appears once, even
    /// when several runs found it.
    pub warnings: Vec<String>,
    /// The work the analyses did: iterations, factorizations and where the time went,
    /// added up over the runs.
    pub statistics: Statistics,
}

/// The results of one run: one value for each `.step` line.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// The name of what each `.step` line changes (see [`crate::StepTarget::name`]) and its
    /// value in this run, in the order of [`Simulation::steps`].
    pub step: Vec<(String, f64)>,
    /// One dataset per analysis, in file order.
    pub datasets: Vec<Dataset>,
    /// The Fourier components the `.four` lines ask for, in file order.
    pub fourier: Vec<FourierTable>,
}

impl Run {
    /// The step values, as `r=1000 vcc=5`; empty without `.step`.
    pub fn label(&self) -> String {
        crate::step::label(&self.step)
    }
}

impl Netlist {
    /// Creates the circuit described by the elements.
    pub fn build(&self) -> Result<Circuit, BuildError> {
        self.build_with(&RunSettings::default())
    }

    /// Creates the circuit described by the elements, as `settings` say (whether its
    /// microcontrollers run ahead of the solver).
    pub fn build_with(&self, settings: &RunSettings) -> Result<Circuit, BuildError> {
        // Formulas are as deep here as where the netlist was read.
        crate::elaborate::on_large_stack(|| self.build_here(settings))
    }

    fn build_here(&self, settings: &RunSettings) -> Result<Circuit, BuildError> {
        let defaults = self.waveform_defaults();
        let models = Models::read(&self.models)?;
        let mut circuit = Circuit::new();
        for state in &self.states {
            circuit
                .add_state(&state.name, state.initial)
                .map_err(|error| BuildError {
                    line: state.line,
                    error,
                })?;
        }
        for element in &self.elements {
            // Digital parts are built together, once every analog node is known, and
            // microcontrollers just before them.
            if matches!(
                element.kind,
                ElementKind::Digital(_) | ElementKind::Mcu(_) | ElementKind::Chip(_)
            ) {
                continue;
            }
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
        for rule in &self.rules {
            let built = build_rule(&mut circuit, rule).and_then(|r| circuit.add_rule(r));
            built.map_err(|error| BuildError {
                line: rule.line,
                error,
            })?;
        }
        crate::mcu::build(self, &mut circuit, settings.mcu_lockstep)?;
        crate::chip::build(self, &mut circuit)?;
        crate::digital::build::build(self, &mut circuit)?;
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
                "steps" => {
                    options.strict_steps = match entry.value.as_deref() {
                        Some(v) if v.eq_ignore_ascii_case("strict") => true,
                        Some(v) if v.eq_ignore_ascii_case("spice") => false,
                        _ => return Err(invalid("one of spice or strict")),
                    };
                }
                "parts" => {
                    options.parts = match entry.value.as_deref() {
                        Some(v) if v.eq_ignore_ascii_case("on") => true,
                        Some(v) if v.eq_ignore_ascii_case("off") => false,
                        _ => return Err(invalid("one of on or off")),
                    };
                }
                "waveforms" => {
                    options.waveforms = match entry.value.as_deref() {
                        Some(v) if v.eq_ignore_ascii_case("on") => true,
                        Some(v) if v.eq_ignore_ascii_case("off") => false,
                        _ => return Err(invalid("one of on or off")),
                    };
                }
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
            ElementKind::Resistor {
                p,
                n,
                resistance,
                model,
            } => {
                let resistance = match model {
                    Some(model) => models.resistor(name, model)?.resistance(*resistance),
                    None => *resistance,
                };
                Box::new(Resistor::new(name, node(p), node(n), resistance)?)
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
                let kind = match control {
                    SwitchControl::Voltage { .. } => SwitchKind::Voltage,
                    SwitchControl::Current(_) => SwitchKind::Current,
                };
                // PSpice's VSWITCH and ISWITCH: no state, so no `on`.
                if let Some(smooth) = models.smooth_switch(model, kind) {
                    if *on {
                        return Err(SimError::InvalidParameter {
                            device: name.to_string(),
                            reason: format!(
                                "a switch with the {} model `{model}` has no initial state; remove `on`",
                                match kind {
                                    SwitchKind::Voltage => "VSWITCH",
                                    SwitchKind::Current => "ISWITCH",
                                }
                            ),
                        });
                    }
                    return Ok(Box::new(match control {
                        SwitchControl::Voltage { p: cp, n: cn } => {
                            SmoothSwitch::voltage_controlled(
                                name,
                                (node(p), node(n)),
                                (node(cp), node(cn)),
                                smooth,
                            )?
                        }
                        SwitchControl::Current(source) => SmoothSwitch::current_controlled(
                            name,
                            (node(p), node(n)),
                            source,
                            smooth,
                        )?,
                    }));
                }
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
            ElementKind::Behavioral {
                p,
                n,
                output,
                formula,
            } => {
                let invalid = |reason: String| SimError::InvalidParameter {
                    device: name.to_string(),
                    reason,
                };
                let tape = Tape::compile(formula).map_err(invalid)?;
                let mut quantities = Vec::with_capacity(tape.inputs().len());
                for input in tape.inputs() {
                    quantities.push(match input {
                        Input::Voltage(n) => Quantity::Voltage(node(n)),
                        Input::Current(device) => Quantity::Current(device.clone()),
                        Input::Time => Quantity::Time,
                        // Only the formulas of components read states.
                        Input::State(state) => Quantity::State(state.clone()),
                    });
                }
                let output = match output {
                    PolyOutput::Voltage => simf_core::elements::PolyOutput::Voltage,
                    PolyOutput::Current => simf_core::elements::PolyOutput::Current,
                };
                Box::new(Behavioral::new(
                    name,
                    (node(p), node(n)),
                    output,
                    tape,
                    quantities,
                )?)
            }
            ElementKind::StateSwitch {
                p,
                n,
                closed,
                ron,
                roff,
            } => {
                let nodes = (node(p), node(n));
                let closed = Formula::from_expr(closed, circuit).map_err(|reason| {
                    SimError::InvalidParameter {
                        device: name.to_string(),
                        reason,
                    }
                })?;
                Box::new(StateSwitch::new(name, nodes, closed, *ron, *roff)?)
            }
            ElementKind::Digital(_) => {
                unreachable!("digital parts are built by `digital::build`, not one by one")
            }
            ElementKind::Chip(_) => {
                unreachable!("chips are built by `chip::build`, with their drivers")
            }
            ElementKind::Mcu(_) => {
                unreachable!("microcontrollers are built by `mcu::build`, with their drivers")
            }
        })
    }

    /// Things in the netlist that are valid but probably not what was meant. A run's
    /// results carry them; a program that runs the netlist itself, from [`prepare`],
    /// shows them with the simulator's own warnings.
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        // As in SPICE3, device initial conditions only apply with `uic`, and to a start
        // from power-on, which is one (a circuit with no operating point).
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
                    "`{}`: {what} only applies to a `.tran` with `uic` or one that starts from power-on (a circuit with no operating point), so it is ignored when the transient starts from the operating point; use `.ic V(node)=...` or add `uic`",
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

/// The engine's rule for a component's rule.
fn build_rule(circuit: &mut Circuit, rule: &RuleDef) -> Result<Rule, SimError> {
    let invalid = |reason: String| SimError::InvalidRule {
        name: rule.name.clone(),
        reason,
    };
    let trigger = Condition::from_expr(&rule.trigger, circuit).map_err(invalid)?;
    let mut built = Rule::new(&rule.name, trigger)?;
    for guard in &rule.guards {
        built = built.with_guard(Condition::from_expr(guard, circuit).map_err(invalid)?);
    }
    for (state, value) in &rule.set {
        built = built.with_assignment(state, Formula::from_expr(value, circuit).map_err(invalid)?);
    }
    Ok(built)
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

/// Settings of a run that are not part of the netlist. They change how a simulation is
/// computed, not its results.
#[derive(Debug, Clone, Default)]
pub struct RunSettings {
    /// The linear solver.
    pub solver: SolverKind,
    /// How many threads run the steps of a `.step`. `None` runs them on the current
    /// [rayon](https://docs.rs/rayon) thread pool, which by default has one thread per
    /// logical core. The results do not depend on it.
    pub jobs: Option<usize>,
    /// Run microcontrollers in step with the solver instead of ahead of it (no
    /// speculation, no rollbacks), to check the scheduler. The results are the same,
    /// except that an input crossing on a slope may land a tick apart, within the
    /// solver's accuracy.
    pub mcu_lockstep: bool,
    /// Watches the run and stops it (see [`RunControl`]): the simulator reports each
    /// analysis's progress there, the index of the analysis running is its
    /// [`stage`](RunControl::stage), and each finished run of a `.step` is counted. Once
    /// stopped, the run ends with [`RunError::Stopped`]. The results do not depend on it.
    pub control: Option<Arc<RunControl>>,
    /// Record every signal, whatever the netlist's `.save` lines say, as the window does.
    pub all_signals: bool,
}

/// Builds the circuit and runs every analysis in file order, once per combination of
/// `.step` values.
pub fn simulate(netlist: &Netlist) -> Result<Simulation, RunError> {
    simulate_with(netlist, &RunSettings::default())
}

/// [`simulate`], with settings that are not part of the netlist.
pub fn simulate_with(netlist: &Netlist, settings: &RunSettings) -> Result<Simulation, RunError> {
    if !netlist.steps.is_empty() {
        return crate::step::run(netlist, settings);
    }
    let (datasets, fourier, warnings, statistics) = run_once(netlist, settings, true)?;
    Ok(Simulation {
        steps: Vec::new(),
        runs: vec![Run {
            step: Vec::new(),
            datasets,
            fourier,
        }],
        warnings,
        statistics,
    })
}

/// The results of one run: one dataset per analysis, the tables of the `.four` lines,
/// the warnings and the statistics.
pub(crate) type Results = (Vec<Dataset>, Vec<FourierTable>, Vec<String>, Statistics);

/// Builds the circuit and runs every analysis once, whatever the `.step` lines say.
/// With `stages`, the index of the analysis running is the control's stage.
pub(crate) fn run_once(
    netlist: &Netlist,
    settings: &RunSettings,
    stages: bool,
) -> Result<Results, RunError> {
    let mut simulator = prepare(netlist, settings)?;
    netlist.check_fourier(&simulator)?;
    let datasets = netlist
        .analyses
        .iter()
        .enumerate()
        .map(|(k, analysis)| {
            if let Some(control) = settings.control.as_ref().filter(|_| stages) {
                control.set_stage(k);
            }
            let result = match &analysis.command {
                AnalysisCommand::Op => simulator.op(),
                AnalysisCommand::Dc(sweep) => simulator.dc_sweep(sweep),
                AnalysisCommand::Tran(spec) => simulator.transient(&netlist.with_ic(spec)),
                AnalysisCommand::Ac(sweep) => simulator.ac_over(sweep),
                AnalysisCommand::Noise(noise) => simulator.noise(noise),
                AnalysisCommand::Tf(tf) => simulator.transfer_function(tf),
            };
            result.map_err(|error| match error {
                SimError::Stopped => RunError::Stopped,
                error => RunError::Analysis {
                    line: analysis.line,
                    error,
                },
            })
        })
        .collect::<Result<Vec<Dataset>, _>>()?;
    let (fourier, inaccurate) = netlist.fourier_tables(&datasets)?;
    // The netlist's, then those its subsystems gave as it ran, such as a program writing
    // to a peripheral SimF does not model.
    let mut warnings = netlist.warnings();
    for warning in simulator.warnings().iter().chain(&inaccurate) {
        if !warnings.contains(warning) {
            warnings.push(warning.clone());
        }
    }
    Ok((datasets, fourier, warnings, *simulator.stats()))
}

/// Builds the netlist's circuit and prepares its simulator as [`simulate_with`] does
/// before it runs the analyses (with the options and `.nodeset` lines of the netlist),
/// for a caller that runs them itself, such as a transient in pieces
/// ([`Simulator::begin_transient`]) with [`Netlist::transient`]. `.step` lines are
/// ignored. A netlist without an analysis is an error, as in [`simulate_with`].
pub fn prepare(netlist: &Netlist, settings: &RunSettings) -> Result<Simulator, RunError> {
    let circuit = netlist.build_with(settings)?;
    netlist.check_initial_currents()?;
    if netlist.analyses.is_empty() {
        return Err(RunError::NoAnalysis);
    }
    let mut options = netlist.sim_options()?;
    options.solver = settings.solver;
    let mut simulator = Simulator::with_options(circuit, options).map_err(RunError::Circuit)?;
    simulator.set_control(settings.control.clone());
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
    if !settings.all_signals {
        netlist.apply_saves(&mut simulator)?;
    }
    Ok(simulator)
}

impl Netlist {
    /// The netlist's first `.tran`, with the voltages of its `.ic` lines, as
    /// [`simulate`] runs it; `None` without a `.tran`.
    pub fn transient(&self) -> Option<Transient> {
        self.analyses.iter().find_map(|a| match &a.command {
            AnalysisCommand::Tran(spec) => Some(self.with_ic(spec)),
            _ => None,
        })
    }

    /// `spec` with the voltages of the netlist's `.ic` lines added to its own.
    fn with_ic(&self, spec: &Transient) -> Transient {
        let mut spec = spec.clone();
        spec.initial_voltages
            .extend(
                self.initial_conditions
                    .iter()
                    .filter_map(|ic| match &ic.target {
                        InitialTarget::Voltage(node) => Some((node.clone(), ic.value)),
                        InitialTarget::Current(_) => None,
                    }),
            );
        spec
    }
}

#[cfg(test)]
mod tests {
    use crate::{RunError, RunSettings, parse, simulate, simulate_with};
    use simf_core::{Dataset, IntegrationMethod, SimError, SolverKind};

    fn run(source: &str) -> Vec<Dataset> {
        simulate(&parse(source).unwrap())
            .unwrap()
            .runs
            .remove(0)
            .datasets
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
    fn transients_with_femtosecond_steps_converge_with_both_solvers() {
        // A regression test: the inverter of the `cmos_inverter` test circuit with a
        // maximum step of 0.1 ps. The first step is then 1e-18 s, where its 50 fF load
        // is a conductance of 1e5 S and the supply current is the difference of terms
        // of about 1e5 A: rounding alone moves it by 1e-11 A, more than abstol. Newton
        // used to fail on that noise ("time step too small").
        let source = "t
VDD dd 0 5
VIN in 0 PULSE(0 5 50p 20p 20p 1 2)
MP out in dd dd PM L=1u W=20u AD=40p AS=40p PD=24u PS=24u
MN out in 0 0 NM L=1u W=8u AD=16p AS=16p PD=12u PS=12u
CL out 0 50f
.model PM PMOS(LEVEL=1 VTO=-0.8 KP=50u GAMMA=0.5 PHI=0.7 LAMBDA=0.05 RSH=20 IS=1e-14 PB=0.8 CGSO=2e-10 CGDO=2e-10 CGBO=1e-10 CJ=3e-4 MJ=0.5 CJSW=1.5e-9 MJSW=0.33 FC=0.5)
.model NM NMOS(LEVEL=1 VTO=0.7 KP=110u GAMMA=0.4 PHI=0.65 LAMBDA=0.04 RSH=20 IS=1e-14 PB=0.8 CGSO=2e-10 CGDO=2e-10 CGBO=1e-10 CJ=2e-4 MJ=0.5 CJSW=1e-9 MJSW=0.33 FC=0.5)
.tran 0 150p 0 0.1p
.options reltol=1e-5 method=gear
";
        let netlist = parse(source).unwrap();
        for solver in [SolverKind::Dense, SolverKind::Sparse, SolverKind::Auto] {
            let simulation = simulate_with(
                &netlist,
                &RunSettings {
                    solver,
                    ..RunSettings::default()
                },
            )
            .unwrap_or_else(|e| panic!("{solver:?}: {e}"));
            let out = &simulation.runs[0].datasets[0]
                .signal("V(out)")
                .unwrap()
                .values;
            // The input has risen by the end, so the output has fallen.
            assert!(
                out[0] > 4.99 && *out.last().unwrap() < 0.5,
                "{solver:?}: {out:?}"
            );
        }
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
        let ds = &simulation.runs[0].datasets[0];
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
        assert_eq!(both.runs[0].datasets.len(), 2);
        assert_eq!(
            both.runs[0].datasets[1].signal("V(out)").unwrap().values,
            vec![2.0]
        );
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
        let out = simulation.runs[0].datasets[0].signal("V(out)").unwrap();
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
                .starts_with("nodes have no DC path to ground: `b`, `c`"),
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
            err.contains("is a CSW model, but S1 needs a SW or VSWITCH model"),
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
