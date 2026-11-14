# Writing components

A component file describes a part in a few lines of TOML: its pins, its parameters,
and the parts it is made of, whose values are formulas. It needs no Rust and no
rebuild of SimF. A netlist uses it like a subcircuit:

```text
X1 out 0 ntc temp=40
```

Write a component file when a part is easier to describe by its equations than by a
SPICE subcircuit: a sensor whose resistance follows a formula, a part with memory
such as a relay or a 555, or anything you want to hand to others with its parameters
documented. SimF ships four, which are good examples to start from (see
[The shipped components](#the-shipped-components)).

## A first component: the thermistor

An NTC thermistor's resistance falls as it warms. The B-parameter equation gives it
from its resistance at 25 °C and its B constant:
R = R25 · exp(B · (1/T − 1/T25)), with temperatures in kelvin. As a component file,
`ntc.toml`:

```toml
format = 1

[component]
name = "ntc"
description = "NTC thermistor, B-parameter equation"
pins = ["a", "b"]

[parameters]
r25 = { default = "10k", unit = "ohm", min = 0, description = "Resistance at 25 degC" }
beta = { default = 3950, unit = "K", min = 0, description = "B constant" }
temp = { default = 25, unit = "degC", min = -55, max = 150, description = "Temperature" }

[[resistor]]
name = "r"
between = ["a", "b"]
value = "r25 * exp(beta * (1/(temp + 273.15) - 1/298.15))"
```

Line by line:

- `format = 1` says which version of the format the file is written in. Every file
  starts with it.
- `[component]` names the component and lists its pins, in the order an `X` line
  connects them. The file must be called after the component: `ntc` lives in
  `ntc.toml`.
- `[parameters]` lists what a user can set, each with a default. `unit`, `min`, `max`
  and `description` are optional, but they are what `simf components ntc` shows, and
  `min`/`max` are checked on every instance.
- `[[resistor]]` adds a part. The double brackets are TOML for "one more of these":
  a component has as many `[[resistor]]` tables as it has resistors. Its `value` is a
  formula of the parameters.

Put the file next to your netlist and use it:

```text
* NTC in a divider
V1 in 0 5
R1 in out 10k
X1 out 0 ntc temp=40
.op
```

`simf run` gives `V(out) = 1.73234 V`, and the thermistor's current as `I(X1:r)`. To
sweep the temperature, give the `X` line a parameter of the netlist:
`X1 out 0 ntc temp={t}` with `.step param t -20 80 10`.

## Using a component

- **Pins** are connected in the order `pins` lists them; `simf components <name>`
  prints a usage line such as `Xname a b ntc [r25=10k] [beta=3950] [temp=25]`.
- **Parameters** given on the `X` line are evaluated in the netlist, like the
  parameters of a subcircuit instance, so they can use `.param`s, `.step` and the
  Monte Carlo functions (`temp={mc(40, 0.05)}`). A parameter the component does not
  have, or a value outside its `min` and `max`, is an error at the `X` line.
- **A component sees only its own parameters**, never the netlist's: it means the
  same in every netlist. Pass what it needs on the `X` line.
- **Results** are named as for subcircuits: an internal node `mid` of `X1` is
  `V(x1:mid)`, its part `r` is `I(X1:r)`, and inside a subcomponent `x2` of it,
  `X1:x2:r`.
- **A `.subckt` of the same name wins** over a component file, so existing netlists
  keep their meaning.

## Where SimF looks

For an `X` line that names no `.subckt` in scope, SimF looks for the file
`<name>.toml`, ignoring the case of its name:

1. next to the netlist;
2. in each folder given with `--lib`, in order;
3. among the components shipped with SimF, which are built into the program.

The first one found is used, so a file of your own replaces a shipped component of
the same name. A component used inside another (see
[`subcomponent`](#subcomponent)) is looked for next to the file that uses it first.

`simf components` lists the components a netlist in the current folder can use (add
`--lib` folders as for `simf run`), and `simf components <name>` shows one:

```text
ntc: NTC thermistor, B-parameter equation
  from: shipped with SimF
  usage: Xname a b ntc [r25=10k] [beta=3950] [temp=25]
  pins: a b
  parameters:
    name  default  unit  range       description
    r25   10k      ohm   >= 0        Resistance at 25 degC
    beta  3950     K     >= 0        B constant (B25/85 in most datasheets)
    temp  25       degC  -55 to 150  Temperature of the thermistor
```

## The file, key by key

### Values and names

A value is a TOML number (`3950`, `0.5`, `1e-9`) or a formula in quotes (`"10k"`,
`"r25 * 2"`). Numbers with SPICE suffixes (`10k`, `4.7u`, `1Meg`) are formulas, so
they need quotes. `true` and `false` are allowed where a state is set, and mean 1
and 0.

Names of pins, nodes, parts, parameters, states and rules use letters, digits and
`_`, and start with a letter or `_`. They are not case-sensitive. Node `0` is ground,
which every component reaches without declaring it. `time`, `pi` and `e` cannot name
a parameter or a state, because formulas give them their own meaning.

### `[component]`

| Key | Required | What it is |
| --- | --- | --- |
| `name` | yes | The name `X` lines use; the file is `<name>.toml`. |
| `description` | no | One sentence, shown by `simf components`. |
| `pins` | yes | The pins, in the order an `X` line connects them. At least one. |
| `nodes` | no | Internal nodes: nodes of the component that are not pins. |

### `[parameters]`

Each parameter is either its default alone, or a table:

```toml
[parameters]
gain = 2
r = { default = "10k", unit = "ohm", min = 0, max = 1e6, description = "Load" }
```

| Key | Required | What it is |
| --- | --- | --- |
| `default` | yes | Its value when the `X` line gives none: a formula of the other parameters. |
| `unit` | no | Shown by `simf components`: `ohm`, `V`, `degC`... |
| `min`, `max` | no | Plain numbers (`1e6`, not `"1Meg"`); every instance's value must be within them. |
| `description` | no | Shown by `simf components`. |

Defaults are evaluated in file order and may use each other, in any order: a
parameter defined in terms of itself is an error. A default may use the Monte Carlo
functions (`"mc(10k, 0.01)"`); each instance then draws its own value.

### Parts

Every part is a table with a `name`, unique in the component, and its connections.
Two-terminal parts connect `between` two nodes; the others name their terminals.
Every node is a pin, an internal node or `0`.

| Table | Keys | What it becomes |
| --- | --- | --- |
| `[[resistor]]` | `name`, `between`, `value` (ohms) | A resistor. A value that reads the circuit (below) makes the current `V(a, b)/value` instead. |
| `[[capacitor]]` | `name`, `between`, `value` (farads), `ic` | A capacitor. `ic` is its initial voltage with `.tran ... uic`. |
| `[[inductor]]` | `name`, `between`, `value` (henries), `ic` | An inductor. `ic` is its initial current with `.tran ... uic`. |
| `[[voltage_source]]` | `name`, `between`, `value` (volts) | The first node is `value` above the second. |
| `[[current_source]]` | `name`, `between`, `value` (amperes) | `value` flows through the source from its first node to its second, as in SPICE: out of the circuit at the first node and back in at the second. |
| `[[switch]]` | `name`, `between`, `closed`, `ron`, `roff` | `ron` (1 Ω if not given) while `closed` is above 0.5, `roff` (1 TΩ) otherwise. |
| `[[diode]]` | `name`, `anode`, `cathode`, `model` | A diode. |
| `[[npn]]`, `[[pnp]]` | `name`, `collector`, `base`, `emitter`, `model` | A Gummel-Poon bipolar transistor. |
| `[[nmos]]`, `[[pmos]]` | `name`, `drain`, `gate`, `source`, `bulk`, `l`, `w`, `model` | A level-1 MOSFET. `bulk` is the source if not given. |
| `[[subcomponent]]` | `name`, `component`, `connect`, `parameters` | Another component. |

A part's `value` that uses only parameters gives a plain element. One that reads the
circuit (`V(...)`, `I(...)`, `time` or a state) gives a behavioral source, whose
derivatives SimF computes itself.

`model` is an inline table of the parameters a `.model` card of that device takes,
such as `model = { is = 1e-14, n = "1.9", rs = 0.5 }`; what is left out has SPICE's
default.

#### `subcomponent`

```toml
[[subcomponent]]
name = "t1"
component = "ntc"
connect = { a = "in", b = "mid" }
parameters = { r25 = "2 * rbase", temp = "temp" }
```

`connect` gives each pin of the other component a node of this one; every pin must be
connected. `parameters` sets some of its parameters from this component's
parameters. A component that contains itself, directly or through others, is an
error.

### `[state]` and `[[when]]`

```toml
[state]
energized = false

[[when]]
name = "pull_in"
if = "abs(I(coil)) > ipull"
set = { energized = true }
```

`[state]` gives each state variable its initial value: a number, `true` or
`false`, or a formula of the parameters. Each `[[when]]` is a rule:

| Key | Required | What it is |
| --- | --- | --- |
| `name` | no | Its name in messages; `when1`, `when2`... after its place otherwise. |
| `if` | yes | The trigger: one comparison with `<`, `<=`, `>` or `>=`. |
| `while` | no | A comparison, or a list of them, that must hold too. |
| `set` | yes | The states it sets, and their new values. |

See [Memory: states and rules](#memory-states-and-rules) for when rules fire.

## Formulas

Formulas use SimF's expression language: `+ - * /`, `**` for powers, comparisons,
`c ? a : b` and `if(c, a, b)`, `&`, `|` and `!` between comparisons, and the
functions `abs sqrt exp ln log log10 sin cos tan asin acos atan atan2 sinh cosh tanh
min max pow pwr pwrs sgn floor ceil int round hypot limit u stp uramp table`. The
page [Differences from LTspice](ltspice-compat.md#parameters-and-expressions)
describes the details.

What a formula may read depends on its key:

| Key | May read |
| --- | --- |
| parameter defaults, state initial values, capacitor and inductor values, `ic`, `ron`, `roff`, `model`, `l`, `w`, a subcomponent's `parameters` | parameters |
| a switch's `closed` | parameters and states |
| resistor and source values, `if`, `while`, `set` | parameters, states, `time`, `V(...)` and `I(...)` |

- `V(n)` is the voltage of node `n` to ground, and `V(a, b)` the voltage of `a` over
  `b`. Prefer `V(a, b)` relative to a pin, such as `V(trig, gnd)`: the component then
  works whatever node its ground pin is connected to.
- `I(p)` is the current of the part `p`, a voltage source or an inductor: the current
  that flows through it from its first node to its second. Other parts have no current
  a formula can read; put a 0 V voltage source in series to measure one.
- `time` is the simulation time in seconds, 0 outside a transient.
- A state reads as its current value.
- The condition of `?:` and `if` must be a comparison when it reads the circuit,
  so that it is exactly true or false.

A switch's `closed` reads only states and parameters on purpose: the switch then
changes only when a rule fires, never while SimF is solving a time point, which keeps
the solution exact and fast. A switch that should follow a voltage needs a state and
rules, as in the relay.

## Memory: states and rules

States are numbers that only rules change, so a component can remember: a flip-flop,
a relay's armature, a comparator's hysteresis. A rule **fires when its `if` becomes
true while every condition in `while` holds**. Its `set` values are computed with the
circuit and the states as they were before it fired, and written in order. When
several rules fire at the same instant, they apply in file order, so the last one
wins.

How each analysis uses them:

- **An operating point** starts with the states at their initial values, applies the
  rules whose `if` and `while` hold, solves again, and repeats until no state changes.
  Rules still changing after 10 rounds are an error that names them: an astable
  circuit has no operating point (see below).
- **A `.dc` sweep** carries the states from one point to the next, so hysteresis
  shows when you sweep up and then down.
- **A transient** finds the instant a trigger becomes true, to a billionth of the
  simulated time, and fires the rule there; the step after it starts small, as after
  a source's corner.
- **An `.ac` analysis** uses the states of its operating point.

`simf run --events` prints, after each analysis, the rules that fired in it: with
their times in a transient, and at which value of the swept source in a `.dc`:

```text
Events
  1.83286 ms  X1:pull_in
  12.9778 ms  X1:drop_out
```

### Edges and levels

A rule fires on an edge: when its `if` *becomes* true. Real logic is often
level-sensitive, and a second rule covers the difference. In a 555, the output goes
low when THRESHOLD rises above 2/3 of the supply, unless TRIGGER is still low:

```toml
[[when]]
name = "threshold"
if = "V(thr, gnd) > V(ctrl, gnd)"
while = ["V(trig, gnd) > V(lower, gnd)"]
set = { q = false }
```

If TRIGGER is still low when THRESHOLD rises, nothing fires; when TRIGGER then
rises, THRESHOLD is already high and does not become true again. The real flip-flop
resets at that moment, so the file has a second rule for it:

```toml
[[when]]
name = "trigger_released"
if = "V(trig, gnd) > V(lower, gnd)"
while = ["V(thr, gnd) > V(ctrl, gnd)"]
set = { q = false }
```

### Circuits without an operating point

An oscillator built from states, such as a 555 in astable mode, has no DC operating
point: at DC its capacitor would charge and discharge for ever, and SimF reports the
rules that keep firing. Start its transient from a given state instead, with
`.ic V(c)=0` on the timing capacitor (or `uic`).

## When something is wrong

Every error names the file, the line and the key:

```text
divider.toml line 17: unknown key `vlaue` in [[resistor]]; expected one of `name`, `between`, `value`
divider.toml line 12: the `between` of [[resistor]] `upper`: `x` is not a pin (top, bottom), an internal node (mid) or `0`
demo.toml line 15: `q` is a state variable; the `value` of [[capacitor]] `c1` can only use parameters
demo.toml line 13: the trigger (`if`) of [[when]] `when1` must be one comparison; put the other conditions in `while`
```

The file is checked when a netlist uses it, and these mistakes are found before
anything is simulated: unknown keys, duplicate names, nodes that are not pins or
internal nodes, formulas that do not parse or read something they may not, triggers
that are not comparisons, and `set` of states that do not exist. What depends on an
instance's values (a default that divides by zero for the values an `X` line gives)
is reported at the line of the file when that instance is built, and so is a `model`
key the device does not have (``the `nn` of the model of [[diode]] `d1`: `nn` is not
a SPICE3 diode parameter ...``). A value outside a parameter's range is reported at
the `X` line.

## The shipped components

The files are in `library/components/`, and SimF has them built in. Each was checked
against the equation it models (`crates/simf-netlist/tests/shipped_components.rs`).

### `ntc`: thermistor

`X1 a b ntc [r25=10k] [beta=3950] [temp=25]`

The B-parameter equation above. The temperature is a parameter: the thermistor does
not heat itself. In a divider at six temperatures from −40 to 150 °C, the output
voltage matches the equation to 1e-9.

### `potentiometer`

`X1 a wiper b potentiometer [r=10k] [position=0.5] [rmin=1m]`

A linear track of `r` from `a` to `b`, with the wiper at `position`: 0 at `b`, 1 at
`a`. Each half keeps at least `rmin` so that the ends of the travel are not a
zero-ohm resistor. With `a` at V and `b` at ground the wiper is at position · V, to
1e-9 (and within rmin/r at the ends).

### `timer555`

`X1 gnd trig out reset ctrl thr dis vcc timer555 [rdiv=5k] [rout=10] [rdis=10] [vreset=0.7]`

The pins are in the order of the IC's pin numbers. A divider of three `rdiv`
resistors sets the comparators' references at V(ctrl) (2/3 of the supply) and half of
it; the comparators set and reset a flip-flop, a state. RESET below `vreset` holds the
output low. While the output is low, DISCHARGE is connected to GND through `rdis`.
The output switches between the supply pins through `rout`, so it reaches the rails
with no load; a bipolar NE555's high level is about 1.7 V lower. The comparators and
the flip-flop are ideal: no delay and no input current.

Checked: an astable (Ra = 20k, Rb = 10k, C = 10 nF) keeps the datasheet's
t_high = ln2·(Ra+Rb)·C to 1e-6, and its t_low is 0.2 % above ln2·Rb·C because of the
discharge switch's 10 Ω (8e-6 from the exact value with them); a monostable's pulse
is within 0.1 % of ln3·R·C (8e-6 from the exact value).

### `relay`

`X1 coil1 coil2 com no nc relay [rcoil=400] [lcoil=0.5] [ipull=22.5m] [idrop=3m] [rcontact=50m]`

A coil of `rcoil` and `lcoil` in series, and a changeover contact: `com` to `no` when
pulled in, to `nc` otherwise, through `rcontact`. It pulls in when the coil current
rises above `ipull` and drops out when it falls below `idrop`, in either direction;
`idrop` must be below `ipull`. The defaults are a 12 V relay that pulls in at 9 V and
drops out at 1.2 V. The contacts move at the instant the current crosses its
threshold: the armature's travel and contact bounce are not modelled.

Checked: the pull-in time after a voltage step, −(L/R)·ln(1 − I_pull·R/V), and the
drop-out time after release, both to 1e-5; and a coil-voltage sweep up then down
switches at 9 V and at 1.2 V.
