# Waveforms

`simf-gui` shows waveforms from SimF's results files (`.simr`, `simf run --simr`), from
`.raw` files, SimF's own (`simf run --raw`) and LTspice's, and the results of simulations run in the window (see
[Running simulations](gui-running.md)).

## Opening waveforms

- **File → Open waveforms…** opens a `.simr` or `.raw` file in the viewer, below the schematic
  (drag the line between them to share the room). **File → Close waveforms** closes it, its panes and traces with it.
- **Dropping** such a file on the window does the same. (A dropped schematic or
  netlist opens in place of the sheet.)
- `simf-gui results.raw` opens a window that is only the viewer: a waveform viewer of
  its own. `simf-gui x.simf` opens a schematic, as before.

A damaged file, or one LTspice wrote with its `fastaccess` option, is refused with the
reason in the status line (or, for `simf-gui bad.raw`, printed before it exits). A file with several plots (an operating point and a
transient, say) has a **Plot** list to choose from.

## The viewer

On the left: the file, the plot, its runs (for a `.step`), a filter field and the
signals. Click a signal and **Add**, double click it, or type in the filter and press
Enter: the signal becomes a trace in the active pane.

- **Panes** are stacked and share the x axis: zooming or panning one moves them all.
  **Add pane** adds one and makes it the active pane (the one new traces go to; click
  `pane 2` in a legend, or in a pane, to make it active). **Remove this pane** is in
  the pane's right-click menu. Drag a trace's name from one legend to another pane to
  move it there.
- **Traces**: up to eight per pane, each with its own colour, which stays with it
  while others come and go. The legend names every trace (a colour is never the only
  clue: two of them can look alike to a colour-blind eye). Click a
  name or the line to select a trace (drawn thicker); the cross beside the name, or Delete, removes it. A legend
  with many names takes more rows, up to two fifths of its pane, then scrolls.
- **Y axes**: a pane has one axis per unit, the first on the left and the second on
  the right (volts and amps together, as in LTspice). A trace of a third unit goes to
  a new pane, and a ninth trace too. Both axes have their labels at the same grid lines
  (for that, the right axis may show up to twice what its traces need). Where that is
  not possible, or one of them is logarithmic, the lines are the left axis's.
- Hovering shows a crosshair and the value of each trace there.

## Zoom and pan

| Over a pane | |
| --- | --- |
| Wheel | zoom x about the pointer |
| Ctrl + wheel | zoom y about the pointer (that pane) |
| Left drag | zoom box (a flat box zooms x only) |
| Right or middle drag | pan (x, and that pane's y) |
| F, **Fit** | everything |
| **Autoscale y** | each pane's y fitted to what is visible |
| Backspace, **Back** | the view before the last zoom, pan or fit |
| Right click | autoscale, fit, logarithmic x or y, add or remove a pane |

A pane's y axis follows what is visible (it refits as you zoom x) until you zoom or
pan it yourself; **Autoscale y** and F make it follow again. Changes of less
than 0.1 millionth of the values in view, or a thousand-millionth of the largest value
of the axis's traces, are drawn as a flat line, so that rounding does not fill the plot. One-letter keys act on
the viewer while the pointer is over it, and on the schematic otherwise.

## Cursors

Press **1** or **2** with the pointer over a pane to put that cursor there, on the
selected trace (or the pane's first). Drag a cursor's line to move it. A cursor reads
its trace where the drawn line is, between the two points around it, and stays within
the trace's run. Below the panes, the readout gives each cursor's x and value, and
with both placed: Δx, 1/Δx, Δy and the slope Δy/Δx.

## AC analysis

A complex signal is one trace with two lines: its magnitude in dB (20·log10|V|, solid,
left axis) and its phase in degrees (dashed, right axis, from −180° to 180° as
LTspice shows it). The frequency axis starts logarithmic when the sweep was by decades
or octaves (the file's `log` flag, which a `.noise` sweep has too), with a line at every
decade; the right-click menu switches it, and **F** goes back to the file's choice. Cursors read both, and Δy gives both differences.

## Steps

The runs of a `.step` are drawn as a family: the same colour, lighter (dark theme) or
darker (light theme) for each later run. Hovering on a line (within a few pixels)
names its run; elsewhere the tooltip reads the first run shown. The **runs** list shows or hides each one. A `.simr`
file names each run by its step values. A `.raw` file does not hold the
step values: when LTspice's log of the same name lies beside it (`x.log` for `x.raw`,
or for `x.op.raw`), its `.step r=…` lines name the runs; otherwise they are
`run 1`, `run 2`….

An **operating point** has no axis: it is shown as a table, a column per point
(per step), named by the log's `.step` lines or by the stepped value LTspice puts in
the plot's first column (`rl=100`; with a second `.step` the same value comes back,
so the point's number is added: `point 5: rl=100`).

A **transfer function** (`.tf`) and the **Fourier components** of a `.four` are tables
too.

## How large files stay fast

A trace can have millions of points; a pane is a thousand or two pixels wide. The
viewer never draws more than the pixels can show:

- Each signal keeps a **min/max pyramid**: the smallest and largest value of every
  block of 16 points, then of every two blocks, and so on (about a quarter more
  memory). For each pixel column the viewer asks for the line's value where it enters
  the column, where it leaves, and its lowest and highest values inside: answered from
  the pyramid in a few dozen steps, whatever the number of points. These four numbers
  are exactly those of a scan of every point (a test checks it on random waveforms of
  up to a million points), so a spike one point wide is never lost.
- When the view holds more than two points per pixel column, each column is drawn as
  a vertical band from its lowest to its highest value (joined to the column before),
  all of a trace's bands in one mesh the GPU draws at once. Zoomed in further, the
  points themselves are joined by smooth lines.
- Measured on the development laptop (release build, on mains power): ten signals of
  ten million points each in two panes of a 1920×1080 window take 9 to 10 ms a frame
  (median, in two runs; 12 to 16 ms at worst) with everything in view, less zoomed in;
  the pyramid of a ten-million-point signal is built in 8 to 12 ms. That is the viewer's and egui's work on
  the processor; the GPU's drawing comes on top. `cargo run --release -p simf-gui
  --example waves_bench` repeats the measurement.

## Live runs

In a live run, a trace's points are added as the simulation makes them, and the memory
they may use is bounded. Each signal has points of its own, only where it changes: while it
keeps one value, the two ends of that stretch are enough, and the graph, the cursors and the
pointer read the same as with every point. A signal keeps at most about two million points,
and all of them together 12 million. Past that, old points are **thinned**, first those of
the signals with the most, in two steps:

- **Points the line does not need are left out:** those within 0.05 % of the signal's range
  of the line drawn without them. A square wave keeps its edges, where they were.
- **When that is not enough, old points are merged,** the oldest first: 16 become two,
  the lowest and the highest value of each signal among them. The shape in between is
  gone, so such a stretch is drawn as a filled band from the lowest to the highest
  value, and the pointer and the cursors read `0 V to 4.66 V (old points merged)` there.
  From the first thinning on, new points of a signal that changes very often are merged as they
  come, since they would be soon after.

A circuit with a chip plays the same waveforms again and again
([Stored waveforms](architecture.md#stored-waveforms)). The graph keeps which one was played when,
which takes far less memory than the points. So the newest part of a
run, the last 128 MB of it (some seconds of a busy circuit), has every point when you zoom in or place a cursor, whatever was left out
or merged. Only what is older than that reads as above.

What the graph shows is spared: from the moment a stretch is on the screen it keeps the
points it has, however long the run goes on. A view of more than a quarter of the points a
signal may keep is not.

## Not yet

Traces that are expressions (`V(a)-V(b)`), FFT, measurements, saving a layout of
panes, and exporting a picture of the plot. (Running a simulation from the window and
clicking a wire to plot it are in [Running simulations](gui-running.md).)
