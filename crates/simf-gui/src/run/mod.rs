//! Running simulations from the window, without egui, so it is tested without one.
//!
//! - [`command`]: the simulation command as the dialog's fields, read from and written
//!   back to its text.
//! - [`worker`]: a simulation on its own thread, its progress, and Stop.
//! - [`live`]: a live run, paced to real time, worked while it runs.
//! - [`generator`]: a function generator's front panel: its values, the digit its knob
//!   turns, its keypad, the picture of one period.
//! - [`glow`]: how bright a glowing part is, from its average current.
//! - [`meter`]: what a meter reads over a window of time.
//! - [`scope`]: what an oscilloscope shows: settings, trigger, sweeps, measurements.
//! - [`sheet`]: what errors and results mean on the schematic: the items an error
//!   names, the values of an operating point, the signal a click plots.

pub mod command;
pub mod generator;
pub mod glow;
pub mod lamp;
mod listener;
pub mod live;
pub mod meter;
pub mod scope;
pub mod serial;
pub mod sheet;
pub mod worker;

pub use command::{Analysis, Fields, Spacing};
pub use glow::Glow;
pub use live::{Clock, Command, End, LiveJob, ManualClock, Output, State, Status, WallClock};
pub use meter::{Reading, Window, over};
pub use serial::{
    BAUDS, ChipLine, DEFAULT_BAUD, Ending, HEX_ROW_BYTES, LAMP_SECONDS, Line, Listening,
    MonitorSettings, TERMINAL_BYTES, TEXT_ROW_BYTES, Terminal, USART0, UsbLine, UsbLines, View,
    add_usb_lines, chip_gpios, chip_lines, has_baud, hex, is_line, is_uart1, lamp, line_bytes,
    shown, stamp, typed_line, typed_settings,
};
pub use sheet::{LabelKind, OpLabel, glow_pins, named_items, nearest, op_labels};
pub use worker::{Finished, Job, Outcome, Progress, Request};
