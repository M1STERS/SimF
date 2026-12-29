//! # simf-components
//!
//! Components written as files instead of Rust: a TOML file lists a component's pins,
//! parameters and parts, and the netlist uses it like a subcircuit:
//! `X1 in out ntc r25=10k temp=40`.
//!
//! ```toml
//! format = 1
//!
//! [component]
//! name = "ntc"
//! description = "NTC thermistor, B-parameter equation"
//! pins = ["a", "b"]
//!
//! [parameters]
//! r25  = { default = "10k", unit = "ohm", min = 0 }
//! beta = { default = 3950,  unit = "K" }
//! temp = { default = 25,    unit = "degC", min = -55, max = 150 }
//!
//! [[resistor]]
//! name = "r"
//! between = ["a", "b"]
//! value = "r25 * exp(beta * (1/(temp + 273.15) - 1/298.15))"
//! ```
//!
//! This crate reads such files ([`ComponentDef::parse`]) and finds them
//! ([`Library`]). Every check that does not depend on how the component is used is
//! made here, and every error names the file, the line and the key. Turning a
//! component into the elements of a circuit is the netlist's job (`simf-netlist`),
//! because it needs the caller's parameter values.
//!
//! ## What a file holds
//!
//! - `format = 1`, the version of the format.
//! - `[component]`: `name` (the file must be called `<name>.toml`), `description`,
//!   `pins` in the order an `X` line connects them, and `nodes`, the internal nodes.
//! - `[parameters]`: each a default (`r = "1k"`), or a table with `default`, `unit`,
//!   `min`, `max` and `description`. Defaults may use the other parameters. A table with
//!   `type = "text"` makes a text parameter, such as the name of a file
//!   ([`ParameterKind`]), which may have no default.
//! - Parts, each a `[[kind]]` table with a `name`: `resistor`, `capacitor`,
//!   `inductor`, `voltage_source`, `current_source` and `switch` connect `between`
//!   two nodes; `diode`, `npn`, `pnp`, `nmos` and `pmos` name their terminals and take
//!   an inline `model`; a `subcomponent` uses another component file; an `mcu` is a
//!   microcontroller of a model SimF has, which runs its program.
//! - `[subcircuit]`, in place of parts and memory: the component is a subcircuit of a
//!   vendor's model file ([`Subcircuit`]), which the user downloads.
//! - Memory: `[state]` gives state variables their initial values, and each `[[when]]`
//!   rule sets states (`set`) when its trigger (`if`) becomes true while the conditions
//!   in `while` hold.
//! - Digital parts: `buf`, `inv`, `and`, `nand`, `or`, `nor`, `xor`, `xnor`, `dflop`,
//!   `srflop`, `tristate` and `expression` (a logic formula of its inputs). They follow
//!   the supply that `[logic]` names ([`LogicTable`]), as a CMOS IC's gates do, and take
//!   its electrical keys ([`LogicKeys`]) unless they give their own.
//! - `[symbol]`: how a schematic editor draws the component and where its pins are
//!   ([`SymbolDef`]); the simulation ignores it. The built-in elements' symbols are
//!   files of their own ([`SHIPPED_SYMBOLS`]).
//!
//! ## Formulas
//!
//! Values are numbers or formulas in quotes, in SimF's expression language. What a
//! formula may read depends on its key:
//!
//! | Key | May read |
//! | --- | --- |
//! | parameter defaults, state initial values, `capacitor`/`inductor` values and `ic`, `ron`, `roff`, models, MOSFET `l`/`w`, a subcomponent's and an mcu's parameters | parameters (not text parameters, which formulas cannot read) |
//! | a switch's `closed` | parameters and states |
//! | `resistor`, `voltage_source` and `current_source` values, `if`, `while`, `set` | parameters, states, `time`, `V(node)`, `V(a, b)` and `I(part)` of a voltage source or an inductor |
//! | digital parts' `start_high` | parameters |
//! | digital parts' `threshold`, `hysteresis`, `tpd`, `tt`, `ten`, `tdis`, `rout`, `rhigh` and `rlow` | parameters and `V(supply, ground)` of `[logic]` |
//!
//! A node is a pin, an internal node or `0` (ground). A component's name may start with
//! a digit, as part numbers do (`74hc00`); other names start with a letter or `_`.

mod def;
mod error;
mod library;
mod read;
mod symbol;

pub use def::{
    BoolExpr, ComponentDef, Control, DigitalKind, GENERATOR_SHAPES, Generator, Glow, GlowColor,
    Instrument, InstrumentKind, Lamp, LampShows, Light, LightShape, Lights, LogicKeys, LogicTable,
    Meter, MeterMode, Origin, Parameter, ParameterKind, Part, PartKind, PixelPlace, Pixels,
    Polarity, Rule, ScreenPlace, SerialLine, Shaft, Sound, State, Subcircuit, Text, TurnedBy,
    check_generator_value,
};
pub use error::ComponentError;
pub use library::{Library, SHIPPED, SHIPPED_SYMBOLS, Shipped, shipped_symbol};
pub use symbol::{
    Align, ControlArea, MAX_PIXELS, MAX_SYMBOL_COORDINATE, Motion, Move, Shape, SymbolDef,
    SymbolPinDef, SymbolPoint, TextPlace, WordOf,
};
