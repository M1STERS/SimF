# Running simulations

`simf-gui` runs a schematic, or a netlist opened as text, and shows the results below
it in the [waveform viewer](waveforms.md). The window runs the same netlist through the
same code as `simf run`, so it gets the same results, bit for bit: a test opens every
circuit of `tests/circuits` in the window (those whose vendor models are installed), runs
it and compares the two. (A probed component pin adds a 0 V source to the circuit, which
can change the last digits of the other results: see [Probes](#probes); an LED's pin is
always probed so.) **Play** runs a schematic [live](gui-live.md), kept to real time,
while its parts are worked with the pointer.

## Play, Run for and Advanced analysis

A schematic needs no simulation command. **Play** (F5, the orange button on the
toolbar) runs it [live](gui-live.md): in real time until **Stop** (Esc), with
**Pause** (F6), while its parts are worked with the pointer. Two more ways to run are
in the **Simulate** menu, for when the results matter more than watching:

- **Run for…** (Shift+F5) asks for a time (`500m`, `2`, `10u`; Enter runs) and runs a
  transient that long, `.tran 0 <time>` in place of the schematic's command, as fast
  as it can. Its first value is the stop time of the schematic's own `.tran`, or the
  default transient's; after that, the last time run, until the window closes. It is
  not saved in the file.
- **Advanced analysis…** holds the schematic's simulation command, written with
  these fields:

| Analysis | Fields | Writes |
| --- | --- | --- |
| Transient | time step, stop time, start of saving, maximum step, `uic` | `.tran 0 10m 0 1u uic` |
| AC | spacing (decade, octave, linear), points, start and stop frequency | `.ac dec 20 10 100k` |
| DC sweep | source, from, to, step | `.dc V1 0 5 0.1` |
| Operating point | none | `.op` |

Its **Run** saves the command in the schematic (one undo step) and runs it; **Clear**
removes it. The dialog reads the command already there, so a command written in it can
be read back and changed. A command the fields cannot hold (several analyses, a nested
`.dc`) is shown as text to edit by hand. Mistakes in the fields are named before it
runs.

**The default transient.** A schematic with no command, and no directive line that
is an analysis (`.op`, `.dc`, `.ac`, `.tran`), runs `.tran 0 1`: one second, with
time steps of at most 20 ms where nothing in the circuit asks for finer ones (the
edges of sources, a microcontroller's pins, switches). The Netlist tab, **Export
netlist…** and `simf run` all use it, so the exported file runs as the window does.
What Play runs:

- a schematic whose command is a `.tran`: that `.tran`, so its time step and maximum
  step are kept; its stop time is the live run's time scale;
- any other schematic (no command, or `.op`, `.dc`, `.ac`): the default transient, in
  place of the command for that run only. The file keeps its command, and Run (in
  **Advanced analysis…**) still runs it;
- a schematic with an analysis among its directives, or a `.step`: refused, with the
  reason in Messages. Play runs one transient, once; Run for… and Advanced analysis…
  run the others.

A run started by **Run for…** or **Advanced analysis…** goes on in the background:
the window can still be used, and a progress bar on the toolbar says what it is doing
(`.tran: 3.2 ms of 10 ms`, `.ac: 40 %`, `3 of 12 runs done` for a `.step`) and for how
long. **Stop** (Esc) ends it; a stopped run gives no results and the previous ones stay
on screen. Compiling a microcontroller's firmware cannot be stopped halfway: Stop takes
effect when the run itself starts. Run for… runs the analyses written in the
directives too, as the netlist does. It runs a plain `.tran 0 <time>`: the command's
own maximum step and `uic` are not kept (Play keeps them).

**Simulate → Linear solver** and **Threads for .step** change the speed, not the
results. They last until the window closes; they are not saved in the schematic.

## Problems

When a run fails, the drawer below the sheet turns to **Messages**, which lists why, as `simf run` would say it, and the
parts, wires and the command it is about are drawn in red: a bad value names its part
(`part R2: ...`), a node with no path to ground draws that net's wires. A click on a
problem selects what it is about and brings it into view; on a mistake in the analysis,
it opens **Advanced analysis…**. Warnings (`.ac` with no `AC` source, `ic=` without `uic`)
are listed in the same way, and the run's results are shown anyway. One of them is a
circuit with **no operating point**, an oscillator such as an astable 555 or a ring of
inverters: its transient starts from power-on (every node at 0 V, then the supply
rises in the first step), and the warning names what kept changing (see
[Circuits without an operating point](components.md#circuits-without-an-operating-point)).

A message about a line of the netlist names what is written there: `directive 2:` for
the second directive line of the schematic, the analysis it ran
(``the analysis `.tran 0 1`:``, which may be Play's default or Run for…'s length),
or the part.

## Results

Each analysis's results go to the viewer, a `.step`'s runs as one family of curves.
Running again (after an edit, say) keeps the panes and the traces that were shown,
by name, with the new values. **File → Save results as…** writes the last run's
results as `simf run --raw` would: one `.raw` file, or one per analysis
(`out.tran.raw`, `out.ac.raw`, ...) when there are several. With a name that ends in
`.simr` it writes everything in one file, with the step values, the events and the warnings.

## Values on the schematic

After an operating point (`.op`), every net's voltage is written on one of its wires
and every two-pin part's current beside it (**View → Operating point values** hides
them). With a `.step`, they are the first run's. After a transient or a DC sweep,
hovering over a wire tells its voltage at cursor 1 of the viewer, or at the end of the
run without a cursor.

**The last run's results stay current while the circuit is the same**: while the
schematic's netlist, but for its analysis line, is the one that ran, line for line.
Moving a part, adding a probe or a junction that joins nothing, or changing the
analysis keeps them; changing a value, a wire that changes what is connected, or a
move that renumbers an unnamed net (they are numbered in reading order) does not. Then
the values on the schematic turn grey, probes go blank and hovering shows nothing:
they would be the values of another circuit, or of another net. A run brings them
back.

## Probes

The **Probe** tool (P) places probes on the sheet. A probe stays with the schematic
(it is saved in its file), shows its value on its tag after a run, and is plotted with
a double-click.

- **A click on a wire**, label, ground or junction places a **voltage probe** there: a
  dot on the wire and a tag (`V` until it has a value), reading the voltage of the net
  at that point, `V(out)`. It reads whatever net its point is on: off every wire and
  pin it reads nothing, and its tag turns yellow (the pointer over it says why). A
  click where two wires cross without a junction is refused: it could be either net.
- **A click on the end of a pin** (within 8 pixels) places a **current probe** on that
  pin: an arrow along the pin and a tag. It belongs to the part: it moves with it,
  turns with it and is deleted with it. A pin end wins over a wire ending on it: click
  the wire away from the pin for its voltage. What it reads:
  - a two-pin part (resistor, capacitor, diode, source...): `I(R1)`, the current that
    flows into its first pin and out of the second; both pins give it;
  - a transistor: `Ic(Q1)`, `Ib(Q1)`, `Ie(Q1)`; `Id(M1)`, `Ig(M1)`, `Is(M1)`,
    `Ib(M1)`: the current into that pin;
  - a controlled source or a switch: its output current at its output pins; its control
    pins draw none, and a click there places nothing and says so;
  - a component or subcircuit (a potentiometer, an op amp, the Arduino): `I(X1:a)`,
    the current into its pin `a`. SimF only records such a current when asked: every
    run records the pins that have probes, through an ammeter (a 0 V source) in series
    with the pin. A part that glows (an LED, whose component file has a `[glow]`
    table) has its glow pin's current recorded in every run, probe or not.

  **The arrow shows which way a positive value flows**: into the part, but for the
  second pin of a two-pin part, where `I(R1)` flows out. A negative value flows the
  other way.
- A click on a probe selects it.

Each probe placed is one step of undo. A voltage probe moves when it is dragged, and
when the point it is on moves (a wire's end, a pin, a label, a junction); one in the
middle of a wire stays where it is when the wire is moved. R turns its tag a quarter
turn clockwise and M mirrors it left to right; Del deletes it. Copying a current probe
takes it only with its part. With a probe selected,
the right pane shows what it reads, its value and why it has none, with **Plot in
Graphs**, **Turn tag** and **Delete** (the pane is not shown during a live run).

**Values on the tags.** After a run of the circuit as it is (see
[Values on the schematic](#values-on-the-schematic)), each tag shows its signal's
value, in cyan:

- after a transient or a DC sweep: at cursor 1 of the viewer, or at the end of the run
  without a cursor (the pointer over a probe says which);
- after an operating point: its value (a `.step`'s first run);
- during a [live run](gui-live.md): the newest value.

A tag shows only `V` or `I`, greyed, before any run, after an AC analysis
(which gives no single value: plot it), and while the results are of another circuit;
the pointer over it, or the right pane when it is shown, says why. A pin probed after the run (on a
component) has no value until the next run records it. When a live run stops, the tags
go blank too, until the next run (its points stay in Graphs).

**Plotting.** A double-click on a probe (with the Select or Probe tool) plots its
signal in Graphs. When a run's results come in and Graphs shows nothing yet (its
first run, or every pane emptied), it shows the probes' signals, voltages first; a
viewer already arranged is kept as it was.

**A quick look without a probe**: a click with Alt held, in any tool, plots what is
under the pointer, as a probe there would read it, and places nothing. After an
operating point it writes the value in the status line instead. A component's pin that
the last run did not record is run again with an ammeter, and plotted once the run is
done (during a live run, from the next run on); such a pin stays recorded until another
file is opened or a new one started, and a pin the part no longer has (it was replaced
by another) is left out. Of several pin ends
near the click, the nearest is taken; where pins of two parts meet at one point, the
pin of the part whose middle (the mean of its pins) is nearer the click.

A probe changes nothing in the netlist but the pins it asks to record:
`simf run` and `simf netlist` ignore probes. `simf run --pin-current x1.a` records the
same `I(X1:a)` from the command line, and can be given several times.

## Netlists as text

**File → Open…** opens a netlist (`.cir`, `.net`, `.sp`, or any file that is not a
`.simf` schematic) as text, with line numbers, and so does dropping one on the window
or giving it to `simf-gui` on the command line. It has its own commands, so its toolbar
has **Run** beside **Play**: Run runs the text as `simf run` would, and Play (F5) runs
it live (it needs one `.tran`). Both take the text as it is in the window, saved or
not, from the file's folder; Run for… and Advanced analysis… are the schematic's. A
problem about a line of the netlist marks that line, and a click on the problem goes
back to it. **Save** writes the text to its file. Ctrl+Z and Ctrl+Y undo and redo the
typing.
