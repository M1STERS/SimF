# Schematics

A schematic is a `.simf` file: parts, wires, junctions, net labels, grounds and texts on a
grid, and the simulation to run, if any (without one it runs the default transient,
`.tran 0 1`). SimF simulates it by writing its **netlist**, the same
text you could write by hand, and reading that as it reads any netlist. So a schematic
and its exported netlist give the same results, when the netlist is run from the
schematic's folder with the same `--lib` folders.

```sh
simf run filter.simf --raw filter.raw   # simulate a schematic
simf netlist filter.simf                # print the netlist it is simulated from
simf netlist filter.simf -o filter.cir  # or write it to a file
simf-gui filter.simf                    # open it in the window
```

Every command that takes a netlist (`simf run`, `simf build`) takes a schematic too,
with the same options (`--lib`, `--arduino-cli`, ...). Examples are in
`examples/schematics`.

## The window

`simf-gui` opens a schematic, or without one the **start page**: New circuit, Open…, the
last 8 files opened or saved (kept in `%APPDATA%\SimF\recent.toml` on Windows,
`~/.config/SimF/recent.toml` elsewhere, never in a schematic), and the built-in examples,
each opened as a copy saved in a folder you choose (**File → Examples** has them too, and
**File → Start page** shows the page again; see [The window](gui.md#start-here)). The **toolbar** across the
top holds the tools on the left and, on the right, **Play**: a schematic needs no
simulation command to run (see [Running simulations](gui-running.md)). The **parts
list** on the left shows every part that can be placed, each with its symbol, in categories: Basic, Lights and switches, Semiconductors, Power (the
sources and the ground), Sensors, Integrated circuits, Logic ICs, Instruments (the [meters](gui-instruments.md)), Boards and chips,
then any category a component file names that SimF does not know, Other parts
(components that name none), and last the SPICE elements a first circuit does not need
(B, E, G, F, H, S, W). Logic ICs and the SPICE elements start closed; a click on a
category opens or closes it. A component is listed by its `title` and put in its
`category` (see [`[component]`](components.md#component)); every component the
schematic's folder can use is there (see
[Where SimF looks](components.md#where-simf-looks)). **Search parts** keeps the parts
whose name, letter, description or category has a word starting with what is typed
(`led` finds the LED, not the controlled sources; `595` finds the 74HC595), in
every category, closed ones too.

The middle shows the schematic. Each part has its name and its value; a component
shows its `title` for a value (`DC voltmeter`), or its file's name when it has none. A chip
drawn as a box has its name above it and its title below, or the first word of a title
wider than the box (`74HC595`); on its side, it has both at its
right, and the names of its pins run along them. Pin names too long to face each other
are written smaller.
The oscilloscope and the signal generator show only their name. The right
pane shows what is selected, with the component's file name. With nothing selected it
shows the circuit: its title, how many parts it has, its analysis if it has one, and
buttons for **Circuit properties…** and **Advanced analysis…**. During a
[live run](gui-live.md) both panes give their room to the sheet. The **drawer**
below the sheet has a tab at a time: **Messages** (the mistakes that stop the netlist,
whose parts are drawn in red, its warnings, and the problems of the last run, with
their count beside the tab), **Serial monitor** (a pane for each chip on the schematic,
see [Live runs](gui-live.md#serial-monitor)), **Graphs** (the waveform viewer, once there
are waveforms), **Libraries** (under the code of a program, see [The Code
tab](gui-code.md#libraries)), **Instruments** (once there is an oscilloscope or a signal
generator, see [Instruments](gui-instruments.md)) and **Netlist** (what a run reads). It starts folded down to its row of tabs when
the schematic has no messages; a click on a tab opens it there, a click on the tab
shown folds it again. It opens on Graphs when a run gives results, on Messages when
one fails, and on Serial when a live run starts with a board's USB-serial line. The status line and the tool's hint are beside the tabs; where the whole hint does not
fit, a shorter one takes its place, and the pointer over it shows it all; in a small window
there may be room for neither.

In a dialog the main button is in the lower right corner, with Cancel beside it. Enter
presses the main one (or the button you went to with Tab), and Esc cancels. Two differ: in a field of several lines Enter
starts a new line, and the question before a [chip's page](gui-live.md) opens in your
browser needs a click, because the page asked it, not you.

The menus show the key of each item that has one:

| Menu | What is in it |
| --- | --- |
| **File** | new, open, the recent files, the examples, the start page; save, export the netlist, the circuit's title and directives; waveform files; quit |
| **Edit** | undo and redo, the clipboard, delete, select all, rotate, mirror; on the Code tab, the code's own |
| **Place** | **Part…** (goes to the search of the parts list) and the tools: wire, label, text, ground, junction, probe; reload the component library |
| **Simulate** | Play, Pause, Stop, Run for…, Advanced analysis…, the solver (see [Running simulations](gui-running.md)) |
| **View** | Circuit or Code; **Panels** hides or shows the parts list and the property pane, and opens a tab of the drawer; fit and zoom the sheet; operating point values; the interface's size, the theme and [Appearance](gui-appearance.md) |
| **Help** | **Keyboard shortcuts** (F1: every key, by the place it works in), the examples, [updates](gui.md#updates), about SimF |

The next window opens as the last one closed: its size (or filling the screen), the panels
hidden, and the size the parts list, the property pane, Appearance and the drawer's tabs were
dragged to. (On macOS it does not come back filling the screen.) Where it opens is the system's
choice. The drawer still opens by itself when there is something to show. **File → Open waveforms…** shows a `.raw` file
in the Graphs tab (see [Waveforms](waveforms.md)); one-letter keys then act on
what the pointer is over. **File → Open…** also opens a netlist, as text. Closing the
window, opening another file or starting a new one with unsaved changes asks first.

## Editing

Every change is one step of **undo** (Ctrl+Z) and **redo** (Ctrl+Y or Ctrl+Shift+Z);
a drag is one step, however far it goes.

| Tool or action | How | What it does |
| --- | --- | --- |
| Select | S, Esc | Click an item to select it, Shift+click to add or remove one. Drag on empty sheet to select what lies **entirely** inside the box (Shift adds). Drag a selected item to move the selection. |
| Place | click a part in the list | The part follows the pointer; a click places it (named `R1`, `R2`, ...), and the next one follows. R turns it, M mirrors it, Esc or a right click stops. |
| Wire | W | Click where it starts, then at each corner. Between clicks it runs horizontally, then vertically (Space flips that), or finds a way round what it would run into (below). A click on something that connects (a pin, a wire, a label, a ground, a junction) ends it there; so do a double click and Esc. A right click takes back its last segment. |
| Label | L | Click where it goes and type the net's name; Enter places it. It turns to the side of its point that is free; R turns it before the click, M swaps left and right. |
| Text | T | Click where it starts and type it; Enter places it, and so does a click elsewhere; Esc drops it. It is a title or a note: it connects nothing. The right pane changes its words (several lines too) and its size: normal, heading or title. It grows and shrinks with the zoom. |
| Ground, Junction | G, J | Click where it goes. A junction joins wires that cross there. |
| Probe | P | A click on a wire places a voltage probe, on the end of a pin a current probe; they show their values after a run (see [Probes](gui-running.md#probes)). |
| Rotate, Mirror | R, M | One part turns a quarter turn clockwise, or mirrors left to right, about its position; several items about the middle of the selection. Four turns give the items back where they were. A voltage probe alone turns its tag, and a label alone turns about its point. A text is always level: turned with other items it only changes its place, and alone it stays. A probe on the pin of a part turned alone stays where it was, as a label does. |
| Delete | Del, Backspace | Removes the selection. The wires of a deleted part stay; its current probes go with it. |
| Cut, Copy, Paste | Ctrl+X, Ctrl+C, Ctrl+V | The clipboard holds the items as a `.simf` file's text, so they paste into another window too. Paste puts their top left corner at the pointer (from the menu: where the pointer last was on the sheet), selected; a part whose name is taken gets the next free one (`R1` → `R2`, `XPOT` → `XPOT1`). Title, command and directives are not copied; a part's current probes go with it, and a current probe alone is not copied. |
| Select all | Ctrl+A | |
| Pan, zoom | middle drag, right drag (with Select), or Space and drag; the wheel | |

When a panel opens where the whole circuit was, the circuit is fitted in what is left of the
sheet. While any part of it is still in sight, your zoom and place stay as they were.

One-letter keys do nothing while a text field has the keyboard: there they are typed.
Esc in a field leaves it as it was.

**A wire goes round what it would connect to.** Between two clicks it passes no pin, wire
end, label, ground or junction, runs along no other wire and turns on none, since each of
those would connect. It also keeps off the parts, the labels and the voltage probes where it
can. It may cross a wire: that connects nothing. The wire is drawn as it will be before the
click; click on the way to choose another. An end with wires of its own on every side is
reached along those. Where no way is clear (a pin with other pins on all its sides, for
example), the wire shows in red and a click draws nothing; the status line says why.

**Moving keeps what is connected.** A wire with an end on a moved pin (or on a moved
wire's end, label, ground or junction) has that end follow. A wire that was
horizontal or vertical stays so: it gets one corner instead of turning slanted, placed
where the new piece passes over no other connection point and through no part. The
corner goes first at the far end, so the wire still leaves the moved pin in its old
direction; when neither place is clear the wire turns slanted. A label, ground or
junction on a moved pin moves with it. A wire that stretches is first cut at whatever
connects on it (a pin, another wire's end, a label, a ground, a junction), so that
those stay on the end of a piece. A moved pin that touched a part that stays (pin to
pin) or sat on a wire that stays, and anything that stays on a wire moved whole, gets a
new wire back to where it was (with one corner when the move is slanted). A wire
dragged across the sheet, and such a new wire, may pass over other things, and then
connects to them, as drawn (see [What connects](#what-connects)): no connection is
lost, but one may be made.

**Wires stay tidy.** A wire of no length is not drawn; a new wire along an existing
one, overlapping it, joins it into one wire, unless that would leave another wire's
end, which ended on one of them, only crossing the joined wire. Joining never changes
what is connected.

**The right pane** shows what is selected; with nothing selected it says so, and that
the circuit's own values, its title and directives, are in **File → Circuit
properties…** (its simulation command, if it has one, is in **Simulate → Advanced
analysis…**). For one part it shows its name, turn, and value (an element's: the rest
of its netlist line) or parameters (a component's: each with its default greyed, its
unit, its range, whether it is live, and its description on hover). A field's change
is made when the field is left (Enter, Tab, a click elsewhere, or Play), unless it is a
name that cannot be used: that waits in its field. Names are checked as
the netlist checks them; parameters too, **with the netlist's own messages**, as you
type: a value out of range, a formula that cannot be evaluated (it may use the
directives' `.param` lines, also those of the files they include), a missing text. The message is shown under the field, in
Messages, and the part is drawn in red. An element's value is checked when the
netlist is read.

A new element starts with a value it runs with (R `1k`, C `1u`, L `1m`, V `5`, I `1m`,
B `V=0`, E and G `1`); D, Q, M, S, W, F and H need a model or a controlling source, and
start empty.

## Symbols

Each part is drawn with its **symbol**, which also says where its pins are. The SPICE
elements' symbols ship with SimF (`library/symbols`, drawn for SimF in the usual ANSI
style); a component file gives its own in `[symbol]` (see
[`[symbol]`](components.md#symbol-how-a-schematic-draws-it)); a component without one is
a **box** with its pins round it: a two-pin part is a small upright box with its first
pin at its position and its second four grid units below; any other part has its first
half of pins down the left side, one grid unit apart from its position, and the rest up
the right side, six units to the right, as an IC's pins go round its package, each pin
labeled inside. The ATmega328P, the 74HC parts, the NTC, the relay and the 555 are
boxes.

Where the elements' pins are, in grid units from the part's position (x to the right,
y down), before it is turned or mirrored:

| Element | Pins |
| --- | --- |
| R, C, L, V, I, B, F, H, W | first pin (0, 0), second (0, 4) |
| D | a (0, 0), k (0, 4) |
| E, G | p (0, 0), n (0, 4), cp (−3, 1), cn (−3, 3) |
| S | p (0, 0), n (0, 4), cp (−3, 1), cn (−3, 3) |
| Q | c (2, 0), b (0, 2), e (2, 4) |
| M | d (2, 0), g (0, 2), s (2, 4), b (3, 2) |
| ground | its point |

A transistor is drawn as an NPN or N-channel MOSFET unless one of the schematic's
directives defines its model (the first word of its value) as `PNP` or `PMOS`
(`.model QP PNP(...)`); a model from an included file is not looked into. Only the
drawing changes: the pins are the same. `examples/schematics/symbols.simf` shows every
element's symbol and a sample of the components'.

## The file

```toml
format = 1
title = "LED on D9"                  # optional: the netlist's title line

[simulation]
command = ".tran 0 2"                # optional: the analysis, as in a netlist
directives = [                       # other lines, written after the parts
    ".model red D(Is=1e-19 N=1.8)",
]

[[part]]
name = "R1"
element = "R"                        # a SPICE element...
at = [12, 4]                         # its position, in grid units (y downward)
rotation = 90                        # 0, 90, 180 or 270, clockwise; default 0
mirror = false                       # left and right swapped, before the rotation
value = "220"                        # the rest of its netlist line

[[part]]
name = "XU1"
component = "atmega328p"             # ...or a component file
at = [0, 0]
parameters = { firmware = "sketch/sketch.ino", lfuse = "0xDF" }

[[wire]]
from = [12, 4]
to = [12, 10]

[[junction]]
at = [12, 6]

[[label]]
name = "vcc"
at = [3, 3]
rotation = 180                       # the way it goes from its point: 0 right, 90 down,
                                     # 180 left, 270 up; default: the side that is free

[[ground]]
at = [12, 10]

[[probe]]                            # a voltage probe: the net at its point
at = [12, 6]
rotation = 90                        # its tag's side: 0 above, 90 right, 180 below, 270 left

[[probe]]                            # a current probe: the current at a part's pin
part = "R1"
pin = "p"

[[text]]                             # a title or a note
at = [0, -4]                         # the upper left corner of its first letter
text = "Light sensor"
size = "heading"                     # normal (the default), heading or title
```

- **Elements** are the SPICE elements with a fixed number of nodes, by their letter:
  `R`, `C`, `L`, `D` (pins `a`, `k`), `V`, `I`, `B`, `E` and `G` (`p`, `n`, then the
  controlling `cp`, `cn`), `F`, `H`, `S` (like `E`), `W`, `Q` (`c`, `b`, `e`) and `M`
  (`d`, `g`, `s`, `b`); the others have `p` and `n`. `value` is the rest of the
  element's line, written as in a netlist (`PULSE(0 5 0 1n 1n 1m 2m)`, `QN`, `Vsense
  10`).
- **Components** are component files (see [Writing components](components.md)), found
  as a netlist in the schematic's folder finds them.
  `parameters` gives the values that differ from the defaults, as text or numbers; text
  parameters (a firmware's file) are quoted in the netlist.
- **Names** are what the window shows: letters, digits and `_`, starting with a letter,
  each part's its own in any case. A new part gets its component's `prefix` and the
  first free number (`LED1`, `Uno1`, `Scope1`; see [`[component]`](components.md#component)),
  an element its letter (`R1`). The netlist line puts SPICE's letter in front only when
  the name does not start with it already, in any case: `LED1` is written `XLED1`, a
  resistor named `Load` is `RLoad`, while `R1` and an older file's `XUNO` are written as
  they are. A run names parts that way (`I(XLED1:a)`); the window shows the sheet's
  names (`I(LED1:a)`). Two names that would be written the same (a component `R1` and a
  component `XR1`) are refused: rename one.
- **Directives** are lines written into the netlist as they are: `.model`, `.param`,
  `.include`, `.step`, `.options`, `.ic`, couplings (`K`), `POLY` sources, comments.
- **Paths** in parameters and directives are relative to the schematic's folder, as in
  a netlist in that folder.
- **Labels** are drawn as a line one grid step long to a small diamond, with the name past
  it. Only the label's point connects. Without `rotation` a label goes where nothing leaves
  its point and where it covers the least, and moves when a wire comes that way; turning it
  (R, M) writes `rotation`. A name above or below its label runs upwards where there
  is no room for it level.
- **Texts** are for the reader: they are not in the netlist, lie under everything else, and
  move only when they are moved themselves. SimF 0.1.0 does not know them and refuses a file
  that has one; a file without them is as it was.
- **Probes** (see [Probes](gui-running.md#probes)) are for the window: they do not change
  the netlist, and `simf run` and `simf netlist` ignore them. A voltage probe has `at`
  and, if not 0, `rotation`; a current probe has `part` and `pin` (a pin's name: see
  [Symbols](#symbols), or the component's file), and turns with its part. A probe on a
  part the file does not have is refused.

### A part's settings

An instrument's panel is set on the part, in `settings`: how an
[oscilloscope](gui-instruments.md#oscilloscope) was left, for example.

```toml
[[part]]
name = "X1"
component = "oscilloscope"
at = [14, -1]
settings = { "a.scale" = "0.5", time = "0.0005", "trigger.level" = "2.5", measure = "freq:a,duty:a" }
```

Settings are for the window, as probes are: they are not in the netlist, so they do not
change a run, and `simf run` and `simf netlist` ignore them. Each is text. Only those
that differ from their defaults are written. A setting the window does not understand
is put back to its default, with a warning in the Messages tab; the file still opens.

An oscilloscope's settings:

| Key | Values | Default |
| --- | --- | --- |
| `a.on` … `d.on` | `true`, `false` | on when the channel's pin has a wire (`A` when none has) |
| `a.scale` … | volts per division, `0.001` to `100` (the knob steps 1-2-5) | `1` |
| `a.position` … | divisions, −4 to 4 | `0` |
| `a.coupling` … | `dc`, `ac`, `gnd` | `dc` |
| `a.invert` … | `true`, `false` | `false` |
| `selected` | `a` … `d` | the first channel that is on |
| `time` | seconds per division, `1e-6` to `10` (the knob steps 1-2-5) | `0.001` |
| `delay` | seconds, up to 50 divisions either way | `0` |
| `trigger.source` | `a` … `d` | the first channel that is on |
| `trigger.slope` | `rising`, `falling` | `rising` |
| `trigger.level` | volts | `0` |
| `trigger.mode` | `auto`, `normal`, `single` | `auto` |
| `measure` | `kind:channel`, comma-separated, up to 5; kinds `freq`, `period`, `duty`, `max`, `min`, `vpp`, `mean`, `rms` | none |
| `cursor.mode` | `off`, `time`, `voltage` | `off` |
| `cursor.source` | `a` … `d` | `a` |
| `cursor.a`, `cursor.b` | seconds from the screen's centre, or volts | `0` |

A change of settings marks the schematic as changed but is no step of Undo; Undo and
Redo keep the settings as they are.

Unknown keys, a missing `format` or a newer one are refused, with the line. SimF writes
keys and items in a fixed order, so a file it wrote reads and writes back to the same
bytes, and changes show as small differences.

## What connects

- A wire's two ends are connected.
- A wire end, a pin, a junction, a label or a ground connects to everything at its
  grid point: other wire ends, pins, labels and grounds, and any wire passing through
  that point.
- **Two wires that cross**, neither ending there, are **not** connected, unless a
  junction is at the crossing. The window draws a dot where three or more wire ends,
  wires and pins meet, and at every junction.
- Labels of the same name, in any case, are one net wherever they are. A ground, or the
  label `0`, is node `0`.

## Net names

A net is named by its label, `0` if it is grounded, `nc_<part>_<pin>` in lower case
if it is a pin connected to nothing else (`nc_xu1_pc6`; `_2` is added if another net
already has that name), and otherwise `n1`, `n2`, ... in order of their topmost, then
leftmost, point, skipping names that labels use. Results use these names (`V(out)`,
`V(n2)`): label the nets you want to plot. Where items are in the file never changes a
name.

**Mistakes** stop the netlist, each naming the part, label or directive: two
different labels on one net, a label on a grounded net, two parts whose names differ
only in case, two parts that would have the same netlist name (two components named
`R1` and `XR1`), a component that cannot be found, a value, directive, title or command of
more than one line, a directive or command starting with `+` (which would continue the
line before it), a coordinate beyond ±1,000,000. **Warnings** do not
stop it: a pin connected to nothing, a wire end touching nothing, a label or ground off
every wire and pin.

## Exporting a picture

**File → Export image** writes a picture of the whole circuit, whatever part of it the window
shows:

- **On white…** uses SimF's light colours, for a document or a printer.
- **In this theme's colours…** uses the colours the window has now.

Choose the kind of file in the dialog. A **PNG** opens everywhere: it has 40 pixels for each step
of the grid, and fewer on a sheet so large that it would pass 40 million pixels. An **SVG** stays
sharp at any size, and its texts are texts: it is the one to edit in a drawing program. An SVG
names its typeface and does not contain it, so another program may show another one, at the same
width.

The picture has the parts, wires, labels and their names, without the grid. Lights and displays are
off, as before Play: the picture does not have what a run adds, such as glowing LEDs, meters' readings or a scope's trace.

## Exporting the netlist

**File → Export netlist** and `simf netlist -o` write the netlist SimF simulates. It
names files (a firmware, an `.include`) as the schematic does, relative to the
schematic's folder: export it there, or the window warns which paths it would not
find. An error the netlist reader finds in the schematic's netlist names the part,
directive or analysis of that line (`part R1: ...`).

**No analysis.** A schematic with no command and no directive that is an analysis
(`.op`, `.dc`, `.ac`, `.tran`, in any case) gets the default transient, `.tran 0 1`,
as its command line: in the window's Netlist tab, in the exported netlist, and in
`simf run`. `simf run` and `simf netlist` say so on stderr
(`note: x.simf has no simulation command: ran .tran 0 1 (the default)`). A netlist
file (`.cir`) is not changed: without an analysis it is still an error. An analysis
in a file that a directive includes (`.include sim.cir`) is not counted: the default
is added beside it, and Play refuses the two; write the analysis as the command.
