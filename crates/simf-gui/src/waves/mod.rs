//! The waveform viewer.
//!
//! - [`store`]: the points of each run and the min/max pyramid every pixel column is
//!   drawn from, with appends and thinning for live runs.
//! - `feed`: a live run's points on their way there, thinned on other threads.
//! - [`scale`]: axis ticks, number formats, dB and phase.
//! - [`load`]: `.raw` files (SimF's and LTspice's) turned into plots.
//! - `view`: the egui part, which draws and turns the pointer and keys into calls.
//!
//! Only `view` uses egui, so the rest is tested without a window.

mod feed;
pub mod load;
pub mod scale;
pub mod store;
mod view;

pub use load::{Plot, PlotKind, Run, SignalInfo, Waves};
pub use store::{BLOCK, Extremes, LIVE_BUDGET, THIN_TOLERANCE, Table, TableError};
pub use view::{LIST_HINT, MAX_TRACES, SHEET_HINT, Viewer};
