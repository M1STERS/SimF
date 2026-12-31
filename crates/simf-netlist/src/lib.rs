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
mod chip;
mod digital;
mod elaborate;
mod mcu;
mod models;
mod outputs;
mod parser;
mod results;
mod step;
mod uart;
mod waveform;

pub use ast::{
    Analysis, AnalysisCommand, AvrPart, DigitalModel, DigitalParams, DigitalSpec, DigitalSupply,
    Element, ElementKind, Esp32Firmware, Esp32c3Firmware, Firmware, InitialCondition,
    InitialTarget, LiveParameter, McuSpec, ModelDef, Netlist, OptionEntry, PolyControls,
    PolyOutput, RuleDef, SourceSpec, StateDef, SwitchControl, WaveformSpec,
};
pub use build::{
    BuildError, Run, RunError, RunSettings, Simulation, prepare, simulate, simulate_with,
};
pub use elaborate::{
    ModelSubcircuit, ParameterProblem, check_model_component, check_parameters, model_subcircuits,
    model_text,
};
pub use mcu::{DEFAULT_BOARD, DEFAULT_ESP32_BOARD, DEFAULT_ESP32C3_BOARD};
pub use outputs::{FourierCommand, SaveEntry};
pub use parser::{
    ParseError, ParseOptions, included_files, parse, parse_file, parse_file_with,
    parse_file_with_libraries, parse_with,
};
pub use results::{output_path, raw_plot};
pub use simf_expr::parse_value;
/// Compiling firmware from source code with arduino-cli, and building it with cargo, as
/// [`ParseOptions`] set them up.
pub use simf_mcu::{arduino, cargo, crates, host, progress};
pub use step::{Step, StepTarget};
pub use uart::Uart;
pub use waveform::WaveformDefaults;
