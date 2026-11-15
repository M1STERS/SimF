# Architecture

## Crates

```text
        simf-gui (planned)            simf-cli
                  \                    /
             simf-netlist  →  simf-components
                            |
                        simf-core
          /             |              \             \
  simf-devices     simf-digital     simf-mcu      simf-gpu
                                    (planned)     (planned)

  simf-expr (expressions)   simf-io (.raw, CSV)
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
- **simf-netlist**: turns SPICE text into a `Circuit` and runs its analyses (see
  [From netlist to circuit](#from-netlist-to-circuit)).
- **simf-components**: component files, components written in TOML as a list of
  parts with formula values; it reads and checks them, and finds them (see
  [Component files](#component-files)). The GUI will read pins and parameters from
  it too.
- **simf-expr**: the expression language: parameter values, user functions (`.func`),
  the random functions, and formulas of the circuit with their derivatives (see
  [Expressions](#expressions)).
- **simf-io**: waveform file formats.
- **simf-cli**: the `simf` command.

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
  | parameter defaults, state initial values, capacitor and inductor values, `ic`, `ron`, `roff`, models, MOSFET `l`/`w`, a subcomponent's parameters | parameters |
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
- **Parts.** Each becomes an element:

  | Part | Element |
  | --- | --- |
  | `resistor`, `voltage_source`, `current_source` whose value reads only parameters | a resistor, or an independent DC source |
  | the same, reading the circuit (`V`, `I`, `time` or states) | a behavioral source; a resistor becomes the current `V(a, b)/value` |
  | `capacitor`, `inductor` | the same, with `ic` |
  | `switch` | a switch closed while its formula of states is above 0.5, 1 Ω closed and 1 TΩ open unless `ron` and `roff` say otherwise (SPICE3's defaults) |
  | `diode`, `npn`, `pnp`, `nmos`, `pmos` | the device, its inline model becoming a `.model` named after the part (`X1:d1`) |
  | `subcomponent` | the other component's parts, one level deeper |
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
   writes to them are ignored, so devices never special-case ground.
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

Two solvers implement it, both on top of faer and both generic over the `Scalar`
trait (`f64` for DC and transient analyses, `Complex64` for AC analysis):

- `DenseLu` stores the whole matrix and factors it with partial pivoting. Its cost
  grows with the cube of the size.
- `SparseLu` stores only the reserved entries. `analyze` maps every entry to its place
  in a compressed-column structure and computes a column order that limits fill-in
  (COLAMD). `factor` refills the values and eliminates in that order with faer's
  simplicial LU, choosing each pivot row by partial pivoting. It reuses the buffers
  of the previous factors. Circuit matrices have a few entries per row, so its cost
  grows roughly in proportion to the size.

`SimOptions::solver` chooses between them (`simf run --solver`). The default, `Auto`,
is the engine's choice, which today is the sparse solver at every size. The dense
solver is faster at no size:

- On the test circuits, the sparse solver factors 1.7 to 6.5 times faster,
  from 2 unknowns up.
- On grid matrices the two are equal from 9 to 36 unknowns, and the sparse solver is
  39 times faster at 2,025 (see [Performance](performance.md)).

The dense solver stays as the reference the sparse one is checked against. The two
give the same results to rounding, and tests run circuits with each.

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

`Simulator::last_dc_strategy()` says which one worked. The other points of a DC sweep
start from the previous point, and a transient step from the previous time point (with
`itl4` iterations; on failure the point is solved once more with refined solves, see
below, and if that fails too the step is cut by 8).

In a nonlinear circuit, a numerically singular matrix ends one Newton attempt, not the
analysis. Far from the solution, a linearization can be singular although the circuit
is not. For example, a chain of a dozen CMOS inverters, all linearized at their
switching point, has a gain of about 50 per stage, and the pivot of its supply current
comes out at 1e-17 against entries of 1. As in SPICE3, a DC solution then goes on to
gmin and source stepping, and a transient step is cut. The singular matrix is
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
   `uic`; without it the netlist layer warns that it is ignored.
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
4. **Breakpoints.** Steps end exactly on every source corner, on `tstart` and on
   `tstop`. The step after a breakpoint uses Backward Euler and is at most a tenth of
   the previous step and of the gap to the next breakpoint. That one damped step is what
   stops the trapezoidal rule from ringing after a corner: without it, a ramp applied
   across a capacitor leaves a current that alternates between ±C·dV/dt forever.
   
5. **Output.** Every accepted point from `tstart` on is saved; nothing is
   interpolated onto `tstep`.

A linear circuit needs one solve per step, and the factorization is reused whenever
the matrix is unchanged (a constant step, or every point of a linear DC sweep).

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
  point; the error names them.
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
the point where each fired. `simf run --events` prints them, and `--stats` counts
them. An RC circuit's crossing is found to 1e-9 of the run, and an astable built from
one state and two rules keeps the period `2RC·ln((1+β)/(1−β))` to 1e-5 (at
`reltol=1e-6`).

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
  state, such as a free ring of an odd number of inverters, is an error naming its
  parts and what to add (`.ic` on a node, an enable input, or `uic`). In a transient,
  parts that keep changing at one instant, a loop with no delay, are an error too.
- **The points of a DC sweep** after the first are reached from the one before, as if
  the sweep moved slowly: the engine settles again from its last state, dropping what
  was scheduled, and a D flip-flop whose clock read low at the last point and reads
  high now is clocked, with D as it reads at the new point. What that changes can
  clock other flip-flops at the same point, as in a ripple counter. A Schmitt trigger
  keeps what it read, so a sweep shows its hysteresis.
- **Starting without an operating point** (`uic`): every output starts low, as every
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
`DigitalSystem` implements for the digital engine; Phase 7's microcontroller will
implement it too. A subsystem keeps its own state and queue, reads analog voltages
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
  `tstop`. The engine gets the new value at the interpolated time.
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
  conductance), that next step is very short, half the crossing tolerance (1e-9 of
  `tstop`): a node that follows the driver at once, such as one on a resistor, has
  jumped at its end, so an input watching it crosses there, where a longer step would
  need about ten retakes to find the crossing. The steps then go on as after a corner.
  A digital net that jumps gets the same short step, so that its edge is drawn
  vertical too. A ramp or a `Tau` approach starts without a jump, and needs no such
  step.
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
(`pwm_filter_divider`, `pwm_filter_triangle`). The 74HC component files are checked against their datasheets
(`crates/simf-netlist/tests/logic_ics.rs`).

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
Frequencies must be positive.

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
reports a negative current.
