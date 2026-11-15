//! # simf-netlist
//!
//! Reads LTspice-flavored SPICE netlists, builds a [`simf_core::Circuit`] from them and
//! runs their analyses. Using the same dialect as LTspice means one netlist file can
//! run in both simulators.
//!
//! ```
//! let netlist = simf_netlist::parse("divider\nV1 in 0 10\nR1 in out 1k\nR2 out 0 2k\n.op\n")?;
//! let results = simf_netlist::simulate(&netlist)?;
//! let v_out = results.runs[0].datasets[0].signal("V(out)").unwrap().values[0];
//! assert!((v_out - 20.0 / 3.0).abs() < 1e-12);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod ast;
mod behavioral;
mod build;
mod digital;
mod elaborate;
mod models;
mod parser;
mod step;
mod waveform;

pub use ast::{
    Analysis, AnalysisCommand, DigitalModel, DigitalParams, DigitalSpec, DigitalSupply, Element,
    ElementKind, InitialCondition, InitialTarget, ModelDef, Netlist, OptionEntry, PolyControls,
    PolyOutput, RuleDef, SourceSpec, StateDef, SwitchControl, WaveformSpec,
};
pub use build::{BuildError, Run, RunError, RunSettings, Simulation, simulate, simulate_with};
pub use parser::{ParseError, included_files, parse, parse_file, parse_file_with_libraries};
pub use simf_expr::parse_value;
pub use step::{Step, StepTarget};
pub use waveform::WaveformDefaults;
