# Instruments

Instruments are parts that measure. They are placed and wired as any other part, from
the **Instruments** category of the parts list, and show their reading on their face on
the sheet. They are ordinary [component files](components.md) with an
[`[instrument]`](components.md#glow-serial-and-instrument-for-a-schematic-editor)
table, so they save in the `.simf` file and an exported netlist runs them in the
command line as well.

There are four meters, an oscilloscope and a signal generator.

## Meters

| Part | Reads | Shows |
| --- | --- | --- |
| DC voltmeter | the voltage from `+` to `−`, V(+) − V(−) | its mean over the window |
| AC voltmeter | the same voltage | the RMS of the part that varies (the mean taken away) |
| DC ammeter | the current in at `+` and out at `−` | its mean over the window |
| AC ammeter | the same current | the RMS of the part that varies |

A meter is a box with a display. Its `+` pin is on the left and its `−` pin on the
right, and the box says what it reads (`V DC`, `A AC`). Put a voltmeter across what you
want to measure, and an ammeter in series, in the wire whose current you want: cut
the wire, and connect its two ends to the ammeter's two pins. An ammeter dropped onto
a wire that runs on through it has both pins on the same wire, so no current goes through
it. Its display says so, and a run is refused with that message at the meter. An
ammeter reads a negative current when the current goes in at `−`.

The **display** shows the reading in cyan (what the circuit tells you). It shows
`– – –` in grey while there is none: before a run, after an edit that changes the
circuit, or after a live run is stopped. It shows `– – –` in yellow when the meter
cannot read anything, for example a voltmeter pin that connects to nothing. The
pointer over a meter says its full reading and what it was taken over ("2.5 V, mean
over the last 100 ms, ending at 1 s (the end)"), or why there is none. The property
pane, which is not shown during a live run, says the same under **Reading**. **Plot in Graphs** there, a double click on the
meter, or a click during a live run plots what it reads:

- for an ammeter, its current `I(X1:sense)`;
- for a voltmeter, the voltage of each of its nets but ground. The viewer has no
  difference of two signals, so a voltmeter between two nets plots both.

### What a reading is

A meter averages over its **window** of simulated time, 100 ms unless its `window`
parameter says otherwise, as a handheld meter's converter does:

- **DC meters** show the **mean**. A steady voltage reads as itself, and a PWM output
  reads its average (0 to 5 V at 25 % duty reads 1.25 V).
- **AC meters** show the **true RMS of the AC part**: the mean over the window is
  taken away first, as a handheld meter's AC range does. A sine of 1 V amplitude reads
  0.7071 V, whatever its offset, and a steady voltage reads 0.

For a steady AC reading, the window should hold a whole number of periods. 100 ms is
5 periods of 50 Hz and 6 of 60 Hz. A window that cuts a period reads a little off,
and the reading wobbles as the run goes.

The signal between two points of the run is taken as the straight line between them,
as the viewer draws it. Both numbers are exact for those lines. They are read from
every point of the run, never from the viewer's thinned copy.

When the reading is taken depends on the run:

| Run | DC meter | AC meter |
| --- | --- | --- |
| Live run (Play) | over the last window, every frame | the same |
| Run for…, or a `.tran` | over the window that ends at cursor 1 of the viewer, or at the end | the same |
| `.op` | its value | 0 (a DC circuit has no AC part) |
| `.dc` sweep | its value at cursor 1, or at the end (no averaging: the axis is not time) | no reading: an AC meter reads a run in time |
| `.ac` | no reading (plot it instead) | no reading |
| `.step` | the first run's | the first run's |

A run, or a cursor, closer to the start than one window is read over what there is,
and the pointer says so: "mean over the 40 ms from the start (shorter than its
window, 100 ms)".

The readings belong to the circuit that ran, as
[probes' values](gui-running.md#probes) do: they stay while the netlist the schematic
writes is the one that ran, and grey until it runs again once it is not. Moving a
part usually keeps them. A move that renumbers a net without a label (`n1`, `n2`...)
changes the netlist, and so do a value, a meter's own parameters, and a meter added
or removed: each meter is a line of the netlist, even an ideal voltmeter that puts
nothing in the circuit. The time step limits how well an AC reading follows a fast signal: a
1 V, 50 Hz sine read with steps of at most 20 µs is within 0.001 of 0.7071. Set the
largest step in Simulate › Advanced analysis… when a reading needs it.

### Ideal, or with a resistance

The parameters are in the property pane:

| Parameter | Default | What it is |
| --- | --- | --- |
| `window` | `100m` | the time each reading is taken over, in seconds, up to 10 s |
| `rin` | `0` | the meter's resistance: across a voltmeter, in series in an ammeter |

With `rin = 0` a meter is **ideal**:

- An ideal voltmeter puts nothing in the circuit. The circuit runs exactly as it
  would without it, bit for bit.
- An ideal ammeter is two 0 V sources in series: the one whose current it reads,
  and one in place of `rin`. It drops no voltage, but it adds a node and two currents
  to the circuit, as a probed pin's ammeter adds one. That can change the other
  results in their last digits.

With `rin` above 0 the meter loads the circuit as a real one does: a voltmeter with
`rin = 10meg` is a common handheld's 10 MΩ across what it reads, and an ammeter with
`rin` is its shunt in series.

## Oscilloscope

The oscilloscope shows up to four voltages against time, on a front panel laid out
as a bench digital scope's is: a screen with soft keys beside it (there while a menu is open), and the keys and
knobs of its Run control, Menus, Vertical, Horizontal and Trigger sections. It is
worked as a real one is, so what you practise here carries over to the lab bench.

Each channel, **A** to **D**, reads the voltage of its pin against ground. The
oscilloscope is ideal: it puts nothing in the circuit, which runs exactly as it would
without it, bit for bit. A channel pin may be left unconnected. It gives no warning,
and the channel says `not connected`.

The panel is in the **Instruments** tab of the drawer under the sheet. The tab is
there while the schematic has an oscilloscope or a signal generator. Run for… of a
transient and Play open it, and so do a double click on the oscilloscope, a click on
it during a live run, and **Show its panel** in the property pane. **Pop out** puts the
panel in a window of its own, which can be made larger (the panel grows with it) and
moved to another screen. Where there is more width than the panel needs, its screen
takes it, up to twice its own width. **Dock**, or closing that window, brings it back to the
drawer. The face of the oscilloscope on the sheet shows a small copy of its screen.

### A first measurement

1. Place an **Oscilloscope** from the Instruments category, and wire its pin `A` to
   the net you want to see. A channel with a wire is turned on when the scope is
   placed, and the first of them is selected.
2. Run it: **Run for…** a few milliseconds, or **Play**. The screen shows the newest
   10 divisions of time. With the trigger at its default of 0 V, a signal that never
   rises through 0 V does not trigger, and the status bar says `AUTO`: the screen
   runs untriggered, as a real scope's does.
3. Press **AUTOSET**. It fits each channel that is on in 6 divisions, centred (a steady
   level, which centring would put off the screen, is fitted with 0 V instead, as a
   DC-coupled scope shows it), and sets
   the time per division to show at least two and a half periods of the trigger
   source. It puts the trigger level at the source's middle, the mode to Auto and the
   delay to 0. The screen is now triggered (`T'D`): the wave stands still with a
   rising edge at the centre.
4. Read the frequency counter at the right of the status bar (`f 1.000 kHz`), or press
   **MEASURE** and **Add** a measurement.

### The screen

The screen is 10 divisions across and 8 down. The **status bar** above it says:

| Part | Meaning |
| --- | --- |
| `RUN` | running, with no points yet |
| `T'D` | showing a triggered sweep |
| `AUTO` | Auto mode, with no trigger for 0.2 s: the newest screen, untriggered |
| `WAIT` | waiting for a trigger (Normal, or Single armed) |
| `STOP` | stopped: by RUN/STOP, or after a Single sweep |
| `H 1 ms` | the time per division |
| `D 0 s` | the delay |
| `T A ↑ 2.500 V` | the trigger: its source, slope and level |
| `f 1.000 kHz` | the trigger source's frequency over the screen |

Each channel that is on draws its trace in its colour, with its letter at the left
edge marking its 0 V line. A ▼ at the top marks where the trigger fired, and a ◂ at
the right marks the trigger level. Under the screen, each channel's box gives its
volts per division, coupling and inversion, and the measurements follow.

Readings are written with 4 significant digits (`1.000 kHz`, `250.0 µs`), and as `– –`
when there is none.

### Turning the knobs

A knob turns in steps (detents), as a real one clicks:

- **drag** on it: up or right turns it clockwise, down or left counterclockwise, a step
  every 12 points of pointer travel;
- the **mouse wheel** over it: a step a notch (a touchpad's small scrolls add up);
- the **arrow keys**, once a click on it has given it the keyboard: Up and Right
  clockwise, Down and Left counterclockwise;
- a click on its **centre** pushes it, on the knobs that have a push (POSITION and
  LEVEL).

### Vertical

The keys **A** to **D** are lit while their channel is on. Pressing a channel's key:

- turns an off channel on and selects it, and shows its menu;
- selects a channel that is on but not selected;
- shows the menu of the selected channel when another menu is shown;
- turns the selected channel off, when its menu is already shown.

The two knobs work on the selected channel, as on a bench scope with shared knobs:

- **SCALE**: the volts per division, 1-2-5 from 1 mV to 100 V. Clockwise is fewer
  volts per division (a larger trace).
- **POSITION**: where the channel's 0 V line is, up to 4 divisions up or down, in
  steps of 1/50 of a division. Its push (a click on its centre) puts it back to 0.

The channel menu, on the soft keys:

- **Coupling**: **DC** shows the voltage as it is. **AC** takes the steady part away
  through a first-order high-pass at 10 Hz, as a real scope's AC coupling does. Its
  capacitor starts empty, so a signal with an offset starts at its full value and
  settles over about 50 ms (three time constants of 16 ms). **GND** shows 0 V, a flat
  line that marks where the channel's 0 V is.
- **Invert**: turns the trace over.

### Horizontal

- **SCALE**: the time per division, 1-2-5 from 1 µs to 10 s. Clockwise is less time
  per division.
- **POSITION**: the delay, which moves the trigger point away from the screen's
  centre, up to 50 divisions either way, in steps of 1/50 of a division. Clockwise
  moves the trigger point right, so more of what came before it shows. The push puts
  it back to 0.

### Triggering

The trigger fires where the source channel's trace crosses the level: rising when it
goes from below the level to at or above it, falling the other way. The time of the
crossing is interpolated between the points of the run.

- **LEVEL**: the trigger level, in steps of 1/50 of a division of the source's scale.
  Its push sets it to the middle of the source's screen (50 %).
- **MENU**: the trigger menu, with **Source** (A to D) and **Slope** (Rising or Falling).
- **MODE** steps through:
  - **Auto**: the last triggered sweep, as long as the triggers keep coming. Once
    there has been none for 0.2 s (its auto timeout, as on a bench scope), it shows the
    newest screen, untriggered (`AUTO`). A signal slower than 5 Hz therefore does not
    stand still in Auto: use Normal for it;
  - **Normal**: only triggered sweeps. With no trigger the screen waits (`WAIT`): it
    is empty after Run for…, and keeps the last triggered sweep during a live run;
  - **Single**: the first triggered sweep after it is armed, then `STOP`. **SINGLE**
    arms it.
- **FORCE**: shows a sweep now, without a trigger.

The trigger works on the trace as the screen shows it: after AC coupling and
inversion.

### Run control

- **RUN/STOP** freezes the screen, and runs it again. It stops only the scope: a live
  run goes on (Pause holds the whole simulation). A frozen screen can still be
  measured, and the scale and position knobs work on it.
- **SINGLE** arms a single sweep (the Single mode).
- **AUTOSET**: see [A first measurement](#a-first-measurement). It reads the newest
  200 ms of the signals.

### Measurements

**MEASURE** shows its menu: pick a **Source** and a **Type**, then **Add**. Up to 5
measurements are listed under the screen; a sixth takes the place of the oldest.
**Clear** removes them all. Each is taken over the screen, every point of the run in
it, the trace joined by straight lines between them:

| Type | What it is |
| --- | --- |
| Freq | 1 / Period |
| Period | the mean time between rising crossings of the middle level, with at least two crossings on the screen |
| Duty | the share of each period spent above the middle level |
| Max, Min | the highest and lowest values, the screen's edges included |
| Vpp | Max − Min |
| Mean | the mean over the screen |
| RMS | the RMS of the whole signal over the screen (the mean included, unlike an AC meter's) |

The middle level is halfway between Min and Max. A crossing counts once the signal has
gone 5 % of Vpp past the middle on the other side, so ripple on a slow edge does not
add crossings. A screen with fewer than two counted rising crossings (a little over one
period) shows `– –` for Freq, Period and Duty: use a longer time per division.

### Cursors

**CURSOR** shows its menu. **Mode** steps through Off, **Time** and **Voltage**. Time
cursors are two vertical lines, 2 divisions either side of the centre to start with;
voltage cursors are two horizontal lines on the source channel's scale. Drag them on
the screen. The readout gives **ΔT** and **1/ΔT** for time cursors and **ΔV** for
voltage ones. Two time cursors on two rising edges read one period and its frequency.

### What it shows when

| Run | What the screen shows |
| --- | --- |
| Live run (Play) | each frame, the newest sweep as the mode chooses it |
| Run for…, or a `.tran` | the last sweep that ends by cursor 1 of the viewer, or by the end of the run. Moving cursor 1 earlier moves the screen back in time |
| `.step` | the first run's |
| `.op`, `.dc`, `.ac` | dark: "The oscilloscope shows a run in time: Play, or Simulate › Run for…" |

The screen is dark, saying why, before the first run and after an edit that changes
the circuit, until it runs again (as [the meters' readings](#what-a-reading-is) go
grey). During a live run a scope keeps about the newest million points of its channels (it
drops the oldest once it holds 1.1 million). When a slow time per division needs more
than that, the screen says so, and a shorter time per division shows all of them.

### Its settings

The panel's settings belong to the oscilloscope part. They are saved in the `.simf`
file with it (see [a part's settings](schematics.md#a-parts-settings)), so a schematic
opens with its scopes set as they were left. Turning a knob or pressing a key marks
the schematic as changed but is not a step of Undo, and it keeps the results: the
circuit has not changed. A saved setting that cannot be read is put back to its
default, and the Messages tab says which: "X1: setting `a.scale` = `lots` is not
understood; its default is used".

## Signal generator

The signal generator makes a sine, a square or a triangle wave, on a front panel laid
out as a bench DDS function generator's is: a display, soft keys under it, waveform
keys, one knob with arrow keys, a numeric keypad with unit keys, and OUTPUT. It is
worked as a real one is.

It has an output `+` and a common `−` on its right. Wire them as a BNC lead's centre
and shield: `+` to the circuit's input, `−` to its ground. The `−` is not tied to
ground inside the generator; it goes where it is wired.

As placed, it makes a 1 kHz sine of 1 Vpp with no offset. Its output is ideal (0 Ω)
and on, so it works at once. `rout` in the property pane gives it an output resistance
(50 for a bench generator's 50 Ω). Its parameters are the ones a real generator is
set to, and they are what its panel sets:

| Parameter | Default | Range | Meaning |
| --- | --- | --- | --- |
| `shape` | `sine` | `sine`, `square`, `triangle` | The waveform |
| `frequency` | `1k` | 1 mHz to 10 MHz | In hertz |
| `amplitude` | `1` | 0 to 20 | Peak to peak, in volts (Vpp, as bench generators show it) |
| `offset` | `0` | −10 to 10 | The middle of the wave, in volts |
| `duty` | `50` | 1 to 99 | Square: % of the period high |
| `symmetry` | `50` | 0 to 100 | Triangle: % of the period rising (100 is a rising ramp) |
| `rise` | `10n` | 0 to 1 m | Square: the time each edge takes (cut to the high or low time if longer) |
| `rout` | `0` | 0 or more | Output resistance, in ohms (0 is ideal) |
| `output` | `1` | 0 or 1 | OUTPUT on (1) or off (0) |

Its panel is in the **Instruments** tab, with the oscilloscopes', in the order the parts
were placed. A double click on the generator, a click on it during a live run, and
**Show its panel** in the property pane open it. **Pop out** and **Dock** work as for
the oscilloscope. Its face on the sheet shows one period of its wave, its frequency and
amplitude, and the OUTPUT lamp, lit green while the output is on.

### A first exercise with the scope

1. Place a **Signal generator** and an **Oscilloscope** from the Instruments category.
   Wire the generator's `+` to the scope's `A`, and its `−` to a ground.
2. On the generator's panel, press **Square**. Press **Ampl**, then `2` and **Vpp** on
   the keypad. Press **Offset**, then `1` and **Enter**.
3. **Run for…** 10 ms. On the scope, press **AUTOSET**, then **MEASURE** and add Freq,
   Vpp, Mean and Duty: 1.000 kHz, 2.000 V, 1.000 V and 50.0 %.
4. Press **Play**, and turn the generator's knob: the scope follows at once.

### The display

The top line gives the shape and whether OUTPUT is on. Under it are the values of the
shape: Freq, Ampl and Offset, and Duty for a square or Symm for a triangle. The value
the knob and keypad set is highlighted, with the knob's digit lit. At the bottom is the
wave as set, three periods of it, drawn by the same code that makes it in the
simulation.

### Setting a value

Choose the value with its **soft key** under the display (**Freq**, **Ampl**,
**Offset**, and **Duty** or **Symm**; the fourth key follows the shape and is blank for
a sine). Then set it in one of three ways:

- **The knob** changes the lit digit by one per detent, carrying into the next digit:
  999 Hz and one detent on the hertz is 1.000 kHz. Under the knob is what one detent
  is (`±1 Hz`). The knob turns as the oscilloscope's do: drag, the mouse wheel, or the
  arrow keys once clicked.
- **◀ ▶** move the lit digit, from the value's smallest step (1 µHz, 1 mV, 0.1 %) up to
  its largest digit.
- **The keypad**: digits, `.` and `±` start a number, shown on the value's line
  (`2.5_`). A **unit key** ends it in that unit (MHz, kHz, Hz and mHz for a frequency;
  Vpp and mVpp for the amplitude; V and mV for the offset; % for duty and symmetry):
  `2.5` then **kHz** is 2500 Hz. **Enter** ends it in the value's own unit (Hz, Vpp, V,
  %). **Back** takes back the last character. Choosing another value drops an
  unfinished number.

Once the panel has been clicked, the computer's keys work on it too: digits, `.`, `-`,
Backspace and Enter, and Esc to drop what is typed. A click elsewhere gives the keys
back to the sheet.

A value beyond its range is set to the nearest limit, and the display says so for two
seconds (`max 10 MHz`), as a real generator does. Every value is a whole number of its
smallest step, so the values add up exactly.

### OUTPUT

**OUTPUT** turns the output on or off. Off opens the output, as a real generator's relay
does: the circuit sees an open lead. The key and the face's lamp are lit while it is on.

### What a change does when

- **No run going on:** a change is an edit of the part's parameters, as in the property
  pane. It is a step of Undo, and changes of the same value one after the other are one
  step: a knob turned through 40 detents is undone at once. Like any change to the
  circuit, it makes the last results stale until the circuit runs again.
- **During Play:** the schematic is locked, but the generator works. Each change takes
  effect at the run's time. The frequency and the shape change with the cycle going
  on from where it was (a new frequency makes no jump; a new shape takes its value at
  that point of the cycle), and the amplitude and offset change at once. The rest of
  the run keeps the values the part gives, to every digit, even those finer than the
  panel shows. A generator with a value written as a formula keeps it: during the run
  its panel turns only OUTPUT.
  Each change is logged as an event of the run
  (`X1:out = square 2 kHz 2 Vpp offset 0 V duty 50 %`), as for a knob turned during a
  run (see [Live runs](gui-live.md#the-signal-generator-while-live)); the window does
  not list the events yet. When the run stops, the values it was left at are written
  to the part, as one step of Undo ("Signal generator X1: values from the run"), as a
  bench generator stays where it was set.
- **Run for… and Advanced analysis** use the part's values. In `.op` and `.dc` the
  output is the offset. In `.ac` it is a sine of amplitude/2 peak and phase 0, so a
  Bode plot reads in volts.

A sine is simulated with at least 64 time points a period, so that it looks and
measures as a sine. A long run of a fast sine is many points: **Run for…** says so
before it runs when the steps would be over 2 million (a 1 MHz sine for 1 s is 64
million).

A value written as a formula in the property pane (`{f}`) works in the simulation, but
the panel cannot show it: it shows the default, and the display says that a value is a
formula. A value set on the panel takes its place.
