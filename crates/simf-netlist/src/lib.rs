//! # simf-netlist
//!
//! Reads LTspice-flavored SPICE netlists, builds a [`simf_core::Circuit`] from them and
//! runs their analyses. Using the same dialect as LTspice means one netlist file can
//! run in both simulators.
//!
//! ```
//! let netlist = simf_netlist::parse("divider\nV1 in 0 10\nR1 in out 1k\nR2 out 0 2k\n.op\n")?;
//! let results = simf_netlist::simulate(&netlist)?;
//! let v_out = results.datasets[0].signal("V(out)").unwrap().values[0];
//! assert!((v_out - 20.0 / 3.0).abs() < 1e-12);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod ast;
mod build;
mod models;
mod parser;
mod value;
mod waveform;

pub use ast::{
    Analysis, AnalysisCommand, Element, ElementKind, InitialCondition, InitialTarget, ModelDef,
    Netlist, OptionEntry, SourceSpec, SwitchControl, WaveformSpec,
};
pub use build::{BuildError, RunError, Simulation, simulate};
pub use parser::{ParseError, parse};
pub use value::parse_value;
pub use waveform::WaveformDefaults;
