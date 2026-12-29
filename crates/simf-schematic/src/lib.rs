//! Schematic documents for SimF.
//!
//! A schematic is parts, wires, junctions, net labels and grounds on an integer grid,
//! with the simulation to run ([`Schematic`]; without one, [`DEFAULT_TRANSIENT`]). It is saved as a `.simf` file (TOML,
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
mod label;
mod netlist;
mod probe;
mod route;
mod symbol;
mod text;

pub use connect::{
    Connection, Connectivity, Net, PinRef, Problem, connect, label_name_problem, valid_net_name,
};
pub use document::{
    Element, Ground, Item, ItemId, Junction, Label, Part, PartKind, Probe, ProbeKind, Schematic,
    Wire,
};
pub use edit::{
    Pivot, TagBoxes, add_wire, all_items, bounds, copy_items, default_value, delete_items, hit,
    hit_drawn, is_connection_point, items_in, mirror_items, move_items, name_prefix, paste,
    place_part, rotate_items, rotate_items_about, turn_pivot,
};
pub use file::{EXTENSION, FORMAT, FileError};
pub use geometry::{MAX_COORDINATE, Point, Rotation, place, place_f, strictly_inside};
pub use history::{Document, UNDO_LEVELS};
pub use label::{
    LABEL_CHAR_WIDTH, LABEL_HEIGHT, LABEL_LEAD, LABEL_MARK, LabelPlace, LabelText, caption_boxes,
    captions_beside, label_places,
};
pub use netlist::{
    DEFAULT_TRANSIENT, Generated, LineSource, Parsed, SchematicError, analysis_named, generate,
    generate_with_command, has_analysis, is_analysis, name_problem, parse, relative_paths,
};
pub use probe::{
    PROBE_STEM, PROBE_TAG_HEIGHT, PROBE_TAG_WIDTH, ProbePlace, Reading, flows_in, nets_at,
    pin_reading, probe_fallback, probe_place, probe_reading,
};
pub use route::{plain_way, route};
pub use simf_components::{Align, Shape, SymbolPoint, TextPlace};
pub use symbol::{Catalog, Symbol, SymbolPin, box_symbol, element_symbol_name, model_type};
pub use text::{SheetText, TextSize};

/// Whether `path` names a schematic file (its extension is `.simf`, in any case).
pub fn is_schematic(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}
