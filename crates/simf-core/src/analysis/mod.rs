use std::collections::HashMap;

use crate::matrix::{MnaSystem, PatternBuilder};
use crate::solver::{DenseLu, LinearSolver, SolverError};
use crate::{
    AnalysisKind, Circuit, Dataset, Integration, Iteration, LoadContext, Mode, NodeId,
    SetupContext, Signal, SignalKind, SimError, SimOptions, Slot, Solution, topology,
};

mod ac;
mod newton;
mod transient;

pub use ac::{AcScale, AcSweep};
pub use newton::DcStrategy;
pub use transient::Transient;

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

/// What one solve is about: the mode, the time, the integration formula of a transient
/// step, node voltages forced by `.ic` or `.nodeset`, and the state of the convergence
/// aids.
#[derive(Debug, Clone, Copy)]
struct Point<'a> {
    mode: Mode,
    time: f64,
    integration: Option<&'a Integration>,
    /// `(row, volts)`: the node's equation is replaced by `V(node) = volts`.
    forced: &'a [(usize, f64)],
    /// Multiplier for independent sources (and forced voltages): below 1 during source
    /// stepping.
    source_scale: f64,
    /// Conductance from every node to ground during gmin stepping, in siemens.
    diag_gmin: f64,
}

impl Point<'_> {
    const DC: Point<'static> = Point {
        mode: Mode::Dc,
        time: 0.0,
        integration: None,
        forced: &[],
        source_scale: 1.0,
        diag_gmin: 0.0,
    };
}

/// A circuit prepared for simulation: topology checked, unknowns numbered and matrix
/// entries reserved. Runs any number of analyses.
#[derive(Debug)]
pub struct Simulator {
    circuit: Circuit,
    options: SimOptions,
    unknowns: Vec<Unknown>,
    /// Rows of the circuit's named nodes: the first unknowns, and the only voltages
    /// reported.
    named_nodes: usize,
    current_names: Vec<String>,
    /// How many currents each device reports.
    current_counts: Vec<usize>,
    system: MnaSystem,
    solver: Box<dyn LinearSolver>,
    nonlinear: bool,
    /// The diagonal entry of every node row.
    diagonal: Vec<Slot>,
    /// For every node row, the indices of its matrix entries.
    row_entries: Vec<Vec<usize>>,
    /// Nodes that only capacitors connect: they have no DC solution.
    no_dc_path: Vec<String>,
    /// The conductance `.options rshunt` puts from every node to ground.
    shunt: Option<f64>,
    /// Node voltages from `.nodeset`: held during the first DC solution, then released.
    nodesets: Vec<(usize, f64)>,
    /// How the last DC solution from scratch was found.
    last_dc_strategy: Option<DcStrategy>,
    /// The matrix values of the last successful factorization.
    factored: Option<Vec<f64>>,
}

impl Simulator {
    /// Prepares `circuit` with default options.
    pub fn new(circuit: Circuit) -> Result<Self, SimError> {
        Self::with_options(circuit, SimOptions::default())
    }

    /// Prepares `circuit` with the given options.
    pub fn with_options(mut circuit: Circuit, options: SimOptions) -> Result<Self, SimError> {
        if let Some(ohms) = options.rshunt
            && !(ohms.is_finite() && ohms > 0.0)
        {
            return Err(SimError::InvalidOption {
                name: "rshunt".into(),
                reason: format!("the resistance must be positive, got {ohms}"),
            });
        }
        let no_dc_path = topology::check(&circuit, options.rshunt.is_some())?
            .into_iter()
            .map(|node| circuit.node_name(node).to_string())
            .collect();
        let shunt = options.rshunt.map(|ohms| 1.0 / ohms);

        let named_nodes = circuit.node_count() - 1;
        let mut unknowns: Vec<Unknown> = (1..circuit.node_count())
            .map(|i| Unknown {
                name: format!("V({})", circuit.node_name(NodeId::from_index(i))),
                kind: SignalKind::Voltage,
            })
            .collect();

        // Internal nodes come right after the named ones, so their ids continue the
        // circuit's numbering.
        let mut node_ranges = Vec::with_capacity(circuit.devices().len());
        let mut next_node = circuit.node_count();
        for device in circuit.devices() {
            let count = device.internal_node_count();
            for k in 0..count {
                unknowns.push(Unknown {
                    name: format!("V({}#{k})", device.name()),
                    kind: SignalKind::Voltage,
                });
            }
            node_ranges.push(next_node..next_node + count);
            next_node += count;
        }
        let node_unknowns = unknowns.len();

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
        for ((device, own_branches), own_nodes) in circuit
            .devices_mut()
            .iter_mut()
            .zip(branch_ranges)
            .zip(node_ranges)
        {
            let mut ctx = SetupContext {
                own_branches,
                own_nodes,
                branch_lookup: &branch_lookup,
                pattern: &mut pattern,
            };
            device.setup(&mut ctx)?;
        }
        // Every node row gets a diagonal entry, for `rshunt`, gmin stepping and forcing
        // node voltages with `.ic` and `.nodeset`.
        let diagonal: Vec<Slot> = (0..node_unknowns)
            .map(|row| pattern.slot(Some(row), Some(row)))
            .collect();

        let system = MnaSystem::new(unknowns.len(), pattern.into_entries());
        let mut row_entries = vec![Vec::new(); node_unknowns];
        for (index, &(row, _)) in system.pattern.iter().enumerate() {
            if row < node_unknowns {
                row_entries[row].push(index);
            }
        }
        let mut solver: Box<dyn LinearSolver> = Box::new(DenseLu::<f64>::new());
        solver
            .analyze(system.size, &system.pattern)
            .map_err(|e| SimError::Solver(e.to_string()))?;

        let nonlinear = circuit.devices().iter().any(|d| d.is_nonlinear());
        let names: Vec<Vec<String>> = circuit
            .devices()
            .iter()
            .map(|d| d.current_names())
            .collect();
        let current_counts = names.iter().map(Vec::len).collect();
        let current_names = names.into_iter().flatten().collect();

        Ok(Self {
            circuit,
            options,
            unknowns,
            named_nodes,
            current_names,
            current_counts,
            system,
            solver,
            nonlinear,
            diagonal,
            row_entries,
            no_dc_path,
            shunt,
            nodesets: Vec::new(),
            last_dc_strategy: None,
            factored: None,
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

    /// How the last DC solution from scratch (an operating point, the first point of a
    /// sweep, the start of a transient) was found: `None` before the first one.
    pub fn last_dc_strategy(&self) -> Option<DcStrategy> {
        self.last_dc_strategy
    }

    /// Sets `.nodeset` voltages: initial guesses for the DC solutions that start from
    /// scratch (`.op`, the first point of `.dc`, the initial point of `.tran`). The nodes
    /// are held at these voltages for a first solution, then released, as in SPICE3.
    pub fn set_nodesets(&mut self, nodesets: &[(String, f64)]) -> Result<(), SimError> {
        self.nodesets = self.forced_rows(nodesets)?;
        Ok(())
    }

    /// Rows of the named nodes, with their voltages.
    fn forced_rows(&self, voltages: &[(String, f64)]) -> Result<Vec<(usize, f64)>, SimError> {
        voltages
            .iter()
            .map(|(name, volts)| {
                if !volts.is_finite() {
                    return Err(SimError::InvalidParameter {
                        device: format!("V({name})"),
                        reason: format!("the voltage must be a finite number, got {volts}"),
                    });
                }
                self.circuit
                    .find_node(name)
                    .and_then(|node| node.row())
                    .map(|row| (row, *volts))
                    .ok_or_else(|| SimError::UnknownNode(name.clone()))
            })
            .collect()
    }

    /// Fails if some nodes only capacitors connect, since they have no DC solution.
    fn require_dc_path(&self) -> Result<(), SimError> {
        if self.no_dc_path.is_empty() {
            Ok(())
        } else {
            Err(SimError::NoDcPath {
                nodes: self.no_dc_path.clone(),
            })
        }
    }

    /// Computes the DC operating point (`.op`).
    pub fn op(&mut self) -> Result<Dataset, SimError> {
        self.require_dc_path()?;
        let mut x = vec![0.0; self.system.size];
        self.solve_dc(&mut x, &Point::DC, "DC operating point")?;
        let mut dataset = self.empty_dataset(AnalysisKind::OperatingPoint, None);
        self.record(&x, &Point::DC, &mut dataset);
        Ok(dataset)
    }

    /// Runs a DC sweep (`.dc`). The source gets its original value back afterwards, even
    /// if the sweep fails.
    pub fn dc_sweep(&mut self, sweep: &DcSweep) -> Result<Dataset, SimError> {
        self.require_dc_path()?;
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
        for (i, value) in values.into_iter().enumerate() {
            self.set_source_value(index, value);
            // The first point starts from scratch, the others from the previous one.
            let solved = if i == 0 {
                self.solve_dc(&mut x, &Point::DC, "DC sweep")
            } else {
                self.solve_dc_from(&mut x, &Point::DC, "DC sweep")
            };
            if let Err(e) = solved {
                outcome = Err(e);
                break;
            }
            if let Some(axis) = dataset.axis.as_mut() {
                axis.values.push(value);
            }
            self.record(&x, &Point::DC, &mut dataset);
        }
        self.set_source_value(index, original);
        outcome.map(|()| dataset)
    }

    fn set_source_value(&mut self, index: usize, value: f64) {
        if let Some(source) = self.circuit.devices_mut()[index].as_source_mut() {
            source.set_dc_value(value);
        }
    }

    /// Factors the matrix, unless it is identical to the one factored last time (a
    /// linear circuit at a constant time step, or a linear DC sweep).
    fn factor(&mut self) -> Result<(), SimError> {
        if self.factored.as_deref() == Some(self.system.values.as_slice()) {
            return Ok(());
        }
        self.factored = None;
        self.solver
            .factor(&self.system.values)
            .map_err(|e| self.solver_error(e))?;
        self.factored = Some(self.system.values.clone());
        Ok(())
    }

    fn context<'a>(
        &self,
        x: &'a [f64],
        point: &Point<'a>,
        iteration: Iteration,
    ) -> LoadContext<'a> {
        LoadContext {
            x: Solution::new(x),
            iteration,
            source_scale: point.source_scale,
            gmin: self.options.gmin,
            reltol: self.options.reltol,
            abstol: self.options.abstol,
            mode: point.mode,
            time: point.time,
            integration: point.integration,
        }
    }

    /// Builds the equations of `point` around the iterate `x`. Returns `true` if a
    /// nonlinear device limited its voltages.
    fn load(&mut self, x: &[f64], point: &Point<'_>, iteration: Iteration) -> bool {
        let ctx = self.context(x, point, iteration);
        let mut limited = false;
        if self.nonlinear {
            for device in self.circuit.devices_mut() {
                limited |= device.linearize(&ctx);
            }
        }
        self.system.clear();
        let mut stamper = self.system.stamper();
        for device in self.circuit.devices() {
            device.load(&ctx, &mut stamper);
        }
        let shunt = self.shunt.unwrap_or(0.0) + point.diag_gmin;
        if shunt > 0.0 {
            for &slot in &self.diagonal {
                stamper.add(slot, shunt);
            }
        }
        for &(row, volts) in point.forced {
            for &entry in &self.row_entries[row] {
                self.system.values[entry] = 0.0;
            }
            if let Some(diagonal) = self.diagonal[row].index() {
                self.system.values[diagonal] = 1.0;
            }
            self.system.rhs[row] = volts * point.source_scale;
        }
        limited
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
        let voltages = self.unknowns[..self.named_nodes]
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
    fn record(&self, x: &[f64], point: &Point<'_>, dataset: &mut Dataset) {
        let (voltages, currents) = dataset.signals.split_at_mut(self.named_nodes);
        for (signal, &value) in voltages.iter_mut().zip(x) {
            signal.values.push(value);
        }
        let ctx = self.context(x, point, Iteration::Next);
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
