use std::collections::HashMap;

use crate::matrix::{MnaSystem, PatternBuilder};
use crate::solver::{DenseLu, LinearSolver, SolverError};
use crate::{
    AnalysisKind, Circuit, Dataset, LoadContext, NodeId, SetupContext, Signal, SignalKind,
    SimError, SimOptions, Solution, topology,
};

/// Largest number of points a single DC sweep may have.
const MAX_SWEEP_POINTS: usize = 10_000_000;

/// A linear DC sweep of one independent source (`.dc SRC start stop step`).
#[derive(Debug, Clone, PartialEq)]
pub struct DcSweep {
    /// Name of the voltage or current source to sweep.
    pub source: String,
    /// First value.
    pub start: f64,
    /// Last value (included when the range is a whole number of steps).
    pub stop: f64,
    /// Increment; its sign must lead from `start` towards `stop`.
    pub step: f64,
}

impl DcSweep {
    /// The swept values. Each is computed as `start + k·step` so rounding errors do not
    /// accumulate.
    pub fn values(&self) -> Result<Vec<f64>, SimError> {
        if !(self.start.is_finite() && self.stop.is_finite() && self.step.is_finite()) {
            return Err(SimError::InvalidSweep(
                "start, stop and step must be finite numbers".into(),
            ));
        }
        if self.step == 0.0 {
            return Err(SimError::InvalidSweep("step must not be zero".into()));
        }
        let steps = (self.stop - self.start) / self.step;
        // Allow a little rounding slack so that e.g. 0 to 1 in steps of 0.1 includes 1.
        const SLACK: f64 = 1e-9;
        if steps < -SLACK {
            return Err(SimError::InvalidSweep(format!(
                "a step of {} never gets from {} to {}",
                self.step, self.start, self.stop
            )));
        }
        let count = (steps + SLACK).floor() + 1.0;
        if count > MAX_SWEEP_POINTS as f64 {
            return Err(SimError::InvalidSweep(format!(
                "the sweep would have {count} points; the limit is {MAX_SWEEP_POINTS}"
            )));
        }
        Ok((0..count as usize)
            .map(|k| self.start + k as f64 * self.step)
            .collect())
    }
}

#[derive(Debug, Clone)]
struct Unknown {
    name: String,
    kind: SignalKind,
}

/// A circuit prepared for simulation: topology checked, unknowns numbered and matrix
/// entries reserved. Runs any number of analyses.
#[derive(Debug)]
pub struct Simulator {
    circuit: Circuit,
    options: SimOptions,
    unknowns: Vec<Unknown>,
    node_unknowns: usize,
    current_names: Vec<String>,
    system: MnaSystem,
    solver: Box<dyn LinearSolver>,
    nonlinear: bool,
}

impl Simulator {
    /// Prepares `circuit` with default options.
    pub fn new(circuit: Circuit) -> Result<Self, SimError> {
        Self::with_options(circuit, SimOptions::default())
    }

    /// Prepares `circuit` with the given options.
    pub fn with_options(mut circuit: Circuit, options: SimOptions) -> Result<Self, SimError> {
        topology::check(&circuit)?;

        let node_unknowns = circuit.node_count() - 1;
        let mut unknowns: Vec<Unknown> = (1..circuit.node_count())
            .map(|i| Unknown {
                name: format!("V({})", circuit.node_name(NodeId::from_index(i))),
                kind: SignalKind::Voltage,
            })
            .collect();

        // Branch currents come after the node voltages.
        let mut branch_lookup = HashMap::new();
        let mut branch_ranges = Vec::with_capacity(circuit.devices().len());
        for device in circuit.devices() {
            let start = unknowns.len();
            let count = device.branch_count();
            if count > 0 {
                branch_lookup.insert(device.name().to_ascii_lowercase(), start);
            }
            for k in 0..count {
                let name = if count == 1 {
                    format!("I({})", device.name())
                } else {
                    format!("I({})#{k}", device.name())
                };
                unknowns.push(Unknown {
                    name,
                    kind: SignalKind::Current,
                });
            }
            branch_ranges.push(start..start + count);
        }

        let mut pattern = PatternBuilder::default();
        for (device, own_branches) in circuit.devices_mut().iter_mut().zip(branch_ranges) {
            let mut ctx = SetupContext {
                own_branches,
                branch_lookup: &branch_lookup,
                pattern: &mut pattern,
            };
            device.setup(&mut ctx)?;
        }

        let system = MnaSystem::new(unknowns.len(), pattern.into_entries());
        let mut solver: Box<dyn LinearSolver> = Box::new(DenseLu::new());
        solver
            .analyze(system.size, &system.pattern)
            .map_err(|e| SimError::Solver(e.to_string()))?;

        let nonlinear = circuit.devices().iter().any(|d| d.is_nonlinear());
        let current_names = circuit
            .devices()
            .iter()
            .flat_map(|d| d.current_names())
            .collect();

        Ok(Self {
            circuit,
            options,
            unknowns,
            node_unknowns,
            current_names,
            system,
            solver,
            nonlinear,
        })
    }

    /// The simulated circuit.
    pub fn circuit(&self) -> &Circuit {
        &self.circuit
    }

    /// The numerical options in use.
    pub fn options(&self) -> &SimOptions {
        &self.options
    }

    /// Computes the DC operating point (`.op`).
    pub fn op(&mut self) -> Result<Dataset, SimError> {
        let mut x = vec![0.0; self.system.size];
        self.solve_dc(&mut x, "DC operating point")?;
        let mut dataset = self.empty_dataset(AnalysisKind::OperatingPoint, None);
        self.record(&x, &mut dataset);
        Ok(dataset)
    }

    /// Runs a DC sweep (`.dc`). The source gets its original value back afterwards, even
    /// if the sweep fails.
    pub fn dc_sweep(&mut self, sweep: &DcSweep) -> Result<Dataset, SimError> {
        let index = self
            .circuit
            .device_index(&sweep.source)
            .ok_or_else(|| SimError::UnknownDevice(sweep.source.clone()))?;
        let values = sweep.values()?;

        let device = &mut self.circuit.devices_mut()[index];
        let name = device.name().to_string();
        let source = device
            .as_source_mut()
            .ok_or_else(|| SimError::NotSweepable(name.clone()))?;
        let original = source.dc_value();
        let axis = Signal::new(name, source.quantity());

        let mut dataset = self.empty_dataset(AnalysisKind::DcSweep, Some(axis));
        let mut x = vec![0.0; self.system.size];
        let mut outcome = Ok(());
        for value in values {
            self.set_source_value(index, value);
            if let Err(e) = self.solve_dc(&mut x, "DC sweep") {
                outcome = Err(e);
                break;
            }
            if let Some(axis) = dataset.axis.as_mut() {
                axis.values.push(value);
            }
            self.record(&x, &mut dataset);
        }
        self.set_source_value(index, original);
        outcome.map(|()| dataset)
    }

    fn set_source_value(&mut self, index: usize, value: f64) {
        if let Some(source) = self.circuit.devices_mut()[index].as_source_mut() {
            source.set_dc_value(value);
        }
    }

    /// Newton-Raphson on the DC equations, starting from `x` and leaving the solution in
    /// it. A linear circuit needs a single solve.
    fn solve_dc(&mut self, x: &mut [f64], analysis: &str) -> Result<usize, SimError> {
        let max_iterations = if self.nonlinear {
            self.options.dc_max_iterations
        } else {
            1
        };
        let mut next = vec![0.0; x.len()];
        for iteration in 1..=max_iterations {
            self.load(x, 1.0);
            self.solver
                .factor(&self.system.values)
                .map_err(|e| self.solver_error(e))?;
            next.copy_from_slice(&self.system.rhs);
            self.solver
                .solve(&mut next)
                .map_err(|e| self.solver_error(e))?;
            let converged = !self.nonlinear || self.converged(x, &next);
            x.copy_from_slice(&next);
            if converged {
                return Ok(iteration);
            }
        }
        Err(SimError::NoConvergence {
            analysis: analysis.to_string(),
            iterations: max_iterations,
        })
    }

    fn load(&mut self, x: &[f64], source_scale: f64) {
        self.system.clear();
        let ctx = LoadContext {
            x: Solution::new(x),
            source_scale,
            gmin: self.options.gmin,
        };
        let mut stamper = self.system.stamper();
        for device in self.circuit.devices() {
            device.load(&ctx, &mut stamper);
        }
    }

    /// SPICE convergence test: every unknown changed by less than
    /// `reltol·|value| + vntol` (voltages) or `+ abstol` (currents).
    fn converged(&self, old: &[f64], new: &[f64]) -> bool {
        let o = &self.options;
        old.iter()
            .zip(new)
            .zip(&self.unknowns)
            .all(|((&a, &b), unknown)| {
                let absolute = match unknown.kind {
                    SignalKind::Current => o.abstol,
                    _ => o.vntol,
                };
                (a - b).abs() <= o.reltol * a.abs().max(b.abs()) + absolute
            })
    }

    fn solver_error(&self, error: SolverError) -> SimError {
        match error {
            SolverError::Singular { unknown } => SimError::Singular {
                unknown: self
                    .unknowns
                    .get(unknown)
                    .map_or_else(|| format!("unknown #{unknown}"), |u| u.name.clone()),
            },
            other => SimError::Solver(other.to_string()),
        }
    }

    fn empty_dataset(&self, analysis: AnalysisKind, axis: Option<Signal>) -> Dataset {
        let voltages = self.unknowns[..self.node_unknowns]
            .iter()
            .map(|u| Signal::new(u.name.clone(), SignalKind::Voltage));
        let currents = self
            .current_names
            .iter()
            .map(|name| Signal::new(name.clone(), SignalKind::Current));
        Dataset {
            analysis,
            axis,
            signals: voltages.chain(currents).collect(),
        }
    }

    /// Appends one point: every node voltage, then every device current.
    fn record(&self, x: &[f64], dataset: &mut Dataset) {
        let (voltages, currents) = dataset.signals.split_at_mut(self.node_unknowns);
        for (signal, &value) in voltages.iter_mut().zip(x) {
            signal.values.push(value);
        }
        let ctx = LoadContext {
            x: Solution::new(x),
            source_scale: 1.0,
            gmin: self.options.gmin,
        };
        let mut values = Vec::with_capacity(currents.len());
        for device in self.circuit.devices() {
            device.currents(&ctx, &mut values);
        }
        debug_assert_eq!(
            values.len(),
            currents.len(),
            "a device reported the wrong number of currents"
        );
        for (signal, value) in currents.iter_mut().zip(values) {
            signal.values.push(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sweep(start: f64, stop: f64, step: f64) -> Result<Vec<f64>, SimError> {
        DcSweep {
            source: "V1".into(),
            start,
            stop,
            step,
        }
        .values()
    }

    #[test]
    fn sweep_values_include_both_ends() {
        assert_eq!(
            sweep(0.0, 5.0, 1.0).unwrap(),
            vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0]
        );
        assert_eq!(sweep(0.0, 1.0, 0.1).unwrap().len(), 11);
        assert_eq!(sweep(5.0, 0.0, -2.5).unwrap(), vec![5.0, 2.5, 0.0]);
        assert_eq!(sweep(1.0, 1.0, 1.0).unwrap(), vec![1.0]);
    }

    #[test]
    fn sweep_rejects_bad_ranges() {
        assert!(sweep(0.0, 5.0, 0.0).is_err());
        assert!(sweep(0.0, 5.0, -1.0).is_err());
        assert!(sweep(0.0, f64::NAN, 1.0).is_err());
        assert!(sweep(0.0, 1.0, 1e-12).is_err());
    }
}
