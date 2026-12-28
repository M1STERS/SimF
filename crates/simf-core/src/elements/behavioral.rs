//! Behavioral sources: a voltage or a current given by a formula of the circuit.

use std::sync::Mutex;

use num_complex::Complex64;
use simf_expr::{Tape, Workspace};

use super::{PolyOutput, VoltageBranch};
use crate::{
    AcContext, AcSolution, DcEdge, Device, LoadContext, NodeId, SetupContext, SimError, Slot,
    Stamper,
};

/// What one input of a behavioral formula reads.
#[derive(Debug, Clone, PartialEq)]
pub enum Quantity {
    /// The voltage of a node to ground.
    Voltage(NodeId),
    /// The current of a device that has a branch current, by name.
    Current(String),
    /// The simulation time, 0 outside a transient.
    Time,
    /// A state variable of the circuit, by name (see [`crate::events`]). It is constant
    /// while a time point is solved, so the formula's slope with respect to it is 0.
    State(String),
}

/// A source whose voltage or current is a formula of node voltages, branch currents
/// and time: SPICE's `B` source, and `E`/`G` with `VALUE=` or `TABLE`.
///
/// On every Newton iteration it stamps the linearization of its formula around the
/// iterate, `f(x*) + Σ ∂f/∂xⱼ·(xⱼ − xⱼ*)`, with the derivatives from the compiled
/// formula ([`Tape`]), as `PolySource` does for a polynomial. A formula that is linear
/// in the voltages and currents makes a linear device, which needs no iterations.
#[derive(Debug)]
pub struct Behavioral {
    name: String,
    p: NodeId,
    n: NodeId,
    output: PolyOutput,
    tape: Tape,
    /// What each input of the tape reads, in the tape's order.
    quantities: Vec<Quantity>,
    /// The row of each input's unknown; `None` for time, states and ground.
    rows: Vec<Option<usize>>,
    /// The index of each input's state variable; 0 for inputs that are not states.
    state_indices: Vec<usize>,
    nonlinear: bool,
    branch: VoltageBranch,
    /// Matrix entries: the slot, the input whose slope goes there, and its sign.
    entries: Vec<(Slot, usize, f64)>,
    /// The inputs a nonlinear formula was last linearized at, its value and its slopes
    /// there.
    at: Vec<f64>,
    value: f64,
    slopes: Vec<f64>,
    /// Why the last linearization could not be used, if it could not.
    failure: Option<String>,
    /// For the evaluations that `&self` methods need.
    scratch: Mutex<Scratch>,
}

#[derive(Debug, Default)]
struct Scratch {
    work: Workspace,
    inputs: Vec<f64>,
    slopes: Vec<f64>,
}

impl Behavioral {
    /// A source between `p` and `n` whose value is the compiled formula `tape`. Its
    /// inputs read `quantities`, in the order of [`Tape::inputs`].
    pub fn new(
        name: impl Into<String>,
        (p, n): (NodeId, NodeId),
        output: PolyOutput,
        tape: Tape,
        quantities: Vec<Quantity>,
    ) -> Result<Self, SimError> {
        let name = name.into();
        if quantities.len() != tape.inputs().len() {
            return Err(SimError::InvalidParameter {
                device: name,
                reason: format!(
                    "the formula reads {} inputs but {} were given",
                    tape.inputs().len(),
                    quantities.len()
                ),
            });
        }
        let count = quantities.len();
        Ok(Self {
            name,
            p,
            n,
            output,
            nonlinear: !tape.is_affine(),
            tape,
            quantities,
            rows: Vec::new(),
            state_indices: vec![0; count],
            branch: VoltageBranch::UNSET,
            entries: Vec::new(),
            at: vec![0.0; count],
            value: 0.0,
            slopes: vec![0.0; count],
            failure: None,
            scratch: Mutex::new(Scratch::default()),
        })
    }

    /// The inputs' values, as `x` gives each quantity with its row.
    /// `x` gets each quantity with its row and its state index.
    fn read(&self, x: impl Fn(&Quantity, Option<usize>, usize) -> f64, out: &mut Vec<f64>) {
        out.clear();
        out.extend(
            self.quantities
                .iter()
                .zip(&self.rows)
                .zip(&self.state_indices)
                .map(|((q, &row), &state)| x(q, row, state)),
        );
    }

    fn reader<'a>(
        ctx: &'a LoadContext<'_>,
    ) -> impl Fn(&Quantity, Option<usize>, usize) -> f64 + 'a {
        move |quantity, row, state| match quantity {
            Quantity::Voltage(node) => ctx.x.voltage(*node),
            Quantity::Current(_) => row.map_or(0.0, |k| ctx.x.unknown(k)),
            Quantity::Time => ctx.time,
            Quantity::State(_) => ctx.states[state],
        }
    }

    /// The formula's value at the iterate of `ctx`.
    fn evaluate(&self, ctx: &LoadContext<'_>) -> f64 {
        let mut scratch = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        let Scratch { work, inputs, .. } = &mut *scratch;
        self.read(Self::reader(ctx), inputs);
        self.tape.value(inputs, work)
    }

    /// Stamps the linearization `value + Σ slopes·(x − at)`.
    fn stamp(&self, at: &[f64], value: f64, slopes: &[f64], s: &mut Stamper<'_>) {
        let constant = value
            - slopes
                .iter()
                .zip(at)
                .zip(&self.rows)
                .filter(|(_, row)| row.is_some())
                .map(|((g, x), _)| g * x)
                .sum::<f64>();
        for &(slot, input, sign) in &self.entries {
            s.add(slot, sign * slopes[input]);
        }
        match self.output {
            PolyOutput::Voltage => {
                self.branch.stamp(s);
                s.add_rhs(Some(self.branch.k), constant);
            }
            PolyOutput::Current => {
                s.add_rhs(self.p.row(), -constant);
                s.add_rhs(self.n.row(), constant);
            }
        }
    }
}

impl Device for Behavioral {
    fn name(&self) -> &str {
        &self.name
    }

    fn dc_edges(&self, out: &mut Vec<DcEdge>) {
        match self.output {
            PolyOutput::Voltage => out.push(DcEdge::VoltageDefined(self.p, self.n)),
            // A current that depends on the source's own voltage is a path through it,
            // as a resistor written as a formula is.
            PolyOutput::Current => {
                let own = |q: &Quantity| {
                    *q == Quantity::Voltage(self.p) || *q == Quantity::Voltage(self.n)
                };
                if self.quantities.iter().any(own) {
                    out.push(DcEdge::Conductive(self.p, self.n));
                }
            }
        }
    }

    fn branch_count(&self) -> usize {
        usize::from(self.output == PolyOutput::Voltage)
    }

    fn setup(&mut self, ctx: &mut SetupContext<'_>) -> Result<(), SimError> {
        self.rows = self
            .quantities
            .iter()
            .map(|q| match q {
                Quantity::Voltage(node) => Ok(node.row()),
                Quantity::Current(control) => {
                    ctx.branch_of(control)
                        .map(Some)
                        .ok_or_else(|| SimError::InvalidControl {
                            device: self.name.clone(),
                            control: control.clone(),
                        })
                }
                Quantity::Time | Quantity::State(_) => Ok(None),
            })
            .collect::<Result<_, _>>()?;
        self.state_indices = self
            .quantities
            .iter()
            .map(|q| match q {
                Quantity::State(name) => {
                    ctx.state(name).ok_or_else(|| SimError::InvalidParameter {
                        device: self.name.clone(),
                        reason: format!("`{name}` is not a state variable"),
                    })
                }
                _ => Ok(0),
            })
            .collect::<Result<_, _>>()?;
        // The rows the value goes into: the branch equation `V(p) - V(n) - f = 0`, or
        // the current `f` leaving `p` and entering `n`.
        let outputs: Vec<(Option<usize>, f64)> = match self.output {
            PolyOutput::Voltage => {
                self.branch = VoltageBranch::setup(ctx, self.p, self.n);
                vec![(Some(self.branch.k), -1.0)]
            }
            PolyOutput::Current => {
                // Its formula may read nothing: then it reserves no entry there.
                ctx.uses(self.p.row());
                ctx.uses(self.n.row());
                vec![(self.p.row(), 1.0), (self.n.row(), -1.0)]
            }
        };
        self.entries.clear();
        for (input, column) in self.rows.iter().enumerate() {
            let Some(column) = *column else { continue };
            for &(row, sign) in &outputs {
                self.entries
                    .push((ctx.slot(row, Some(column)), input, sign));
            }
        }
        Ok(())
    }

    fn is_nonlinear(&self) -> bool {
        self.nonlinear
    }

    fn linearize(&mut self, ctx: &LoadContext<'_>) -> bool {
        if !self.nonlinear {
            return false;
        }
        let mut at = std::mem::take(&mut self.at);
        self.read(Self::reader(ctx), &mut at);
        self.at = at;
        let scratch = self.scratch.get_mut().unwrap_or_else(|e| e.into_inner());
        self.value = self
            .tape
            .gradient(&self.at, &mut scratch.work, &mut self.slopes);
        self.failure = if self.value.is_finite() && self.slopes.iter().all(|g| g.is_finite()) {
            None
        } else {
            let mut reason = format!("its formula is not a finite number ({})", self.value);
            if ctx.time > 0.0 {
                reason += &format!(" at t = {:e} s", ctx.time);
            }
            Some(reason)
        };
        false
    }

    fn is_repeatable(&self) -> bool {
        true
    }

    fn steady_until(&self, time: f64) -> f64 {
        if self.quantities.contains(&Quantity::Time) {
            time
        } else {
            f64::INFINITY
        }
    }

    fn load(&self, ctx: &LoadContext<'_>, s: &mut Stamper<'_>) {
        if self.nonlinear {
            self.stamp(&self.at, self.value, &self.slopes, s);
            return;
        }
        // Linear in the unknowns, so exact around any point; its slopes and constant
        // may still change with time.
        let mut scratch = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        let Scratch {
            work,
            inputs,
            slopes,
        } = &mut *scratch;
        self.read(Self::reader(ctx), inputs);
        slopes.resize(inputs.len(), 0.0);
        let value = self.tape.gradient(inputs, work, slopes);
        self.stamp(inputs, value, slopes, s);
    }

    fn converged(&self, ctx: &LoadContext<'_>) -> bool {
        if !self.nonlinear || self.output == PolyOutput::Voltage {
            return true;
        }
        // SPICE3's test: the current the linearization predicts at the new iterate is
        // close to the formula's own value there.
        let mut scratch = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        let Scratch { work, inputs, .. } = &mut *scratch;
        self.read(Self::reader(ctx), inputs);
        let actual = self.tape.value(inputs, work);
        let predicted = self.value
            + self
                .slopes
                .iter()
                .zip(inputs.iter().zip(&self.at))
                .map(|(g, (x, x0))| g * (x - x0))
                .sum::<f64>();
        let tolerance = ctx.reltol * actual.abs().max(predicted.abs()) + ctx.abstol;
        (actual - predicted).abs() <= tolerance
    }

    fn failure(&self) -> Option<String> {
        self.failure.clone()
    }

    fn current_names(&self) -> Vec<String> {
        vec![format!("I({})", self.name)]
    }

    fn currents(&self, ctx: &LoadContext<'_>, out: &mut Vec<f64>) {
        out.push(match self.output {
            PolyOutput::Voltage => ctx.x.unknown(self.branch.k),
            PolyOutput::Current => self.evaluate(ctx),
        });
    }

    fn currents_ac(
        &self,
        ctx: &AcContext<'_>,
        _omega: f64,
        x: AcSolution<'_>,
        out: &mut Vec<Complex64>,
    ) {
        out.push(match self.output {
            PolyOutput::Voltage => x.unknown(self.branch.k),
            PolyOutput::Current => {
                // The small-signal current: the slopes at the operating point times the
                // phasors of the inputs.
                let mut scratch = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
                let Scratch {
                    work,
                    inputs,
                    slopes,
                } = &mut *scratch;
                let slopes: &[f64] = if self.nonlinear {
                    &self.slopes
                } else {
                    let op = |quantity: &Quantity, row: Option<usize>, state: usize| match quantity
                    {
                        Quantity::Voltage(node) => ctx.op.voltage(*node),
                        Quantity::Current(_) => row.map_or(0.0, |k| ctx.op.unknown(k)),
                        Quantity::Time => 0.0,
                        Quantity::State(_) => ctx.states[state],
                    };
                    self.read(op, inputs);
                    slopes.resize(inputs.len(), 0.0);
                    self.tape.gradient(inputs, work, slopes);
                    slopes
                };
                self.quantities
                    .iter()
                    .zip(&self.rows)
                    .zip(slopes)
                    .map(|((quantity, row), g)| {
                        let phasor = match quantity {
                            Quantity::Voltage(node) => x.voltage(*node),
                            Quantity::Current(_) => {
                                row.map_or(Complex64::new(0.0, 0.0), |k| x.unknown(k))
                            }
                            Quantity::Time | Quantity::State(_) => Complex64::new(0.0, 0.0),
                        };
                        phasor * *g
                    })
                    .sum()
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use simf_expr::{Draws, formula};

    use super::*;
    use crate::Circuit;

    fn source(text: &str) -> Behavioral {
        let f = formula(text, &HashMap::new(), &Draws::new(1, 0), &[]).unwrap();
        let tape = Tape::compile(&f).unwrap();
        let mut circuit = Circuit::new();
        let quantities = tape
            .inputs()
            .iter()
            .map(|input| match input {
                simf_expr::Input::Voltage(n) => Quantity::Voltage(circuit.node(n)),
                simf_expr::Input::Time => Quantity::Time,
                other => panic!("{other:?}"),
            })
            .collect();
        let (p, n) = (circuit.node("out"), circuit.node("0"));
        Behavioral::new("B1", (p, n), PolyOutput::Voltage, tape, quantities).unwrap()
    }

    #[test]
    fn formulas_linear_in_the_unknowns_make_linear_devices() {
        for text in ["2*V(a) - V(b)", "V(a) * sin(time)", "time > 1 ? V(a) : 0"] {
            assert!(!source(text).is_nonlinear(), "{text}");
        }
        for text in ["V(a) * V(b)", "exp(V(a))", "V(a) > 1 ? V(a) : 0"] {
            assert!(source(text).is_nonlinear(), "{text}");
        }
    }
}
