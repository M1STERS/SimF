# Architecture

## Crates

```text
             simf-gui                simf-cli
                  \                    /
                    simf-schematic
                            |
             simf-netlist  →  simf-components
                            |
                        simf-core
          /             |              \
  simf-devices     simf-digital     simf-mcu
                                     /       \
                              simf-avr    simf-esp32c3
                                               |
                                          simf-riscv (the RISC-V core)

  simf-parts (chips with logic of their own; on simf-core, used by simf-netlist)
  simf-expr (expressions)   simf-io (.raw, .simr, CSV)
  simf-radio (Espressif's radio driver, a Bluetooth controller, SimF's phone; on simf-core, used by
    simf-esp32, simf-esp32c3 and simf-gui)
  simf-net (the network a chip's Wi-Fi meets; on simf-core, used by simf-gui)
  simf-models (vendors' models the user downloads; on simf-netlist, used by both programs)
  simf-kicad (KiCad's schematics; on simf-schematic, used by both programs)
```

- **simf-core**: the engine. It must not depend on file formats or user interfaces.
  Its `elements` are the ideal primitives (R, C, L, K, sources, and the polynomial
  controlled sources).
- **simf-devices**: semiconductor models from their published equations: the diode,
  the Gummel-Poon bipolar transistor, the level-1 MOSFET, and the voltage- and
  current-controlled switches: SPICE3's, with hysteresis, and PSpice's `VSWITCH` and
  `ISWITCH`, whose resistance moves smoothly between `RON` and `ROFF`.
- **simf-digital**: the event-driven digital engine: logic values, gates, flip-flops
  and the event queue (see [Digital engine](#digital-engine)), and its bridges to the
  analog circuit (see [Analog–digital bridges](#analogdigital-bridges)).
- **simf-parts**: chips with logic of their own that a component file names with `[[chip]]`: a
  character display's controller, an I2C port expander, an OLED's controller, lights of any
  colour, drivers of digits and of a matrix, a remote control, sensors and clocks. Each works at the edges of its pins. `ChipSystem` is the subsystem of the first two and
  `ModuleSystem` of the others: there a chip is only its logic, behind the trait `Chip`, or `Device`
  for one with registers on an I2C bus. A sensor reads what it feels from voltages, which its
  component file makes from the knobs, at the moments it measures; a clock looks every 0.1 s whether it was set. They need
  no rollback, as `McuSystem` does: they never run ahead of the solver. What a display or a light shows goes to the window as a `Screen`
  (`Subsystem::take_screens`), beside the points.
- **simf-mcu**: microcontrollers in a circuit, whatever their core: the `Mcu` trait,
  the wiring of a processor's pins and inputs, and `McuSystem`, the subsystem that runs
  its program ahead of the solver and rolls it back (see [In a
  circuit](#in-a-circuit)); and compiling firmware from source code with arduino-cli
  (see [Compiling the firmware](#compiling-the-firmware)).
- **simf-avr**: the emulator of the ATmega328P and the ATmega2560: the core, memories and ports, running the
  program in its flash an instruction at a time, each with its cycles, and the chip
  behind `simf-mcu`'s trait: its pins' electrical values, its fuses, its reset logic
  and its clock (see [Microcontrollers](#microcontrollers)).
- **simf-riscv**: a RISC-V core, RV32IMC with Zicsr and Zifencei, machine and user
  modes, PMP and traps, behind a memory-bus trait, with no chip in it; and an ELF32
  reader (see [The RISC-V core](#the-risc-v-core)).
- **simf-esp32c3**: the ESP32-C3: the RISC-V core configured as the C3's, its memory
  map and flash image, the ROM functions programs call, run in Rust, the chip's own
  CSRs, the peripherals esp-hal's start and printing need, and the chip behind
  `simf-mcu`'s trait (see [The ESP32-C3](#the-esp32-c3)).
- **simf-xtensa**: the classic ESP32's core, an Xtensa LX6, behind a memory-bus trait, with no chip in
  it (see [The Xtensa core](#the-xtensa-core)).
- **simf-esp32**: the ESP32: two of those cores, its memory map and flash image, the ROM functions
  programs call, run in Rust, its peripherals, and the chip behind `simf-mcu`'s trait (see
  [The ESP32](#the-esp32)).
- **simf-radio**: Espressif's radio driver answered at its functions, a Bluetooth controller, and SimF's
  phone; on simf-core, used by simf-esp32, simf-esp32c3 and simf-gui (see
  [The radio](#the-radio)).
- **simf-net**: the network a chip's Wi-Fi meets, in memory only: it opens no socket (see
  [A chip's network and its page](#a-chips-network-and-its-page)).
- **simf-models**: the models of component vendors, which SimF does not ship: where to get
  those its own components need, a ZIP reader, the checks of a downloaded file, and the user's
  models folder. It has no network code. Only the two programs name that folder, so the engine
  and the tests do not see it (see [Vendors' models](vendor-models.md)).
- **simf-netlist**: turns SPICE text into a `Circuit`, runs its analyses and writes
  their results as `.raw` plots (see
  [From netlist to circuit](#from-netlist-to-circuit)).
- **simf-components**: component files, components written in TOML as a list of
  parts with formula values; it reads and checks them, and finds them (see
  [Component files](#component-files)). The schematic reads pins and parameters
  from it too.
- **simf-expr**: the expression language: parameter values, user functions (`.func`),
  the random functions, and formulas of the circuit with their derivatives (see
  [Expressions](#expressions)).
- **simf-io**: waveform file formats.
- **simf-schematic**: schematic documents: `.simf` files, undo and redo, which pins
  the wires connect, the netlist text a schematic is simulated from (see
  [Schematics](#schematics)), and what its probes read (`probe.rs`). It has no GUI
  dependency, and needs the engine's Rust.
- **simf-kicad**: reads KiCad's schematics. `nets.rs` finds what is connected, by rules read from
  what KiCad itself connects; `plan.rs` says what each symbol becomes, or what must be asked;
  `draw.rs` draws it, compares each net with KiCad's pin by pin, and refuses a drawing that
  differs. A file is data from outside: its depth, its size and its number of sheets are limited,
  and a sheet on another computer is not opened.
- **simf-gui**: the `simf-gui` window (egui and eframe): its look (`theme.rs`, where every
  colour and typeface is set, apart from a glowing part's light, which its component
  file gives, see [Themes](#themes); `icons.rs`, icons drawn as lines), the canvas, the
  tools, the parts list, the property pane, the drawer below the sheet, the waveform viewer (see [Waveforms](#waveforms)), running
  simulations (see [Running from the window](#running-from-the-window)) and live runs
  (see [Live runs from the window](#live-runs-from-the-window)). Its tests drive the
  window headless with `egui_kittest`. It alone needs
  Rust 1.95 (its own `rust-version`), for eframe 0.37;
  the other crates stay on 1.88.
- **simf-cli**: the `simf` command.

**The packages of a release** are made by `cargo xtask package` on Windows, and by the workflow
`release.yml` on a clean computer of GitHub's, which also installs, opens, updates and uninstalls SimF
(`tools/package/try.ps1`); it publishes nothing. The programs bring the C runtime with them
(`.cargo/config.toml`), and a package is refused if a program needs it from outside, opens a console it should
not, or names a folder of the computer that built it. The window has no console, so what it would write there on
starting it shows in a box, as does a
fault that ends SimF (`notice.rs`), and the programs it starts get no console window (`simf_mcu::host`).

## From netlist to circuit

The engine knows nothing about parameters, subcircuits or files. `simf-netlist`
resolves all three before it builds the `Circuit`, in three steps
(`elaborate.rs`):

1. **Lines.** The text is cut into logical lines: `+` continuations are joined and
   comments removed. An `.include` or `.lib` line is replaced by the lines of its
   file, which is looked up next to the file that names it and then in the library
   folders the caller gave (`--lib` in the CLI). Files may be UTF-8 or UTF-16, and
   text after a DOS end-of-file character (Ctrl-Z, which old vendor files end with) is
   dropped. A file that includes itself is an error.
2. **Scopes.** The lines are grouped into the top level and the body of every
   `.subckt`. A definition can contain other definitions.
3. **Expansion.** The top level is walked line by line. Every `{expression}` is
   replaced by its value, and the line then goes to the ordinary element and command
   parsers. An `X` line walks its subcircuit's body in the same way and renames what
   the body produces.

The result is a flat list of elements, which is all the builder and the engine see.

**Parameters** are evaluated when first used, so the order of `.param` lines does not
matter; a parameter defined in terms of itself is an error. Inside an instance the
values are, from the strongest: those on the `X` line (evaluated where the `X` line
is), the body's own `.param` lines, and the defaults on the `.subckt` line.

**Scoping is lexical.** A name that a subcircuit does not define is looked up in the
definition it is written inside, and so on out to the top level. It is not looked up in
the circuit that instantiates it. Models follow the same rule. A subcircuit therefore
means the same wherever it is used, and a parameter in the caller cannot change it by
accident.

**Names** in the flat circuit carry the path of instances, separated by colons:

| In the body of `X1` | In the flat circuit |
| --- | --- |
| A port | The node the `X` line connects it to |
| Node `0` | Ground, everywhere |
| Another node `n` | `X1:n` |
| Device `R1` | `X1:R1` (inside a nested instance, `X1:X2:R1`) |
| A `.model` defined in the body | `X1:name`, used only by that instance |
| A device another one refers to (the source of `F`, `H` and `W`, the inductors of `K`) | Renamed with it |

Results use these names: `V(x1:n)` and `I(X1:R1)`.

**Errors** name the file and the line inside it (`UA741.301 line 12: ...`). An error in
the main netlist gives just the line.

## Component files

A component file describes a part in TOML: its pins, its parameters, a list of parts
whose values are formulas, and memory as state variables and rules. No Rust is
written for it. `simf-components` reads the file into a `ComponentDef`, and
`simf-netlist` expands every instance of it as it expands a subcircuit instance.
[Writing components](components.md) is the guide for authors; this section is how it
works. The components shipped with SimF are the files of `library/components/`,
built into the program with `include_str!` (`SHIPPED`); a test checks that every file
of the folder is listed and loads.

```toml
format = 1

[component]
name = "schmitt"
pins = ["in", "out"]

[parameters]
high = { default = 3, unit = "V" }
low  = { default = 2, unit = "V" }

[state]
q = false

[[when]]
if = "V(in) > high"
set = { q = true }

[[when]]
if = "V(in) < low"
set = { q = false }

[[voltage_source]]
name = "drive"
between = ["out", "0"]
value = "5 * q"
```

**Reading** takes two passes. The first only asks whether the text is TOML and which
`format` it declares, so that a file from a newer SimF says so instead of listing keys
this version does not know. The second reads the tables with serde, each rejecting
unknown keys. The `toml` crate keeps a table's keys sorted, so where the order matters
(parameters, states, the assignments of a rule, parts of different kinds) it is
recovered from the keys' positions in the file. Then every check that does not depend
on how the component is used is made:

- names are letters, digits and `_`; pins, internal nodes, parts, states and rules are
  unique (not case-sensitive), and a state is not also a parameter;
- every node a part connects to is a pin, an internal node or `0`;
- every formula parses, and every name it reads exists and is one its key may read:

  | Key | May read |
  | --- | --- |
  | parameter defaults, state initial values, capacitor and inductor values, `ic`, `ron`, `roff`, models, MOSFET `l`/`w`, a subcomponent's and an mcu's parameters, a part's `when` | parameters (not text parameters) |
  | a switch's `closed` | parameters and states |
  | resistor and source values, `if`, `while`, `set` | parameters, states, `time`, `V(node)`, `V(a, b)`, and `I(part)` of a voltage source or an inductor |
  | digital parts' `start_high` | parameters |
  | digital parts' `threshold`, `hysteresis`, `tpd`, `tt`, `ten`, `tdis`, `rout`, `rhigh`, `rlow` | parameters and `V(supply, ground)` of `[logic]` |

- a rule's trigger (`if`) is one comparison `<`, `<=`, `>` or `>=`; further conditions
  go in `while`, and `set` names states.

Every error names the file, the line and the key, as in
``divider.toml line 17: unknown key `vlaue` in [[resistor]]; expected one of `name`,
`between`, `value` ``.

**Finding.** An `X` line whose name is not a `.subckt` in scope names a component:
the file `<name>.toml` next to the netlist, then in the `--lib` folders, then among the
components shipped with SimF, which are built into the program so that they work from
any folder. Names are not case-sensitive. A `.subckt` of the same name wins. The files
are read once, when the netlist is read, so the runs of a `.step` do not read them
again. A subcomponent is looked for next to the file that uses it first, and a
component that contains itself, directly or not, is an error.

**Expansion** gives the same names as a subcircuit: `V(x1:mid)`, `I(X1:r)`, and
`X1:x2:r` for a subcomponent `x2`.

- **Parameters.** The values on the `X` line are evaluated where the line is, so
  `.step` and Monte Carlo reach them. The defaults see only the component's own
  parameters, not the netlist's: a component means the same in every netlist. All
  are evaluated in file order and checked against `min` and `max`. An instance's value
  out of range is reported at its `X` line; a default that fails for an instance (one
  that divides by zero, say) at its line in the file.
- **Text parameters** (`type = "text"`, `ParameterKind::Text`) hold a text, which
  formulas cannot read. An instance keeps each with where it was written (a
  `TextValue`): the folder of that file, where a file the text names is looked for, and
  the line, for errors. On an `X` line (whose `split_assignments` keeps an `=` inside
  quotes) the value is the text without its quotes, from the folder of the line's file;
  a default is from the component file's folder. One without a default must be given,
  by the `X` line or by the subcomponent's `parameters`, where a value that names a
  text parameter of the outer component passes its text on; the library checks that a
  text goes to a text parameter and a formula to a number once it has found the
  subcomponent.
- **`when`.** A part whose `when` is 0 for the instance is left out before it is built
  (`expand_component`): no element, no node, no name. `I(part)` of such a part is
  refused when the file is read, since the part may not be there.
- **Parts.** Each becomes an element:

  | Part | Element |
  | --- | --- |
  | `resistor`, `voltage_source`, `current_source` whose value reads only parameters | a resistor, or an independent DC source |
  | the same, reading the circuit (`V`, `I`, `time` or states) | a behavioral source; a resistor becomes the current `V(a, b)/value` |
  | `capacitor`, `inductor` | the same, with `ic` |
  | `switch` | a switch closed while its formula of states is above 0.5, 1 Ω closed and 1 TΩ open unless `ron` and `roff` say otherwise (SPICE3's defaults) |
  | `diode`, `npn`, `pnp`, `nmos`, `pmos` | the device, its inline model becoming a `.model` named after the part (`X1:d1`) |
  | `subcomponent` | the other component's parts, one level deeper |
  | `mcu` | a microcontroller (`ElementKind::Mcu`), its model checked (see [In a netlist](#in-a-netlist)) |
  | `buf`, `inv`, `and` ... `xnor`, `dflop`, `srflop`, `tristate`, `expression` | a digital element, as an `A` line gives (an inverting gate is the other through /Q, an expression a truth table), with the supply of `[logic]` (below) |

- **Digital parts** follow the supply that `[logic]` names (see
  [Analog–digital bridges](#analogdigital-bridges)). Each element carries a
  `DigitalSupply`: the supply node, and its `threshold`, `hysteresis`, `tpd`, `tt`,
  `ten`, `tdis`, `rhigh` and `rlow` as formulas whose only inputs are the voltages of
  the supply and the ground. A key of the part wins over the same key of `[logic]`. An
  analysis starts from a supply of 0 V, so each formula is evaluated there when the
  instance is built, and a value out of its range is reported at its line in the file.
  When the circuit is built, the part's timing closure turns the datasheet's terms into
  the engine's: the ramp over the whole swing takes `tt / 0.8` (a transition time is
  10 % to 90 %), and the ramp starts `tpd − ramp/2` after the input's crossing, so the
  output crosses the middle of its swing `tpd` after it. A tri-state output turns on
  `ten` after its enable's crossing, ramping from the middle of its swing, and lets go
  `tdis` after it. The thresholds are `threshold ± hysteresis/2`, sampled with the rest:
  the part's watches take them, so a watch is shared only by inputs whose threshold
  formulas are the same. A net is digital only if all its parts share the same common
  and the same supply; the outputs on analog nodes switch between the two, and report
  no pin currents.

- **States and rules** are named after the instance (`X1:q`, `X1:rise`; a rule
  without a name is `when1`, `when2`... in file order) and become the engine's state
  variables and rules (see [States and events](#states-and-events)).

## Parameter steps: `.step`

A netlist with `.step` lines runs once per combination of their values, the first line
changing fastest (`step.rs`). Steps 1 and 2 above, reading the files and grouping the
scopes, run once; the `Netlist` keeps their result. Each run then gets its own netlist:

- **A stepped parameter** re-runs step 3, with the step's value in place of the
  top-level `.param` of that name (or as a new parameter). Expressions that use it,
  in elements and in subcircuit parameters, take the new value. A subcircuit's own
  `.param` of the same name still hides it inside that subcircuit, by the scoping
  rule above.
- **A stepped source** gets the step's value as its DC value.
- **A stepped model parameter** is set in the `.model`'s parameters, as if written
  there.

The netlist that `parse` returns is the first run's: a parameter only a `.step`
defines has its first value there.

**The runs are independent.** Each one builds its own `Circuit` and `Simulator`, and
nothing is shared between them, so they run in parallel on a rayon thread pool: the
caller's pool, or one of `RunSettings::jobs` threads (`simf run --jobs`). Results are
collected in step order, so they are the same whatever the number of threads; with
several failing runs, the error reported is that of the first in step order. The
statistics add up over the runs.

**Results** are a list of runs, each with its step values and one dataset per
analysis. A netlist without `.step` has one run with no step values.

### Random numbers

The Monte Carlo functions of expressions (`mc`, `gauss`, `agauss`...; see
[Differences from LTspice](ltspice-compat.md#monte-carlo-functions)) take their
numbers from SimF's own generator (`random.rs` in `simf-expr`).

- **It is counter-based.** The k-th number of run r is a hash of (seed, r, k):
  SplitMix64's mixing function picks a starting point for each seed and run, and the
  run's numbers follow as in SplitMix64. A number therefore depends on those three
  alone. Which thread evaluates a run, and when, changes nothing.
- **Tests pin its first numbers,** so a netlist's runs give the same values in every
  version of SimF. Other tests check the mean, spread and histogram over 10^5
  numbers.
- **Normal numbers** come from the Box-Muller transform of two uniform numbers.
- **The seed** is `.options seed=N`, a whole number. The default is 1, as in ngspice.
  It is read with the lines (step 2 above), because expressions are evaluated before
  `.options` lines are parsed.

**When values are drawn** follows from how parameters are evaluated:

- Each evaluation of the netlist (step 3) has its own sequence of numbers, that of
  its run. All of its scopes share the sequence, in the order they evaluate.
- A `.param` is evaluated once per scope, so its uses share one value.
- Each `{}` of an element is evaluated where it stands, so it draws its own value.
- Each instance has its own scope, so its parameters draw again.
- `?:` and `if` evaluate both branches, so a random function in the branch not taken
  still uses its numbers. That keeps the sequence the same from run to run.

The netlist `parse` returns is run 0. It records whether it drew any number. If so,
every run of a `.step` evaluates it again, even when no parameter is stepped, so each
run draws its own values.

## Schematics

A schematic reaches the engine **as netlist text**: `simf-schematic` writes the
netlist (`generate`) and `simf_netlist::parse_with` reads it as if it were a file in
the schematic's folder, so components, included files and firmware are found as for a
netlist there. `simf run x.simf` and the GUI's Run go this way, and "export
netlist" writes the very text that is simulated: a schematic cannot mean something its
netlist does not.

- **The document** (`Schematic`): parts (an element letter or a component name, a
  position, a rotation, a mirror, the element's value or the component's parameters),
  wires, junctions, labels, grounds, the simulation command and free directive lines.
  Items have ids while open (selection, errors), never written to the file.
- **Pins** come from the part's symbol, placed, mirrored and turned
  (`symbol.rs`): an element's from `library/symbols` (built in, read by
  `simf_components::SymbolDef::parse`), a component's from its file's `[symbol]`
  (`ComponentDef::symbol`, checked with the file: every pin once, on grid points), or
  a box made from its pin list. The engine ignores symbols. A `Catalog` finds
  component files as the netlist will (the schematic's folder, the `--lib` folders,
  the shipped components) and keeps what it read and the symbols it made; the GUI
  draws every symbol with one function (`canvas.rs`), which turns their fractional
  coordinates with `place_f`.
- **Connections** (`connect.rs`) are geometric: grid points joined by union-find.
  A wire joins its ends; a wire end, pin, junction, label or ground joins any wire
  passing through its point; two crossing wires join only at a junction; labels join
  by name, grounds and the label `0` are node `0`. Net names: the label, `0`,
  `nc_<part>_<pin>` in lower case for a pin alone (`_2`, `_3`, ... added if that name
  is taken), else `n1`, `n2`, ... in reading order of the net's topmost-leftmost point,
  skipping label names. Ties are broken by the sheet (reading order, then the label's
  spelling), so the order of items in the file never changes a name.
- **The netlist** (`netlist.rs`) has a line per part, in file order, then the
  directives, the command and `.end`, and a map from each line to what it comes from.
  With no command and no directive that is an analysis (`has_analysis`), the command
  line is `DEFAULT_TRANSIENT` (`.tran 0 1`); `generate_with_command` puts another
  line in its place for one run (Play's default, Run for…). Either is still the
  `Command` line, and a message about it quotes it (``the analysis `.tran 0 1`: …``).
  An error from `simf-netlist` in a part's line is reported as that part's
  (`part R1: ...`, by `parse` and so by the CLI); the GUI marks the parts of the
  schematic's own mistakes.
- **Coordinates** are within ±1,000,000 grid units (`MAX_COORDINATE`, checked when a
  file is read), so placing and comparing points cannot overflow.
- **Editing** (`edit.rs`) is plain functions on a `Schematic`: what is under a point
  (`hit`) or inside a box (`items_in`), placing parts, drawing wires (joined when they
  overlap, unless that would undo a T), moving (wire ends follow, corners keep wires
  square, a stretching wire is first cut at what connects on it, new wires keep
  pin-to-pin connections and what lay on a wire moved whole; a test moves every part of
  the examples and checks that no connection is lost), turning about a kept `Pivot`, mirroring, deleting, copying
  and pasting as `.simf` text. The GUI (`editor.rs`) only turns the pointer and keys
  into these calls, each inside one `Document::change`, so every edit is tested without
  a window and is one undo step.
- **Labels' places** (`label.rs`): `label_places` gives each label's way, the box it takes
  and how its name is written, for the drawing, for clicks and for the wires' ways. A label
  without a `facing` takes the way that nothing leaves its point by, then the one that covers
  the least of the parts, their names, the grounds, the wires and the labels before it.
- **A new wire's way** (`route.rs`): `route` searches the grid points round the two ends (A*,
  a state being a point and the direction it was reached in). A point where something
  connects cannot be entered and a corner cannot be on a wire, so none runs along one
  either; corners, crossings, parts and labels cost. Its tests ask `connect` what is joined,
  which shares no code with it. The editor keeps the way it found until the pointer's grid
  point, the corner asked for or the document changes.
- **Checks while editing** use the netlist's own code: `name_problem` and
  `label_name_problem` give `generate`'s messages, and
  `simf_netlist::check_parameters` runs the range and formula checks of a component
  instance (the same functions elaboration calls, reading the directives and the files
  they include as parsing does) without building anything, so no firmware is compiled
  while a value is typed; the property pane keeps the last result until the document
  or the typed values change.
- **Undo** keeps the whole schematic as it was before each change (200 levels). Item
  ids are never given twice in a document, even after an undo. A copy
  of a few hundred items is cheap, and restoring a copy cannot go wrong as undoing by an
  inverse edit can. Every state has a revision number, which tells the saved state and
  lets the GUI keep the netlist of a state it has seen.

The user's side, the file format and the rules, is in [Schematics](schematics.md).

## Waveforms

The viewer (`simf-gui/src/waves/`) keeps egui out of everything but its drawing:

- `load.rs` turns each plot of a `.raw` file (`simf_io::read_raw`), or each analysis of a
  `.simr` file, into signals and
  runs: a stepped plot is split with `RawPlot::runs`, a complex signal becomes two
  columns (dB and degrees), a downward sweep is turned round, an operating point
  becomes one run per point. Results of a simulation go the same way, through
  `RawPlot::from_dataset`.
- `store.rs` holds each run as a `Table`: the x values and, per signal, its values
  and a min/max pyramid over blocks of 16, 32, 64 … points. `Table::extremes(s, a, b)`
  gives what the drawn (piecewise-linear) line does over `[a, b]`: its value entering
  and leaving, and its lowest and highest values, in O(log n), equal to a scan of every
  point. `Table::edges` finds where a frame's pixel columns fall among the points once
  per run (galloping from one column to the next), and `Table::column` reads a column
  for any signal from it, so ten signals of a run cost one search. `Table::push` and
  `Table::extend` add points (amortized O(1), the pyramid kept up to date), and a point
  budget thins the
  old ones when exceeded (see [Waveforms](waveforms.md#live-runs)): `leave_out` drops
  the points every signal's line passes within `THIN_TOLERANCE` of without them, in one
  pass that keeps, per signal, the slopes still allowed from the last kept point; then
  `merge` makes blocks of the oldest half into pairs of extremes, marked by each point's
  `Kind`, so that `extremes` gives a touched block's whole height and the view draws
  such a stretch by columns. `protect` spares the stretch in view.
  A run read from a file or a finished analysis is one table. A live run has a table for each
  signal (`Run::table_of` finds a signal's in either): one that rests costs next to nothing, and
  is not thinned because another one moves.
- `scale.rs`: linear and logarithmic axes, 1-2-5 and decade ticks, labels with SI
  prefixes (the CLI's rule), dB and phase.
- `view.rs` (egui): panes, legends, axes, cursors, the picker. A run with more than two
  points per pixel column in view is drawn as one mesh of per-column bands; otherwise
  as anti-aliased lines through its points. The trace colours are the theme's
  eight, checked for colour-blind separation and contrast against its sheet; a pane holds at most eight traces, so no colour repeats.

The user's side is in [Waveforms](waveforms.md).

## Running from the window

The GUI runs the netlist text as `simf run` does, on a thread of its own, and nothing
of the engine is written for the window:

- **Stop and progress** (`simf_core::RunControl`): flags and counters shared through an
  `Arc`, which `RunSettings::control` hands to every simulator of a run. The simulator
  checks the stop flag at each Newton iteration (so in every analysis, and within a
  time step that is not converging) and at each AC frequency, and returns
  `SimError::Stopped`, which the netlist layer passes on as `RunError::Stopped`. It
  reports how far it is: a transient its time over `tstop` at each accepted step, a DC
  sweep its point, an AC analysis its frequency; the netlist layer sets the analysis
  being run, and a `.step` counts its runs as they finish. A control that is never
  stopped changes nothing: a test runs every circuit of `tests/circuits` with and without one and
  compares the results bit for bit.
- **The worker** (`simf-gui/src/run/worker.rs`): a `Job` parses and runs on its thread
  (so a firmware build does not freeze the window either), and the window polls it each
  frame for the progress and, once it is done, its `Outcome`: finished, stopped, or the
  parse or run error. A panic in the engine is caught and reported as a problem.
- **Problems** (`runner.rs`, `run/sheet.rs`): an error or warning about `line N` of the
  generated netlist is turned back into the part, the command or the directive written
  there (from the line map `generate` keeps), and every name the message quotes
  (`` `R2` ``, `` `X1:D1` ``, a node) is looked up on the sheet, as a part (or the part
  before the `:`) or a net other than ground, whose wires are drawn in red. A quoted
  name that is not a node but matches a net (a parameter named `vcc`) marks that net
  too. In a netlist edited as text the line itself is marked. `Warnings` gathers a
  chip's warnings of registers SimF does not model (`<chip>: at t = … s, the program
  read|wrote …`) into one line per chip, counted by peripheral, in a batch run's
  results and as a live run's come; a failed cargo build (`cargo_listed`) is its first
  line and one problem per diagnostic cargo writes, its warnings staying warnings.
- **Pin currents** (`elaborate.rs`): a subcircuit or component instance has no current
  of its own, so a current into one of its pins is recorded only when asked
  (`ParseOptions::pin_currents`, `simf run --pin-current`, the GUI's probes). While
  the instance is expanded, the pin's port is moved to a new inner node `X1:a` and a
  0 V source named `X1:a` is put from the outer node to it: its current, `I(X1:a)`, is
  the current into the pin. The circuit behaves the same (its matrix gains a node and
  a current), but the other results may differ from a run without it in the last
  digits.
- **Results** are kept as the `Simulation` the run returned; the viewer gets them
  through `Waves::from_simulation`, and **Save results** writes them with
  `simf_netlist::raw_plot` and `output_path`, the CLI's own functions, so the files are
  the ones `simf run --raw` writes.
- **Probes** (`simf-schematic/src/probe.rs`, `simf-gui/src/app/probes.rs`) are items of
  the schematic that the netlist never sees: `probe_reading` names the signal one reads
  (a voltage probe's net from the connectivity at its point; a current probe's pin by
  `pin_reading`, the rule Alt+click uses too), and a run adds the current probes'
  component pins to `pin_currents`. Their values, the values on the sheet and hovering
  read the last results only while they are current: `Generated::circuit_text`, the
  netlist without its analysis line, title and comments, is the text that ran.
  Positions are not in it, so a move that renames no net keeps them (and `refresh_netlist`
  writes the `.op` values where the parts are now); a value or a connection changed
  drops them. A file the circuit reads (an `.include`, a component file, a firmware)
  is not in it: one changed on disk is not noticed.

The user's side is in [Running simulations](gui-running.md).

### Live runs from the window

A live run is a [transient run in pieces](#transient-runs-in-pieces) with the window
working its [live inputs](#live-inputs); the engine knows nothing of
windows or real time.

- **The worker** (`simf-gui/src/run/live.rs`): a `LiveJob`'s thread parses the netlist
  (with every live parameter of the schematic's parts asked for, `ParseOptions::live`,
  and the glow pins' currents, `pin_currents`), refuses anything but one `.tran`
  without `.step`, and owns the `Simulator` and the open-ended `TransientRun`. Commands
  come over an `mpsc` channel (set a live parameter, type bytes into a `uart()` source,
  pause, resume, stop) and are applied between pieces, at the run's time. Each piece
  goes to `allowed` (below), or ends sooner, once it has taken 5 ms of real time
  (`Simulator::advance_while`). A command waits about that long at most, also when a quiet
  circuit begins something that takes long to compute; only a single step is never cut. The
  points, events and notices of each piece go into a buffer behind a `Mutex` that the
  window empties each frame: a list of blocks of points, since joining many points to many
  costs more than computing them. Each block is a `Tape`: the points solved, and which stored
  waveforms were played between them. The worker keeps none, and stops advancing while the buffer holds more than
  2^24 values, every signal counted at every point solved and at every stop (a window that is not drawn, minimized,
  takes none). The Serial monitor keeps the newest 64 KiB each part sent.
- **Pacing** (`Pacer`): the run may go to `run₀ + (now − wall₀)`, the time since it
  started less the time paused; when it is behind by more than `MAX_LEAD` (250 ms),
  `run₀` and `wall₀` are moved up so that it never races to catch up. The speed shown
  is the run's time over real time across about the last second. Real time comes from
  a `Clock`: `WallClock` in the window, `ManualClock` in the tests, which set it by
  hand so that a run goes exactly as far as they say.
- **The viewer** (`waves/load.rs`, `waves/view.rs`): `Waves::live` makes a run with a table for
  each signal, and points are added by signal name. Only what changes is added (`Adder`):
  while a signal keeps its value, the last of its points moves on in time instead,
  so that every table ends where the run does, and its line is the same at every time as with
  all the points. Of what was played from stored waveforms, a table gets three points for each stop:
  the lowest and the highest value on the way, marked as merged, and the value at the
  stop. The run also keeps the newest tapes, up to 2^24 numbers (128 MB). From them
  `Run::lines` makes every point again where somebody reads them one by one: under a cursor,
  or in a view of up to 2^18 points. A wider view has several of the stops in each column of
  pixels, whose extremes the tables have. `Run::extremes` reads
  the stops cut by the ends of an interval from the tapes. The tables' share of a piece of
  the run (a `Strip`) is made on four helper threads, as finding the extremes of a supply's
  current takes long where several waveforms overlap. The run keeps `LIVE_POINTS` points (12 Mi) in all, and `LIVE_BUDGET` (2 Mi) of a signal.
  When it has too many, the signals with few points keep theirs, and the others are thinned to an
  equal share of what is left (`Run::excess`). From then on a signal with more than 256 points in one
  strip gets them merged by the helper threads (`Table::condense`), or the tables would be full again
  within a second: writing them anew slows the run too, which shares the memory with it. The
  thread that draws the window only adds the strips to the ends of the tables (`Viewer::feed`,
  `waves/feed.rs`). Thinning large tables takes longer than a frame may, so other threads
  thin copies while the window goes on drawing the tables as they were, and the points that
  come meanwhile wait. If the user has turned to other old points meanwhile and a copy lost
  some of them, it is thrown away and made again. A copy shares its points with
  the original (`Arc`), so making one costs nothing, and each thinning uses the memory of
  the tables of the one before. While more than 6 Mi numbers wait, the rest stays with the run,
  which waits in its turn if its buffer fills;
  what the displays and the serial lines say still comes in every frame, but the meters,
  oscilloscopes and lit LEDs, which read points, wait too. The view follows the newest `.tran`-stop-time of x
  while its scale is the one it set; a zoom or pan changes the scale, which ends it.
- **Parts** (`app/live_mode.rs`, `canvas.rs`, `slider.rs`): the component files' `control` and
  `[glow]` say which parts are worked and which glow; the canvas turns the pointer into
  `LiveAction`s, the window into `LiveJob::set`. A symbol with `controls` areas (the
  DevKit's RST and BOOT) is worked only on them: `Symbol::control_at` finds the area
  under the pointer from the part's placement, and the canvas outlines each in
  the theme's `told` colour in place of the part's outline. A glow (`run/glow.rs`) is a meter's
  `Window` (below) over the last 20 ms of the glow pin's current: its mean. Its light is a
  mesh fading outwards, centred between the symbol's pins and drawn under the sheet. A
  knob's slider is a widget above the canvas while its part is the one last clicked
  (`Gesture::open`); `slider::place` puts it where it covers the
  least of the drawing, at the size it has on the screen. A date or a time is typed, or stepped by
  buttons, in a box of its own (`Gesture::entry`, `entry_field`). A stick (`Gesture::stick`) is two
  parameters on one pad of the symbol (`Pad`), which turns and mirrors with its part.
- **Sound** (`app/sounds.rs`): a component's `[sound]` names a node whose voltage is its frequency; the
  last point of the run says what is written beside the part.
- **Lamps** (`run/lamp.rs`, `app/lamps.rs`): a component's `[[lamp]]` reads
  V(a) − V(b) of its two pins' nets (from the run's connectivity, a lone pin's own net
  too; ground, or a net not recorded, is 0 V) point by point as a live run's pieces
  come: lit above its level, or (`Sk68`) the colour decoded from the edges where the
  voltage crosses the level, the high times read as bits and a long low as the frame's
  end. The canvas draws them on the symbol; nothing is added to the netlist.
- **Meters** (`run/meter.rs`, `app/meters.rs`): a component with `[instrument]` is a
  meter. A voltmeter's signal is V(+net) − V(−net), ground being 0, taken point by
  point (both are in the same dataset, on the same times); an ammeter's is its `sense`
  source's current, which every run records. `Window` keeps a live run's points of the
  last `window` seconds as they come, `over` reads a finished run's full results (never
  the viewer's thinned copy) over the window ending at cursor 1 or the end. Both read
  the straight lines between points exactly, in two passes: the mean by trapezoids,
  then the RMS of the signal minus that mean by the integral of each straight piece's
  square, h (y₀² + y₀y₁ + y₁²)/3, so a large offset costs no digits; both are measured
  from the window's first value, so a steady signal reads exactly itself and an RMS
  of exactly 0. An ammeter whose pins are on one net (a wire runs through it) would
  make a loop of 0 V sources: `schematic_request` refuses the run with that, at the
  meter. A live run's
  `LiveMeter`s take each piece's points as the glows do; after a run, `meter_value`
  follows the probes' rules (results current, `.op`, `.ac` idle, `.step` first run).
- **Oscilloscope** (`run/scope.rs` without egui; `app/scope.rs`, `app/scope_panel.rs`,
  `knob.rs`): an `[instrument]` of kind `oscilloscope` whose channels are pins; it has
  no parts, so the netlist runs as without it (a test compares the results bit for
  bit). Each channel reads its pin's net, ground being 0. The math is exact for the
  straight lines between points: a crossing is `v[k−1] < L ≤ v[k]` (falling the other
  way), its time interpolated on that piece; `find_sweep` puts the trigger at the
  screen's centre plus the delay and picks the sweep by mode (Normal the last whose screen ends by the end, or by cursor
  1; Auto the same unless it is more than `AUTO_TIMEOUT`, 0.2 s, older than the newest
  possible trigger, when it runs untriggered; Single the first after it was armed);
  `measure` takes min, max, mean and RMS over the screen (by `meter::over`, the
  screen's edges interpolated), and period and duty from crossings of the middle with a
  hysteresis of 10 % of the peak-to-peak. AC coupling (`HighPass`) is an exact
  first-order 10 Hz high-pass for straight-line input, run from the signal's start
  (its capacitor empty), with `exp_m1` for short steps; a finished run's coupled values
  are cached per net and results. Drawn traces are thinned to each pixel column's
  first, lowest, highest and last points (`columns`), so a spike is never lost. A live
  run keeps each scope's channels in a `LiveBuffer` (filtered as they come), trimmed to
  twice the screen plus the delay (at least the 200 ms AUTOSET reads), and to
  `LIVE_POINTS` (1 M) points once it holds 10 % more (so the drop is amortised). The panel's
  **settings are not in the netlist**: they are `Part::settings` (text keys, written to
  the `.simf` file only when not the defaults), changed by `Document::set_settings`,
  which marks the document unsaved but makes no step of undo and leaves the circuit
  text, so results stay current; undo and redo keep the settings as they are. A popped
  panel is an immediate viewport (an egui window inside the root when the platform, or
  the test harness, has no viewports).
- **The Serial monitor** (`run/serial.rs`, `app/serial_pane.rs`): the chips' output is
  read from the run's events with `simf_avr::usart_sent` (and the RX lamp's times with
  `usart_received`), an ESP32's and an ESP32-C3's with their crates' `serial_event` (who, which
  line, sent or received, the byte), and how a line sends its frames with
  `simf_mcu::Framing::read`, the readers of the very texts the chips write
  (kept beside the code that writes them). The bytes shown are not the events' but what a
  receiver at the monitor's baud reads (`run/listener.rs`): each frame is drawn as the
  levels of a line, which an 8N1 receiver samples at its bits' middles. Where the bauds
  agree within what those middles allow, about 5 %, the byte is taken as it is. A line
  that has never said its framing (the C3's USB, a USART only ever synchronous) gives its
  bytes. `Terminal` keeps, by part, chip in it and line
  (an ATmega328P's one `USART0`; an ATmega2560's four; a C3's `USB Serial/JTAG`, `UART0`, `UART1`, as `chip_lines`
  lists them for each of the component's `mcus`), each byte sent and its time, the last
  byte received, and what was typed (for Echo); `lines` splits a part's bytes after
  each `\n` (with Echo, also at the first byte after a typed line, so that an answer
  shows below what was typed), a line timed by its first byte, and `merged` sorts the
  shown parts' lines by that time (stably: at one time, in the order of the parts).
  The panes are the parts whose component has `mcus` (an `[[mcu]]`, or one in a subcomponent); their
  settings (`MonitorSettings`, keys `serial.*`; a C3's per line, `serial.uart0.*`, with
  `serial.shown` for the pane; a second chip's, `serial.<path>:usart0.*`) are `Part::settings`, as a scope's are. The pane of a chip of several lines
  shows the tab chosen (a pane typed into, set or cleared stays on its line, as if chosen), else its
  `[serial]`'s `channel` if it has sent, else the first line that has, else the `channel`;
  that channel is typed into at its `baud` until the pane's is set, and at the
  pane's as it is when the text is typed (`Uart::at_baud`). `SimfApp::way` gives each
  line's way in, or why there is none: a source of the run; the USB port of a chip
  that has a computer on it (`LiveJob::usb_chips`, asked of the circuit's subsystems); or,
  for UART1, the source on the pin its program receives on, which the chip tells in an event when
  the GPIO matrix gives U1RXD a pad, or none (`simf_esp32c3::uart1_receives`). A source, and
  a pin found wired at Play (`UsbLines::busy`), names the GPIOs it is on by their chips' paths. Of several
  chips, that is the one whose receive pin is on the `[serial]`'s pin (`mcu_pins`); its
  lines come first and keep the keys of a part of one chip.
  A part whose component has `[serial]` gets, in the live netlist only, a
  `uart("" baud=…)` source at its own baud behind the table's resistance to its pin
  (`add_usb_lines`, its lines mapped back to the part for errors), unless the table says
  `only_if_free` and the pin's net (from the run's connectivity) has ground or another
  part's pin on it, a voltmeter's or an oscilloscope's aside: the part is then listed as
  `Listening`, with what drives its pin. A C3 whose settings name a pin for UART1
  (`serial.uart1.rx`) gets a second one there, unless the first is on that pin. Typed bytes are `Uart::frames` appended with
  `append_waveform`, or `Simulator::send_bytes` for a USB port. A batch run in time feeds its first dataset's events to the
  monitor at its end.
- **Rebuild on save** (`app/rebuild.rs`): the window compares the modification times
  of the schematic's `file = true` parameters' files (and of the sketch files beside
  source code; for a Cargo project's folder, `cargo_files`: its manifests, toolchain
  and config files, its top `*.x` and every `.rs` under `src/`, and those outside
  it) once a second; no file-watching crate. `cargo_project.rs` finds a project's
  workspace, the config files above it and its target folder (missing: "the first build
  downloads its crates") by reading the files as cargo does, and a test compares it with
  `cargo metadata`; it does not run cargo, which through rustup could download a
  toolchain on the window's thread. A `Cargo.lock` that changes while a build goes on is
  taken as the build's own. A change restarts a live run, or builds the firmware on a
  thread of its own: source code with the CLI's `Compiler` (made only when a sketch is
  built), a Cargo project with `simf_mcu::cargo`.
- **The Code tab** (`src/code/`, `app/code_pane.rs`): what works on text alone (reading
  and writing a file byte for byte, undo, find, indenting, colours) knows nothing of the
  window; `view.rs` draws a file in egui's text field, with the numbers and marks around
  it. Undo is the file's own (`history.rs`): egui's takes cursor moves for steps. The
  compilers' messages are read once, in `runner::listed`, which gives a problem its
  `Place`; a file's marks are placed from those and then follow its edits. A run the user
  starts saves the code first (`save_before_run`); a restart for a changed file does not
  (`play_again`), as what is being typed is not ready. `run_builds` takes the files as
  they are then, so that the save starts no other build.
- **Completion** (`app/assist.rs`, `code/lsp.rs`, `complete.rs`, `clangd.rs`,
  `rust_analyzer.rs`): one client of the Language Server Protocol for both servers, which
  reads and writes on threads of its own; the window only polls it. An answer about a text
  that has changed since is dropped. clangd is asked nothing about a file before its first
  report on it, as until then it offers the words of the text only; rust-analyzer nothing
  before it says that it is quiescent. What is written comes as a snippet, of which
  `lsp::call` keeps the name, its brackets and where the cursor goes: the server knows
  what takes arguments, and where a name alone is meant (in a `use`). A server that ends is started once more. The window
  starts none unless given `Servers` (`main` does), so no test starts one by accident.
  - *A sketch for clangd*: its `.ino` files as one C++ text in memory
    (`clangd::Joined`), with `#include <Arduino.h>` and the prototypes of its functions,
    in the order arduino-cli joins them; only places in it are translated, from a file to
    the joined text. Its flags are those of arduino-cli's compilation database
    (`simf_mcu::arduino::flags`), with avr-g++'s own include folders, which clangd cannot
    ask of it for flags given this way. The program's files are looked at once a second for
    another `#include`; flags that cannot be had leave the old ones.
  - *rust-analyzer* runs without its check at each save and with a target folder of its
    own (`target/rust-analyzer`), so that it never holds a build up.
  - On Windows both run below normal priority, and clangd with two threads: reading along
    at each letter took 4 to 5 % of a live run's speed otherwise.
- **The Libraries tab** (`app/libraries_pane.rs` for a sketch, `app/crates_pane.rs` for a
  Cargo project): each command runs on a thread, one at a time (`Jobs`), and gives back
  what to do with its answer in the window, unless another circuit was opened since. The commands and their answers are
  `simf_mcu::arduino::libraries` and `simf_mcu::crates`. The look for changed files waits
  while one installs, adds or removes something, so that one build follows it, and a
  `Cargo.toml` that cargo is to edit is not saved until it has (`CratesPane::edits`). A
  project's crates are read from the text of `Cargo.toml` (`cargo_project::dependencies`),
  not asked of cargo.
- **What Play runs** (`app/live_mode.rs`, `play`): the schematic's netlist as it is
  when its command is a `.tran`; otherwise `generate_with_command` writes
  `DEFAULT_TRANSIENT` (`simf-schematic`) in place of the command line, for that run
  only. A directive that is an analysis is refused before the netlist is read. Run
  for… is the same with `.tran 0 <time>`, as a batch.
- **The start page** (`app/start_page.rs`, `examples.rs`, `recent.rs`): shown in place
  of the sheet when the window opens with no file. The examples are compiled in
  (`include_str!` of `examples/schematics`, with the sketch or the Cargo project, its
  `target` folder left out), written to a folder the
  user picks (a changed file of the same name is never written over) and opened from
  there; their pictures are the canvas's own drawing (`draw_picture`) without texts.
  The recent files (8) are a TOML list in the user's settings folder, written at
  each open or save; files deleted since are left out. Only File and Help are there,
  File with its items that act on the circuit behind (Export netlist…, Circuit properties…,
  Save results as…) off, and only Ctrl+O, Ctrl+N, Ctrl+, and F1 answer; opening waveforms leaves
  the page.
- **Names** (`simf-schematic`: `Part::netlist_name`, `Schematic::name_taken`): a
  part is stored and shown under its own name (`LED1`, a component file's `prefix`
  and a number); the netlist puts the element's SPICE letter in front unless the name
  starts with it. The window maps a run's names back (`run/sheet.rs`: `shown_name`,
  `shown_message`) for messages, the viewer, the meters and the Serial monitor.

The user's side is in [Live runs](gui-live.md) and [Instruments](gui-instruments.md).

### A chip's network and its page

The Wi-Fi of a chip in a live run (Phase 16) goes through three parts, each of which knows
only the next:

```text
 program ── driver's functions ── simf-net ── gateway ── browser
            (simf-radio)          (memory)    (127.0.0.1)
```

- **`simf-net`** takes what the chip did (`Network::hear`, of `NetworkOutput`) and gives what
  the network answers (`Network::poll`, of `NetworkInput`), at the run's times. It joins the
  chip's access point as a device with a DHCP client, or is the router of the network the
  chip joins: a DHCP server, a name server that finds nothing, and "network unreachable" for
  addresses outside. `Network::connect` opens a TCP connection to a port of the chip. TCP,
  IPv4 and ARP are smoltcp's. Many programs use smoltcp as well, so `tests/frames.rs` checks
  the frames' fields and checksums by hand, from the RFCs' layouts, and
  `simf-netlist/tests/esp32c3_net.rs` runs real programs in it, frames lost included. It has
  no sockets and no clock: the same inputs at the same times give the same. (In a live run
  those times follow the computer's speed.)
- **The worker** (`run/live.rs`) keeps one `Network` for each chip that takes one
  (`Subsystem::takes_network`), and carries between pieces. While a page is being fetched a
  piece is at most 1 ms of the run, since what goes to and fro waits for a piece's end.
- **The gateway** (`run/gateway.rs`) is a listening socket on 127.0.0.1, made when the window
  asks and dropped with the run. The worker polls it (its sockets never block), so there is no
  thread for it. It reads the head of each request (RFC 9112) and refuses
  one that is not HTTP/1 or whose `Host` is not `127.0.0.1` or `localhost`, which stops DNS
  rebinding, or whose `Origin` is another site; only then does it connect to the chip. It changes two things of what it carries. An answer says `Connection: close`, so that the
  browser asks for each page on a connection of its own, whose answer the gateway looks at. And once a program has
  redirected the browser to the chip's own address (`Location`), the gateway puts its own there and asks for the
  chip by its address (`Host` and `Origin`) from then on. At most 16
  connections, 16 KiB each way; one that asks for nothing for 10 s is closed.
- **The window** (`app/network_pane.rs`): the parts with an ESP32 or an ESP32-C3 and their settings
  (`run/page.rs`). Passwords stay in memory: `Debug` hides them, and they are not saved.
- **The web view** (`web_view.rs`, Windows): wry's WebView2, a child of the window, above all
  that egui draws. `app/page_panel.rs` keeps a place for it, in a panel over the sheet, and
  `SimfApp::web_page` says where it goes; it hides while a menu, a dialog or a window of egui's is over that place. Where the
  page may go is a plain function, `run::page::goes`. The view itself is looked at by hand:
  the tests, which have no screen, stop at the place kept for it.

`simf-gui/tests/network.rs` fetches pages with the operating system's own TCP, and
`tests/web_exit_check.rs` is the phase's exit check.

### The radio

`simf-radio` answers Espressif's Wi-Fi and Bluetooth libraries, which a program carries compiled, at the
functions the program calls. The user's side is in [Wi-Fi and Bluetooth](radio.md).

- **The driver** (`driver.rs`) finds the libraries' functions by name in the ELF. The chip's crate stops its
  core at each one, the driver does what the function's documentation says, and `Next` tells the chip what
  to do then: return a value, call a function of the program, or wait. Programs come with one of two tables of
  functions: esp-radio's (version 9), whose callbacks run in the interrupt, and ESP-IDF's (version 8,
  Arduino's), whose callbacks run in a task of the driver, because ESP-IDF's event loop may not be called from
  an interrupt. `wifi.rs` is what Wi-Fi's and ESP-NOW's functions do; `driver/vhci.rs` is Bluetooth's half.
- **The Bluetooth controller** (`bluetooth.rs`) takes HCI packets, as the Core Specification 5.0 writes them. The
  host above it is the program's own: Bluedroid, NimBLE or trouble-host.
- **The air**: what a chip sends that another could hear is a `NetworkOutput::Air`. The engine gives it to every
  other radio of the circuit as a `NetworkInput::Air` 100 µs after it was sent (`ON_THE_AIR`, assumed), in a
  batch run too; the solver stops at the time it is sent, so its steps do not delay it. The engine also hands it
  out through `take_network`, where a live run's phone hears it.
- **The phone** (`phone/`) is a host of its own over another copy of the controller. `Phone::hear` and
  `Phone::poll` are its ears and its voice, `Phone::act` its user's finger, and `Phone::view` what its screen shows.
  A live run has one, near all its chips, and `app/phone_pane.rs` draws it. It wakes when a program first turns
  Bluetooth on.

The controller's fixed answers were recorded from a real ESP32 and are compared byte by byte
(`simf-netlist/tests/radio/bluetooth.rs`). Packets are checked against the Specification's own examples and
layouts. Three hosts that are not SimF's run whole over the controller in the tests.
`simf-gui/tests/radio.rs` works each new radio example through the window: its page, the phone, the knobs and the displays.

## Themes

The user's side is in [Themes and appearance](gui-appearance.md).

- `theme/palette.rs`: a `Palette` has one field for each use of a colour, and `ROLES`
  lists them, made from the same list by a macro. SimF's own five palettes are written out
  number by number; the first, `SIMF`, is compared by a test with the numbers it had before
  there were themes.
- `theme.rs`: the colours a window wears are kept in its egui context. Code asks for them as
  it draws: `theme::of(ctx)`, or `theme::screen(ctx)` for the glass of an instrument. There
  is no global, so that tests with different themes run at the same time. What is laid out
  once and kept (the code editor's text) remembers the palette it was laid out in. A test
  reads the source and fails if another module writes a colour.
- `theme/custom.rs`: a user's theme is one of SimF's (`base`) and the colours set. A colour
  that is not set follows from its parents: it moves in Oklab as its parent did, or lies
  as far between a surface and a colour as in the base. When a surface or the text goes from dark
  to light, what stood out by being lighter stands out by being darker. What is read is
  then made readable by its lightness alone. A theme with nothing set is its base exactly.
  `READS` says which colours lie on which: the tests of SimF's themes and the panel's "Hard
  to read" use the same list.
- `theme/color.rs`: WCAG 2.2's contrast, Oklab, and `readable`. `theme/file.rs`: the file.
- `dialog.rs`: the last row of every dialog (the main button, Cancel, a third choice) and
  its Enter. `said.rs`: names between backquotes in a message, drawn in the monospace font.
- `appearance.rs` and `settings.rs`: the theme worn, undo, and the files, written once the
  pointer is up, each to a file beside it that then takes its place. The window gets them from
  `main` only, so no test touches the user's own.
- **What the next window starts with** (`settings::Place`, the table `[window]` of
  `settings.toml`): the window's size in the system's points (`Appearance::follow_window`; not
  while it is minimized or fills the screen), the panels hidden, and the size of each panel
  of the window whose edge was dragged (not the list of signals inside the viewer). It is written only as the window closes, apart from the look, so a
  window that closes does not undo a theme chosen in another; a
  window left as it opened writes nothing, and of two that changed, the last one closed is
  kept (panel by panel for the sizes). A `settings.toml` that cannot be read is left alone. A value that makes no sense is left out alone, and a panel left large
  opens smaller in a window without room for it. The place on the screens is not kept.
- `app/menus.rs`: `KEYS`, the list of Help › Keyboard shortcuts. `tests/keys.rs` presses
  most of the keys in it (other tests press the rest), and reads the window's source for keys
  that are not in it.
- **Updates** (`updates.rs`, and `app/updates_pane.rs` for its window): GitHub's list of releases
  and the installer are fetched by the system's `curl`, on a thread of their own, over HTTPS only and
  with a limit on their size. The list is data from outside: its notes are shown as plain text, and an
  installer is offered only at the address of that release's own file, and only with the SHA-256 GitHub gives
  for it, checked when it has come and again before it is started. That sum guards against a broken or changed download, not
  against someone who can publish a release. The file `installed.txt` beside the program says that
  the installer put it there. `tests/updates.rs` runs it against a small server of
  its own, all but HTTPS and Windows' installer.
- `app/appearance_panel.rs`: the panel, drawn in the base theme's colours
  (`theme::in_colors`).

## Expressions

`simf-expr` holds the expression language. Parameter values use it, and so will the
formulas of behavioral sources and components, which read the circuit. An expression
goes through up to three steps:

1. **Parsing** turns the text into a tree, with names as written. The inside of `V(...)`
   and `I(...)` is read as raw text, so node names may hold characters other names
   cannot: `V(x1:out)`, `V(N001, in-)`.
2. **Folding** resolves the names in the scope where the expression is written and
   computes everything that is constant. Parameters become numbers, user functions are
   replaced by their bodies, and random functions draw their numbers, in the order
   they are written. A parameter value must come out as a number. A formula keeps
   what depends on the circuit as its *inputs*: node voltages, branch currents,
   `time` and the state variables of a component.
3. **Compiling** turns a folded formula into a *tape*, a flat list of operations that
   each read earlier results. A pass forward gives the formula's value; a pass back
   gives its derivative with respect to every input at once, whatever their number
   (reverse-mode automatic differentiation). Newton's method stamps these
   derivatives, so nobody writes a derivative by hand.

Where a derivative does not exist, the tape uses:

- 0 for functions that step (`floor`, `ceil`, `int`, `round`, `sgn`, `u`) and for
  comparisons;
- for a condition, the derivative of the branch taken;
- at a kink, a one-sided slope: `abs` takes its right side's at 0, `min` and `max`
  follow their first argument on a tie, and `limit` follows its argument at a bound.

The tape also records whether a formula is linear in the circuit's unknowns (voltages
and currents); time and states may enter it in any way, since they are constant while
a time point is solved. A linear formula needs no Newton iterations.

`&`, `|` and `!` (also `&&` and `||`) take a comparison, or another of them, on each
side, in parameter values and formulas alike. A comparison is exactly 0 or 1, so every
simulator agrees on what they mean; on other numbers simulators disagree, and SimF
rejects them.

Formulas have three rules that parameter values do not need:

- A condition that depends on the circuit must be a comparison, which is exactly 0 or
  1, so its meaning never depends on a simulator's threshold.
- Random functions need constant arguments: they are drawn once, when the netlist is
  read.
- The points of `table` are numbers.

**User functions** (`.func name(arguments) {expression}`) are defined in a scope, like
`.param`, and found the same way: in the scope of the call, then in the scopes its
definition is written inside. A call is replaced by the body with the arguments in
place of their names. Arguments hide parameters of the same name; other names in the
body are those of the scope where the function is defined. Random functions in a body
draw at each call. A function that calls itself, directly or through others, is an
error.

Tests check that the tape gives the tree's value bit for bit, and that every operator's
and function's derivatives match central finite differences at random points.

## Modified Nodal Analysis

The engine writes the circuit as a linear system `A·x = b` (Modified Nodal Analysis):

- every node except ground has an unknown voltage and a KCL equation (sum of currents
  leaving the node = 0);
- every element that imposes a voltage (voltage sources, the E and H controlled
  sources, and inductors) adds a branch-current unknown and the equation that defines
  its voltage.

Nonlinear devices are linearized around the current guess, and Newton-Raphson repeats
the solve until the solution stops changing (see [Newton-Raphson](#newton-raphson)).
Linear circuits need a single solve.

## Devices and matrix slots

Every element implements the `Device` trait:

1. `branch_count()` and `internal_node_count()` say how many extra unknowns it needs:
   branch currents, and internal nodes such as the one between a diode's junction and
   its series resistance. Internal nodes are numbered after the circuit's nodes and
   are not reported in the results.
2. `setup()` runs once. The device reserves the matrix entries it will write and gets
   back `Slot` handles. Entries in the ground row or column become `Slot::NONE`, and
   writes to them are ignored, so devices never special-case ground. A device that uses an
   unknown without an entry for it says so with `uses()`: a current source only adds to the
   right-hand side, and a switch only reads its control voltage. What a device reserves and
   uses decides which [part of the circuit](#independent-parts) it belongs to.
3. `load()` runs on every Newton iteration and adds the device's values to its slots
   and to the right-hand side. It takes `&self`, so loads can later run in parallel.
   The `LoadContext` says what is being solved (`Mode::Dc`, `Mode::TransientOp` for
   the operating point that starts a transient, or `Mode::Transient`), the time, and
   in a transient step the integration formula.

Devices with memory also implement the transient hooks:

- `accept()` commits a time point: capacitors, inductors and couplings update the
  history of their charge or flux here, and only here. A rejected step therefore
  needs no rollback.
- `truncation_step()` returns the largest next step that keeps the device's local
  truncation error within tolerance.
- `next_breakpoint()` reports the next corner of a source waveform.
- `steady_until()` says until when the device's equations do not change with time: a DC
  source for ever, a pulse until its next corner, a sine never. A device that does not
  implement it may change at any time.
- `apply_initial_conditions()` writes `ic=` values into the unknowns before a
  transient starts.

Devices that take part in AC analysis implement `load_ac()` and `currents_ac()` (see
[AC analysis](#ac-analysis)).

Nonlinear devices also implement:

- `linearize()`, called once per Newton iteration before `load()`. The device reads
  its controlling voltages from the iterate, limits their change, and stores the
  operating point `load()` stamps. It takes `&mut self`, so `load()` stays read-only.
  The limiting needs the voltage the device was *linearized* at last time (SPICE's
  `state0`), which is not the previous iterate whenever limiting happened, so the
  device keeps it.
- `converged()`, SPICE's device convergence test: on the new iterate, the current its
  linearization predicts must be within tolerance of the current it was linearized
  at.

A transistor is written as currents between its (internal) nodes, each a function of
a few controlling voltages: for a BJT, base-emitter, base-collector and
collector-emitter currents that depend on `vbe` and `vbc`. The `Branch` helper in
`simf-devices` reserves the slots of one such current and stamps its linearization
`i(v*) + Σ g_k·(v_k - v_k*)`, so a device only computes currents and their partial
derivatives. The equations are written for NPN and NMOS devices; PNP and PMOS negate
the voltages and currents, which leaves the derivatives unchanged.

Because the set of slots is fixed after setup, the matrix sparsity pattern never
changes. A sparse solver can therefore analyze the pattern once and only refactor the
numbers on each iteration.

### Polynomial sources

`PolySource` is SPICE2's `POLY(n)` form of the four controlled sources: a voltage
(`E`, `H`) or a current (`G`, `F`) that is a polynomial of `n` controlling voltages or
of the currents of `n` voltage sources. Vendor macromodels use it to add and multiply
signals.

The coefficients are in SPICE2's order: the constant, then the terms of each degree in
turn, and within a degree the products whose indices do not decrease, in dictionary
order. For two inputs `a` and `b` that is `1, a, b, a², ab, b², a³, a²b, ...`. A single
coefficient with `POLY(1)` is the gain, not a constant.

On every iteration the source stamps its linearization around the inputs `x*`: the
partial derivatives `∂f/∂xⱼ` on the columns of the controls, and
`f(x*) − Σ ∂f/∂xⱼ·xⱼ*` on the right-hand side. A polynomial with no term above first
order has constant derivatives, so it is a linear device and needs no Newton
iterations; the others are nonlinear and take their inputs from each iterate, without
limiting.

### Behavioral sources

`Behavioral` is a source whose voltage or current is a formula (see
[Expressions](#expressions)): `B` with `V=` or `I=`, and `E` or `G` with `VALUE=` or
`TABLE {x} = (x1,y1) ...`, which becomes the formula `table(x, x1, y1, ...)`.

- **Reading the line.** These lines are read during elaboration, with the scope's
  parameters, rather than with the other elements, because every `{...}` of an
  ordinary line has been replaced by a number by then. The formula is folded once per
  run, so `.step` and Monte Carlo change it as they change any value. Inside a
  subcircuit, the nodes and devices it reads are renamed like the instance's own.
- **Stamping.** On every iteration the source stamps its formula's linearization
  around the iterate, as `PolySource` does: the derivatives on the columns of its
  inputs, `f(x*) − Σ ∂f/∂xⱼ·xⱼ*` on the right-hand side. The derivatives come from the
  formula's tape. A formula that is linear in the voltages and currents makes a linear
  device, re-evaluated at each time point because time may change its slopes and
  constant.
- **Inputs.** `V(a)` reads a node and `I(name)` the branch current of a device that has
  one: a voltage source, an inductor, an `E` or `H`, or a `B` with `V=`. `time` is the
  simulation time, 0 outside a transient; like SPICE3, a formula of time adds no
  breakpoints. A state variable (see [States and events](#states-and-events)) is read
  like a constant: it changes only at events, so its derivative is 0.
- **Convergence.** A source with `I=` adds SPICE3's device test: the current its
  linearization predicts at the new iterate must be within `reltol` and `abstol` of the
  formula's value there.
- **Topology.** A current formula that reads the voltage of its own nodes is a path
  between them, as a resistor written as a formula is.
- **Failures.** A formula that gives no finite value (a square root of a negative
  voltage, an overflowing exponential) fails that Newton iteration, which a smaller
  time step or gmin and source stepping can recover from. If the analysis still fails,
  the error names the source and says why.
- **AC.** The small-signal model is the formula's derivative at the operating point,
  which the analysis already gets from `load`.

## Linear solvers

Analyses only see the `LinearSolver` trait:

- `analyze(size, pattern)` runs once, with the matrix entries the devices reserved.
- `factor(values)` runs whenever the values change.
- `solve(rhs)` solves with the last factors.

Three solvers implement it. The first two are built on faer and generic over the
`Scalar` trait (`f64` for DC and transient analyses, `Complex64` for AC analysis):

- `DenseLu` stores the whole matrix and factors it with partial pivoting. Its cost
  grows with the cube of the size.
- `SparseLu` stores only the reserved entries. `analyze` maps every entry to its place
  in a compressed-column structure and computes a column order that limits fill-in
  (COLAMD). `factor` refills the values and eliminates in that order with faer's
  simplicial LU, choosing each pivot row by partial pivoting. It reuses the buffers
  of the previous factors. Circuit matrices have a few entries per row, so its cost
  grows roughly in proportion to the size.
- `FixedPivotLu`, generic too, is for matrices that change little from one to the next:
  those of an AC sweep, `G + jω·C`, which differ only in ω, and those of Newton's
  iterations, from one iteration or time step to the next. It chooses its pivots at the
  first one, by Markowitz's rule: among the four columns with the fewest entries, of the
  entries that are at least a tenth of the largest in their column, the one that could
  fill in least. It keeps the elimination as a list of operations, and later matrices run
  that list on their own values.

An order chosen for one matrix may not suit another, so `FixedPivotLu` checks itself:

1. A pivot below 1/1000 of the largest entry left in its column, or one the singular
   test refuses, makes it choose a new order from the matrix at hand.
2. Each solution is put back into the equations. One that misses an equation by more than
   1e-9 of that equation's own terms is corrected with the same factors, at most twice.
3. If a new order fails as well, or two corrections are not enough, `SparseLu` solves that
   matrix, and any error reported is its own. `--stats` shows how often, as
   `solver fallbacks`.
4. Choosing an order takes as long as many eliminations. In DC and transient analyses, a
   circuit whose matrices keep refusing the order chosen last (some op-amp macromodels)
   soon runs out of credit: a new order costs 40 of 400, and each matrix that keeps the
   order gives 1 back. `SparseLu` then solves the next 1000 matrices, which `--stats` counts
   as fallbacks, and after them two new orders are tried. If they do not last, each rest
   is twice as long as the one before, up to 64 000 matrices. So a circuit that was hard for a while is fast
   again when it is over. The first 64 time points or sweep points solved this way are checked
   for bad scaling, as the operating point is.

Every run of a `.step` chooses its own order, so the results do not depend on how the
runs are shared among threads.

`SimOptions::solver` chooses between them (`simf run --solver`). The default, `Auto`,
is the engine's choice: today `FixedPivotLu` for every analysis, at every size. The dense solver is faster than `SparseLu` at no size:

- On the test circuits, the sparse solver factors 1.7 to 6.5 times faster,
  from 2 unknowns up.
- On grid matrices the two are equal from 9 to 36 unknowns, and the sparse solver is
  39 times faster at 2,025 (see [Performance](performance.md)).

The dense solver stays as the one the others are checked against: a test runs every
circuit of `tests/circuits` with each (`crates/simf-netlist/tests/solvers.rs`).

A pivot that is tiny compared to the largest entry of its column is reported as a
singular matrix and names the unknown where it happened. The comparison is per column
because MNA columns have very different scales: a capacitor at a tiny time step puts
1e10 in its node columns while a voltage source's branch column holds ±1. The sparse
solver eliminates the columns in its own order, so it maps each column of U back to
the unknown that order put there.

## Newton-Raphson

`LoadContext::iteration` tells nonlinear devices how to take their voltages:

- `Junction`: the first iteration of a solve from scratch. Each junction starts at its
  critical voltage instead of the all-zero guess (0 V if the device is `off`), as in
  SPICE's `MODEINITJCT`. This iteration never counts as converged.
- `FromSolution`: the first iteration from a solution (the previous time point, sweep
  point or stepping stage). Voltages are taken as they are.
- `Next`: every later iteration. The change of each junction voltage is limited with
  SPICE3's `pnjlim`: above the critical voltage, a jump of more than `2·N·Vt` becomes a
  logarithmic step that follows the exponential. An iteration in which anything was
  limited is not converged.

Each device limits its own voltages, as SPICE3 does: the BJT uses `pnjlim` on `vbe`
and `vbc`; the MOSFET uses `fetlim` on the gate voltage, `limvds` on the drain voltage
and `pnjlim` on the bulk junction of the source side.

A switch has a state instead of a voltage to limit. It follows the iterates (on above
`VT+VH`, off below `VT-VH`, unchanged in between), and an iteration in which a switch
changed state is not converged. A solve from scratch first settles the state without
hysteresis, from the `on`/`off` keyword, as SPICE3's `MODEINITFIX` phase does. Every
time step starts from the state of the last accepted time point, so a rejected step
leaves no trace.

An iteration has converged when every unknown changed by less than
`reltol·|x| + vntol` (voltages) or `+ abstol` (currents), nothing was limited, and every
device's `converged()` agrees. Transistors test their conduction currents only (collector
and base, drain and bulk): charging currents are differences of terms that grow as
1/step, so at tiny steps their rounding alone would exceed `abstol`. A reported device
current is the model's current at the final solution.

The same rounding limits the branch currents among the unknowns. A branch current is
computed from the KCL equations of its nodes, so it cannot be more precise than about
`ε` times the sum of the magnitudes of their terms. That is normally far below
`abstol`, but not always. At a time step of 1e-17 s a 50 fF capacitance is a
conductance of 1e4 S, a supply's KCL row sums terms of 5e4 A, and the supply current
is known only to about 1e-11 A, while `abstol` is 1e-12 A. Newton would then fail on
rounding noise, and the transient would stop with "time step too small". So when only
currents fail the test, they are tested again with 16 times that rounding floor added
to their tolerance. The measured changes between iterates were 0.3 to 5 times the
floor. This lets transients run with maximum steps of 0.02 ps and less.

The floor counts only the rounding of the sums, not the rounding of the node voltages
that the conductances multiply, nor how a badly conditioned matrix magnifies rounding
in the solution. In a chain of CMOS inverters at rest, at a step of 6e-16 s, the input
source's current moved by about 12 times the floor (4e-12 A), and every cut of the
step scaled noise and floor alike. Steps that small are therefore avoided where they
can be: the first step follows SPICE3 (see [Transient analysis](#transient-analysis)),
where it used to be `1e-5·tmax`.

They cannot always be avoided. SPICE3's first step follows the `tstep` written in
`.tran`, so a `tstep` of 0.1 ps or less still starts at about a femtosecond. After a
corner of an input, the truncation error can ask for steps of 1e-13 s. [Refined solves](#refined-solves) are what make such steps work.

A DC solution from scratch (`.op`, the first point of `.dc`, the start of a `.tran`)
tries, in order, as SPICE does:

1. **Newton** from the junction start, up to `itl1` iterations. Nodes with a `.nodeset`
   are held at their voltages (their equation replaced) for a first solution, then
   released for a second one.
2. **gmin stepping**: a conductance from every node to ground, starting at 1e-2 S, makes
   the circuit nearly linear. Each converged stage starts the next with a smaller
   conductance (by up to 10×; less after a failure), until it is removed.
3. **Source stepping**: every source starts at 0 and is raised to its full value in
   steps that grow after quick successes and shrink after failures.
4. **A pseudo-transient**: the circuit is left to settle by itself. The sources are at
   their DC values from the start, every node begins at 0 V, and the circuit's own
   capacitors and inductors, with 1 pF more from every node to ground, hold it back.
   Backward Euler follows it in steps that double after a quick success and are divided
   by 8 after a failure. Its accuracy in time does not matter, only where it ends: once
   the 1 pF carries no more than gmin would, a plain Newton solve without any of these
   capacitors must confirm the result. It gives up after 1000 steps. With the 1 pF
   capacitors alone, an op-amp follower oscillated instead of settling; its own
   compensation capacitor is what makes it settle.

`Simulator::last_dc_strategy()` says which one worked. The other points of a DC sweep
start from the previous point, and a transient step from the previous time point (with
`itl4` iterations; on failure the point is solved once more with refined solves, see
below, and if that fails too the step is cut by 8). The points where something may have
jumped (a run's first step, a source's corner and the point after it, the points after a
digital output's jump, a rule or a live change) get `itl1` iterations if that is more: a node without
capacitance follows the jump at once, so a shorter step does not make the change any
smaller, and an LED's junction voltage may rise by only a few thermal voltages per
iteration.

In a nonlinear circuit, a numerically singular matrix ends one Newton attempt, not the
analysis. Far from the solution, a linearization can be singular although the circuit
is not. For example, a chain of a dozen CMOS inverters, all linearized at their
switching point, has a gain of about 50 per stage, and the pivot of its supply current
comes out at 1e-17 against entries of 1. As in SPICE3, a DC solution then goes on to
the next strategy, and a transient step is cut. The singular matrix is
reported only if every strategy fails. In a linear circuit a singular matrix is always
an error, because its matrix does not depend on a guess.

### Refined solves

An LU solve is backward stable as a whole: its solution satisfies equations that
differ from the real ones by rounding relative to the matrix's largest entries. In a
badly scaled matrix that is far more than the rounding of the equations with small
entries, and their unknowns come out wrong, by a different amount after each
factorization because the pivots change. TI's LMx58B op-amp model is an example: its
noise generators have nodes held only by 1e9 Ω, other stages carry 680 A through 1 Ω,
and at a step of 4e-13 s the dense and sparse solvers' solutions of the same
equations differed by 1e4 times Newton's tolerance (at `reltol=1e-6`). Newton's
iterates never settled, every cut of the step made the matrix worse, and the
transient stopped with "time step too small". The plain solves also differed from
each other everywhere else, by up to 1 % of the input current's range.

A **refined solve** fixes that:

1. The residual `b − A·x` is computed beyond double precision: each product is split
   exactly into its rounded value and its rounding error (`mul_add`), and each row is
   summed with compensated arithmetic (TwoSum).
2. Its componentwise backward error, the largest residual relative to the magnitudes
   of its own row's terms, says how well `x` satisfies each equation. A correctly
   rounded solution is at about `ε` or less.
3. Above 4 `ε` (LAPACK's criterion), the residual is solved for a correction with the
   same factors, and the correction added; at most twice.

After refinement every equation holds to within rounding of its own terms, whatever
the solver and its pivots: on the LMx58B model the dense and sparse solvers took the
same time points and agreed to 1e-18 V.

Refining every solve of every circuit, though, cost 6 % to 17 % of the run time in
most circuits (up to 45 % in a tiny one), mostly for the residual, a pass over the
matrix in every Newton iteration (see [Performance](performance.md)). And most
circuits do not need it. Plain solves of the test circuits range from 0.01 `ε`
(a CMOS inverter) through hundreds of `ε` (inductors, whose branch equations hold
large `a0·L` terms) to 2e-7 (op-amp macromodels), all far below Newton's tolerance;
the LMx58B model is at 1, an equation not satisfied at all. So SimF refines where it
is needed:

- **Badly scaled circuits, everywhere.** The first DC solution of an analysis (`.op`,
  the first point of `.dc`, the start of `.tran` and `.ac`) is checked once. If its
  backward error is above 1e-6, the circuit is badly scaled: that solution is solved
  again with refined solves, and so is every later solve. Of the test circuits,
  only the four with the LMx58B are. (A `.tran` with `uic` has no DC solution to check.)
- **Elsewhere, where Newton fails at a time point.** The point is solved once more
  with refined solves before the step is cut. Small steps make capacitances large
  conductances and can make any matrix badly scaled; inverter chains with a `tstep` of
  0.01 ps used to stop there, at femtosecond steps, with "time step too small".

Circuits that are neither give exactly the results of plain solves, for the price of
one residual per analysis. `--stats` counts the refinements.

## Nonlinear charges

A nonlinear device keeps one `StateHistory` per charge, as capacitors do. In a
transient step, the integration formula writes the charging current at the new point
as `a0·q + rest`. Around the operating point `v*`, this becomes a conductance
`a0·dq/dv(v*)` plus a current source, added to the device's DC linearization:

```text
i(v) ≈ [cd(v*) + a0·q(v*) + rest] + [gd(v*) + a0·C(v*)]·(v - v*)
```

`accept()` commits `q` at the accepted solution, and `truncation_step()` estimates the
truncation error of `q` like any capacitor's charge. Every charge of a device counts
there. (SPICE3 leaves out the BJT's external base-collector charge.)

Two charges need more than that:

- A charge that depends on two voltages stamps both derivatives. The BJT's
  base-emitter diffusion charge `TF·Ibe/qb` depends on `vbc` through the base charge
  `qb`, so it adds `a0·∂q/∂vbc` between the base-emitter current and `vbc`.
- Meyer's gate capacitances of the MOSFET are not derivatives of a charge. As in
  SPICE3, the gate charge is integrated step by step,
  `q(n+1) = q(n) + ½·(C(n) + C(n+1))·(v(n+1) - v(n))`, so the device also keeps the
  gate voltages and capacitances of the last accepted point.

## Topology checks

Before any matrix is built, devices report how they connect their nodes (`DcEdge`):

- `Conductive`: a finite-impedance path (resistor, inductor with series resistance).
- `VoltageDefined`: a fixed voltage (voltage source, E, H, and an ideal inductor,
  which is a short circuit at DC).
- `Capacitive`: open at DC, but a path during a transient (capacitor).

Union-find passes then catch the most common netlist mistakes with a clear message:

- **Floating nodes:** nodes with no path to ground at all, not even through
  capacitors (for example nodes driven only by current sources).
- **Voltage-source loops:** a voltage-defining element that connects two nodes already
  tied together by other voltage-defining elements. Ideal inductors in parallel, or an
  ideal inductor across a voltage source, are such loops: their DC current is
  undefined.

Nodes that reach ground only through capacitors (the middle of two series
capacitors, a capacitor fed by a current source) have no DC solution. The circuit is
still accepted, because a transient with `uic` needs no DC solution, but `.op`, `.dc`
and `.tran` without `uic` fail with `NoDcPath`, naming the nodes. Nothing is added to
the circuit behind the user's back. To get a DC solution anyway, the netlist can add a
resistor, or set `.options rshunt=<ohms>` (as in ngspice), which puts that resistor
from every node to ground in every analysis.

## Transient analysis

`Simulator::transient` follows SPICE:

1. **Initial point.** A DC solution in `Mode::TransientOp`: sources take their
   waveform's value at t = 0, and nodes named in `.ic` are held exactly at their
   values (their equation is replaced). With `uic` this solve is skipped and the
   transient starts from the initial conditions: `.ic` node voltages, and the `ic=`
   of capacitors and inductors, 0 elsewhere. As in SPICE3, `ic=` applies only with
   `uic` (and a start from power-on, below); without it the netlist layer warns that
   it is ignored from an operating point. A circuit with **no
   operating point**, an oscillator, starts from power-on instead: when the solve
   fails because the rules keep changing the states, parts simulated by events keep
   changing through the analog circuit, or the digital engine finds no consistent
   state (`SimError::no_operating_point`), the transient starts as `uic` does, with
   whatever the failed solve left forgotten (states, events, subsystems; the
   statistics keep its work, as work done), and
   `Simulator::warnings` says why. Any other failure (no convergence, a node with no
   DC path, a rule setting a state to infinity) stops the run as before, and a circuit
   that has an operating point runs exactly as it did.
2. **Companion models.** Each capacitor charge and inductor flux is integrated with
   the trapezoidal rule (default), Gear-2 or Backward Euler. Every method writes the
   derivative at the new point as `a0·q + rest`, so a capacitor becomes a conductance
   `a0·C` plus a current source, and an inductor's branch equation gains `-a0·L` on
   its diagonal. A `K` coupling integrates the mutual fluxes `M·I` separately, which is
   exact because the formulas are linear. The matrix pattern never changes.
3. **Step control.** After each solve, every reactive device estimates its local
   truncation error from divided differences of its history (SPICE's `CKTterr`). A
   step whose estimate asks for less than 90 % of it is rejected and redone; otherwise
   the next step is the estimate, at most twice the last step and at most `tmax`. The
   first step has no history, so its error cannot be estimated and it is accepted
   unchecked. It follows SPICE3 (`dctran.c`): `min(tstop/100, tstep)/10` (without the
   `tstep` term when `tstep` is 0), at most `tmax`, at most a tenth of `tstop/50` and of
   the gap to the first breakpoint, and then divided by 10. It must not be much
   smaller: in a femtosecond step a gate capacitance is a conductance of several
   siemens, and the rounding of the node voltages alone moves a source's current by
   more than `abstol` (see the rounding floor under [Newton](#newton-raphson) and
   [Refined solves](#refined-solves)), and cutting the step only makes that worse.
   `.options steps=strict` (`SimOptions::strict_steps`) asks for more. SPICE's rule
   allows an error of `reltol` of the *larger* of the currents at the two ends of the
   step, or of the charge itself divided by the step, whichever is more. Where a
   rectifier starts to conduct, both are large while the current was still zero a step
   before. The strict rule takes the *smaller* of the two currents, and leaves the
   charge out (its floor, `reltol·chgtol/h`, stays). It costs points: see
   [Differences from LTspice](ltspice-compat.md#integration-and-output).
4. **Breakpoints.** Steps end exactly on every source corner, on `tstart` and on
   `tstop`. The step after a breakpoint uses Backward Euler and is at most a tenth of
   the previous step and of the gap to the next breakpoint. That one damped step is what
   stops the trapezoidal rule from ringing after a corner: without it, a ramp applied
   across a capacitor leaves a current that alternates between ±C·dV/dt forever.

   One damped step is not always enough. When a part of the circuit settles much faster
   than the steps (an LED's 50 pF through its resistor), what is left of its error when
   the steps have grown keeps its size and turns its sign at every step. So the solver
   watches each unknown (`Ringing` in `transient.rs`): one that at two points in a row
   took back its last change to within 5 %, by more than 1e-9 of its value, is ringing,
   and the next step is taken with Backward Euler. A real oscillation small next to its
   bias can also turn round at every point, as its truncation error allows steps of half
   a period and more, but its changes differ in size, so an oscillator still starts. (Not surely
   when it is under about 1e-4 of its bias and the largest step is two of its periods or
   more: give `.tran` a `tmax` below the period.) A damped
   step that would have to be shorter, since other parts of the circuit move, is taken
   again with the trapezoidal rule, and the next one is tried later (after up to 16
   points, and those it takes to see the ringing again): a circuit that never rests takes
   up to some 10 % more points and 5 to 20 % more iterations. Not with a fixed step, nor with the other methods.

   A subsystem may also want a point where nothing changes (`Subsystem::next_look`), such
   as a converter's sampling instant. The step ends there too, but the integration goes
   on as after any other point: it does not start again with Backward Euler, and the next
   step may be at least as long as this one would have been without the cut, within the
   truncation error. If something does change there, the point is a breakpoint after
   all.
5. **Output.** Every accepted point from `tstart` on is saved; nothing is
   interpolated onto `tstep`.

A linear circuit needs one solve per step, and the factorization is reused whenever
the matrix is unchanged (a constant step, or every point of a linear DC sweep).

### Independent parts

A voltage source to ground fixes the voltage of its node, whatever is connected to it. Two
loads of a 5 V supply therefore never affect each other, and neither do two pins of a
microcontroller, except through what joins them outside it. A transient uses this
(`analysis/parts.rs`): it cuts the circuit at the nodes that voltage sources fix, and
solves each of the **parts** by itself, with its own small matrix and its own Newton
iterations. Nothing is approximated, as these are the circuit's own equations in another
order. The convergence tests are those of the whole circuit, applied to each part; only
the currents of the sources between them have none, as they are not solved for.

- **What fixes a node** is an independent voltage source on ground, or on a node another
  one fixes. If a device reads the source's current (`F`, `H`, a formula with `I(V1)`),
  the source is solved for like any other device, and what it feeds is one part.
- **The sources' currents** are not unknowns of any part. Each is the sum of what the
  parts draw from its node, taken from their solved equations.
- **Each output of a digital driver** counts as a device of its own, since outputs only
  share the driver's supply and common.
- **The time points are common**: all parts take the same steps, the shortest any of
  them asks for. Not while the run is played from [stored waveforms](#stored-waveforms),
  where each part has a clock of its own.

**Parts at rest.** Most parts of a circuit do nothing most of the time. One that is at rest
is left out of the time points until something wakes it: a corner of a source or a driver
in it, a change of a fixed node's voltage, a state set by a rule or from outside, or a
source changed during a run. A part is at rest only if all of this holds:

1. At two points in a row, none of its voltages moved by more than `vntol` (1 µV), none of
   the currents it is solved for (those of its inductors and voltage sources) by more than
   `abstol` and 1e-6 of it, and the fixed nodes it stands on did not move at all: a
   capacitor on a supply that ramps carries a current although nothing in its part moves.
2. None of its devices changes with time now (`steady_until()`), nor do the sources that
   fix its nodes.
3. It is where it would end up. No more than `abstol` (1 pA) and rounding still flows into the
   capacitors of any node. The part is solved for its final state, with no current
   in any capacitor and no voltage on any inductor, and that state must be where it is
   already, within the same limits. A part that is only slow fails here: 1 V through 1 GΩ
   into 1 mF moves 20 nV in a step of 20 ms, and is 1 V away from its end.
4. It would stay there. An oscillator before it starts is balanced too, but the least
   disturbance grows. A part made of resistors, capacitors, inductors and diodes always
   stays, which the signs of its matrices show. For others, such as those with a transistor,
   the natural frequencies are computed: none may grow. Parts of more than 40 unknowns that
   fail the first test, and all of more than 400, are never taken to be at rest.

It then takes the final state found in 3 as its solution, at most 1 µV from where it was, so
the error does not add up however long it rests.

**Watches of parts at rest.** What a watch reads cannot change while the part it is on rests,
so a time point reads only the watches of the parts that move, and those whose subsystem
takes a supply from one that does, as their thresholds follow it. When a fixed node moves,
the point reads them all, and so does the next, since a subsystem samples its supplies once a
point is accepted. A debug build reads all of them at every point and stops if one was left
out that reads something new.

The whole circuit is still solved together in the DC and AC analyses, when a part does not
converge, and when the circuit is badly scaled (see [Refined solves](#refined-solves)).
`.options parts=off` (`SimOptions::parts`) does it always, to compare; `simf run --stats`
says how many parts there are.

### Stored waveforms

A chip that sends a byte moves the same wire the same way hundreds of times. So while nothing
but the edges of drivers happens, a transient does not step the circuit
(`analysis/parts/waves.rs`). It **plays** it:

- From an edge on, the part it is in is solved alone, with steps of its own, until it rests or
  its next edge comes. This is its **waveform**, and it is kept.
- When the same edge comes again from the same voltages, the kept waveform is used again.
- The run stops only where something happens: a waveform crosses a threshold of a chip's
  input, a chip changes a pin or wants to look at a voltage, a source has a corner, a rule of
  time fires, or `tmax` has passed. Where nothing happens it also stops, first soon
  after the last event and then after twice as long each time, up to `tmax`, so that a live run
  does not go far past the moment it is asked for.

What keeps the results right:

- **What makes two waveforms the same** is all that the part depends on: the level and the
  conductance of each of its drivers, the voltages of its fixed nodes, the states its devices
  read, the thresholds its watches compare with and what they read, and its own voltages and
  currents at the start, within 0.1 µV or 0.1 µA.
- **The small difference at the start is carried on.** With each waveform goes a matrix
  that says what a small change at its start becomes at each of its points. It is applied
  where a waveform is cut or ends. So a slow filter of fast edges does not drift.
- **An edge that cuts a waveform** gets a time step solved to that very moment.
- **The steps are finer.** They use Gear's method of order 2 at no more than half the
  largest step, where its error is that of the trapezoidal rule at the whole one. The
  truncation error is held 4000 times smaller than `trtol` asks and the smallest charge 10 times
  smaller than `chgtol`. No value, the currents included, may be led further astray than
  `reltol` of its largest size, or the steps stop growing. Only the first step may be taken
  unjudged, where a current jumps at the edge: it is then a thousandth of the shortest time
  that counts.
- **They are checked.** The first time a waveform is used again, and the 2nd, 4th, 8th and so
  on, it is solved once more and compared. If the two differ by more than `reltol`, none of
  that part's waveforms is used again in the run.

A point is recorded where a straight line would miss a value by more than half of `reltol` of
its largest size, so the time points are not those of the common steps.

The common steps take over whenever something moves that this does not cover, and give back after
the next corner or once every part rests: a source or an output that ramps, a
part of more than 12 unknowns, a device whose behavior depends on its past
(`Device::is_repeatable`, which a device must state), a rule that reads a voltage of
a part, a chip that follows one all the time, such as its supply or a display's contrast
(`Subsystem::is_momentary` tells those it only looks at now and then, such as an analog
input), or a watch between two parts that both move. A circuit that is all one part, one
with a digital network or a rule that reads the current of a source between parts is never
played, nor is a run with a fixed step or another integration method than the trapezoidal
one. `.options waveforms=off`
(`SimOptions::waveforms`) switches it off, to compare.

### Trails of large parts

A display whose digits share their segments is one part of 70 unknowns, too many to keep
waveforms of. It is solved in the common steps. But after each edge a nonlinear part with drivers,
whose waveforms are not kept, leaves a **trail** (`analysis/trails.rs`): its voltages and
currents at every time point up to the next edge. When the same edge comes again, the trail helps:

- **As a hint**, from a start that is only alike: within 0.1 V at every node and 10 % of
  every current. Newton's iterations start at the voltages the trail leads to, and the next step
  ends at one of its points if one is near. The iterations end by the same test and the step is
  held to the same truncation error as without a trail. A hint that has not converged after 6
  iterations is dropped, and the point is solved without it.
- **As the solution**, from the same start: within 1 µV and a millionth of each voltage, with
  the default tolerances. The same steps from there give the same solutions, so they are not
  solved again. The small difference at the start is added to every point: a slow capacitor
  charged by fast edges goes on charging.

What makes two edges the same is what makes two waveforms the same: the drivers, the fixed
nodes and the states read, before the edge and after it. What was taken from a trail does not
become one. The first time a trail could be the solution, and the 2nd, 4th, 8th and so on, it is
solved once more, with the same steps, and compared as far as the trail is followed; a
comparison that another part's step cuts short does not count, and is made again the next time. If
they differ by more than Newton's iterations leave open, trails are only hints after that edge,
until the trails are forgotten (when they hold more than 64 MB). As soon as a step is
not the trail's, because another part or a chip needs one in between, the part is solved again.

The time points are not those of a run without trails, so the results are not the same
to the last digit. `.options waveforms=off` and `parts=off` do without trails too, to compare.

## States and events

Some parts have memory that is not a voltage or a current: the flip-flop of a 555, a
relay's contacts, a comparator with hysteresis. A circuit can hold **state
variables** for them, named numbers (true and false are 1 and 0) with initial
values. Formulas read them like constants. Only **rules** change them
(`simf_core::events`). Netlists get them from component files, as `[state]` and
`[[when]]` (see [Component files](#component-files)).

- A rule has a **trigger**, a comparison such as `V(c) > 2/3*V(vcc)`, which must be
  `<`, `<=`, `>` or `>=`; optional **guards**, comparisons that must hold too; and
  **assignments** of formulas to states.
- A rule **fires** when its trigger becomes true while its guards hold. Its formulas
  are evaluated with the solution and the states before the event, and written in
  order; rules that fire at the same instant apply in the order they were added, so a
  later one wins.
- A **state switch** (`StateSwitch`) is closed while a formula of states alone is
  true. Its resistance, `ron` or `roff`, changes only at events, so Newton never meets
  a discontinuity: between events the switch is a linear resistor.

Each analysis starts with the states at their initial values:

- **A DC solution** (`.op`, each point of `.dc`, the start of `.tran` and `.ac`)
  applies the rules whose triggers hold, solves again from that solution if a state
  changed, and repeats until nothing changes. A trigger that holds at a DC solution
  is one that a transient would have seen become true on the way there. Rules still
  changing the states after 10 solutions are a cycle, such as a rule that flips a
  state whenever a voltage is high, or an astable circuit, which has no operating
  point; the error names them. A transient starts such a circuit from power-on
  instead (see [Transient analysis](#transient-analysis)).
- **A DC sweep** carries the states from one point to the next, so hysteresis shows:
  a comparator swept up switches at its upper threshold, swept down at its lower one.
- **A transient** checks every step that passed its truncation check: a rule whose
  trigger was false at the start and is true at the end crossed during the step. The
  crossing time is estimated by interpolating the trigger's distance, `left − right`
  (or `right − left` for `<`), linearly between the two points. If it is earlier than
  the end of the step by more than 1e-9 of `tstop`, the step is retaken to end just
  after it, which gives a closer estimate; otherwise the rule fires at the end of the
  step. If several rules cross in one step, the earliest decides where the step ends.
  The point is recorded with the states it was solved with, and the new states apply
  from the next step, which is taken as after a source's corner: Backward Euler, and
  a tenth of the previous step. Rules whose triggers become true because of the new
  states fire at the same instant.
- **An AC analysis** linearizes around the operating point with the states it settled
  at.

The results of each analysis list the rules that fired in it (`Dataset::events`, also
`Simulator::events`), with their times, and in a DC sweep the swept source's value at
the point where each fired; in a transient, what subsystems report joins them in time
order (`Subsystem::take_events`: a microcontroller's bytes, `Event::what` holding the
words). `simf run --events` prints them, and `--stats` counts them. An RC circuit's crossing is found to 1e-9 of the run, and an astable built from
one state and two rules keeps the period `2RC·ln((1+β)/(1−β))` to 1e-5 (at
`reltol=1e-6`).

## Transient runs in pieces

A program that shows a circuit while it runs, as the GUI will, cannot wait for
`Simulator::transient` to return. `Simulator::begin_transient` computes the initial
point and returns a `TransientRun`, which holds everything the loop carries from one
step to the next: the time and solution, the last three steps, the order, the next step
wanted, an event being located, and the points and events not yet taken.
`Simulator::advance(&mut run, until)` takes steps while the run's time is before
`until`, and `Simulator::advance_while` also asks its caller before each step whether to go
on. The last step may end after `until`: **where the pieces end is not a
breakpoint**, so the steps never depend on how the caller cuts the run (pieces that
follow the wall clock, one step at a time, or one call). `run.take_points()` and
`run.take_events()` hand over what was accepted since the last call, and the run keeps
none of it, so a long run's memory is the caller's to bound. The run records each signal only where
it changes (`Recording`, `simf-core/src/recording.rs`): the values that differ from the
one before by at least a bit, and the points they are at.

What was [played from stored waveforms](#stored-waveforms) is not even written out as points. The
run keeps a **journal** of it (`played.rs`): for each stop, which waveform each moving part played and
from when, and every value at the stop itself. The points of a waveform are kept once
(`Shape`) however often it is played. The solved points and the journal together are a
`Tape` (`tape.rs`). `run.take_tape()` hands it over, and whoever has it can

- write out every point (`into_recording`): `take_recording()`, `take_points()` and
  `Simulator::transient` do, and get the same, bit for bit, wherever the run was cut into
  pieces;
- ask what each signal did up to each stop, without its points (`moving`): its lowest and
  its highest value on the way, and where it ended;
- read a few signals only, over some stretch of time (`series`).

Events are handed over in
the order they were logged; a part may report one dated before an event already taken
(a microcontroller tells of a byte once it is sent), so a caller wanting time order
sorts them.

`Simulator::transient` is `begin_transient`, then `advance` to `tstop`. The tests cut
test circuits, the relay and the ATmega328P into one-step and random pieces and get
the batch run's points and events bit for bit.

- **Open-ended runs.** With `Transient::open_ended`, `tstop` is not a breakpoint and
  the run goes on until the caller stops advancing it. `tstop` still sets the run's
  scale: the default `tmax` (`tstop/50`), the first step and the tolerance of events.
  Far past `tstop`, `hmin` grows with the time (1e-14·t), so that `t + h` stays apart
  from `t`. Netlists cannot ask for this; the GUI's live mode does.
- **One analysis at a time.** Every analysis raises a counter as it starts. A run
  whose simulator has started another analysis since it began is finished: `advance`
  returns an error once, then `Progress::Finished`, as after any error.

### Live inputs

Two kinds of input can change while a run is in pieces, both at the run's time and
never before it, so what was simulated stays as it was:

- **States set from outside.** `Simulator::set_state(&mut run, name, value)` does what
  a rule firing at that instant does: the last point keeps the value it was solved
  with, the change is logged as an event (`x1:position = 0.75`, the instance's name as the netlist writes it), rules that the new
  value makes true fire at once, and the next step is a tenth of the last one at most,
  with Backward Euler. Setting the value a state already has changes nothing.
- **Points added to a PWL.** `Simulator::append_waveform(&mut run, source, points)`
  adds points after the waveform's last one, from the run's time on. If the waveform
  ended before then, its last value is held up to the run's time first, so that it
  does not ramp across time already simulated. Points at the run's time must have the
  waveform's value there (a jump there would be in a step already taken). The new
  corners are breakpoints like any other. The points stay for this run only: the next
  analysis on the simulator starts with the waveform the circuit was built with.
- **Bytes sent to a part's port.** `Simulator::send_bytes(&run, part, port, bytes)` gives
  bytes at the run's time to a subsystem's port that is no node of the circuit
  (`Subsystem::send_bytes`): a microcontroller's USB port. `McuSystem` treats them as an
  input's change: it goes back to a snapshot if the processor has run past that time, and
  keeps them (`Given::Bytes`, beside the levels) to give them again after a later rollback.
  A port that cannot take them refuses with the reason, and nothing changes
  (`Subsystem::takes_bytes` asks without sending).
- **A network outside the circuit** (Phase 16b, `simf-core/src/network.rs`).
  `Simulator::send_network(&run, part, input, at)` gives a part with a radio what a
  network does to it (a device joins or leaves an access point, an Ethernet frame comes, the network to find
  is another)
  at the run's time or later, and `TransientRun::take_network` what the parts did, each
  with its time. The engine only carries them. `McuSystem` treats an input as bytes
  (`Given::Network`), but from the tick after the solver's at the earliest, since what the
  processor did at the solver's is given already. It gives an output once, when the solver reaches its time: outputs
  are numbered in the order the processor finds them, apart from the events (`Told`), so
  that a rollback neither repeats nor loses one.

**Live parameters** build on states. A component file marks a parameter that may
change during a run with `live = true` (the potentiometer's `position`). It stays an
ordinary parameter unless the program reading the netlist names it in
`ParseOptions::live` (`x1.position`): only then does the instance get a state of that
name, starting at the parameter's value, and the parts' formulas read the state
instead of the value (`HideLive` hides the parameter from them). Formulas that read
states are behavioral, so the made-live potentiometer's two resistors become
behavioral sources: its results equal the fixed one's within Newton's tolerance, not
bit for bit. Without the option, as in `simf run`, nothing
changes. The component reader lets only formulas that may read states read a live
parameter, so nothing computed once at the start (another parameter's default, a
capacitance, a model) can depend on it. `LiveParameter::set` checks the value against
the parameter's `min` and `max`, then sets the state.

For the Serial monitor, `Netlist::uart(source)` gives a `uart()` source's line, and
`Uart::frames(bytes, start)` the points of more bytes' frames from `start`, with the
time the last one ends; appended to the source, they reach the line as the same bytes
in a `uart()` source with that `delay` would. They start no earlier than the end of
the netlist's own text (`Uart::text_end`), so that its last stop bit keeps its length.

### Function generator waveforms

A signal generator (a `[[generator]]` part, see
[Component files](components.md#generator)) becomes a voltage source whose waveform is
`Waveform::Function`: `FunctionSettings` (shape, frequency, peak-to-peak amplitude,
offset, duty and symmetry as fractions, edge time) kept as a list of **stretches**.
Each stretch holds the settings in force from its start and the cycle position reached
there, and computes its values as the SIN or PULSE those settings stand for, with the
cycle starting that many periods before the stretch's start. So a square or a triangle
is exactly a PULSE and a sine exactly a SIN, and a new stretch goes on from the phase
the last one reached: a new frequency or shape makes no jump in the cycle, a new
amplitude or offset jumps just after the change. A square's edge is cut to the
shorter of its high and low times, so a fast square stays a square. Corners of a
square or a triangle, and each change, are breakpoints.

A sine has no corners to stop the step growing, so the source limits the step:
`Device::max_step` gives a 64th of the period (`SINE_STEPS_PER_PERIOD`; the straight
lines between the points then stay within 0.12 % of the amplitude), and the run's
largest step is the smallest of the transient's own and every device's. It is taken
after the initial point, which puts back every source's built waveform, so a run that
follows a retuned one starts with the built generator's limit.

`Simulator::retune(&mut run, source, settings)` changes a generator at the run's
time, as a live input does: what is simulated stays, a new stretch starts at
`run.t` (a second change at the same time replaces the first; settings equal to those
in force change nothing), the change is logged as an event (`V1 = sine 2 kHz 2 Vpp
offset 0 V`), the largest step is taken again (a new sine's period sets it), and the
next step is short and starts with Backward Euler, as after a corner. The window
sends it as `Command::Retune` to the live run's thread; turning OUTPUT on and off is
a live parameter of the generator's part (its relay), set like any other.

## Digital engine

Logic is simulated by events, not by the matrix (`simf-digital`). A digital circuit
is made of **nets** and **parts**: gates, Schmitt triggers, flip-flops, tri-state
buffers and truth tables. Nothing is
computed between events: a change of a net is an event, and it schedules the changes
it causes. A net between digital pins only needs no unknown of the analog equations;
where a digital pin meets an analog node, a bridge connects the two (see
[Analog–digital bridges](#analogdigital-bridges)).

- **Values** are 0, 1, X (unknown) and Z (floating). An input reads a floating net as
  unknown, and a known input that decides a gate wins over unknown ones: AND(0, X) is
  0, AND(1, X) is X. Several outputs on one net resolve: equal values agree,
  different ones give X, and Z yields to any driven value.
- **Parts:**
  - the gates BUF, AND, OR and XOR, with 1 to 8 inputs (an `A` line has room for 5).
    XOR is high when exactly one input is, as LTspice defines it, not the parity of
    three or more;
  - the Schmitt trigger, a buffer whose input reads high from its rising threshold up
    and low from its falling one down;
  - the D flip-flop: rising-edge, with asynchronous active-high PRE and CLR. While
    both are high it holds, as LTspice's does: whichever came first wins, and when one
    is released the other acts;
  - the SR flip-flop, with R winning;
  - the tri-state buffer: Q follows its data while its enable is high, and floats (Z)
    while it is low. A change from Z takes the enable delay `ten`, and a change to Z
    the disable delay `tdis` (`ten` unless given), instead of `td`;
  - the truth table, of 1 to 8 inputs: any combinational function, such as a
    decoder's segment. An unknown input makes it unknown only if the row it picks
    matters.

  An unknown PRE, CLR, S or R makes Q unknown only if the outcome depends on it.

  Every part has an output Q and its complement /Q, so the complements of the gates
  (an inverter, NAND, NOR, XNOR) are the same parts through /Q. Flip-flops power up
  with Q low, or high when asked.
- **Delays are inertial.** An output changes `td` after the input change that caused
  it, and only if the inputs held meanwhile. A pulse shorter than `td` does not get
  through, as in LTspice's gates and VHDL's default. The queue orders events by time,
  and events of the same instant in the order they were scheduled. Each scheduled
  change carries a version number: a newer change of the same output cancels it.
- **Parts with no delay** change at the instant their inputs do, after everything
  already scheduled for that instant. Flip-flops on one clock therefore all read their
  D at its edge before any of them changes: a chain of them with no delay shifts one
  stage per edge, as the 74HC shift registers' files rely on.
- **Outputs ramp** linearly between their levels over their rise or fall time, and a
  change midway turns the ramp back from where it is, at the same slope. Each load
  reads the new value when the ramp reaches that load's own threshold, so loads with
  different thresholds switch at different times, as on a real wire. A ramp turned
  back before it reaches a threshold never reaches that load. An output with `Tau`
  approaches its new level exponentially instead.
- **Timing can change**, as when a part's supply does (`Engine::set_timing`): a change
  already scheduled keeps its time, and ramps as the part does when it starts; the
  changes scheduled after it take the new delays.
- **The operating point** is found by evaluating parts with no delay until nothing
  changes, from every net low. Flip-flops keep their state: no clock edge happens at
  an operating point, even for a clock that is high there. A loop with no consistent
  state, such as a free ring of an odd number of inverters, has no operating point:
  `.op`, `.dc` and `.ac` stop with an error naming its parts, and a transient starts
  from power-on instead, as below (see [Transient analysis](#transient-analysis)). In a transient,
  parts that keep changing at one instant, a loop with no delay, are an error too.
- **The points of a DC sweep** after the first are reached from the one before, as if
  the sweep moved slowly: the engine settles again from its last state, dropping what
  was scheduled, and a D flip-flop whose clock read low at the last point and reads
  high now is clocked, with D as it reads at the new point. What that changes can
  clock other flip-flops at the same point, as in a ripple counter. A Schmitt trigger
  keeps what it read, so a sweep shows its hysteresis.
- **Starting without an operating point** (`uic`, or a circuit with none): every output starts low, as every
  node does, each input reads its net, and every part changes what disagrees with its
  inputs after its delay. A free ring of inverters starts this way: all of them switch
  together, every `td`.

The netlist reads LTspice's `A` lines into these parts (`simf-netlist`'s
`digital.rs`): pins 1 to 5 are inputs, 6 is /Q, 7 is Q, and 8 the common terminal. As
LTspice documents, a pin tied to the common is unused. The models are BUF, AND, OR,
XOR, SCHMITT, DFLOP and SRFLOP.

## Analog–digital bridges

`simf-core` knows nothing of logic. It simulates parts by events through a small
interface, `Subsystem` (`simf_core::subsystem`), which `simf-digital`'s
`DigitalSystem` implements for the digital engine and `simf-mcu`'s `McuSystem` for a
microcontroller. A subsystem keeps its own state and queue, reads analog voltages
through **watches**, and sets analog nodes through **driver** devices.

The netlist decides which nets are digital (`simf-netlist`'s `digital/build.rs`):

- **A net is digital** when only digital pins connect it, all of them on parts with the
  same common terminal; nothing else names it (an analog element, a formula, `.ic` or
  `.nodeset`); and the outputs that drive it have no `Cout` or `Tau`. Its level is then
  known exactly from the engine, and it has no unknown in the circuit's equations.
- **Every other net a digital pin is on is analog.** An input there reads a watch, an
  output drives it through a driver. A net that only inputs connect is an error:
  nothing drives it.

The pieces:

- **Watches.** A watch reads `V(node) − V(com)` against the input's threshold, or the
  two thresholds `Vt ± Vh` of a Schmitt input; inputs that read the same voltage at the
  same thresholds share one (for parts that follow a supply, the same threshold
  formulas, since the thresholds change with it). A transient finds where a watched voltage crosses as it
  finds a rule's trigger (see [States and events](#states-and-events)): the crossing is
  interpolated within the step, and the step retaken to end just after it, to 1e-9 of
  `tstop`, or to the subsystem's time resolution if it asks for a finer one
  (`Subsystem::time_resolution`: a microcontroller asks for a quarter of its clock
  period). The engine gets the new value at the interpolated time.
- **Drivers.** An output on an analog node drives an engine net of its own, and a
  `DigitalDriver` device puts that net's level on the node: a level from the common to
  the node behind a conductance, 1/`Rhigh` while high, 1/`Rlow` while low and 1/`Rout`
  while unknown, with `Cout` across. A part's outputs on analog nodes are one device,
  named after the part. Each output's waveform is a list of segments, linear ramps or
  exponential approaches (`Tau`), which the subsystem gives it as the output changes.
  Several outputs on one analog node are several drivers: the node resolves them as
  resistors do.
- **Breakpoints.** The next change the engine has scheduled, and the end of every ramp,
  are breakpoints, so the steps end exactly there, and a digital net's ramps are exact
  in the results, whose points are joined by straight lines. The point at a change is
  solved with the level before it; the new level applies from the next step on, taken
  as after a source's corner. When an output jumps (a step, or a change of its
  conductance), that next step is very short, half the finest crossing tolerance (1e-9
  of `tstop`, or a subsystem's finer resolution): a node that follows the driver at
  once, such as one on a resistor, has
  jumped at its end, so an input watching it crosses there, where a longer step would
  need about ten retakes to find the crossing. The steps then go on as after a corner.
  A digital net that jumps gets the same short step, so that its edge is drawn
  vertical too. A ramp or a `Tau` approach starts without a jump, and needs no such
  step.
- **Looking ahead.** Before each step the transient tells every subsystem where the
  step will end at the latest (`Subsystem::look_ahead`): one that finds its changes by
  computing ahead, as a processor running its program, computes up to there, so that
  its next change before then is a breakpoint. The digital engine schedules its
  changes as its inputs change, and ignores it.
- **Parts that follow a supply,** as a CMOS IC's do:
  - Their levels are fractions of the supply: 0 for low, 1 for high.
  - A watch reads its voltage against fractions of `V(supply) − V(com)`, and reads low
    while that is at or below 0 V, an unpowered part.
  - A driver supplied by a node is a CMOS stage: the output connects to the supply
    through g·r and to the common through g·(1 − r), r being its level. Its levels
    follow the supply at every moment, and the load's current flows through the
    supply.
  - Their delays, ramps, output conductances and input thresholds are a function of the
    supply's voltage (`DigitalSystem::timed`). The subsystem samples its supplies
    (`Subsystem::supplies` and `sample`) at every DC solution, where a conductance that
    changed has the circuit solved again, and at every time point a transient accepts,
    before the crossings in its step are delivered: a change takes the timing in
    effect when it starts. The thresholds go to the part's watches, which are its own
    (`DigitalSystem::unshared_watch`; parts with the same threshold formulas may share
    one), and to the engine, whose loads on a digital net read a ramp against them.
- **Floating outputs.** An output that floats (Z) on an analog node is 1 TΩ, an open
  switch as in SPICE3, so the node keeps a DC path: a pull resistor sets it, and alone
  it shows halfway between the levels.
- **Results.** A digital net is reported as `V(net)`: its level, relative to its parts'
  common, plus the common's voltage. With a supply, the level is that fraction of
  `V(supply) − V(com)`. X and Z show halfway between the levels. In `.ac`, a digital net
  follows its common (and its supply, by its fraction): a level is constant at the
  operating point.
- **DC solutions.** Every analysis starts by resetting the engine and settling it with
  every watch reading low, which sets the drivers for the first solution. A DC
  solution then settles the subsystems together with the rules: a subsystem whose
  watches read something new settles again, and if a driver changed, the circuit is
  solved again. A chain of parts that each read the last one through an analog node
  takes one round per part, so the rounds allowed grow with the watches: 10, and 4 per
  watch. Parts still changing after that are a loop through the analog circuit with no
  operating point, and the error names them. A DC sweep tells the subsystem how each
  point was reached (`Settling`): from scratch at its first point, from the last point
  at the others, where a clock the sweep raised is an edge. With `uic` nothing is
  solved or settled: the subsystems start (`Subsystem::start`) from what their watches
  read at the initial conditions.
- **AC.** No signal passes through a digital part: each output is its conductance to
  the common at the operating point, with `Cout` across, and a digital net follows
  its common.
- **Pin currents.** The driver device reports the current into each output's pin,
  `Cout` included, and into the common, which carries what the outputs give out, under
  LTspice's names: `I7(A1)` for Q, `I6(A1)` for /Q and `I8(A1)` for the common. Inputs
  take no current and an output on a digital net drives nothing, so neither has one.
  In `.ac`, an output is its conductance at the operating point, with `Cout`.

Circuits of `tests/circuits` run all this: `digital_gates`, `digital_timing` and `digital_flops` in transients;
`digital_schmitt_tran` and `digital_schmitt_dc` for Schmitt triggers; `digital_op`,
`digital_dc` and `digital_ac` for the other analyses; `digital_jk` and
`digital_shift_chain`, built of `A` devices as the 74HC flip-flops and registers are
built in their files; two ring oscillators
(`ring_oscillator_3`, `ring_oscillator_5_trise`) and two PWM filters
(`pwm_filter_divider`, `pwm_filter_triangle`). The 74HC component files are
checked against their datasheets (`crates/simf-netlist/tests/logic_ics.rs`).

## Microcontrollers

An ATmega328P runs its program inside SimF (`simf-avr`), from the AVR Instruction Set
Manual (DS40002198C) and the datasheet (DS40002061B). Phase 7 builds it in steps. The
core runs on its own, without a circuit; the chip (`Atmega328p`) runs it in a
circuit (see [The chip](#the-chip) and [In a circuit](#in-a-circuit)), which a netlist
places with the shipped component `atmega328p` (see [In a netlist](#in-a-netlist), and
[Microcontrollers](microcontrollers.md) for users).

The ATmega2560 runs on the same code. `Core<M>` and `AvrChip<M>` are generic over a
`Model` (`src/model.rs`), whose constant `CHIP` holds what the chips differ in: the
memories' sizes, the width of the program counter, the registers' addresses, the vectors,
the ports, timers and USARTs with their pins, the sleep and prescaler bits. `Avr` and
`Atmega328p` are the ATmega328P's, `Avr2560` and `Atmega2560` the other's. Being constants,
they cost a running program nothing: each chip has a core of its own, compiled in this
crate through `Model`'s `step`, `run` and `next_step`, so that its settings and inlining
apply. A `Package` says which pin is where, for the two packages of the ATmega328P. What
follows describes the ATmega328P; `tests/mega.rs` checks what the ATmega2560 has more of
against its own datasheet (DS40002211A).

- **The program** is the flash image of an Intel HEX file (`Program::from_hex`; a bad
  checksum, a malformed line, data past the 32 KB of flash, an address written twice
  or a missing end-of-file record is an error naming its line). Each word is decoded
  once, when the program is loaded, into a table of instructions.
- **The core** is AVRe+: every instruction the ATmega328P has, with the timing of the
  manual's AVRe column (16-bit program counter): 2 cycles for loads, stores, PUSH and
  POP, 3 for LPM, RCALL and ICALL, 4 for CALL, RET and RETI, and so on. The tests
  check every instruction's cycles, and the arithmetic, logic and multiply
  instructions' results and flags against the manual's formulas for every value of
  their register operands (the word instructions for every word, with K of 0, 1 and
  63). An encoding the chip does not have (ELPM, EIJMP and EICALL, which only the
  ATmega2560 has; DES, XCH and the other AVRxm instructions; the unassigned ones) stops the
  program with an error naming its address and what it is, and so does a form whose
  result the manual leaves undefined (`LD r26, X+`), a data address past SRAM, or
  erased flash (0xffff: the program ran past its end). SPM, the flash's
  self-programming, is not modeled and stops it too.
- **Memory** is the data space of the datasheet: 32 registers, 64 I/O registers
  (`IN`/`OUT`, and `LD`/`ST` 0x20 higher), 160 extended I/O registers and 2 KB of SRAM,
  up to 0x08ff, where the stack pointer starts. The registers and SRAM start at 0 (the
  datasheet leaves them undefined). Every write to an I/O register goes through one
  path with a mask of the bits it writes: all eight for a store, one for SBI and CBI,
  which operate on that bit alone (DS40002061B §8). An interrupt flag (in TIFR0–2,
  PCIFR, EIFR, ACSR, WDTCSR, ADCSRA, and the serial interfaces' TXC0 and TWINT) is
  cleared by writing 1 to it and kept by writing 0, so SBI on a flag clears that flag
  and no other. The
  reserved bits of the registers SimF implements read 0 and ignore writes (EIMSK,
  EICRA, PCICR, PCMSK1, and the flag registers PCIFR and EIFR, which have no other
  bits).
- **The registers SimF does not model yet** (`registers::UNMODELED`, 2 of the 87
  registers of 0x20–0xFF: OSCCAL and SPMCSR)
  keep what is written to them, with the reset value, read-only and
  reserved bits and write-1 flags of each one's description in the datasheet, so that
  a program polling one reads what the chip would; nothing else happens. The datasheet gives a few reset bits as X and OSCCAL's value
  as "device specific": 0 here. The first write that sets a bit of a peripheral's
  registers gives a `Warning` naming the register and the peripheral,
  once per peripheral per run, at the first tick of the instruction; writing 0,
  clearing a flag or rewriting the same value gives none. So does any write to a
  reserved address (137 of them; "should never be written", §36 note 1), once per
  address, the byte being kept as before. A copy keeps what has been warned of, and
  `reset` forgets it.
- **Interrupts**: a pending interrupt is taken between instructions while I is set,
  the lowest vector first: four cycles push the program counter (low byte first, so
  the return address sits high byte first above the stack pointer), clear I and jump
  to the vector, 2 words per vector. After RETI, and after any instruction that turns
  I on (SEI, or OUT, ST or STS to SREG), one more instruction runs before the next
  interrupt; the datasheet describes this for SEI and RETI, and SimF gives a store to
  SREG the same rule. Setting I when it is already set adds nothing. CLI acts at
  once. SLEEP with SE set sleeps until an interrupt, which takes four more cycles to
  wake (§10.1), in the mode SM2:0 selects (see the sleep modes below). On its own,
  a step while it sleeps lets time pass to the next thing its timers or serial
  interfaces do that can be seen (a pin they change, or an interrupt they request,
  which it then enters); with
  none coming no time passes, so only an interrupt already requested wakes it. The
  prescaled timers are periodic and read nothing from outside, so the search looks
  4·(MAX + 1) + 1 timer clocks of the slowest ahead (1025·N I/O clocks for an 8-bit
  timer: a transient of up to MAX + 1 timer clocks, then a whole period of up to 2·(MAX
  + 1)): what is not seen by then never is. What the pins drive (the counts of a timer
  clocked by T0 or T1, input captures, and the noise canceler's fourth sample of a run,
  which no pin change marks) comes only from inputs given, and is waited for whatever
  the distance. In a circuit time passes (see [The chip](#the-chip)).
- **External and pin change interrupts** (DS40002061B §13): INT0 on PD2 and INT1 on
  PD3, on a low level, any change, a falling or a rising edge (EICRA, EIMSK, EIFR), and
  a pin change interrupt per port for the pins its mask selects (PCICR, PCMSK0–2,
  PCIFR), whether a pin is an input or an output (a software interrupt). The interrupt
  logic latches the pins at the falling edges of the clock, as the synchronizer does
  for PINx; a change latched at one sets its flag three rising edges later, two cycles
  after PINx shows it, as Figure 13-1 shows for PCIF. The datasheet gives no figure for
  INT0 and INT1, so their flags take as long. A pulse between two falling edges is not
  seen. A flag is set whether its interrupt is enabled or not, and cleared by entering
  its vector or by writing 1 to it. A flag set at or before the end of an instruction
  can interrupt after it. In low-level mode INTn has no flag (INTFn is kept clear) and
  requests its interrupt for as long as its pin is latched low. Only the edges where a
  pin may have changed, an outside change or the end of a write to its port, are
  sampled, so an idle program pays nothing for this; the outside changes are
  forgotten once sampled.

  Two rulings where the datasheet says nothing more: a change is sampled at the start
  of the next instruction, with PCMSKn and EICRA as they are then, so a write to them
  by the instruction during which the change was latched already counts (Figure 13-1
  gates PCMSK a clock after the latch); and a flag that comes due during an
  instruction is set when the next one starts, so a store during that instruction
  that clears the flag leaves it set.
- **Timers** (`timer.rs`, `prescaler.rs`; DS40002061B §15 to §18): Timer/Counter0,
  Timer/Counter1 and Timer/Counter2 (on the I/O clock unless asynchronous, below), one
  engine for all three: a
  `Spec` per timer gives its MAX, its registers, its sixteen-entry mode table, its
  vectors and its few differences (Timer1's TEMP, FOC1x in TCCR1C, its toggling modes).
  A timer clock is a tap of a prescaler, an edge of the I/O clock, or an edge of its
  T0/T1 pin: the edges are numbered from the program's start (`Clock::edge` and
  `Clock::edges_until`, through CLKPR's stretches), and tap N fires at the edges
  `reset + k·N` (PSRSYNC or PSRASY moves `reset`; N = 1 does not go through the
  prescaler, Figures 17-2 and 18-12). Each timer clock ends a slot, the time TCNTn
  holds one value, and what that value decides happens at that clock (the datasheet's
  timing figures, 15-8 to 15-11, 16-10 to 16-13 and 18-8 to 18-11): a compare match
  sets its flag and acts on OCnx, TOP and BOTTOM take the double buffer and set their
  flags, then the counter counts, clears or turns. **Lazily**: between events the
  counter moves by one per timer clock, so a timer keeps its state at an edge (`base`)
  and the next edge that ends an eventful slot (a compare value, TOP, BOTTOM, MAX, or
  the slot after a TCNTn write), found by arithmetic; the core brings it up to date
  only when that edge has passed (a comparison per instruction otherwise) or a
  register is read or written. A store to a timer's register (or GTCCR) is kept until
  the instruction ends: the timers count up to its end as they were, then take it. The compare outputs
  override PORTx in the port (`Port::set_override`), DDRx still deciding the
  direction; on its own, a pin keeps a short history of its direction and output, so
  PINx and the interrupt logic see every edge a timer makes, even inside a long
  instruction. The flags request vectors 7–9 (Timer2), 10–13 (Timer1) and 14–16
  (Timer0), Table 12-6's 0x000E–0x0020. The rulings where the datasheet is silent are
  in [Microcontrollers](microcontrollers.md#timers).
- **The timers' pins** (T0 on PD4, T1 on PD5, ICP1 on PB0): each has a synchronizer of
  its own in the core, with its own place in the port's history (`Latched`): a change
  latched at a falling edge is queued, as an `Edges` entry, at the third rising edge
  after it, where a timer clocked by that pin counts it (if its clock select then takes
  that sense) or where Timer1 captures it. They are sampled with the interrupt logic, at
  each instruction's start up to the tick before; ICP1's change also goes through the
  noise canceler's model, four equal samples. A count can fall inside a long
  instruction: while a timer counts its pin, the core reads that pin ahead before each
  catch-up inside the instruction (with T1, Timer0 and Timer2 brought up to the last
  latch read first, since Timer0's OC0B is PD5), and moves `sampled` (the chip's `earliest_input`)
  past what it read, so that the scheduler rolls back if the circuit later changes it
  there (in lockstep it is read late; `sampled` is one tick for every input, so any pin
  crossing there is). With T1 clocking Timer1, ICP1 is read ahead with it. Otherwise a
  capture needs no reading ahead: one found after
  Timer1 has passed its edge takes TCNT1 from the `anchor`, a copy of Timer1 and its
  prescaler kept where the pins were last sampled, caught up to the edge. (An
  instruction long enough to hide a capture's edge writes no timer register, so no
  write can come between the edge and the capture taken late.)
- **Timer2 asynchronous** (`tosc.rs`; §18.9, §18.11.8): with ASSR's AS2 set, Timer2's
  engine and its prescaler count edges of another clock. The engine does not change:
  only what its edge numbers mean changes, through each timer's domain (`timer_tick`,
  `timer_edges_until` in the core).
  - **The crystal** is a `TimerOscillator`: its period in ticks as an exact fraction
    p/q (2·clock/`tosc`, by continued fractions within 1e-12, else a power-of-two
    denominator). Edge k is at ⌈k·p/q⌉ from power-up, so the edges never drift: at
    8 MHz, 256 edges are exactly 125 000 ticks.
  - **With EXCLK**, the edges are PB6's rising crossings from the circuit, numbered
    from power-up in a queue (`ExternalClock`) and read ahead like a T pin's: `sampled`
    moves past what was read.
  - **The five latched registers** (TCNT2, OCR2A/B, TCCR2A/B) keep a pending value
    and the edge where it lands. The core applies it at that edge as a write there, in
    edge order with the counting.
  - **Flags** found in asynchronous mode are not set at once. The engine reports them
    (`Report::flags`), and the core queues them in `flags_due` at the third rising CPU
    edge after their TOSC1 edge, where `sample_pins` sets them.
  - **PB6 and PB7** are taken from the port with a date (`Port::take`/`give`, a
    `taken_at` schedule per pin), so a read whose sample falls after the AS2 write sees
    them as 0.
  - **The datasheet's prohibitions** are errors (`AvrError::Forbidden`): a write
    while busy, EXCLK changed while AS2 is set, AS2 without the RC oscillator, a CPU
    clock not more than 4·`tosc`, and EXCLK edges too close. An error found during a
    catch-up is kept in `fault` and returned by `step`.
- **Power reduction** (§10.11.3): PRR is the core's register. Its PRTIMn bits set
  `Timer::frozen`: the engine's clock source is then stopped and it takes no capture,
  while `base` moves on, so the clocks of the frozen time are lost. The register access
  of a frozen timer reads 0 and ignores writes, with `Warning::Frozen` once per timer.
  PRTIM2 stops Timer2 only while AS2 is clear, re-evaluated at each PRR or ASSR write
  (`refreeze`). PRUSART0, PRSPI and PRTWI stop a serial interface likewise
  (`Serial::set_power`): it is not brought up to date nor reads its pins while stopped,
  its registers read 0 and ignore writes (`Warning::Frozen`, once per interface), and
  when let go its time anchors (USART0's counter, SPI's next SCK edge, TWI's half) move
  by the stopped time (`thaw`), its pins followed again from then. PRADC stops the ADC
  (`Adc::set_power`) the same way, and takes the ADC's multiplexer from the comparator.
- **The ADC and the analog comparator** (`analog.rs`; §23, §24) are engines like the
  timers, counting CPU clock edges. The ADC (`Adc`) keeps the edge its prescaler counts
  from, a conversion's sample and end edges (Table 24-1), and the rises of the flag its
  auto trigger listens to: a timer reports the rises of a watched flag in its `Report`
  (`Timer::set_watched`), INTF0's come from the core's `flags_due` (applied up to the
  catch-up, `apply_eifr_due`), ACI's from the comparator. A conversion's voltages are
  read at its sample's tick: on its own from `Avr::set_analog_source`; joined, the
  chip gives `Mcu::sample_needed` and waits (`sample_blocked`: it does not run past
  the sample's tick) until the scheduler calls `set_sample`. The result is computed at
  the end. The comparator (`Comparator`) keeps its 14 comparisons (AIN0 or the bandgap
  against AIN1 or ADC0–5) as `Schedule`s given from outside, the selection in time
  (ACD, ACBG, ACME, ADEN, PRADC, MUX2:0, changed at a write's end), and its
  synchronizer (`synced`, `seen`): a change of the output is latched at the falling
  edge at or after it and seen two rising edges later. Through ACIC its output replaces
  ICP1 in Timer1's capture front end (`timer_pin_level` and its neighbours). Their
  vectors are 21 (ADC) and 23 (ANALOG_COMP), words 0x2A and 0x2E. DIDR0 and DIDR1 are
  the ports': a disabled pin reads 0 from the write's end (`Port::set_disabled`), a
  change the latch samples like an outside one.
- **The EEPROM and the watchdog** (`eeprom.rs`, `watchdog.rs`; §8.4, §11.8) are lazy
  engines too. The EEPROM has no due tick: whether a write runs is worked out where it
  is read (`busy(t)`), and while the chip sleeps the write's end is where EE_READY may
  wake it (`next_request`). The watchdog has one (`watchdog_due`, its next time-out's
  edge), checked once per step, at a store to its registers and while the chip sleeps;
  a time-out seen at a store's end comes before the store, and one that resets leaves
  the store nothing to do. The
  EEPROM's contents are an `Arc<[u8; 1024]>`, written through `Arc::make_mut`, so a
  snapshot copies a pointer. A store to their registers takes effect at the
  instruction's end (`io_writes`); a store that starts a write or a read halts the CPU
  2 or 4 cycles more (`Outcome::halt`, added to the instruction's cycles), the
  peripherals running on. The timed sequences (EEMPE then EEPE, WDCE with WDE then the
  new WDE and WDP3:0) count their four cycles as CLKPR's does. The watchdog's time-out
  is `restart` + N cycles of 128 kHz, in ticks of the source clock, seen at the CPU's
  next rising edge; WDR is a pseudo-store (address `u16::MAX`), so it costs nothing to
  the steps that do not use it. A time-out that resets stops the core there
  (`Step::Reset`): on its own it resets itself and starts again a cycle later; in a
  chip, the chip resets it (WDRF, a one-cycle pulse, the start-up). EE_READY and WDT
  are vectors 22 and 6 (Table 12-6's No. 23 and No. 7).
- **Sleep modes** (§10; `Sleep`, `SleepMode` in `cpu.rs`): SLEEP
  records the mode, the tick its sleep starts and, in the four deeper modes, the
  clamp. Gating is lazy like the rest: the engines a mode stops (Table 10-1) are
  brought up to the SLEEP's end and then given no clock edges until the wake, so a
  sleep costs nothing per tick. The clock itself is a list of stretches (`clock.rs`),
  and a stretch of period 0 is a stopped oscillator: Power-down and Power-save stop
  it, and the wake-up's restart puts a stretch back. The restart r is decided once, at
  the tick an interrupt is first requested (`wake_edge`), and kept in `Sleep::restart`:
  Power-down and Power-save, the oscillator's first edge at or after it plus its
  start-up "from Power-down and Power-save" (Tables 9-4 to 9-16, as the fuses select
  it; with the BOD off, 60 µs at least); Standby and Extended Standby, six clock cycles
  from that edge, at the CPU clock's next edge; ADC Noise Reduction, the next rising
  edge. From r the CPU is halted four cycles, then enters the interrupt in four more;
  reaching r with nothing pending (a level released before it) runs the four-cycle
  halt and the next instruction. The start-up is counted in the core, not in the
  chip's reset phases: the datasheet times it from the wake, and the core alone must
  wake from Power-down too. At the SLEEP's end the changes the synchronizer latched
  while the clock ran are taken, unclamped (their flags due at the ticks the running
  clock gave them); from there, while the I/O clock is stopped, the interrupt logic
  reads the pins asynchronously (`latch_pins`): a change whose falling edge is at or
  after the SLEEP's end sets INT0/1's and the pin change flags at its own tick and
  decides the wake there, so the wait's candidates are each queued change's next tick,
  besides the engines' due ticks and r. With the oscillator stopped, the last falling
  edge stays the one before the SLEEP, so the port could fold nothing a long sleep
  brings; instead `sample_pins` keeps only the last change of each pin and comparator
  input between that edge and r (`Schedule::squash`): the interrupt logic has taken them
  at their own ticks, and every synchronizer latches them at the first falling edge
  after r, which reads only the level they leave. The clamp (§10.10.6, §14.2.5) holds
  the latched levels of the pins no enabled interrupt reads at 0 from the SLEEP to r,
  where their real levels are taken, with the flags a 0→1 sets. BODS (`write_bods`, §10.11.2) is MCUCR's timed
  sequence of 4 then 3 cycles; a SLEEP while it reads 1, into a deep mode with the BOD
  on, opens a window from the SLEEP to r (`Avr::bod_off`) in which the reset logic does
  not see a brown-out (`Monitor::activation`): one still there at its end acts then.
  Timer2 asynchronous in Power-save keeps counting from its own crystal; its flag is
  seen at the timer clock's next edge, and TCNT2 reads its pre-SLEEP value until the
  first timer-clock edge after r (§18.9's "after wake-up").
- **The serial interfaces** (`serial.rs`, `usart.rs`, `spi.rs`, `twi.rs`; §19 to §22)
  are engines like the timers, counting CPU clock edges and brought up to date lazily
  (`Serial::catch_up`): at their next event (`next_event`, folded into the core's
  `serial_due`), at an access to their registers, and while the chip sleeps. A store
  to their registers takes effect at the instruction's end (`io_writes`), after they
  are brought up to it. Each returns a `SerialReport`: the overrides of its pins at
  their edges (`Override`: direction, level and pull-up, each replacing the port's or
  not, Tables 14-4 to 14-11), its events, its warnings, and a clock too fast from
  outside (`AvrError::Forbidden`). They read their input pins through `Inputs`, the
  core's `PinView`: a sample at an edge reads the level latched at the falling edge
  before it, as PINx does; a pin they react to (RXD, a slave's XCK, SS and SCK, SDA and
  SCL) is followed as a `Watch`, whose next seen change is a due event. Four rules
  keep them exact while the port forgets each pin's past (`sample_pins` folds what lies
  before the last latch): (1) before folding, the core brings them up to now if one of
  their pins changed since they last read it (`serial_read`), and each catch-up reads
  every sample up to its edge (USART0's receiver its idle samples too); (2) while they
  read pins, `sampled` (the chip's `earliest_input`) moves to the latch before each
  step's end, since they react inside an instruction: the scheduler rolls back for an
  input before it (lockstep reads it late, by up to an instruction); (3) an input given
  on one of their pins, and a store that enables one, makes it due at the edge that
  will see the change, and USART0's idle receiver is due at the sample that reads
  RXD's next known change (a break given last of all is still received); (4) they are
  brought up to date one event at a time (`advance_serial`), the pins each event
  changes given to the ports before they read on, since a TWI reads back the lines it
  drives (its own SCL rising, its own bit on SDA). Their vectors are 17 (SPI_STC), 18–20 (USART_RX, UDRE, TX) and
  24 (TWI), words 0x22–0x28 and 0x30 of Table 12-6. The rulings where the datasheet is
  silent are in [Microcontrollers](microcontrollers.md#usart0).
- **Time** is counted in ticks, half periods of the clock source, whose rising edges
  are the even ticks. Undivided, a CPU cycle is 2 ticks: on its own, from reset, cycle
  k spans ticks 2k to 2k + 2 and its falling edge, where the synchronizer latches, is
  at 2k + 1. The system clock prescaler (CLKPR, §9.12.2) divides the clock by N = 1 …
  256: a cycle is then 2N ticks, its falling edge in its middle, and the divided
  clock's edges are every 2N ticks from the program's start (the prescaler's counter).
  CLKPCE is set by a store that writes 0 to the other bits, and a store that ends in
  the four cycles after it writes CLKPS (a reserved value, 1001–1111, is an error);
  rewriting CLKPCE neither extends the window nor clears it. The datasheet puts the
  new clock between T1 + T2 and T1 + 2·T2 after the write, two edges in between, and
  says the moment cannot be predicted; SimF's rule: one more cycle of the old clock,
  then a cycle that ends at the first edge of the new divided clock at least T2 later.
- **The ports** B, C and D (PC7 does not exist): each pin drives low, high, its pull-up
  (PORTx set on an input, unless MCUCR's PUD) or nothing. A pin's drive changes at the
  end of the instruction that writes it; writing 1 to a PINx bit toggles PORTx. The
  program reads PINx through the synchronizer: an instruction starting at a rising
  edge reads the pins as they were at the falling edge before it (t − 1 undivided), so
  an external change is seen ½ to 1½ cycles later and a written output one cycle
  later, as the datasheet's Figure 14-4 shows. SBI and CBI change one bit only, so on
  a PINx bit they toggle that pin alone. Outside, an input is driven by a list of
  changes per pin, each from its tick on, which may lie ahead of the processor. On its
  own, an output reads what it drives and nothing else drives an input: it reads low
  unless that list says otherwise, even with its pull-up on. In a circuit every pin
  reads its node, an output too (Figure 14-2), so a pin pulled the other way by its
  load reads that.
- **Snapshots**: the flash is shared behind an `Arc`, so a copy of a processor is
  cheap (about 7 KB for an ATmega328P, 20 KB for an ATmega2560, most of it the RAM and the
  ports), which the scheduler that joins it to the circuit uses to run
  ahead and roll back.

### The chip

`Atmega328p` (`crates/simf-avr/src/chip.rs`) is the ATmega328P with its fuses and its
clock, behind `simf-mcu`'s `Mcu` trait (see [In a circuit](#in-a-circuit)). Its tests
are circuits built in Rust (`crates/simf-avr/tests`: `electrical`, `fuses`, `clock`,
`reset`, `sleep`, `circuits`).

- **Pins and inputs** (`PINOUT`): its 23 I/O pins in the order of the 28-pin PDIP
  (Figure 1-1), pin k of the trait being the k-th: 1 PC6, 2–6 PD0–PD4, 9–10 PB6–PB7,
  11–13 PD5–PD7, 14–19 PB0–PB5, 23–28 PC0–PC5. Inputs 0–22 read those pins, input 23
  the power-on reset (VCC against 1.4 V rising, 1.3 V falling) and input 24 the
  brown-out detector (VCC against its level; unwired with the BOD off). VCC (7), GND (8
  and 22), AVCC (20) and AREF (21) are supplies. `Atmega328p::wiring` places it in a
  circuit: three domains, VCC (ports B and D, PC5:4, and PC6 with RSTDISBL
  programmed), AVCC (PC3:0, §1.1.7) and the RESET pin (PC6 otherwise, on VCC). The
  pins an oscillator takes float, and their inputs are unwired.
- **Electrical values** (`electrical`): typical, at 25 °C, read off the datasheet's
  plots (§31.8), each with its figure and page in the code. Between a table's points
  they are linear in the supply, and outside them held (thresholds as fractions of the
  supply), so the pull-ups hold from 5 V up; the output resistances, plotted at 3 V
  and 5 V only, follow their line from 1.8 to 5.5 V and hold outside.

  | Value | From |
  | --- | --- |
  | Output resistances | least squares through the origin over the plots' 5–20 mA points: 23.43 Ω low and 25.93 Ω high at 5 V, 33.60 Ω and 40.00 Ω at 3 V (Figs 31-352 to 31-355); linear in VCC, extended to 1.8 and 5.5 V (there is no plot below 3 V). Every plot point is within 1 % of VCC plus the plots' 0.01 V; the 3 V high side bends (36 Ω at 5 mA, 42 Ω at 20 mA), its worst point 35 mV off. |
  | Pull-up | 37.9 kΩ at 1.8 V, 35.8 kΩ at 2.7 V, 36.6 kΩ at 5 V: where the currents at 0 V and at VCC/2 both lie in the plots' bands (Figs 31-346 to 31-348). |
  | Input thresholds | VIH and VIL at twelve supplies from 1.8 to 5.5 V (Figs 31-356, 31-357); their difference is within 0.02 V of the hysteresis plot (Fig 31-358) except at 2.2 V, where the plots disagree (0.42 V against 0.36 V). |
  | RESET pin | VIL (Fig 31-360) and VIL plus the hysteresis (Fig 31-361, whose curves are labelled); its pull-up 51.1, 49.1 and 46.1 kΩ at 1.8, 2.7 and 5 V from its current at 0 V (Figs 31-349 to 31-351: the curves bend to 0 near VCC). |
  | BOD | rising and falling 1.829/1.797 V, 2.760/2.688 V, 4.350/4.274 V (Figs 31-362 to 31-364, whose midpoints are Table 29-12's typical VBOT; Table 29-11 prints a 50 mV hysteresis). |
- **Fuses** (`Fuses`; `Fuses::UNO`, which `Config::uno()` takes, are an Uno's without
  its boot loader: lfuse 0xFF, hfuse 0xDF, efuse 0xFD). CKSEL3:0 selects the source (Table 9-1): a crystal takes PB6 and
  PB7, an external clock PB6 (their DDRB, PORTB and PINB bits read 0, and the pins
  float); the internal oscillators run at exactly 8 MHz or 128 kHz (OSCCAL changes
  nothing), and a clock given otherwise is an error. SUT1:0 and CKSEL0 select the
  start-up (Tables 9-4 to 9-16, the time-outs at the 5 V values they print). CKDIV8
  divides the clock by 8 from reset. BODLEVEL2:0 sets the BOD; RSTDISBL makes PC6 an
  I/O pin (with the other VCC pins' values: the datasheet has none for it), and
  otherwise it is the RESET pin: always its pull-up, DDC6, PORTC6 and PINC6 read 0, so
  PCINT14 never fires. BOOTRST with BOOTSZ1:0 starts the program at the boot section
  (Table 27-13). WDTON keeps the watchdog on in system reset mode (`Setup::wdton`).
  CKOUT and DWEN programmed, and the reserved codes, are errors: SimF does not model
  them. So is a write that sets MCUCR's IVCE or IVSEL.
- **Reset** (§11): the power-on reset acts a tick after VCC falls through 1.3 V; the
  BOD once VCC has stayed below its falling level for tBOD (2 µs); the RESET pin once
  it has stayed low for tRST (2.5 µs, printed in the Max column: the width every chip
  resets at, whatever VCC). Each lets go when its input is high again; while any is
  active the chip is held in reset, and the start-up counts from when the last lets go
  (with the BOD on, VBOT+ on a rising supply, §11.5), from the clock source's next
  rising edge: the time-out, then the oscillator's start-up and 14 CK (§9.2.2: from a
  reset "the start-up sequence for the clock includes both the time-out delay and the
  start-up time"). With the Uno's fuses at 16 MHz that is 65 ms + 16 398 CK. A source
  that comes back during the count stops it. A transient's start is a power-up: the
  count starts at 0 if every source is let go then.
- **At a reset** the I/O registers take their initial values, the program counter the
  reset vector, and every pin floats at that tick (the RESET pin keeps its pull-up),
  with the changes that makes; a reset whose moment falls inside an instruction acts
  at its end, at most an instruction late (the trait's causality: an instruction's
  effects depend only on the inputs before its start). A power-on reset clears the
  registers and SRAM; the others keep them (the datasheet resets only the I/O
  registers). MCUSR (bits 3:0) gets PORF from a power-on reset, which clears the other
  flags, and BORF, EXTRF or WDRF from a reset that starts while VCC is above VPOT; a
  source already active at power-up sets none, so a power-up shows PORF alone. The
  watchdog's reset comes at the end of the instruction its time-out fell in (or at the
  edge, asleep), a pulse of one clock cycle (Figure 11-6), after which the start-up
  counts as after the others. The EEPROM keeps its contents through every reset; a
  write under way completes, except through a power-on reset, which is an error
  (`AvrError::Unspecified`: the datasheet does not say what the byte becomes).
- **Asleep** time passes: `run` lets the interrupt logic latch the inputs it has
  been given and the timers the mode leaves running count, and wakes where its restart
  is (see the core's sleep modes above), stops where a timer changes a pin, or lets
  time pass to its limit;
  `next_step` reports the first of those, or a reset that the inputs foretell, so the
  scheduler steps the solver only there.
- **For the scheduler**: its tick is half the source's period, its shortest clock
  period 2 ticks (undivided), so its inputs' crossings are located to half a tick.
  Running, it has read its inputs up to the start of its last instruction; asleep or in
  reset, up to where it has run. In reset `next_step` reports where the program will
  start.

### In a circuit

`simf-mcu` joins a microcontroller to the circuit, whatever its core. The scheduler is
built and checked with a small test processor (`crates/simf-mcu/tests`), and with the
ATmega328P ([The chip](#the-chip)).

- **What it needs of a processor** (the `Mcu` trait): its time in ticks and the length
  of a tick, the ticks of its clock period, its pins (what each drives: high, low, its
  pull-up or nothing) and its inputs (logic levels it reads), running to a tick or to
  its next change of a pin, an input's change from a tick on, and the earliest tick
  whose inputs it may not have read yet (an input may still change from there on
  without changing what it has done). A copy does what the original does when it is run
  to the same ticks and given the same inputs.
- **Where it is** (`Wiring`): each pin's node and supply domain, and what each input
  reads, a pin's node against fractions of its domain's supply, or a node such as a
  supply against fixed thresholds in volts, as a power-on or brown-out detector does.
- **Pins** are the outputs of `DigitalDriver` devices supplied by their domain, one
  device per domain: high through `rhigh` to the supply, low through `rlow` to the
  ground, the pull-up through its resistor to the supply, an input through 1 TΩ. The
  resistances, and the inputs' thresholds, are a function of the domain's supply
  (`Electrical`), sampled at every solution as for the 74HC parts; a pin's change takes
  the values in effect when it is made. A pad with an output stage of four strengths
  and both pulls (`Drive::Pad`, the ESP32-C3's, Phase 10d1) is one Thevenin source of
  whatever is on: the output through its strength's resistance (`Electrical::strengths`)
  and each pull through its resistor (`pull_up`, `pull_down`), so a pull left on while
  the pin drives loads it as on the chip. A pad may add a strong pull-up
  (`Drive::Pad::strong_pull_up`, one of `Electrical::strong_pull_ups`: the C3's USB
  pull-up, Phase 10d2), a third resistor in the same source. The ATmega328P keeps its
  `Low`, `High` and `Input` drives, and fills the new fields with its one output
  resistance (and infinite strong pull-ups).
- **Inputs** are watches, whose crossings are located to a quarter of the clock
  period. A crossing at time t is the input's change from the first tick at or after
  t (a time within 1e-12 of a tick, relatively, is that tick). A comparison
  (`Input::Compare`) is a watch of one node against another or a fixed voltage, with a
  numerical band of ±1 µV (`COMPARE_BAND`) so two nodes at the same voltage do not
  chatter on the solver's rounding; with a `Delay`, its change is given that long after
  the crossing, at the delay's supply voltage at the last sample.
- **Samples** (`Wiring::analog`): nodes whose voltages the processor reads as numbers
  at an instant it names (`Mcu::sample_needed`), such as an ADC's sample-and-hold.
  They are sampled with the supplies at every accepted time point (`Subsystem::sample`,
  paired with the time in `advance`) and kept as long as a snapshot may need them. An
  instant the solver has not reached is a look (`next_look`), so a time point
  lands on it and the voltages there are exact; the processor stops before using them
  and goes on once given (`set_sample`). An instant already passed (lockstep reading an
  input late, a rollback past it) is read off the straight line between
  the time points around it (`Activity::late_samples`). An analog node that is not a
  pin's or a supply's gets a floating pin's 1 TΩ to ground (`McuSystem::leaks`), so a
  node only on it keeps a DC path.
- **The scheduler.** Before each step of the solver the processor runs ahead to the
  step's end at the latest, and stops at its first change of a pin, which becomes a
  breakpoint; the change is made when the solver reaches it, so the point there is
  solved with the drive before it, as for the digital parts. It runs at most a
  horizon past the solver's time (2²⁰ clock cycles), whose end is then a look,
  and takes a snapshot where a look-ahead starts and every 2¹⁶ cycles after it, so that a
  rollback replays about one step of the solver. While it waits (asleep, or held
  in reset: its next step is not now), running is cheap and so is running again: it
  goes to its known wake or to the step's end, with no horizon and no snapshots on the
  way, and the horizon counts from where it waited, so a long wait makes no
  time points. An input that changes at a tick it may already have read sends it back
  to the last snapshot that may still take it, with the inputs given since; it runs again
  from there. Snapshots the solver has passed are dropped, but the last. Right after a change the solver's step is very short (see
  [Breakpoints](#analogdigital-bridges)), so a pin that reads back its own output, as
  PINx does, sees the change at the next tick without a rollback. An error found ahead,
  such as an instruction the chip does not have, stands once the solver reaches its
  time; a rollback before then undoes it. An input given before the solver's last
  time is read late, from there; a transient never gives one, as its crossings lie in
  the step it accepts (the guard is for other callers).
- **What a snapshot is.** Right after an edge the solver's steps are nanoseconds, and a copy
  of the processor at each would cost more than the program. So the copies are 4 µs apart
  at least (less only if snapshots are asked for more often than that), and the scheduler keeps every call it made to the processor since the oldest
  one: each run with the tick it was to stop at, each input, each sample. A snapshot is a
  place in that list. To go back to it, the scheduler takes the last copy before it,
  repeats the calls between the two, and drops what they find, which was found already.
  Repeating the calls, and not only running to the same time, makes it safe for a chip whose
  work depends on the ticks its runs are cut at: other cuts could lose a change the circuit
  already has, or make it twice (`a_rollback_runs_again_exactly_as_before`). None of SimF's
  chips is such a one today; the classic ESP32 was, before it planned
  [its cores' turns](#the-esp32) by itself.
- **The contract** (on the `Mcu` trait): a change at a tick depends only on the inputs
  before it; the earliest unread tick does not go back as it runs; an input's level at
  the operating point is given as its level from before the start
  (`set_initial_input`), not as a change; `next_step` includes a wake that the inputs
  given foretell; `run` stops at any change of a pin, whatever makes it.
- **Without speculation** (`Speculation::Off`), each instruction runs once the solver
  has reached its start (the one at tick 0 before the first step), so the solver steps
  at every instruction: much slower, and the same results, which the tests check
  (`running_ahead_gives_what_running_in_step_gives`, with the paths of the scheduler
  taken, and at 16 MHz from the start; for the ATmega328P with a reset, sleep and the
  prescaler in the program). The inputs there are sources whose edges are straight
  lines, which the solver follows exactly whatever its steps. An input through an RC
  crosses where the solver's integration puts it, to about 10 ns at the default
  tolerances, and the two modes step differently: at 16 MHz, whose ticks are 31 ns, a
  crossing can then fall a tick later in one mode than in the other.
- **At a DC solution** (`.op`, `.dc`, `.ac`, and a transient's operating point) the
  processor is held in reset: it does not run, and its pins drive what they drive at
  reset. A transient starts it at time 0, from what its inputs read at the operating
  point, or at the initial conditions with `uic`.
- **The chips' fast paths** (`simf-avr/src/cpu/fast.rs`, `simf-esp32c3/src/fast.rs`).
  Around each instruction a chip brings its peripherals up to date, looks for a reset
  and an interrupt, and compares its pins; most of the time none of it can change
  anything. `run` therefore finds the first instant at which something other than the CPU
  may act (a peripheral's event, a reset by a pin or the supply, the ADC's sample, the
  end of the run), and up to there runs *plain* instructions back to back: those that
  touch only the registers, the memory and I/O that does nothing by being read. Any other
  instruction, and any state in which an interrupt could be taken, goes through the
  whole step. Each instruction has one implementation, which both ways call.
  - The ATmega's (`cpu/fast.rs`) runs plain instructions back to back up to the next event, and
    the one the event falls in, or one that writes a peripheral, as a whole step does. So it goes
    on through events, up to a change of what a pin drives, a wake, or one of the few events
    left to the whole step: interrupts, the ADC's, the comparator's and the watchdog's. **A loop
    that only waits**, such as one that reads TWCR until the bus is done, is run once more. If
    that pass changed no register, and what it reads stands still until the next event, all the
    passes up to there are taken at once.
  - The C3's keeps decoded instructions by address (`simf-riscv/src/cache.rs`), each
    compared with the memory's bits when it is used, so that a program that writes code
    needs no other care; and the PMP keeps the last two regions it allowed for each
    kind of access, forgotten when an entry changes. It ends at the first access to a
    peripheral but SYSTIMER's count, which programs that wait read over and over. The
    performance counter goes on in it while it counts cycles, as after the bootloader;
    counting other events without cycles turns the fast path off. Load
    and store triggers are checked as ever (esp-hal guards its stack with one); an
    execute trigger turns the fast path off.

  `set_fast(false)` turns it off. The tests of each chip (`tests/fast.rs`) run the
  test programs and random ones both ways in random slices and compare the two
  chips after each.
- **Warnings** (`Mcu::take_warnings`: a tick and a sentence, such as the ATmega328P's
  write to a register it does not model) are handled much as the pins' changes: one
  found ahead is given when the solver reaches its tick, and one found again after a
  rollback, up to where they were given, is not given twice. Unlike a change, a
  warning does not stop the processor running ahead, so a snapshot may come after one
  not given yet: a rollback keeps the warnings before the snapshot it goes back to
  (the snapshot has warned of them, and will not again) and drops those after. They
  are not breakpoints. The subsystem gives them to the transient
  (`Subsystem::take_warnings`, after each advance), which keeps each once in
  `Simulator::warnings`; a netlist's run adds them to its warnings, each once over the
  runs of a `.step`. The time in a message (here and in an error found ahead) is
  rounded to 12 significant digits, so a tick reads as it is (`2e-5 s`).
- **Events** (`Mcu::take_events`: a tick and words, such as the ATmega328P's "USART0
  sent 0x48 'H'") are given at their ticks too, but told apart by number, in the order
  the processor finds them, not by time: a peripheral brought up to date lazily dates
  an event before the step that finds it, so a time filter would drop one or give it
  twice. Each snapshot keeps how many it had found; a rollback drops the ones found
  after, and the processor finds them again with the same numbers, which are not given
  twice. The subsystem gives them to the transient (`Subsystem::take_events`), which
  puts each among the dataset's events (`Dataset::events`) by its time, prefixed with
  the instance's name.
- **Several processors** are several subsystems, each on its own clock.
- **What it did** (`Activity`): the rollbacks, snapshots, copies and late changes of the last
  analysis, and, when asked, every change it made and every input it was given, with
  their ticks.

### In a netlist

A netlist places a microcontroller through a component file, whose `[[mcu]]` part names
a model (`PartKind::Mcu`): the shipped `library/components/atmega328p.toml` has one,
with its pins in DIP order and its parameters (users' guide:
[Microcontrollers](microcontrollers.md)), as has `esp32c3.toml`. `simf-netlist` knows
the models (`crates/simf-netlist/src/mcu.rs`: `atmega328p` and `esp32c3`; the C3's
differences are in [The ESP32-C3 in a netlist](#the-esp32-c3-in-a-netlist)).

- **Expansion.** The model's pins are the ATmega328P's I/O pins by port name (`pc6` …
  `pc5`, in `PINOUT`'s order) and `vcc`, `avcc` and `gnd`; each connects to the node
  `connect` gives it or to the component's node of its name. Its parameters are
  `firmware` (text, required), `board` (text, `arduino:avr:uno` if not given), `clock`
  (a number) and `lfuse`, `hfuse`, `efuse` (text, `0x` hex or decimal, 0 to 255); those
  not given are `Config::uno()`'s, and a test checks that the shipped file's defaults
  are the same. An unknown model, pin or
  parameter, a pin left unconnected, or a text where a number goes (or the other way)
  is an error in the component file: at the `[[mcu]]` table for a pin, at its line for
  a parameter. A fuse that is not a byte is an error where its text was written. The
  chip is then made once (`Atmega328p::new`), so that its fuses and clock are checked
  when the netlist is read. An error there is reported where the byte it comes from was
  written, the first of the three that is wrong with the other two at the Uno's values
  (an `X` line, or a default in a component file), or else at the instance, and names
  the three bytes and the clock.
- **The firmware** is read when the netlist is read, from the folder of the file that
  wrote its name (the library folders are not searched): a `.hex` (any case), parsed
  by `Program::from_hex`, whose error is reported in the `.hex` file at its line; or
  source code (a folder, `.ino`, `.cpp`, `.c`), compiled for `board` (see [Compiling
  the firmware](#compiling-the-firmware)), whose errors are reported at the line that
  names it. A folder without its `.ino` is an error before arduino-cli is looked for.
  Any other file is not firmware. The netlist as read (`Source`, which every run of a
  `.step` evaluates again from) holds the programs (`Firmwares`): each `.hex` read
  once, each source compiled once per board, and arduino-cli looked for once, when a
  source first needs it, so a `.step` compiles once. A compiled program is then
  checked against the chip: the board's `build.mcu` must be `atmega328p` (else an
  error at `board`), and its F_CPU the CPU's clock after a reset, `clock` divided by 8
  with CKDIV8 programmed (`Config::cpu_clock`; else an error at the instance), since
  the program's delays assume it. The first compile of each adds a note to the netlist
  (`Netlist::notes`: the board, its MCU and F_CPU, the versions of arduino-cli, the
  core and the compiler, the program's size), which `simf run` and `simf build` print.
  The element (`McuSpec::Atmega328p`) holds the program behind an `Arc` (`Firmware`,
  whose `Debug` shows only its path, and whose `build` says how it was compiled), the
  `Config`, and its nodes.
- **The build** (`Netlist::build_with`) adds the microcontrollers after the analog
  elements and rules and before the digital parts: each is an `Atmega328p` with its
  `wiring`, in an `McuSystem` whose driver devices go into the circuit. Its nodes then
  exist, so a net it shares with a digital part is an analog node, and the digital
  engine bridges it as it does any analog net. `RunSettings::mcu_lockstep` runs them
  without speculation, which the netlist tests compare with running ahead
  (`crates/simf-netlist/tests/mcu.rs`: the pins' crossings and the nodes' values are
  the same; the solver's time points are not, since in step it stops where the
  processor's next step is).
- **Test programs** are our own assembly, `crates/simf-netlist/tests/avr/*.S`, whose
  `.hex` files are committed, assembled with avr-gcc's binutils (`avr-as`, `avr-ld`,
  `avr-objcopy`).

### Compiling the firmware

`simf_mcu::arduino` compiles source code with arduino-cli, which the user installs with
the core of the board (SimF ships no compiler); nothing in it is AVR's. Rust firmware,
the ESP32-C3's, is built with cargo instead (see
[Building Rust firmware](#building-rust-firmware)).

- **Finding arduino-cli** (`Lookup`): the path given (`--arduino-cli`), then the
  variable `SIMF_ARDUINO_CLI`, then the folders of `PATH`, then the copy inside the
  Arduino IDE 2 (`resources/app/lib/backend/resources` of its folder, per user and for
  all users on Windows, in `/Applications` on macOS). A path given that does not exist
  is an error, without looking further (on Windows, a path given without `.exe` finds
  the `.exe`). The IDE's copy reads the IDE's settings
  (`~/.arduinoIDE/arduino-cli.yaml`, `--config-file`) when they exist, so it finds the
  IDE's sketchbook and libraries. Then SimF's own copy, which the window
  downloads (below). Finding nothing is an error that says how to install it.
- **Setting up** (`arduino/setup.rs`; the window's `app/setup_pane.rs` and `arduino_cli.rs`):
  `missing` reads from an error's text whether arduino-cli or a platform is missing. On Windows the
  window then gets one fixed version of arduino-cli from Arduino's server, checks its size and
  SHA-256, which are in SimF's source, and unpacks the program and its licence into
  `%LOCALAPPDATA%\SimF\arduino-cli` (a portable SimF: `SimF-data\arduino-cli`). `Platforms` runs
  `arduino-cli core update-index`, `core list` and `core install --skip-post-install <platform>`:
  what is skipped installs the boards' USB drivers, which SimF does not need and Windows would ask
  an administrator for. These go one at a time with the compiles.
- **What it compiles** (`prepare`): a sketch folder (`blink/blink.ino` and its tabs),
  given as the folder or as its main `.ino`; any other file, a `.ino` whose folder has
  another name, a `.cpp` or a `.c`, in a sketch folder that SimF writes in its cache:
  a copy of the file (named so that arduino-cli takes it: letters, digits, `_`, `-`,
  `.`), beside an empty `.ino` for a `.cpp` or `.c`. A copy is rewritten only when the
  file changes, so that arduino-cli's incremental build holds. The file's folder is put
  on the include path (`--build-property compiler.c.extra_flags="-I<folder>"`, and
  `compiler.cpp`'s), so its headers are found, and the compiler's messages name the
  file, not its copy. A `.cpp` with its own `main()` needs nothing more: the core's
  `main` is in its library (`core.a`), which the linker does not take it from.
- **The cache** is `SIMF_CACHE_DIR`, else `cache` in a portable SimF's folder (`simf-mcu`'s `host.rs`),
  else `%LOCALAPPDATA%\SimF\cache`,
  `~/Library/Caches/SimF` or `$XDG_CACHE_HOME/simf` (`~/.cache/simf`). Each source has
  a folder there per board, named after it and an FNV-1a hash of its absolute path and
  the board, with its build folder (`--build-path`) and, for a lone file, its sketch.
- **The command**: `arduino-cli compile --fqbn <board> --build-path <folder> --format
  json [--config-file …] [--build-property …] <sketch>`, and `arduino-cli version
  --format json` once. Its JSON output gives `success`, the build properties
  (`build.mcu`, `build.f_cpu`, `build.project_name`, `name`, `compiler.path` and the
  `runtime.tools.*.path` that give the compiler's version), the platform's id and
  version, the program's size, and the compiler's `diagnostics`, each with its file,
  line, column and context, which SimF prints as the compiler does (`file:line:col:
  error: message`); a file is recognized as a copy or as one of the sketch folder's as
  written, else as the file system resolves both paths (another spelling of the same
  file, `..` or resolved links), and the cache folder is made absolute first. Without
  diagnostics it prints what the compiler wrote, else arduino-cli's error (a platform
  not installed is an error of its own, known by the command in arduino-cli's hint, which is the
  same in every language), and when that says only
  "exit status 1", how to see the step that failed. The `.hex` is `<build
  folder>/<project>.hex`, without the boot loader.
- **One compile or library command at a time** in a process: arduino-cli 1.5.1 on
  Windows fails now and then when several compile at once (at its prototype step, ctags, with "exit status 1"
  and no message, whatever their folders). SimF compiles a netlist's programs one after
  the other anyway; the lock is for callers on several threads: the window's Libraries
  tab, whose commands also change what a compile reads, and tests.
- **Libraries** (`arduino/libraries.rs`): `arduino-cli lib search`, `list`, `deps`,
  `install`, `uninstall` and `update-index`, with `--format json` and the same settings
  file as a compile. A refusal comes as JSON on stderr (`{"error": …}`), and its words are
  shown. The date of the index is that of `library_index.json` in arduino-cli's data
  folder. The libraries a build used are in the compile's own output.
- **Tests**: those without arduino-cli read its outputs recorded by `cargo xtask
  regen-arduino` (`crates/simf-mcu/tests/arduino`, from our sketches, in the Docker
  image of `tools/arduino`: arduino-cli 1.5.1 and `arduino:avr` 1.8.8), with only the
  build properties SimF reads kept (and the board's FQBN, the build folder and the
  core's version, to read the record by), and stand in for arduino-cli with a `Runner`
  that gives them. The answers to library commands there (`lib-*.json`,
  `compile-with-library.json`) are of arduino-cli 1.5.1 with a scratch sketchbook on
  Windows, cut short by hand, their paths replaced. The tests named `arduino` compile with arduino-cli itself, and say they
  were skipped without it; `cargo xtask test-arduino` runs them in that image, where
  they must not be skipped.

### Building Rust firmware

`simf_mcu::cargo` builds a Rust project's firmware with the user's cargo (Phase 10c1b,
for the ESP32-C3's esp-hal programs; in netlists and `simf build` since 10d2). It
uses the same `Runner` seam as arduino-cli, with `run_in`, which runs a
program in a folder without some variables.

- **Finding cargo** (`find`): the path given (`--cargo`), then `SIMF_CARGO`, then the
  folders of `PATH`, then `bin` in cargo's home (`CARGO_HOME`, else `~/.cargo`). A path
  given that does not exist is an error, as is finding nothing. `CARGO` is not read:
  a cargo running SimF sets it to its own toolchain's cargo, which would not read the
  project's `rust-toolchain.toml`.
- **The command**: `cargo build --release --message-format=json-render-diagnostics` in
  the project's folder (rustup chooses the toolchain by the folder), without the
  variables by which a cargo running SimF would choose the toolchain, compiler, flags,
  target or target folder (`UNSET`: `cargo +1.88 test` sets `RUSTUP_TOOLCHAIN`, for
  one). The programs are the `bin` targets of cargo's `compiler-artifact` messages,
  with their ELF files. A failed build gives cargo's rendered errors as they are; one
  whose stderr says "the `<target>` target may not be installed" is
  `BuildError::MissingTarget`, whose message gives the `rustup target add` command.
- **Tests** (`crates/simf-mcu/tests/cargo.rs`): finding, each error, the artifact
  messages through a fake runner, and one real build of `tests/firmware/esp32c3/`,
  skipped with a message when its target is not installed.

### The RISC-V core

`simf-riscv` is a RISC-V core with no chip in it (Phase 10a). The ESP32-C3 (Phase 10)
gives it memory, its own CSRs and its interrupt controller through the `Bus` trait, and
chooses the core's variable parts with a `Config`.

- **Instructions**: RV32I, M, C, Zicsr and Zifencei from the RISC-V Unprivileged ISA,
  and `mret` and `wfi` from the Privileged Architecture. A 16-bit instruction expands
  to the operation of its 32-bit form; its HINTs run as the instruction they are
  encoded as, which changes nothing. Anything else is an illegal instruction whose
  mtval holds its bits (16 for a compressed one): the reserved encodings (all zeros,
  `c.addi4spn` with 0, `c.lui` with 0, RV32's shift amounts of 32 and more), and the F,
  D, A and RV64 encodings. FENCE and FENCE.I do nothing; FENCE.I is reported in the
  step's class, so a chip that caches decoded instructions can drop them.
- **Fetch**: 16 bits at a time at even addresses (bit 0 of the program counter is
  dropped, as the ESP32-C3's fetch does: TRM v1.4 §1.4.2, mcause); a 32-bit
  instruction takes a second fetch, which may fault on its own, with mtval the
  address of the half that faulted.
- **Traps**: exceptions and interrupts enter machine mode: mepc the instruction that
  did not complete, mcause, mtval, MPIE from MIE, MIE cleared, MPP the mode it came
  from. mtvec is direct or vectored (interrupt n to base + 4n, exceptions to the
  base), or vectored only with a 256-byte-aligned base as the ESP32-C3's (Register
  1.7). Where the C3's TRM calls mtval "not valid" (a breakpoint, an ecall, an
  interrupt), SimF writes 0. `mret` returns to MPP's mode with MIE from MPIE, sets
  MPIE and leaves MPP at user mode (machine mode when there is no user mode), as the
  Privileged Architecture says. The C3's TRM says MRET "subsequently clears MPIE"
  (§1.5.2); SimF keeps the standard behaviour.
- **Interrupts** are the chip's: the bus presents one, with its cause number, after its
  own enables, priorities and threshold. The core takes it when mstatus.MIE is set, or
  always in user mode, and any pending interrupt ends a WFI, whether or not it is
  taken.
- **Modes**: machine, and user mode when configured: `ecall` from either, user mode
  cannot reach machine CSRs or run `mret`, and mstatus.TW makes its `wfi` illegal.
- **CSRs**: the ESP32-C3's set (TRM v1.4 §1.4): mvendorid, marchid, mimpid, mhartid,
  mstatus (MIE, MPIE, MPP and TW only, MPP's high bit following its low bit so that it
  holds user or machine), misa (I, M, C and U; writes ignored), mtvec, mscratch, mepc
  (bit 0 zero), mcause (bit 31 and a 5-bit code), mtval, and the PMP's. There are no
  mie, mip, counters or supervisor CSRs: the C3 has none, and reaching one is an
  illegal instruction. A chip adds its own CSRs through the bus, which may refuse a
  write; writing a CSR whose address marks it read-only is refused by the core, and
  CSRRS and CSRRC with x0 do not write, so they may read one.
- **The standard machine state** (`MachineCsrs::Standard`, Phase 10b): what the
  Privileged Architecture requires of a machine-mode hart and the C3 lacks. mie and mip
  (every bit reads zero: no standard interrupt is wired); mcycle and minstret with their
  high halves, counting each step's cycles and each retired instruction (a trap counts
  its cycles, not an instruction; a write to a counter is what the next instruction
  sees, the writing one is not counted); mcountinhibit (CY and IR); the performance
  counters 3–31 and their events, read-only zero; mcounteren (with user mode, read-only
  zero: there are no unprivileged counters); and, with user mode, `mstatus.MPRV`, which
  makes machine-mode loads and stores be checked as the mode in MPP, cleared by an
  `mret` to user mode. As mie reads zero, a core so configured takes none of the bus's
  interrupts, and they do not end a WFI. The C3's configuration leaves them out (`MachineCsrs::Esp32c3`, the default).
- **PMP**: up to 16 entries (the C3 has 16) of 4-byte granularity, with TOR, NA4 and
  NAPOT regions and the lock bit (a locked entry ignores writes until reset, and a
  locked TOR entry locks the address below it too). The lowest-numbered entry that
  matches any byte of an access decides it, and it must match every byte (each part of
  a split misaligned access is an access of its own: see below); an empty TOR region
  matches nothing. Machine mode is checked only against locked entries; user
  mode with no match is denied when the core has PMP entries (with none, it is allowed
  everything). A configuration written with the reserved R=0, W=1 is stored with R, W
  and X cleared (the three are one WARL field, and this is a legal value; the C3's TRM is
  silent).
  The C3's TRM says its PMP has no priority and grants an access that "matches at
  least one of enabled PMP entries" (§1.8), and calls overlapping regions "not
  supported": the two agree whenever regions do not overlap.
- **Misaligned loads and stores** raise address-misaligned exceptions, or, configured
  so (`Misaligned::Split`), are made byte by byte, each byte checked by the PMP on its
  own, which with 4-byte PMP granules is the same as checking each word-sized part
  (Phase 10c1, open item O7 closed). The Privileged Architecture (§3.7.1) lets a
  misaligned access be split and checked part by part, and the C3's errata
  CPU-863 describes two transactions, each checked. A byte the PMP or the bus refuses is
  an access fault with that byte's address in mtval, and the bytes of a store before it
  stay written. The C3 does them in hardware: CPU-863 says a misaligned load across a
  word "is split internally into two transactions", and its TRM's list of exception
  causes has neither 4 nor 6. Its configuration uses `Misaligned::Split`. A misaligned access to a device reaches it as single bytes, where the
  chip makes two word transactions (which matters for peripheral registers).
- **Triggers** (`Config::triggers`; the C3 has 8, TRM v1.4 §1.7, read with the RISC-V
  Debug Specification 0.13.2 where the TRM is unclear): tselect (a larger index is
  clipped to the largest, as the TRM says), tdata1 as an mcontrol (type 2; match 0, the
  exact byte address, or 1, a NAPOT region of 2^(t+1) bytes where t is the number of
  trailing ones of tdata2, at most 2^31 (maskmax reads 31, Table 1.7-1); m, u, execute, store, load and hit; action 0 only), tdata2,
  and tcontrol (MTE, MPTE). A trigger fires before the instruction or access it matches
  as a breakpoint exception (cause 3), mepc the instruction and mtval 0 (the TRM: "not
  valid"), and sets hit; an execute trigger looks at each 16-bit half of an instruction,
  and a load or store trigger at every byte of the access, before any other check of
  it. In machine mode a trigger fires only while tcontrol.MTE is set (the TRM: "disabled
  globally" otherwise); in user mode its u bit is enough. A trap moves MTE to MPTE and
  clears MTE; MRET moves MPTE back to MTE and leaves MPTE, as the Debug Specification
  says (the TRM's "so this becomes 0" can be read either way: open item O8).
- **Cycles**: each step reports its cycles from a `Timing` table: one per instruction,
  plus penalties for taken branches, jumps, an instruction that reads the register the
  instruction before it loaded, multiplications and divisions; a trap takes its own
  cycles in place of the instruction's (1 by default). The C3's TRM gives no
  instruction timing (only a 4-stage in-order pipeline, §1.1), so every penalty is 0 by
  default. What firmware measures time with on the C3
  (SYSTIMER, the timers) counts its own clock, not instructions. A step also reports
  the instruction's class (load, store, branch, taken, jump, compressed), which the
  C3's performance counters count.
- **Programs**: `Elf` reads 32-bit little-endian RISC-V executables: the entry point,
  the loadable segments (where the program sees them and where they are stored) and
  the symbol table, whose absolute symbols are how a linker script names fixed
  addresses such as the C3's ROM functions. It refuses a 64-bit, big-endian, non-RISC-V
  or unlinked file, one built for floating point or RV32E, segments with more bytes in
  the file than in memory, segments that overlap or run past the address space, and
  tables that lie outside the file or are malformed, each with the reason; read from a
  file, the error names it.
- **Snapshots**: a copy of a `Hart` is a snapshot (its registers, CSRs, PMP and
  triggers, under 500 bytes); memory is the chip's.

### The ESP32-C3

`simf-esp32c3` is the ESP32-C3 (Phases 10c1 and 10c2): the `simf-riscv` core configured
as the C3's (`core_config`), the chip's memory map, the ROM functions programs call, the
chip's own CSRs, the peripherals esp-hal's start and printing need, the interrupts, the
timers, the watchdogs and the resets. esp-hal 1.2's programs
boot on it and print. It is an `Mcu`, as
the ATmega328P is; its pins are modeled (Phase 10d1), with their electrical values,
EN, the supply and the brown-out detector, and it is placed in netlists (10d2).

- **Memory** (TRM v1.4 §3.3, Tables 3.3-1 to 3.3-3): SRAM1's 384 KB at `0x3FC8_0000`
  on the data bus and `0x4038_0000` on the instruction bus (the same memory, "in the
  same order"); RTC FAST memory's 8 KB at `0x5000_0000` on both; the program's flash
  image, read through DROM (`0x3C00_0000`, data) and IROM (`0x4200_0000`, code) at the
  addresses the ELF gives it (the MMU's tables, which the TRM does not describe, are not
  modelled); and the peripherals at `0x6000_0000`–`0x600D_0FFF`. SRAM0 is the
  instruction cache, which the CPU cannot use. Code runs from SRAM1's instruction bus,
  RTC memory and IROM. The instruction bus takes data only "in 4-byte aligned manner"
  (§3.3.1): a store, or a load from the flash image, narrower or misaligned through it
  stops the run with an error, as the TRM does not say what the chip then does. A
  narrower load from SRAM1 through it is read, with no warning: esp-hal
  reads its interrupt tables in `.rwtext` a byte at a time, and its hardware tests run
  that on the chip. Reading the ROM's data stops
  the run too (SimF has none of the ROM). Any other address is an access fault.
  Memory is held in 4 KB pages shared between copies, so a copy of the chip is a cheap
  snapshot.
- **Loading**: `Firmware` reads an ELF: each segment's bytes go to SRAM1, RTC memory or
  the flash image; a segment in SRAM0, outside the memories or past a memory's end is
  refused, as is an entry point outside the memory code runs from. The ELF's absolute
  symbols at ROM addresses (esp-hal's linker scripts give about 1500) name the ROM's
  functions; the app descriptor (magic `0xABCD5432`) is the first word of the lowest
  DROM segment.
- **Starting**: `Boot::Bootloader` starts as ESP-IDF's second-stage bootloader leaves
  the chip for a program: at the entry, with the 16 PMP entries ESP-IDF v5.5.1 sets and
  locks (`cpu_region_protect.c`): TOR regions giving the debug region RWX, DROM R, DRAM
  RW, the ROM RX, IRAM RWX, IROM RX, RTC memory RWX and the peripherals RW, nothing
  elsewhere. The rest is as the ROM and ESP-IDF's bootloader leave it: mstatus.MIE set,
  the ROM's print flags `g_usb_print` and `g_uart_print` (`0x3FCD_FFD0`, `0x3FCD_FFD1`)
  set, the performance counter counting cycles and wrapping (the ROM's reset code writes
  mpcer and mpcmr 1; esp-hal's `Rng` waits by it), its count at 0, since
  SimF does not run the ROM, the CPU at 80 MHz from the PLL (SYSTEM_SYSCLK_CONF `0x000A_8401`), and
  RTC_CNTL_STORE5, where esp-hal reads the APB clock, `0x4C4B_4C4B`. The watchdogs are
  as ESP-IDF's bootloader code leaves them (`bootloader_config_wdt`,
  `bootloader_super_wdt_auto_feed`): FLASHBOOT_MOD_EN cleared in the RTC watchdog and
  TIMG0's, both locked again, the
  super watchdog feeding itself. Its default configuration also arms the RTC watchdog
  (Phase 10c2, Q1): WDTCONFIG0 `0xC007_EA00` (enabled, stage 0
  a system reset, the others off) and stage 0's hold of 9 s of RC_SLOW (1 224 000
  cycles, `612_000` shifted by eFuse's WDT_DELAY_SEL + 1), locked; a program that
  neither feeds nor disables it is reset after 9.000 s, cause `0x10`.
  SYSTEM_CPU_PER_CONF keeps its reset value. It needs the app descriptor, which the bootloader
  checks. `Boot::Bare`
  starts from reset with the program in memory, the CPU at 20 MHz ("the CPU clock is
  sourced from XTAL_CLK with a divider of 2", §6.2.4.1) and no PMP entry.
- **Time**: ticks of 480 MHz, a period of the PLL, so that 160, 80, 40 and 20 MHz are
  whole numbers of ticks (3, 6, 12, 24). Each step advances time by its cycles at the
  CPU's clock; a wait in WFI runs to the time asked for, rounded up to a cycle, or
  until an interrupt the timers raise becomes due, or a reset. The scheduler's step
  (`Mcu::cycle`) is a cycle at 160 MHz.
- **ROM functions** (Phase 10, Q1): SimF ships nothing of Espressif's ROM. At the
  address of one of the functions SimF has (`memset`, `memcpy`, `memmove`, `memcmp`,
  `__divdi3`, `__moddi3`, `__muldi3`, `__udivdi3`, `__umoddi3`, `ets_delay_us`,
  `ets_get_cpu_frequency`, `ets_update_cpu_frequency`, and for esp-hal's start and
  esp-println `rtc_get_reset_reason` (the last reset's cause, TRM Table 6.1-1: 1,
  power-on, at first), `software_reset` and `software_reset_cpu` (a software system or
  CPU reset, through RTC_CNTL's OPTIONS0),
  `uart_tx_one_char` (a byte to UART0's FIFO), `uart_tx_flush`,
  `ets_get_printf_channel` (0), `rom_i2c_readReg` and `rom_i2c_writeReg` (the analog
  blocks' internal I2C registers, stored by block, host and register, read back as
  written, 0 at first, and with no effect: the TRM does not document them), at the
  addresses of esp-rom-sys
  0.1.5's linker scripts, which a test compares) the chip runs it in Rust in one step
  and returns to `ra`. Its loads and stores are checked by the PMP in the caller's
  mode; a fault stops the run naming the function and the address. They reach SRAM1
  and the flash image through the instruction bus too (an assumption: the ROM's code
  would use word accesses there). As no ROM code runs, the triggers do not see a ROM
  function's accesses (a stack-guard watchpoint misses an overflow by `memset`), and
  the PMP's execute permission for the ROM is not checked. A jump to any other
  ROM address stops the run naming the function the ELF's symbols give it. The times
  are assumptions (the TRM gives no timing): 8 cycles for the call, plus 2 a word
  copied or compared, 1 a word set, 12 for `__muldi3` and 72 for a division.
  `ets_delay_us(n)` takes n times the rate `ets_update_cpu_frequency` last set (80
  after the bootloader, 20 from reset) CPU cycles, as the ROM's loop counts them: n µs
  while the rate is the CPU's clock, and at least one cycle. A 64-bit division by zero or that overflows gives RV32M's results extended
  to 64 bits (C leaves them undefined). `memcpy` reads all of its source before it
  writes, so an overlap copies as `memmove` does.
- **The chip's CSRs** (TRM v1.4 §1.4, Registers 1.12–1.17), added through the bus.
  The performance counter: mpcer (0x7E0) selects events, mpcmr (0x7E1) enables it
  (COUNT_EN) and chooses whether it halts or wraps at its maximum (COUNT_SAT), mpccr
  (0x7E2) is the count; mpcmr resets to 3, the others to 0. User mode reaches the same
  three at 0x800–0x802, which the TRM does not list; the ROM and esp-hal use them. It
  adds at most 1 a cycle, however many of the selected events happen in it: CYCLE (not while waiting in WFI)
  and IDLE (only then) count every cycle; INST, LOAD, STORE, JMP_UNCOND, BRANCH,
  BRANCH_TAKEN and INST_COMP count an instruction once; a trap counts only as cycles.
  The hazard events never count: the C3's timing has no hazard penalties. A ROM
  function counts as one instruction with its cycles. The instruction that writes one of
  the three does not count, so the next one sees what it wrote (the TRM is silent). The
  CPU GPIO registers: cpu_gpio_oen (0x803) and cpu_gpio_out (0x805) keep their 8 bits,
  cpu_gpio_in (0x804) reads the GPIO matrix's input signals 28–35 (10d1), and writing
  it is an illegal
  instruction, as the TRM's note on read-only CSRs says.
- **Peripherals** (`src/peripherals/`, Phase 10c1b): what esp-hal's `init` and
  esp-println need, each register's reset value and fields from TRM v1.4. A load reads
  a register without side effects except RNG_DATA's; a store merges its bytes into the
  word and the peripheral acts on the result. `Options` gives what a board would:
  whether a USB host is connected (`usb`, true by default), the MAC address in eFuse,
  the random generator's seed.
  - **UART0 and UART1** (`uart.rs`, `0x6000_0000` and `0x6001_0000`, ch. 26, 10e1):
    the 128-byte FIFOs, the transmitter and the receiver as event-driven state
    machines on the chip's ticks. A bit is CLKDIV + FRAG/16 cycles of SCLK, SCLK the
    source (APB, RC_FAST, XTAL) divided by SCLK_DIV_NUM + 1 + A/B; both fractions are
    spread evenly over the frame (half-bit h starts at ⌊h·D/32⌋ SCLK cycles, D =
    16·CLKDIV + FRAG), and each frame keeps the settings it started with. A byte
    written to an idle transmitter starts its frame at the store's tick; frames follow
    back to back; after the last come TX_DONE, the break (TXD_BRK) and the TX_IDLE_NUM
    gap. The receiver follows its input line (the `Line` trait: the GPIO matrix's
    IN_SEL, or GPIO20 through the IO MUX for UART0): a falling edge starts a frame,
    each bit is read at its middle, and the stop bit's sample stores the byte or
    raises the errors; the timeout comes RX_TOUT_THRHD bits after the stop bit. Each
    byte sent is an event at its start bit and goes to `take_serial(Serial::Uart0|1)`;
    each byte received is an event at its stop bit's sample. STATUS, FSM_STATUS and
    the FIFO counts are computed. `Timers::advance` stops at each UART event that
    changes a pad; the chip pushes the change at that tick (`Esp32c3::advance`), or at
    the end of an instruction that also wrote a pin register. `uart_tx_one_char` waits
    for room in the FIFO, `uart_tx_flush` until all is sent. The `Bootloader` start
    leaves UART0 at 115 200 baud from the 80 MHz APB, as ESP-IDF's bootloader does.
  - **USB-Serial-JTAG** (`0x6004_3000`, ch. 30): EP1's 64-byte buffer is sent when
    WR_DONE is written or at its 64th byte, when a host is connected: each byte an
    event ("USB Serial/JTAG sent …") and in `take_serial(Serial::UsbSerialJtag)`; the
    buffer is free again at once (the host reads at once). INT_RAW's SOF bit is set
    while connected and sets again a USB frame (1 ms, USB 2.0 full speed: the TRM
    gives no rate) after INT_CLR clears it; esp-println picks this port when it sees
    SOF, and UART0 otherwise. What the host sends (`Mcu::send_bytes`) waits in the host
    with the tick it was typed at; at the first frame after that and after the chip read
    the last packet whole, up to 64 bytes move to the chip's buffer, each an event, with
    SERIAL_OUT_EP_DATA_AVAIL and SERIAL_OUT_RECV_PKT_INT_RAW set (the frame is SimF's
    choice: the TRM gives no time). INT_ST drives source 26. A packet is a timed event of
    `Timers`; a frame is one only while SOF's interrupt is enabled and not yet raised.
  - **Clocks** (SYSTEM, ch. 6): SYSCLK_CONF and CPU_PER_CONF choose the CPU's clock
    (Table 6.2-2): XTAL / (PRE_DIV + 1), the PLL's 480 MHz / 6 or / 3, RC_FAST /
    (PRE_DIV + 1). A write takes effect after the instruction. RC_FAST's 17.5 MHz is not
    a whole number of ticks: the nearest is used, with a warning; a reserved choice
    keeps the clock and warns.
  - **SYSTIMER** (ch. 10): two 52-bit counters at 16 MHz, counting XTAL / 3 then / 2 in
    turn (the TRM does not say which comes first: 3); UNIT_OP's UPDATE latches the
    value and sets VALUE_VALID at once (UPDATE is bit 30 and VALID bit 29, as the
    esp32c3 PAC's SVD gives them: the TRM's register figure reads either way); LOAD
    sets a counter; CONF's work-enable bits stop and start them; a core or system reset
    starts them from 0. The three alarms (§10.4.2–10.4.4), sources 37–39: target mode
    fires when the count reaches the target, or at once if the target is behind it by
    less than 2⁵¹ − 1; period mode fires every period from its start (COMPx_LOAD,
    TARGETx_WORK_EN set, or a change of mode or unit; a period of 0 never fires). Each
    sets its raw bit, held until INT_CLR.
  - **TIMG0/1**: the RTC calibration unit (§11.2.5, RTCCALICFG): one-shot and periodic
    measurements of RC_SLOW (136 kHz) or RC_FAST / 256 against XTAL, from the slow
    clock's first edge after the start (an assumption) to the edge the cycles asked for
    later, counting XTAL's edges between the two: 16 cycles of RC_SLOW, 4705.88 of XTAL,
    give 4706 from 15 starting edges of 17 and 4705 from the other two, so an
    esp-hal program's start takes up to a few RC_SLOW cycles (7.35 µs) more or less by
    when the chip is released; with the timeout; a 32 kHz crystal is never
    present, so a measurement of it only times out. **T0** (§11.2), sources 32 and
    34: 54 bits up or down at XTAL or APB / DIVIDER (0 as 65536, 1 as 2), latched by
    T0UPDATE, reloaded by T0LOAD; the alarm fires when the count reaches it or at once
    if it is already passed (Tables 11.2-1/2), only while EN is set, then clears
    ALARM_EN and, with AUTORELOAD, reloads. **The MWDT** (below).
  - **RTC_CNTL**: OPTIONS0's software resets (SW_SYS_RST, cause `0x03`, a core reset;
    SW_PROCPU_RST, `0x0C`, a CPU reset), RESET_STATE (the last reset's cause), the RTC
    interrupts (bit 3 is the RTC watchdog's, source 27), the STORE registers, the RTC
    watchdog's and the super watchdog's registers, each with its write key (the super
    watchdog's key guarding SWD_CONF is an assumption: the TRM speaks only of
    feeding).
  - **Watchdogs** (ch. 12): four stages each, counted in the watchdog's clock after
    its prescaler; a stage ends when its count reaches its hold and takes its action
    (an off stage too ends, with no effect); after stage 3 comes stage 0; a feed, or
    EN set, starts stage 0 from 0. Every register, the feed too, takes a write only
    with the key `0x50D8_3AA1`. **TIMG0/1's MWDT**: APB or XTAL (gated by REGCLK's
    WDT_CLK_IS_ACTIVE) / PRESCALE (0 as 65536); EN at once, the rest when a write sets
    CONF_UPDATE_EN; actions 1 interrupt (sources 33, 35), 2 CPU reset (`0x0B`,
    `0x11`), 3 core reset (`0x07`, `0x08`). **The RWDT**: RC_SLOW at its nominal
    136 kHz; writes take effect at once; stage 0's hold shifted by WDT_DELAY_SEL + 1;
    actions 1 interrupt (source 27), 2 CPU reset (`0x0D`), 3 core reset (`0x09`), 4
    system reset (`0x10`); its feed is bit 31. **The super watchdog** is not run (the
    TRM gives no exact timeout): a program that clears its auto feed without disabling
    it is warned. Assumptions where the TRM is silent: a hold of 0 counts as 1, a hold
    set at or below the count made is not reached until a feed, the prescaler keeps
    its count across stages and feeds; the reset signal's length is not modeled.
  - **eFuse** (ch. 4): the read registers, read only: blank except the MAC (`Options`)
    and the wafer version, v0.4. They are at `0x6000_8800`, in RTC_CNTL's page, where
    ESP-IDF's header (`reg_base.h`) and esp-hal have them; the TRM's Table 3.3-3 says
    `0x6001_A000`, where SimF models nothing.
  - **The interrupt matrix** (ch. 8): each of the 62 sources is routed by its map
    register to one of CPU interrupts 1–31 (0 disconnects it), several sharing one by
    OR; INTR_STATUS shows the sources' levels. SimF drives the Wi-Fi driver's
    (0, Phase 16b), RTC_CNTL (27), the timer
    groups (32–35), SYSTIMER (37–39) and SYSTEM's FROM_CPU_INTR0–3 (50–53, held by the
    program). **The CPU's interrupt controller** (§1.5): enable, level or edge (an edge
    latched until CLEAR), priority 1–15 and the threshold; the core takes the
    deliverable interrupt of highest priority, then lowest number, 4 CPU cycles after it
    became deliverable (Q3; §1.5.3.1's "up to 5 instructions"), through mtvec's vector.
    **SYSCON's RNG_DATA**: a seeded, deterministic sequence
    (splitmix64), part of a snapshot. **ASSIST_DEBUG**'s DEBUG_MODE reads 0 (no
    debugger).
  - **Every other register** is stored and reads back what was written, with one
    warning per register naming its module ("the program read Low-Power Management
    (RTC_CNTL) at 0x60008034, which SimF does not model (it reads what was last
    written, 0 at first)"). esp-hal's `init` leaves about 40 of these (power and clock
    gating, the flash's SPI, cache): they change nothing a program can see in SimF.
- **Resets** (§6.1, Phase 10c2 Q2): a watchdog's action or the program's software
  reset restarts the chip at its level. A **CPU reset** keeps the peripherals as they
  are; a **core reset** rebuilds every digital peripheral but RTC_CNTL (its watchdog
  and stores go on); a **system reset** rebuilds RTC_CNTL too. At every level the RAM
  keeps what it held, the core starts at the entry, the program's segments are loaded
  again and, after `Boot::Bootloader`, the state the ROM and the bootloader leave is
  applied again (the RWDT armed for 9 s again), taking no time. The cause goes
  into RESET_STATE and `rtc_get_reset_reason`, and each reset is an event ("reset: MWDT0
  CPU reset (cause 0x0b)"). Of watchdog resets on one tick, the strongest is carried
  out. A reset, as an interrupt, is taken between instructions; a ROM function is one
  step, but its wait ends at a reset inside it (`wait_to_a_reset`, below). Running ahead
  (`next_wake`) stops at a reset, so a chip run ahead gives what a chip run in step
  gives, but for one case: in lockstep (`Speculation::Off`, which only tests use) the
  whole step of a ROM function runs before the solver gets there, so a change of EN or
  VDD inside it is read at its end, and a pulse shorter than the step is not seen.
- **An interrupt before the program's trap vector** (10c2 review R1, the user's
  answer (b)): after `Boot::Bootloader`, an interrupt the core takes while mtvec still
  holds its reset value (base 0, MODE 1) stops the run with
  `Esp32c3Error::InterruptWithoutVector`, naming the CPU interrupt, the instruction it
  came at and its sources (those routed to it that are high, else all routed to it).
  On a board the ROM's and the bootloader's trap vector would take it until the
  program sets its own; SimF runs neither, and the core would go to address 4·n, fault
  there and then at address 0 again and again. It comes after a CPU reset, which keeps the
  interrupt matrix and SYSTEM's FROM_CPU registers: the restart sets mstatus.MIE as
  the bootloader leaves it, and a source enabled before the reset interrupts before
  the program's first instruction. The rule holds at the first start too (a program
  that enables a source before it sets mtvec), for the same reason. `Boot::Bare` has
  no ROM to stand in for: there mstatus.MIE is 0 after every reset, and an interrupt
  with mtvec at its reset value goes to address 4·n, as the core's reset state says.
- **Pins** (`peripherals/gpio.rs`, `io_mux.rs`, Phase 10d1; TRM v1.4 chapter 5): the
  GPIO registers, the IO MUX and the GPIO matrix. Each pad resets as Table 5.12-1 says,
  whose per-pin values contradict the IO MUX registers' uniform reset value 0x0B00
  (the table wins); a core or system reset rebuilds them, a CPU reset keeps them.
  - *What a pad drives* (`Gpio::drive`): with IO MUX function 1 (or a function 0 the
    table names GPIOn), the matrix's FUNCn_OUT_SEL: 128 gives OUT and ENABLE, 28–35
    the CPU's dedicated GPIO CSRs, with both inversions; PAD_DRIVER makes it open
    drain. Function 0 on GPIO21 is U0TXD, idle high. GPIO18/19 are USB pads while
    USB_SERIAL_JTAG_CONF0's USB_PAD_ENABLE is set, and CONF0's pull bits pull them
    either way (Table 5.12-1's note). Other functions
    and peripheral signals drive nothing yet, with a warning naming them. FUN_DRV's
    codes give the strength index by pin: on GPIO2–5, 18 and 19 codes 1 and 2 are
    20 and 10 mA, elsewhere 10 and 20 mA (Table 5.12-1's note).
  - *When*: a store changes a pad at its end (an assumption; the TRM gives no figure),
    and `Mcu::run` stops there. GPIO_IN reads at the load's start; with SYNC1/SYNC2
    set, the level latched a tick before the last one or two APB_CLK edges they name;
    with FILTER_EN, only levels held more than 2 APB_CLK cycles (the TRM does not name
    the clock). A pad reads only with FUN_IE set.
  - *Interrupts*: an edge type sets STATUS when the input GPIO_IN sees changes; a level
    type sets it while its level holds, so W1TC does not clear it then (an assumption:
    the TRM is silent). PCPU_INT (STATUS with INT_ENA's bit 13) drives the matrix's
    source 16. The edges are timer events, so a pin wakes the core from WFI 4 cycles
    after its edge, and `next_step` names that time from the inputs given ahead.
  - *Strapping* (§7.1, Table 7.2-1): the first step after a chip reset (the first of
    all, and each after EN's or a chip-level brown-out's) latches
    GPIO2, GPIO8 and GPIO9 into GPIO_STRAPPING (bits 0, 2 and 3; the register lists
    none for GPIO3, which the boot mode reads too) and keeps them across core and
    system resets. After `Boot::Bootloader`, GPIO9 low selects a download mode (joint
    with GPIO8 high; SPI download with GPIO8 and GPIO3 low and GPIO2 high) or the
    invalid combination, or the one pattern the table does not list (0011): the
    chip then waits, with an event and a warning, since SimF does not model the ROM's
    loaders, until EN or a brown-out resets it (`next_step` is that reset, or `None`
    when none is given ahead). `Boot::Bare`,
    which has no ROM before the program, latches the pins and runs.
  - *Inputs*: the 22 pads, in order. A pad the circuit gives no level reads what it
    drives itself after the reset (`set_reset_levels`): its output, else high with
    only a pull-up on (its own, or GPIO19's USB pull-up), else low; so a chip alone, or a GPIO9 no part pulls down, boots
    the program.
- **Power** (`peripherals/power.rs`, `chip.rs`, Phase 10d2): two more inputs, EN
  (pin 22, `EN`, thresholds 0.75 and 0.25 of the supply, no pull) and VDD
  (`VDD_INPUT`, a level input at 2.7 V); `Mcu::pins` is 23 and `inputs` 24. `Power`
  keeps each as a `Line` of timed changes, pruned at each step's start while running
  and, while held, no later than `checked`, from which EN's reset is looked for at
  the release. The
  chip starts held (`held: Some(Reset::CHIP)`), and while held `step` does nothing:
  it is released at the first tick both are high, where `restart` runs the reset
  (none at tick 0, so a chip powered from the start keeps its loaded state). EN low
  for tRST (24,000 ticks, 50 µs; `Line::low_for`, a low from before every change
  counting from 0) and VDD falling while RTC_CNTL_BROWN_OUT_REG enables a reset
  (`RtcCntl::brown_out_reset`: ENA with ANA_RST_EN, or with RST_ENA alone, a chip
  reset 0x01; RST_ENA with RST_SEL, the system reset 0x0F) hold it again (`hold`): the event,
  the pads at their reset drives. `checked` is the end of the window already looked
  at, so a pulse inside a long step is found; a reset due inside a step acts at its
  end, and the ROM functions' waits (`ets_delay_us`, `uart_tx_flush`, and
  `uart_tx_one_char`'s for room in the FIFO, one step each) end at the first reset inside them (`wait_to_a_reset`), a watchdog's too. A chip reset (`Level::Chip`, above
  System) reloads SRAM and RTC memory from the firmware and latches the straps again.
  `next_step` while held is the release, or the next reset by EN or VDD when the chip
  would latch a download mode there; while it waits in a download mode, the next power event. A
  low VDD with no reset set reads in BROWN_OUT_DET and gives one warning. `Power` is
  among the `Timers`, so that a fall of VDD is an event: with the detector on it sets
  INT_RAW's bit 9 (`Power::detect`), which wakes a core in WFI through source 27.
- **Electrical values** (`electrical.rs`): `pads(vdd)`, `en(vdd)` and
  `wiring(name, &Nodes)` (domain 0 the GPIOs, with VDD's `SUPPLY_RANGE`, domain 1 EN; the inputs `Pin(0..=22)`
  and `Level` on VDD), from the datasheet v2.5 (see the
  [component's sources](microcontrollers.md#the-esp32-c3)). The USB pads'
  pull-up is a strong pull-up (`Drive::Pad::strong_pull_up`, PULLUP_VALUE choosing
  2.2 or 1.1 kΩ) while DP_PULLUP or DM_PULLUP is set, whatever USB_PAD_ENABLE says.
- **LEDC** (`ledc.rs`, `0x6001_9000`, ch. 32, 10e2): each timer is a `Run` (its
  start tick, first count, divider, resolution, clock and overflows so far), whose
  counts come from the start by arithmetic: count k at ⌊k·(256A+B)/256⌋ clock cycles.
  A timer that does not count has no `Run`. A channel plans its next edge (rise at
  HPOINT, fall at HPOINT + the duty, with the dither's extra count) from its timer's
  `Run` at each overflow, so a PWM costs three events a period (the overflow and its
  two edges), not one a count; the overflow is where PARA_UP latches, a fade steps,
  the overflow counter counts and the interrupt is raised. An output change is pushed
  at its tick (`show_at`), as with the UARTs.
- **The RMT** (`rmt.rs`, `0x6001_6000`, ch. 33, 15a): each channel has a `Count` of
  rmt_sclk cycles (a start tick, the count there, the clock), so that every tick comes
  from the start by arithmetic; a new clock or a light sleep goes on from the count.
  A transmitter's events are its code's end, where the next code is read from the RAM,
  and its carrier's edges (`Wave`); a receiver's are its line's next change, the filter
  letting one through (`passes`) and the end of IDLE_THRES (`idle`). `regs` holds what
  the program wrote, `used` what CONF_UPDATE latched. `Clocks` keeps PERIP_RST_EN0/1:
  while the bit of the RMT, SPI2, I2C, the ADCs or the GDMA is 1 its registers take no
  writes (the other bits only read back).
- **The ADCs** (`adc.rs`, `0x6004_0000`, ch. 34, 10e2, ADC2 15e): a one-shot conversion, of
  the ADC selected or of both at once, is one event at its end, 25 SAR clock cycles on. Its input is the pad's voltage there
  (`Inputs`): 0 V or a closure standalone (`Esp32c3::set_analog_source`), or the
  circuit's (`sample_from_circuit`, as netlists do). In a circuit the chip asks for
  the sample: `Mcu::sample_needed` gives the done tick, `run` and `next_step` stop
  there, and the system answers with `set_sample`, the six pads' voltages against
  GND (`wiring`'s `analog` nodes), before the DONE event can fire. `code` finds the
  code by halving, as the inverse of ESP-IDF's calibration polynomial (`millivolts`), and the eFuse
  says that the chip is a calibrated one (`efuse.rs`). The calibration
  switches come from the analog register the ROM's `rom_i2c_writeReg` stored.
- **The I2C controller** (`i2c/mod.rs`, `0x6001_3000`, ch. 28) keeps the registers and the
  FIFOs, and hands its events to the master (`master.rs`) or, with MS_MODE clear, to the
  slave (`slave.rs`, 15d). The slave plans nothing ahead but its own acts (SDA after the
  hold time, SCL let go, a sample, the timeout): its other events are the next changes of
  its two input lines, a START or STOP being SDA's while SCL is high.
- **The I2C master** (`i2c/master.rs`, 10e3): a state machine of
  steps at ticks (`Step`: START, a bit's SDA, SCL's release, the look at SCL, the
  sample, the fall, STOP), each planned from the last in I2C_SCLK cycles. Where it
  must know the bus, it reads its input lines (`Gpio::signal_line`, signals 53 and 54)
  at the step's tick: SCL after a release (still low: `WaitHigh`, whose next event is
  the line's next change or a timeout), SDA at a sample. In a circuit the chip runs
  ahead of the inputs and is sent back to a snapshot when one comes earlier
  (`earliest_input`), as for the UART's receiver. Its outputs are levels, released as
  1; the pads' PAD_DRIVER makes them open drain.
- **SPI2** (`spi2.rs`, `0x6002_4000`, ch. 27, 10e3, by DMA 15c): SPI_USR fixes the
  transfer's shape from the registers then, and each byte is planned when the one before
  ends, as a queue of ticks and actions (CS, a clock edge, a MOSI bit, a MISO sample, the
  next byte, the end), since a DMA's bytes are not known before; `fire` runs those due and reads MISO
  (`signal_line(64)`) at each sample. A store to MISC that changes CS or the idle
  clock plans a refresh at its own tick.
- **GDMA** (`gdma.rs`, `0x6003_F000`, ch. 2, 15c): three channels of two `Side`s, each with a
  small state machine (its descriptor being read, its data, its write-back) and a FIFO of
  32 bytes. One access to the RAM of up to a word happens in an APB cycle, for the side
  the priorities choose, so that is its next event. SPI2 `take`s and `give`s bytes at its
  own ticks. The RAM is the chip's, not the peripherals': `Peripherals::advance` and
  `Timers::fire` are given it, and `next_wake`, which looks ahead on a copy of the timers
  without the RAM, stops at the first access a channel would make.
- **Light sleep** (10e4): STATE0's SLEEP_EN is a `Notice::Sleep` from `rtc.rs`;
  `Timers::start_sleep` rejects it (a source of SLEEP_REJECT_ENA asserted) or stops
  the crystal's and the PLL's clocks: `Systimer::stop_clock`, `Timg::stop` (T0 and the
  watchdog as with REGCLK's clocks off) and `Ledc::stop` hold the counts, and each
  UART's receiver counts its line's rising edges instead (`Uart::sleep`). While
  `Timers::asleep`, `Esp32c3::step` runs nothing and `Peripherals::next_wake` is the
  next event, since no interrupt wakes the core. After each event `Timers::fire`
  looks at the wake-up sources (`asserted`: the alarm's MAIN_TIMER bit,
  `Gpio::wake_pads`, `Uart::wakes`); `wake` starts the clocks again from that tick,
  losing the cycles in between. The RTC timer is `slow_edges(now)` less the cycles
  at the last chip reset (`RtcCntl::power_up`; `keep_timer` carries it across a system
  reset).

- **Wi-Fi and Bluetooth** (Phases 16b and 23): `simf-radio` answers Espressif's driver at its functions
  (see [The radio](#the-radio)); the chip's crate brings the core to them.
  - `driver.rs` puts `c.ebreak` at each of the driver's functions in the program's memory, which ends the
    fast path there; `Esp32c3::step` looks the address up. A program without the driver pays one test a
    step, outside the fast path. An address that also has a name of the program's own (`__esp_…`) is left
    alone. A function SimF does not answer stops the run by name (`Esp32c3Error::DriverFunction`), and so
    does a table of functions of another version (`DriverVersion`).
  - **Calls into the program**: SimF sets the arguments and the return address to an address of its own in
    the ROM's region, and goes on when the core arrives there. Calls under way are told apart by the stack
    pointer, since a task may be switched inside one.
  - **The interrupts** are sources 0 (WIFI_MAC) and Bluetooth's, high while the driver has something to hand
    over.
  - What the radio does depends only on the calls and the inputs up to a time, so that a run in other
    pieces gives the same. A reset turns it off; a frame that has not left by then is lost.
  - **Tests**: `tests/wifi.rs` calls the functions one by one (return values, events and reasons against
    ESP-IDF's guide and header).

### The Xtensa core

`simf-xtensa` is a Xtensa LX6 core as the ESP32 has it: windowed registers, zero-overhead loops, the
MAC16 and boolean options, single-precision floating point, seven interrupt levels and three timers. As
`simf-riscv` does, it decodes an instruction once and keeps it (`DecodeCache`), and asks a `Bus` for
everything outside it. Every instruction takes one cycle.

- **Blocks** (`cache.rs`): the instructions up to the next jump are decoded together. A block is
  good while the bus gives the same `code_version`, a number for what the memories that hold code
  have in them. The chip changes it at a store to code it has given out, at another mapping of the
  flash and at a command that may write the flash.
- **Loops that only wait** (`spin.rs`). If the core comes back to an instruction with every register
  as it was, and every word it wrote has its old value again, and it read neither the cycle
  counter nor a peripheral, it will do the same again. Whole rounds pass at once, up to the core's
  timer or the end of its run.

- **`Fault::Later`**: a load or store that the bus cannot answer yet leaves the core before the instruction,
  so that the chip can bring everything else to that moment and run it again.
- **Checked against the chip.** `tests/chip.rs` runs 114 instructions on 3,000 inputs each, special values
  among them, and compares checksums of the results, with the floating-point flags, with those a real
  ESP32 printed for the same inputs. `tests/decode.rs` compares the decoder with GNU's disassembler on 687
  codes. The instruction-set manual alone would not do: the order in which a NaN is taken from three
  operands, for one, is the chip's own.

### The ESP32

`simf-esp32` is the chip. Its time is counted in ticks of 1/480 MHz, which every clock divides: 2 a CPU
cycle at 240 MHz, 6 an APB cycle.

- **Two cores, one memory.** The core that is behind runs, up to 4 µs past the other's time or to
  the next thing due (`Esp32::take_turn`). A core alone (the other asleep) runs on to the next event.
  Where a **turn** ends depends on the chip's own state only. A run that stops half-way is taken up
  by the same core, so what the program does never depends on where the solver steps. Only a
  peripheral's register must be read or written in order: `soc::Turns` says until when a core may do it
  at once, and otherwise the access is a `Fault::Later`. S32C1I, and so FreeRTOS's locks, need no more.
- **`set_fast(false)`** runs one instruction at a time, without blocks or skipped loops. `tests/turns.rs`
  compares the two ways, cut at random and not at all: every pin change, register and byte of memory
  is the same. `waited()` tells how many cycles were skipped.
- **The start** is as ESP-IDF's bootloader leaves the chip: `firmware.rs` reads the image, finds the
  application by the partition table, copies its RAM parts and maps the rest (`FlashMap`).
- **The ROM** (`rom.rs`) is a table of the addresses in ESP-IDF's linker files. A core that comes to
  one runs the function in Rust and returns, as a call does, windows included. One that is not there stops
  the run with its name.
- **The peripherals** (`peripherals/`) each have `load`, `store`, `next_event` and `advance`. Their levels
  go to the pads through `Signals`, the GPIO matrix's numbers, and come back by `follow_lines`. Of a block
  that nothing models, the registers keep what is written, and the program's first use of it is a warning.
- **Compared with a board.** I2C, SPI and the RMT send what a DOIT ESP32 DevKit V1 sent for the same
  sketches: one of its cores recorded the pins while the other used the bus, with nothing wired to it. What the
  manual does not say came from there: a refused address ends with a STOP the controller sends itself; a
  full-duplex SPI transfer has no command phase; the UART's receive time-out counts the APB clock; the RMT's
  carrier runs on through the idle line.

### The ESP32-C3 in a netlist

The shipped `esp32c3.toml` has an `[[mcu]]` of the model `esp32c3` (`Model::Esp32c3`):
pins `gpio0` … `gpio21`, `en`, `vdd`, `gnd`; parameters `firmware` and `bin` (text),
`usb` (a number, 1 or 0, else an error at the instance) and `mac` (text, parsed into
`Options`).

- **The firmware** is an ELF file (`Firmware::read`, with the app descriptor checked),
  or a folder with a `Cargo.toml`, which `Firmwares` builds once per project with
  `cargo::Settings` (`ParseOptions::cargo`, the CLI's `--cargo`) and whose `bin` it
  runs: the project's one program when `bin` is not given, else an error naming its
  programs; a `bin` it does not have, a folder without `Cargo.toml`, and `bin` with an
  ELF are errors at the line that names them. Each build adds a note. The element
  (`McuSpec::Esp32c3`) holds the program behind an `Arc` (`Esp32c3Firmware`, with its
  path, `bin` and ELF), the `Options`, and its nodes.
- **The build** makes it `Esp32c3::with_options(program, Boot::Bootloader, options)`
  with `electrical::wiring`, in the same `McuSystem` as any ATmega328P of the netlist.
- **Tests**: `crates/simf-netlist/tests/esp32c3.rs` (a Cargo project's blinky, an ELF
  with `usb` and `mac`, each error at its line, the ATmega328P and the C3 talking both
  ways, two chips with EN, the reset state at `.op`, `.dc` and `.ac`, power-up at
  2.7 V under `uic`); `crates/simf-cli/tests/esp32c3.rs` (`simf build` of a netlist and
  of a project).

## AC analysis

`Simulator::ac` computes the small-signal response around the DC operating point. For
a sinusoidal stimulus of angular frequency `ω`, every voltage and current is a phasor,
and the phasors solve

```text
(G + jω·C)·x = b
```

- `G` holds the conductances. It is not written a second time: once the operating
  point has converged, every device's `load()` runs once more at that solution, and
  the matrix it stamps is `G`. (Newton's last linearization was around the iterate
  before it.) The small-signal conductances are therefore the derivatives of the DC
  model, and cannot drift from it.
- `C` holds the capacitances and inductances, and `b` the AC values of the independent
  sources. Devices write both in `load_ac()`, once per analysis, because neither
  depends on the frequency.
- Each frequency costs one complex LU factorization and solve, on the matrix pattern
  reserved at setup.

`load_ac()` writes through an `AcStamper` into the same slots as `load()`:

- A capacitance goes where its conductance would.
- An inductor puts `-L` on the diagonal of its branch equation, the AC form of the
  `-a0·L` it puts there in a transient.
- A `K` coupling puts `-M` on both cross terms.
- A source without an `AC` value adds nothing. A voltage source is then a short
  circuit and a current source an open circuit, as in SPICE3.

Nonlinear devices evaluate their capacitances at the operating point, because the DC
linearization leaves the charges out:

- **Diode:** `TT·gd + Cj`, the diffusion and depletion capacitances.
- **BJT:** the base-emitter capacitance with both of its derivatives
  (`TF·Ibe/qb` depends on `vbc` through `qb`), the internal and external
  base-collector capacitances, and the collector-substrate capacitance. The base
  resistance takes its operating-point value.
- **MOSFET:** the bulk junction capacitances. For the gate it uses twice Meyer's
  half-capacitances plus the overlap capacitances, which is SPICE3's small-signal
  value.
- **Switch:** keeps the state it has at the operating point.

`currents_ac()` reports each device current as a phasor, from the admittances
`g + jω·C` of the device's branches. The slopes are the same for NPN and PNP (and
NMOS and PMOS), so no polarity sign appears. If a device reports fewer currents than
it names, the missing ones are NaN, so the other devices' currents stay in place.

The sweep is `dec`, `oct` or `lin`. A logarithmic sweep steps by a fixed ratio from
`fstart` and includes `fstop` only when it is one of those steps, as in SPICE3. Each
frequency is computed from `fstart` directly, so rounding does not accumulate.
Frequencies must be positive. `.ac list` takes the frequencies one by one instead;
they run in rising order, each once.

## Transfer functions and noise

`.tf` and `.noise` ask about one output: a node's voltage, the voltage between two
nodes, or the current of a device that has a branch current. Both use the matrix `A` of
the AC analysis (`G` alone for `.tf`).

**`.tf`** (`Simulator::transfer_function`) gives the gain from the source to the output,
the resistance the source sees, and the resistance seen into the output. It takes two
solves: one with a unit at the source, one with a unit at the output.

**`.noise`** (`Simulator::noise`) gives, at each frequency, the output noise density
(`onoise`, in V/√Hz or A/√Hz) and the same referred to the source (`inoise`, divided by
the gain). Every device lists its noise sources at the operating point (`Device::noise`).
Solving once for each of them would be slow. The output is `c·x` with `A·x = b`, so it is
also `y·b` with `Aᵀ·y = c`: one solve with the transposed matrix gives `y`, the effect of
a unit placed in any equation. This is the adjoint method (Rohrer, Nagel, Meyer and
Weber, IEEE JSSC SC-6, 1971). The sources are independent, so their powers add: each contributes its density times the square
of its gain to the output. Its part of the output noise is a signal too, named after the
device: `V(R1)`, or `I(R1)` for a current output. The CLI also prints the total rms noise over the sweep, the
integral of a line drawn between the points on logarithmic axes.

| Source | Current density, A²/Hz |
| --- | --- |
| Resistor, a semiconductor's series resistance, a switch in its present state | `4kT/R` |
| Junction of a diode | `2q·I + KF·I^AF/f` |
| BJT, collector to emitter | `2q·Ic` |
| BJT, base to emitter | `2q·Ib + KF·Ib^AF/f` |
| MOSFET, drain to source | `4kT·g + KF·Id^AF/(f·Cox·Leff²)` |

An inductor's `Rser` has noise too, `4kT·Rser` V²/Hz in its branch. For the MOSFET, `g`
is van der Ziel's long-channel form: `⅔·gm` in saturation, and
the channel's own conductance at `Vds = 0`, where `⅔·gm` would give no noise at all.
`KF` is 0 unless the model sets it, and the flicker term is one of two published forms:
simulators differ here, so a `KF` fitted for one is not right for all. The BJT's sources and the exact
form of the MOSFET's flicker term follow common textbook practice; no edition was at
hand to cite a page.

Behavioral and controlled sources, digital outputs, microcontroller pins, gmin and
`rshunt` add no noise. All of it is at 27 °C.

## Fourier components: `.four`

`.four` works on the transient's points after the run. It takes the last whole periods
of the fundamental and integrates the signal against each harmonic's sine and cosine.
The points are unevenly spaced, so the integrals are those of the straight lines between
them, exactly, without moving the points to an even grid first. Those lines lower a
harmonic that has few points in each of its cycles (by about 3 % at 10 points), so SimF
warns below that: give `.tran` a smaller `tmax`.

## Results

An analysis returns a `Dataset`: an optional axis (sweep values, time or frequency)
and named `Signal`s. An AC signal is complex: `values` holds the real parts and
`imaginary` the imaginary parts; the frequency axis is real. `simf-io` writes an AC
dataset as a complex `.raw` plot, which LTspice opens as a Bode plot, and as CSV with
`Re(V(out))` and `Im(V(out))` columns. The CLI prints magnitude and phase.

The runs of a `.step` go into one stepped `.raw` plot, one after another, as LTspice
writes them (`RawPlot::stepped`). The file does not mark where a run starts: a reader
splits it where the first variable comes back to its first value (`RawPlot::runs`). A
stepped operating point has no axis, so it gets the first stepped quantity as its
first column, as in LTspice. In CSV, each row starts with its run's step values.

SimF's own file (`.simr`, `simf_io::write_results`) holds the whole simulation in one:
every run with its step values, every analysis, the events, the warnings and the Fourier
tables. It is a text header, then the numbers as they are in memory, then a checksum
that finds a damaged file. The format is described in `simf-io/src/results.rs`.

`.save` chooses the signals before the run: the engine then records only those
(`Simulator::record_where`), which saves memory in long runs. It does not make the solve
itself smaller.

`Simulator::stats()` reports the work behind the results, over every analysis the
simulator ran:

- counts: Newton iterations, factorizations (and those skipped because the matrix had
  not changed), solves (and how many of them were refinements, when there were any), and
  transient steps accepted and rejected, and the rules that fired;
- times spent evaluating the nonlinear devices (`linearize`), writing the matrix
  (`load`, `load_ac`), factoring and solving.

`simf run --stats` prints them. They show where the time goes (see
[Performance](performance.md)). Names follow LTspice (`V(node)`, `I(device)`; inside
a subcircuit instance `V(x1:node)`, `I(X1:device)`) and so do the signs: a device current is positive when it flows from the device's first node,
through the device, to its second node. A voltage source that delivers power therefore
reports a negative current, exactly as in LTspice.
