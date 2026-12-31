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
documented. SimF ships four general components and 27 74HC logic ICs, which are good
examples to start from (see [The shipped components](#the-shipped-components));
[Building a logic IC](#building-a-logic-ic) walks through one.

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
  have, or a value outside its `min` and `max`, is an error at the `X` line. A text
  parameter's value is taken as written, without its quotes
  (`firmware="my program.hex"`); a number in quotes is an error.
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
3. in your [models folder](vendor-models.md#where-they-are-kept), where the parts of models you
   added are;
4. among the components shipped with SimF, which are built into the program.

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
and 0. A text parameter's default is a text instead (see
[`[parameters]`](#parameters)).

Names of pins, nodes, parts, parameters, states and rules use letters, digits and
`_`, and start with a letter or `_`; a component's own name may also start with a
digit, as part numbers do (`74hc00`). They are not case-sensitive. Node `0` is ground,
which every component reaches without declaring it. `time`, `pi` and `e` cannot name
a parameter or a state, because formulas give them their own meaning.

### `[component]`

| Key | Required | What it is |
| --- | --- | --- |
| `name` | yes | The name `X` lines use; the file is `<name>.toml`. |
| `description` | no | One sentence, shown by `simf components`. |
| `title` | no | A short name for the window's parts list and for the part on the sheet (`"Push button"`); without it they show `name`. A part drawn as a box (no `[symbol]`) shows only the title's first word when the whole does not fit the box, so start with the word that says most: `"74HC595 shift register"`. |
| `category` | no | The group the window's parts list puts it in, such as `"Lights and switches"`; without it, *Other parts*. The simulation ignores it. |
| `prefix` | no | What the window names new parts with, before a number: `"LED"` gives `LED1`, `LED2`. A letter, then letters, digits and `_`, not ending in a digit. Without it, `X` (`X1`). A netlist line puts `X` in front of a name that does not start with it (see [Writing schematics](schematics.md)). The simulation ignores it. |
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
| `default` | yes, but for a text | Its value when the `X` line gives none: a formula of the other parameters. |
| `type` | no | `"number"` (the default) or `"text"`. |
| `unit` | no | Shown by `simf components`: `ohm`, `V`, `degC`... |
| `min`, `max` | no | Plain numbers (`1e6`, not `"1Meg"`); every instance's value must be within them. |
| `choices` | no | For a parameter chosen from a list: the names, two or more (see below). |
| `description` | no | Shown by `simf components`. |
| `live` | no | `true` for a number that may change while the circuit runs, such as a potentiometer's position or a button being pressed (see below). |
| `control` | no | For a live parameter: how the window's [live runs](gui-live.md#working-the-parts) work it. `"knob"` (the default: any value from `min` to `max`, which it needs), `"press"` (1 while held, 0 otherwise), `"toggle"` (a click flips 0 and 1; as for `"press"`, `min` and `max` must allow both), `"stick"` (one of the two ways a joystick is pushed, from `min` to `max`, which it needs; let go, it springs back to their middle; it needs a pad among the symbol's `controls`), `"date"` (a day of 2000 to 2099, as the number YYYYMMDD) or `"time"` (HHMMSS); a click opens a box to type these two, and they take no `min` and `max`. |
| `file` | no | For a text parameter: `true` if it names a file, so that the window offers Browse… and Edit for it and rebuilds when the file is saved (`firmware`, `eeprom`). |
| `folder` | no | With `file`: `true` if a folder will do too, so that the window also offers Folder… for it: a sketch's or a Cargo project's (`firmware`). |

Defaults are evaluated in file order and may use each other, in any order: a
parameter defined in terms of itself is an error. A default may use the Monte Carlo
functions (`"mc(10k, 0.01)"`); each instance then draws its own value.

A **text parameter** (`type = "text"`) holds a text, such as the name of a file:

```toml
[parameters]
firmware = { type = "text", description = "The program" }
fuse = { type = "text", default = "0xC0", description = "The low fuse byte" }
```

Its default is taken as written, and may be empty (`default = ""`), for a text that is
optional, such as a file the model can do without; without a default, every `X` line
must give it (`firmware="blink.hex"`, in quotes if the text has spaces or an `=`). A
number's default is never empty. Formulas cannot
read a text parameter, and it has no `min`, `max` or `unit`. A part passes it on by
naming it: in a subcomponent's or an mcu's `parameters`, a value that is the name of a
text parameter gives that parameter its text (`parameters = { firmware = "firmware" }`).
A file a text names is looked for next to the file that wrote the text: the netlist (or
included file) of the `X` line, or the component file for a default.

A parameter **chosen from a list** gives its names in `choices`; its default is one of
them:

```toml
[parameters]
color = { default = "red", choices = ["red", "green", "blue"] }
vf = "table(color, color_red, 1.8, color_green, 2.1, color_blue, 3.1)"
```

The `X` line gives a name, in any case (`color=green`), and the window shows a list to
pick from. A name is of letters, digits and `_` (which the window shows as a space), and
starts with a letter. In formulas the parameter's value is the place of the name in the
list, from 0, and `color_red`, `color_green`... are the places of the names: so
`table(color, color_red, ...)` picks a value, and `when = "color == color_blue"` a part.
An `X` line may give the place too, as a formula (`color={k}`, for a `.step`), and so does
a subcomponent's `parameters`, which takes no names. Such a parameter has no `type`,
`unit`, `min` or `max`, and cannot be live.

A **live parameter** (`live = true`) is one the user may change while the circuit
runs, in the window's [live runs](gui-live.md): turning a knob, pressing a button;
`control` says which.

```toml
[parameters]
position = { default = 0.5, min = 0, max = 1, live = true }
```

`simf run` never changes it, so there it is an ordinary parameter. Because it can
change during a run, only formulas that may read states may read it: a resistor's or
source's `value`, a switch's `closed`, and the rules. Anything computed once when the
run starts cannot: another parameter's default, a capacitance, a model, a
subcomponent's parameters. A text parameter cannot be live.

### Parts

Every part is a table with a `name`, unique in the component, and its connections.
Two-terminal parts connect `between` two nodes; the others name their terminals.
Every node is a pin, an internal node or `0`.

| Table | Keys | What it becomes |
| --- | --- | --- |
| `[[resistor]]` | `name`, `between`, `value` (ohms) | A resistor. A value that reads the circuit (below) makes the current `V(a, b)/value` instead. |
| `[[capacitor]]` | `name`, `between`, `value` (farads), `ic` | A capacitor. `ic` is its initial voltage with `.tran ... uic`, or in a start from power-on. |
| `[[inductor]]` | `name`, `between`, `value` (henries), `ic` | An inductor. `ic` is its initial current with `.tran ... uic`, or in a start from power-on. |
| `[[voltage_source]]` | `name`, `between`, `value` (volts) | The first node is `value` above the second. |
| `[[current_source]]` | `name`, `between`, `value` (amperes) | `value` flows through the source from its first node to its second, as in SPICE: out of the circuit at the first node and back in at the second. |
| `[[switch]]` | `name`, `between`, `closed`, `ron`, `roff` | `ron` (1 Ω if not given) while `closed` is above 0.5, `roff` (1 TΩ) otherwise. |
| `[[generator]]` | `name`, `between`, `shape`, `frequency`, `amplitude`, `offset`, `duty`, `symmetry`, `rise` | A function generator's output: a sine, square or triangle wave from the second node to the first (see [`generator`](#generator)). |
| `[[diode]]` | `name`, `anode`, `cathode`, `model` | A diode. |
| `[[npn]]`, `[[pnp]]` | `name`, `collector`, `base`, `emitter`, `model` | A Gummel-Poon bipolar transistor. |
| `[[nmos]]`, `[[pmos]]` | `name`, `drain`, `gate`, `source`, `bulk`, `l`, `w`, `model` | A level-1 MOSFET. `bulk` is the source if not given. |
| `[[subcomponent]]` | `name`, `component`, `connect`, `parameters` | Another component. |
| `[[mcu]]` | `name`, `model`, `connect`, `parameters` | A microcontroller that runs its program (see [`mcu`](#mcu)). |
| `[[chip]]` | `name`, `model`, `connect`, `parameters` | A chip whose logic SimF has (see [`chip`](#chip)). |
| `[[nand]]`, `[[dflop]]`... | see [Digital parts](#digital-parts) | Logic gates, flip-flops, tri-state buffers and logic expressions, which follow the supply of `[logic]`. |

A part's `value` that uses only parameters gives a plain element. One that reads the
circuit (`V(...)`, `I(...)`, `time` or a state) gives a behavioral source, whose
derivatives SimF computes itself.

`model` is an inline table of the parameters a `.model` card of that device takes,
such as `model = { is = 1e-14, n = "1.9", rs = 0.5 }`; what is left out has SPICE's
default.

#### `generator`

A `[[generator]]` is a bench function generator's output: a voltage source whose wave a
schematic editor's panel can change while the circuit runs, with the phase going on.

```toml
[[generator]]
name = "out"
between = ["s", "n"]
shape = "shape"
frequency = "frequency"
amplitude = "amplitude"
offset = "offset"
duty = "duty / 100"
```

| Key | What it is | If not given |
| --- | --- | --- |
| `shape` | `"sine"`, `"square"` or `"triangle"` (any case), or the name of a text parameter that holds one | required |
| `frequency` | In hertz, above 0 | required |
| `amplitude` | Peak to peak, not below 0 | required |
| `offset` | The middle of the wave | 0 |
| `duty` | Square: the fraction of the period from the start of its rise to the start of its fall, above 0 and below 1 | 0.5 |
| `symmetry` | Triangle: the fraction of the period it rises, from 0 to 1 (1 is a rising ramp) | 0.5 |
| `rise` | Square: the time each edge takes, not below 0. An edge longer than the high or the low part of the period is cut to the shorter of the two | 0 |

Each value but `shape` is a formula of the parameters. Values that read the circuit, or
a live parameter, are refused: the wave is changed by the panel, not by a formula. A
constant value out of its range is refused at its line. A value that comes out of its
range from an instance's parameters is refused when the netlist is read, at the
component file's line (``the `duty` of [[generator]] `out` must be above 0 and below 1
(a fraction of the period), not 1``). A shape that is none of the three is refused at
the instance, with its name
(``X1: the `shape` of [[generator]] `out` is `saw`; it must be `sine`, `square` or
`triangle` ``).

It becomes a voltage source whose value is, at each point of the cycle:

- sine: `offset + amplitude/2 · sin(2π·cycle)`;
- square: high (`offset + amplitude/2`) from the start of each cycle, low from `duty`
  on, each edge taking `rise`;
- triangle: rising from its minimum at the start of each cycle to its maximum at
  `symmetry`, then falling.

These are exactly the values of the `SIN` or `PULSE` source of the same wave. In `.op`
and `.dc` it is `offset`; in `.ac` its AC value is `amplitude/2` at phase 0. A sine
keeps a transient to at least 64 steps a period (see
[Architecture](architecture.md#function-generator-waveforms)); the square's and the
triangle's corners are time points of their own.

#### `when`: a part that is not always there

Any analog part and any `[[subcomponent]]` may have a `when`: a formula of the
parameters. Where it is 0 (false), the part is not built at all, as if the file did
not have it; otherwise it is built as written. `true` and `false` may be written
plainly.

```toml
[[resistor]]
name = "r"
between = ["p", "n"]
value = "rin"
when = "rin > 0"
```

This is how a meter is ideal by default: with `rin = 0` it has no resistor, rather
than one so large that it still changes the last digits. A `when` reads parameters
only, and not live ones: it is evaluated once, when the run starts. It cannot read
the circuit (`V(...)`, `I(...)`, `time`) or a state. Nothing may read the current of
a part with a `when` (`I(name)` is refused), because the part may not be there.
Digital parts, `[[mcu]]` and `[[chip]]` have no `when`.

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
parameters; a text parameter of the other component, one it has no default for
included, gets the name of a text parameter of this one. A component that contains
itself, directly or through others, is an error.

#### `mcu`

```toml
[[mcu]]
name = "chip"
model = "atmega328p"
connect = { avcc = "vcc" }
parameters = { firmware = "firmware", lfuse = "fuse", clock = "8Meg" }
```

A microcontroller of a model SimF has, which runs its program in the circuit (see
[Microcontrollers](microcontrollers.md)). The models are `atmega328p` and `esp32c3`.
`atmega328p`:

- its pins are `pc6`, `pd0` to `pd7`, `pb0` to `pb7` and `pc0` to `pc5` (the I/O pins),
  `vcc`, `avcc`, `gnd` and `aref` (the ADC's external reference: optional, the chip's
  ground when the component neither connects it nor has a pin or node of that name);
- its parameters are `firmware` (text, required: source code or a `.hex`), `board`
  (text, `arduino:avr:uno` if not given), `clock` (a number, 16 MHz if not given),
  `tosc` (a number, 32.768 kHz if not given), `lfuse`, `hfuse` and `efuse` (text, an
  Uno's if not given), and `eeprom` (text: an Intel HEX file of the EEPROM's contents;
  empty or not given, the EEPROM is erased).

`esp32c3`:

- its pins are `gpio0` to `gpio21`, `en` (CHIP_EN), `vdd` and `gnd`;
- its parameters are `firmware` (text, required: an ELF file, a Cargo project's
  folder, an Arduino sketch, or a `.merged.bin` with its `.elf` beside it), `board` (text: the board a
  sketch is compiled for), `bin` (text: the Cargo project's program, which may be left out when the
  project has one), `usb` (a number, 1 if not given: a USB host on the USB-Serial-JTAG,
  or 0 for none) and `mac` (text, the MAC address in eFuse, six bytes in hexadecimal; if not
  given, SimF gives each chip of the circuit its own, from `02:00:00:00:00:01`).

`connect` gives a pin of the model a node of this component; a pin it leaves out
connects to the pin or internal node of the same name. `parameters` gives the model's
parameters: a formula for a number, the name of a text parameter for a text. The model,
its pins and its parameters are checked when an instance is built, with errors in the
file: at the `[[mcu]]` table for a pin, at a parameter's line for a parameter. Most
circuits use the shipped
[`atmega328p`](#atmega328p-microcontroller) or
[`esp32c3`](#esp32c3-microcontroller) instead, on an `X` line or as a subcomponent.

### `chip`

A chip with logic of its own, which is part of SimF (the crate `simf-parts`):

```toml
[[chip]]
name = "lcd"
model = "hd44780"
connect = { db0 = "d0", db1 = "d1" }
parameters = { columns = 16, rows = 2 }
```

`connect` works as an `[[mcu]]`'s; `parameters` are formulas, and each must be given.

| `model` | Pins | `parameters` |
| --- | --- | --- |
| `hd44780` | `vdd`, `gnd`, `vo`, `e`, `rs`, `rw`, `db0` to `db7` | `columns` (1 to 40; 20 at most with 4 rows), `rows` (1, 2 or 4) |
| `pcf8574` | `vdd`, `gnd`, `scl`, `sda`, `a0` to `a2`, `p0` to `p7` | `base`, its address with `a0` to `a2` low: 32 (0x20) or 56 (0x38) |
| `ssd1306` | `vcc`, `gnd`, `scl`, `sda` | `address`: 60 (0x3C) or 61 (0x3D) |
| `ws2812` | `vdd`, `gnd`, `din`, `dout` | `count`, how many lights are in the chain: 1 to 256 |
| `dht11`, `dht22` | `vdd`, `gnd`, `data`; `humidity`, `temperature` | |
| `ds18b20` | `vdd`, `gnd`, `dq`; `temperature` | `serial`, the number in its code: 0 to 2^48 - 1 |
| `ds1307` | `vdd`, `gnd`, `scl`, `sda`, `sqw`; `date`, `time` | |
| `ds3231` | the same, and `temperature` | |
| `bmp280` | `vdd`, `gnd`, `scl`, `sda`, `sdo`; `temperature`, `pressure` | |
| `bme280` | the same, and `humidity` | |
| `mpu6050` | `vdd`, `gnd`, `scl`, `sda`, `ad0`, `int`; `ax`, `ay`, `az`, `temperature`, `gx`, `gy`, `gz` | |
| `hx711` | `vdd`, `gnd`, `sck`, `dout`, `avdd`, `run` (high while it is not in power-down), `ap`, `an`, `bp`, `bn` | `rate`, readings a second: 10 or 80 |
| `ina219` | `vdd`, `gnd`, `scl`, `sda`, `inp`, `inn` | `address`: 64 (0x40) to 79 (0x4F) |
| `max7219` | `vdd`, `gnd`, `din`, `load`, `clk`, `dout` | |
| `tm1637` | `vdd`, `gnd`, `clk`, `dio` | `digits`: 1 to 6 |
| `nec_remote` | `vdd`, `gnd`, `out`; `key` | `address`, sent before each command: 0 to 255 |

The pins after the semicolon are what a sensor feels, as voltages to its `gnd`: 10 mV for each °C
and for each percent of humidity, 1 mV for each hPa, 1 V for each g and 1 mV for each °/s. A clock's are what it is set to: 1 µV for
each step of the numbers YYYYMMDD and HHMMSS; when one changes, the clock takes it. A remote's `key` is
the command of the key held, and 1 more, in volts: 0 V is no key. The file makes
them from its parameters, on nodes of its own:

```toml
[parameters]
temperature = { default = 25, unit = "degC", min = -40, max = 80, live = true, control = "knob" }

[[voltage_source]]
name = "heat"
between = ["t", "gnd"]
value = "temperature / 100"
```

The chip looks at them only when it measures.

The model has the chip's logic, the strength of its outputs and its delays. Pull-ups are parts of
the file, and so is the supply current of the first two; the others take theirs, by what they do.

### `[subcircuit]`: a vendor's model

In place of parts, a component can be a `.subckt` of a model file that a vendor publishes:

```toml
[subcircuit]
file = "UA741.301"
name = "UA741"
pins = ["inp", "inn", "vcc", "vee", "out"]
```

| Key | Required | What it is |
| --- | --- | --- |
| `file` | yes | The model file. It is looked for beside the component file, then next to the netlist, then in the folders above. |
| `name` | yes | The `.subckt` in it. |
| `pins` | yes | For each node of the `.subckt`, in its order, the pin of the component it is, or `0` for ground. |

Such a component has no other parts, nodes or states. The instance gives the same results, with
the same names (`V(x1:6)`, `I(X1:R1)`), as an `X` line of the subcircuit with the file in an
`.include`, but the file is read apart from the netlist: its models and parameters cannot clash
with yours. Of the lines outside the file's subcircuits, only its `.param`, `.func` and
`.model` lines count.

**Place → Add a model file…** and `simf models add` write a component like this for you (see
[Vendors' models](vendor-models.md)).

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

### Digital parts

Digital parts are the event-driven parts of SimF's digital engine, the same as LTspice's
`A` devices (see [Architecture](architecture.md#digital-engine)), but they follow a
supply as a CMOS IC's gates do. The `[logic]` table names it:

```toml
[logic]
supply = "vcc"
ground = "gnd"
tpd = "table(V(vcc, gnd), 2, 45n, 4.5, 9n, 6, 8n)"
tt = "table(V(vcc, gnd), 2, 38n, 4.5, 8n, 6, 6n)"
rhigh = "table(V(vcc, gnd), 2, 100, 4.5, 50, 6, 38.5)"
rlow = "table(V(vcc, gnd), 2, 100, 4.5, 42.5, 6, 28.8)"

[[nand]]
name = "gate1"
inputs = ["a1", "b1"]
output = "y1"
```

- An output switches between `ground` and `supply` through `rlow` and `rhigh`, so its
  load's current flows through those pins, and its levels follow the supply.
- An input reads high from `threshold` of the supply up, and low below it: a fraction of
  `V(supply, ground)`. A supply at or below 0 V makes it read low.
- The thresholds, delays and output resistances are formulas of `V(supply, ground)`,
  sampled at every solution: a change of an output takes the delays and resistances in
  effect when it starts. Thresholds that are not fixed fractions of the supply, such as
  a Schmitt trigger's, are a `table` of it (the `74hc14` file is an example).
- A net that connects only digital pins of parts on the same supply and ground has no
  unknown in the circuit's equations; it is reported as `V(net)`, a fraction of the
  supply. The digital parts of a component report no pin currents: the component's
  current shows in its supply and ground pins.

The keys of `[logic]`, each also a key of any digital part, which then overrides it for
that part:

| Key | Default | What it is |
| --- | --- | --- |
| `supply`, `ground` | required, in `[logic]` only | The pins or nodes the parts follow. |
| `threshold` | 0.5 | Where an input switches, as a fraction of the supply. |
| `hysteresis` | 0 | The width of a Schmitt-trigger input's hysteresis, as a fraction of the supply: it reads high from `threshold + hysteresis/2` up, and low from `threshold − hysteresis/2` down. Any gate may have one. |
| `tpd` | 0 | The propagation delay, as datasheets give it: from the input crossing its threshold to the output crossing the middle of its swing. |
| `tt` | 0 | The transition time, as datasheets give it: the output's rise or fall from 10 % to 90 %. Its ramp over the whole swing takes `tt / 0.8`. |
| `ten` | `tpd` | A tri-state output's enable time, as datasheets give it (tPZH, tPZL): from the enable crossing its threshold to the output, turned on, crossing the middle of its swing. The output turns on then, from the middle of its swing (`[logic]` and `[[tristate]]` only). |
| `tdis` | `ten` | A tri-state output's disable time, as datasheets give it (tPHZ, tPLZ): the output lets go this long after the enable crosses its threshold (`[logic]` and `[[tristate]]` only). |
| `rout` | 1 Ω | The output resistance, high or low. |
| `rhigh`, `rlow` | `rout` | The output resistance when high and when low. |

Each is a formula of the parameters and of `V(supply, ground)`, written with the names
of `[logic]`, and nothing else of the circuit. An analysis starts with the supply at
0 V, before its first solution, so they must give valid values there: thresholds above
0 and below 1 of the supply, delays and a hysteresis not negative, resistances
positive.

A datasheet measures a tri-state's times into a load (TI: 1 kΩ and 50 pF), and its
disable time when the load has moved the output 10 % of the supply: `ten` and `tdis`
include that load, as `tpd` includes the 50 pF.

The parts, each with a `name`:

| Table | Keys | What it is |
| --- | --- | --- |
| `[[buf]]`, `[[inv]]` | `input`, `output` | A buffer, an inverter. |
| `[[and]]`, `[[nand]]`, `[[or]]`, `[[nor]]` | `inputs` (1 to 8), `output` | A gate. |
| `[[xor]]`, `[[xnor]]` | `inputs` (2), `output` | With more inputs, simulators differ on what XOR means (odd parity or exactly one): write an `[[expression]]`. |
| `[[dflop]]` | `d`, `clk`, `pre`, `clr`, `q`, `qbar`, `start_high` | A D flip-flop on the rising edge of CLK, with active-high PRE and CLR (both optional). While both are high it holds; when one is released the other acts. |
| `[[srflop]]` | `s`, `r`, `q`, `qbar`, `start_high` | A set-reset flip-flop; R wins. |
| `[[tristate]]` | `input`, `enable`, `output`, `ten`, `tdis` | The input while the enable is high; floating while it is low, as an open switch (1 TΩ). |
| `[[expression]]` | `inputs` (1 to 8), `output`, `formula` | A logic formula of the inputs, by name (see below). |

An expression's `formula` names its inputs and uses `&` (and), `|` (or), `!` (not),
parentheses, 0 and 1; `!` binds tightest, then `&`, then `|`. SimF turns it into a
truth table, whose output is unknown (X) only when an unknown input changes it:
`formula = "state1 | !pre1_n & !clr1_n"`.

A flip-flop starts with Q low, or high if `start_high` is true. Active-low pins and
falling edges are built in the file, with an `[[inv]]` whose `tpd` and `tt` are 0; the
`74hc74` file is an example. A JK flip-flop is a D flip-flop whose D is an expression
of J, K and its own state, `j & !state | !k & state` (the `74hc73` file).

### `[symbol]`: how a schematic draws it

```toml
[symbol]
pins = [{ name = "a", at = [0, 0] }, { name = "k", at = [0, 4] }]
lines = [[[0, 0], [0, 1.5]], [[-0.7, 2.5], [0.7, 2.5]], [[0, 2.5], [0, 4]]]
polygons = [{ points = [[-0.7, 1.5], [0.7, 1.5], [0, 2.5]], fill = true }]
name = { at = [1.2, 1.5] }
value = { at = [1.2, 2.5] }
```

The schematic editor draws a part with its file's `[symbol]`, and finds its pins
there; without one it draws a box with the pins round it (see
[Symbols](schematics.md#symbols)). The simulation ignores `[symbol]`.

Coordinates are in grid units from the part's position, x to the right and y down,
within ±1000. Pins are on grid points (whole numbers); the drawing may use fractions.

| Key | What it is |
| --- | --- |
| `pins` | Every pin of the component, once, each `{ name, at = [x, y] }`, two never at the same point; `label` is what is written next to it when `pin_labels` is true (its name otherwise). |
| `lines` | Lines through two points or more: `[[x, y], [x, y], ...]`. |
| `polygons` | Closed outlines of three points or more, `{ points = [...] }`; `fill = true` fills them, and then they must be convex (split a concave shape into convex ones). |
| `circles` | `{ center = [x, y], radius = r }`, `fill = true` to fill. |
| `arcs` | `{ center, radius, from, to }`: from the angle `from` counter-clockwise to `to`, in degrees from the right, as seen on the sheet. |
| `texts` | `{ at, text }`; or `{ at, from, word }`, the word number `word` (from 1) of the text parameter `from`, which each part may give its own (a keypad's `labels`). With `size` (its height in grid units, 0.8) and `align` (`"left"`, `"center"`, the default, or `"right"`). Texts stay upright however the part is turned, but centred words (two letters or more) run upwards on a part on its side. |
| `name`, `value` | Where the part's name and its value (a component's title) are written: `{ at = [x, y] }`, with `align` (`"left"` by default). Of two centred ones the name is always the upper. When both are over or under the drawing, they go to its right on a part turned on its side. |
| `pin_labels` | Whether each pin's label is written inside, next to the pin (false). |
| `controls` | Where the part is worked in a live run, one area per live parameter: `{ parameter, from = [x, y], to = [x, y] }`, the box between two opposite corners (differing in x and in y). Each names a live parameter of the component, once, and every live parameter has one (or none has). A part with `controls` is worked only on its areas, which the window outlines in cyan (filled while pressed); without, the whole part works its first live parameter. The DevKit's RST and BOOT are two such areas. A joystick's pad has two parameters with `control = "stick"`: `{ parameter, vertical, from, to }`, `parameter` from left to right and `vertical` from the bottom to the top; it is a circle in the middle of the box. Not in an element's symbol file. |
| `moves` | What moves with a parameter that goes from 0 to 1 (`min = 0`, `max = 1`): `{ parameter, lines, polygons, circles }`, drawn where they are at 0, and either `by = [x, y]`, how far they go, or `turn`, in degrees counter-clockwise, with `around = [x, y]`. A button's bar and a switch's blade are such. The window moves them in 0.08 s; a part whose setting is 1 is drawn so before Play too. |

The built-in elements' symbols are files of their own in `library/symbols`, with
`format = 1` and a `[symbol]` table.

### `[glow]`, `[serial]` and `[instrument]`: for a schematic editor

Three tables tell the window what a part is; the simulation ignores them.

```toml
[glow]
pin = "a"
full = "irated"
color = "#e8231e"

[serial]
pin = "d0"
r = "1k"
```

A bare chip's table adds `only_if_free = true` (the `atmega328p`'s: `pin = "pd0"`).

| Table | Key | What it is |
| --- | --- | --- |
| `[glow]` | `pin` | The pin whose current into the part lights it. |
| | `full` | The current at which it is fully lit: the name of a number parameter whose default is a plain value above 0 (an instance may give another), or a value such as `"20m"`. |
| | `color` | Its light's colour, `"#rrggbb"`; or one for each choice of a parameter with `choices`: `{ by = "color", red = "#e8231e", green = "#5cd62b" }`, with every choice. |
| `[serial]` | `pin` | The pin the part's serial line drives: the chip's receive pin. |
| | `r` | The resistance between the line and the pin, a plain value above 0, such as `"1k"`. |
| | `v` | Optional, `"5"` at first: the line's high level in volts, a plain value above 0 (`"3.3"` for the ESP32-C3 and its DevKit). |
| | `only_if_free` | Optional, `false` at first. `true`: the line is there only while nothing else is wired to `pin` (a USB-serial adapter clipped onto a bare chip); `false`: always (a board's USB chip, soldered to its pin). |
| | `channel` | Optional, `"USART0"` at first: the chip's serial line that `pin` receives on, as the chip's events name it (`"UART0"` for the ESP32-C3, whose pane has a tab per line). Of several chips, the one whose receive pin (PD0, GPIO20) is on `pin`. |
| | `baud` | Optional, 9600 at first: the Serial monitor's baud for that line until the user picks another (115200 for the ESP32, the ESP32-C3 and their boards). A whole number above 0. |

A part with `[glow]` glows with the average current into its pin (see
[Glowing LEDs](gui-live.md#glowing-leds)); every run of a schematic records that
current. A part with `[serial]` gets a serial line in a live run, which the
[Serial monitor](gui-live.md#serial-monitor) types into. Each key is required but
`v`, `only_if_free`, `channel` and `baud`, a pin must be one of the component's, and any
other key is an error.

`[instrument]` makes the part a [meter](gui-instruments.md#meters), an
[oscilloscope](gui-instruments.md#oscilloscope) or a
[signal generator](gui-instruments.md#signal-generator): the window shows its reading
on its face, or a front panel. The parts of the file are what the instrument puts in the
circuit (nothing, a resistor, a 0 V source), so the same file runs in the command line.

```toml
[instrument]
kind = "ammeter"
mode = "dc"
sense = "sense"
window = "window"
display = [[1.5, 0.5], [6.5, 2.5]]
```

| Key | What it is |
| --- | --- |
| `kind` | `"voltmeter"`, `"ammeter"`, `"oscilloscope"` or `"generator"` (below). |
| `mode` | `"dc"`: the mean over the window; `"ac"`: the RMS of what is left once the mean is taken away. |
| `plus`, `minus` | A voltmeter's two pins: it reads V(plus) − V(minus). Two different pins; an ammeter has neither. |
| `sense` | An ammeter's `[[voltage_source]]`, whose current it reads: in at its first node, out at its second. It may not have a `when`; a voltmeter has none. |
| `window` | The number parameter that holds the time each reading is taken over; its default is a plain value above 0. |
| `display` | Where the reading (or a scope's small screen) is drawn on the symbol: the box `[[left, top], [right, bottom]]`, in grid units, with right > left and bottom > top. |

An oscilloscope has its own `kind` and one more key, and none of a meter's (`mode`,
`plus`, `minus`, `sense`, `window`):

```toml
[instrument]
kind = "oscilloscope"
channels = ["a", "b", "c", "d"]
display = [[2.5, 0.5], [9.5, 4.5]]
```

| Key | What it is |
| --- | --- |
| `channels` | Its channel pins, 1 to 4 different pins of the component, in order: channel A, B, C, D. Each reads the voltage of its pin against ground. |

A channel pin may be left unconnected: the schematic gives it a net of its own, as any
lone pin, but no "not connected" warning. The shipped oscilloscope has no parts, so it
puts nothing in the circuit.

A signal generator has its own `kind` and two more keys, and none of a meter's or a
scope's:

```toml
[instrument]
kind = "generator"
source = "out"
output = "output"
display = [[0.5, 0.5], [8.5, 4.5]]
```

| Key | What it is |
| --- | --- |
| `source` | The `[[generator]]` its panel drives. It may not have a `when`. |
| `output` | The parameter its OUTPUT key flips: a live parameter from 0 to 1, which the file uses to open the output (as the shipped generator's relay does). |

The panel sets the parameters of the generator's values by name (`shape`, `frequency`,
`amplitude`, `offset`, `duty`, `symmetry`), in the units the shipped file gives them
(duty and symmetry in %).

A component with `[instrument]` needs a `[symbol]`. Each mistake is refused at its
line.

### `[[lamp]]`: lights on the symbol

A board's own LEDs, drawn as small round lights on its symbol (as the Serial
monitor's RX and TX lights), are lamps: the window lights them from the voltages of a
live run; the simulation ignores them, and puts nothing in the circuit for them.

```toml
[[lamp]]
name = "power"
at = [4.2, 2]
label = "PWR"
between = ["v5", "gnd"]
above = 4
color = "#e8231e"

[[lamp]]
name = "rgb"
at = [7.2, 2]
label = "RGB"
between = ["io8", "gnd"]
above = 1.65
decode = "sk68xx"
```

| Key | What it is |
| --- | --- |
| `name` | Its name, once in the file. |
| `at` | Its centre on the symbol, in grid units. |
| `label` | The text written beside it (may be empty). |
| `between` | Two different pins of the component: the lamp reads the voltage of the first against the second (a pin wired to nothing reads its own net; ground is 0 V). |
| `above` | A voltage, such as `4` or `"2.5"`: the level the voltage is compared with. |
| `color` | `"#rrggbb"`: the lamp is lit in that colour while the voltage is above `above`. |
| `decode` | `"sk68xx"`: in place of `color`, the lamp shows the colour an SK68XX addressable LED's data on the pin sets: each high (above `above`) shorter than 0.51 µs is a 0, one up to 1.0 µs a 1, 24 bits (green, red, blue, most significant first) make the colour, and a low of 80 µs or more shows it; a longer high spoils the frame up to the next low of 80 µs (one before the frame's first bit is the line idling high). The timings are the SK68XXMINI-HS's (Rev. 04: a 0 is 0.2 to 0.4 µs, a 1 0.62 to 1.0 µs; 0.51 µs is halfway between), see `library/components/datasheets.md`. The colour is drawn at full brightness (its hue kept); black is dark. |

One of `color` and `decode`; each other mistake (no `[symbol]`, a pin the component
has not, a name twice) is refused at its line. Before a live run, a lamp is dark.

### `[lights]`: shapes that light up

A display's segments: shapes on the component's `[symbol]`, each lit by the current of its
own diode. The simulation ignores the table.

```toml
[lights]
full = "irated"
color = { by = "color", red = "#ff3b1f", green = "#5cd62b" }
shapes = [
  { name = "a", diodes = ["d_a"], points = [[3, 1], [5, 1], [5, 2], [3, 2]] },
  { name = "dp", diodes = ["d_dp"], center = [6, 7], radius = 0.3 },
]
```

| Key | What it is |
| --- | --- |
| `full` | The average current at which a shape is fully lit, as `[glow]`'s. |
| `color` | Their light's colour, as `[glow]`'s. |
| `shapes` | Each shape: its `name`; `diodes`, the `[[diode]]`s of the file that light it (the currents of those the instance has are added: a `when` may choose among them); and `points`, the corners of a convex shape in order, or `center` and `radius`, in the symbol's grid. With `colors`, one for each of `diodes`, the shape shows the mix of their lights instead of `color`: `["#ff0000", "#00ff00", "#0000ff"]` for an RGB LED. |

In a live run a shape shines by its diodes' average current over the last 20 ms, as a
glowing part does (see [Glowing LEDs](gui-live.md#glowing-leds)).

### `[shaft]`: a part of the symbol that turns

A motor's shaft or a servo's arm, turned in a live run by a voltage inside the component.
The simulation ignores the table.

```toml
[shaft]
speed = "speed"
center = [0, 2.7]
polygons = [[[-0.28, 3], [0, 1.5], [0.28, 3]]]
reading = [2.6, 4.7]
```

| Key | What it is |
| --- | --- |
| `speed` or `angle` | One of the two: the internal node (one of `nodes`) whose voltage to ground is the speed in turns a minute, or the angle in degrees. |
| `clockwise` | Optional, `true` at first: which way a positive speed or angle turns it, as seen on the symbol. |
| `center` | The point it turns about. |
| `polygons` | What is drawn of it, as it stands at 0 degrees: convex shapes, each its corners in order. |
| `reading` | Where the speed or the angle is written, from that point to the right. |

### `[sound]`: a part that sounds

A buzzer's sound, shown in a live run as waves beside its symbol and its frequency. Nothing is
heard, and the simulation ignores the table.

```toml
[sound]
frequency = "hertz"
at = [2.2, 2]
reading = [4.4, 2]
```

| Key | What it is |
| --- | --- |
| `frequency` | The internal node (one of `nodes`) whose voltage to ground is the frequency in Hz, 1 V for each; 0 is silence. |
| `at` | Where the waves come from. |
| `reading` | Where the frequency is written, from that point to the right. |

### `[screen]`: where a display's dots are

What a `[[chip]]` with a display shows, drawn on the symbol in a live run. The simulation ignores
the table.

```toml
[screen]
chip = "lcd"
area = [[0.5, 2.5], [14.5, 5.5]]
color = "#101010"
```

| Key | What it is |
| --- | --- |
| `chip` | The name of the `[[chip]]`; one in a subcomponent is `subcomponent:chip`. |
| `area` | The left top and the right bottom corners of the place for its characters or its dots, in the symbol's grid. They are drawn in its middle, as large as fits with every dot a whole number of pixels, so that all look alike. |
| `color` | The dots' colour, as a light's (see `[glow]`). |

Give the light behind it with [`[lights]`](#lights-shapes-that-light-up).

A display of dots (`ssd1306`) makes its own light: the whole `area` is a dark glass, with the lit
dots on it.

### `[pixels]`: lights of any colour

The lights of a `[[chip]]` that has them, drawn on the symbol in a live run: `ws2812`, in the colours
the program sets, or `max7219` and `tm1637`, whose lights have the one `color` of the table. The simulation ignores the table. A component has this or a `[screen]`, not
both.

```toml
[pixels]
chip = "leds"
size = 1.2
places = [[4, 1], [5.6, 1]]
```

| Key | What it is |
| --- | --- |
| `chip` | The name of the `[[chip]]`; one in a subcomponent is `subcomponent:chip`. |
| `places` | The middle of each light, `[x, y]`, in the order of the data; `[x, y, degrees]` turns its square, counter-clockwise, as the lights of a ring are: as many as the chip's `count` (checked for a chip of the component itself, not for a subcomponent's). `[x, y, degrees, width, height]` makes it a bar, as a digit's segments are. |
| `size` | The side of the square that each is, in grid units. Not needed when every place has its own width and height. |
| `lights` | Optional: which of the chip's lights each place shows, from 0; one light may be in several places. Without it, they go in order. A `max7219` has 64, 0 to 7 its digit 0 from bit 7 to bit 0; a `tm1637` has 8 for each digit: segments A to G, then the point. |
| `color` | The colour of lights that have only one, as `[glow]`'s. |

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
| digital parts' `start_high` | parameters |
| digital parts' `threshold`, `hysteresis`, `tpd`, `tt`, `ten`, `tdis`, `rout`, `rhigh` and `rlow` | parameters and `V(supply, ground)` |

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
  circuit has no operating point (see below), and a transient starts it from power-on.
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
point: at DC its capacitor would charge and discharge for ever. Its transient starts
from power-on, as a real circuit does when it is switched on: every node at 0 V (the
capacitors empty), the states at their initial values, then the supply rises in the
first step and the rules fire as their conditions become true. A warning names the
rules that kept firing. `.op`, `.dc` and `.ac` need an operating point, so for such a
circuit they stop with that error. To start the transient from another state, give it:
`.ic V(c)=2` on the timing capacitor holds it there for an operating point, if the
circuit then has one.

## Building a logic IC

A logic IC is a component file whose parts are digital parts on its supply pins (every
key is in [Digital parts](#digital-parts)). This section builds the 74HC00, four
2-input NAND gates, from its datasheet, then shows how the shipped flip-flops,
registers and decoder get each of their delays right.

### From the datasheet to the file

Start with the pins, in the order of the IC's pin numbers, with the supply and the
ground among them, so that an `X` line reads like the pinout:

```toml
format = 1

[component]
name = "74hc00"
description = "Quadruple 2-input NAND gates, high-speed CMOS (2 V to 6 V)"
pins = ["a1", "b1", "y1", "a2", "b2", "y2", "gnd", "y3", "a3", "b3", "y4", "a4", "b4", "vcc"]
```

`[logic]` holds what the gates share, from the datasheet's tables at 25 °C. A CMOS
datasheet gives typical values at 2, 4.5 and 6 V; `table(V(vcc, gnd), ...)` goes
through them, in straight lines between them, and keeps the end values beyond. From
TI's SN74HC00:

| Datasheet value | 2 V | 4.5 V | 6 V | Key |
| --- | --- | --- | --- | --- |
| tpd, typical | 45 ns | 9 ns | 8 ns | `tpd` |
| tt, typical | 38 ns | 8 ns | 6 ns | `tt` |
| VOH, typical | 1.998 V at −20 µA | 4.3 V at −4 mA | 5.8 V at −5.2 mA | `rhigh` = (VCC − VOH) / IOH |
| VOL, typical | 0.002 V at 20 µA | 0.17 V at 4 mA | 0.15 V at 5.2 mA | `rlow` = VOL / IOL |
| VIH min, VIL max | 1.5 V, 0.5 V | 3.15 V, 1.35 V | 4.2 V, 1.8 V | `threshold` = 0.5, midway at all three |

```toml
[logic]
supply = "vcc"
ground = "gnd"
threshold = 0.5
tpd = "table(V(vcc, gnd), 2, 45n, 4.5, 9n, 6, 8n)"
tt = "table(V(vcc, gnd), 2, 38n, 4.5, 8n, 6, 6n)"
# From VOH and VOL at their test currents.
rhigh = "table(V(vcc, gnd), 2, (2 - 1.998) / 20u, 4.5, (4.5 - 4.3) / 4m, 6, (6 - 5.8) / 5.2m)"
rlow = "table(V(vcc, gnd), 2, 0.002 / 20u, 4.5, 0.17 / 4m, 6, 0.15 / 5.2m)"
```

Then one part per gate, `gate1` to `gate4`:

```toml
[[nand]]
name = "gate1"
inputs = ["a1", "b1"]
output = "y1"
```

Write the datasheet's name and revision, and the values you typed, in a comment at the
top of the file, so that a later revision can be compared; the shipped files do, and
`library/components/datasheets.md` lists them all. Then use it: a gate as an inverter
(one input on VCC), lighting a 1 kΩ load, with the other gates' inputs on ground:

```text
* A gate of a 74HC00, as an inverter, lighting a 1k load
VCC vcc 0 5
X1 0 vcc y 0 0 y2 0 y3 0 0 y4 0 0 vcc 74hc00
R1 y 0 1k
.op
```

```text
Operating point
  V(vcc)  5 V
  V(y)    4.77941 V
  V(y2)   5 V
  V(y3)   5 V
  V(y4)   5 V
  I(VCC)  -4.77941 mA
  I(R1)   4.77941 mA
```

At 5 V, between the datasheet's supplies, `rhigh` is 46.2 Ω, and the load's current
comes out of the VCC pin, as it does from a real IC. With `VIN in 0 PWL(0 0 100n 0
101n 5)` on the first input and `.tran 0 200n`, `y` crosses 2.5 V 8.67 ns after `in`
does, and falls from 90 % to 10 % in 7.33 ns: the datasheet's values at 4.5 V and
6 V, interpolated. The datasheet measures them into a 50 pF test load, which the timing
includes: a capacitor added on an output slows it further, through its resistance.

### How the supply is followed

- The levels, thresholds, delays and resistances follow `V(vcc, gnd)` as SimF solves
  the circuit: a supply that steps moves a high output with it at once, and the next
  change of an output takes the delays in effect when it starts. Below 2 V and above
  6 V, the tables keep the values at 2 V and 6 V; a supply at or below 0 V makes every
  input read low, as an unpowered IC's.
- Gates that drive each other on the same supply and ground, inside one IC or between
  ICs on the same rails, share digital nets, which add no unknown to the circuit's
  equations. A 74HC output into an `A` device, which has no supply, is an analog node
  with a bridge.
- A Schmitt trigger's thresholds are not fixed fractions of the supply: make
  `threshold` and `hysteresis` tables too (the `74hc14` file).

### Flip-flops, registers and decoders

A datasheet gives a delay for each path through a part: clock to output, clear to
output, enable to output. The shipped files get each one right with one pattern:

1. **The inside works at once.** Flip-flops, and the gates and expressions that feed
   them, have `tpd = 0` and `tt = 0`.
2. **The outputs carry the delay**, that of `[logic]`: one `[[buf]]`, `[[inv]]`,
   `[[tristate]]` or `[[expression]]` per output pin, with the fastest path's delay and
   the datasheet's transition time.
3. **A slower input adds the difference**, through a `[[buf]]` or `[[inv]]` whose
   `tpd` is it and whose `tt` is 0. The 74HC164's clear reaches the outputs in 140 ns
   at 2 V, where its clock takes 115 ns:

   ```toml
   [[inv]]
   name = "clear_in"
   input = "clr_n"
   output = "clear"
   # CLR̅ to any Q, less CLK to any Q.
   tpd = "table(V(vcc, gnd), 2, 140n - 115n, 4.5, 28n - 23n, 6, 24n - 20n)"
   tt = 0
   ```

The building blocks of the shipped parts:

| What | How | Example |
| --- | --- | --- |
| An active-low pin, a falling edge | An `[[inv]]` with no delay in front of it | `74hc74`, `74hc73` |
| Both outputs high while PRE̅ and CLR̅ are low | Q and Q̅ as expressions of the flip-flop's state: `state \| !pre_n & !clr_n` and `!state \| !pre_n & !clr_n` | `74hc74` |
| A JK flip-flop | A D flip-flop whose D is `j & !state \| !k & state` | `74hc73` |
| A shift register | D flip-flops on one clock, each D the stage before | `74hc164` |
| An asynchronous parallel load | Each flip-flop's PRE from `load & x` and CLR from `load & !x` | `74hc165` |
| A storage register and tri-state outputs | Flip-flops on a second clock, each D a stage of the first; `[[tristate]]` outputs | `74hc595` |
| A latch | An SR flip-flop set by `gate & d` and reset by `gate & !d` | `74hc4511` |
| A decoder | One `[[expression]]` per output, of up to 8 inputs | `74hc4511` |

Flip-flops on one clock all read their D at its edge, before any of them changes,
even with no delay: SimF handles what happens at one instant in the order it was
scheduled. A chain of them shifts one stage per edge, and a storage register whose
clock is tied to the shift register's takes what it held before the edge, as the
74HC595's datasheet says.

What the pattern does not model: setup and hold times (data is read as the clock
crosses its threshold, so a change at that very instant is a race), and the inputs that
add a difference are inertial, so a pulse shorter than it does not get through them.

Check a part as the shipped ones are (`crates/simf-netlist/tests/logic_ics.rs`): drive
each input with a `PWL` source and compare every output with the function table, then
measure each path's delay where the output crosses half the supply, at 2, 4.5 and
6 V.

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
against the equation it models (`crates/simf-netlist/tests/shipped_components.rs`), the logic
ICs against their datasheets (`crates/simf-netlist/tests/logic_ics.rs`), and the
ATmega328P by the netlist tests (`crates/simf-netlist/tests/mcu.rs`).

The 74HC logic ICs, each detailed below, with typical values at 25 °C from the
datasheet named (`library/components/datasheets.md` links each one and lists every
value):

| Component | What it is | Values from |
| --- | --- | --- |
| `74hc00` | quadruple 2-input NAND | TI SN74HC00 |
| `74hc02` | quadruple 2-input NOR | TI SN74HC02 |
| `74hc04` | hex inverters | TI SN74HC04 |
| `74hc08` | quadruple 2-input AND | TI SN74HC08 |
| `74hc10` | triple 3-input NAND | TI SN74HC10 |
| `74hc11` | triple 3-input AND | TI SN74HC11 |
| `74hc14` | hex Schmitt-trigger inverters | TI SN74HC14 |
| `74hc20` | dual 4-input NAND | TI SN74HC20 |
| `74hc21` | dual 4-input AND | TI SN74HC21 |
| `74hc27` | triple 3-input NOR | TI SN74HC27 |
| `74hc30` | 8-input NAND | TI CD74HC30 |
| `74hc32` | quadruple 2-input OR | TI SN74HC32 |
| `74hc86` | quadruple 2-input XOR | TI SN74HC86 |
| `74hc132` | quadruple 2-input Schmitt-trigger NAND | TI SN74HC132 |
| `74hc4002` | dual 4-input NOR | Nexperia 74HC4002 |
| `74hc4075` | triple 3-input OR | Nexperia 74HC4075 |
| `74hc125` | quadruple tri-state buffers, enabled by a low OE̅ | TI SN74HC125 |
| `74hc126` | quadruple tri-state buffers, enabled by a high OE | TI SN74HC126 |
| `74hc244` | octal tri-state buffers in two groups of four | TI SN74HC244 |
| `74hc74` | dual D flip-flops with preset and clear | TI SN74HC74 |
| `74hc73` | dual JK flip-flops with reset, falling edge | Nexperia 74HC73 |
| `74hc107` | dual JK flip-flops with reset, falling edge | Nexperia 74HC107 |
| `74hc112` | dual JK flip-flops with preset and clear, falling edge | TI SN74HC112 |
| `74hc164` | 8-bit serial-in, parallel-out shift register | TI SN74HC164 |
| `74hc165` | 8-bit parallel-load shift register | TI SN74HC165 |
| `74hc595` | 8-bit shift register with a storage register and tri-state outputs | TI SN74HC595 |
| `74hc4511` | BCD to 7-segment latch, decoder and driver | Nexperia 74HC4511 |

### `74hc00`: quadruple 2-input NAND gates

`X1 1a 1b 1y 2a 2b 2y gnd 3y 3a 3b 4y 4a 4b vcc 74hc00`

The pins are in the order of the IC's pin numbers. Typical values at 25 °C from TI's
SN74HC00 datasheet (SCLS181H), interpolated between 2, 4.5 and 6 V: tpd 45, 9 and 8 ns;
transition time 38, 8 and 6 ns; output resistances from VOH and VOL at their test
currents. The inputs switch at half the supply. `library/components/datasheets.md`
links the datasheet and lists every value and where it comes from.

Checked at 2, 4.5 and 6 V: tpd and the transition time within 1 % of the datasheet's,
both ways; VOH and VOL within 0.1 % at the datasheet's currents; the switching point
between VIL and VIH; a high output that follows a supply stepping from 4.5 to 6 V.

### `74hc74`: dual D flip-flops with preset and clear

`X1 1clr 1d 1clk 1pre 1q 1qbar gnd 2qbar 2q 2pre 2clk 2d 2clr vcc 74hc74`

PRE̅ and CLR̅ are active low. Typical values from TI's SN74HC74 datasheet (SCLS094F):
tpd from CLK, PRE̅ or CLR̅ 70, 20 and 15 ns; transition time 28, 8 and 6 ns; output
levels as the 74HC00's. Each flip-flop is a D flip-flop with no delay, followed by two
logic expressions that carry the delay and make both outputs high while PRE̅ and CLR̅
are both low, as the datasheet's function table says. When both are released at once,
Q keeps what it had. Both flip-flops start with Q low. Setup and hold times, minimum
pulse widths and the maximum clock frequency are not modeled.

Checked: every row of the function table, with PRE̅ and CLR̅ both low from Q high and
from Q low; the delays from CLK, PRE̅ and CLR̅ and the transition time within 1 % at 2,
4.5 and 6 V; VOH and VOL at the datasheet's currents.

### The other 74HC gates

| Component | What it is | Pins, in IC order | tpd at 2, 4.5, 6 V | tt |
| --- | --- | --- | --- | --- |
| `74hc02` | quadruple 2-input NOR | `1y 1a 1b 2y 2a 2b gnd 3a 3b 3y 4a 4b 4y vcc` | 45, 9, 8 ns | 38, 8, 6 ns |
| `74hc04` | hex inverters | `1a 1y 2a 2y 3a 3y gnd 4y 4a 5y 5a 6y 6a vcc` | 45, 9, 8 ns | 38, 8, 6 ns |
| `74hc08` | quadruple 2-input AND | `1a 1b 1y 2a 2b 2y gnd 3y 3a 3b 4y 4a 4b vcc` | 50, 10, 8 ns | 38, 8, 6 ns |
| `74hc10` | triple 3-input NAND | `1a 1b 2a 2b 2c 2y gnd 3y 3a 3b 3c 1y 1c vcc` | 35, 10, 9 ns | 23, 6, 5 ns |
| `74hc11` | triple 3-input AND | as the `74hc10` | 35, 10, 8 ns | 25, 7, 5 ns |
| `74hc20` | dual 4-input NAND | `1a 1b nc 1c 1d 1y gnd 2y 2a 2b nc 2c 2d vcc` | 45, 14, 11 ns | 27, 9, 7 ns |
| `74hc21` | dual 4-input AND | as the `74hc20` | 44, 14, 11 ns | 29, 10, 8 ns |
| `74hc27` | triple 3-input NOR | as the `74hc10` | 35, 10, 9 ns | 27, 7, 6 ns |
| `74hc30` | 8-input NAND | `a b c d e f gnd y nc nc g h nc vcc` | 45, 9, 8 ns | 38, 8, 6 ns |
| `74hc32` | quadruple 2-input OR | as the `74hc08` | 50, 10, 8 ns | 38, 8, 6 ns |
| `74hc86` | quadruple 2-input XOR | as the `74hc08` | 40, 12, 10 ns | 28, 8, 6 ns |
| `74hc4002` | dual 4-input NOR | `1y 1a 1b 1c 1d nc gnd nc 2a 2b 2c 2d 2y vcc` | 30, 11, 9 ns | 19, 7, 6 ns |
| `74hc4075` | triple 3-input OR | `2a 2b 1a 1b 1c 1y gnd 2c 2y 3y 3a 3b 3c vcc` | 28, 10, 8 ns | 19, 7, 6 ns |

A pin marked `nc` is not connected inside: whatever it is wired to, nothing happens.
The values are typical at 25 °C, from TI's datasheets, except the 74HC4002's and
74HC4075's, from Nexperia's: TI's CD74HC4002 and CD74HC4075 give only maximums.
`library/components/datasheets.md` lists each document, its revision and every value.
The outputs' resistances come from VOH and VOL at the datasheets' currents: 4.3 and
0.17 V at 4 mA (4.5 V), 5.8 and 0.15 V at 5.2 mA (6 V) for TI's; Nexperia's 4.32 and
0.15 V, 5.81 and 0.16 V. At 2 V, Nexperia rounds VOH and VOL at 20 µA to 2.0 V and 0 V,
so those files take TI's 1.998 and 0.002 V there. The inputs switch at half the
supply.

Checked for each: every row of every gate's function table (the inputs driven by a
counter); tpd and the transition time within 1 % at 2, 4.5 and 6 V, both ways; VOH and
VOL within 0.1 % at the datasheet's currents.

### `74hc14` and `74hc132`: Schmitt triggers

`X1 1a 1y 2a 2y 3a 3y gnd 4y 4a 5y 5a 6y 6a vcc 74hc14` (hex inverters)

`X1 1a 1b 1y 2a 2b 2y gnd 3y 3a 3b 4y 4a 4b vcc 74hc132` (quadruple 2-input NAND)

Typical values from TI's SN74HC14 and SN74HC132 datasheets: tpd 55, 12 and 11 ns for
the 74HC14 and 60, 18 and 14 ns for the 74HC132; transition time 38, 8 and 6 ns and
28, 8 and 6 ns. Their inputs read high from VT+ up and low from VT− down: 1.2 and
0.6 V at 2 V, 2.5 and 1.6 V at 4.5 V, 3.3 and 2.0 V at 6 V. These are not fixed
fractions of the supply, so `threshold` and `hysteresis` are tables of it. A delay
counts from the input crossing its trip point.

Checked: as the other gates, and VT+ and VT− within 0.5 % at 2, 4.5 and 6 V (a DC
sweep up and back down).

### `74hc125`, `74hc126` and `74hc244`: tri-state buffers

`X1 1oe 1a 1y 2oe 2a 2y gnd 3y 3a 3oe 4y 4a 4oe vcc 74hc125` (enabled by a low OE̅)

`X1 1oe 1a 1y 2oe 2a 2y gnd 3y 3a 3oe 4y 4a 4oe vcc 74hc126` (enabled by a high OE)

`X1 1oe 1a1 2y4 1a2 2y3 1a3 2y2 1a4 2y1 gnd 2a1 1y4 2a2 1y3 2a3 1y2 2a4 1y1 2oe vcc 74hc244`

The 74HC244 is two groups of four buffers, each enabled by its group's OE̅ low. A
disabled output floats (1 TΩ). Typical values from TI's datasheets, into 50 pF:

| | tpd | ten | tdis | tt |
| --- | --- | --- | --- | --- |
| `74hc125`, `74hc126` | 47, 14, 11 ns | 57, 16, 12 ns | 35, 17, 15 ns | 28, 8, 6 ns |
| `74hc244` | 40, 13, 11 ns | 75, 15, 13 ns | 75, 15, 13 ns | 28, 8, 6 ns |

Their outputs drive more current: VOH and VOL are given at 6 mA (4.5 V) and 7.8 mA
(6 V). The output's leakage while disabled is not modeled.

Checked: every row of the function table, each input pin on a bit of its own; tpd and
the transition time; ten and tdis as the datasheet measures them, high and low, within
1 %; VOH and VOL.

### `74hc73`, `74hc107` and `74hc112`: JK flip-flops

`X1 1cp 1r 1k vcc 2cp 2r 2j 2qbar 2q 2k gnd 1q 1qbar 1j 74hc73`

`X1 1j 1qbar 1q 1k 2q 2qbar gnd 2j 2cp 2r 2k 1cp 1r vcc 74hc107`

`X1 1clk 1k 1j 1pre 1q 1qbar 2qbar gnd 2q 2pre 2j 2k 2clk 2clr 1clr vcc 74hc112`

Dual JK flip-flops that change on the clock's falling edge: J and K high toggle, J
high sets, K high resets, both low hold. The 74HC73 and 74HC107 have an active-low
reset R̅ (the same flip-flops, with other pins; the 74HC73 has VCC on pin 4 and GND on
pin 11); the 74HC112 has PRE̅ and CLR̅, and both outputs high while both are low, as
the 74HC74. Typical values:

| | Clock to Q | R̅, PRE̅ or CLR̅ to Q | tt | From |
| --- | --- | --- | --- | --- |
| `74hc73` | 52, 19, 15 ns | 50, 18, 14 ns | 19, 7, 6 ns | Nexperia 74HC73 |
| `74hc107` | 52, 19, 15 ns | 52, 19, 15 ns | 19, 7, 6 ns | Nexperia 74HC107 |
| `74hc112` | 56, 16, 13 ns | 54, 16, 13 ns | 29, 9, 8 ns | TI SN74HC112 |

Each flip-flop is a D flip-flop with no delay whose D is the next state, an expression
of J, K and its state; the outputs carry the delay from the asynchronous inputs, and
the clock's inverter adds the difference where the clock's delay is longer. Both
flip-flops start with Q low. Setup and hold times, pulse widths, the recovery time and
the maximum clock frequency are not modeled, nor the hysteresis the 74HC73's and
74HC107's clock inputs have (their datasheets give no values).

Checked: hold, set, reset and toggle on falling edges, no change on a rising edge, the
asynchronous inputs (and, on the 74HC112, both low and their release); both delays and
the transition time within 1 % at 2, 4.5 and 6 V; VOH and VOL.

### `74hc164`, `74hc165` and `74hc595`: shift registers

`X1 a b qa qb qc qd gnd clk clr_n qe qf qg qh vcc 74hc164`

`X1 sh_ld_n clk e f g h qh_n gnd qh ser a b c d clk_inh vcc 74hc165`

`X1 qb qc qd qe qf qg qh gnd qh_prime srclr_n srclk rclk oe_n ser qa vcc 74hc595`

Eight-bit shift registers that shift on the clock's rising edge:

- **74HC164**, serial in, parallel out: A·B enters QA, each output takes the one before,
  and CLR̅ low clears them all at once.
- **74HC165**, parallel in, serial out: SH/LD̅ low loads A to H at once, whatever the
  clock; high, SER enters A and QH (with Q̅H) gives H. CLK and CLK INH are ORed: either
  high holds the register, and either clocks it while the other is low.
- **74HC595**, serial in, with a storage register: SRCLK shifts SER in, and QH′ gives the
  last stage, for the next IC of a chain; RCLK copies the shift register into the
  storage register, whose outputs QA to QH are tri-state, enabled by OE̅ low. SRCLR̅
  clears the shift register only. With SRCLK and RCLK tied together, the storage
  register is a clock behind.

Typical values from TI's datasheets, into 50 pF:

| | Clock to Q | Clear or load to Q | ten, tdis | tt |
| --- | --- | --- | --- | --- |
| `74hc164` | 115, 23, 20 ns | CLR̅: 140, 28, 24 ns | | 38, 8, 6 ns |
| `74hc165` | 75, 15, 13 ns (also H to QH) | SH/LD̅: 80, 20, 16 ns | | 38, 8, 6 ns |
| `74hc595` | 50, 17, 14 ns (SRCLK to QH′, RCLK to QA–QH) | SRCLR̅ to QH′: 51, 18, 15 ns | 40, 15, 13 ns; 42, 23, 20 ns | 28, 8, 6 ns |

The 74HC595's QA–QH drive as the bus buffers (VOH and VOL at 6 and 7.8 mA); its QH′ and
the other two's outputs as the 74HC00's. Each register is D flip-flops with no delay,
built as its logic diagram; the outputs carry the clock's delay, and the clear or the
load adds the difference through its inverter. The registers start cleared. Data is read
as the clock crosses its threshold: setup and hold times, pulse widths and the maximum
clock frequency are not modeled.

Checked, from timing diagrams against a model of each function table: shifting, the
gated serial input, clearing, loading (with H changing during the load), the clock
inhibit and CLK INH clocking, storing, OE̅, and the storage register a clock behind with
the clocks tied; every delay of the table above and the transition time within 1 % at 2,
4.5 and 6 V; VOH and VOL.

### `74hc4511`: BCD to 7-segment latch, decoder and driver

`X1 d1 d2 lt_n bi_n le_n d3 d0 gnd e d c b a g f vcc 74hc4511`

Drives a common-cathode 7-segment display: the code on D3–D0 lights segments a to g for
the digits 0 to 9 (6 and 9 without their tails), and codes 10 to 15 light nothing. LT̅
low lights every segment; else BI̅ low blanks them. LE̅ low lets the code through its
latches, and its rising edge stores it; LT̅ and BI̅ still act on a stored code. The data
pins are named as in TI's datasheet (Nexperia's A to D would clash with the segments).

Typical values from Nexperia's 74HC4511 datasheet (TI's gives only maximums), into
50 pF: tpd from the data 77, 28 and 22 ns, from LE̅ 74, 27 and 22 ns, from BI̅ 61, 22
and 18 ns, from LT̅ 41, 15 and 12 ns; transition time 19, 7 and 6 ns; VOL 0.15 V at
4 mA and 0.16 V at 5.2 mA. No datasheet gives a typical VOH: the output resistance high
comes from the guaranteed minimum, 3.98 V at −7.5 mA (4.5 V) and 5.6 V (6 V), so a
typical part lights an LED a little more. The latches start at code 0.

Checked: all 16 codes, lamp test over blanking, blanking, the latch holding while the
code changes (with LT̅ and BI̅ acting on it) and letting it through again; each delay,
from every data input, within 1 % at 2, 4.5 and 6 V; VOH (the minimum) and VOL.

### `atmega328p`: microcontroller

`X1 pc6 pd0 pd1 pd2 pd3 pd4 vcc gnd pb6 pb7 pd5 pd6 pd7 pb0 pb1 pb2 pb3 pb4 pb5 avcc aref
gnd2 pc0 pc1 pc2 pc3 pc4 pc5 atmega328p firmware=<text> [board=arduino:avr:uno]
[clock=16Meg] [tosc=32.768k] [lfuse=0xFF] [hfuse=0xDF] [efuse=0xFD] [eeprom=<text>]`

The ATmega328P in its 28-pin DIP, running the program `firmware`: source code (a
sketch folder, a `.ino`, `.cpp` or `.c`), which SimF compiles with arduino-cli for
`board`, or an Intel HEX file. One `[[mcu]]` of the model `atmega328p`, whose pins have
the component's names. Its fuses are text, in hexadecimal or decimal; their defaults and
the clock's are an Arduino Uno's. [Microcontrollers](microcontrollers.md) describes it, and its values come from
Microchip's datasheet DS40002061B (`library/components/datasheets.md`). The netlist
tests (`crates/simf-netlist/tests/mcu.rs`) run our programs on it: an LED blinking at
the program's period to the cycle, interrupts from edges at their exact delays and from
an RC button within a cycle of its crossing, the pins' levels under load and their thresholds at 3 and 5 V, power-up
through the brown-out detector, two chips, and the same results running ahead of the
solver and in step with it, an `eeprom` file read back; the Arduino sketch tests
(`tests/arduino.rs`) read its ADC inputs (AREF too) and its comparator, write and read
its EEPROM (with and without an `eeprom` file), and run its watchdog as an interrupt
waking Idle and as a reset loop.

### `atmega2560`: microcontroller

`X1 pg5 pe0 pe1 … avcc atmega2560 firmware=<text> [board=arduino:avr:mega] [clock=16Meg]
[tosc=32.768k] [lfuse=0xFF] [hfuse=0xD9] [efuse=0xFD] [eeprom=<text>]`

The ATmega2560 in its 100-pin TQFP, its pins in the order of the package's numbers (the
component's file lists them all). One `[[mcu]]` of the model `atmega2560`, whose pins have
the component's names. Its parameters are the [`atmega328p`](#atmega328p-microcontroller)'s,
with an Arduino Mega's defaults, and
[Microcontrollers](microcontrollers.md#the-atmega2560) says what the chip has and what is
not modeled. SimF takes its supply at pins 10 (VCC), 100 (AVCC) and 11 (GND); the other
supply pins connect to nothing inside. Its values come from Microchip's datasheet
DS40002211A (`library/components/datasheets.md`).

Checked: every interrupt vector, and the pins of the ports, timers, serial ports, SPI, TWI,
ADC and comparator, against the datasheet's tables (`crates/simf-avr/tests/mega.rs`); and
its cycle counts, interrupt times, PWM and serial timing against an Arduino Mega 2560
measuring itself. What the chip shares with the ATmega328P is checked on that chip.

### `esp32c3`: microcontroller

`X1 gpio0 gpio1 ... gpio21 en vdd gnd esp32c3 firmware=<text> [bin=<text>] [usb=1]
[mac=02:00:00:00:00:01]`

Espressif's ESP32-C3, a RISC-V chip, running the program `firmware`: an ELF file (with
ESP-IDF's app descriptor, which esp-hal's `esp_app_desc!()` puts in), a Cargo
project's folder, which SimF builds with cargo (`cargo build --release`) and whose
program `bin` it runs, or an Arduino sketch, which SimF compiles with arduino-cli for `board`. Its pins are by name, not in the package's order, and its supply
pins are one, `vdd`. One `[[mcu]]` of the model `esp32c3`, whose pins have the
component's names. The chip starts as ESP-IDF's bootloader leaves it, the time of the
ROM and the bootloader not counted, once EN and VDD are both up (VDD above 2.7 V);
running, EN low for 50 µs resets it, and a drop of VDD below 2.7 V resets it as
RTC_CNTL_BROWN_OUT_REG says. `usb=1` connects a USB host to its USB-Serial-JTAG, as a DevKit plugged into a
PC; `mac` is the MAC address in its eFuse. Its Wi-Fi and Bluetooth LE meet
[a simulated network and phone](radio.md). Its symbol is a labeled box (EN, GPIO0–GPIO10
and GND down the left, VDD, GPIO18–GPIO21 and GPIO11–GPIO17 down the right), each pin's
label with its main role (`GPIO9 BOOT`, `GPIO20 RX`, `GPIO12 flash`); its
`[serial]` types into UART0's RX (GPIO20) through 1 kΩ at 3.3 V and 115200 Bd while nothing else
is wired there. [Microcontrollers](microcontrollers.md#the-esp32-c3)
describes it, and its values come from Espressif's TRM v1.4 and datasheet v2.5
(`library/components/datasheets.md`). The netlist tests
(`crates/simf-netlist/tests/esp32c3.rs`) build a Cargo project and run its blinking LED,
run an ELF with `usb` and `mac`, check each error at its line, connect it both ways with
an ATmega328P, run two chips (one released by its EN), and give its pins' reset state
at `.op`, `.dc` and `.ac`; the circuit tests (`crates/simf-netlist/tests/esp32c3_firmware.rs`)
check its thresholds at 3.0, 3.3 and 3.6 V, the USB pull-up, EN's RC release and tRST,
and the release and reset from VDD.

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
1e-9 (and within rmin/r at the ends). `position` is live: it can be turned while the
circuit runs.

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

### `ua741` and `lm358`: op amps

`X1 inp inn vcc vee out ua741`

A symbol and pins for Texas Instruments' models of the UA741 and of the LMx58B and LM2904B, which
SimF does not ship: [Vendors' models](vendor-models.md) says how to get them. An `lm358` is one of
the chip's two amplifiers.

Checked, with TI's files: the results are those of the vendor's subcircuit on an `X` line, bit for
bit; a follower of 1 V is within 5 mV, and an amplifier of 10 within 50 mV
(`crates/simf-netlist/tests/vendor_components.rs`).

### `opamp`: general op amp

`X1 inp inn vcc vee out opamp [gain=1e5] [gbw=1e6] [slew=0.5e6] [up=1.5] [down=1.5] [rout=75] [source=25m] [sink=25m] [offset=0] [iq=1.5m]`

An op amp from the figures of its datasheet, without a manufacturer's model: open-loop gain,
gain-bandwidth product, slew rate (in V/s: 0.5 V/µs is `0.5e6`), how far from each supply the
output stops, its resistance and most current, the input offset and the supply current. The
defaults are round figures, not those of one chip. Its pins and symbol are those of `ua741` and
`lm358`, so one can take the other's place.

With a gain of some hundreds or less the output may not reach its limits: it goes no further than
slew · gain / (2π · gbw).

It has one pole, and no bias currents, input resistance, input range or noise.
Without power its output still takes current.

Checked against closed forms: the gain and the offset; the bandwidth of an amplifier of 10; the
slew rate both ways; both limits of the output; its resistance and most current; the currents of
the supplies; an output that stays between the supplies when they are too low, and gives nothing
when they are swapped
(`crates/simf-netlist/tests/op_amps.rs`).

### `lm358_simple` and `lm741_simple`: simplified op amps

`X1 inp inn vcc vee out lm741_simple [offset=0]`

The LM358 and the LM741 with the typical figures of TI's datasheets (SLOS068AB, the original
LM358; SNOSC25D), without a model to download and light enough for live runs. The LM741 is an
`opamp` with its figures. The LM358's output is its own: with a load to the negative supply it goes down
to 5 mV of it, but it takes only 30 µA there; taking more, it stops about 0.7 V above. An
`lm358_simple` is one of the chip's two amplifiers.

They have the limits of `opamp`: no bias currents and no input range, so an input above the
LM358's limit still works. The offset is 0 unless given; a real one has a few millivolts of either
sign.

Checked against the datasheets: gain, bandwidth, slew rate, supply current, the output's most
current, and its voltage with loads (the LM358's by points of Figures 5-46 and 5-47, read by eye,
within 0.1 V) (`crates/simf-netlist/tests/op_amps.rs`).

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

### `led`: LED in five colours

`X1 a k led [color=red] [irated=20m]`

A 5 mm LED, `color` red, green, yellow, blue or white. The colour changes its light and its
diode, so its forward voltage. IS, N and RS are fitted to the forward curve of one
datasheet for each: Vishay's TLHR5400 (red) and Kingbright's WP7113GD (green), WP7113YD
(yellow), WP7113QBC/D (blue) and WP7113QWC/D (white). `datasheets.md` gives the documents,
the points read and the fits. The model's forward voltage:

| | red | green | yellow | blue, white |
| --- | --- | --- | --- | --- |
| at 10 mA | 1.77 V | 2.04 V | 1.96 V | 3.00 V |
| at 20 mA | 1.90 V | 2.19 V | 2.09 V | 3.28 V |

Each is within 2 % (at least 20 mV) of the curve read, from 0.1 to 50 mA for the red and
from 0.5 to 20 mA (green, yellow) or 30 mA (blue, white) for the others. The blue and white
datasheets show the same curve. The junction capacitance is the datasheet's typical one;
the yellow and blue datasheets give none, and take that of the green and the white. No
reverse breakdown is modeled. `irated` is the current at which the window shows it fully
lit (its `[glow]` table names it); the simulation does not read it.

Checked: the forward voltage at every point read, and the reverse current at −5 V
(`crates/simf-netlist/tests/new_parts.rs`, `everyday_parts.rs`).

### `seven_segment` and `seven_segment_4`: 7-segment displays

`X1 a b c d e f g dp com seven_segment [common=cathode] [color=red] [irated=10m]`

`X1 a b c d e f g dp com1 com2 com3 com4 seven_segment_4 [common=cathode] [color=red]
[irated=10m]`

One digit, and four that share their segments' pins (`com1` is the left one). `common` is
what the LEDs of a digit share, `cathode` or `anode`; `color` is one of the LED's five.
Every segment and decimal point is a diode of its own, so each segment needs its resistor,
and digits shown one after the other work as on a real display. In a live run each segment
shines by its own average current, fully at `irated`.

The red one is fitted to the forward curve of Kingbright's SC56-11EWA, SA56-11EWA,
CC56-12EWA and CA56-12EWA (the same in all four): 1.90 V at 10 mA. The other colours take
the LED's curves, an assumption. The component files say which pin of the real case is
which.

Checked: every segment of every digit with both kinds of common pin, at 10 mA, and segment
`a` from 1 to 20 mA, within 2 % (at least 20 mV) of the curve read; the other colours
against the LED's
(`crates/simf-netlist/tests/everyday_parts.rs`).

### `2n2222`: NPN transistor

`X1 c b e 2n2222`

A Gummel-Poon model fitted by SimF to the typical curves of onsemi's P2N2222A (TO-92; its
tables give only limits). Its gain at VCE = 10 V is within 8 % of the curve from 0.1 to
300 mA (213 read at 10 mA, 243 at 150 mA), VBE(on) within 20 mV and VCE(sat) within 10 mV
(94 mV read at 150 mA with 15 mA into the base). At VCE = 1 V the gain follows up to
100 mA only: above that the real one falls faster than this kind of model can (51 read at
500 mA, where the model gives about twice as much). No breakdown is modeled. Other makers'
TO-92 parts may have their pins in another order.

Checked: those points, VBE(sat) within 45 mV, the storage time at 150 mA within 5 ns of the
135 ns read, and fT at 20 mA within 8 % of 320 MHz
(`crates/simf-netlist/tests/everyday_parts.rs`).

### Diodes: `1n4007`, `1n4148`, `1n5819` and `zener`

`X1 a k 1n4148`, `X2 a k zener [voltage=5.1]`

A rectifier (1 A, 1000 V), a fast switching diode, a Schottky diode (1 A, 40 V) and the Zener
diodes of the 1N4728A series. They are SimF's own fits to the typical curves of Vishay's
datasheets: the forward voltage within 20 mV over three decades of current or more. Each breaks
down at the voltage it is rated for, where a real one still holds. The 1N5819's leakage is the
same at any voltage, 0.23 mA, between the typical few microamperes and the limit of 1 mA.

`voltage` of a `zener` goes from 3.3 to 24 V. It has that voltage at the current the datasheet
measures it at (49 mA for 5.1 V, 21 mA for 12 V), and the typical resistance there. At a few
milliamperes a real one below 6 V has less voltage than this one.

Checked: the forward voltages, the capacitances, the breakdown, the 1N4148's turn-off in less
than its 8 ns, and five Zener voltages with their resistances
(`crates/simf-netlist/tests/semiconductors.rs`).

### Transistors: `bc547`, `bc557`, `2n3904`, `2n3906` and `tip120`

`X1 c b e bc547`

Gummel-Poon fits by SimF to the typical curves of onsemi's datasheets: the gain within 15 %, the
base's voltage within 55 mV, and the collector's when fully on within 20 mV (5 % for the TIP120).
The 2N3904 and the 2N3906 are farther off near their limit: at 100 mA the 2N3906 has 23 % more gain,
and the 2N3904 0.32 V where the curve has 0.36. Each file lists what was read and what the model gives. `bc557` and `2n3906` are PNP. For the 2N3904 and the
2N3906 the datasheet gives a gain only relative to that at 10 mA; 200 there is an assumption, in the
middle of its limits. The `tip120` is built as the datasheet draws it: two transistors, their two
resistors and the diode across them. No breakdown is modeled, except of the diodes, and no heat.

The pins on the case differ: a BC547 has its collector first, a 2N3904 its emitter.

Checked: gain, voltages and saturation at two to four currents each, fT within 12 %, and the
storage time of the 2N3904 (same file).

### MOSFETs: `2n7000`, `irlz44n` and `irf540n`

`X1 d g s irlz44n`

N-channel transistors to switch a load from a pin. The IRLZ44N is fully on with 5 V at its gate;
the IRF540N is not: it needs about 10 V, and with 3.3 V it does not conduct here, where a real
one may a little (its threshold is 2 to 4 V). Each is a level-1 MOSFET with the diode that a
real one has from its source to its drain. The currents and the on-resistances follow the typical curves within 15 % (the 2N7000 up to 1 A).

The **switching is approximate**: the gate's capacitances do not change with the voltage, and give the
charge of the datasheet's curve at one supply. Use a vendor's model to study losses. No current
flows below the threshold, and there is no heat: a transistor that would burn does not.

Checked: the drain current at five points each, the diode, and the gate's charge (same file).

### `pc817`: optocoupler

`X1 a k c e pc817 [ctr=200]`

A light and a transistor that sees it, with no wire between them. `ctr` is the collector's current for
each 100 of the light's, in percent: a real one has 80 to 600, by the letter after its name (C is
200 to 400). The rise takes 4 µs with 100 Ω and 76 µs with 10 kΩ, as in Sharp's datasheet. Its ratio
is the same at any current, which a real one's is not.

Checked: the light's voltage, the ratio, the saturation, the two rise times, and 100 V between its
sides (same file).

### Regulators: `lm7805`, `ams1117_33` and `lm317`

`X1 in gnd out lm7805`, `X1 in adj out lm317`

5 V, 3.3 V and adjustable. Each holds its voltage, takes its own current, needs its dropout voltage
(1.8 V at 1 A for the 7805, 1.1 V at 0.8 A for the AMS1117) and gives no more than its limit. The
LM317 holds 1.25 V between OUT and ADJ, lets 50 µA out of ADJ, and needs a load of a few
milliamperes, or its output rises.

They are simplified: they answer in well under a microsecond and work without capacitors, where a
real AMS1117 needs 22 µF. With none, a supply that rises by volts in less than a microsecond passes
the output's voltage for a moment. They do not get hot: 12 V in and 1 A out would need a heat sink on a real 7805.

Checked: the voltages, line and load regulation, dropout, own current and limits of the datasheets
(same file).

### Comparators: `lm393` and `lm339`

`X1 inp inn vcc vee out lm393 [offset=0]`

One comparator of the package. Its output only pulls down: **it needs a resistor up to a supply**,
which may be another one. It takes 4 mA at 0.13 V (LM393) or 0.15 V (LM339), and 16 mA at most. It
answers in 0.3 µs, or in 1.3 µs when the inputs differ by only 5 mV. The inputs work at any voltage
here; a real one's need 1.5 V less than the supply.

Checked: the output's voltage and limit, the delays, the supply current, the gain, and two outputs on
one wire (same file).

### `lm35`: temperature sensor

`X1 vs out gnd lm35 [temp=25] [rout=0.4]`

10 mV for each degree Celsius, behind 0.4 Ω, with the supply current of TI's datasheet
(56 µA at 25 °C, 0.39 µA more for each degree). `temp`, from −55 to 150 °C, is live: a knob
turns it while the circuit runs. As the datasheet says, the output only gives current (it
takes 1 µA at most, down to `gnd`), so on a single supply it stops at 0 V below 0 °C; a
resistor to a
negative supply lets it go on. The sensor is exact, has no output current limit, and does
not take time to warm. What it does below the lowest supply (3.21 V at 25 °C) is an
assumption: the output falls with the supply.

Checked: the output from 2 to 150 °C and at −20 and −55 °C, the supply current, the drop at
1 mA, the 1 µA, no load at all, and the lowest supply at four temperatures (`crates/simf-netlist/tests/everyday_parts.rs`).

### `ldr`: photoresistor

`X1 a b ldr [lux=100] [r10=14k] [gamma=0.6] [dark=1Meg]`

R = r10 · (10/lux)^gamma, and never more than `dark`: by default a GL5528 by its maker's manual.
`lux` is live. Photoresistors spread widely (the manual gives 10 to 20 kΩ at 10 lux, and its
figure is steeper than its table's 0.6), so measure yours at two lights and give its `r10` and
`gamma`. The manual ends at 100 lux; above, the same line goes on. It follows the light at once;
a real one takes some 20 to 30 ms.

Checked against the manual's table (`crates/simf-netlist/tests/sensors.rs`).

### `sharp_ir`: Sharp's infrared distance sensors

`X1 vcc vo gnd sharp_ir [distance=20] [type=gp2d120]`

`type` is `gp2d120` or `gp2y0a41` (4 to 30 cm), or `gp2y0a21` (10 to 80 cm). The output is the
example curve of the datasheet for white paper, read from its drawing; `distance`, in cm, is live. An object
nearer than the range gives a lower voltage again, as with the real ones. The two
short ones are drawn to 40 cm: farther, their voltage stays. The output follows at
once; a real one measures every 38 ms (GP2Y0A41: 16.5 ms). Real ones differ from the example, by
up to 0.15 V at the far end, so calibrate your program with your own.

Checked against the tables of the same datasheets: the voltage at the far end, the difference
between both ends and the supply current; and that the voltage goes nearly as one over the
distance (`crates/simf-netlist/tests/sensors.rs`).

### `adc0808`: analog to digital converter, 8 bits, 8 inputs

`X1 in0 … in7 add_a add_b add_c ale vrefp vrefn clock start eoc out1 … out8 oe vcc gnd adc0808 [rout_high=6.5k] [rout_low=280]`

TI's ADC0808. ALE's rising edge takes the address; START's falling edge begins a conversion,
which takes 64 periods of `clock` (100 µs at 640 kHz) and ends with EOC going high. OUT1 is
the most significant bit, and OE lets the outputs out. Each bit is compared with the input at
its own moment, because the chip has no sample and hold.

The outputs are as weak as the datasheet allows, so they drive a logic input and hardly light
an LED: use a buffer, or lower `rout_high` and `rout_low`. The converter is exact: its error of
up to half a step is not modeled. An LED driven by an output can pull it below a logic high.

Checked: the inputs at which codes change, each on another input; the 64 clocks, and the
outputs one clock before EOC; the outputs' strength and letting go; the currents of the reference
and the supply (`crates/simf-netlist/tests/adc0808.rs`).

### `dht11` and `dht22`: humidity and temperature on one line

`X1 vcc data gnd dht22 [humidity=50] [temperature=25]`

The modules with three pins, with their pull-up of 4.7 kΩ. The DHT11 tells whole percents and
degrees, from 5 to 95 % and from 0 to 50 °C; the DHT22 tenths, from 0 to 100 % and from -40 to
80 °C. Both are knobs.

- **They send the measurement before**: reading one makes it measure for the next time. So the first
  reading after a knob is turned is still the old one. The DHT11's sheet says so; for the DHT22 it
  is an assumption.
- They say nothing in the first second after power-on. A sketch should wait 2 s between readings.
- A start must last 10 ms for the DHT11 (its sheet has 10 ms in a table and 18 ms in the text) and
  1 ms for the DHT22, less 5 %.

Checked: the bytes and the times against the examples and the tables of the sheets
(`crates/simf-parts`, `crates/simf-netlist/tests/sensor_modules.rs`).

### `ds18b20`: thermometer on a 1-Wire bus

`X1 gnd dq vdd ds18b20 [temperature=25] [serial=0]`

A thermometer from -55 to 125 °C in steps of 1/16 °C. Many share one line, each called by its
code. With `serial=0` the code is made from the part's name, so those of one circuit differ.

- **`dq` needs a resistor** of 4.7 kΩ to the supply, one for the whole bus: it is not in the
  component.
- It does the search, the alarms, the resolutions of 9 to 12 bits (a conversion takes 93.75 to
  750 ms) and the EEPROM. Its supply has to be on `vdd`: power from the data line is not modeled.

Checked: the codes of the sheet's Table 1, the check byte against the maker's example, a search among
three (`crates/simf-parts`), and two on one bus (`crates/simf-netlist/tests/sensor_modules.rs`).

### `ds1307` and `ds3231`: clocks

`X1 vcc gnd sda scl sqw ds3231 [date=20260101] [clock=120000] [temperature=25]`

Clock modules on I2C, at address 0x68. They start at `date` (YYYYMMDD) and `clock` (HHMMSS), not at
the computer's time: so a circuit gives the same results every time. Their battery was put in and
set before, so they also keep the time while `vcc` is off.

In a [live run](gui-live.md) both can be set at any moment: click the date or the time on the symbol
and type another. The one that is not typed goes on as it was. The fields say what was set last, not
the time that runs: that is what the program reads. The clock takes it within 0.1 s.

- **`ds1307`** needs 5 V: below 3.75 V it does not answer. It has 56 bytes of memory, and a square
  wave on `sqw`, which needs a pull-up.
- **`ds3231`** works from 2.3 V. It has two alarms, a square wave, and a thermometer, which it
  reads every 64 s or when the program asks: `temperature`, one value for the whole run.
- The AT24C32 memory that many boards have beside the clock, and the pins `32K` and `RST`, are not
  modeled. The pull-ups of 4.7 kΩ are an assumption: the modules have no document.

Checked: the calendar, the hours of 12, every kind of alarm (`crates/simf-parts`), and both in
circuits over I2C (`crates/simf-netlist/tests/sensor_modules.rs`).

### `bmp280` and `bme280`: the weather

`X1 vcc gnd scl sda sdo bme280 [temperature=25] [pressure=1013.25] [humidity=50]`

Pressure from 300 to 1100 hPa and temperature from -40 to 85 °C, and with the BME280 humidity too,
on I2C at 0x76, or at 0x77 with `sdo` at 3.3 V. They have the chip's own calibration numbers, and
the program works out the values from them, as with a real one. The oversampling sets how fine the
steps are and how long a measurement takes; the filter and the modes work.

There is no noise. SPI is not modeled. The regulator to 3.3 V and the pull-ups of 10 kΩ are
assumptions. So are the numbers for the humidity: the sheet has an example for the others only.

Checked: the formulas against the example of the BMP280's sheet, the times and the filter
(`crates/simf-parts`), and what the sheet's own integer formulas give from the bytes read in a
circuit (`crates/simf-netlist/tests/sensor_modules.rs`).

### `mpu6050`: acceleration and rotation

`X1 vcc gnd scl sda ad0 int mpu6050 [accel_x=0] [accel_y=0] [accel_z=1] [gyro_x=0] …`

The GY-521 module: three accelerations up to 16 g, three rotations up to 2000 °/s and its
temperature, on I2C at 0x68, or at 0x69 with `ad0` high. Each acceleration and rotation has
its knob; `temperature` is one value for the whole run. The knobs are what the sensor feels: tilting is done by hand, with X, Y and Z, and the rotations do not change them.

The scales, the sample rate, the standby bits and the interrupt work. A sample is what the sensor
feels when the program first reads it. The FIFO, the processor inside
(DMP), motion detection and the self-test do not: a program that switches one on gets a warning.
There is no noise, and the filter has no delay.

Checked: every scale, the sample rate, the interrupt's pulse and its level, and the warning
(`crates/simf-parts`, `crates/simf-netlist/tests/sensor_modules.rs`).

### `hx711` and `load_cell`: a scale

`X1 ep en an ap bn bp gnd dt sck vcc hx711 [rate=10]`

`X2 ep en an ap load_cell [load=1] [capacity=5] [sensitivity=1m] [r=1k]`

A load cell is a bridge of four strain gauges that gives `sensitivity` volts for each volt it is fed
with, at `capacity` kilograms; `load` is a knob. The HX711 feeds it from `ep` and `en`, and reads
`ap` and `an` with 24 bits, 10 or 80 times a second. Wire the same names together.

- The first reading comes 400 ms after power-on (50 ms at 80 a second), and so does the first after
  a change of gain.
- The code for 1 kg with the defaults and the usual gain of 128 is 2^24 · 128 · 0.001 / 5 =
  429,497: the scale factor of a sketch.
- `sck` high for more than 60 µs switches it off, and the cell with it.
- The module's regulator (4.3 V) and the cell's defaults are assumptions. There is no noise and
  no drift.

Checked: the codes at two gains against the bridge's equation, the ends of the scale, the times, and
the power-down (`crates/simf-parts`, `crates/simf-netlist/tests/sensor_modules.rs`).

### `ina219`: current, voltage and power

`X1 vcc gnd scl sda vinp vinn ina219 [address=x40] [shunt=0.1]`

Put it in the line of a supply: the supply on `vinp`, the load on `vinn`. It measures the voltage
over its shunt, up to 3.2 A with 0.1 Ω, and that of the load, up to 26 V, and works out the current
and the power from the calibration that the program writes. Its address is written as in a sketch, with
`x` for `0x`: `x40`, `x41`, `x44` or `x45`.

Checked: the sheet's own example of 10 A at 12 V, the ends of the ranges, current the other way, the
times of the conversions and the overflow (`crates/simf-parts`,
`crates/simf-netlist/tests/sensor_modules.rs`).

### `dc_motor`: DC motor with a gearbox

`X1 a b dc_motor [load=0] [tload=0.3] [r=3.75] [l=1.5m] [k=4.214m] [j=0.17u] [friction=0.593m] [drag=64.5n] [gear=48]`

A brushed motor: its winding (`r`, `l`), the voltage it gives back as it turns (`k`), and its
rotor (`j`, `friction`, `drag`), behind a gear. `V(x1:speed)` is the speed of the shaft in
turns a minute. `load` is live: a knob that brakes the shaft, up to `tload` newton-metres. With
`+` on `a` it turns clockwise.

The defaults are the yellow 3 to 6 V gear motor, 1:48, from the measurements of one motor in
its seller's sheet. At 4.5 V the model is what was measured (185 rpm, 155 mA, 1.2 A stalled);
at 3 and 6 V its speed is within 5 % and its stall current is 0.8 A and 1.6 A, where 1.1 A and
1.5 A were measured. The inductance and the inertia are not in the sheet: they are estimates,
which change how fast it starts and not where it ends. Not modeled: the gearbox's losses and
play, heating, the brushes' ripple. A motor that its friction should hold still creeps very
slowly.

Checked: those measurements, both time constants, the speed under a load, the slowing when it
is let go, and that the energy taken is heat plus motion within 0.1 %
(`crates/simf-netlist/tests/motors.rs`).

### `l298n` and `l298n_module`: H bridges for motors

`X1 sense_a out1 out2 vs in1 en_a in2 gnd vss in3 en_b in4 out3 out4 sense_b l298n`

`X1 vs gnd v5 ena in1 in2 in3 in4 enb out1 out2 out3 out4 l298n_module`

`l298n` is the IC alone, its pins in the order of their numbers: it needs `vss` (5 V, for its
logic), its `sense` pins to ground, and diodes at its outputs when it drives a motor.
`l298n_module` is the red board: the same IC with its eight diodes, a 5 V regulator and a power
light. On the board, `vs` is the terminal marked +12V, and `v5` gives 5 V.

| Enable | Inputs | Motor |
| --- | --- | --- |
| high | IN1 high, IN2 low | forward |
| high | IN1 low, IN2 high | reverse |
| high | both alike | stops fast |
| low | any | runs free until it stops |

A PWM on the enable sets the speed. The transistors take their voltage from the motor, as ST's
datasheet draws it: together 2.55 V at 1 A and 3.7 V at 2 A, so a 6 V motor needs more than 6 V.
Below 0.8 A, where the datasheet's curves begin, their drop is an assumption, and so is the
board's: its document gives no type for the diodes and no figures for the regulator. The changes
are at once (the real ones take up to 4 µs), and nothing limits the current or heats: the real
IC is destroyed above 3 A.

The board comes with jumpers on ENA and ENB, which keep both bridges on. Here an enable that is
not wired is on, and one wired to a pin obeys it; on the real board, take the jumper off before
you wire it.

Checked: both drops from 0.8 to 2.4 A, the table above, the input levels (1.5 V and 2.3 V), the
supply currents, the current of the sense pin, and that the winding's current goes back to the
supply through the board's diodes (`crates/simf-netlist/tests/motors.rs`).

### `stepper_bipolar`, `stepper_unipolar` and `stepper_28byj48`: stepper motors

`X1 a1 a2 b1 b2 stepper_bipolar [load=0] [step=1.8] [gear=1] [r=1.4] [l=3m] [k=0.2086] [j=8.2u] [friction=10m] [detent=20m] [tload=0.6]`

`X1 a b c d com1 com2 stepper_unipolar [load=0] [step=11.25] [gear=64] [r=50] [l=30m] [k=24m] [j=50n] [friction=0.65m] [detent=0.1m] [tload=0.1]`

`X1 blue pink yellow orange red stepper_28byj48 [load=0]`

The rotor follows the currents of its coils: it steps, rings about each step, and misses steps
when they come too fast, when the current is too weak or when the shaft is braked too hard.
`V(x1:angle)` is the shaft's angle in degrees since the start and `V(x1:speed)` its turns a
minute. `load` is live: a knob that brakes the shaft, up to `tload`.

- `stepper_bipolar` has four wires and needs two H bridges (an `l298n_module`). Its defaults
  are a NEMA 17 of 1.8 degrees, 2 A and 0.59 N·m, from its drawing.
- `stepper_28byj48` is the small 5 V geared motor, 4096 half steps a turn. Its sheet gives no
  inductance, torque constant or inertia: they are estimates that make it do what the sheet
  promises. Which way it turns is an assumption too.
- `stepper_unipolar` is yours to set, and starts as a 28BYJ-48. It has six wires; for a motor of
  five, join `com1` and `com2`.

Not modeled: iron that saturates or loses energy, heating, and gears' play. Without the losses
of the iron, a motor driven by ideal *current* sources has little to calm it, and at some step
rates it resonates and misses steps. Driven by voltages, as by a bridge, it does not.

Checked: the count of steps at four rates and after ten turns, steps missed when they are too
fast or the brake too strong, the frequency the rotor rings at, the coils' R and L, the balance
of the energy within 0.2 %, and for the 28BYJ-48 its sheet's promises: it starts at 600 half
steps a second, runs at 1000, moves 34.3 mN·m at 120 and holds as much with no current,
(`crates/simf-netlist/tests/steppers.rs`).

### `uln2003a` and `uln2003_module`: drivers for coils

`X1 in1 in2 in3 in4 in5 in6 in7 gnd com out7 out6 out5 out4 out3 out2 out1 uln2003a`

`X1 in1 in2 in3 in4 vcc gnd a b c d com uln2003_module`

`uln2003a` is the IC: seven outputs that pull to ground while their input is high, each with a
diode to `com`, for relays, motors and lamps. `uln2003_module` is the board sold with the
28BYJ-48: the IC, a light for each of its four channels, and the motor's connector (`a` to `d`
and `com` go to blue, pink, yellow, orange and red).

An output keeps 0.9 V at 100 mA and 1.2 V at 350 mA, as TI's datasheet says. Below 100 mA its
voltage is an assumption. Nothing limits the current or heats.

Checked: that voltage at three currents, the input current and the diode's voltage
(`crates/simf-netlist/tests/steppers.rs`).

### `servo` and `sg90`: hobby servos

`X1 sig vcc gnd sg90 [load=0]`

`X1 sig vcc gnd servo [load=0] [range=180] [shortest=1m] [longest=2m] [slew=0.15] [deadband=5u] [idle=10m] [moving=150m] [stall=1]`

The arm goes to the angle that the length of each pulse on `sig` says, from `shortest` (0
degrees) to `longest` (`range` degrees), at `slew` seconds for 60 degrees. `V(x1:angle)` is
where it stands. `load` is live: a knob that slows the arm, and stops it at 1. `servo` is yours
to set; `sg90` has the values of the SG90's sheet: 0 to 180 degrees for 500 to 2400 µs, 0.1 s
for 60 degrees, a dead band of 10 µs.

Sellers' sheets for the SG90 differ from each other (some say 1 to 2 ms for the whole travel),
and so do the servos: compare yours if the last degrees matter. The supply currents are
estimates. A load does not push the arm off its angle, and with no pulses it stays where it is.

Checked: the angle at seven pulse lengths, the speed with and without a load, the dead band, no
supply, and that `servo` set as an `sg90` gives the same results to the last bit
(`crates/simf-netlist/tests/motors.rs`); a sketch on an Uno drives an `sg90` and, through the
board, a motor (`crates/simf-cli/tests/arduino.rs`).

### `lcd_16x2`, `lcd_20x4` and their `_i2c` versions: character displays

`X1 vss vdd vo rs rw e d0 d1 d2 d3 d4 d5 d6 d7 a k lcd_16x2 [color=green]`

`X1 gnd vcc sda scl lcd_16x2_i2c [address=x27] [color=green] [contrast=0.9]`

A display of 16 by 2 or 20 by 4 characters with an HD44780, on its 16 pins or with the I2C
board (a PCF8574) on its back. It does the controller's instructions, by 8 bits or 4: text,
cursor, blinking, scrolling, characters of your own, and reading back. Only the taller font of
5 by 10 dots is left out. In a live run the sheet
shows its dots; `simf run --events` prints its text once it has stayed the same for 5 ms.

- **It is busy** for 37 µs after each instruction or character, 1.52 ms after clearing, and
  10 ms after power comes up (a run that starts from its operating point finds it already up).
  What a program sends meanwhile is lost, with a warning.
- **Contrast**: `vo` must be well below `vdd` (at 5 V, near ground), or nothing is seen. The glass
  follows the mean of `vo` over some 50 ms (an assumption), so a PWM dims it. The I2C version
  has the trimmer of its board, the live parameter `contrast`.
- **`address`** is written as in a sketch, with `x` for `0x`: `x20` to `x27`, or `x38` to `x3F`
  for a board with a PCF8574A.
- **Supply**: 5 V. The I2C board pulls the bus up to its supply, so an ESP32 needs a
  `level_converter`.

The letters are SimF's own drawings, so some dots differ from a real display's. Japanese
characters show as a hollow box. The controller's sheet does not say how four rows are arranged,
where contrast begins, what the backlight takes, or how long clearing takes (SimF uses the time of
returning home): the files of these components list what is assumed.

Checked: the sheet's own example, the start by instructions with 4 bits, the busy times and flag,
the order of addresses, scrolling, characters of your own (`crates/simf-parts`), and the
displays in circuits with the sheet's shortest pulses, a blinking cursor, a PWM as the contrast,
and the supply lost and back (`crates/simf-netlist/tests/displays.rs`).

### `oled_128x64`: a display of dots on I2C

`X1 gnd vcc scl sda oled_128x64 [address=x3C] [color=white]`

The small OLED module with an SSD1306, of 128 by 64 dots. It does the commands of the controller's
sheet: the three ways of addressing, the start line, offset and multiplex ratio, the remaps,
inverse, contrast, on and off, and scrolling. A live run shows its dots on the sheet, once a frame
of its own clock (some 107 a second at first), as the panel does.

- **`address`** is written as in a sketch, with `x` for `0x`: `x3C` or `x3D`.
- **Supply**: 3.3 V or 5 V. The module's regulator and its 4.7 kΩ pull-ups keep the bus at 3.3 V.
- **Its pump must be switched on** by the program (`SSD1306_SWITCHCAPVCC` in the usual library),
  or it stays dark.

- **Speed of a run**: at 400 kHz the bus is busy work for a simulated chip. An Uno that sends whole
  pictures without a pause plays at about 0.15 of real time; with a few pictures a second, as a
  `delay` between them gives, it keeps up.

The module has no document, so its wiring, its regulator and its pull-ups are assumptions, and so
is the strength of its acknowledge. Its supply current is worked out from the sheet's current of a
segment and the dots that are lit. A real display starts with whatever is in its memory; this one
starts dark. The sheet does not say how scrolling works inside: a program that writes while it
scrolls may see another picture.

Checked: the addressing, the tables of rows and pins, the frame's time and scrolling against the
sheet (`crates/simf-parts`), and the module in circuits at 400 kHz, with its acknowledges, its
supply current and its supply lost (`crates/simf-netlist/tests/oled_and_lights.rs`).

### `ws2812` and its strip, ring and matrix: lights of any colour

`X1 vdd din gnd dout ws2812`

WS2812B lights ("NeoPixel"), each set to any colour by one wire, and each passing on the data that
are not its own: `ws2812` is one, `ws2812_strip_8` eight in a row, `ws2812_ring_16` a ring
that begins at the top and goes clockwise, and `ws2812_matrix_8x8` 64 of them, every row from
left to right. For more, wire `dout` to the next one's `din`.

- **Data**: a high of less than 0.6 µs is a 0 and a longer one a 1, half way between the sheet's
  times. After a low of 50 µs the lights show what they took.
- **Supply**: from 3.5 V. `din` is high from 0.7 of it, 3.5 V at 5 V: the 3.3 V of an ESP32 is not
  enough by the sheet, though many real ones take it. Put a `level_converter` before the lights;
  without one they stay dark, and a warning says why.
- **Current**: 20 mA for each colour at its strongest and 1 mA for a dark light. The sheet gives
  neither: both are assumptions. While the supply moves, the current is set again at every 2 %.

`simf run --events` prints the colours once they have stayed the same for 0.1 s.

Checked: the times of the bits at the ends of the sheet's ranges, the order of the colours, what is
passed on (`crates/simf-parts`), and strips in circuits, with their current and the two warnings
(`crates/simf-netlist/tests/oled_and_lights.rs`).

### `pcf8574`: eight pins on I2C

`X1 a0 a1 a2 p0 p1 p2 p3 gnd p4 p5 p6 p7 int scl sda vcc pcf8574`

An I2C port expander at address 0x20 plus its pins A2 to A0. A pin written high is only pulled up
by about 100 µA, so it is an input too; written low it sinks 25 mA with 1 V. Its bus is for
100 kHz. `int` is not modeled.

Checked: writes, reads, every address, the acknowledge, and the pins' levels under load
(`crates/simf-parts`, `crates/simf-netlist/tests/displays.rs`).

### `hc_sr04`: ultrasonic distance sensor

`X1 vcc trig echo gnd hc_sr04 [distance=50] [sound=343]`

A high of 10 µs on `trig` makes it send its click (9 are enough, an assumption: a sketch's
`delayMicroseconds(10)` may last that little on an ESP32); 200 µs after it ends, `echo` goes high
for the time sound takes to the object and back: 58.3 µs for each centimetre. `distance`, from 2
to 450 cm, is live: a knob moves the object. Beyond 400 cm it hears nothing, and `echo` lasts
38 ms. The object is flat and straight ahead, with no noise, no angle and no
second echo. Its `echo` is at 5 V: an ESP32 needs a `level_converter` or a divider.

Checked: the echo at 2, 50 and 400 cm, nothing in reach, triggers too short or too soon, too low
a supply (`crates/simf-netlist/tests/modules.rs`), and a sketch that measures with `pulseIn`
(`crates/simf-cli/tests/arduino.rs`).

### `level_converter`: 3.3 V to 5 V, 8 channels

`X1 lv lv1 … lv8 gnd hv hv1 … hv8 level_converter [r=10k]`

Joins the logic of two supplies, both ways: `lv` is the lower one (3.3 V), `hv` the higher (5 V).
Each channel is a BSS138 transistor and two resistors of `r`, so either side pulls the other
low, and a side let go is pulled up to its own supply. It suits I2C and other slow signals: what
rises does it through 10 kΩ.

Checked: both ways, the currents, the rise into 100 pF, and the transistor against its
datasheet's resistance at two gate voltages, threshold, transconductance and diode
(`crates/simf-netlist/tests/modules.rs`).

### `max7219_matrix`: 8 by 8 lights on three wires

`X1 vcc gnd din cs clk dout max7219_matrix [color=red]`

A matrix of lights with a MAX7219. The Arduino library LedControl drives it. For a longer
display join the supply, `cs` and `clk`, and take `dout` of one to `din` of the next.

It works from 4 V and reads a high from 3.5 V, by the sheet: with the 3.3 V of an ESP32 it stays dark
and a warning says why, though many real ones take it. Put a `level_converter` before it. The top row is the
register "digit 0" and the left column bit 7: real boards differ, and are turned in several ways.

Checked: the registers, decoding, intensity and test of the sheet (`crates/simf-parts`), a chain of two, and
the warning (`crates/simf-netlist/tests/driven_displays.rs`).

### `tm1637_display`: four digits and a colon on two wires

`X1 clk dio vcc gnd tm1637_display [color=red]`

A clock's display with a TM1637, at 4.5 V or more, with 10 kΩ from `clk` and `dio` to `vcc`. The colon is
the point of the second digit, as the Arduino library TM1637 takes it. It answers each byte, as that library expects,
and has no keys to read.

Checked: commands, addresses, pulse widths and answers (`crates/simf-parts`), and digits and answers in a
circuit (`crates/simf-netlist/tests/driven_displays.rs`).

### `ir_receiver`: infrared receiver and its remote control

`X1 out gnd vcc ir_receiver [address=0]`

A receiver for 38 kHz with the 17-key remote of the usual kits: UP, LEFT, OK, RIGHT, DOWN, 0 to 9, `*`
and `#`, each live (`up`, `k1`, `star`, `hash`...). A key sends its code in NEC's format, and a repeat
every 108 ms while it is held. `out` is high, and low in each burst. Only this remote reaches the receiver:
an infrared LED in the circuit does not. There is no distance and no other light.

Checked: the code of each key, bit by bit with the times of the format, and the repeats
(`crates/simf-netlist/tests/driven_displays.rs`).

### `pir_sensor`: motion

`X1 vcc out gnd pir_sensor [motion=0] [delay=5] [trigger=repeat] [warmup=0]`

The HC-SR501. `out` goes to 3.3 V when something moves (`motion`, live), stays there for `delay` seconds, and
then the sensor sees nothing for 3 s. With `trigger=repeat` the time counts from the last motion, with
`single` from the first: its jumper. A real one needs nearly a minute after power; give `warmup` for that.

Checked: both jumpers, the time, the 3 s, `warmup` and a supply that comes later (`crates/simf-netlist/tests/kit_parts.rs`).

### Sensor modules with a comparator

`X1 vcc gnd do ao flame_sensor [flame=0] [threshold=0.5] [detects=low]`

`X1 vcc gnd do ao sound_sensor [sound=0] [frequency=500] [threshold=0.5] [detects=low]`

`X1 vcc gnd do ao line_sensor [floor=1] [threshold=0.5] [detects=low]`

`X1 vcc gnd do ao soil_sensor [moisture=0] [threshold=0.5] [detects=low]`

`X1 vcc gnd do obstacle_sensor [distance=40] [reach=15] [detects=low]`

The small boards of the usual kits. `ao` is the signal and `do` says whether it passed the board's
trimmer, `threshold`, a part of `vcc`; `detects` is the level of `do` when it did. What they feel and the
trimmer are live.

- `ao` falls with more flame, a lighter floor and wetter earth. How much is an assumption: these
  boards have no document, so calibrate a program with your own board.
- `sound_sensor`'s `ao` is a tone of `frequency` on a third of `vcc`, so `do` gives a pulse for
  each of its waves, not one long level.
- `line_sensor` detects a floor that gives light back, so not a black line.
- `obstacle_sensor` detects what is nearer than `reach`, in centimetres, of any colour. It has no `ao`.

Checked: which way `ao` goes, where `do` changes, both levels of `detects`, the output against the
LM393's sheet, and the pulses of a tone (`crates/simf-netlist/tests/kit_parts.rs`).

### `joystick`: two axes and a button

`X1 gnd vcc vrx vry sw joystick [x=0] [y=0] [pressed=0]`

The KY-023: two potentiometers of 10 kΩ, from 0 V at -1 to `vcc` at 1, and a button from `sw` to ground.
The board has no pull-up for it: use `pinMode(pin, INPUT_PULLUP)`. All three are live: the stick is dragged on its pad
and springs back to 0 when it is let go. The pad is round, so pushed into a corner `x` and `y` are 0.71.

Checked: both axes, their tracks and the button
(`crates/simf-netlist/tests/kit_parts.rs`).

### `rotary_encoder`: a knob that turns without end

`X1 clk dt sw plus gnd rotary_encoder [left=0] [right=0] [pressed=0]`

The KY-040, with 20 steps a turn, an assumption. Clockwise, `clk` changes before `dt`. In a live run a click on an arrow is one
step of 10 ms, and holding it gives some 12 steps a second. `clk` and `dt` have 10 kΩ to `plus`; `sw` has no
pull-up. The contacts do not bounce, as real ones do.

Checked: the order of the contacts both ways, one step for a click, and the steps of a hold
(`crates/simf-netlist/tests/kit_parts.rs`).

### `rgb_led`, `led_bar_10` and `dip_switch_8`

`X1 r g b com rgb_led [common=cathode] [irated=20m]`

`X1 a1 ... a10 k1 ... k10 led_bar_10 [color=red] [irated=10m]`

`X1 a1 ... a8 b1 ... b8 dip_switch_8 [s1=0] ... [ron=100m] [roff=1T]`

`rgb_led` is a red, a green and a blue light with one common pin, their cathodes or their anodes (`common`):
2.0 V for the red, 3.2 V for the green and 3.1 V for the blue at 20 mA. `led_bar_10` is ten LEDs with their own pins, 2.0 V at
10 mA in red. `dip_switch_8` is eight contacts, `s1` to `s8`, live. Give each light its own resistor.

Pins that are not wired need nothing: the bar and the switch hold each at ground through 1 TΩ.

Checked: the volts of each light against its sheet, both commons, and each contact with its own two pins
(`crates/simf-netlist/tests/kit_parts.rs`).

### `buzzer_active` and `buzzer_passive`

`X1 p n buzzer_active`

`X1 p n buzzer_passive`

The active one sounds by itself at 2400 Hz while it has 3 V or more, and takes 6 mA for each volt. The
passive one is a coil of 42 Ω that sounds at the frequency it gets: `tone()` on an Arduino. Put 100 Ω or a transistor
before it, because a pin cannot give what it takes. The window shows the frequency; nothing is heard. It is
also `V(X1:hertz)`, 1 V for each Hz.

The coil's inductance is not modeled, nor how loud it is.

Checked: where the active one starts and stops and its current, and the tone of the passive one
(`crates/simf-netlist/tests/kit_parts.rs`).

### `relay_module`: a relay that a pin can switch

`X1 vcc gnd in com no nc relay_module [trigger=low]`

A 5 V relay with an optocoupler and its transistor. `trigger` is the level of `in` that switches it on: low
on most boards. The coil pulls in at 3.75 V and lets go at 0.5 V, and has its diode. The contacts have
50 mΩ, take no time and do not bounce.

Checked: both triggers with 0, 3.3 and 5 V and with nothing at `in`, the current of the coil, and the contacts
(`crates/simf-netlist/tests/kit_parts.rs`).

### `a4988`: stepper motor driver

`X1 enable ms1 ms2 ms3 reset sleep step dir vmot gnd b2 b1 a1 a2 vdd a4988 [vref=0.8] [rs=0.1]`

The A4988 board for bipolar steppers: each rise of `step` moves the motor by a full step, a half, a quarter,
an eighth or a sixteenth, as `ms1` to `ms3` say, `dir` says which way, and each coil gets at most
`vref`/(8·`rs`): 1 A as it comes, 0.71 A in full steps. `vref`, the trimmer, is live. Join `reset` to `sleep`, as
the board needs.

- **Supplies**: 2.8 V or more at `vdd`. The motor's supply, `vmot`, is 8 V or more: below, the coils get less, and nothing at 7 V.
- **The coils' current** is its average, not the chopped one, so a run is fast and shows no ripple.
- **Speed**: the current falls behind when the motor turns fast, as in a real one. A bare motor can also miss
  full steps at some rates (near 150 a second with `stepper_bipolar` as it comes): use smaller steps, or
  begin slowly (AccelStepper does).
- Heat, the protections and the 1 ms pause after `sleep` are not modeled.

Checked: the currents at the places of the sheet's Table 2 in each setting, the pins, and a `stepper_bipolar`
turned by it (`crates/simf-netlist/tests/kit_parts.rs`).

### `l293d`: four half bridges

`X1 en12 in1 out1 gnd out2 in2 vcc2 en34 in3 out3 out4 in4 vcc1 l293d`

Drives two DC motors both ways, or a stepper's four coils, with up to 0.6 A each. An output loses 1.4 V high
and 1.2 V low at 0.6 A, typical, so a motor gets some 2.6 V less than `vcc2`. It has its diodes inside. An input that is
not wired reads high. `vcc1` is the logic's 5 V, `vcc2` the motors'. Its four GND are one pin.

There is no limit of current and no heat. The outputs change at once.

Checked: the volts of its outputs and diodes, its inputs' levels and its supply currents against its sheet's
table, and a motor driven with pulses (`crates/simf-netlist/tests/kit_parts.rs`).

### `push_button` and `toggle_switch`

`X1 a b push_button [pressed=0] [ron=100m] [roff=1T]`

`X1 a b toggle_switch [on=0] [ron=100m] [roff=1T]`

A contact between `a` and `b`: `ron` when pressed (or on), `roff` otherwise. The push
button is normally open and closes while it is pressed; the toggle switch stays as it
is set. `pressed` and `on` are live: they can be changed while the circuit runs, and
the contact moves at that instant. Contact bounce is not modeled. The default `ron` is
the contact resistance tactile switches' datasheets commonly give as their limit.

Checked: open and closed, and pressed then released during a run.

### `slide_switch`

`X1 a com b slide_switch [on=0] [ron=100m] [roff=1T]`

Two positions: `com` is joined to `a` when off, to `b` when on. `on` is live, a click in the
window. The change is at once, with no bounce.

Checked: both positions, and moved during a run.

### `keypad_4x4` and `keypad_4x3`: matrix keypads

`X1 r1 r2 r3 r4 c1 c2 c3 c4 keypad_4x4 [labels="1 2 3 A ..."] [k11=0] ... [ron=100m] [roff=1T]`

`X1 r1 r2 r3 r4 c1 c2 c3 keypad_4x3 [labels="1 2 3 4 ..."] [k11=0] ... [ron=100m] [roff=1T]`

A contact at each crossing of a row (`r1` the top one) and a column (`c1` the left one).
`k23` is the key of row 2, column 3: live, pressed on its own square in the window. `labels`
is what the keys say, row by row with spaces between: one word a key, which only the drawing
reads. There are no diodes, so three keys held at the corners of a rectangle make the fourth
look pressed, as in a real one; contact bounce is not modeled. They are no one maker's, so
they have no datasheet: a membrane keypad's contacts can have a far higher `ron`.

Checked: each key joins its row and its column and no other pin.

### `arduino_uno`: Arduino Uno board

`X1 d0 … d13 a0 … a5 v5 gnd aref reset arduino_uno firmware=sketch.ino`

An Arduino Uno: the [`atmega328p`](#atmega328p-microcontroller) at 16 MHz with the
board's fuses (without its boot loader), its pins under the header's names, and an
ideal 5 V source (`supply`) between `v5` (the 5V pin) and `gnd` standing for USB. D0–D7
are PD0–PD7, D8–D13 PB0–PB5, A0–A5 PC0–PC5, and RESET is PC6 with the board's 10 kΩ
pull-up to 5V; VCC and AVCC are on 5V and the crystal's pins are inside. Its parameters
are the chip's `firmware`, `board`, `eeprom` and fuses (`lfuse=0xDF` starts the program
about 1 ms after power-up instead of 65 ms). Wire `gnd` to ground, as any part's pin.

Not modeled: the "L" LED on D13 and its buffer, the RX/TX and power LEDs, the
USB-to-serial chip (USART0 is on D0 and D1; in a
[live run](gui-live.md#serial-monitor) the window types into D0 through 1 kΩ, as its
`[serial]` table says), the 3.3 V regulator, VIN and the barrel jack, and AVCC's
filter.

Checked: running the same programs, the board and the bare chip with its supply,
pull-up and crystal pins written out give the same voltages on every header pin, bit
for bit (`fade`, and `analog` reading A0); a test checks every header pin against the
board's pinout; D0–D5 come back on D8–D13, each with a code of its own, through a
program that copies port D to port B; and `examples/schematics/uno_pot_led.simf` runs
from the command line, its LED's PWM duty following the potentiometer.

### `arduino_nano`: Arduino Nano board

`X1 d0 … d13 a0 … a7 v5 v3v3 gnd aref reset arduino_nano firmware=sketch.ino`

An Arduino Nano (3.x): the ATmega328P in its 32-pin package (the model
`atmega328p_tqfp`), which has two analog inputs more than the Uno's, A6 and A7. They are
analog inputs only: `digitalRead` of them gives 0, as on the board. The other pins, the
crystal, the fuses, the parameters and the source on `v5` are the
[Uno's](#arduino_uno-arduino-uno-board), with a 1 kΩ pull-up on RESET, sketches compiled for
`arduino:avr:nano`, and an ideal 3.3 V source on `v3v3`.

The symbol lights the L LED (D13) and the power LED. On the board the L LED is on D13
itself, with no buffer, and takes about 3 mA from it; SimF does not put that load on the
pin. Not modeled: the USB-to-serial chip and its lights, VIN and its regulator.

Checked: the header pins against Arduino's schematic, and a sketch that reads a source of
its own on each of A0 to A7. It was not compared with a real board.

### `arduino_mega`: Arduino Mega 2560 board

`X1 d0 … d53 a0 … a15 v5 v3v3 gnd aref reset arduino_mega firmware=sketch.ino`

An Arduino Mega 2560 (R3): the [`atmega2560`](#atmega2560-microcontroller) (inside as
`mcu`, so its events are named `X1:mcu:chip`) at 16 MHz with the board's fuses (without its
boot loader), its pins under the header's names, 10 kΩ pull-ups on RESET, SDA (D20) and SCL
(D21), and ideal sources of 5 V on `v5`, for USB, and 3.3 V on `v3v3`. Its parameters are
the chip's `firmware`, `board`, `eeprom` and fuses, and `supply`.

| | Pins |
| --- | --- |
| PWM (`analogWrite`) | D2 to D13, D44 to D46 |
| `Serial`, `Serial1`, `Serial2`, `Serial3` (RX, TX) | D0, D1; D19, D18; D17, D16; D15, D14 |
| SPI (MISO, MOSI, SCK, SS) | D50, D51, D52, D53 |
| I²C (SDA, SCL) | D20, D21 |
| `attachInterrupt` | D2, D3, D18 to D21 |

In the window each serial port has a tab in the Serial monitor; what you type there goes
into D0. The symbol lights the L LED and the power LED. Not modeled: the USB-to-serial chip
and its lights, VIN and its regulator.

Checked: the header pins against Arduino's schematic; sketches that read all sixteen analog
inputs, use the four serial ports, talk to an Uno and fill more than 128 KB of flash; and a
sketch that measures its own board, run in SimF and on a real Mega.

### `esp32`: microcontroller

`X1 gpio0 gpio1 gpio2 … en vdd gnd esp32 firmware=<text>
[board=esp32:esp32:esp32doit-devkit-v1]`

Espressif's classic ESP32, with two Xtensa LX6 cores, running the program `firmware`: an Arduino
sketch, which arduino-cli compiles for `board`, or the `.merged.bin` of one, with its `.elf` beside
it. Its pins are by name, not in the package's order (the component's file lists them all), and its
supply pins are one, `vdd`. One `[[mcu]]` of the model `esp32`, whose pins have the component's names.
The chip starts as the bootloader leaves it, once EN and VDD are up. Its `[serial]` types into UART0's
RX (GPIO3) at 3.3 V and 115200 Bd. [Microcontrollers](microcontrollers.md#the-esp32) says what the chip has
and what is not modeled, and its values come from Espressif's TRM v5.9 and datasheet v5.3
(`library/components/datasheets.md`). The tests of `crates/simf-netlist/tests/esp32.rs` compile
sketches and check the pins, the ADC, the PWM, the serial lines, the buses, the tasks and the restarts in
circuits; those of `crates/simf-xtensa` run 114 instructions on inputs whose results were measured on a
real ESP32.

### `esp32_devkit_v1`: ESP32 DevKit V1 board

`X1 en vp vn d34 d35 d32 d33 d25 d26 d27 d14 d12 d13 gnd vin d23 d22 tx0 rx0 d21 d19 d18 d5 tx2 rx2 d4
d2 d15 v3v3 esp32_devkit_v1 firmware=<text> [board=esp32:esp32:esp32doit-devkit-v1]`

The 30-pin ESP32 board sold as "DOIT ESP32 DEVKIT V1": the [`esp32`](#esp32-microcontroller) (inside as
`esp32`, so its events are named `X1:esp32:chip`) with its header's pins under the board's names, down
the left side from EN and up the right one from D23, its two GND pins as one. VP and VN are GPIO36 and
GPIO39, TX0 and RX0 GPIO1 and GPIO3, TX2 and RX2 GPIO17 and GPIO16. An ideal 5 V source (`supply`) between
`vin` and `gnd` stands for USB, and an ideal 3.3 V one between `v3v3` and `gnd` for the regulator.

`rst` and `boot` are live: in a [live run](gui-live.md) they are the EN and BOOT buttons on the symbol.
Its [lamps](#lamp-lights-on-the-symbol) are the red power light and the blue one on GPIO2 (the sketch's
`LED_BUILTIN`), which is lit while the pin is above 1.65 V. Its `[serial]` types into RX0 through 100 Ω.

The board has no schematic from a manufacturer: EN's 10 kΩ and 1 µF and RX0's 100 Ω are those of
Espressif's own boards, an assumption. Not modeled: the USB chip and the two transistors with which it
restarts the board for an upload, the load of the two lights, the regulator's limits.

### `esp32c3_devkit`: ESP32-C3 DevKit board

`X1 v3v3 io2 io3 rst io0 io1 io10 v5 gnd tx rx io9 io8 io7 io6 io5 io4 io18 io19
esp32c3_devkit firmware=<text> [bin=<text>]`

An ESP32-C3 board laid out as Espressif's ESP32-C3-DevKitM-1 (its user guide and
schematic V1.0, see `library/components/datasheets.md`): the
[`esp32c3`](#esp32c3-microcontroller) (inside as `c3`, so its events are named
`X1:c3:chip`), its header pins under the board's names (J1 on the left of the symbol,
J3 on the right, every GND one `gnd` pin), and an ideal 5 V source (`supply`) between
`v5` and `gnd` standing for USB, an ideal 3.3 V one between `v3v3` and `gnd` for the
regulator. IO0–IO10 are GPIO0–GPIO10, IO18 and IO19 GPIO18 and GPIO19, TX GPIO21 and RX
GPIO20; GPIO11–GPIO17 (the module's flash) are not on the headers. RST is the chip's EN
with R5 (10 kΩ to 3V3) and C6 (1 µF to GND), so the chip starts 13.9 ms after power-up;
GPIO8 has R20, 10 kΩ to 3V3. The chip runs with `usb=0`: the board's USB connector goes
to a USB-to-UART bridge on UART0, so esp-println prints on UART0. Its parameters are the
chip's `firmware`, `bin` and `mac`, and `supply` (5 V; only the power lamp follows it, the
3.3 V source being ideal).

`rst` and `boot` are live (`control = "press"`): in a [live run](gui-live.md) they are
the RST and BOOT buttons on the symbol (its `controls`), RST shorting EN to GND and BOOT
GPIO9 to GND (100 mΩ). BOOT held while the chip starts puts it in its download mode, as
the chip's [strapping](microcontrollers.md#the-esp32-c3) says. Its two
[lamps](#lamp-lights-on-the-symbol) are the power LED, lit while 5V is above 4 V, and
the RGB LED, decoding SK68XX data on IO8, which esp-hal's driver for it (`esp-hal-smartled`)
sends with the RMT. Its `[serial]` types into RX
on UART0 at 115200 Bd and 3.3 V through 100 Ω, the bridge's drive (the CP2102N's Table 3.7: at
most 0.7 V below its supply at 7 mA).

Not modeled: the bridge chip itself and its auto-program transistors on EN and GPIO9
(off while the PC leaves DTR and RTS alone), the board's capacitors, the regulator's
limits, the Schottky diode after the USB connector, and the radio.

Checked (`crates/simf-netlist/tests/esp32c3.rs`): the board powers its chip, which
prints on UART0; held in BOOT at power-up it waits in download mode; held in RST it does
not start. The window's tests (`crates/simf-gui/tests/esp32c3.rs`) press RST and BOOT
on the symbol, light the power lamp, type into UART0 through an echo program, and run
the start page's example: its LED blinks every 500 ms, UART0 counts, and BOOT prints
"button".

### `dc_voltmeter`, `ac_voltmeter`, `dc_ammeter` and `ac_ammeter`: meters

`X1 p n dc_voltmeter [window=100m] [rin=0]`, and the same for the other three.

The [meters](gui-instruments.md) of the window's Instruments category. A voltmeter
reads V(p) − V(n); with `rin` above 0 it is that resistance between `p` and `n`, and
otherwise nothing at all. An ammeter reads the current in at `p` and out at `n`: its
0 V source `sense` (`I(X1:sense)`) from `p` to an internal node `m`, then `rin` from
`m` to `n`, or, with `rin = 0`, a second 0 V source. `window` (100 ms, at most 10 s)
is the time each reading is taken over: the mean for the DC meters, the RMS of the AC part for
the AC ones.

Checked: an ideal voltmeter leaves every result of a circuit bit for bit as it was;
`rin = 1k` across the lower half of a 1k/1k divider of 5 V reads 5 · 500/1500 V; an
ammeter in series with 1k + 1k from 5 V reads 2.5 mA, turned round −2.5 mA, and with
`rin = 1k` 5/3 mA (`crates/simf-netlist/tests/components.rs`). The window's readings
are checked against arithmetic, and against the mean and the RMS worked out from the
exported netlist run as `simf run` runs it (`crates/simf-gui/tests/meters.rs`).

### `signal_generator`

`X1 p n signal_generator [shape=sine] [frequency=1k] [amplitude=1] [offset=0] [duty=50]
[symmetry=50] [rise=10n] [rout=0] [output=1]`

The [signal generator](gui-instruments.md#signal-generator) of the window's Instruments
category: a `[[generator]]` from an internal node `s` to `n`, and a relay from `s` to
`p` that is OUTPUT. `amplitude` is peak to peak; `duty` and `symmetry` are in % (the
file divides them by 100 for the `[[generator]]`). The relay is open (1 TΩ) with
`output = 0`; closed, it is `rout`, or 1 µΩ when `rout` is 0 (a switch's resistance
must be above 0), so a 1 kΩ load gets the wave to a part in 10⁹.

Checked: through a 1 kΩ load, each shape matches its formula at every time point;
`.op` gives the offset and `.ac` amplitude/2; `rout = 50` into 50 Ω halves the wave, and
`output = 0` gives the load nothing (`crates/simf-netlist/tests/components.rs`). The
window's panel is checked against arithmetic on the wave and against the scope, the
meters and the exported netlist run as `simf run` runs it
(`crates/simf-gui/tests/generator.rs`).
