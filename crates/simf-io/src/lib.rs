//! # simf-io
//!
//! Waveform file formats:
//! - [`raw`]: the SPICE `.raw` format as written by LTspice and ngspice. Reading it
//!   opens their files in SimF; writing it lets existing waveform viewers display SimF
//!   results.
//! - [`csv`]: plain CSV for spreadsheets and scripts.
//! - [`results`]: SimF's own format, which keeps everything a simulation gave.

pub mod csv;
pub mod raw;
pub mod results;

pub use num_complex::Complex64;

pub use raw::{
    RawData, RawError, RawPlot, RawVariable, read_raw, read_raw_file, replace_title, write_raw,
    write_raw_file,
};
pub use results::{
    Results, ResultsError, ResultsRun, is_results, read_results, read_results_file, write_results,
    write_results_file,
};
