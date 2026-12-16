# Running simulations

`simf-gui` runs a schematic, or a netlist opened as text, and shows the results below
it in the [waveform viewer](waveforms.md). The window runs the same netlist through the
same code as `simf run`, so it gets the same results, bit for bit: a test opens every
circuit of `tests/circuits` in the window (those whose vendor models are installed), runs
it and compares the two. (A probed component pin adds a 0 V source to the circuit, which
can change the last digits of the other results: see [Probes](#probes); an LED's pin is
always probed so.) A schematic can also run [live](gui-live.md), kept to real time,
while its parts are worked with the pointer.

## Run and Stop

**Simulate → Run** (F5, or **Run** on the toolbar) runs the simulation command. The
run goes on in the background: the window can still be used, and a progress bar on the
toolbar says what it is doing (`.tran: 3.2 ms of 10 ms`, `.ac: 40 %`,
`3 of 12 runs done` for a `.step`) and for how long. **Stop** (Esc) ends it; a stopped
run gives no results and the previous ones stay on screen. Compiling a microcontroller's
firmware cannot be stopped halfway: Stop takes effect when the run itself starts.

The toolbar shows the command; a click on it (or **Simulate → Simulation command…**)
opens a dialog to write it:

| Analysis | Fields | Writes |
| --- | --- | --- |
| Transient | time step, stop time, start of saving, maximum step, `uic` | `.tran 0 10m 0 1u uic` |
| AC | spacing (decade, octave, linear), points, start and stop frequency | `.ac dec 20 10 100k` |
| DC sweep | source, from, to, step | `.dc V1 0 5 0.1` |
| Operating point | none | `.op` |

The dialog reads the command already there, so a command written in it can be read
back and changed. A command the fields cannot hold (several analyses, a nested `.dc`)
is shown as text to edit by hand. Mistakes in the fields are named before the dialog
closes.

**Simulate → Linear solver** and **Threads for .step** change the speed, not the
results. They last until the window closes; they are not saved in the schematic.

## Problems

When a run fails, the bottom pane lists why, as `simf run` would say it, and the
parts, wires and the command it is about are drawn in red: a bad value names its part
(`part R2: ...`), a node with no path to ground draws that net's wires. A click on a
problem selects what it is about and brings it into view; on a mistake in the command,
it opens the command dialog. Warnings (`.ac` with no `AC` source, `ic=` without `uic`)
are listed in the same way, and the run's results are shown anyway.

A message about a line of the netlist names what is written there: `directive 2:` for
the second directive line of the schematic, `the simulation command:`, or the part.

## Results

Each analysis's results go to the viewer, a `.step`'s runs as one family of curves.
Running again (after an edit, say) keeps the panes and the traces that were shown,
by name, with the new values. **File → Save results as…** writes the last run's
results as `simf run --raw` would: one `.raw` file, or one per analysis
(`out.tran.raw`, `out.ac.raw`, ...) when there are several.

## Values on the schematic

After an operating point (`.op`), every net's voltage is written on one of its wires
and every two-pin part's current beside it (**View → Operating point values** hides
them). After an edit they turn grey: they are the values of the schematic as it was
until the next run. With a `.step`, they are the first run's. After a transient or a
DC sweep, hovering over a wire tells its voltage at cursor 1 of the viewer, or at the
end of the run without a cursor.

Probes and hovering use the last run's results only while the schematic is as it was
when it ran: an edit can rename its nets (unnamed nets are numbered in reading order),
so after one they ask for a new run instead.

## Probes

The **Probe** tool (P), or a click with Alt held in any tool, plots what is under the
pointer:

- **a wire**, label or junction: its net's voltage, `V(out)`;
- **the end of a pin** (within 8 pixels): the current into that pin:
  - a two-pin part (resistor, capacitor, diode, source...): `I(R1)`, the current that
    flows into its first pin and out of the second; both pins give it, so its sign is
    the same whichever pin is clicked;
  - a transistor: `Ic(Q1)`, `Ib(Q1)`, `Ie(Q1)`; `Id(M1)`, `Ig(M1)`, `Is(M1)`,
    `Ib(M1)`;
  - a controlled source or a switch: its output current at its output pins; its control
    pins draw none, and the probe says so;
  - a component or subcircuit (a potentiometer, an op amp, the Arduino): `I(X1:a)`,
    the current into its pin `a`. SimF only records such a current when asked, so the
    first probe of a pin runs the simulation again with an ammeter (a 0 V source) in
    series with that pin, and plots it once the run is done. The pins probed stay
    recorded until another file is opened or a new one started; a pin that the part no
    longer has (it was replaced by another) is left out. A part that glows (an LED,
    whose component file has a `[glow]` table) has its glow pin's current recorded in
    every run, without a probe, so it plots at once.

Of several pin ends near the click, the nearest is taken; where pins of two parts meet
at one point, the pin of the part whose middle (the mean of its pins) is nearer the
click. After an operating point the probe writes the value in the status line instead
of plotting it.

`simf run --pin-current x1.a` records the same `I(X1:a)` from the command line, and
can be given several times.

## Netlists as text

**File → Open…** opens a netlist (`.cir`, `.net`, `.sp`, or any file that is not a
`.simf` schematic) as text, with line numbers, and so does dropping one on the window
or giving it to `simf-gui` on the command line. F5 runs the text as it is in the
window, saved or not, from the file's folder. A problem about a line of the netlist
marks that line, and a click on the problem goes back to it. **Save** writes the text
to its file. Ctrl+Z and Ctrl+Y undo and redo the typing.
