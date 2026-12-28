//! State variables and the rules that change them: memory that changes only at events.
//!
//! A circuit can hold named **state variables**, numbers (true and false are 1 and 0)
//! that formulas read like constants. Only **rules** change them. A rule has a trigger,
//! a comparison such as `V(c) > 2/3*V(vcc)`, optional guard comparisons, and
//! assignments of formulas to states. It fires when its trigger becomes true while its
//! guards hold. How each analysis applies rules is described with
//! [`Simulator`](crate::Simulator): a DC solution applies the rules whose triggers hold
//! until the states settle; a transient finds the time where a trigger becomes true.

use simf_expr::{Comparison, Expr, Input, Tape, Workspace};

use crate::elements::Quantity;
use crate::{Circuit, SimError};

/// A formula of the circuit, compiled: it can read node voltages, branch currents,
/// time and state variables (see [`Quantity`]).
#[derive(Debug, Clone)]
pub struct Formula {
    tape: Tape,
    quantities: Vec<Quantity>,
    /// Where each input comes from, once resolved for a simulation.
    sources: Vec<Source>,
}

/// Where an input of a resolved formula comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Source {
    /// An unknown of the circuit's equations: a node voltage or a branch current.
    Unknown(usize),
    /// The ground node.
    Zero,
    Time,
    State(usize),
}

/// Scratch memory for evaluating formulas without allocating.
#[derive(Debug, Default)]
pub(crate) struct FormulaScratch {
    work: Workspace,
    inputs: Vec<f64>,
}

impl Formula {
    /// The compiled formula `tape`, whose inputs read `quantities`, in the order of
    /// [`Tape::inputs`].
    pub fn new(tape: Tape, quantities: Vec<Quantity>) -> Result<Self, String> {
        if quantities.len() != tape.inputs().len() {
            return Err(format!(
                "the formula reads {} inputs but {} were given",
                tape.inputs().len(),
                quantities.len()
            ));
        }
        Ok(Self {
            tape,
            quantities,
            sources: Vec::new(),
        })
    }

    /// Compiles `expr`, a formula folded by [`simf_expr::formula`]. Its node names
    /// become nodes of `circuit` (created if new).
    pub fn from_expr(expr: &Expr, circuit: &mut Circuit) -> Result<Self, String> {
        let tape = Tape::compile(expr)?;
        let quantities = tape
            .inputs()
            .iter()
            .map(|input| match input {
                Input::Voltage(name) => Quantity::Voltage(circuit.node(name)),
                Input::Current(name) => Quantity::Current(name.clone()),
                Input::Time => Quantity::Time,
                Input::State(name) => Quantity::State(name.clone()),
            })
            .collect();
        Self::new(tape, quantities)
    }

    /// What each input reads.
    pub fn quantities(&self) -> &[Quantity] {
        &self.quantities
    }

    /// The compiled formula and what each of its inputs reads, as
    /// [`Behavioral::new`](crate::elements::Behavioral::new) takes them.
    pub fn into_parts(self) -> (Tape, Vec<Quantity>) {
        (self.tape, self.quantities)
    }

    /// Finds where each input comes from: `branch` gives the row of a device's branch
    /// current, `state` the index of a state variable.
    pub(crate) fn resolve(
        &mut self,
        branch: impl Fn(&str) -> Option<usize>,
        state: impl Fn(&str) -> Option<usize>,
    ) -> Result<(), String> {
        self.sources = self
            .quantities
            .iter()
            .map(|quantity| match quantity {
                Quantity::Voltage(node) => Ok(node.row().map_or(Source::Zero, Source::Unknown)),
                Quantity::Current(device) => branch(device).map(Source::Unknown).ok_or_else(|| {
                    format!("`I({device})`: no device named `{device}` has a branch current")
                }),
                Quantity::Time => Ok(Source::Time),
                Quantity::State(name) => state(name)
                    .map(Source::State)
                    .ok_or_else(|| format!("`{name}` is not a state variable")),
            })
            .collect::<Result<_, _>>()?;
        Ok(())
    }

    /// The formula's value for the unknowns `x` at `time`, with the state variables
    /// `states`. The formula must have been resolved.
    pub(crate) fn value(
        &self,
        x: &[f64],
        time: f64,
        states: &[f64],
        scratch: &mut FormulaScratch,
    ) -> f64 {
        scratch.inputs.clear();
        scratch
            .inputs
            .extend(self.sources.iter().map(|source| match *source {
                Source::Unknown(k) => x[k],
                Source::Zero => 0.0,
                Source::Time => time,
                Source::State(i) => states[i],
            }));
        self.tape.value(&scratch.inputs, &mut scratch.work)
    }
}

impl Formula {
    /// The rows of the unknowns it reads. The formula must have been resolved.
    fn rows(&self) -> impl Iterator<Item = usize> {
        self.sources.iter().filter_map(|source| match *source {
            Source::Unknown(row) => Some(row),
            _ => None,
        })
    }

    fn reads_time(&self) -> bool {
        self.sources.contains(&Source::Time)
    }
}

/// A comparison of two formulas, such as `V(c) > 2/3*V(vcc)`.
#[derive(Debug, Clone)]
pub struct Condition {
    left: Formula,
    comparison: Comparison,
    right: Formula,
}

impl Condition {
    /// `left comparison right`.
    pub fn new(left: Formula, comparison: Comparison, right: Formula) -> Self {
        Self {
            left,
            comparison,
            right,
        }
    }

    /// Compiles `expr`, a comparison folded by [`simf_expr::formula`].
    pub fn from_expr(expr: &Expr, circuit: &mut Circuit) -> Result<Self, String> {
        match expr {
            Expr::Compare(comparison, left, right) => Ok(Self::new(
                Formula::from_expr(left, circuit)?,
                *comparison,
                Formula::from_expr(right, circuit)?,
            )),
            _ => Err("a condition must be a comparison, such as `V(a) > 1`".into()),
        }
    }

    /// The rows of the unknowns it reads.
    pub(crate) fn rows(&self) -> impl Iterator<Item = usize> {
        self.left.rows().chain(self.right.rows())
    }

    /// Whether it can change with time alone.
    pub(crate) fn reads_time(&self) -> bool {
        self.left.reads_time() || self.right.reads_time()
    }

    fn formulas_mut(&mut self) -> [&mut Formula; 2] {
        [&mut self.left, &mut self.right]
    }

    /// Whether the condition holds.
    pub(crate) fn holds(
        &self,
        x: &[f64],
        time: f64,
        states: &[f64],
        scratch: &mut FormulaScratch,
    ) -> bool {
        let left = self.left.value(x, time, states, scratch);
        let right = self.right.value(x, time, states, scratch);
        self.comparison.holds(left, right)
    }

    /// How far the condition is from becoming true: `left − right` for `>` and `>=`,
    /// `right − left` for `<` and `<=`. It rises through 0 as the condition becomes
    /// true, so a crossing can be located by interpolating it.
    pub(crate) fn distance(
        &self,
        x: &[f64],
        time: f64,
        states: &[f64],
        scratch: &mut FormulaScratch,
    ) -> f64 {
        let left = self.left.value(x, time, states, scratch);
        let right = self.right.value(x, time, states, scratch);
        match self.comparison {
            Comparison::Lt | Comparison::Le => right - left,
            _ => left - right,
        }
    }
}

/// A rule: when its trigger becomes true while its guards hold, it sets state variables.
#[derive(Debug, Clone)]
pub struct Rule {
    name: String,
    trigger: Condition,
    guards: Vec<Condition>,
    assignments: Vec<Assignment>,
}

#[derive(Debug, Clone)]
struct Assignment {
    state: String,
    value: Formula,
    /// The state's index, once resolved.
    index: usize,
}

impl Rule {
    /// A rule named `name` that fires when `trigger` becomes true. The trigger must be
    /// an inequality (`<`, `<=`, `>`, `>=`): an equality is almost never exactly met
    /// between two time points.
    pub fn new(name: impl Into<String>, trigger: Condition) -> Result<Self, SimError> {
        let name = name.into();
        if matches!(trigger.comparison, Comparison::Eq | Comparison::Ne) {
            return Err(SimError::InvalidRule {
                name,
                reason: "its trigger must be `<`, `<=`, `>` or `>=`, not an equality".into(),
            });
        }
        Ok(Self {
            name,
            trigger,
            guards: Vec::new(),
            assignments: Vec::new(),
        })
    }

    /// Adds a guard: the rule fires only while it holds.
    pub fn with_guard(mut self, guard: Condition) -> Self {
        self.guards.push(guard);
        self
    }

    /// Adds an assignment: when the rule fires, `state` becomes `value`. Assignments
    /// apply in the order they were added.
    pub fn with_assignment(mut self, state: &str, value: Formula) -> Self {
        self.assignments.push(Assignment {
            state: state.to_ascii_lowercase(),
            value,
            index: 0,
        });
        self
    }

    /// The rule's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn trigger(&self) -> &Condition {
        &self.trigger
    }

    /// The unknowns its guards read.
    pub(crate) fn guard_rows(&self) -> impl Iterator<Item = usize> {
        self.guards.iter().flat_map(Condition::rows)
    }

    /// The unknowns the values it sets are made of.
    pub(crate) fn assignment_rows(&self) -> impl Iterator<Item = usize> {
        self.assignments.iter().flat_map(|a| a.value.rows())
    }

    /// Resolves every formula of the rule, and the states it sets.
    pub(crate) fn resolve(
        &mut self,
        branch: impl Fn(&str) -> Option<usize> + Copy,
        state: impl Fn(&str) -> Option<usize> + Copy,
    ) -> Result<(), SimError> {
        let invalid = |reason: String| SimError::InvalidRule {
            name: self.name.clone(),
            reason,
        };
        let mut formulas: Vec<&mut Formula> = Vec::new();
        formulas.extend(self.trigger.formulas_mut());
        for guard in &mut self.guards {
            formulas.extend(guard.formulas_mut());
        }
        let mut errors = Vec::new();
        for formula in formulas {
            if let Err(e) = formula.resolve(branch, state) {
                errors.push(e);
            }
        }
        for assignment in &mut self.assignments {
            if let Err(e) = assignment.value.resolve(branch, state) {
                errors.push(e);
            }
            match state(&assignment.state) {
                Some(index) => assignment.index = index,
                None => errors.push(format!(
                    "it sets `{}`, which is not a state variable",
                    assignment.state
                )),
            }
        }
        match errors.into_iter().next() {
            Some(reason) => Err(invalid(reason)),
            None => Ok(()),
        }
    }

    /// Whether every guard holds.
    pub(crate) fn guards_hold(
        &self,
        x: &[f64],
        time: f64,
        states: &[f64],
        scratch: &mut FormulaScratch,
    ) -> bool {
        self.guards
            .iter()
            .all(|g| g.holds(x, time, states, scratch))
    }

    /// The rule's assignments as (state index, new value), evaluated with `states`.
    pub(crate) fn assignments(
        &self,
        x: &[f64],
        time: f64,
        states: &[f64],
        scratch: &mut FormulaScratch,
        out: &mut Vec<(usize, f64)>,
    ) {
        for assignment in &self.assignments {
            let value = assignment.value.value(x, time, states, scratch);
            out.push((assignment.index, value));
        }
    }
}

/// Something that happened: a rule that fired, or what a part simulated by events
/// reports (see [`Subsystem::take_events`](crate::Subsystem::take_events)), such as a
/// byte a microcontroller sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// When, in seconds; 0 outside a transient.
    pub time: f64,
    /// In a DC sweep, the swept source's value at the point where it fired; `None` in
    /// the other analyses.
    pub sweep: Option<f64>,
    /// What: the rule's name, or the part's words.
    pub what: String,
}
