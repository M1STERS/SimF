# Live runs

A **live run** plays the schematic's transient as it goes, at real time or slower,
while its parts are worked with the pointer: a potentiometer turned, a button pressed,
a switch flipped. LEDs glow with their current, the [viewer](waveforms.md) follows the
newest points, and a serial terminal talks to the microcontrollers. It is the same
simulation as [Run](gui-running.md): the same netlist, the same engine, the same
models, only paced and open-ended.

## Starting, pausing, stopping

**Simulate → Run live** (Shift+F5, or **Live** on the toolbar) starts it. The command
must be one `.tran` without `.step`: its stop time is the run's time scale (how much
of the time the viewer shows), not its end; a live run goes on until it is stopped.
Any other command is refused, with the reason in the Problems list. A netlist open as
text runs live too (paced and streamed, with no parts to work). The status line says
"Starting the live run…" while the netlist is read and the firmware built, then
"Live run started" once it runs.

The run keeps to real time. Its simulated time does not pass the time since it
started (less the time it was paused) by more than one time step. A circuit too heavy
to keep up runs slower. When it can keep up again, it goes on at real time from where
it is, at most 50 ms ahead, and does not race to make up the time it lost. The toolbar
shows how it goes:
`live: 1.23 s, 0.31× real time` (measured over the last second), `1.00× real time`
when it keeps up.

**Pause** (F6) holds it; **Resume** (F6) goes on from there. **Stop** (Esc) ends it;
its points stay in the viewer. A run that fails (a circuit that stops converging)
ends with its points kept and its error in Problems, as a batch run's would.

While a live run goes on, **the schematic is locked**: parts, wires and values
cannot be placed, moved, deleted or edited, and undo is off (the toolbar and the
properties panel say so). Selecting, panning (a middle or right drag), zooming, the
Probe tool (Alt+click) and the viewer work as usual. Values set by the pointer during
the run are not written to the schematic: the next run starts from the schematic's
values again.

## Working the parts

A component file says which of its parameters can be worked and how (`control`, in
[Writing components](components.md#parameters)); the window reads only that, never the
part's name. The shipped ones:

| Part | Control | With the pointer |
| --- | --- | --- |
| `potentiometer` (`position`) | knob | Drag up or down over it: 200 pixels from one end to the other, ten times finer with Shift. Or the wheel over it: 1 % a notch (the wheel does not zoom there). |
| `push_button` (`pressed`) | press | Pressed while the left button is held on it; released when the button is let go or the pointer leaves it. |
| `toggle_switch` (`on`) | toggle | A click flips it. |

Each part worked shows its state beside it (`position 0.47`, `pressed`, `on`, `off`),
and an outline that is green while a button is pressed or a switch is on. Each change
is applied at the run's time and logged as an event of the run (`X1:position = 0.47`),
as `simf run --events` lists events; the window itself does not list the events yet.

## Glowing LEDs

A part whose component file has a [`[glow]`](components.md#glow-and-serial-for-a-schematic-editor)
table, such as the `led`, glows with the average current into its glow pin over the
last 20 ms of simulated time, divided by the current at which it is fully lit (the
LED's `irated`, 20 mA): linear, from dark at 0 (or a reverse current) to full at
`irated` and above. A halo of its colour shows it; the pointer over it says
`XLED: 7.2 mA average over the last 20 ms, 36 % lit`. An average over 20 ms, not over
each frame of the window, because a frame covers only a few milliseconds of a slow
run, and a 490 Hz PWM would flicker.

The glow pin's current is recorded in every run of a schematic, batch or live, without
a probe, so a click on the LED's pin plots it at once. As for any [probed
pin](gui-running.md#probes), this puts a 0 V source in series with the pin, which can
change the other results in their last digits from a `simf run` without
`--pin-current`.

## The viewer while live

The viewer streams the run's points: it follows the newest stretch of time (the
`.tran` stop time wide), and each pane's y axis follows what is visible. A zoom or pan
stops the following; **Follow** above the panes starts it again. The legend shows each
trace's newest value (`V(out) = 2.31 V`), and the pointer over a wire on the schematic
its newest voltage. A pin's current can be plotted while live if the run records it
(a glow pin, or one probed before the run started); another pin's is recorded from the
next run on.

To keep memory bounded, the viewer thins old points as new ones come, keeping each
trace's shape (its extremes over each stretch); so a live run's points are not saved:
**File → Save results as…** saves only a batch run's results.

## Serial terminal

The bottom pane has a **Serial** tab during and after a live run with a
microcontroller: the bytes each chip's USART0 sent (from the run's events, as
[Microcontrollers](microcontrollers.md#talking-to-the-chip) describes them), and a line
to type into it. `\n` and tabs are shown as they are, `\r` is dropped (so `\r\n` is
one line break), and any other byte that is not printable ASCII as `\xFF`. It keeps
the newest 64 KiB of each chip's output. The output stays after the run ends, until
the next one starts; **Clear** empties it.

**Port** chooses where the terminal reads and types:

- **a board** whose component file has a
  [`[serial]`](components.md#glow-and-serial-for-a-schematic-editor) table, such as
  the `arduino_uno`: its chip's output, and its USB-serial line. A live run adds that
  line to the netlist that runs (only there; the netlist pane shows it while the run
  goes on): a `uart()` source with no text behind the table's resistance (the Uno's
  1 kΩ) to its pin (the Uno's D0), as the board's USB chip drives D0;
- **a chip without one** (a bare `atmega328p`): its output only;
- **any `uart()` source** on the schematic: typing only.

**Send** (or Enter) types the line, then the line ending chosen (none, `\n`, or
`\r\n`, as in Arduino's Serial Monitor), at the run's time, after whatever the line is
still sending. **Baud** sets the boards' USB lines' rate from the next live run on
(9600 at first, `Serial.begin(9600)`'s). The bytes reach the chip exactly as a
`uart()` source with that text and that `delay` would: a test types `hi` into an Uno
echoing what it receives, and compares the events with a batch run of that source.

## Firmware

A component's parameter that names a file (`file = true` in its component file: the
`atmega328p`'s and the `arduino_uno`'s `firmware` and `eeprom`) has two buttons in the
properties panel:

- **Browse…** picks the file: a sketch's `.ino`, a `.cpp` or `.c`, a `.hex` or `.eep`.
  Inside the schematic's folder it is stored relative to it, with `/`
  (`blink/blink.ino`), so that the schematic can be moved with its files; elsewhere, or
  before the schematic is saved, as an absolute path.
- **Edit** opens it in the system's editor for that kind of file.

Source code is compiled with arduino-cli, as `simf build` does it (see
[The firmware](microcontrollers.md#the-firmware)). When it does not compile, Problems
lists the compiler's message, one line a problem
(`blink.ino:3:1: error: expected ';' before '}' token`), each about the part, which is
drawn in red.

**Rebuild on save.** Once a second, the window looks at the modification times of the
schematic's firmware files: the file a parameter names and, for source code, every
`.ino`, `.cpp`, `.c`, `.h`, `.hpp` and `.s` file of its folder. When one changes:

- during a live run, the run stops and starts again from 0 s, building the firmware
  anew, as an upload resets the board (`blink.ino changed: rebuilt, run restarted`); a
  build that fails lists its errors and leaves the run stopped;
- while nothing runs, source code is built in the background, and the status line says
  how it went (`XUNO: built, …` with its size), or Problems lists its errors; a changed
  `.hex` is loaded by the next run;
- during a batch run, the next run builds it.

## Performance

Measured on the adaptor (the laptop on battery runs at about half speed): see
[Performance](performance.md#live-runs-phase-8g).
