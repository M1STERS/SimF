//! # simf-core
//!
//! The SimF simulation engine. It builds circuit equations with Modified Nodal
//! Analysis (MNA), solves them with a pluggable [`solver::LinearSolver`], and runs
//! analyses (DC operating point and DC sweep in this phase; transient and AC later).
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
//! Ideal primitive elements (R, V, I and the controlled sources E/G/F/H) live in
//! [`elements`]. Physical semiconductor models will live in their own crate.

mod analysis;
mod circuit;
mod dataset;
mod device;
pub mod elements;
mod error;
mod matrix;
mod options;
pub mod solver;
mod topology;

pub use analysis::{DcSweep, Simulator};
pub use circuit::{Circuit, NodeId};
pub use dataset::{AnalysisKind, Dataset, Signal, SignalKind};
pub use device::{
    DcEdge, Device, IndependentSource, LoadContext, SetupContext, Slot, Solution, Stamper,
};
pub use error::SimError;
pub use options::SimOptions;
