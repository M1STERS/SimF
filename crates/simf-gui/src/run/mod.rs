//! Running simulations from the window, without egui, so it is tested without one.
//!
//! - [`command`]: the simulation command as the dialog's fields, read from and written
//!   back to its text.
//! - [`worker`]: a simulation on its own thread, its progress, and Stop.
//! - [`live`]: a live run, paced to real time, worked while it runs.
//! - [`glow`]: how bright a glowing part is, from its average current.
//! - [`sheet`]: what errors and results mean on the schematic: the items an error
//!   names, the values of an operating point, the signal a click plots.

pub mod command;
pub mod glow;
pub mod live;
pub mod serial;
pub mod sheet;
pub mod worker;

pub use command::{Analysis, Fields, Spacing};
pub use glow::Glow;
pub use live::{Clock, Command, End, LiveJob, ManualClock, Output, State, Status, WallClock};
pub use serial::{BAUDS, DEFAULT_BAUD, Ending, Terminal, UsbLine, add_usb_lines, line_bytes};
pub use sheet::{LabelKind, OpLabel, Probe, glow_pins, named_items, nearest, op_labels, probe};
pub use worker::{Finished, Job, Outcome, Progress, Request};
