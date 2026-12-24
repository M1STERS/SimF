//! # simf-core
//!
//! The SimF simulation engine. It builds circuit equations with Modified Nodal
//! Analysis (MNA), solves them with a pluggable [`solver::LinearSolver`], and runs
//! analyses: DC operating point, DC sweep, transient and AC, for linear and nonlinear
//! circuits.
//!
//! ## How the pieces fit
//!
//! 1. A [`Circuit`] holds named nodes and [`Device`]s.
//! 2. [`Simulator::new`] checks the topology, gives every node and branch current an
//!    unknown, and lets each device reserve its matrix entries ([`Slot`]s) once.
//! 3. Each Newton iteration asks every device to [`Device::load`] its stamps, factors
//!    the matrix and solves it.
//! 4. Results come back as a [`Dataset`] of named [`Signal`]s, using the same naming
//!    as LTspice (`V(node)`, `I(device)`) so netlists and plots carry over.
//!
//! Ideal primitive elements (R, C, L, K, V, I and the controlled sources E/G/F/H) live
//! in [`elements`]; source waveforms in [`waveform`]. Semiconductor models live in the
//! `simf-devices` crate and plug in through [`Device`]: nonlinear devices linearize
//! themselves once per Newton iteration ([`Device::linearize`]), and DC solutions fall
//! back on gmin and source stepping ([`DcStrategy`]).
//!
//! ## Transient analysis
//!
//! [`Simulator::transient`] integrates the circuit in time with the trapezoidal rule
//! (default), Gear-2 or Backward Euler ([`IntegrationMethod`]). Each reactive device
//! keeps the history of its charge or flux ([`StateHistory`]) and estimates its local
//! truncation error, which sets the step size; source corners are hit exactly as
//! breakpoints.
//!
//! ## Parts simulated by events
//!
//! State variables and the rules that change them ([`events`]) give a circuit memory
//! that changes only at events. Whole parts can be simulated by events too, such as
//! the digital engine of `simf-digital`: a [`Subsystem`] reads analog voltages through
//! [`Watch`]es, whose crossings a transient locates in time, and sets analog nodes
//! through [`DigitalDriver`](elements::DigitalDriver) devices ([`subsystem`]).
//!
//! ## AC analysis
//!
//! [`Simulator::ac`] linearizes the circuit around its operating point and solves
//! `(G + jω·C)·x = b` for the phasors of every unknown at each frequency of an
//! [`AcSweep`]. `G` is the Jacobian the DC analysis already builds; devices add their
//! capacitances and the sources' AC values in [`Device::load_ac`].

mod analysis;
mod circuit;
mod control;
mod dataset;
mod device;
pub mod elements;
mod error;
pub mod events;
mod fixed_pivot;
mod integration;
mod matrix;
pub mod network;
mod options;
pub mod solver;
mod stats;
pub mod subsystem;
mod topology;
pub mod waveform;

pub use analysis::{
    AcScale, AcSweep, DcStrategy, DcSweep, NetworkEvent, Progress, Simulator, Transient,
    TransientRun,
};
pub use circuit::{Circuit, NodeId};
pub use control::RunControl;
pub use dataset::{AnalysisKind, Dataset, Signal, SignalKind};
pub use device::{
    AcContext, AcSolution, AcStamper, DcEdge, Device, IndependentSource, Iteration, LoadContext,
    Mode, SetupContext, Slot, Solution, Stamper,
};
pub use error::SimError;
pub use events::{Condition, Event, Formula, Rule};
pub use integration::{Integration, IntegrationMethod, StateHistory};
pub use network::{NetworkInput, NetworkOutput, Side};
pub use num_complex::Complex64;
pub use options::SimOptions;
pub use solver::SolverKind;
pub use stats::Statistics;
pub use subsystem::{DriverOutput, Segment, Settling, Subsystem, Watch};
