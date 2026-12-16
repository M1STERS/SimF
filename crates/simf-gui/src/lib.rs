//! SimF's graphical interface: the window, apart from `main`, so that tests can drive
//! it headless with `egui_kittest`.
//!
//! The schematic itself (its file, undo, nets and netlist) is `simf_schematic`'s; this
//! crate only shows it.

mod app;
mod canvas;
mod editor;
mod properties;
pub mod run;
mod runner;
pub mod waves;

pub use app::{SerialPort, SimfApp};
pub use canvas::{KNOB_NOTCH, KNOB_TRAVEL, View};
pub use editor::Tool;
