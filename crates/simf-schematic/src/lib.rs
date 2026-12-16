//! Schematic documents for SimF.
//!
//! A schematic is parts, wires, junctions, net labels and grounds on an integer grid,
//! with the simulation to run ([`Schematic`]). It is saved as a `.simf` file (TOML,
//! `format = 1`), kept open with undo and redo ([`Document`]), and read into a circuit
//! by writing its **netlist text** and handing that to `simf_netlist`
//! ([`generate`], [`parse`]): the GUI and the CLI build circuits the same way, and
//! "export netlist" writes exactly what is simulated.
//!
//! Nothing here depends on the GUI.

mod connect;
mod document;
mod edit;
mod file;
mod geometry;
mod history;
mod netlist;
mod symbol;

pub use connect::{
    Connection, Connectivity, Net, PinRef, Problem, connect, label_name_problem, valid_net_name,
};
pub use document::{
    Element, Ground, Item, ItemId, Junction, Label, Part, PartKind, Schematic, Wire,
};
pub use edit::{
    LABEL_CHAR_WIDTH, LABEL_HEIGHT, Pivot, add_wire, all_items, bounds, copy_items, default_value,
    delete_items, hit, is_connection_point, items_in, mirror_items, move_items, name_prefix, paste,
    place_part, rotate_items, rotate_items_about, turn_pivot,
};
pub use file::{EXTENSION, FORMAT, FileError};
pub use geometry::{MAX_COORDINATE, Point, Rotation, place, place_f, strictly_inside};
pub use history::{Document, UNDO_LEVELS};
pub use netlist::{
    Generated, LineSource, Parsed, SchematicError, generate, name_problem, parse, relative_paths,
};
pub use simf_components::{Align, Shape, SymbolPoint, TextPlace};
pub use symbol::{Catalog, Symbol, SymbolPin, box_symbol, element_symbol_name, model_type};

/// Whether `path` names a schematic file (its extension is `.simf`, in any case).
pub fn is_schematic(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}
